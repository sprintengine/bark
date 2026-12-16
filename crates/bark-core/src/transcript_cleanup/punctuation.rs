//! The punctuation tidy and sentence case. They run after the three stages,
//! and the shared corpus leaves them to each app.

use std::collections::HashSet;

use super::{EditKind, Line, StageOptions, Work};
use crate::lexicon::{self, has};
use crate::text::{self, Token};

/// What follows "I d" when a speech model splits "I'd".
const I_WOULD_VERBS: &[&str] = &[
    "like",
    "love",
    "rather",
    "say",
    "prefer",
    "be",
    "have",
    "want",
    "need",
    "also",
    "just",
    "probably",
    "really",
    "suggest",
    "recommend",
    "expect",
    "imagine",
    "guess",
    "hope",
];

/// "one of." cannot end a sentence, but "all I can think of." can.
const QUANTIFIERS: &[&str] = &[
    "one", "some", "most", "many", "none", "both", "any", "each", "several", "few", "part", "lots",
    "all",
];

/// What the stray full stop and stray capital rules need to know about the
/// whole dictation, not just the line that they are looking at.
pub(crate) struct StrayCapitals {
    /// Words that the dictation also writes in lowercase, other than given
    /// names that are also everyday words ("Ask Will whether he will come").
    lowercase: HashSet<String>,
    /// The words of dictionary terms that are written with a capital. They
    /// keep it.
    kept: HashSet<String>,
    /// Somewhere in the dictation a full stop is followed by a capital, so the
    /// speech model writes sentence starts with one. A full stop before a
    /// lowercase word is then a pause, not a sentence end.
    capital_after_stop: bool,
}

