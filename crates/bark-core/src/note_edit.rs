//! Simple edit commands for the composer under a dictation, where the user
//! corrects what was typed: "change X to Y", "replace X with Y", "delete X",
//! and "add Y at the end" or "at the start". A command gives nothing when it
//! is not one of these, or when X is not in the text exactly once ("delete it"
//! in a text with three "it"s is ambiguous). The composer then treats what was
//! typed as a note instead.

use crate::text;
use crate::transcript_cleanup::{self, CleanupEdit, EditKind};

/// The text after a command, and what the command changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteEditResult {
    pub text: String,
    pub edits: Vec<CleanupEdit>,
}

/// The first words that start a command.
pub const VERBS: &[&str] = &[
    "change", "replace", "swap", "correct", "delete", "remove", "cut", "add", "append", "put",
];

fn first_word(s: &str) -> Option<String> {
    s.split_whitespace().next().map(|w| {
        w.to_lowercase()
            .trim_matches(|c: char| c.is_ascii_punctuation())
            .to_string()
    })
}

/// What the composer typed is a command rather than an edited copy of `text`:
/// it starts with a command verb that `text` itself does not start with, and
/// it applies.
pub fn command(typed: &str, text: &str) -> Option<NoteEditResult> {
    let verb = first_word(typed)?;
    if !VERBS.contains(&verb.as_str()) || first_word(text).as_deref() == Some(verb.as_str()) {
        return None;
    }
    apply(typed, text)
}

pub fn apply(command: &str, text: &str) -> Option<NoteEditResult> {
    let c = command.trim().trim_end_matches(['.', '!']);
    // Every prefix and suffix below is ASCII, so lowercasing only the ASCII
    // letters keeps the byte offsets of `lower` and `c` the same.
    let lower = c.to_ascii_lowercase();
    for (verb, joiner) in [
        ("change ", " to "),
        ("replace ", " with "),
        ("swap ", " for "),
        ("correct ", " to "),
    ] {
        if lower.starts_with(verb) {
            return substitute(&c[verb.len()..], joiner, text);
        }
    }
    for verb in ["delete ", "remove ", "cut "] {
        if lower.starts_with(verb) {
            let target = unquote(&c[verb.len()..]);
            if target.is_empty() {
                return None;
            }
            return replace(target, "", text);
        }
    }
    for verb in ["add ", "append ", "put "] {
        if !lower.starts_with(verb) {
            continue;
        }
        let rest = &c[verb.len()..];
        let rest_lower = rest.to_ascii_lowercase();
        for suffix in [
            " at the end",
            " to the end",
            " on the end",
            " at the bottom",
        ] {
            if rest_lower.ends_with(suffix) {
                return append(unquote(&rest[..rest.len() - suffix.len()]), text, false);
            }
        }
        for suffix in [
            " at the start",
            " at the beginning",
            " to the start",
            " at the top",
        ] {
            if rest_lower.ends_with(suffix) {
                return append(unquote(&rest[..rest.len() - suffix.len()]), text, true);
            }
        }
        if verb == "append " {
            return append(unquote(rest), text, false);
        }
    }
    None
}

/// "change go to the shop to go to the cafe": the split whose left side is in
/// the text, trying the longest left side first.
fn substitute(rest: &str, joiner: &str, text: &str) -> Option<NoteEditResult> {
    let lower = rest.to_ascii_lowercase();
    let mut search_end = lower.len();
    while let Some(at) = lower[..search_end].rfind(joiner) {
        let from = unquote(&rest[..at]);
        let to = unquote(&rest[at + joiner.len()..]);
        if !from.is_empty() && !to.is_empty() {
            if let Some(result) = replace(from, to, text) {
                return Some(result);
            }
        }
        search_end = at;
    }
    None
}

/// The end of a case-insensitive match of `needle` that starts at byte
/// `start` of `text`.
fn match_at(text: &str, start: usize, needle: &[char]) -> Option<usize> {
    let mut chars = text[start..].char_indices();
    for want in needle {
        let (_, got) = chars.next()?;
        if got != *want && !got.to_lowercase().eq(want.to_lowercase()) {
            return None;
        }
    }
    Some(
        chars
            .next()
            .map_or(text.len(), |(offset, _)| start + offset),
    )
}

/// The one whole-phrase, case-insensitive occurrence of `from` replaced or
/// removed. A capital stays where the old words had one, and spacing and
/// punctuation are tidied after a removal.
fn replace(from: &str, to: &str, text: &str) -> Option<NoteEditResult> {
    let needle: Vec<char> = from.chars().collect();
    let is_word = |c: char| c.is_alphanumeric();
    let mut matches: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let step = text[start..].chars().next().map_or(1, char::len_utf8);
        let before_ok = !text[..start].chars().next_back().is_some_and(is_word);
        if let Some(end) = before_ok.then(|| match_at(text, start, &needle)).flatten() {
            if !text[end..].chars().next().is_some_and(is_word) {
                matches.push((start, end));
                start = end.max(start + step);
                continue;
            }
        }
        start += step;
    }
    let [(at, end)] = matches[..] else {
        return None;
    };
    let old = &text[at..end];
    let mut new = to.to_string();
    if old.chars().next().is_some_and(char::is_uppercase)
        && new.chars().next().is_some_and(char::is_lowercase)
    {
        new = capitalised(&new);
    }
    let mut out = format!("{}{}{}", &text[..at], new, &text[end..]);
    if to.is_empty() {
        out = tidy_after_removal(&out, at == 0);
    }
    Some(NoteEditResult {
        text: out,
        edits: vec![CleanupEdit::new(EditKind::SelfCorrection, old, &new)],
    })
}

