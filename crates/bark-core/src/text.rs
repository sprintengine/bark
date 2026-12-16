//! Words with the punctuation that is stuck to them.
//!
//! Every stage of the cleanup and the layout works on these tokens and never on
//! character offsets. That way, removing a word can hand its punctuation to the
//! word next to it.

use crate::lexicon::{ABBREVIATIONS, CANNOT_END_SENTENCE};

/// A word of a transcript with its punctuation: `lead` + `core` + `trail`.
/// For `(“Hello,` the lead is `(“`, the core is `Hello` and the trail is `,`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Token {
    pub lead: String,
    core: String,
    pub trail: String,
    /// The index of the word in the text that the tokens were first made from.
    /// Edits are sorted by it.
    pub origin: usize,
    /// The line breaks before this word: 0 for none, 1 for a new line and 2 for
    /// a new paragraph.
    pub break_before: u8,
    /// Inside quotation marks, or between a spoken "quote" and "unquote". A
    /// quoted word is never changed.
    pub quoted: bool,
    /// `core` in lowercase with straight apostrophes, kept in step with `core`.
    lower: String,
}

/// Abbreviations that may or may not end a sentence. The case of the next word
/// decides.
pub(crate) const AMBIGUOUS_ABBREVIATIONS: &[&str] = &["a.m", "p.m", "etc", "no"];

/// Closing quotes and brackets. They are not a pause after a word.
pub(crate) const CLOSERS: &[char] = &['"', '”', '’', '\'', ')', ']', '}', '»'];

const LEADING_PUNCTUATION: &[char] = &['"', '“', '‘', '(', '[', '{', '«', '\''];

const TRAILING_PUNCTUATION: &[char] = &[
    '.', ',', ';', ':', '!', '?', '"', '”', '’', ')', ']', '}', '»', '…', '-', '—', '–', '\'',
];

pub(crate) fn lowered(text: &str) -> String {
    text.to_lowercase().replace('’', "'")
}

impl Token {
    pub fn new(lead: &str, core: &str, trail: &str, origin: usize, break_before: u8) -> Self {
        Self {
            lead: lead.to_string(),
            core: core.to_string(),
            trail: trail.to_string(),
            origin,
            break_before,
            quoted: false,
            lower: lowered(core),
        }
    }

    pub fn core(&self) -> &str {
        &self.core
    }

    pub fn lower(&self) -> &str {
        &self.lower
    }

    pub fn set_core(&mut self, core: impl Into<String>) {
        self.core = core.into();
        self.lower = lowered(&self.core);
    }

    pub fn text(&self) -> String {
        format!("{}{}{}", self.lead, self.core, self.trail)
    }

    /// A token that is only punctuation, such as "—" or "…".
    pub fn is_punctuation_only(&self) -> bool {
        self.core.is_empty()
    }

    /// The last character of the trail that is not a closing quote or bracket.
    fn last_mark(&self) -> Option<char> {
        self.trail.chars().rev().find(|c| !CLOSERS.contains(c))
    }

    /// The trail ends a sentence with ".", "?", "!" or "…", ignoring closing
    /// quotes and brackets. "Dr." and "e.g." are abbreviations, not ends, and
    /// "the." is a pause, because a sentence cannot end on "the".
    pub fn ends_sentence(&self) -> bool {
        let Some(last) = self.last_mark() else {
            return false;
        };
        if last == '.'
            && self.trail == "."
            && (ABBREVIATIONS.contains(&self.lower.as_str())
                || CANNOT_END_SENTENCE.contains(&self.lower.as_str()))
        {
            return false;
        }
        matches!(last, '.' | '?' | '!' | '…')
    }

    /// "a.m." and the like: a full stop that might not end the sentence.
    pub fn is_ambiguous_abbreviation(&self) -> bool {
        self.trail == "." && AMBIGUOUS_ABBREVIATIONS.contains(&self.lower.as_str())
    }

    /// A full stop that belongs to an abbreviation of either kind.
    pub fn is_abbreviation(&self) -> bool {
        self.trail == "."
            && (ABBREVIATIONS.contains(&self.lower.as_str())
                || AMBIGUOUS_ABBREVIATIONS.contains(&self.lower.as_str()))
    }

    /// The trail is a pause: any punctuation that is not a closing quote or
    /// bracket.
    pub fn has_pause(&self) -> bool {
        self.last_mark().is_some()
    }

    pub fn ends_with_comma(&self) -> bool {
        matches!(self.last_mark(), Some(',' | ';'))
    }

    /// A cut-off mark after the word: "…", "...", "-", "—" or "–".
    pub fn ends_with_cut_off(&self) -> bool {
        match self.last_mark() {
            Some('…' | '-' | '—' | '–') => true,
            Some('.') => self.trail.ends_with("..."),
            _ => false,
        }
    }

    pub fn is_capitalised(&self) -> bool {
        self.core.chars().next().is_some_and(char::is_uppercase)
    }

    pub fn is_all_caps(&self) -> bool {
        self.core.chars().count() > 1
            && self.core == self.core.to_uppercase()
            && self.core.chars().any(char::is_alphabetic)
    }

    pub fn capitalise(&mut self) {
        let mut chars = self.core.chars();
        if let Some(first) = chars.next().filter(|c| c.is_lowercase()) {
            let core: String = first.to_uppercase().chain(chars).collect();
            self.set_core(core);
        }
    }

    pub fn lowercase_first(&mut self) {
        let mut chars = self.core.chars();
        if let Some(first) = chars.next().filter(|c| c.is_uppercase()) {
            let core: String = first.to_lowercase().chain(chars).collect();
            self.set_core(core);
        }
    }
}

