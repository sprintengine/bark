//! Words, windows and the decoder, ported line by line from
//! `training/cleanup-tagger/contract.py`. Keep the two in step: the fixture
//! cases in `training/cleanup-tagger/fixtures/decode.json` run against both.

use super::{Action, Cleaned, Thresholds, WordProbabilities, CASES, PUNCTUATION};

/// The marks that the decoder replaces. Anything else at the end of a word
/// (a closing quote, a bracket, a percent sign) stays.
const REPLACED_MARKS: &[char] = &['.', ',', '?', '!', ':', ';', '…'];
const SENTENCE_ENDS: &[&str] = &[".", "?", "!"];

/// Python's `str.split()` splits on the characters for which `isspace()` is
/// true. Those are Unicode's white space plus the four information
/// separators, U+001C to U+001F.
fn is_python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `\w` in a `str` pattern: a letter, a digit or an underscore.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The words of a transcript: `text.split()` in Python.
pub fn words_of(text: &str) -> Vec<&str> {
    text.split(is_python_space)
        .filter(|w| !w.is_empty())
        .collect()
}

/// One whitespace-separated word in four parts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WordParts {
    /// Leading characters that are not letters or digits, such as an opening
    /// quote. A word with no letter or digit at all is all prefix.
    pub prefix: String,
    /// From the first letter or digit to the last.
    pub core: String,
    /// The trailing characters that the decoder keeps: closing quotes,
    /// brackets and the like.
    pub closers: String,
    /// The last of the trailing marks that the decoder replaces
    /// (`. , ? ! : ;` or an ellipsis), or empty.
    pub mark: String,
}

/// `split_word` in contract.py.
pub fn split_word(word: &str) -> WordParts {
    let chars: Vec<char> = word.chars().collect();
    let Some(start) = chars.iter().position(|&c| is_word_char(c)) else {
        return WordParts {
            prefix: word.to_string(),
            ..WordParts::default()
        };
    };
    let end = chars
        .iter()
        .rposition(|&c| is_word_char(c))
        .map_or(start, |i| i + 1);
    let suffix = &chars[end..];
    WordParts {
        prefix: chars[..start].iter().collect(),
        core: chars[start..end].iter().collect(),
        closers: suffix
            .iter()
            .filter(|c| !REPLACED_MARKS.contains(c))
            .collect(),
        mark: suffix
            .iter()
            .rev()
            .find(|c| REPLACED_MARKS.contains(c))
            .map(|c| c.to_string())
            .unwrap_or_default(),
    }
}

/// The punctuation label for a word's own mark. ";" reads as a comma and the
/// ellipsis as a full stop, the nearest labels that the model has.
fn mark_label(mark: &str) -> &'static str {
    match mark {
        ";" | "," => "comma",
        "…" | "." => "period",
        "?" => "question",
        "!" => "exclamation",
        ":" => "colon",
        _ => "none",
    }
}

fn mark_of(label: &str) -> &'static str {
    match label {
        "comma" => ",",
        "period" => ".",
        "question" => "?",
        "exclamation" => "!",
        "colon" => ":",
        "newline" => "\n",
        _ => "",
    }
}

/// `core` with its case changed by `label`: `upper` and `lower` change the
/// first character, `allcaps` every character.
fn apply_case(core: &str, label: &str) -> String {
    let mut chars = core.chars();
    match label {
        "upper" => match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        },
        "lower" => match chars.next() {
            Some(first) => first.to_lowercase().chain(chars).collect(),
            None => String::new(),
        },
        "allcaps" => core.to_uppercase(),
        _ => core.to_string(),
    }
}

/// The index of the first largest value, as Python's
/// `max(range(n), key=row.__getitem__)` picks it.
fn argmax(row: &[f64]) -> usize {
    let mut best = 0;
    for (i, &value) in row.iter().enumerate().skip(1) {
        if value > row[best] {
            best = i;
        }
    }
    best
}

fn max_of(row: &[f64]) -> f64 {
    row[argmax(row)]
}

