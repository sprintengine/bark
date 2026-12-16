//! A style's layout of cleaned words: plain text, and minimal HTML for email,
//! notes and documents. Only spoken words are reshaped. A greeting or a
//! sign-off moves to its own line only when the speaker said one, and nothing
//! is invented.

use std::collections::HashSet;

use crate::lexicon::{self, has};
use crate::style::Style;
use crate::text::{self, Token};
use crate::transcript_cleanup::{self, CleanupEdit, EditKind, PositionedEdit};

/// A laid-out dictation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LayoutOutput {
    pub plain_text: String,
    /// Minimal HTML, only for the styles that produce it and when rich text is
    /// allowed.
    pub html: Option<String>,
    pub edits: Vec<CleanupEdit>,
}

/// Lays out `text`, which is already cleaned, for `style`. Without
/// `spoken_cues` (the user's spoken commands switch), "heading", "bullet
/// point" and "number one" stay words.
pub fn format_text(
    text: &str,
    style: Style,
    multiline: bool,
    rich_text: bool,
    spoken_cues: bool,
) -> LayoutOutput {
    let tokens = text::tokenize(text);
    let (plain_text, html, edits) = lay_out(&tokens, style, multiline, rich_text, spoken_cues);
    LayoutOutput {
        plain_text,
        html,
        edits: transcript_cleanup::sorted_edits(edits),
    }
}

