//! The dictionary stage: a term from the user's dictionary is written the way
//! the user spells it when the words heard are that term or one of its listed
//! misspellings (`shared/cleanup-conformance/README.md`, "Stage 1").
//!
//! Only exact matching is built. The joined and close matches that the corpus
//! describes ("tide well" for "Tidewell") are not built yet, so their cases are
//! expected failures in the corpus test. `phonetic_key` is built, because the
//! close match will need it.

use serde::{Deserialize, Serialize};

use crate::lexicon;
use crate::text::{self, Token};
use crate::transcript_cleanup::{self, StageOptions};

/// A term in the user's dictionary and the ways that the speech model has
/// been seen to misspell it.
#[derive(Clone, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct DictionaryEntry {
    pub term: String,
    #[serde(default)]
    pub misspellings: Vec<String>,
}

impl DictionaryEntry {
    pub fn new(term: &str) -> Self {
        Self {
            term: term.to_string(),
            misspellings: Vec::new(),
        }
    }
}

/// The shortest normal form that an exact match ignores case for. "it" never
/// becomes "IT".
const MIN_TERM_LENGTH: usize = 4;

/// Writes the user's dictionary terms into `text`. Lines that nothing matched
/// come back byte for byte.
pub fn apply_dictionary(text: &str, options: &StageOptions) -> String {
    let matcher = Matcher::new(&options.dictionary);
    if matcher.entries.is_empty() {
        return text.to_string();
    }
    let mut lines = transcript_cleanup::lines(text);
    for line in lines.iter_mut() {
        let edits = matcher.apply(&mut line.tokens);
        line.edits.extend(edits);
    }
    transcript_cleanup::rebuild(text, &lines)
}

/// The dictionary stage on the tokens of one line, recording an edit for each
/// replacement. The pipeline uses it so that the dictionary edits join the
/// cleanup's.
pub(crate) fn apply_to_tokens(
    tokens: &mut Vec<Token>,
    dictionary: &[DictionaryEntry],
) -> Vec<transcript_cleanup::PositionedEdit> {
    Matcher::new(dictionary).apply(tokens)
}

struct Entry {
    term: String,
    /// The term's words in lowercase, joined with single spaces.
    lower: String,
    normal: String,
    misspellings: Vec<String>,
}

struct Matcher {
    entries: Vec<Entry>,
    longest: usize,
}

fn words_lower(text: &str) -> String {
    text::tokenize(text)
        .iter()
        .map(|t| t.lower().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Matcher {
    fn new(dictionary: &[DictionaryEntry]) -> Self {
        let mut longest = 4;
        let entries: Vec<Entry> = dictionary
            .iter()
            .filter(|e| !e.term.trim().is_empty())
            .map(|e| {
                let term = e.term.trim().to_string();
                let misspellings: Vec<String> = e
                    .misspellings
                    .iter()
                    .map(|m| words_lower(m))
                    .filter(|m| !m.is_empty())
                    .collect();
                for words in std::iter::once(term.split_whitespace().count())
                    .chain(misspellings.iter().map(|m| m.split(' ').count()))
                {
                    longest = longest.max(words);
                }
                Entry {
                    lower: words_lower(&term),
                    normal: normal_form(&term),
                    term,
                    misspellings,
                }
            })
            .collect();
        Self { entries, longest }
    }

    fn apply(&self, tokens: &mut Vec<Token>) -> Vec<transcript_cleanup::PositionedEdit> {
        let mut edits = Vec::new();
        let mut sequence = 0;
        let mut i = 0;
        while i < tokens.len() {
            match self.best_match(tokens, i) {
                Some(Found::Written(length)) => i += length,
                Some(Found::Replace {
                    length,
                    entry,
                    possessive,
                }) => {
                    let end = i + length - 1;
                    let removed = text::join(&tokens[i..=end]);
                    let mut token = tokens[i].clone();
                    token.set_core(format!("{}{}", self.entries[entry].term, possessive));
                    token.trail = tokens[end].trail.clone();
                    let inserted = token.text();
                    let origin = token.origin;
                    tokens.splice(i..=end, [token]);
                    sequence += 1;
                    edits.push(transcript_cleanup::PositionedEdit {
                        position: origin,
                        sequence,
                        edit: transcript_cleanup::CleanupEdit::new(
                            transcript_cleanup::EditKind::Vocabulary,
                            &removed,
                            &inserted,
                        ),
                    });
                    i += 1;
                }
                None => i += 1,
            }
        }
        edits
    }

    /// The strongest match of a run that starts at word `i`: the lowest ratio,
    /// then the longest run, then the entry that comes first.
    fn best_match(&self, tokens: &[Token], i: usize) -> Option<Found> {
        // The rank, the run's length, the entry and the possessive.
        let mut best: Option<(usize, usize, usize, String)> = None;
        for length in 1..=self.longest.min(tokens.len() - i) {
            let run = &tokens[i..i + length];
            if !run_is_candidate(run) {
                break;
            }
            let written = text::join_cores(run);
            if self.entries.iter().any(|e| e.term == written) {
                return Some(Found::Written(length));
            }
            let mut words: Vec<String> = run.iter().map(|t| t.lower().to_string()).collect();
            let mut possessive = String::new();
            let last_core = run[length - 1].core();
            for ending in ["'s", "’s"] {
                if last_core.len() > ending.len() && last_core.ends_with(ending) {
                    possessive = ending.to_string();
                    let last = words.len() - 1;
                    let keep = words[last].len() - 2;
                    words[last].truncate(keep);
                    break;
                }
            }
            let joined = words.join(" ");
            for (index, entry) in self.entries.iter().enumerate() {
                let exact = entry.misspellings.contains(&joined)
                    || (entry.lower == joined && entry.normal.chars().count() >= MIN_TERM_LENGTH);
                if !exact {
                    continue;
                }
                let rank = ratio_rank(&normal_form(&joined), &entry.normal);
                let better = match &best {
                    None => true,
                    Some((r, l, _, _)) => rank < *r || (rank == *r && length > *l),
                };
                if better {
                    best = Some((rank, length, index, possessive.clone()));
                }
            }
        }
        best.map(|(_, length, entry, possessive)| Found::Replace {
            length,
            entry,
            possessive,
        })
    }
}

enum Found {
    /// The run is already written exactly as a term.
    Written(usize),
    Replace {
        length: usize,
        entry: usize,
        possessive: String,
    },
}

/// Only the first word of a run may have leading punctuation and only the last
/// may have trailing punctuation, and a run never crosses a line break.
fn run_is_candidate(run: &[Token]) -> bool {
    run.iter().enumerate().all(|(k, t)| {
        !t.is_punctuation_only()
            && (k == 0 || (t.lead.is_empty() && t.break_before == 0))
            && (k + 1 == run.len() || t.trail.is_empty())
    })
}

/// The distance between two normal forms as a fraction of the longer one, in
/// thousandths, for ranking matches.
fn ratio_rank(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let longer = a.len().max(b.len()).max(1);
    levenshtein(&a, &b) * 1000 / longer
}

pub(crate) fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            current.push(
                (previous[j + 1] + 1)
                    .min(current[j] + 1)
                    .min(previous[j] + cost),
            );
        }
        previous = current;
    }
    previous[b.len()]
}

