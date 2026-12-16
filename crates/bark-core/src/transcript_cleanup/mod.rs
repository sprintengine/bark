//! The deterministic cleanup of a transcript: spoken commands, the deletion of
//! what speech leaves behind (`remove_disfluencies`), and the punctuation and
//! casing repairs. It uses no model and no network.
//!
//! Every rule needs clear evidence before it fires, and anything ambiguous is
//! left exactly as it was heard, because a wrongly deleted word is worse than
//! a missed fix.
//!
//! The cleanup works line by line. No rule reaches across a line break, a line
//! that nothing changed comes back exactly as it was given, and a line that
//! would lose every letter and digit is restored. The stages and their order
//! follow `shared/cleanup-conformance/README.md`:
//!
//! 1. the dictionary (`dictionary_match::apply_dictionary`), which the
//!    pipeline runs first;
//! 2. spoken commands ("comma", "new line");
//! 3. deletions (`remove_disfluencies`): fillers, stutters, repeats, cue
//!    corrections, restarts and soft fillers. When the caller gives a cleanup
//!    tagger (`crate::tagger`), it makes the deletions of English lines
//!    instead of these rules (`tagged.rs`). Without one, nothing changes;
//! 4. spoken forms (`spoken_forms::write_spoken_forms`);
//! 5. the punctuation tidy, the stray full stop and stray capital rules, the
//!    split contraction ("I d like"), sentence case, and the casual style's
//!    final full stop.

mod commands;
mod deletions;
mod punctuation;
mod tagged;
mod work;

pub(crate) use deletions::is_number;
pub use punctuation::is_salutation_line;
pub(crate) use punctuation::tidy_trail;

use crate::dictionary_match::DictionaryEntry;
use crate::polish_input::Format;
use crate::tagger::WordTagger;
use crate::text::{self, Token};
use serde::{Deserialize, Serialize};
pub(crate) use work::{is_code_like, Work};

/// What every cleanup stage is given besides the text
/// (`shared/cleanup-conformance/README.md`, "Options").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StageOptions {
    /// The dictation language, such as `en`, `en-GB`, `de` or `auto`.
    pub language: String,
    /// Where the text goes. Only `code` changes what a stage does.
    pub format: Format,
    /// The user's dictionary.
    pub dictionary: Vec<DictionaryEntry>,
}

impl StageOptions {
    pub fn new(language: &str) -> Self {
        Self {
            language: language.to_string(),
            ..Self::default()
        }
    }

    /// The English rules run only when the language starts with "en".
    pub fn is_english(&self) -> bool {
        is_english(&self.language)
    }
}

pub fn is_english(language: &str) -> bool {
    language.trim().to_lowercase().starts_with("en")
}

/// One change that the cleanup made to what was heard. The Mac app keeps these
/// on each history item, so the dictation view can list the changes and dim
/// the removed words.
#[derive(Clone, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct CleanupEdit {
    pub kind: EditKind,
    /// The text taken out. It may be empty for a pure insertion, such as a
    /// line break.
    pub removed: String,
    /// The text put in its place. It is empty for a pure removal.
    pub inserted: String,
}

impl CleanupEdit {
    pub fn new(kind: EditKind, removed: &str, inserted: &str) -> Self {
        Self {
            kind,
            removed: removed.to_string(),
            inserted: inserted.to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EditKind {
    /// "um", "uh", and "you know", "I mean" or "like" said as fillers.
    Filler,
    /// Stutters and exact repeats ("the the").
    Repetition,
    /// A clause abandoned and started again with the same words.
    Restart,
    /// "Tuesday, no wait, Wednesday": the wrong part and the cue.
    SelfCorrection,
    /// "new line", "full stop", "comma" and the like.
    SpokenCommand,
    /// Stray full stops, capitals and spacing.
    Punctuation,
    /// A spoken form or a style's layout: an address, an amount, greeting and
    /// sign-off lines, lists, headings and paragraphs.
    #[default]
    Formatting,
    /// The user's dictionary, corrections and snippets.
    Vocabulary,
}

impl EditKind {
    pub const ALL: [EditKind; 8] = [
        EditKind::Filler,
        EditKind::Repetition,
        EditKind::Restart,
        EditKind::SelfCorrection,
        EditKind::SpokenCommand,
        EditKind::Punctuation,
        EditKind::Formatting,
        EditKind::Vocabulary,
    ];
}

/// An edit with where it happened in the original words, for sorting into
/// transcript order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionedEdit {
    pub position: usize,
    pub sequence: usize,
    pub edit: CleanupEdit,
}

pub(crate) fn sorted_edits(mut edits: Vec<PositionedEdit>) -> Vec<CleanupEdit> {
    edits.sort_by_key(|e| (e.position, e.sequence));
    edits.into_iter().map(|e| e.edit).collect()
}

/// The user's cleanup switches. The Mac app keeps them flat in its settings
/// (`cleanupFillers`, `cleanupSelfCorrections`, `cleanupSpokenCommands`), and
/// so does the desktop app.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupSettings {
    /// Fillers, stutters and exact repeats.
    pub remove_fillers: bool,
    /// Restarts and cue corrections ("no wait", "sorry", "scratch that").
    pub fix_self_corrections: bool,
    /// Spoken punctuation and layout commands, spoken forms and the
    /// punctuation tidy.
    pub spoken_commands: bool,
}

impl Default for CleanupSettings {
    fn default() -> Self {
        Self {
            remove_fillers: true,
            fix_self_corrections: true,
            spoken_commands: true,
        }
    }
}

/// Which cleanup steps run. A style picks a set (`Style::cleanup_options`),
/// and the user's switches turn steps off (`restricted_by`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CleanupOptions {
    pub fillers: bool,
    pub repeats: bool,
    pub restarts: bool,
    pub corrections: bool,
    pub spoken_commands: bool,
    /// Spoken symbols and amounts: "slash" as "/", web addresses, file names,
    /// email addresses, "€2" and "5%".
    pub spoken_forms: bool,
    /// Doubled punctuation, stray full stops and capitals, "I d like".
    pub punctuation_tidy: bool,
    /// A capital on the first word of each sentence.
    pub sentence_case: bool,
    /// No full stop at the end of a single short message (the casual style).
    pub drop_final_full_stop_when_short: bool,
}