/// Splits on whitespace. Line breaks become `break_before` on the next word,
/// and punctuation that stands alone (" ," or " .") joins the word before it.
pub(crate) fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut pending_break = 0u8;
    let mut index = 0usize;
    let mut chunk = String::new();
    let mut newlines = 0usize;

    let mut flush = |chunk: &mut String, tokens: &mut Vec<Token>, pending_break: &mut u8| {
        if chunk.is_empty() {
            return;
        }
        let chars: Vec<char> = chunk.chars().collect();
        chunk.clear();
        let mut start = 0;
        let mut end = chars.len();
        let mut lead = String::new();
        while start < end
            && LEADING_PUNCTUATION.contains(&chars[start])
            && (end - start > 1 || chars[start] != '\'')
        {
            lead.push(chars[start]);
            start += 1;
        }
        let mut trail_start = end;
        while trail_start > start && TRAILING_PUNCTUATION.contains(&chars[trail_start - 1]) {
            trail_start -= 1;
        }
        let trail: String = chars[trail_start..end].iter().collect();
        end = trail_start;
        let core: String = chars[start..end].iter().collect();
        if core.is_empty() && *pending_break == 0 && joins_previous(&format!("{lead}{trail}")) {
            if let Some(previous) = tokens.last_mut() {
                previous.trail.push_str(&lead);
                previous.trail.push_str(&trail);
                return;
            }
        }
        tokens.push(Token::new(&lead, &core, &trail, index, *pending_break));
        index += 1;
        *pending_break = 0;
    };

    for c in text.chars() {
        if is_newline(c) {
            flush(&mut chunk, &mut tokens, &mut pending_break);
            newlines += 1;
        } else if c.is_whitespace() {
            flush(&mut chunk, &mut tokens, &mut pending_break);
        } else {
            if newlines > 0 {
                if !tokens.is_empty() {
                    pending_break = newlines.min(2) as u8;
                }
                newlines = 0;
            }
            chunk.push(c);
        }
    }
    flush(&mut chunk, &mut tokens, &mut pending_break);
    mark_quotes(&mut tokens);
    tokens
}

fn is_newline(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// Plain sentence punctuation typed with a space before it ("word ,"), which
/// belongs on the word.
fn joins_previous(punctuation: &str) -> bool {
    !punctuation.is_empty() && punctuation.chars().all(|c| ",.;:!?".contains(c))
}

/// Marks the words inside double quotes, and the words between a spoken
/// "quote" and "unquote" or "end quote". A spoken quote opens only when a
/// closing word follows later, so the noun ("a quote for the roof") never stops
/// the rest of a dictation from being cleaned.
pub(crate) fn mark_quotes(tokens: &mut [Token]) {
    let closers: Vec<usize> = (0..tokens.len())
        .filter(|&i| {
            tokens[i].lower() == "unquote"
                || (tokens[i].lower() == "quote" && i > 0 && tokens[i - 1].lower() == "end")
        })
        .collect();
    let mut open = false;
    let mut spoken = false;
    for i in 0..tokens.len() {
        if tokens[i].lead.contains(['"', '“']) {
            open = true;
        }
        let lower = tokens[i].lower().to_string();
        if !open
            && lower == "quote"
            && i + 1 < tokens.len()
            && (tokens[i].trail.is_empty() || tokens[i].ends_with_comma())
            && !(i > 0
                && (crate::lexicon::DETERMINERS.contains(&tokens[i - 1].lower())
                    || tokens[i - 1].lower() == "end"))
            && closers.iter().any(|&c| c > i + 1)
        {
            spoken = true;
        }
        if open || spoken {
            tokens[i].quoted = true;
        }
        if spoken
            && (lower == "unquote" || (lower == "quote" && i > 0 && tokens[i - 1].lower() == "end"))
        {
            spoken = false;
        }
        if open && tokens[i].trail.contains(['"', '”']) {
            open = false;
        }
    }
}

/// Joins words with single spaces. Breaks become "\n" or "\n\n", or a space
/// when `multiline` is false.
pub(crate) fn render(tokens: &[Token], multiline: bool) -> String {
    let mut out = String::new();
    for (i, token) in tokens.iter().enumerate() {
        if i > 0 {
            if token.break_before > 0 && multiline {
                out.push_str(&"\n".repeat(token.break_before as usize));
            } else {
                out.push(' ');
            }
        }
        out.push_str(&token.lead);
        out.push_str(&token.core);
        out.push_str(&token.trail);
    }
    out
}

/// The words joined with single spaces, ignoring breaks. Used for the text of
/// an edit.
/// The cores of `tokens` joined with single spaces, without punctuation.
pub(crate) fn join_cores(tokens: &[Token]) -> String {
    tokens.iter().map(Token::core).collect::<Vec<_>>().join(" ")
}

pub(crate) fn join(tokens: &[Token]) -> String {
    tokens.iter().map(Token::text).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_sticks_to_words_and_breaks_are_kept() {
        let tokens = tokenize("(“Hello,” she said ,\n\nthen left…");
        assert_eq!(tokens[0].lead, "(“");
        assert_eq!(tokens[0].core(), "Hello");
        assert_eq!(tokens[0].trail, ",”");
        assert_eq!(tokens[2].trail, ",");
        assert_eq!(tokens[3].break_before, 2);
        assert_eq!(render(&tokens, true), "(“Hello,” she said,\n\nthen left…");
        assert_eq!(render(&tokens, false), "(“Hello,” she said, then left…");
    }

    #[test]
    fn spoken_quotes_need_a_closing_word() {
        let tokens = tokenize("he said quote no wait unquote and left");
        let quoted: Vec<bool> = tokens.iter().map(|t| t.quoted).collect();
        assert_eq!(quoted, [false, false, true, true, true, true, false, false]);
        assert!(tokenize("a quote for the roof").iter().all(|t| !t.quoted));
    }
}