fn fold(c: char) -> char {
    lexicon::DIACRITIC_FOLDING
        .iter()
        .find(|(from, _)| from.starts_with(c))
        .and_then(|(_, to)| to.chars().next())
        .unwrap_or(c)
}

/// The normal form of a text: lowercase, diacritics folded, only letters and
/// digits. "Tide-well" and "tide well" are both `tidewell`.
pub fn normal_form(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(fold)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// A simplified Soundex that codes every letter and has no length limit
/// (`shared/cleanup-conformance/README.md`, "The phonetic key"). "cloud" and
/// "Klaud" are both `243`.
pub fn phonetic_key(text: &str) -> String {
    let letters: String = text
        .chars()
        .flat_map(char::to_lowercase)
        .map(fold)
        .filter(char::is_ascii_lowercase)
        .collect();
    let mut letters = letters.as_str();
    for prefix in ["kn", "gn", "pn", "wr", "ps"] {
        if letters.starts_with(prefix) {
            letters = &letters[1..];
            break;
        }
    }
    let letters = match letters.get(..1) {
        Some(first) => format!("{first}{}", letters[1..].replace("gh", "")),
        None => return String::new(),
    };
    let codes: Vec<char> = letters
        .chars()
        .filter_map(|c| match c {
            'b' | 'f' | 'p' | 'v' => Some('1'),
            'c' | 'g' | 'j' | 'k' | 'q' | 's' | 'x' | 'z' => Some('2'),
            'd' | 't' => Some('3'),
            'l' => Some('4'),
            'm' | 'n' => Some('5'),
            'r' => Some('6'),
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' => Some('0'),
            _ => None,
        })
        .collect();
    let mut collapsed: Vec<char> = Vec::new();
    for code in codes {
        if collapsed.last() != Some(&code) {
            collapsed.push(code);
        }
    }
    collapsed
        .iter()
        .enumerate()
        .filter(|(i, c)| **c != '0' || *i == 0)
        .map(|(_, c)| *c)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(dictionary: &[(&str, &[&str])]) -> StageOptions {
        StageOptions {
            language: "en".into(),
            dictionary: dictionary
                .iter()
                .map(|(term, misspellings)| DictionaryEntry {
                    term: term.to_string(),
                    misspellings: misspellings.iter().map(|m| m.to_string()).collect(),
                })
                .collect(),
            ..StageOptions::default()
        }
    }

    #[test]
    fn phonetic_keys_follow_the_corpus_examples() {
        assert_eq!(phonetic_key("Quorvantis"), "261532");
        assert_eq!(phonetic_key("cloud"), "243");
        assert_eq!(phonetic_key("Klaud"), "243");
        assert_eq!(phonetic_key("ullama"), "045");
        assert_eq!(phonetic_key("llama"), "45");
        assert_eq!(phonetic_key("night"), phonetic_key("nite"));
        assert_eq!(phonetic_key("--"), "");
    }

    #[test]
    fn writes_terms_and_misspellings() {
        let o = options(&[
            ("Amoxicillin", &[]),
            ("RocketDeck", &["rocket deck"]),
            ("IT", &[]),
        ]);
        assert_eq!(
            apply_dictionary("take amoxicillin daily.", &o),
            "take Amoxicillin daily."
        );
        assert_eq!(
            apply_dictionary("the rocket deck's board", &o),
            "the RocketDeck's board"
        );
        assert_eq!(apply_dictionary("is it on", &o), "is it on");
        assert_eq!(apply_dictionary("Ask IT now", &o), "Ask IT now");
    }

    #[test]
    fn a_line_without_a_match_is_left_byte_for_byte() {
        let o = options(&[("Amoxicillin", &[])]);
        let text = "two  spaces\n\nand amoxicillin";
        assert_eq!(apply_dictionary(text, &o), "two  spaces\n\nand Amoxicillin");
    }
}
