//! Spoken commands: "new line", "new paragraph", "full stop", "period",
//! "comma", "question mark", "exclamation mark" and "semicolon". They run
//! before the deletions, because the deletion rules read the punctuation that
//! they write.

use super::{EditKind, Work};
use crate::lexicon::{self, has};
use crate::text;

#[derive(Clone, Copy)]
enum Command {
    Punctuation(&'static str),
    LineBreak(u8),
}

const COMMANDS: &[(&[&str], Command)] = &[
    (&["new", "paragraph"], Command::LineBreak(2)),
    (&["next", "paragraph"], Command::LineBreak(2)),
    (&["new", "line"], Command::LineBreak(1)),
    (&["newline"], Command::LineBreak(1)),
    (&["full", "stop"], Command::Punctuation(".")),
    (&["period"], Command::Punctuation(".")),
    (&["comma"], Command::Punctuation(",")),
    (&["question", "mark"], Command::Punctuation("?")),
    (&["exclamation", "mark"], Command::Punctuation("!")),
    (&["exclamation", "point"], Command::Punctuation("!")),
    (&["semicolon"], Command::Punctuation(";")),
];

/// Words before a command word that make it an ordinary noun ("the Oxford
/// comma", "a trial period", "a new line of products").
const NOUN_MODIFIERS: &[&str] = &[
    "oxford",
    "serial",
    "big",
    "huge",
    "giant",
    "real",
    "trial",
    "grace",
    "notice",
    "waiting",
    "time",
    "cooling-off",
    "cooling",
    "probation",
    "probationary",
    "holding",
    "billing",
    "reporting",
    "rest",
    "test",
    "sample",
    "summer",
    "school",
    "free",
    "menstrual",
    "heavy",
    "light",
    "initial",
    "long",
    "short",
    "same",
    "whole",
    "entire",
    "honeymoon",
    "transition",
    "transitional",
    "follow-up",
    "review",
    "recovery",
    "incubation",
    "lock-in",
    "lockout",
    "sales",
    "tax",
    "accounting",
    "financial",
    "fiscal",
    "fourth",
    "first",
    "second",
    "third",
    "last",
    "next",
    "final",
    "extra",
    "missing",
    "stray",
    "every",
    "one",
    "single",
    "inverted",
    "brand",
];

/// Words after a command word that make it an ordinary noun.
const NOUN_FOLLOWERS: &[&str] = &[
    "of",
    "for",
    "separated",
    "delimited",
    "splice",
    "splices",
    "sign",
    "over",
    "about",
    "is",
    "was",
    "has",
    "had",
    "there",
    "here",
    "key",
    "button",
    "character",
    "after",
    "between",
    "in",
    "item",
    "items",
    "manager",
    "managers",
    "extension",
    "extensions",
    "number",
    "numbers",
    "rental",
];

/// Lowercase words that plainly begin a new sentence after a spoken "period".
const SENTENCE_OPENERS: &[&str] = &[
    "the", "this", "my", "our", "your", "see", "thanks", "thank", "please", "can", "could",
    "would", "will", "also", "talk", "speak", "call", "ring", "send", "take", "let", "let's",
    "hope", "looking", "best",
];

impl Work {
    pub fn apply_spoken_commands(&mut self) {
        let mut i = 1;
        while i < self.len() {
            let Some((length, command)) = self.match_command(i) else {
                i += 1;
                continue;
            };
            let end = i + length;
            let removed = text::join(&self.tokens[i..end]);
            let position = self.tokens[i].origin;
            let break_before = self.tokens[i].break_before;
            match command {
                Command::Punctuation(mark) => {
                    let p = i - 1;
                    let terminal = mark != "," && mark != ";";
                    if !(terminal && self.tokens[p].ends_sentence()) {
                        let mut trail = Self::stripping_pause(&self.tokens[p].trail);
                        if trail.ends_with('.') && !trail.ends_with("...") {
                            trail.pop();
                        }
                        self.tokens[p].trail = trail + mark;
                    }
                    self.tokens.drain(i..end);
                    if i < self.len() {
                        let next = &mut self.tokens[i];
                        next.break_before = next.break_before.max(break_before);
                        if terminal {
                            if !next.quoted {
                                next.capitalise();
                            }
                        } else if next.is_capitalised()
                            && !next.is_all_caps()
                            && lexicon::is_function_word(next.lower())
                            && !Self::is_i_form(next.lower())
                        {
                            next.lowercase_first();
                        }
                    }
                    self.record(EditKind::SpokenCommand, &removed, mark, position);
                }
                Command::LineBreak(count) => {
                    self.tokens.drain(i..end);
                    if i < self.len() {
                        let next = &mut self.tokens[i];
                        next.break_before = next.break_before.max(count);
                        if !next.quoted {
                            next.capitalise();
                        }
                    }
                    self.record(
                        EditKind::SpokenCommand,
                        &removed,
                        &"\n".repeat(count as usize),
                        position,
                    );
                }
            }
        }
    }

    fn match_command(&self, i: usize) -> Option<(usize, Command)> {
        for (words, command) in COMMANDS {
            let end = i + words.len();
            if end > self.len() {
                continue;
            }
            let matches = (0..words.len()).all(|k| {
                let t = &self.tokens[i + k];
                t.lower() == words[k] && !t.quoted && t.lead.is_empty()
            });
            if !matches {
                continue;
            }
            // Inner words carry no punctuation: "new, line" is not a command.
            if !(i..end - 1).all(|k| self.tokens[k].trail.is_empty()) {
                continue;
            }
            let previous = &self.tokens[i - 1];
            if previous.is_punctuation_only() {
                continue;
            }
            if has(lexicon::DETERMINERS, previous.lower()) || has(NOUN_MODIFIERS, previous.lower())
            {
                continue;
            }
            if has(lexicon::PREPOSITIONS, previous.lower()) && !previous.has_pause() {
                continue;
            }
            if end < self.len()
                && self.tokens[end - 1].trail.is_empty()
                && has(NOUN_FOLLOWERS, self.lower(end))
            {
                continue;
            }
            if *words == ["period"] {
                // "period" is a full stop only at the end, or before a new
                // sentence.
                let at_end = end == self.len();
                let before_sentence = !at_end
                    && (self.tokens[end - 1].ends_sentence()
                        || self.tokens[end].is_capitalised()
                        || self.matches_any_command(end)
                        || has(lexicon::SUBJECT_PRONOUNS, self.lower(end))
                        || has(SENTENCE_OPENERS, self.lower(end)));
                if !(at_end || before_sentence) {
                    continue;
                }
            }
            return Some((words.len(), *command));
        }
        None
    }

    fn matches_any_command(&self, i: usize) -> bool {
        COMMANDS.iter().any(|(words, _)| {
            i + words.len() <= self.len() && (0..words.len()).all(|k| self.lower(i + k) == words[k])
        })
    }
}
