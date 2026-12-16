//! The cleanup tagger without a model: the decoder against the fixture cases
//! that the Python reference writes, the word splitting and windowing, the
//! runtime file's checks, and the pipeline driven by hand-made
//! probabilities.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use bark_core::pipeline::{process, Dictation};
use bark_core::style::Style;
use bark_core::tagger::{
    self, clean_with, split_word, windows, Action, RuntimeFile, TaggerError, Thresholds, WordParts,
    WordProbabilities, WordTagger,
};
use bark_core::transcript_cleanup::{CleanupSettings, EditKind};
use serde::Deserialize;

const DECODE_FIXTURE: &str = include_str!("../../../training/cleanup-tagger/fixtures/decode.json");

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<FixtureCase>,
}

#[derive(Deserialize)]
struct FixtureCase {
    name: String,
    words: Vec<String>,
    action_probs: Vec<Vec<f64>>,
    punctuation_probs: Vec<Vec<f64>>,
    case_probs: Vec<Vec<f64>>,
    thresholds: Thresholds,
    text: String,
    removed: Vec<String>,
}

fn array<const N: usize>(row: &[f64]) -> [f64; N] {
    row.try_into()
        .expect("a probability list has the wrong length")
}

#[test]
fn the_decoder_reproduces_every_fixture_case() {
    let fixture: Fixture = serde_json::from_str(DECODE_FIXTURE).unwrap();
    assert!(fixture.cases.len() >= 11);
    for case in fixture.cases {
        let words: Vec<&str> = case.words.iter().map(String::as_str).collect();
        let probabilities: Vec<WordProbabilities> = (0..words.len())
            .map(|k| WordProbabilities {
                action: array(&case.action_probs[k]),
                punctuation: array(&case.punctuation_probs[k]),
                case: array(&case.case_probs[k]),
            })
            .collect();
        let cleaned = clean_with(&words, &probabilities, case.thresholds);
        assert_eq!(cleaned.text, case.text, "{}", case.name);
        assert_eq!(cleaned.removed, case.removed, "{}", case.name);
    }
}

fn parts(prefix: &str, core: &str, closers: &str, mark: &str) -> WordParts {
    WordParts {
        prefix: prefix.into(),
        core: core.into(),
        closers: closers.into(),
        mark: mark.into(),
    }
}

#[test]
fn words_split_as_contract_py_splits_them() {
    assert_eq!(split_word("Tuesday,"), parts("", "Tuesday", "", ","));
    assert_eq!(split_word("\"scratch"), parts("\"", "scratch", "", ""));
    assert_eq!(split_word("that\","), parts("", "that", "\"", ","));
    assert_eq!(split_word("src/lib.rs."), parts("", "src/lib.rs", "", "."));
    assert_eq!(split_word("50%;"), parts("", "50", "%", ";"));
    assert_eq!(split_word("-"), parts("-", "", "", ""));
    assert_eq!(split_word("~/Downloads"), parts("~/", "Downloads", "", ""));
    assert_eq!(split_word("so..."), parts("", "so", "", "."));
    assert_eq!(split_word("snake_case"), parts("", "snake_case", "", ""));
    assert_eq!(
        tagger::words_of(" um\tso\u{1f}we\u{a0}go\n"),
        vec!["um", "so", "we", "go"]
    );
}

#[test]
fn every_word_is_owned_by_exactly_one_window() {
    let lengths: Vec<usize> = (0..500).map(|i| i % 3 + 1).collect();
    let spans = windows(&lengths, 64, 16);
    let owned: Vec<usize> = spans.iter().flat_map(|&(_, _, s, e)| s..e).collect();
    assert_eq!(owned, (0..500).collect::<Vec<_>>());
    for &(s, e, own_s, own_e) in &spans {
        assert!(lengths[s..e].iter().sum::<usize>() <= 62);
        assert!(s <= own_s && own_s <= own_e && own_e <= e);
    }
    assert_eq!(windows(&[2], 64, 16), vec![(0, 1, 0, 1)]);
    assert!(windows(&[], 64, 16).is_empty());
}

const GOOD_RUNTIME: &str = r#"{
  "format": "bark-cleanup-tagger",
  "version": 1,
  "labels": {
    "action": ["keep", "filler", "restart", "corrected", "cue"],
    "punctuation": ["none", "comma", "period", "question", "exclamation", "colon", "newline"],
    "case": ["keep", "upper", "lower", "allcaps"]
  },
  "tokenizer": {"file": "tokenizer.json", "word_prefix": " ", "cls_token_id": 50281,
                "sep_token_id": 50282, "pad_token_id": 50283, "label_token": "first"},
  "windowing": {"max_tokens": 256, "overlap_tokens": 64, "max_word_tokens": 16},
  "thresholds": {"delete": 0.95, "punctuation": 0.9, "case": 0.7},
  "model": {"file": "m.onnx", "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "bytes": 10, "inputs": ["input_ids", "attention_mask"],
            "outputs": ["action_probs", "punctuation_probs", "case_probs"]}
}"#;