impl CleanupOptions {
    pub const FULL: CleanupOptions = CleanupOptions {
        fillers: true,
        repeats: true,
        restarts: true,
        corrections: true,
        spoken_commands: true,
        spoken_forms: true,
        punctuation_tidy: true,
        sentence_case: true,
        drop_final_full_stop_when_short: false,
    };

    pub const NONE: CleanupOptions = CleanupOptions {
        fillers: false,
        repeats: false,
        restarts: false,
        corrections: false,
        spoken_commands: false,
        spoken_forms: false,
        punctuation_tidy: false,
        sentence_case: false,
        drop_final_full_stop_when_short: false,
    };

    /// What the deletions and the tidy do without any layout opinion: every
    /// step except sentence case. This is what a fragment that may continue a
    /// sentence gets, and what the polish model is given.
    pub const TIDY: CleanupOptions = CleanupOptions {
        sentence_case: false,
        ..CleanupOptions::FULL
    };

    pub fn is_empty(&self) -> bool {
        *self == Self::NONE
    }

    pub fn restricted_by(mut self, settings: CleanupSettings) -> Self {
        if !settings.remove_fillers {
            self.fillers = false;
            self.repeats = false;
        }
        if !settings.fix_self_corrections {
            self.restarts = false;
            self.corrections = false;
        }
        if !settings.spoken_commands {
            self.spoken_commands = false;
            self.spoken_forms = false;
            self.punctuation_tidy = false;
        }
        self
    }

    fn deletes(&self) -> bool {
        self.fillers || self.repeats || self.restarts || self.corrections
    }
}

impl Default for CleanupOptions {
    fn default() -> Self {
        Self::FULL
    }
}

/// What a cleanup made of a text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanupOutput {
    pub text: String,
    pub edits: Vec<CleanupEdit>,
}

/// One line of a dictation while it is cleaned.
#[derive(Clone, Debug)]
pub(crate) struct Line {
    /// The line as it was given.
    pub original: String,
    /// The empty lines before it, collapsed to at most one.
    pub blank_before: bool,
    pub tokens: Vec<Token>,
    pub edits: Vec<PositionedEdit>,
}

impl Line {
    pub fn changed(&self) -> bool {
        !self.edits.is_empty()
    }

    pub fn text(&self) -> String {
        if self.changed() {
            text::render(&self.tokens, true)
        } else {
            self.original.clone()
        }
    }
}

/// Splits `text` into lines of tokens. Word origins count across the whole
/// text, so edits from different lines sort into transcript order.
pub(crate) fn lines(text: &str) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut origin = 0;
    let mut blank = false;
    for raw in text.split('\n') {
        let mut tokens = text::tokenize(raw);
        if tokens.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        for token in &mut tokens {
            token.origin += origin;
        }
        origin += tokens.len();
        out.push(Line {
            original: raw.to_string(),
            blank_before: blank,
            tokens,
            edits: Vec::new(),
        });
        blank = false;
    }
    out
}

/// The text of cleaned lines, with a blank line where there was one.
pub(crate) fn join_lines(lines: &[Line]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str(if line.blank_before { "\n\n" } else { "\n" });
        }
        out.push_str(&line.text());
    }
    out
}

/// The tokens of cleaned lines as one sequence for a layout, with each line's
/// first word carrying the break before it.
pub(crate) fn flatten(lines: &[Line]) -> Vec<Token> {
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        for (k, token) in line.tokens.iter().enumerate() {
            let mut token = token.clone();
            if k == 0 && i > 0 {
                token.break_before = token
                    .break_before
                    .max(if line.blank_before { 2 } else { 1 });
            }
            out.push(token);
        }
    }
    out
}

