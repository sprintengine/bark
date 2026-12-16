//! The words of one line while the cleanup works on them, and the removal
//! that every deletion rule shares.

use std::collections::HashSet;

use super::{EditKind, PositionedEdit, StageOptions};
use crate::lexicon::{self, has};
use crate::polish_input::Format;
use crate::text::{self, Token, CLOSERS};

pub(crate) struct Work {
    pub tokens: Vec<Token>,
    pub edits: Vec<PositionedEdit>,
    sequence: usize,
    pub english: bool,
    /// The text goes to code, which turns on the code-only spoken forms.
    pub code: bool,
    /// The origins of the words that the spoken forms stage may not change:
    /// quoted words, code and dictionary terms. The stage fills it in.
    pub frozen: HashSet<usize>,
    /// Dictionary terms written in lowercase. A capital never moves onto one.
    lowercase_terms: Vec<String>,
    /// Every dictionary term and misspelling as its words in lowercase, for
    /// finding where they occur.
    term_words: Vec<Vec<String>>,
    /// The dictionary's terms as they are written.
    terms: Vec<String>,
}

impl Work {
    pub fn new(tokens: Vec<Token>, options: &StageOptions) -> Self {
        Self {
            tokens,
            edits: Vec::new(),
            sequence: 0,
            english: options.is_english(),
            code: options.format == Format::Code,
            frozen: HashSet::new(),
            lowercase_terms: options
                .dictionary
                .iter()
                .map(|e| e.term.trim().to_string())
                .filter(|t| t.chars().next().is_some_and(char::is_lowercase))
                .collect(),
            terms: options
                .dictionary
                .iter()
                .map(|e| e.term.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect(),
            term_words: options
                .dictionary
                .iter()
                .flat_map(|e| std::iter::once(&e.term).chain(&e.misspellings))
                .map(|phrase| {
                    text::tokenize(phrase)
                        .iter()
                        .map(|t| t.lower().to_string())
                        .collect::<Vec<_>>()
                })
                .filter(|words| !words.is_empty() && words.iter().all(|w| !w.is_empty()))
                .collect(),
        }
    }

    /// Where the dictionary's terms and misspellings occur in the line, as
    /// whole words ignoring case: each occurrence as `(start, end)` with `end`
    /// exclusive.
    pub fn term_occurrences(&self) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        for words in &self.term_words {
            if words.len() > self.len() {
                continue;
            }
            for start in 0..=self.len() - words.len() {
                if words
                    .iter()
                    .enumerate()
                    .all(|(k, w)| self.lower(start + k) == w)
                {
                    found.push((start, start + words.len()));
                }
            }
        }
        found
    }

    /// `written` is a dictionary term exactly as the dictionary writes it.
    pub fn is_written_term(&self, written: &str) -> bool {
        self.terms.iter().any(|t| t == written)
    }