/// Split a dictation into windows of whole words, given how many tokens each
/// word has. Returns `(first word, end word, owned first word, owned end
/// word)` for each window: every word is owned by exactly one window, the one
/// in which it sits furthest from an edge. A window holds at most
/// `max_tokens` tokens including `[CLS]` and `[SEP]`, and consecutive windows
/// share about `overlap_tokens` tokens.
pub fn windows(
    word_tokens: &[usize],
    max_tokens: usize,
    overlap_tokens: usize,
) -> Vec<(usize, usize, usize, usize)> {
    let budget = max_tokens.saturating_sub(2);
    let n = word_tokens.len();
    if n == 0 {
        return Vec::new();
    }
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    loop {
        let (mut used, mut end) = (0, start);
        while end < n && used + word_tokens[end] <= budget {
            used += word_tokens[end];
            end += 1;
        }
        let end = end.max(start + 1);
        spans.push((start, end));
        if end >= n {
            break;
        }
        // Step back so that about `overlap_tokens` tokens are seen twice.
        let (mut back, mut next) = (0, end);
        while next > start + 1 && back + word_tokens[next - 1] <= overlap_tokens {
            next -= 1;
            back += word_tokens[next];
        }
        start = next;
    }
    let last = spans.len() - 1;
    spans
        .iter()
        .enumerate()
        .map(|(k, &(s, e))| {
            let own_s = if k == 0 { s } else { (s + spans[k - 1].1) / 2 };
            let own_e = if k == last {
                e
            } else {
                (spans[k + 1].0 + e) / 2
            };
            (s, e, own_s, own_e)
        })
        .collect()
}

/// The `input_ids` for words `s..e`, and the index of each word's first
/// token.
pub fn window_input(
    word_ids: &[Vec<u32>],
    s: usize,
    e: usize,
    cls: u32,
    sep: u32,
) -> (Vec<i64>, Vec<usize>) {
    let mut ids = vec![i64::from(cls)];
    let mut first = Vec::with_capacity(e - s);
    for word in &word_ids[s..e] {
        first.push(ids.len());
        ids.extend(word.iter().map(|&id| i64::from(id)));
    }
    ids.push(i64::from(sep));
    (ids, first)
}

/// What the decoder may do besides what contract.py does. `Policy::default()`
/// is contract.py exactly.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Policy {
    /// Which actions may remove words, by `Action` index. A run that holds an
    /// action that is not allowed stays, as an unsure run does.
    pub allowed: [bool; 5],
    /// Words that are kept as they were heard whatever the model says, such
    /// as quoted words. A pinned word ends a run. Empty means none.
    pub pinned: Vec<bool>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            allowed: [true; 5],
            pinned: Vec::new(),
        }
    }
}

impl Policy {
    fn pinned(&self, k: usize) -> bool {
        self.pinned.get(k).copied().unwrap_or(false)
    }
}

/// One word after decoding.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DecodedWord {
    /// The word as it was heard.
    pub word: String,
    /// The word as it was heard, in parts.
    pub heard: WordParts,
    /// The most likely action.
    pub action: Action,
    /// The word goes.
    pub dropped: bool,
    /// The core, with the predicted case when that applied.
    pub core: String,
    /// The mark after the word: the heard one, or the predicted one when that
    /// applied. A predicted line break ends it with "\n".
    pub mark: String,
}

impl DecodedWord {
    /// The predicted mark replaced the heard one.
    pub fn mark_changed(&self) -> bool {
        self.mark != self.heard.mark
    }

    /// The predicted case changed the core.
    pub fn case_changed(&self) -> bool {
        self.core != self.heard.core
    }

    /// The word as contract.py writes it: unchanged when it has no letter or
    /// digit, else its prefix, core, closers and mark.
    pub fn piece(&self) -> String {
        if self.heard.core.is_empty() {
            return self.word.clone();
        }
        format!(
            "{}{}{}{}",
            self.heard.prefix, self.core, self.heard.closers, self.mark
        )
    }
}

