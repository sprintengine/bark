//! The tagger's model on ONNX Runtime: `runtime.py`'s `OnnxTagger` in Rust.
//!
//! A model directory holds the ONNX file, `tokenizer.json` and
//! `runtime.json`. Loading checks `runtime.json` strictly, checks the ONNX
//! file's size and SHA-256 against it, and checks that the model has the
//! inputs and outputs that it names. Each word is tokenized on its own, the
//! words are packed into windows, and each word's probabilities are read at
//! its first token in the window that owns it.

use std::path::Path;
use std::sync::Mutex;

use ort::session::Session;
use ort::value::Tensor;
use sha2::{Digest, Sha256};
use tokenizers::Tokenizer;

use super::runtime_file::{MODEL_INPUTS, MODEL_OUTPUTS};
use super::WordTagger;
use super::{window_input, windows, RuntimeFile, TaggerError, Thresholds, WordProbabilities};

/// How the model runs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TaggerOptions {
    /// Threads for one inference. 0 leaves the choice to ONNX Runtime, as
    /// `runtime.py` does by default.
    pub threads: usize,
}

/// A loaded cleanup tagger. One inference runs at a time; the model is small
/// enough that a dictation takes a few milliseconds.
pub struct OnnxTagger {
    runtime: RuntimeFile,
    tokenizer: Tokenizer,
    session: Mutex<Session>,
}

impl std::fmt::Debug for OnnxTagger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnnxTagger")
            .field("model", &self.model_id())
            .finish_non_exhaustive()
    }
}

fn fail(what: &str, err: impl std::fmt::Display) -> TaggerError {
    TaggerError::new(format!("{what}: {err}"))
}

impl OnnxTagger {
    /// Loads the model in `directory`. Every problem is an error that says
    /// what is wrong without quoting the model's contents.
    pub fn load(directory: &Path, options: TaggerOptions) -> Result<Self, TaggerError> {
        if !directory.is_dir() {
            return Err(TaggerError::new("the model directory does not exist"));
        }
        let text = std::fs::read_to_string(directory.join("runtime.json"))
            .map_err(|err| fail("runtime.json could not be read", err))?;
        let runtime = RuntimeFile::parse(&text)?;

        let model_path = directory.join(&runtime.model.file);
        let bytes = std::fs::read(&model_path)
            .map_err(|err| fail(&format!("{} could not be read", runtime.model.file), err))?;
        if bytes.len() as u64 != runtime.model.bytes {
            return Err(TaggerError::new(format!(
                "{} has {} bytes, but runtime.json says {}",
                runtime.model.file,
                bytes.len(),
                runtime.model.bytes
            )));
        }
        let digest: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if digest != runtime.model.sha256 {
            return Err(TaggerError::new(format!(
                "{} does not match the SHA-256 in runtime.json",
                runtime.model.file
            )));
        }

        let tokenizer =
            Tokenizer::from_file(directory.join(&runtime.tokenizer.file)).map_err(|err| {
                fail(
                    &format!("{} could not be loaded", runtime.tokenizer.file),
                    err,
                )
            })?;

        let mut builder = Session::builder().map_err(|err| fail("ONNX Runtime failed", err))?;
        if options.threads > 0 {
            let threads = |err| fail("ONNX Runtime refused the thread count", err);
            builder = builder
                .with_intra_threads(options.threads)
                .map_err(threads)?
                .with_inter_threads(1)
                .map_err(threads)?;
        }
        let session = builder
            .commit_from_memory(&bytes)
            .map_err(|err| fail(&format!("{} could not be loaded", runtime.model.file), err))?;
        let inputs: Vec<&str> = session.inputs().iter().map(|o| o.name()).collect();
        let outputs: Vec<&str> = session.outputs().iter().map(|o| o.name()).collect();
        if inputs != MODEL_INPUTS || outputs != MODEL_OUTPUTS {
            return Err(TaggerError::new(format!(
                "the model's inputs {inputs:?} and outputs {outputs:?} are not the ones that runtime.json names"
            )));
        }
        Ok(Self {
            runtime,
            tokenizer,
            session: Mutex::new(session),
        })
    }

