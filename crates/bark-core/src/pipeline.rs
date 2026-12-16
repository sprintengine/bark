//! One dictation's text, from what the speech model heard to what is typed:
//! the dictionary stage, the cleanup that the caller asks for, the user's
//! corrections and snippets, and the style's layout. It is pure and fast: a
//! typical dictation takes well under two milliseconds.

use std::sync::Arc;

use crate::corrections::{self, Correction, Snippet};
use crate::dictionary_match;
use crate::layout;
use crate::style::Style;
use crate::tagger::WordTagger;
use crate::text::{self, Token};
use crate::transcript_cleanup::{
    self, CleanupEdit, CleanupOptions, EditKind, PositionedEdit, StageOptions,
};

/// What a dictation is processed with besides its text.
#[derive(Clone, Debug, Default)]
pub struct Dictation {
    pub language: String,
    /// The style whose layout the text gets.
    pub style: Style,
    /// The cleanup steps to run. The Mac app passes its style's options as the
    /// user's switches allow (`Style::cleanup_options` and
    /// `CleanupOptions::restricted_by`). The desktop app passes
    /// `CleanupOptions::TIDY`, because its polish model or the caret decides
    /// the casing.
    pub cleanup: CleanupOptions,
    /// The user's dictionary terms.
    pub vocabulary: Vec<String>,
    /// Other terms that keep their capitals where the text writes them, such
    /// as the vocabulary pack terms in it. The dictionary stage does not write
    /// them in.
    pub kept_terms: Vec<String>,
    pub corrections: Vec<Correction>,
    pub snippets: Vec<Snippet>,
    /// The speech model that heard the dictation, for scoped corrections.
    pub speech_model: String,
    /// Line breaks and layouts over several lines are allowed.
    pub allows_multiline: bool,
    /// Rich text may be produced alongside plain text.
    pub allows_rich_text: bool,
    /// Lay the text out for the style. Off, the text keeps its spoken line
    /// breaks and gets no greeting, list or heading layout.
    pub layout: bool,
    /// The user's spoken commands switch, which also turns the layout's spoken
    /// cues ("heading", "bullet point") on and off.
    pub spoken_cues: bool,
    /// The cleanup tagger, when the caller has loaded one. It makes the
    /// deletions of English text instead of the rules (`crate::tagger`).
    /// Without one, the rules do, and the output is what it always was.
    pub tagger: Option<Arc<dyn WordTagger>>,
}

/// A processed dictation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Processed {
    /// The cleaned text with its spoken line breaks, before the layout.
    pub text: String,
    /// The text to type: the layout's plain text.
    pub plain_text: String,
    /// The layout's HTML, for the styles that produce it.
    pub html: Option<String>,
    /// Every change, in transcript order.
    pub edits: Vec<CleanupEdit>,
    /// How many corrections and snippets were applied.
    pub corrections_applied: usize,
}

pub fn process(raw: &str, dictation: &Dictation) -> Processed {
    let trimmed = raw.trim();
    let dictionary = corrections::dictionary(
        &dictation.vocabulary,
        &dictation.corrections,
        &dictation.speech_model,
    );
    let options = StageOptions {
        language: dictation.language.clone(),
        format: dictation.style.format(),
        dictionary,
    };
    let mut lines = transcript_cleanup::lines(trimmed);
    for line in lines.iter_mut() {
        let edits = dictionary_match::apply_to_tokens(&mut line.tokens, &options);
        line.edits.extend(edits);
    }
    let mut options = options;
    options.dictionary.extend(
        dictation
            .kept_terms
            .iter()
            .map(|term| dictionary_match::DictionaryEntry::new(term)),
    );
    transcript_cleanup::run(
        &mut lines,
        dictation.cleanup,
        &options,
        dictation.tagger.as_deref(),
    );
    let mut edits: Vec<PositionedEdit> = lines.iter().flat_map(|l| l.edits.clone()).collect();
    let mut tokens = transcript_cleanup::flatten(&lines);

    // The user's corrections and snippets, on the cleaned words.
    let before = text::render(&tokens, true);
    let (corrected, fixed) =
        corrections::apply_corrections(&before, &dictation.corrections, &dictation.speech_model);
    let (expanded, expanded_count) = corrections::expand_snippets(&corrected, &dictation.snippets);
    if expanded != before {
        let (aligned, changes) = align(&tokens, &text::tokenize(&expanded));
        tokens = aligned;
        edits.extend(changes);
    }

    let text = text::render(&tokens, dictation.allows_multiline);
    let (plain_text, html) = if dictation.layout {
        let (plain, html, layout_edits) = layout::lay_out(
            &tokens,
            dictation.style,
            dictation.allows_multiline,
            dictation.allows_rich_text,
            dictation.spoken_cues,
        );
        edits.extend(layout_edits);
        (plain, html)
    } else {
        (text.clone(), None)
    };
    Processed {
        text,
        plain_text,
        html,
        edits: transcript_cleanup::sorted_edits(edits),
        corrections_applied: fixed + expanded_count,
    }
}

