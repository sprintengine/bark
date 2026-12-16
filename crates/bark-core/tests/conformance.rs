//! Runs the shared cleanup corpus in `shared/cleanup-conformance` against the
//! three stages. The Mac app runs the same stages through `bark-core-ffi`, so
//! this one test covers both apps. Every case must pass: the corpus has no
//! way to skip one, because a failing case is the list of work that is left.

use std::collections::BTreeSet;

use bark_core::dictionary_match::{apply_dictionary, phonetic_key, DictionaryEntry};
use bark_core::polish_input::Format;
use bark_core::spoken_forms::write_spoken_forms;
use bark_core::transcript_cleanup::{remove_disfluencies, StageOptions};
use serde::Deserialize;

const CASE_FILES: [&str; 3] = [
    include_str!("../../../shared/cleanup-conformance/cases/dictionary.json"),
    include_str!("../../../shared/cleanup-conformance/cases/deletion-safety.json"),
    include_str!("../../../shared/cleanup-conformance/cases/spoken-forms.json"),
];

#[derive(Deserialize)]
struct CaseFile {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    stage: String,
    input: String,
    #[serde(default)]
    options: Options,
    expected: String,
}

#[derive(Default, Deserialize)]
struct Options {
    #[serde(default)]
    language: String,
    #[serde(default)]
    format: String,
    #[serde(default)]
    dictionary: Vec<DictionaryEntry>,
}

fn run(case: &Case) -> String {
    let options = StageOptions {
        language: case.options.language.clone(),
        format: Format::from_id(&case.options.format).unwrap_or_default(),
        dictionary: case.options.dictionary.clone(),
    };
    match case.stage.as_str() {
        "dictionary" => apply_dictionary(&case.input, &options),
        "phonetic_key" => phonetic_key(&case.input),
        "deletions" => remove_disfluencies(&case.input, &options),
        "spoken_forms" => write_spoken_forms(&case.input, &options),
        other => panic!("case {} has an unknown stage {other}", case.id),
    }
}

#[test]
fn the_stages_pass_the_shared_corpus() {
    let mut ids = BTreeSet::new();
    let mut failures = Vec::new();
    for file in CASE_FILES {
        let file: CaseFile = serde_json::from_str(file).expect("a case file parses");
        for case in file.cases {
            assert!(
                ids.insert(case.id.clone()),
                "case id {} is used twice",
                case.id
            );
            let actual = run(&case);
            if actual != case.expected {
                failures.push(format!(
                    "{}\n  input:    {:?}\n  expected: {:?}\n  actual:   {:?}",
                    case.id, case.input, case.expected, actual
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} corpus cases fail:\n{}",
        failures.len(),
        ids.len(),
        failures.join("\n")
    );
}