/// Runs one step over every line.
fn each_line(lines: &mut [Line], options: &StageOptions, step: impl Fn(&mut Work)) {
    for line in lines.iter_mut() {
        if line.tokens.is_empty() {
            continue;
        }
        let mut work = Work::new(std::mem::take(&mut line.tokens), options);
        step(&mut work);
        line.tokens = work.tokens;
        line.edits.extend(work.edits);
    }
}

/// Runs the cleanup steps that `cleanup` turns on, in the documented order,
/// on lines that the dictionary stage has already seen. With a `tagger`, it
/// makes the deletions of English lines instead of the rules.
pub(crate) fn run(
    lines: &mut [Line],
    cleanup: CleanupOptions,
    options: &StageOptions,
    tagger: Option<&dyn WordTagger>,
) {
    if cleanup.is_empty() {
        return;
    }
    if cleanup.spoken_commands && options.is_english() {
        each_line(lines, options, Work::apply_spoken_commands);
    }
    if cleanup.deletes() {
        remove_disfluencies_in(lines, cleanup, options, tagger);
    }
    if cleanup.spoken_forms && options.is_english() {
        each_line(lines, options, Work::apply_spoken_forms);
    }
    let stray = punctuation::StrayCapitals::for_lines(lines, options);
    each_line(lines, options, |work| {
        if cleanup.punctuation_tidy {
            work.tidy_punctuation(&stray);
        }
        if cleanup.sentence_case {
            work.apply_sentence_case();
        }
    });
    if cleanup.drop_final_full_stop_when_short {
        if let [line] = lines {
            let mut work = Work::new(std::mem::take(&mut line.tokens), options);
            work.drop_final_full_stop_if_short();
            line.tokens = work.tokens;
            line.edits.extend(work.edits);
        }
    }
}

/// The deletions, with the line rule: a line that would be left with no letter
/// or digit is restored exactly as it was. A tagger, when there is one, makes
/// the deletions of English lines. If it fails on a line, the rules do that
/// line.
fn remove_disfluencies_in(
    lines: &mut [Line],
    cleanup: CleanupOptions,
    options: &StageOptions,
    tagger: Option<&dyn WordTagger>,
) {
    let tagger = tagger.filter(|_| options.is_english());
    for line in lines.iter_mut() {
        let before = line.tokens.clone();
        let mut work = Work::new(std::mem::take(&mut line.tokens), options);
        let tagged = tagger.is_some_and(|tagger| work.apply_tagger(tagger, cleanup).is_ok());
        if !tagged {
            work = Work::new(before.clone(), options);
            work.remove_disfluencies(cleanup);
        }
        let emptied = !work
            .tokens
            .iter()
            .any(|t| t.text().chars().any(char::is_alphanumeric));
        if emptied {
            line.tokens = before;
        } else {
            line.tokens = work.tokens;
            line.edits.extend(work.edits);
        }
    }
}

/// Cleans `text` with `cleanup`. Line breaks that the speaker asked for are
/// kept as "\n".
pub fn clean(text: &str, cleanup: CleanupOptions, options: &StageOptions) -> CleanupOutput {
    let mut lines = lines(text);
    run(&mut lines, cleanup, options, None);
    let edits = lines.iter().flat_map(|l| l.edits.clone()).collect();
    CleanupOutput {
        text: join_lines(&lines),
        edits: sorted_edits(edits),
    }
}

/// The deletions stage (`shared/cleanup-conformance/README.md`, "Stage 2"):
/// fillers, stutters, repeated phrases, cue corrections, restarts and soft
/// fillers, removed line by line.
pub fn remove_disfluencies(text: &str, options: &StageOptions) -> String {
    let mut lines = lines(text);
    remove_disfluencies_in(&mut lines, CleanupOptions::FULL, options, None);
    rebuild(text, &lines)
}

/// The text of `lines`, keeping every line that nothing changed exactly as it
/// was in `text`, blank lines included.
pub(crate) fn rebuild(text: &str, lines: &[Line]) -> String {
    if lines.iter().all(|l| !l.changed()) {
        return text.to_string();
    }
    let mut cleaned = lines.iter();
    text.split('\n')
        .map(|raw| {
            if raw.split_whitespace().next().is_none() {
                return raw.to_string();
            }
            cleaned.next().map(Line::text).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The cleanup that needs no layout opinion (`CleanupOptions::TIDY`): what the
/// polish model is given, and what a host answers without a model.
/// `capitalised_terms` are the dictionary and pack terms that the text writes
/// out: a word of one that is written with a capital keeps it.
pub fn tidy(text: &str, language: &str, capitalised_terms: &[String]) -> String {
    let options = StageOptions {
        language: language.to_string(),
        format: Format::Plain,
        dictionary: capitalised_terms
            .iter()
            .map(|term| DictionaryEntry::new(term))
            .collect(),
    };
    let mut lines = lines(text);
    run(&mut lines, CleanupOptions::TIDY, &options, None);
    rebuild(text, &lines)
}

#[cfg(test)]
mod tests;