fn append(addition: &str, text: &str, at_start: bool) -> Option<NoteEditResult> {
    let add = addition.trim_matches([' ', '\t']);
    if add.is_empty() {
        return None;
    }
    let base = text.trim();
    let next = if at_start || base.chars().last().is_none_or(|c| ".?!".contains(c)) {
        capitalised(add)
    } else {
        add.to_string()
    };
    let joined = match (base.is_empty(), at_start) {
        (true, _) => next.clone(),
        (false, true) => format!("{next} {base}"),
        (false, false) => format!("{base} {next}"),
    };
    Some(NoteEditResult {
        text: joined,
        edits: vec![CleanupEdit::new(EditKind::SelfCorrection, "", &next)],
    })
}

fn capitalised(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => first.to_uppercase().chain(chars).collect(),
        _ => s.to_string(),
    }
}

fn unquote(s: &str) -> &str {
    s.trim_matches([' ', '\t', '"', '\'', '“', '”', '‘', '’'])
}

/// Collapses the double spaces and the stranded punctuation that a removal
/// leaves, and gives the text its capital back when the removed words began
/// it. Casing elsewhere is left as it was.
fn tidy_after_removal(text: &str, removed_at_start: bool) -> String {
    let mut tokens = text::tokenize(text);
    for token in &mut tokens {
        if token.trail.chars().count() > 1 {
            token.trail = transcript_cleanup::tidy_trail(&token.trail);
        }
    }
    if removed_at_start {
        if let Some(first) = tokens.first_mut() {
            first.capitalise();
        }
    }
    text::render(&tokens, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applied(command: &str, text: &str) -> Option<String> {
        apply(command, text).map(|r| r.text)
    }

    #[test]
    fn change_and_replace() {
        assert_eq!(
            applied("change Tuesday to Wednesday", "See you Tuesday.").as_deref(),
            Some("See you Wednesday.")
        );
        assert_eq!(
            applied("Replace \"the shop\" with the cafe.", "Meet at the shop.").as_deref(),
            Some("Meet at the cafe.")
        );
        let r = apply(
            "change go to the shop to go to the cafe",
            "I need to go to the shop later.",
        )
        .unwrap();
        assert_eq!(r.text, "I need to go to the cafe later.");
        assert_eq!(
            r.edits,
            vec![CleanupEdit::new(
                EditKind::SelfCorrection,
                "go to the shop",
                "go to the cafe"
            )]
        );
        // A capital stays a capital.
        assert_eq!(
            applied("change thanks to cheers", "Thanks, Niamh.").as_deref(),
            Some("Cheers, Niamh.")
        );
        assert_eq!(applied("change Friday to Monday", "See you Tuesday."), None);
    }

    #[test]
    fn ambiguous_targets_are_left_alone() {
        assert_eq!(
            applied("delete it", "Put it on the desk and leave it there."),
            None
        );
        assert_eq!(applied("change 3 to 4", "Room 3 at 3 pm."), None);
        assert_eq!(
            applied("change room 3 to room 4", "Room 3 at 3 pm.").as_deref(),
            Some("Room 4 at 3 pm.")
        );
        // A delete in lowercase text keeps it lowercase.
        assert_eq!(
            applied("delete really", "the getUserName call is really slow").as_deref(),
            Some("the getUserName call is slow")
        );
    }

    #[test]
    fn the_composer_tells_commands_from_edits() {
        assert_eq!(
            command("change Tuesday to Friday", "See you Tuesday.")
                .map(|r| r.text)
                .as_deref(),
            Some("See you Friday.")
        );
        // An edited copy that happens to start like a command is an edit.
        assert_eq!(
            command("Delete the old files today.", "Delete the old files."),
            None
        );
        assert_eq!(command("See you Friday.", "See you Tuesday."), None);
    }

    #[test]
    fn delete_and_add() {
        assert_eq!(
            applied("delete really", "It was really good.").as_deref(),
            Some("It was good.")
        );
        assert_eq!(applied("remove the last sentence", "Hello."), None);
        assert_eq!(
            applied("delete Hi Aoife,", "Hi Aoife, see you soon.").as_deref(),
            Some("See you soon.")
        );
        assert_eq!(
            applied("add see you then at the end", "Meet at 3.").as_deref(),
            Some("Meet at 3. See you then")
        );
        assert_eq!(
            applied("add Hi Aoife, at the start", "See you soon.").as_deref(),
            Some("Hi Aoife, See you soon.")
        );
        assert_eq!(applied("make it shorter", "Hello."), None);
    }
}
