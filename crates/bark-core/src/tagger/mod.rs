//! The cleanup tagger: a small model that labels each word of a transcript
//! instead of rewriting it. For every word it predicts an action (keep it, or
//! drop it as a filler, a restart, a corrected phrase or a correction's cue),
//! the mark that should follow it, and a change to its case. Because it can
//! only drop, punctuate and recase words that were heard, it cannot invent
//! text. `training/cleanup-tagger` trains and exports it.
//!
//! This module follows `training/cleanup-tagger/contract.py` and `runtime.py`
//! there exactly: how a transcript is split into words, how the words are
//! packed into windows for the model, and how the model's probabilities become
//! text. `clean` gives the same text as `runtime.py` for the same
//! probabilities.
//!
//! Everything here except the model runtime is pure and always built. The
//! model runtime (`OnnxTagger`, which reads the model directory and runs ONNX
//! Runtime) is behind the `tagger` feature. The pipeline takes any
//! `WordTagger`, so the tests can drive it with hand-made probabilities.

mod decode;
#[cfg(feature = "tagger")]
mod onnx;
mod runtime_file;

use std::fmt;

pub use decode::{
    clean_with, decode, split_word, window_input, windows, words_of, DecodedWord, Policy, WordParts,
};
#[cfg(feature = "tagger")]
pub use onnx::{OnnxTagger, TaggerOptions};
pub use runtime_file::{RuntimeFile, Thresholds};

/// The labels of the action head, in the model's order.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Action {
    #[default]
    Keep,
    Filler,
    Restart,
    Corrected,
    Cue,
}

impl Action {
    pub const ALL: [Action; 5] = [
        Action::Keep,
        Action::Filler,
        Action::Restart,
        Action::Corrected,
        Action::Cue,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Action::Keep => "keep",
            Action::Filler => "filler",
            Action::Restart => "restart",
            Action::Corrected => "corrected",
            Action::Cue => "cue",
        }
    }
}

/// The labels of the punctuation head, in the model's order.
pub const PUNCTUATION: [&str; 7] = [
    "none",
    "comma",
    "period",
    "question",
    "exclamation",
    "colon",
    "newline",
];

/// The labels of the case head, in the model's order.
pub const CASES: [&str; 4] = ["keep", "upper", "lower", "allcaps"];

/// The model's probabilities for one word, read at the word's first token.
/// They are kept as `f64`, which holds the model's `f32` values exactly, so
/// that the threshold comparisons are the same as in Python.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WordProbabilities {
    pub action: [f64; 5],
    pub punctuation: [f64; 7],
    pub case: [f64; 4],
}

/// Something that labels words: the ONNX model, or a stand-in in tests.
pub trait WordTagger: Send + Sync + fmt::Debug {
    /// The probabilities for each of `words`, which are a transcript split
    /// on whitespace. The answer has one entry per word.
    fn probabilities(&self, words: &[&str]) -> Result<Vec<WordProbabilities>, TaggerError>;

    /// The thresholds that the decoder applies to this model's output.
    fn thresholds(&self) -> Thresholds;
}

/// Why a model directory could not be loaded or the model could not run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaggerError(String);

impl TaggerError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for TaggerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TaggerError {}

/// What `clean` made of a transcript: the text, and the words that it
/// removed, as they were heard.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Cleaned {
    pub text: String,
    pub removed: Vec<String>,
}

/// Cleans `text` the way `runtime.py`'s `OnnxTagger.clean` does: split on
/// whitespace, label every word, and decode with the model's thresholds. A
/// text with no words comes back unchanged.
pub fn clean(tagger: &dyn WordTagger, text: &str) -> Result<Cleaned, TaggerError> {
    let words = words_of(text);
    if words.is_empty() {
        return Ok(Cleaned {
            text: text.to_string(),
            removed: Vec::new(),
        });
    }
    let probabilities = tagger.probabilities(&words)?;
    if probabilities.len() != words.len() {
        return Err(TaggerError::new(format!(
            "the tagger labelled {} words of {}",
            probabilities.len(),
            words.len()
        )));
    }
    Ok(clean_with(&words, &probabilities, tagger.thresholds()))
}
