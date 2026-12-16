//! Runs the shared cleanup corpus in `shared/cleanup-conformance` against the
//! three stages. The Mac app runs the same stages through `bark-core-ffi`, so
//! this one test covers both apps.
//!
//! The cases for rules that are not built yet (the number grammar, the joined
//! and close dictionary matches, and the full deletion guard) are listed in
//! `conformance-expected-failures.txt`. The test fails when a case outside
//! the list fails, and also when a listed case passes, so the list always
//! says exactly what is left to build. Remove ids from it as rules land.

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

const EXPECTED_FAILURES: &str = include_str!("conformance-expected-failures.txt");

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
    let expected_failures: BTreeSet<&str> = EXPECTED_FAILURES
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    let mut ids = BTreeSet::new();
    let mut unexpected = Vec::new();
    let mut now_passing = Vec::new();
    for file in CASE_FILES {
        let file: CaseFile = serde_json::from_str(file).expect("a case file parses");
        for case in file.cases {
            assert!(
                ids.insert(case.id.clone()),
                "case id {} is used twice",
                case.id
            );
            let actual = run(&case);
            let listed = expected_failures.contains(case.id.as_str());
            if actual == case.expected && listed {
                now_passing.push(case.id.clone());
            } else if actual != case.expected && !listed {
                unexpected.push(format!(
                    "{}\n  input:    {:?}\n  expected: {:?}\n  actual:   {:?}",
                    case.id, case.input, case.expected, actual
                ));
            }
        }
    }
    let unknown: Vec<&&str> = expected_failures
        .iter()
        .filter(|id| !ids.contains(**id))
        .collect();
    assert!(
        unknown.is_empty(),
        "expected failures that are not in the corpus: {unknown:?}"
    );
    assert!(
        now_passing.is_empty(),
        "these cases pass now, so remove them from conformance-expected-failures.txt:\n{}",
        now_passing.join("\n")
    );
    assert!(
        unexpected.is_empty(),
        "{} corpus cases fail:\n{}",
        unexpected.len(),
        unexpected.join("\n")
    );
}
