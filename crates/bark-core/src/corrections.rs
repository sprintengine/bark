//! The user's corrections and snippets. A correction replaces a phrase that
//! the speech model gets wrong ("fair spoken" with "Fairspoken"). A snippet
//! expands a spoken trigger into longer text ("my email" into an address).
//! Both run after the cleanup, on the cleaned words.

use crate::dictionary_match::DictionaryEntry;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Correction {
    pub enabled: bool,
    pub from: String,
    pub to: String,
    pub case_sensitive: bool,
    /// Only whole words and phrases are replaced, never part of a word.
    pub whole_phrase: bool,
    /// The speech models that the correction applies to. Empty means every
    /// model. A learned correction only fixes the models that made the
    /// mishearing, because another model may hear the phrase correctly.
    pub models: Vec<String>,
}

impl Correction {
    pub fn applies_to(&self, speech_model: &str) -> bool {
        self.enabled && (self.models.is_empty() || self.models.iter().any(|m| m == speech_model))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snippet {
    pub enabled: bool,
    pub trigger: String,
    pub expansion: String,
}

/// Applies the enabled corrections for `speech_model` in order. It returns the
/// text and how many replacements were made.
pub fn apply_corrections(
    text: &str,
    corrections: &[Correction],
    speech_model: &str,
) -> (String, usize) {
    let mut text = text.to_string();
    let mut count = 0;
    for correction in corrections.iter().filter(|c| c.applies_to(speech_model)) {
        let (next, n) = replace_phrase(
            &text,
            correction.from.trim(),
            correction.to.trim(),
            correction.case_sensitive,
            correction.whole_phrase,
        );
        text = next;
        count += n;
    }
    (text, count)
}

/// Expands the enabled snippets, matching each trigger as a whole phrase in
/// any case.
pub fn expand_snippets(text: &str, snippets: &[Snippet]) -> (String, usize) {
    let mut text = text.to_string();
    let mut count = 0;
    for snippet in snippets.iter().filter(|s| s.enabled) {
        let (next, n) = replace_phrase(
            &text,
            snippet.trigger.trim(),
            &snippet.expansion,
            false,
            true,
        );
        text = next;
        count += n;
    }
    (text, count)
}

/// The dictionary that the dictionary stage is given: each vocabulary term is
/// an entry, and each correction for `speech_model` whose target is a term
/// adds its source as a misspelling of that term
/// (`shared/cleanup-conformance/README.md`, "Options").
pub fn dictionary(
    vocabulary: &[String],
    corrections: &[Correction],
    speech_model: &str,
) -> Vec<DictionaryEntry> {
    let mut entries: Vec<DictionaryEntry> = Vec::new();
    for term in vocabulary
        .iter()
        .map(|t| t.trim())
        .filter(|t| t.chars().any(char::is_alphanumeric))
    {
        if entries.iter().all(|e| e.term != term) {
            entries.push(DictionaryEntry::new(term));
        }
    }
    for correction in corrections.iter().filter(|c| c.applies_to(speech_model)) {
        let (from, to) = (correction.from.trim(), correction.to.trim());
        if from.is_empty() {
            continue;
        }
        if let Some(entry) = entries.iter_mut().find(|e| e.term == to) {
            if !entry.misspellings.iter().any(|m| m == from) {
                entry.misspellings.push(from.to_string());
            }
        }
    }
    entries
}

/// Replaces every occurrence of `from` with `to`. Without `case_sensitive`,
/// letters match in any case, in any script. With `whole_phrase`, a match must
/// not have a letter, a digit or "_" right before or after it. It returns the
/// text and the number of replacements.
pub fn replace_phrase(
    text: &str,
    from: &str,
    to: &str,
    case_sensitive: bool,
    whole_phrase: bool,
) -> (String, usize) {
    if text.is_empty() || from.is_empty() {
        return (text.to_string(), 0);
    }
    let needle: Vec<char> = from.chars().collect();
    let mut output = String::with_capacity(text.len());
    let mut emit = 0;
    let mut count = 0;
    let mut search = 0;
    while search < text.len() {
        let Some(end) = match_at(text, search, &needle, case_sensitive) else {
            search += text[search..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        if whole_phrase && !is_phrase_boundary(text, search, end) {
            search += text[search..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        output.push_str(&text[emit..search]);
        output.push_str(to);
        emit = end;
        search = end;
        count += 1;
    }
    if count == 0 {
        return (text.to_string(), 0);
    }
    output.push_str(&text[emit..]);
    (output, count)
}

/// Where a match of `needle` that starts at byte `start` ends.
fn match_at(text: &str, start: usize, needle: &[char], case_sensitive: bool) -> Option<usize> {
    let mut chars = text[start..].char_indices();
    for want in needle {
        let (_, got) = chars.next()?;
        let same = if case_sensitive {
            got == *want
        } else {
            got == *want || got.to_lowercase().eq(want.to_lowercase())
        };
        if !same {
            return None;
        }
    }
    Some(
        chars
            .next()
            .map_or(text.len(), |(offset, _)| start + offset),
    )
}

fn is_phrase_boundary(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn correction(from: &str, to: &str) -> Correction {
        Correction {
            enabled: true,
            from: from.into(),
            to: to.into(),
            case_sensitive: false,
            whole_phrase: true,
            models: Vec::new(),
        }
    }

    #[test]
    fn corrections_replace_whole_phrases_in_any_case() {
        assert_eq!(
            apply_corrections(
                "Open fair spoken settings.",
                &[correction("fair spoken", "Fairspoken")],
                "m"
            ),
            ("Open Fairspoken settings.".to_string(), 1)
        );
        assert_eq!(
            apply_corrections(
                "The app maps happen.",
                &[correction("app", "application")],
                "m"
            )
            .0,
            "The application maps happen."
        );
        assert_eq!(
            replace_phrase("ÉCOLE école", "école", "School", false, true).0,
            "School School"
        );
        assert_eq!(
            replace_phrase("Toury toury", "toury", "Tauri", true, true).0,
            "Toury Tauri"
        );
        assert_eq!(
            replace_phrase("rewrite", "write", "draft", false, false).0,
            "redraft"
        );
    }

    #[test]
    fn scoped_corrections_only_fix_their_models() {
        let mut scoped = correction("cloud code", "Claude Code");
        scoped.models = vec!["parakeet-tdt-0.6b-v2".into()];
        let list = [scoped];
        assert_eq!(
            apply_corrections("Ask cloud code.", &list, "parakeet-tdt-0.6b-v2").0,
            "Ask Claude Code."
        );
        assert_eq!(
            apply_corrections("Ask cloud code.", &list, "parakeet-tdt-0.6b-v3").0,
            "Ask cloud code."
        );
    }

    #[test]
    fn snippets_expand_and_disabled_ones_do_not() {
        let mut snippet = Snippet {
            enabled: true,
            trigger: "my email".into(),
            expansion: "jane@example.com".into(),
        };
        assert_eq!(
            expand_snippets(
                "Send it to my email please.",
                std::slice::from_ref(&snippet)
            ),
            ("Send it to jane@example.com please.".to_string(), 1)
        );
        snippet.enabled = false;
        assert_eq!(
            expand_snippets("Send it to my email please.", &[snippet]).1,
            0
        );
    }

    #[test]
    fn corrections_to_a_term_become_its_misspellings() {
        let entries = dictionary(
            &["Klaud Kode".to_string(), "Tidewell".to_string()],
            &[
                correction("cloud code", "Klaud Kode"),
                correction("foo", "bar"),
            ],
            "m",
        );
        assert_eq!(entries[0].misspellings, vec!["cloud code".to_string()]);
        assert!(entries[1].misspellings.is_empty());
    }
}
