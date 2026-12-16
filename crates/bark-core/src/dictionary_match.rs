//! The dictionary stage: a term from the user's dictionary is written the way
//! the user spells it when the words heard are that term or one of its listed
//! misspellings (`shared/cleanup-conformance/README.md`, "Stage 1").
//!
//! A run of words matches a term in one of three ways, strongest first. An
//! exact match is a listed misspelling, or the term itself in any case when the
//! term is long enough. A joined match has the same letters and digits as the
//! term ("tide well" for "Tidewell", "siobhan" for "Siobhán"). A close match is
//! near the term in spelling, or for English in sound (`phonetic_key`), within
//! the corpus thresholds. The thresholds keep ordinary words out: one word has
//! to be close to a term of at least eight letters in both spelling and sound.

use serde::{Deserialize, Serialize};

use crate::lexicon;
use crate::text::{self, Token};
use crate::transcript_cleanup::{self, is_code_like, StageOptions};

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
    let matcher = Matcher::new(&options.dictionary, options.is_english());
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
    options: &StageOptions,
) -> Vec<transcript_cleanup::PositionedEdit> {
    Matcher::new(&options.dictionary, options.is_english()).apply(tokens)
}

struct Entry {
    term: String,
    /// The term's words in lowercase, joined with single spaces.
    lower: String,
    normal: String,
    /// The number of characters in `normal`.
    normal_length: usize,
    key: String,
    misspellings: Vec<String>,
}

struct Matcher {
    entries: Vec<Entry>,
    longest: usize,
    english: bool,
}

/// The kinds of match, strongest first (`shared/cleanup-conformance/README.md`,
/// "Matching, in order of strength").
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Strength {
    Exact,
    Joined,
    Close,
}

/// One way that a run of words can match an entry, for ranking.
struct Candidate {
    strength: Strength,
    /// The distance as a fraction of the longer normal form, in thousandths.
    ratio: usize,
    length: usize,
    entry: usize,
    possessive: String,
    /// The run is already written exactly as the term, so nothing changes.
    written: bool,
}

impl Candidate {
    /// Whether this candidate beats `other`: the stronger kind, then the lower
    /// ratio, then the longer run, then the entry that comes first.
    fn beats(&self, other: &Candidate) -> bool {
        (
            self.strength,
            self.ratio,
            std::cmp::Reverse(self.length),
            self.entry,
        ) < (
            other.strength,
            other.ratio,
            std::cmp::Reverse(other.length),
            other.entry,
        )
    }
}