    /// The model's short id (`RuntimeFile::model_id`).
    pub fn model_id(&self) -> String {
        self.runtime.model_id()
    }

    pub fn runtime(&self) -> &RuntimeFile {
        &self.runtime
    }

    /// Each word's token ids, encoded on its own with the word prefix in
    /// front and cut to `max_word_tokens`.
    fn word_ids(&self, words: &[&str]) -> Result<Vec<Vec<u32>>, TaggerError> {
        let prefix = &self.runtime.tokenizer.word_prefix;
        let limit = self.runtime.windowing.max_word_tokens;
        words
            .iter()
            .map(|word| {
                let encoding = self
                    .tokenizer
                    .encode(format!("{prefix}{word}").as_str(), false)
                    .map_err(|err| fail("the tokenizer failed", err))?;
                let ids = encoding.get_ids();
                Ok(ids[..ids.len().min(limit)].to_vec())
            })
            .collect()
    }
}

/// Reads the `[1, tokens, labels]` output called `name` at `position`.
fn row<const N: usize>(
    outputs: &ort::session::SessionOutputs<'_>,
    name: &str,
    tokens: usize,
    position: usize,
) -> Result<[f64; N], TaggerError> {
    let (shape, data) = outputs[name]
        .try_extract_tensor::<f32>()
        .map_err(|err| fail(&format!("the model's {name} could not be read"), err))?;
    let dims: Vec<i64> = shape.iter().copied().collect();
    if dims != [1, tokens as i64, N as i64] {
        return Err(TaggerError::new(format!(
            "the model's {name} has the shape {dims:?}, not [1, {tokens}, {N}]"
        )));
    }
    let mut out = [0.0; N];
    for (label, value) in out.iter_mut().enumerate() {
        *value = f64::from(data[position * N + label]);
    }
    Ok(out)
}

impl WordTagger for OnnxTagger {
    fn probabilities(&self, words: &[&str]) -> Result<Vec<WordProbabilities>, TaggerError> {
        let word_ids = self.word_ids(words)?;
        let lengths: Vec<usize> = word_ids.iter().map(Vec::len).collect();
        let tok = &self.runtime.tokenizer;
        let win = self.runtime.windowing;
        let mut probabilities = vec![WordProbabilities::default(); words.len()];
        let mut session = self
            .session
            .lock()
            .map_err(|_| TaggerError::new("the model failed earlier and cannot run"))?;
        for (s, e, own_s, own_e) in windows(&lengths, win.max_tokens, win.overlap_tokens) {
            let (ids, first) = window_input(&word_ids, s, e, tok.cls_token_id, tok.sep_token_id);
            let tokens = ids.len();
            let input_ids = Tensor::from_array(([1usize, tokens], ids))
                .map_err(|err| fail("the model's input could not be made", err))?;
            let mask = Tensor::from_array(([1usize, tokens], vec![1i64; tokens]))
                .map_err(|err| fail("the model's input could not be made", err))?;
            let outputs = session
                .run(ort::inputs!["input_ids" => input_ids, "attention_mask" => mask])
                .map_err(|err| fail("the model failed", err))?;
            for (k, &position) in first.iter().enumerate() {
                let w = s + k;
                if own_s <= w && w < own_e {
                    probabilities[w] = WordProbabilities {
                        action: row(&outputs, "action_probs", tokens, position)?,
                        punctuation: row(&outputs, "punctuation_probs", tokens, position)?,
                        case: row(&outputs, "case_probs", tokens, position)?,
                    };
                }
            }
        }
        Ok(probabilities)
    }

    fn thresholds(&self) -> Thresholds {
        self.runtime.thresholds
    }
}
