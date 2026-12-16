//! `runtime.json`, the file that travels with the model and tells an app how
//! to run it. It is checked as strictly as `contract.validate_runtime` checks
//! it: every key present and no other, the label lists exactly the decoder's,
//! the numbers in range and the file names plain.

use serde::Deserialize;

use super::{Action, TaggerError, CASES, PUNCTUATION};

/// The three thresholds of the decoder.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Thresholds {
    /// The probability of not being kept that every word of a run needs
    /// before the run goes.
    pub delete: f64,
    /// The probability that a predicted mark needs to replace the heard one.
    pub punctuation: f64,
    /// The probability that a predicted case change needs.
    pub case: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            delete: 0.5,
            punctuation: 0.5,
            case: 0.5,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Labels {
    pub action: Vec<String>,
    pub punctuation: Vec<String>,
    pub case: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TokenizerSection {
    pub file: String,
    pub word_prefix: String,
    pub cls_token_id: u32,
    pub sep_token_id: u32,
    pub pad_token_id: u32,
    pub label_token: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Windowing {
    pub max_tokens: usize,
    pub overlap_tokens: usize,
    pub max_word_tokens: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModelSection {
    pub file: String,
    pub sha256: String,
    pub bytes: u64,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

/// A checked `runtime.json`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RuntimeFile {
    pub format: String,
    pub version: u32,
    pub labels: Labels,
    pub tokenizer: TokenizerSection,
    pub windowing: Windowing,
    pub thresholds: Thresholds,
    pub model: ModelSection,
}

pub(crate) const MODEL_INPUTS: [&str; 2] = ["input_ids", "attention_mask"];
pub(crate) const MODEL_OUTPUTS: [&str; 3] = ["action_probs", "punctuation_probs", "case_probs"];

fn check(ok: bool, message: &str) -> Result<(), TaggerError> {
    if ok {
        Ok(())
    } else {
        Err(TaggerError::new(format!("runtime.json: {message}")))
    }
}

fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && !name.contains("..")
}

fn same(list: &[String], expected: &[&str]) -> bool {
    list.len() == expected.len() && list.iter().zip(expected).all(|(a, b)| a == b)
}

impl RuntimeFile {
    /// Parses and checks the text of a runtime file. A duplicate key, a
    /// missing or unknown key, or a value of the wrong type is an error, as
    /// it is in Python.
    pub fn parse(text: &str) -> Result<Self, TaggerError> {
        let doc: RuntimeFile = serde_json::from_str(text)
            .map_err(|err| TaggerError::new(format!("runtime.json is not valid: {err}")))?;
        doc.validate()?;
        Ok(doc)
    }

    /// `contract.validate_runtime`.
    pub fn validate(&self) -> Result<(), TaggerError> {
        check(
            self.format == "bark-cleanup-tagger",
            "format must be bark-cleanup-tagger",
        )?;
        check(self.version == 1, "version must be the integer 1")?;
        let actions: Vec<&str> = Action::ALL.iter().map(|a| a.name()).collect();
        check(
            same(&self.labels.action, &actions)
                && same(&self.labels.punctuation, &PUNCTUATION)
                && same(&self.labels.case, &CASES),
            "labels must match the decoder's label lists exactly",
        )?;

        let tok = &self.tokenizer;
        check(
            is_plain_file_name(&tok.file),
            "tokenizer.file must be a plain file name",
        )?;
        check(
            tok.word_prefix == " " || tok.word_prefix.is_empty(),
            "tokenizer.word_prefix must be a space or empty",
        )?;
        check(
            tok.label_token == "first",
            "tokenizer.label_token must be first",
        )?;

        let win = self.windowing;
        check(
            (32..=8192).contains(&win.max_tokens),
            "windowing.max_tokens must be between 32 and 8192",
        )?;
        check(
            win.overlap_tokens <= win.max_tokens / 2,
            "windowing.overlap_tokens must be between 0 and half of max_tokens",
        )?;
        check(
            (1..=win.max_tokens - 2).contains(&win.max_word_tokens),
            "windowing.max_word_tokens must fit in a window",
        )?;

        let th = self.thresholds;
        for (name, value) in [
            ("delete", th.delete),
            ("punctuation", th.punctuation),
            ("case", th.case),
        ] {
            check(
                value.is_finite() && (0.5..=1.0).contains(&value),
                &format!("thresholds.{name} must be a number from 0.5 to 1"),
            )?;
        }

        let model = &self.model;
        check(
            is_plain_file_name(&model.file) && model.file.ends_with(".onnx"),
            "model.file must be a plain .onnx file name",
        )?;
        check(
            model.sha256.len() == 64
                && model
                    .sha256
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "model.sha256 must be 64 lowercase hex digits",
        )?;
        check(model.bytes > 0, "model.bytes must be a positive integer")?;
        check(
            same(&model.inputs, &MODEL_INPUTS),
            "model.inputs must be input_ids, attention_mask",
        )?;
        check(
            same(&model.outputs, &MODEL_OUTPUTS),
            "model.outputs must be action_probs, punctuation_probs, case_probs",
        )?;
        Ok(())
    }

    /// A short id for the model: the first twelve hex digits of its SHA-256.
    /// It names the model in a host's stats without saying where it is.
    pub fn model_id(&self) -> String {
        self.model.sha256[..12].to_string()
    }
}