/// Re-tokenised text lined up with the words that it came from, so that the
/// corrected words keep their original positions and edits stay in transcript
/// order. Common words keep their origin, and each changed run becomes one
/// vocabulary edit.
pub(crate) fn align(old: &[Token], new: &[Token]) -> (Vec<Token>, Vec<PositionedEdit>) {
    let mut result = new.to_vec();
    let mut changes = Vec::new();
    let same = |a: &Token, b: &Token| a.text() == b.text();
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && same(&old[prefix], &new[prefix]) {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && same(&old[old.len() - 1 - suffix], &new[new.len() - 1 - suffix])
    {
        suffix += 1;
    }
    for i in 0..prefix {
        result[i].origin = old[i].origin;
        result[i].quoted = old[i].quoted;
    }
    for k in 0..suffix {
        let (n, o) = (new.len() - 1 - k, old.len() - 1 - k);
        result[n].origin = old[o].origin;
        result[n].quoted = old[o].quoted;
    }
    let a = &old[prefix..old.len() - suffix];
    let b = &new[prefix..new.len() - suffix];
    // The longest common subsequence of the middle.
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if same(&a[i], &b[j]) {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let fallback = old.get(prefix).or(old.last()).map_or(0, |t| t.origin);
    let mut removed: Vec<String> = Vec::new();
    let mut inserted: Vec<String> = Vec::new();
    let mut run_position: Option<usize> = None;
    let mut sequence = 0;
    let mut flush = |removed: &mut Vec<String>,
                     inserted: &mut Vec<String>,
                     run_position: &mut Option<usize>| {
        if !removed.is_empty() || !inserted.is_empty() {
            sequence += 1;
            changes.push(PositionedEdit {
                position: run_position.unwrap_or(fallback),
                sequence: usize::MAX / 2 + sequence,
                edit: CleanupEdit::new(
                    EditKind::Vocabulary,
                    &removed.join(" "),
                    &inserted.join(" "),
                ),
            });
        }
        removed.clear();
        inserted.clear();
        *run_position = None;
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && same(&a[i], &b[j]) {
            flush(&mut removed, &mut inserted, &mut run_position);
            result[prefix + j].origin = a[i].origin;
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || lcs[i][j + 1] >= lcs[i + 1][j]) {
            inserted.push(b[j].text());
            let origin = a.get(i).or(a.last()).map_or(fallback, |t| t.origin);
            result[prefix + j].origin = origin;
            run_position.get_or_insert(origin);
            j += 1;
        } else {
            removed.push(a[i].text());
            run_position.get_or_insert(a[i].origin);
            i += 1;
        }
    }
    flush(&mut removed, &mut inserted, &mut run_position);
    (result, changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dictation(style: Style) -> Dictation {
        Dictation {
            language: "en".into(),
            style,
            cleanup: style.cleanup_options(),
            speech_model: "m".into(),
            allows_multiline: true,
            allows_rich_text: true,
            layout: true,
            spoken_cues: true,
            ..Dictation::default()
        }
    }

    #[test]
    fn runs_the_dictionary_cleanup_and_corrections_in_order() {
        let mut d = dictation(Style::Clean);
        d.vocabulary = vec!["Amoxicillin".into()];
        d.corrections = vec![Correction {
            enabled: true,
            from: "fair spoken".into(),
            to: "Fairspoken".into(),
            case_sensitive: false,
            whole_phrase: true,
            models: Vec::new(),
        }];
        let out = process("um give amoxicillin to fair spoken", &d);
        assert_eq!(out.plain_text, "Give Amoxicillin to Fairspoken");
        assert_eq!(out.corrections_applied, 1);
        let kinds: Vec<EditKind> = out.edits.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![
                EditKind::Filler,
                EditKind::Punctuation,
                EditKind::Vocabulary,
                EditKind::Vocabulary
            ]
        );
    }

    #[test]
    fn verbatim_only_applies_the_dictionary_and_corrections() {
        let mut d = dictation(Style::Verbatim);
        d.snippets = vec![Snippet {
            enabled: true,
            trigger: "my email".into(),
            expansion: "dev@example.com".into(),
        }];
        assert_eq!(
            process("um send it to my email", &d).plain_text,
            "um send it to dev@example.com"
        );
    }

    #[test]
    fn a_line_break_is_dropped_where_only_one_line_fits() {
        let mut d = dictation(Style::Clean);
        d.allows_multiline = false;
        assert_eq!(
            process("first line new line second line", &d).plain_text,
            "First line Second line"
        );
    }
}
