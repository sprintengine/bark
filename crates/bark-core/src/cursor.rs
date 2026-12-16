//! Fitting dictated text to where it goes: the capital and the full stop at
//! its edges, and the spaces around it.
//!
//! The polish model is never given the text around the cursor, because a
//! small model rewrites what it is shown. These rules fix the edges instead:
//! a fragment that continues a sentence loses the capital that the model put
//! on it, and a fragment that stops mid-sentence loses the model's full stop.

use crate::transcript_cleanup::is_salutation_line;

/// Words that a sentence cannot end on. A raw tail that stops on one of these
/// was cut mid-sentence, whatever punctuation the model added.
const DANGLING_WORDS: &[&str] = &[
    "a", "an", "the", "to", "of", "for", "and", "but", "or", "with", "in", "on", "at", "that",
    "is", "are", "was", "were", "my", "our", "your", "their", "this", "these", "those", "from",
    "by", "as", "if", "so", "because", "than", "into", "about", "which", "who", "when", "while",
];

fn is_sentence_end(ch: char) -> bool {
    matches!(ch, '.' | '?' | '!' | '…')
}

/// A token's word content: lowercase, outer punctuation removed, inner
/// hyphens kept.
fn token_core(token: &str) -> String {
    token
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

fn normalized_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

fn last_word(text: &str) -> Option<String> {
    normalized_words(text).pop()
}

/// True when `raw` was cut off before its sentence ended.
fn ends_unfinished(raw: &str) -> bool {
    let trimmed =
        raw.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '”' | '\''));
    if trimmed.chars().last().is_none_or(is_sentence_end) {
        return false;
    }
    // ASR that punctuates at all would have closed a finished sentence; ASR
    // that never punctuates gives no such evidence, so only a dangling last
    // word counts there.
    let punctuates = trimmed.chars().any(is_sentence_end);
    punctuates || last_word(trimmed).is_some_and(|w| DANGLING_WORDS.contains(&w.as_str()))
}

fn continues_sentence(lead_in: &str) -> bool {
    let trimmed = lead_in
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '”' | '\'' | ')'));
    // An email greeting laid out on its own line ends with a comma, but what
    // follows it opens a new paragraph.
    if trimmed.lines().last().is_some_and(is_salutation_line) {
        return false;
    }
    trimmed
        .chars()
        .last()
        .is_some_and(|c| !is_sentence_end(c) && c != ':')
}

/// Undoes what a model does to the edges of a fragment: the capital on a tail
/// that continues `lead_in` mid-sentence, and — while the speaker is still
/// talking — the period on a tail that stops mid-sentence.
pub fn repair_fragment_edges(raw: &str, polished: &str, lead_in: &str, is_final: bool) -> String {
    let mut text = polished.trim().to_string();
    if continues_sentence(lead_in) {
        let first: String = text.chars().take_while(|c| !c.is_whitespace()).collect();
        let word = token_core(&first);
        let plain_capital = first.chars().next().is_some_and(char::is_uppercase)
            && first.chars().skip(1).all(|c| !c.is_uppercase())
            && word != "i"
            && !word.starts_with("i'")
            && !word.starts_with("i’");
        let raw_was_lower = raw
            .trim_start()
            .chars()
            .find(|c| c.is_alphabetic())
            .is_some_and(char::is_lowercase);
        if plain_capital
            && (raw_was_lower || crate::lexicon::CONTINUATION_WORDS.contains(&word.as_str()))
        {
            let mut chars = text.chars();
            if let Some(head) = chars.next() {
                text = head.to_lowercase().chain(chars).collect();
            }
        }
    }
    if !is_final && ends_unfinished(raw) && text.ends_with('.') && !text.ends_with("..") {
        text.pop();
    }
    text
}

