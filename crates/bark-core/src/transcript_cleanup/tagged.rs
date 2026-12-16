//! The deletions stage done by the cleanup tagger instead of the rules
//! (`crate::tagger`). The tagger's decoder decides which words go and which
//! marks and capitals change, exactly as `training/cleanup-tagger/runtime.py`
//! does. This file only carries those decisions over to the line's tokens,
//! so that the stages after it, the edits and the layout work as they do
//! after the rules.
//!
//! The pipeline holds the tagger to the same promises that the rules keep:
//!
//! - a quoted word is never removed or changed;
//! - a word that keeps its case (code, or a dictionary term written in
//!   lowercase) is never recased;
//! - a kind of deletion that the style or the person turned off does not
//!   happen: a run that holds it stays, as an unsure run does;
//! - a word that nothing changed keeps exactly the punctuation that it was
//!   heard with. contract.py writes only a word's last mark back, so it would
//!   turn "so..." into "so."; here the word's own text stays unless its mark
//!   or its case was changed.

use super::{CleanupOptions, EditKind, Work};
use crate::tagger::{decode, Action, DecodedWord, Policy, TaggerError, WordTagger};
use crate::text::{self, Token};

impl Work {
    /// Runs `tagger` on the line and applies what it decided. On an error the
    /// line is left as it was, and the caller runs the rules instead.
    pub fn apply_tagger(
        &mut self,
        tagger: &dyn WordTagger,
        cleanup: CleanupOptions,
    ) -> Result<(), TaggerError> {
        if self.tokens.is_empty() {
            return Ok(());
        }
        let words: Vec<String> = self.tokens.iter().map(Token::text).collect();
        let refs: Vec<&str> = words.iter().map(String::as_str).collect();
        let probabilities = tagger.probabilities(&refs)?;
        if probabilities.len() != refs.len() {
            return Err(TaggerError::new(format!(
                "the tagger labelled {} words of {}",
                probabilities.len(),
                refs.len()
            )));
        }
        let policy = Policy {
            allowed: [
                true,
                cleanup.fillers,
                cleanup.repeats && cleanup.restarts,
                cleanup.corrections,
                cleanup.corrections,
            ],
            pinned: self.tokens.iter().map(|t| t.quoted).collect(),
        };
        let decoded = decode(&refs, &probabilities, tagger.thresholds(), &policy);
        self.apply_decoded(&decoded);
        Ok(())
    }

    fn apply_decoded(&mut self, decoded: &[DecodedWord]) {
        // Marks and capitals first, while the indices still match.
        for (k, word) in decoded.iter().enumerate() {
            if word.dropped || word.heard.core.is_empty() {
                continue;
            }
            let recase = word.case_changed() && !self.keeps_case(k);
            if !recase && !word.mark_changed() {
                continue;
            }
            let core = if recase { &word.core } else { &word.heard.core };
            let line_break = word.mark.ends_with('\n');
            let rewritten = if word.mark_changed() {
                format!(
                    "{}{}{}{}",
                    word.heard.prefix,
                    core,
                    word.heard.closers,
                    word.mark.trim_end_matches('\n')
                )
            } else {
                // Only the core changes; the rest stays as it was heard.
                let old = &word.word;
                let start = word.heard.prefix.len();
                format!(
                    "{}{}{}",
                    &old[..start],
                    core,
                    &old[start + word.heard.core.len()..]
                )
            };
            let Some(token) = Self::retokenised(&self.tokens[k], &rewritten) else {
                continue;
            };
            let before = self.tokens[k].text();
            self.tokens[k] = token;
            if line_break {
                if let Some(next) = (k + 1..decoded.len()).find(|&n| !decoded[n].dropped) {
                    self.tokens[next].break_before = self.tokens[next].break_before.max(1);
                }
            }
            let after = self.tokens[k].text() + if line_break { "\n" } else { "" };
            let origin = self.tokens[k].origin;
            self.record(EditKind::Punctuation, &before, &after, origin);
        }

        // Then the deletions, one edit for each stretch of one kind.
        let mut k = 0;
        while k < decoded.len() {
            if !decoded[k].dropped {
                k += 1;
                continue;
            }
            let kind = self.kind_of(decoded, k);
            let mut end = k + 1;
            while end < decoded.len() && decoded[end].dropped && self.kind_of(decoded, end) == kind
            {
                end += 1;
            }
            let removed = text::join(&self.tokens[k..end]);
            self.record(kind, &removed, "", self.tokens[k].origin);
            k = end;
        }
        let mut carried = 0;
        let mut kept = Vec::with_capacity(self.tokens.len());
        for (token, word) in std::mem::take(&mut self.tokens).into_iter().zip(decoded) {
            if word.dropped {
                // A line break before a removed word moves to the next word.
                carried = carried.max(token.break_before);
                continue;
            }
            let mut token = token;
            token.break_before = token.break_before.max(carried);
            carried = 0;
            kept.push(token);
        }
        self.tokens = kept;
    }

    /// The edit kind for removed word `k`. A restart whose words are said
    /// again straight after it is a repetition ("the the").
    fn kind_of(&self, decoded: &[DecodedWord], k: usize) -> EditKind {
        match decoded[k].action {
            Action::Filler => EditKind::Filler,
            Action::Corrected | Action::Cue => EditKind::SelfCorrection,
            Action::Restart | Action::Keep => {
                let mut start = k;
                while start > 0
                    && decoded[start - 1].dropped
                    && decoded[start - 1].action == Action::Restart
                {
                    start -= 1;
                }
                let mut end = k + 1;
                while end < decoded.len()
                    && decoded[end].dropped
                    && decoded[end].action == Action::Restart
                {
                    end += 1;
                }
                let length = end - start;
                let repeated = end + length <= self.tokens.len()
                    && (0..length).all(|i| self.lower(start + i) == self.lower(end + i));
                if repeated {
                    EditKind::Repetition
                } else {
                    EditKind::Restart
                }
            }
        }
    }

    /// `text` as one token with the place, line break and quoting of `old`,
    /// or `None` when it does not make exactly one token.
    fn retokenised(old: &Token, text: &str) -> Option<Token> {
        let mut tokens = text::tokenize(text);
        if tokens.len() != 1 {
            return None;
        }
        let mut token = tokens.pop()?;
        token.origin = old.origin;
        token.break_before = old.break_before;
        token.quoted = old.quoted;
        Some(token)
    }
}