/// `decode` in contract.py, with a `Policy` on top, returning what happened
/// to each word rather than the text.
///
/// Deletions are made a run at a time. A run is a stretch of consecutive
/// words whose most likely action is not keep. The run goes only when every
/// word in it has a probability of not being kept of at least the delete
/// threshold, and when it makes sense on its own: a corrected phrase must be
/// followed by its cue inside the run, and a cue needs a corrected phrase
/// before it. A run that would remove every word stays. When a run stays, its
/// words and the word before it keep the marks and case that they were heard
/// with, and the word after it keeps its case, because the predicted marks
/// around the run assumed that it would go. A predicted mark or case replaces
/// the heard one only when its probability reaches its threshold.
pub fn decode(
    words: &[&str],
    probabilities: &[WordProbabilities],
    thresholds: Thresholds,
    policy: &Policy,
) -> Vec<DecodedWord> {
    let n = words.len().min(probabilities.len());
    let parts: Vec<WordParts> = words[..n].iter().map(|w| split_word(w)).collect();
    let actions: Vec<Action> = (0..n)
        .map(|k| {
            if policy.pinned(k) {
                Action::Keep
            } else {
                Action::ALL[argmax(&probabilities[k].action)]
            }
        })
        .collect();
    let mut drop = vec![false; n];
    let mut frozen: Vec<bool> = (0..n).map(|k| policy.pinned(k)).collect();
    let mut frozen_case = frozen.clone();
    let mut i = 0;
    while i < n {
        if actions[i] == Action::Keep || parts[i].core.is_empty() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && actions[j] != Action::Keep && !parts[j].core.is_empty() {
            j += 1;
        }
        let kinds = &actions[i..j];
        let mut ok = (i..j).all(|k| 1.0 - probabilities[k].action[0] >= thresholds.delete);
        if let Some(last_corrected) = kinds.iter().rposition(|&a| a == Action::Corrected) {
            ok = ok && kinds[last_corrected..].contains(&Action::Cue);
        }
        if let Some(first_cue) = kinds.iter().position(|&a| a == Action::Cue) {
            ok = ok && kinds[..first_cue].contains(&Action::Corrected);
        }
        // A run that would leave nothing behind is a misreading.
        if ok && i == 0 && j == n {
            ok = false;
        }
        ok = ok && kinds.iter().all(|&a| policy.allowed[a as usize]);
        for k in i..j {
            drop[k] = ok;
            frozen[k] = !ok;
        }
        if !ok && i > 0 {
            frozen[i - 1] = true;
        }
        if !ok && j < n {
            frozen_case[j] = true;
        }
        i = j;
    }

    (0..n)
        .map(|k| {
            let heard = parts[k].clone();
            let mut core = heard.core.clone();
            let mut mark = heard.mark.clone();
            if !drop[k] && !heard.core.is_empty() && !frozen[k] {
                let p = &probabilities[k].punctuation;
                let label = PUNCTUATION[argmax(p)];
                if max_of(p) >= thresholds.punctuation && label != mark_label(&mark) {
                    mark = if label == "newline" {
                        let end = if SENTENCE_ENDS.contains(&mark.as_str()) {
                            mark.clone()
                        } else {
                            ".".to_string()
                        };
                        end + "\n"
                    } else {
                        mark_of(label).to_string()
                    };
                }
                if !frozen_case[k] {
                    let p = &probabilities[k].case;
                    if max_of(p) >= thresholds.case {
                        core = apply_case(&core, CASES[argmax(p)]);
                    }
                }
            }
            DecodedWord {
                word: words[k].to_string(),
                heard,
                action: actions[k],
                dropped: drop[k],
                core,
                mark,
            }
        })
        .collect()
}

/// The text of decoded words, as contract.py joins them: a space between
/// words except after a line break, and no line break at the end.
pub(crate) fn render(decoded: &[DecodedWord]) -> String {
    let mut text = String::new();
    for word in decoded.iter().filter(|w| !w.dropped) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push(' ');
        }
        text.push_str(&word.piece());
    }
    text.trim_end_matches('\n').to_string()
}

/// `decode` in contract.py: the text and the removed words, for words that
/// were already labelled.
pub fn clean_with(
    words: &[&str],
    probabilities: &[WordProbabilities],
    thresholds: Thresholds,
) -> Cleaned {
    let decoded = decode(words, probabilities, thresholds, &Policy::default());
    Cleaned {
        text: render(&decoded),
        removed: decoded
            .iter()
            .filter(|w| w.dropped)
            .map(|w| w.word.clone())
            .collect(),
    }
}