/// Fits the edges of `text` to where it is inserted, without a model. After
/// text that ends mid-sentence, a capital that the cleanup added comes off
/// (`repair_fragment_edges`, as the desktop does). Before
/// text that carries on the same sentence (it starts with a lowercase letter
/// or with `,`, `;`, `:` or `)`), a final period that was not spoken comes off.
pub fn fit_to_cursor(raw: &str, text: &str, before: Option<&str>, after: Option<&str>) -> String {
    let mut text = match before.filter(|before| !before.trim().is_empty()) {
        Some(before) => repair_fragment_edges(raw, text, before, true),
        None => text.to_string(),
    };
    let continues = after
        .and_then(|after| after.trim_start().chars().next())
        .is_some_and(|c| c.is_lowercase() || matches!(c, ',' | ';' | ':' | ')'));
    if continues && text.ends_with('.') && !text.ends_with("..") && !raw.trim_end().ends_with('.') {
        text.pop();
    }
    text
}

/// The text situation at the insertion point, read from the focused element.
#[derive(Clone, Debug, Default)]
pub struct CaretContext {
    /// Text before the caret (already truncated by the reader).
    pub before: String,
    /// The character immediately after the caret, if any.
    pub after_char: Option<char>,
}

/// Whether the caret sits at a sentence start: no text before it, a newline
/// before it (ignoring spaces), or `.`/`!`/`?` as the previous
/// non-space-character.
fn at_sentence_start(before: &str) -> bool {
    for c in before.chars().rev() {
        if c == '\n' {
            return true;
        }
        if c == ' ' || c == '\t' {
            continue;
        }
        return matches!(c, '.' | '!' | '?');
    }
    true // no text at all
}

fn first_word(transcript: &str) -> &str {
    transcript
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| c.is_ascii_punctuation())
}

fn keep_capital(word: &str, vocabulary: &[String]) -> bool {
    if matches!(word, "I" | "I'm" | "I'll" | "I've" | "I'd") {
        return true;
    }
    // Acronyms: two or more capitals.
    if word.chars().filter(|c| c.is_uppercase()).count() >= 2 {
        return true;
    }
    vocabulary.iter().any(|term| {
        term.eq_ignore_ascii_case(word) && term.chars().next().is_some_and(char::is_uppercase)
    })
}

