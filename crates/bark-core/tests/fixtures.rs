//! The golden fixtures in `fixtures/cleanup-fixtures.jsonl`: realistic
//! dictations, what the cleanup should make of them, and many that must come
//! through unchanged. The test reports the exact-match rate for each category
//! and a harm count: content words that the cleanup wrongly removed or
//! invented. Harm must be zero, because a missed fix is only a missed fix.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use bark_core::style::Style;
use bark_core::transcript_cleanup::{clean, StageOptions};
use serde::Deserialize;

const FIXTURES: &str = include_str!("fixtures/cleanup-fixtures.jsonl");
const LEXICON: &str = include_str!("../../../shared/cleanup-conformance/lexicon.json");

#[derive(Deserialize)]
struct Fixture {
    raw: String,
    expected: String,
    category: String,
    note: String,
    #[serde(default)]
    style: Option<String>,
}

fn load() -> Vec<Fixture> {
    FIXTURES
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("a fixture parses"))
        .collect()
}

fn run(raw: &str, style: Style) -> String {
    clean(raw, style.cleanup_options(), &StageOptions::new("en")).text
}

fn style_of(fixture: &Fixture) -> Style {
    fixture
        .style
        .as_deref()
        .and_then(Style::from_id)
        .unwrap_or(Style::Clean)
}

/// The function words and the fillers from the shared lexicon. They are not
/// content when counting harm.
fn not_content() -> HashSet<String> {
    let lexicon: serde_json::Value = serde_json::from_str(LEXICON).unwrap();
    let lists = &lexicon["lists"];
    [
        "determiners",
        "subject_pronouns",
        "auxiliaries",
        "prepositions",
        "conjunctions",
        "function_word_extras",
        "fillers_universal",
        "fillers_english",
    ]
    .iter()
    .flat_map(|name| {
        lists[name]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w.as_str().unwrap().to_string())
    })
    .collect()
}

/// Lowercased words without punctuation, fillers and function words.
fn content_words(text: &str, skip: &HashSet<String>) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for word in text.to_lowercase().split_whitespace() {
        let core = word
            .trim_matches(|c: char| {
                c.is_ascii_punctuation() || !c.is_alphanumeric() && c != '\'' && c != '’'
            })
            .trim_matches(|c: char| !c.is_alphanumeric())
            .replace('’', "'");
        if core.is_empty() || skip.contains(&core) {
            continue;
        }
        *counts.entry(core).or_insert(0) += 1;
    }
    counts
}

/// Content words that the expected text keeps and the cleanup removed, plus
/// words in neither the raw nor the expected text that the cleanup added.
fn harm(raw: &str, expected: &str, actual: &str, skip: &HashSet<String>) -> usize {
    let (r, e, a) = (
        content_words(raw, skip),
        content_words(expected, skip),
        content_words(actual, skip),
    );
    let mut harm = 0;
    for (word, count) in &e {
        harm += count.saturating_sub(*a.get(word).unwrap_or(&0));
    }
    for (word, count) in &a {
        let allowed = (*e.get(word).unwrap_or(&0)).max(*r.get(word).unwrap_or(&0));
        harm += count.saturating_sub(allowed);
    }
    harm
}

#[test]
fn golden_fixtures() {
    let fixtures = load();
    let skip = not_content();
    assert!(fixtures.len() >= 200, "only {} fixtures", fixtures.len());
    assert!(
        fixtures
            .iter()
            .filter(|f| f.category == "mustNotChange")
            .count()
            >= 80
    );
    let mut by_category: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut total_harm = 0;
    let mut failures = Vec::new();
    for fixture in &fixtures {
        let actual = run(&fixture.raw, style_of(fixture));
        let pass = actual == fixture.expected;
        let harm = harm(&fixture.raw, &fixture.expected, &actual, &skip);
        total_harm += harm;
        let entry = by_category.entry(&fixture.category).or_default();
        entry.1 += 1;
        if pass {
            entry.0 += 1;
        } else {
            let marker = if harm > 0 {
                format!(" HARM {harm}")
            } else {
                String::new()
            };
            failures.push(format!(
                "[{}{marker}] {}\n    raw:      {}\n    expected: {}\n    actual:   {}",
                fixture.category, fixture.note, fixture.raw, fixture.expected, actual
            ));
        }
    }
    let passed: usize = by_category.values().map(|c| c.0).sum();
    let mut report = format!(
        "Cleanup fixtures: {passed}/{} exact ({:.1}%), harm {total_harm}\n",
        fixtures.len(),
        passed as f64 * 100.0 / fixtures.len() as f64
    );
    for (category, (pass, total)) in &by_category {
        report.push_str(&format!(
            "  {category:<16} {pass:>3}/{total:>3}  {:.0}%\n",
            *pass as f64 * 100.0 / *total as f64
        ));
    }
    println!("{report}{}", failures.join("\n"));
    assert_eq!(total_harm, 0, "the cleanup removed or added content words");
    let must_not_change = by_category
        .get("mustNotChange")
        .copied()
        .unwrap_or_default();
    assert_eq!(
        must_not_change.0, must_not_change.1,
        "a case that must not change changed"
    );
    assert!(
        passed as f64 / fixtures.len() as f64 >= 0.9,
        "fewer than 90 percent of the fixtures match"
    );
}

/// Typical dictations clean in well under two milliseconds each. A debug build
/// is many times slower, so it only gets a loose bound.
#[test]
fn cleanup_is_fast() {
    let samples = [
        "Um, so I was thinking we could, we could move the clinic to Thursday, no wait, Friday afternoon, if that suits everyone.",
        "Hi Aoife, I hope you're well. I've attached the audit results and, you know, we can go through them on Friday. Kind regards, Pádraig.",
        "The patient reports intermittent chest tightness on exertion for three weeks, no radiation, settles with rest. ECG today, bloods including troponin and lipids.",
        "Can we move the Thursday practice meeting to 1 pm? The new nurse starts that morning and I'd like her to sit in.",
    ];
    for sample in samples {
        run(sample, Style::Clean);
    }
    let runs = 200;
    let start = Instant::now();
    for _ in 0..runs {
        for sample in samples {
            run(sample, Style::Clean);
        }
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0 / (runs * samples.len()) as f64;
    println!("Cleanup: {ms:.3} ms per typical dictation");
    let bound = if cfg!(debug_assertions) { 20.0 } else { 2.0 };
    assert!(ms < bound, "{ms:.3} ms per dictation");
}