#[test]
fn the_runtime_file_is_checked_strictly() {
    let good = RuntimeFile::parse(GOOD_RUNTIME).unwrap();
    assert_eq!(good.thresholds.delete, 0.95);
    assert_eq!(good.model_id(), "0123456789ab");
    let bad = [
        (
            r#""thresholds": {"delete": 0.95, "punctuation": 0.9, "case": 0.7},"#,
            "",
        ),
        (r#""version": 1,"#, r#""version": 1, "extra": 1,"#),
        (r#""keep", "filler""#, r#""filler", "keep""#),
        (r#""delete": 0.95"#, r#""delete": 0.3"#),
        (r#""delete": 0.95"#, r#""delete": true"#),
        (r#""case": 0.7"#, r#""case": NaN"#),
        (r#""overlap_tokens": 64"#, r#""overlap_tokens": 200"#),
        (r#""max_tokens": 256"#, r#""max_tokens": 256.0"#),
        (r#""file": "m.onnx""#, r#""file": "../m.onnx""#),
        (r#""file": "m.onnx""#, r#""file": "m.bin""#),
        (
            r#""file": "tokenizer.json""#,
            r#""file": "dir/tokenizer.json""#,
        ),
        (
            r#""sha256": "0123456789abcdef"#,
            r#""sha256": "ABC", "x": "0123456789abcdef"#,
        ),
        (r#""word_prefix": " ""#, r#""word_prefix": "_""#),
        (r#""version": 1"#, r#""version": 2"#),
        (
            r#""format": "bark-cleanup-tagger","#,
            r#""format": "bark-cleanup-tagger", "format": "x","#,
        ),
    ];
    for (from, to) in bad {
        assert!(GOOD_RUNTIME.contains(from), "{from}");
        let text = GOOD_RUNTIME.replacen(from, to, 1);
        assert!(RuntimeFile::parse(&text).is_err(), "accepted: {to}");
    }
}

/// A tagger with fixed answers: the words in `fillers` are sure fillers, the
/// words at the positions in `restarts` sure restarts, and every other word
/// is kept with no opinion on its mark or case.
#[derive(Debug, Default)]
struct HandTagger {
    fillers: Vec<&'static str>,
    restarts: Vec<usize>,
    /// Words after which a line break is sure.
    breaks: Vec<&'static str>,
    calls: AtomicUsize,
    fail: bool,
}

fn one_hot<const N: usize>(index: usize, p: f64) -> [f64; N] {
    let mut row = [(1.0 - p) / (N as f64 - 1.0); N];
    row[index] = p;
    row
}

impl WordTagger for HandTagger {
    fn probabilities(&self, words: &[&str]) -> Result<Vec<WordProbabilities>, TaggerError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(TaggerError::new("the model failed"));
        }
        Ok(words
            .iter()
            .enumerate()
            .map(|(k, word)| {
                let core = split_word(word).core.to_lowercase();
                let action = if self.fillers.contains(&core.as_str()) {
                    one_hot(Action::Filler as usize, 0.99)
                } else if self.restarts.contains(&k) {
                    one_hot(Action::Restart as usize, 0.99)
                } else {
                    one_hot(Action::Keep as usize, 0.99)
                };
                let punctuation = if self.breaks.contains(&core.as_str()) {
                    one_hot(6, 0.99)
                } else {
                    one_hot(0, 0.3)
                };
                WordProbabilities {
                    action,
                    punctuation,
                    case: one_hot(0, 0.3),
                }
            })
            .collect())
    }

    fn thresholds(&self) -> Thresholds {
        Thresholds {
            delete: 0.95,
            punctuation: 0.9,
            case: 0.7,
        }
    }
}

fn dictation(style: Style, tagger: Option<Arc<HandTagger>>) -> Dictation {
    Dictation {
        language: "en".into(),
        style,
        cleanup: style.cleanup_options(),
        speech_model: "m".into(),
        allows_multiline: true,
        allows_rich_text: false,
        layout: true,
        spoken_cues: true,
        tagger: tagger.map(|t| t as Arc<dyn WordTagger>),
        ..Dictation::default()
    }
}

fn hand(fillers: &[&'static str], restarts: &[usize]) -> Arc<HandTagger> {
    Arc::new(HandTagger {
        fillers: fillers.to_vec(),
        restarts: restarts.to_vec(),
        ..HandTagger::default()
    })
}

#[test]
fn the_tagger_makes_the_deletions_and_the_rules_do_the_rest() {
    // "basically" is not a filler to the rules, so only the tagger removes it.
    let tagger = hand(&["basically"], &[]);
    let out = process(
        "basically we should ship it",
        &dictation(Style::Clean, Some(tagger.clone())),
    );
    assert_eq!(out.plain_text, "We should ship it");
    assert_eq!(out.edits[0].kind, EditKind::Filler);
    assert_eq!(out.edits[0].removed, "basically");
    assert_eq!(tagger.calls.load(Ordering::SeqCst), 1);

    // "um" is a filler to the rules, but this tagger keeps it.
    let out = process(
        "um we should ship it",
        &dictation(Style::Clean, Some(hand(&[], &[]))),
    );
    assert_eq!(out.plain_text, "Um we should ship it");
}

#[test]
fn a_stutter_is_a_repetition_and_a_restart_is_a_restart() {
    let tagger = hand(&[], &[3]);
    let out = process(
        "put it on the the table",
        &dictation(Style::Clean, Some(tagger)),
    );
    assert_eq!(out.plain_text, "Put it on the table");
    assert!(out
        .edits
        .iter()
        .any(|e| e.kind == EditKind::Repetition && e.removed == "the"));

    let tagger = hand(&[], &[0]);
    let out = process("we they said no", &dictation(Style::Clean, Some(tagger)));
    assert_eq!(out.plain_text, "They said no");
    assert!(out
        .edits
        .iter()
        .any(|e| e.kind == EditKind::Restart && e.removed == "we"));
}

#[test]
fn quoted_words_and_switched_off_deletions_stay() {
    let tagger = hand(&["basically"], &[]);
    let out = process(
        "she said \"basically\" twice",
        &dictation(Style::Clean, Some(tagger.clone())),
    );
    assert!(
        out.plain_text.contains("\"basically\""),
        "{}",
        out.plain_text
    );

    let mut d = dictation(Style::Clean, Some(tagger));
    d.cleanup = Style::Clean
        .cleanup_options()
        .restricted_by(CleanupSettings {
            remove_fillers: false,
            ..CleanupSettings::default()
        });
    let out = process("basically we should ship it", &d);
    assert_eq!(out.plain_text, "Basically we should ship it");
}

#[test]
fn a_word_that_nothing_changed_keeps_its_own_punctuation() {
    let out = process(
        "well... basically we go",
        &dictation(Style::Verbatim, Some(hand(&["basically"], &[]))),
    );
    // Verbatim runs no deletions, so the tagger is not asked.
    assert_eq!(out.plain_text, "well... basically we go");

    let mut d = dictation(Style::Clean, Some(hand(&["basically"], &[])));
    d.layout = false;
    let out = process("well... basically we go", &d);
    let mut rules = d.clone();
    rules.tagger = None;
    assert_eq!(out.text, process("well... we go", &rules).text);
    assert!(out.text.starts_with("Well... "), "{}", out.text);
}

#[test]
fn a_sure_line_break_starts_a_new_line() {
    let tagger = Arc::new(HandTagger {
        breaks: vec!["first"],
        ..HandTagger::default()
    });
    let mut d = dictation(Style::Clean, Some(tagger));
    d.layout = false;
    let out = process("this is the first and this is the second", &d);
    assert_eq!(out.text, "This is the first.\nAnd this is the second");
}

#[test]
fn without_a_tagger_or_in_another_language_the_rules_run() {
    let rules = process("um so we should uh ship it", &dictation(Style::Clean, None));
    assert_eq!(rules.plain_text, "So we should ship it");

    let tagger = hand(&[], &[]);
    let mut d = dictation(Style::Clean, Some(tagger.clone()));
    d.language = "de".into();
    let german = process("ähm wir sollten es machen", &d);
    let mut without = d.clone();
    without.tagger = None;
    assert_eq!(german, process("ähm wir sollten es machen", &without));
    assert_eq!(tagger.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_tagger_that_fails_leaves_the_line_to_the_rules() {
    let failing = Arc::new(HandTagger {
        fail: true,
        ..HandTagger::default()
    });
    let text = "um so we should uh ship it";
    assert_eq!(
        process(text, &dictation(Style::Clean, Some(failing))),
        process(text, &dictation(Style::Clean, None))
    );
}

#[test]
fn clean_matches_runtime_py_on_a_whole_text() {
    let tagger = hand(&["um"], &[]);
    let cleaned = tagger::clean(tagger.as_ref(), "um, so we go").unwrap();
    assert_eq!(cleaned.text, "so we go");
    assert_eq!(cleaned.removed, vec!["um,"]);
    assert_eq!(tagger::clean(tagger.as_ref(), "  ").unwrap().text, "  ");
}