/// Adapts the transcript's leading capitalization and leading/trailing
/// spacing to the caret context. Mirrors `transcript_clipboard_text`'s
/// contract (trim + single trailing space) when no adjustment applies, so a
/// failed AX read falls back to byte-identical behavior.
pub fn adjust_for_caret(transcript: &str, context: &CaretContext, vocabulary: &[String]) -> String {
    let trimmed = transcript.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut text = trimmed.to_string();

    // Casing: mid-sentence insertions lose their leading capital unless the
    // first word deserves it (dictionary term, acronym, or the pronoun I).
    if !at_sentence_start(&context.before) && !keep_capital(first_word(trimmed), vocabulary) {
        let mut chars = text.chars();
        if let Some(first) = chars.next() {
            if first.is_alphabetic() && first.is_uppercase() {
                text = first.to_lowercase().collect::<String>() + chars.as_str();
            }
        }
    }

    // Leading space: needed unless the caret already follows whitespace, an
    // opening bracket/quote, or sits at the very start of the field.
    let leading_space = match context.before.chars().last() {
        None => false,
        Some(c) if c.is_whitespace() => false,
        Some('(' | '[' | '{' | '"' | '\'' | '“' | '‘') => false,
        Some(_) => true,
    };
    if leading_space {
        text.insert(0, ' ');
    }

    // Trailing space: today's rule, unless the caret sits immediately before
    // a non-space character (then a trailing space would double up oddly).
    let trailing_space = !matches!(context.after_char, Some(c) if !c.is_whitespace());
    if trailing_space {
        text.push(' ');
    }

    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuation_tail_loses_its_capital() {
        assert_eq!(
            repair_fragment_edges(
                "interpreting if the user is going to quote.",
                "Interpreting if the user is going to quote.",
                "Whisperflow has functionality for",
                false
            ),
            "interpreting if the user is going to quote."
        );
        // A new sentence, a proper noun and "I" all keep their capital.
        for (raw, polished, lead_in) in [
            (
                "the second one",
                "The second one.",
                "That is the first problem.",
            ),
            ("John agreed.", "John agreed.", "and then"),
            ("I think so.", "I think so.", "and then"),
            ("MCP servers work.", "MCP servers work.", "and then"),
        ] {
            assert_eq!(
                repair_fragment_edges(raw, polished, lead_in, true),
                polished
            );
        }
    }

    #[test]
    fn unfinished_tail_loses_the_models_period_until_release() {
        let raw = "Okay, this is great. I think this is a perfect";
        let polished = "Okay, this is great. I think this is a perfect.";
        assert_eq!(
            repair_fragment_edges(raw, polished, "", false),
            "Okay, this is great. I think this is a perfect"
        );
        assert_eq!(repair_fragment_edges(raw, polished, "", true), polished);
        // Unpunctuated ASR: only a dangling last word proves a cut.
        assert_eq!(
            repair_fragment_edges("send it tomorrow", "Send it tomorrow.", "", false),
            "Send it tomorrow."
        );
        assert_eq!(
            repair_fragment_edges("send it to the", "Send it to the.", "", false),
            "Send it to the"
        );
    }

    #[test]
    fn a_greeting_line_lead_in_opens_a_new_sentence() {
        // An email greeting ends with a comma, but the paragraph after it keeps
        // its capital.
        assert_eq!(
            repair_fragment_edges(
                "thanks for the slides",
                "Thanks for the slides.",
                "Hi Mary,",
                true
            ),
            "Thanks for the slides."
        );
        // A comma mid-sentence still continues it.
        assert_eq!(
            repair_fragment_edges(
                "thanks for the slides",
                "Thanks for the slides.",
                "So I wanted to say,",
                true
            ),
            "thanks for the slides."
        );
        assert!(is_salutation_line("Best regards,"));
        assert!(!is_salutation_line("Hi Mary."));
        assert!(!is_salutation_line("so we went there and then,"));
    }

    fn ctx(before: &str, after: Option<char>) -> CaretContext {
        CaretContext {
            before: before.to_string(),
            after_char: after,
        }
    }

    #[test]
    fn caret_casing_table() {
        let vocab = vec!["Tauri".to_string()];
        let cases: Vec<(&str, CaretContext, &str)> = vec![
            // Empty field → sentence start, keep capital, no leading space.
            ("Hello there", ctx("", None), "Hello there "),
            // After a period → sentence start.
            ("Hello there", ctx("Done.", None), " Hello there "),
            ("Hello there", ctx("Done. ", None), "Hello there "),
            // After a newline (even with trailing spaces) → sentence start.
            ("Hello there", ctx("line one\n", None), "Hello there "),
            ("Hello there", ctx("line one\n  ", None), "Hello there "),
            // Mid-sentence → lowercase the leading capital.
            ("Hello there", ctx("I think", None), " hello there "),
            ("Hello there", ctx("I think ", None), "hello there "),
            // Mid-sentence but the first word must keep its capital.
            ("I think so", ctx("and then", None), " I think so "),
            ("I'm ready", ctx("and then", None), " I'm ready "),
            ("USB is broken", ctx("the", None), " USB is broken "),
            ("Tauri is fast", ctx("using", None), " Tauri is fast "),
            // Opening bracket/quote → no leading space.
            ("Hello", ctx("(", None), "hello "),
            ("Hello", ctx("\"", None), "hello "),
            // Caret immediately before a non-space char → no trailing space.
            ("Hello", ctx("say ", Some('w')), "hello"),
            ("Hello", ctx("say ", Some(' ')), "hello "),
            // Question mark ends a sentence.
            ("Hello", ctx("Really?", None), " Hello "),
        ];

        for (transcript, context, expected) in cases {
            assert_eq!(
                adjust_for_caret(transcript, &context, &vocab),
                expected,
                "transcript={transcript:?} before={:?} after={:?}",
                context.before,
                context.after_char,
            );
        }
    }

    #[test]
    fn caret_adjustment_of_empty_transcript_stays_empty() {
        assert_eq!(adjust_for_caret("   ", &ctx("abc", None), &[]), "");
    }
}