fn words_lower(text: &str) -> String {
    text::tokenize(text)
        .iter()
        .map(|t| t.lower().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Matcher {
    fn new(dictionary: &[DictionaryEntry], english: bool) -> Self {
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
                let normal = normal_form(&term);
                Entry {
                    lower: words_lower(&term),
                    normal_length: normal.chars().count(),
                    normal,
                    key: phonetic_key(&term),
                    term,
                    misspellings,
                }
            })
            .collect();
        Self {
            entries,
            longest,
            english,
        }
    }

    fn apply(&self, tokens: &mut Vec<Token>) -> Vec<transcript_cleanup::PositionedEdit> {
        let mut edits = Vec::new();
        let mut sequence = 0;
        let mut i = 0;
        while i < tokens.len() {
            let Some(found) = self.best_match(tokens, i) else {
                i += 1;
                continue;
            };
            if found.written {
                i += found.length;
                continue;
            }
            let end = i + found.length - 1;
            let removed = text::join(&tokens[i..=end]);
            let mut token = tokens[i].clone();
            token.set_core(format!(
                "{}{}",
                self.entries[found.entry].term, found.possessive
            ));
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
        edits
    }

    /// The best match of a run that starts at word `i`, if any.
    fn best_match(&self, tokens: &[Token], i: usize) -> Option<Candidate> {
        let mut best: Option<Candidate> = None;
        let mut offer = |candidate: Candidate| {
            if best.as_ref().is_none_or(|b| candidate.beats(b)) {
                best = Some(candidate);
            }
        };
        for length in 1..=self.longest.min(tokens.len() - i) {
            let run = &tokens[i..i + length];
            if !run_is_candidate(run) {
                break;
            }
            let written = text::join_cores(run);
            if let Some(entry) = self.entries.iter().position(|e| e.term == written) {
                offer(Candidate {
                    strength: Strength::Exact,
                    ratio: 0,
                    length,
                    entry,
                    possessive: String::new(),
                    written: true,
                });
                continue;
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
            let normal = normal_form(&joined);
            // The joined and close matches never take a run that starts or
            // ends with a function word ("in sight"), or that has a word of
            // code in it.
            let inexact_allowed = !run.iter().any(|t| is_code_like(t.core()))
                && (length == 1
                    || !(lexicon::is_function_word(&words[0])
                        || lexicon::is_function_word(&words[length - 1])));
            let mut key: Option<String> = None;
            for (index, entry) in self.entries.iter().enumerate() {
                let exact = entry.misspellings.contains(&joined)
                    || (entry.lower == joined && entry.normal_length >= MIN_TERM_LENGTH);
                let strength = if exact {
                    Some(Strength::Exact)
                } else if inexact_allowed
                    && entry.normal_length >= MIN_TERM_LENGTH
                    && !is_plural_of(&normal, &entry.normal)
                {
                    if normal == entry.normal {
                        Some(Strength::Joined)
                    } else if self.is_close(&normal, &joined, length, entry, &mut key) {
                        Some(Strength::Close)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let Some(strength) = strength else {
                    continue;
                };
                offer(Candidate {
                    strength,
                    ratio: ratio_rank(&normal, &entry.normal),
                    length,
                    entry: index,
                    possessive: possessive.clone(),
                    written: false,
                });
            }
        }
        best
    }

    /// The close match: one word of a long term that is close in spelling and
    /// sound, or two to four words that are close in spelling, or in sound for
    /// English. `key` caches the run's phonetic key.
    fn is_close(
        &self,
        normal: &str,
        joined: &str,
        length: usize,
        entry: &Entry,
        key: &mut Option<String>,
    ) -> bool {
        if length > 4 || normal.is_empty() {
            return false;
        }
        let run_length = normal.chars().count();
        let longer = run_length.max(entry.normal_length);
        // The distance is at least the difference in length, so most terms
        // are ruled out before the distance is computed.
        if run_length.abs_diff(entry.normal_length) * 5 > longer * 2 {
            return false;
        }
        let mut key_matches = || key.get_or_insert_with(|| phonetic_key(joined)) == &entry.key;
        let distance = || {
            let a: Vec<char> = normal.chars().collect();
            let b: Vec<char> = entry.normal.chars().collect();
            levenshtein(&a, &b)
        };
        if length == 1 {
            // Only long terms are far enough from every ordinary word, and
            // sound alone never joins one word to a term.
            return entry.normal_length >= 8 && distance() * 5 < longer && key_matches();
        }
        let distance = distance();
        distance * 5 < longer || (self.english && distance * 5 <= longer * 2 && key_matches())
    }
}

/// The run is the term's plural: its normal form is the term's plus "s" or
/// "es", and the term does not end in "s" itself.
fn is_plural_of(run: &str, term: &str) -> bool {
    !term.ends_with('s')
        && run
            .strip_prefix(term)
            .is_some_and(|rest| rest == "s" || rest == "es")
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
    fn joins_split_words_and_matches_close_spellings() {
        let o = options(&[("Tidewell", &[]), ("Quorvantis", &[]), ("Kwikbase", &[])]);
        assert_eq!(
            apply_dictionary("move tide well's logs", &o),
            "move Tidewell's logs"
        );
        assert_eq!(
            apply_dictionary("we run quorvantes", &o),
            "we run Quorvantis"
        );
        assert_eq!(
            apply_dictionary("back up quick base", &o),
            "back up Kwikbase"
        );
        // Sound is English only.
        let mut german = o.clone();
        german.language = "de".into();
        assert_eq!(
            apply_dictionary("back up quick base", &german),
            "back up quick base"
        );
    }

    #[test]
    fn ordinary_words_stay() {
        let o = options(&[
            ("Insight", &[]),
            ("Pontainer", &[]),
            ("Datahound", &[]),
            ("Hypercube", &[]),
        ]);
        for text in [
            "it's in sight now",
            "the container started",
            "the data hounds are fine",
            "open hyper cube2 now",
        ] {
            assert_eq!(apply_dictionary(text, &o), text);
        }
    }

    #[test]
    fn the_longer_written_term_wins() {
        let o = options(&[("Klaud", &[]), ("Klaud Kode", &[])]);
        assert_eq!(
            apply_dictionary("Klaud kode is fast", &o),
            "Klaud Kode is fast"
        );
        assert_eq!(apply_dictionary("Klaud is fast", &o), "Klaud is fast");
    }

    #[test]
    fn a_line_without_a_match_is_left_byte_for_byte() {
        let o = options(&[("Amoxicillin", &[])]);
        let text = "two  spaces\n\nand amoxicillin";
        assert_eq!(apply_dictionary(text, &o), "two  spaces\n\nand Amoxicillin");
    }
}