impl StrayCapitals {
    pub fn for_lines(lines: &[Line], options: &StageOptions) -> Self {
        let mut lowercase = HashSet::new();
        let mut capital_after_stop = false;
        for line in lines {
            for (i, token) in line.tokens.iter().enumerate() {
                let core = token.core();
                if core.chars().any(char::is_alphabetic)
                    && !core.chars().any(char::is_uppercase)
                    && !has(lexicon::NAME_WORDS, token.lower())
                {
                    lowercase.insert(token.lower().to_string());
                }
                if i > 0
                    && line.tokens[i - 1].ends_sentence()
                    && line.tokens[i - 1].trail.ends_with('.')
                    && !line.tokens[i - 1].trail.ends_with("..")
                    && token.is_capitalised()
                    && !Work::is_i_form(token.lower())
                {
                    capital_after_stop = true;
                }
            }
        }
        let kept = options
            .dictionary
            .iter()
            .filter(|entry| {
                entry
                    .term
                    .chars()
                    .find(|c| c.is_alphabetic())
                    .is_some_and(char::is_uppercase)
            })
            .flat_map(|entry| {
                text::tokenize(&entry.term)
                    .into_iter()
                    .map(|t| t.lower().to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        Self {
            lowercase,
            kept,
            capital_after_stop,
        }
    }
}

impl Work {
    pub fn tidy_punctuation(&mut self, stray: &StrayCapitals) {
        for i in 0..self.len() {
            if self.tokens[i].quoted {
                continue;
            }
            let tidied = tidy_trail(&self.tokens[i].trail);
            if tidied != self.tokens[i].trail {
                let before = self.tokens[i].text();
                self.tokens[i].trail = tidied;
                let after = self.tokens[i].text();
                let origin = self.tokens[i].origin;
                self.record(EditKind::Punctuation, &before, &after, origin);
            }
        }
        if self.english {
            self.join_split_contractions();
        }
        let mut i = 0;
        while i + 1 < self.len() {
            self.drop_stray_full_stop(i, stray);
            self.lower_capital_after_comma(i);
            i += 1;
        }
        for i in 1..self.len() {
            self.lower_stray_capital(i, stray);
        }
    }

    /// "I d like" is how some speech models write "I'd like".
    fn join_split_contractions(&mut self) {
        let mut i = 0;
        while i + 2 < self.len() {
            let split = self.tokens[i].core() == "I"
                && self.tokens[i].trail.is_empty()
                && self.tokens[i + 1].core() == "d"
                && self.tokens[i + 1].trail.is_empty()
                && self.tokens[i + 2].break_before == 0
                && has(I_WOULD_VERBS, self.lower(i + 2))
                && !self.any_quoted(i, i + 3);
            if split {
                let before = text::join(&self.tokens[i..i + 2]);
                self.tokens[i].set_core("I'd");
                self.tokens.remove(i + 1);
                let after = self.tokens[i].text();
                let origin = self.tokens[i].origin;
                self.record(EditKind::Punctuation, &before, &after, origin);
            }
            i += 1;
        }
    }

    /// A full stop that the speech model wrote at a pause, not at the end of a
    /// sentence. It goes after a word that a sentence cannot end on ("the.",
    /// "one of."), taking a capital on the next word with it. It also goes
    /// before a lowercase word when the next word never opens a sentence, or
    /// when the dictation shows that the model writes sentence starts with a
    /// capital.
    fn drop_stray_full_stop(&mut self, i: usize, stray: &StrayCapitals) {
        let token = &self.tokens[i];
        let next = &self.tokens[i + 1];
        if token.quoted || token.trail != "." || next.break_before != 0 || next.quoted {
            return;
        }
        let of_after_quantifier =
            token.lower() == "of" && i > 0 && has(QUANTIFIERS, self.lower(i - 1));
        let cannot_end = (has(lexicon::CANNOT_END_SENTENCE, token.lower()) || of_after_quantifier)
            && token.core() != "A";
        let plain_word = token
            .core()
            .chars()
            .all(|c| c.is_alphabetic() || c == '\'' || c == '’' || c == '-')
            && token.core().chars().any(char::is_alphabetic)
            && !token.is_abbreviation();
        let next_lower = next.core().chars().next().is_some_and(char::is_lowercase);
        let pause_before_lowercase = plain_word
            && next_lower
            && (has(lexicon::NEVER_OPENS_SENTENCE, next.lower()) || stray.capital_after_stop);
        if !cannot_end && !pause_before_lowercase {
            return;
        }
        let before = text::join(&self.tokens[i..=i + 1]);
        self.tokens[i].trail.clear();
        let next = &self.tokens[i + 1];
        if cannot_end
            && next.is_capitalised()
            && !next.is_all_caps()
            && !Self::is_i_form(next.lower())
            && !stray.kept.contains(next.lower())
            && !self.keeps_case(i + 1)
            && !has(lexicon::NAME_WORDS, next.lower())
        {
            self.tokens[i + 1].lowercase_first();
        }
        let after = text::join(&self.tokens[i..=i + 1]);
        let origin = self.tokens[i].origin;
        self.record(EditKind::Punctuation, &before, &after, origin);
    }

    /// A capital on a small word after a comma: "I think, The plan".
    fn lower_capital_after_comma(&mut self, i: usize) {
        let next = &self.tokens[i + 1];
        if self.tokens[i].ends_with_comma()
            && !next.quoted
            && next.is_capitalised()
            && !next.is_all_caps()
            && next.break_before == 0
            && lexicon::is_function_word(next.lower())
            && !Self::is_i_form(next.lower())
        {
            let before = next.text();
            let origin = next.origin;
            self.tokens[i + 1].lowercase_first();
            let after = self.tokens[i + 1].text();
            self.record(EditKind::Punctuation, &before, &after, origin);
        }
    }

    /// A capital in the middle of a sentence on a word that is plainly not a
    /// name: a word that usually continues a sentence, or one that the same
    /// dictation also writes in lowercase.
    fn lower_stray_capital(&mut self, i: usize, stray: &StrayCapitals) {
        let previous = &self.tokens[i - 1];
        // "vitamin A. The dose": a capital "A" is a letter, so its full stop
        // ends the sentence.
        let letter_a = previous.core() == "A" && previous.trail.ends_with('.');
        if previous.ends_sentence()
            || letter_a
            || previous.trail.ends_with(':')
            || previous.is_ambiguous_abbreviation()
        {
            return;
        }
        let token = &self.tokens[i];
        if token.quoted || token.break_before > 0 || self.keeps_case(i) {
            return;
        }
        let mut letters = token.core().chars().filter(|c| c.is_alphabetic());
        let plain_capital = letters.next().is_some_and(char::is_uppercase)
            && letters.all(char::is_lowercase)
            && token.core().chars().count() > 1
            && !Self::is_i_form(token.lower());
        let stem = token.lower().split('\'').next().unwrap_or("");
        let ordinary = has(lexicon::CONTINUATION_WORDS, token.lower())
            || has(lexicon::CONTINUATION_WORDS, stem)
            || stray.lowercase.contains(token.lower());
        if plain_capital && ordinary && !stray.kept.contains(token.lower()) {
            let before = token.text();
            let origin = token.origin;
            self.tokens[i].lowercase_first();
            let after = self.tokens[i].text();
            self.record(EditKind::Punctuation, &before, &after, origin);
        }
    }

    pub fn apply_sentence_case(&mut self) {
        for i in 0..self.len() {
            if !self.is_sentence_start(i)
                || self.tokens[i].quoted
                || self.tokens[i].is_punctuation_only()
            {
                continue;
            }
            // "at 9 a.m. tomorrow": after an ambiguous abbreviation the
            // speaker's case stands.
            if i > 0
                && self.tokens[i].break_before == 0
                && self.tokens[i - 1].is_ambiguous_abbreviation()
            {
                continue;
            }
            let core = self.tokens[i].core();
            let mut chars = core.chars();
            let starts_lower = chars.next().is_some_and(char::is_lowercase);
            if !starts_lower
                || chars.any(char::is_uppercase)
                || core.contains(['.', '/', '@', '_', '#', '\\'])
                || self.keeps_case(i)
            {
                continue;
            }
            let before = self.tokens[i].text();
            self.tokens[i].capitalise();
            let after = self.tokens[i].text();
            let origin = self.tokens[i].origin;
            self.record(EditKind::Punctuation, &before, &after, origin);
        }
    }

    /// For a casual style: "see you at 5." becomes "see you at 5" when it is
    /// one short sentence.
    pub fn drop_final_full_stop_if_short(&mut self) {
        let Some(last) = self.tokens.last() else {
            return;
        };
        if self.len() > 12 || last.trail != "." || last.quoted {
            return;
        }
        let rest = &self.tokens[..self.len() - 1];
        if rest.iter().any(Token::ends_sentence) || self.tokens.iter().any(|t| t.break_before > 0) {
            return;
        }
        let before = last.text();
        let origin = last.origin;
        let end = self.len() - 1;
        self.tokens[end].trail.clear();
        let after = self.tokens[end].text();
        self.record(EditKind::Punctuation, &before, &after, origin);
    }
}

/// Doubled and clashing punctuation: ",," and ",." become one mark, two full
/// stops become one, and three stay an ellipsis.
pub(crate) fn tidy_trail(trail: &str) -> String {
    if trail.chars().count() < 2 {
        return trail.to_string();
    }
    const PAIRS: &[(&str, &str)] = &[
        (",,", ","),
        (",.", "."),
        (".,", "."),
        (";,", ";"),
        (",;", ";"),
        ("??", "?"),
        (",?", "?"),
        (".?", "?"),
        (",!", "!"),
        (":,", ":"),
    ];
    let mut s = trail.to_string();
    let mut changed = true;
    while changed {
        changed = false;
        for (from, to) in PAIRS {
            if s.contains(from) {
                s = s.replace(from, to);
                changed = true;
            }
        }
    }
    if s.ends_with("..") && !s.ends_with("...") {
        s.pop();
    }
    s
}

/// A greeting or sign-off line that a layout set on its own ("Hi Mary,",
/// "Thanks,", "Best regards,"): a short capitalised line that ends with a
/// comma. Plain cleanup never makes one, because it never breaks a line after
/// a comma.
pub fn is_salutation_line(line: &str) -> bool {
    let line = line.trim();
    line.ends_with(',')
        && line.split_whitespace().count() <= 4
        && line.chars().next().is_some_and(char::is_uppercase)
}
