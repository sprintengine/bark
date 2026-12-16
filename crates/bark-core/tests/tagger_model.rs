//! The cleanup tagger on a real model. It runs only when
//! `BARK_CLEANUP_TAGGER_TEST_MODEL` names a model directory that
//! `training/cleanup-tagger/export.py` wrote, because no model is kept in the
//! repository:
//!
//!     BARK_CLEANUP_TAGGER_TEST_MODEL=/Users/dev/models/cleanup-tagger \
//!         cargo test -p bark-core --features tagger --test tagger_model
#![cfg(feature = "tagger")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bark_core::pipeline::{process, Dictation};
use bark_core::style::Style;
use bark_core::tagger::{self, split_word, OnnxTagger, TaggerOptions, WordTagger};

const TEXTS: &[&str] = &[
    "um so I I think we should ship it on Tuesday, no wait, Wednesday",
    "Can you send the report to Sarah by Friday? I like the new layout.",
    "open src/lib.rs and look at line 42 it's 42, not 24",
    "the steps are clone the repo run the installer and start the dev server",
];

fn model_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("BARK_CLEANUP_TAGGER_TEST_MODEL")?;
    Some(PathBuf::from(dir))
}

fn cores(text: &str) -> Vec<String> {
    tagger::words_of(text)
        .into_iter()
        .map(|w| split_word(w).core.to_lowercase())
        .filter(|c| !c.is_empty())
        .collect()
}

#[test]
fn a_real_model_only_removes_punctuates_and_recases() {
    let Some(dir) = model_dir() else {
        eprintln!("BARK_CLEANUP_TAGGER_TEST_MODEL is not set; skipping");
        return;
    };
    let model = OnnxTagger::load(&dir, TaggerOptions { threads: 1 }).unwrap();
    assert_eq!(model.model_id().len(), 12);
    for text in TEXTS {
        let cleaned = tagger::clean(&model, text).unwrap();
        assert!(!cleaned.text.is_empty());
        // Every word that is left was heard, in the same order.
        let heard = cores(text);
        let mut rest = heard.iter();
        for core in cores(&cleaned.text) {
            assert!(rest.any(|h| *h == core), "{core} was not heard");
        }
        assert_eq!(
            cores(&cleaned.text).len() + cleaned.removed.len(),
            heard.len()
        );
    }

    // A long text goes through several windows.
    let long = TEXTS.join(" ").repeat(12);
    let words = tagger::words_of(&long);
    assert_eq!(model.probabilities(&words).unwrap().len(), words.len());

    let model: Arc<dyn WordTagger> = Arc::new(model);
    let dictation = Dictation {
        language: "en".into(),
        style: Style::Clean,
        cleanup: Style::Clean.cleanup_options(),
        allows_multiline: true,
        layout: true,
        spoken_cues: true,
        tagger: Some(model),
        ..Dictation::default()
    };
    for text in TEXTS {
        assert!(!process(text, &dictation).plain_text.is_empty());
    }
}

/// A copy of the model directory in a fresh temporary folder, with
/// `change` applied, so that a broken copy can be loaded.
fn broken_copy(dir: &Path, name: &str, change: impl FnOnce(&Path)) -> PathBuf {
    let copy = std::env::temp_dir().join(format!("bark-tagger-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&copy);
    std::fs::create_dir_all(&copy).unwrap();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::copy(&path, copy.join(path.file_name().unwrap())).unwrap();
        }
    }
    change(&copy);
    copy
}

/// What a broken copy changes in the model directory.
type Change = Box<dyn FnOnce(&Path)>;

#[test]
fn a_broken_model_directory_is_refused_with_a_clear_error() {
    let Some(dir) = model_dir() else {
        eprintln!("BARK_CLEANUP_TAGGER_TEST_MODEL is not set; skipping");
        return;
    };
    let error = |dir: &Path| {
        OnnxTagger::load(dir, TaggerOptions::default())
            .unwrap_err()
            .to_string()
    };
    assert!(error(&dir.join("missing")).contains("does not exist"));

    let runtime = std::fs::read_to_string(dir.join("runtime.json")).unwrap();
    let model_file = serde_json::from_str::<serde_json::Value>(&runtime).unwrap()["model"]["file"]
        .as_str()
        .unwrap()
        .to_string();
    let cases: Vec<(&str, Change, &str)> = vec![
        (
            "no-runtime",
            Box::new(|d: &Path| std::fs::remove_file(d.join("runtime.json")).unwrap()),
            "runtime.json could not be read",
        ),
        (
            "bad-runtime",
            Box::new(|d: &Path| std::fs::write(d.join("runtime.json"), "{}").unwrap()),
            "runtime.json is not valid",
        ),
        (
            "changed-model",
            Box::new(move |d: &Path| {
                let path = d.join(&model_file);
                let mut bytes = std::fs::read(&path).unwrap();
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
                std::fs::write(path, bytes).unwrap();
            }),
            "does not match the SHA-256",
        ),
        (
            "no-tokenizer",
            Box::new(|d: &Path| std::fs::remove_file(d.join("tokenizer.json")).unwrap()),
            "tokenizer.json could not be loaded",
        ),
    ];
    for (name, change, expected) in cases {
        let copy = broken_copy(&dir, name, change);
        let message = error(&copy);
        let _ = std::fs::remove_dir_all(&copy);
        assert!(message.contains(expected), "{name}: {message}");
        assert!(
            !message.contains(&*dir.to_string_lossy()),
            "{name}: {message}"
        );
    }
}