pub(crate) fn lay_out(
    tokens: &[Token],
    style: Style,
    multiline: bool,
    rich_text: bool,
    spoken_cues: bool,
) -> (String, Option<String>, Vec<PositionedEdit>) {
    if !multiline {
        return (text::render(tokens, false), None, Vec::new());
    }
    let mut layout = Layout::new(tokens.to_vec());
    match style {
        Style::Email => layout.lay_out_email(),
        Style::Notes | Style::Document => {
            if spoken_cues {
                layout.lay_out_structured();
            } else {
                layout.blocks = paragraphs(&layout.t);
            }
        }
        Style::Verbatim | Style::Casual | Style::Clean | Style::Code => {
            return (text::render(tokens, true), None, Vec::new());
        }
    }
    let html = (rich_text && style.produces_html()).then(|| layout.html());
    (layout.plain(), html, layout.edits)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Block {
    /// Lines of words.
    Paragraph(Vec<Vec<Token>>),
    Heading(Vec<Token>),
    List {
        ordered: bool,
        items: Vec<Vec<Token>>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cue {
    Bullet,
    Numbered(usize),
    /// An ordinal word ("first", "secondly"). Zero is "finally" or "lastly",
    /// which continue a list whatever its number.
    Ordinal(usize),
    Heading,
}

const GREETINGS: &[&str] = &[
    "hi",
    "hello",
    "hey",
    "hiya",
    "dear",
    "morning",
    "afternoon",
    "evening",
];
const GREETING_NAMES: &[&str] = &[
    "team",
    "all",
    "everyone",
    "everybody",
    "folks",
    "both",
    "there",
    "guys",
    "y'all",
];
/// Titles that may follow a greeting ("Dear Dr Byrne").
const TITLES: &[&str] = &[
    "mr",
    "mrs",
    "ms",
    "miss",
    "dr",
    "prof",
    "professor",
    "sir",
    "madam",
    "father",
    "sister",
];
const SIGN_OFFS: &[&[&str]] = &[
    &["kind", "regards"],
    &["best", "regards"],
    &["warm", "regards"],
    &["warmest", "regards"],
    &["many", "thanks"],
    &["thanks", "very", "much"],
    &["thank", "you", "very", "much"],
    &["thanks", "so", "much"],
    &["thanks", "a", "million"],
    &["thanks", "a", "lot"],
    &["thanks", "again"],
    &["thank", "you"],
    &["thanks"],
    &["cheers"],
    &["regards"],
    &["all", "the", "best"],
    &["best", "wishes"],
    &["best"],
    &["talk", "soon"],
    &["speak", "soon"],
    &["take", "care"],
    &["yours", "sincerely"],
    &["yours", "faithfully"],
    &["sincerely"],
    &["yours"],
    &["love"],
    &["see", "you", "soon"],
];
/// Sign-offs that need a name after them to count ("Best, Aoife", never
/// "Best." alone).
const SIGN_OFFS_NEEDING_NAME: &[&[&str]] = &[&["best"], &["yours"], &["love"], &["regards"]];
const TOPIC_MARKERS: &[&[&str]] = &[
    &["also"],
    &["separately"],
    &["secondly"],
    &["finally"],
    &["lastly"],
    &["additionally"],
    &["meanwhile"],
    &["regarding"],
    &["on", "another", "note"],
    &["one", "more", "thing"],
    &["another", "thing"],
    &["in", "other", "news"],
    &["by", "the", "way"],
    &["as", "for"],
    &["in", "the", "meantime"],
];

fn ordinal(word: &str) -> Option<usize> {
    Some(match word {
        "first" | "firstly" => 1,
        "second" | "secondly" => 2,
        "third" | "thirdly" => 3,
        "fourth" | "fourthly" => 4,
        "fifth" | "fifthly" => 5,
        "sixth" => 6,
        "seventh" => 7,
        "eighth" => 8,
        "ninth" => 9,
        "tenth" => 10,
        _ => return None,
    })
}

fn number_name(word: &str) -> Option<usize> {
    const NAMES: [&str; 10] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    const DIGITS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"];
    NAMES
        .iter()
        .position(|n| *n == word)
        .or_else(|| DIGITS.iter().position(|n| *n == word))
        .map(|i| i + 1)
}

struct Layout {
    t: Vec<Token>,
    blocks: Vec<Block>,
    edits: Vec<PositionedEdit>,
    sequence: usize,
    /// "bullet point" pairs in the whole dictation. Two or more make a list
    /// wherever they sit. They are counted once, when the structured layout
    /// starts.
    bullet_cue_count: usize,
}

impl Layout {
    fn new(t: Vec<Token>) -> Self {
        Self {
            t,
            blocks: Vec::new(),
            edits: Vec::new(),
            sequence: 0,
            bullet_cue_count: 0,
        }
    }

    fn record(&mut self, removed: &str, inserted: &str, position: usize) {
        self.sequence += 1;
        self.edits.push(PositionedEdit {
            position,
            sequence: self.sequence,
            edit: CleanupEdit::new(EditKind::Formatting, removed, inserted),
        });
    }

    fn is_sentence_start(&self, i: usize) -> bool {
        i == 0
            || self.t[i].break_before > 0
            || self.t[i - 1].ends_sentence()
            || self.t[i - 1].trail.ends_with(':')
    }

    // Email.

    fn lay_out_email(&mut self) {
        if self.t.is_empty() {
            return;
        }
        let greeting_end = self.find_greeting();
        let body_start = greeting_end.map_or(0, |g| g + 1);
        let sign_off = self.find_sign_off(body_start);
        if let Some(g) = greeting_end {
            let before = self.t[g].text();
            let closers: String = self.t[g]
                .trail
                .chars()
                .filter(|c| "\"”')".contains(*c))
                .collect();
            self.t[g].trail = format!(",{closers}");
            self.t[g + 1].break_before = 2;
            self.t[g + 1].capitalise();
            let inserted = format!("{}\n\n", self.t[g].text());
            let origin = self.t[g].origin;
            self.record(&before, &inserted, origin);
        }
        if let Some((s, name_start)) = sign_off {
            self.t[s].break_before = 2;
            self.t[s].capitalise();
            let count = self.t.len();
            let phrase_end = name_start.unwrap_or(count) - 1;
            let before_phrase = self.t[phrase_end].text();
            if let Some(n) = name_start {
                self.t[phrase_end].trail = ",".to_string();
                self.t[n].break_before = 1;
                self.t[count - 1].trail = strip_final_stop(&self.t[count - 1].trail);
            } else {
                self.t[phrase_end].trail = strip_final_stop(&self.t[phrase_end].trail);
            }
            let origin = self.t[s].origin;
            self.record("", "\n\n", origin);
            let inserted = if name_start.is_none() {
                self.t[phrase_end].text()
            } else {
                format!("{}\n", self.t[phrase_end].text())
            };
            self.record(&before_phrase, &inserted, origin);
        }
        let end = sign_off.map_or(self.t.len(), |(s, _)| s);
        self.split_topic_paragraphs(body_start, end);
        self.blocks = paragraphs(&self.t);
    }

    /// The index of the greeting's last word: "Hi Aoife," "Dear Mr Byrne,"
    /// "Hello team".
    fn find_greeting(&self) -> Option<usize> {
        let t = &self.t;
        if t.len() < 3 || t[0].quoted {
            return None;
        }
        let first = t[0].lower();
        let good = first == "good"
            && matches!(t[1].lower(), "morning" | "afternoon" | "evening")
            && t[0].trail.is_empty();
        if !has(GREETINGS, first) && !good {
            return None;
        }
        let mut i = usize::from(first == "good");
        let mut names = 0;
        while !t[i].has_pause() && i + 1 < t.len() && names < 4 && t[i + 1].break_before == 0 {
            let next = &t[i + 1];
            let is_name = (next.is_capitalised()
                && !has(lexicon::NOT_NAMES, next.lower())
                && !next.lower().starts_with("i'")
                && next.lower() != "i")
                || has(GREETING_NAMES, next.lower())
                || has(TITLES, next.lower().trim_matches('.'));
            if !is_name {
                break;
            }
            i += 1;
            names += 1;
        }
        if t[i].trail.contains('?') {
            return None;
        }
        let bare = matches!(first, "hi" | "hello" | "hey" | "hiya");
        if names == 0 && !t[i].has_pause() && !bare {
            return None;
        }
        if first == "dear" && names == 0 {
            return None;
        }
        // Something has to follow.
        (i + 1 < t.len()).then_some(i)
    }

    /// The final sentence when it is only a sign-off and an optional name: its
    /// first word, and the name's first word.
    fn find_sign_off(&self, body_start: usize) -> Option<(usize, Option<usize>)> {
        let t = &self.t;
        let mut s = t.len() - 1;
        while s > 0 && !self.is_sentence_start(s) {
            s -= 1;
        }
        if s <= body_start || t[s].quoted {
            return None;
        }
        for phrase in SIGN_OFFS {
            let end = s + phrase.len();
            if end > t.len() || !(0..phrase.len()).all(|k| t[s + k].lower() == phrase[k]) {
                continue;
            }
            if !(s..end - 1).all(|k| t[k].trail.is_empty()) {
                continue;
            }
            let name_count = t.len() - end;
            if name_count == 0 {
                if SIGN_OFFS_NEEDING_NAME.contains(phrase) {
                    return None;
                }
                return Some((s, None));
            }
            let names_ok = name_count <= 3
                && (end..t.len()).all(|k| {
                    t[k].is_capitalised() && !t[k].quoted && !has(lexicon::NOT_NAMES, t[k].lower())
                })
                && (end..t.len() - 1).all(|k| t[k].trail.is_empty());
            if !names_ok {
                return None;
            }
            return Some((s, Some(end)));
        }
        None
    }

    /// Long bodies only: a new paragraph before "Also, …", "Separately, …"
    /// and the like.
    fn split_topic_paragraphs(&mut self, start: usize, end: usize) {
        if start >= end || (start + 1..end).any(|k| self.t[k].break_before > 0) {
            return;
        }
        let starts: Vec<usize> = (start..end)
            .filter(|&k| k == start || self.is_sentence_start(k))
            .collect();
        if starts.len() < 4 {
            return;
        }
        for &s in &starts[1..] {
            for marker in TOPIC_MARKERS {
                if s + marker.len() < end
                    && (0..marker.len()).all(|k| self.t[s + k].lower() == marker[k])
                {
                    self.t[s].break_before = 2;
                    let origin = self.t[s].origin;
                    self.record("", "\n\n", origin);
                    break;
                }
            }
        }
    }

    // Notes and documents.

    /// A spoken cue at `i` and how many words it takes.
    fn cue(&self, i: usize, list_open: bool) -> Option<(Cue, usize)> {
        let t = &self.t;
        let token = &t[i];
        if token.quoted {
            return None;
        }
        let previous_is_determiner =
            i > 0 && has(lexicon::DETERMINERS, t[i - 1].lower()) && !t[i - 1].has_pause();
        let set_off = |i: usize| self.is_sentence_start(i) || t[i - 1].has_pause();
        // "bullet point" (never "points": "use bullet points for the summary"
        // is prose) at the start of a sentence or after a pause, or anywhere
        // once the dictation has another one.
        if token.lower() == "bullet"
            && !previous_is_determiner
            && i + 2 < t.len()
            && t[i + 1].lower() == "point"
            && token.trail.is_empty()
            && (set_off(i) || list_open || self.bullet_cue_count >= 2)
        {
            return Some((Cue::Bullet, 2));
        }
        if matches!(token.lower(), "next" | "new")
            && i + 1 < t.len()
            && token.trail.is_empty()
            && !previous_is_determiner
        {
            let w = t[i + 1].lower();
            if w == "bullet" {
                let length = if i + 2 < t.len()
                    && t[i + 2].lower() == "point"
                    && t[i + 1].trail.is_empty()
                {
                    3
                } else {
                    2
                };
                return Some((Cue::Bullet, length));
            }
            if list_open && (w == "item" || w == "point") {
                return Some((Cue::Bullet, 2));
            }
        }
        if token.lower() == "number"
            && token.trail.is_empty()
            && i + 1 < t.len()
            && !previous_is_determiner
        {
            if let Some(n) = number_name(t[i + 1].lower()) {
                if set_off(i) || list_open {
                    return Some((Cue::Numbered(n), 2));
                }
            }
        }
        if let Some(n) = ordinal(token.lower()) {
            if self.is_sentence_start(i)
                && i + 1 < t.len()
                && (token.has_pause() || token.lower().ends_with("ly"))
            {
                return Some((Cue::Ordinal(n), 1));
            }
        }
        if matches!(token.lower(), "finally" | "lastly")
            && self.is_sentence_start(i)
            && token.has_pause()
            && i + 1 < t.len()
        {
            return Some((Cue::Ordinal(0), 1));
        }
        if token.lower() == "heading" && self.is_sentence_start(i) && i + 1 < t.len() {
            return Some((Cue::Heading, 1));
        }
        None
    }

    fn lay_out_structured(&mut self) {
        self.bullet_cue_count = (0..self.t.len().saturating_sub(1))
            .filter(|&k| {
                self.t[k].lower() == "bullet"
                    && self.t[k + 1].lower() == "point"
                    && !self.t[k].quoted
            })
            .count();
        // Numbered and ordinal lists count only as a sequence from one.
        let numbered = self.sequence_cues(|cue| match cue {
            Cue::Numbered(n) => Some(n),
            _ => None,
        });
        let ordinal = self.sequence_cues(|cue| match cue {
            Cue::Ordinal(n) => Some(n),
            _ => None,
        });
        let mut builder = Builder::default();
        let mut i = 0;
        while i < self.t.len() {
            if self.t[i].break_before == 2 && builder.list.is_some() {
                builder.flush_list();
            }
            if let Some((kind, length)) = self.cue(i, builder.list.is_some()) {
                let open_ordered = builder.list.as_ref().map(|(ordered, _)| *ordered);
                let (accepted, ordered) = match kind {
                    Cue::Bullet => (true, open_ordered.unwrap_or(false)),
                    Cue::Numbered(_) => (numbered.contains(&i), true),
                    Cue::Ordinal(n) => (
                        ordinal.contains(&i) || (n == 0 && open_ordered == Some(true)),
                        true,
                    ),
                    Cue::Heading => {
                        if let Some(end) = self.heading_end(i + 1, i) {
                            builder.flush_list();
                            builder.flush_paragraph();
                            let words = self.t[i + 1..=end].to_vec();
                            builder.out.push(Block::Heading(clean_item(words)));
                            let removed = self.t[i].text();
                            let origin = self.t[i].origin;
                            self.record(&removed, "", origin);
                            i = end + 1;
                            if i < self.t.len() {
                                self.t[i].break_before = self.t[i].break_before.max(2);
                            }
                            continue;
                        }
                        (false, false)
                    }
                };
                if accepted {
                    builder.flush_item();
                    if builder.list.as_ref().is_none_or(|(o, _)| *o != ordered) {
                        builder.flush_list();
                        builder.flush_paragraph();
                        builder.list = Some((ordered, Vec::new()));
                    }
                    let count = builder.list.as_ref().map_or(0, |(_, items)| items.len());
                    let marker = if ordered {
                        format!("{}. ", count + 1)
                    } else {
                        "- ".to_string()
                    };
                    let removed = text::join(&self.t[i..i + length]);
                    let origin = self.t[i].origin;
                    self.record(&removed, &marker, origin);
                    i += length;
                    continue;
                }
            }
            if builder.list.is_some() {
                let mut token = self.t[i].clone();
                if builder.item.is_empty() {
                    token.break_before = 0;
                }
                builder.item.push(token);
            } else {
                builder.paragraph.push(self.t[i].clone());
            }
            i += 1;
        }
        builder.flush_list();
        builder.flush_paragraph();
        self.blocks = builder
            .out
            .into_iter()
            .map(|block| match block {
                Block::List { ordered, items } => Block::List {
                    ordered,
                    items: items
                        .into_iter()
                        .map(clean_item)
                        .filter(|item| !item.is_empty())
                        .collect(),
                },
                other => other,
            })
            .collect();
    }

    /// The indices of numbered or ordinal cues that run 1, 2, 3 and on, at
    /// least two of them.
    fn sequence_cues(&self, number: impl Fn(Cue) -> Option<usize>) -> HashSet<usize> {
        let mut found: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < self.t.len() {
            if let Some((kind, length)) = self.cue(i, !found.is_empty()) {
                if let Some(n) = number(kind) {
                    let expected = found.last().map_or(0, |f| f.1) + 1;
                    if n == expected || (n == 0 && !found.is_empty()) {
                        found.push((i, if n == 0 { expected } else { n }));
                    } else if n == 1 {
                        if found.len() >= 2 {
                            break;
                        }
                        found = vec![(i, 1)];
                    }
                    i += length;
                    continue;
                }
            }
            i += 1;
        }
        if found.len() >= 2 {
            found.into_iter().map(|f| f.0).collect()
        } else {
            HashSet::new()
        }
    }

    /// "Heading: shopping list" or "Heading, shopping list", or a heading
    /// followed by a line break or a list: the heading's last word, at most
    /// eight words in.
    fn heading_end(&self, s: usize, cue: usize) -> Option<usize> {
        let t = &self.t;
        if s >= t.len() {
            return None;
        }
        let mut e = s;
        while e < t.len() - 1 && !t[e].has_pause() && t[e + 1].break_before == 0 && e - s < 8 {
            e += 1;
        }
        if e - s >= 8 {
            return None;
        }
        let marked_by_cue = t[cue].trail.ends_with(':') || t[cue].trail.ends_with(',');
        let followed_by_break =
            e + 1 < t.len() && (t[e + 1].break_before > 0 || self.cue(e + 1, false).is_some());
        (marked_by_cue || followed_by_break).then_some(e)
    }

    // Rendering.

    fn plain(&self) -> String {
        self.blocks
            .iter()
            .map(|block| match block {
                Block::Paragraph(lines) => lines
                    .iter()
                    .map(|l| text::join(l))
                    .collect::<Vec<_>>()
                    .join("\n"),
                Block::Heading(words) => text::join(words),
                Block::List { ordered, items } => items
                    .iter()
                    .enumerate()
                    .map(|(n, item)| {
                        let marker = if *ordered {
                            format!("{}. ", n + 1)
                        } else {
                            "- ".to_string()
                        };
                        marker + &text::join(item)
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Paragraphs as `<div>` lines with a blank `<div><br></div>` between them
    /// (how mail composers write paragraphs), headings as `<h2>`, and lists as
    /// `<ul>` or `<ol>`.
    fn html(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (n, block) in self.blocks.iter().enumerate() {
            match block {
                Block::Paragraph(lines) => {
                    if n > 0 && matches!(self.blocks[n - 1], Block::Paragraph(_)) {
                        parts.push("<div><br></div>".to_string());
                    }
                    parts.extend(
                        lines
                            .iter()
                            .map(|l| format!("<div>{}</div>", escape(&text::join(l)))),
                    );
                }
                Block::Heading(words) => {
                    parts.push(format!("<h2>{}</h2>", escape(&text::join(words))))
                }
                Block::List { ordered, items } => {
                    let tag = if *ordered { "ol" } else { "ul" };
                    let body: String = items
                        .iter()
                        .map(|item| format!("<li>{}</li>", escape(&text::join(item))))
                        .collect();
                    parts.push(format!("<{tag}>{body}</{tag}>"));
                }
            }
        }
        parts.concat()
    }
}

/// The blocks that the structured layout builds as it reads the words.
#[derive(Default)]
struct Builder {
    out: Vec<Block>,
    paragraph: Vec<Token>,
    list: Option<(bool, Vec<Vec<Token>>)>,
    item: Vec<Token>,
}

impl Builder {
    fn flush_paragraph(&mut self) {
        if !self.paragraph.is_empty() {
            self.out.extend(paragraphs(&self.paragraph));
            self.paragraph.clear();
        }
    }

    fn flush_item(&mut self) {
        if !self.item.is_empty() {
            let item = std::mem::take(&mut self.item);
            if let Some((_, items)) = self.list.as_mut() {
                items.push(item);
            }
        }
    }

    fn flush_list(&mut self) {
        self.flush_item();
        let Some((ordered, mut items)) = self.list.take() else {
            return;
        };
        if items.is_empty() {
            return;
        }
        // "Number two, book the room. Let me know if that works.": the last
        // item ends with its first sentence, and what follows is a paragraph
        // after the list.
        let mut after: Vec<Token> = Vec::new();
        if let Some(mut last) = items.pop() {
            // A real sentence end: not "Dr.", and a capital follows ("9 a.m.
            // tomorrow" is not one).
            let end = (0..last.len().saturating_sub(1))
                .find(|&k| last[k].ends_sentence() && last[k + 1].is_capitalised());
            if let Some(end) = end {
                after = last.split_off(end + 1);
                if let Some(first) = after.first_mut() {
                    first.break_before = 2;
                }
            }
            items.push(last);
        }
        self.out.push(Block::List { ordered, items });
        self.paragraph = after;
    }
}

/// Words split into paragraphs at double breaks and into lines at single
/// ones.
fn paragraphs(words: &[Token]) -> Vec<Block> {
    let mut out = Vec::new();
    let mut lines: Vec<Vec<Token>> = Vec::new();
    let mut line: Vec<Token> = Vec::new();
    for (n, token) in words.iter().enumerate() {
        if n > 0 && token.break_before == 2 {
            lines.push(std::mem::take(&mut line));
            out.push(Block::Paragraph(std::mem::take(&mut lines)));
        } else if n > 0 && token.break_before == 1 {
            lines.push(std::mem::take(&mut line));
        }
        line.push(token.clone());
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if !lines.is_empty() {
        out.push(Block::Paragraph(lines));
    }
    out
}

fn strip_final_stop(trail: &str) -> String {
    trail.trim_end_matches(['.', ',']).to_string()
}

/// An item or a heading without trailing commas, full stops and a dangling
/// "and", with a capital.
fn clean_item(words: Vec<Token>) -> Vec<Token> {
    let mut w = words;
    while w.last().is_some_and(Token::is_punctuation_only) {
        w.pop();
    }
    if w.len() > 1 {
        let last = &w[w.len() - 1];
        if matches!(last.lower(), "and" | "or" | "then")
            && (last.trail.is_empty() || last.has_pause())
        {
            w.pop();
        }
    }
    if w.is_empty() {
        return w;
    }
    let sentences = (0..w.len() - 1)
        .filter(|&k| w[k].ends_sentence() && w[k + 1].is_capitalised())
        .count();
    let n = w.len() - 1;
    let last = &mut w[n];
    let keeps_stop = last.is_ambiguous_abbreviation()
        || (has(lexicon::COUNTED_UNITS, last.lower()) && last.lower().contains('.'));
    if !keeps_stop {
        if sentences == 0 {
            while last.trail.ends_with(['.', ',', ';', ':']) && !last.trail.ends_with("...") {
                last.trail.pop();
            }
        } else {
            while last.trail.ends_with([',', ';', ':']) {
                last.trail.pop();
            }
        }
    }
    let first = &mut w[0];
    while first.lead.starts_with(',') {
        first.lead.remove(0);
    }
    first.capitalise();
    first.break_before = 0;
    w
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}