    /// For each word of the line, whether it is part of a term occurrence.
    pub fn term_mask(&self) -> Vec<bool> {
        let mut mask = vec![false; self.len()];
        for (start, end) in self.term_occurrences() {
            mask[start..end].fill(true);
        }
        mask
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    pub fn record(&mut self, kind: EditKind, removed: &str, inserted: &str, position: usize) {
        self.sequence += 1;
        self.edits.push(PositionedEdit {
            position,
            sequence: self.sequence,
            edit: super::CleanupEdit::new(kind, removed, inserted),
        });
    }

    pub fn lower(&self, i: usize) -> &str {
        self.tokens[i].lower()
    }

    pub fn is_sentence_start(&self, i: usize) -> bool {
        i == 0 || self.tokens[i].break_before > 0 || self.tokens[i - 1].ends_sentence()
    }

    /// The first word of the sentence that word `i` is in.
    pub fn sentence_start(&self, i: usize) -> usize {
        let mut s = i;
        while s > 0 && !self.is_sentence_start(s) {
            s -= 1;
        }
        s
    }

    /// Nothing more in this clause after word `i`: a pause, a break or the end.
    pub fn boundary_after(&self, i: usize) -> bool {
        i + 1 == self.len()
            || self.tokens[i].has_pause()
            || self.tokens[i + 1].break_before > 0
            || self.tokens[i + 1].is_punctuation_only()
    }

    pub fn any_quoted(&self, from: usize, to: usize) -> bool {
        self.tokens[from..to].iter().any(|t| t.quoted)
    }

    pub fn is_i_form(lower: &str) -> bool {
        lower == "i" || lower.starts_with("i'")
    }

    /// The trail without a trailing comma, semicolon, colon or dash.
    pub fn stripping_pause(trail: &str) -> String {
        trail
            .trim_end_matches([',', ';', ':', '-', '—', '–'])
            .to_string()
    }

    /// The sentence-ending punctuation at the end of a trail.
    pub fn terminal(trail: &str) -> String {
        let core = trail.trim_matches(|c| CLOSERS.contains(&c));
        if core.ends_with("...") {
            return "...".to_string();
        }
        match core.chars().last() {
            Some(c @ ('.' | '?' | '!' | '…')) => c.to_string(),
            _ => ".".to_string(),
        }
    }

    /// A word that a rule may not recase: code ("myVar", "src/main.rs", "v2"),
    /// or a dictionary term written in lowercase.
    pub fn keeps_case(&self, i: usize) -> bool {
        let token = &self.tokens[i];
        is_code_like(token.core()) || self.lowercase_terms.iter().any(|t| t == token.core())
    }

    /// Removes words `from..to`, moving a sentence end that closed them back
    /// onto the word before, keeping line breaks, and fixing the case of the
    /// word after (the seam repairs of the deletions stage). `filler_commas`
    /// drops a comma that only set the removed words off ("I think, um, we"
    /// becomes "I think we").
    pub fn remove(
        &mut self,
        from: usize,
        to: usize,
        kind: EditKind,
        filler_commas: bool,
        record: bool,
    ) {
        if from >= to || to > self.len() {
            return;
        }
        let first = self.tokens[from].clone();
        let last = self.tokens[to - 1].clone();
        let removed_text = text::join(&self.tokens[from..to]);
        let was_sentence_start = self.is_sentence_start(from);
        let next = to;
        if from > 0 {
            let p = from - 1;
            if last.ends_sentence() && !self.tokens[p].ends_sentence() {
                self.tokens[p].trail =
                    Self::stripping_pause(&self.tokens[p].trail) + &Self::terminal(&last.trail);
            } else if filler_commas
                && self.english
                && self.tokens[p].ends_with_comma()
                && last.ends_with_comma()
                && next < self.len()
                && !self.keeps_comma_before(next)
                && !self.comma_is_structural(p)
            {
                self.tokens[p].trail = Self::stripping_pause(&self.tokens[p].trail);
            }
        }
        if next < self.len() {
            let break_before = self.tokens[next].break_before.max(first.break_before);
            self.tokens[next].break_before = break_before;
            let starts_now = from == 0 || self.tokens[from - 1].ends_sentence() || break_before > 0;
            if starts_now {
                if was_sentence_start
                    && first.is_capitalised()
                    && !self.tokens[next].quoted
                    && !self.keeps_case(next)
                {
                    self.tokens[next].capitalise();
                }
            } else {
                let n = &self.tokens[next];
                if n.is_capitalised()
                    && !n.is_all_caps()
                    && !n.quoted
                    && lexicon::is_function_word(n.lower())
                    && !Self::is_i_form(n.lower())
                {
                    self.tokens[next].lowercase_first();
                }
            }
        }
        self.tokens.drain(from..to);
        if record {
            self.record(kind, &removed_text, "", first.origin);
        }
    }

    /// A conjunction that starts a new clause keeps the comma before it ("the
    /// shop, and bought"). "so" keeps it only when a subject or a determiner
    /// follows ("so we", "so the"), not as an adverb ("so tired").
    pub fn keeps_comma_before(&self, n: usize) -> bool {
        let w = self.lower(n);
        if has(lexicon::COMMA_KEEPING_CONJUNCTIONS, w) {
            return true;
        }
        w == "so"
            && n + 1 < self.len()
            && (has(lexicon::SUBJECT_PRONOUNS, self.lower(n + 1))
                || has(lexicon::DETERMINERS, self.lower(n + 1)))
    }

    /// A comma that the sentence needs whatever was removed after it: after a
    /// name ("Hi Aoife,"), after the sentence's first word ("Yes,", "Thanks,"),
    /// or closing a subordinate clause ("If you can,").
    pub fn comma_is_structural(&self, p: usize) -> bool {
        let token = &self.tokens[p];
        if token.is_capitalised() && !self.is_sentence_start(p) && !Self::is_i_form(token.lower()) {
            return true;
        }
        if self.is_sentence_start(p) {
            return has(lexicon::INTERJECTIONS, token.lower());
        }
        self.clause_opens_with_subordinator(p)
    }

    /// The clause that ends at word `e` opens with "if", "when", "because" and
    /// the like.
    pub fn clause_opens_with_subordinator(&self, e: usize) -> bool {
        let start = self.sentence_start(e);
        let mut i = e;
        while i > start && !self.tokens[i - 1].has_pause() {
            i -= 1;
        }
        i <= e && has(lexicon::SUBORDINATORS, self.lower(i))
    }
}

/// A core that looks like code (`shared/cleanup-conformance/README.md`,
/// "Code-like words"): it has a digit, a symbol after its first character, a
/// lowercase letter followed by a capital, or it is a flag. All-caps words and
/// words with an inner hyphen or apostrophe are not code.
pub(crate) fn is_code_like(core: &str) -> bool {
    let chars: Vec<char> = core.chars().collect();
    if chars.is_empty() {
        return false;
    }
    let letters: Vec<&char> = chars.iter().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1
        && letters.iter().all(|c| c.is_uppercase())
        && !chars.iter().any(|c| c.is_ascii_digit())
    {
        return false;
    }
    if chars.iter().any(|c| c.is_ascii_digit()) {
        return true;
    }
    const SYMBOLS: &str = "./\\_@#:=<>~$%&*+|^`[]{}";
    if chars[1..].iter().any(|c| SYMBOLS.contains(*c)) {
        return true;
    }
    if chars
        .windows(2)
        .any(|w| w[0].is_lowercase() && w[1].is_uppercase())
    {
        return true;
    }
    let flag = core.strip_prefix("--").or_else(|| core.strip_prefix('-'));
    flag.is_some_and(|rest| rest.chars().next().is_some_and(char::is_alphabetic))
}
