//! The spoken forms stage (`shared/cleanup-conformance/README.md`, "Stage
//! 3"): what a speech model leaves as words is written the way it is read.
//!
//! The code forms run first: web addresses and file names ("example dot
//! com"), email addresses, paths with "slash", flags ("dash dash dry run"),
//! underscores, and in code the casing cues ("camel case user name"). The
//! number grammar in `numbers` runs after them: numbers, ordinals, decimals,
//! amounts, percentages, units, times and years.
//!
//! Every grammar is closed. A rule only removes the words that it writes as
//! symbols, it never adds a word, and a span that it does not clearly
//! recognise stays as spoken. Quoted words, code and dictionary terms are
//! never changed. Each change keeps the punctuation around the words that it
//! replaced and records one formatting edit.

mod numbers;

use std::collections::HashSet;

use crate::lexicon::{self, has};
use crate::text;
use crate::transcript_cleanup::{self, is_code_like, is_number, EditKind, StageOptions, Work};

/// Writes the spoken forms in `text`. Only English is changed. Lines that no
/// rule touches come back byte for byte.
pub fn write_spoken_forms(text: &str, options: &StageOptions) -> String {
    if !options.is_english() {
        return text.to_string();
    }
    let mut lines = transcript_cleanup::lines(text);
    for line in lines.iter_mut() {
        let mut work = Work::new(std::mem::take(&mut line.tokens), options);
        work.apply_spoken_forms();
        line.tokens = work.tokens;
        line.edits.extend(work.edits);
    }
    transcript_cleanup::rebuild(text, &lines)
}

impl Work {
    pub fn apply_spoken_forms(&mut self) {
        let terms = self.term_mask();
        self.frozen = (0..self.len())
            .filter(|&i| {
                let t = &self.tokens[i];
                t.quoted
                    || terms[i]
                    || (is_code_like(t.core()) && !is_number(t) && !self.names_a_website(i))
            })
            .map(|i| self.tokens[i].origin)
            .collect();
        let (addresses, web_addresses) = self.join_dots();
        self.join_emails(&web_addresses);
        self.join_slashes(addresses);
        self.join_flags();
        if self.code {
            self.join_short_flags();
        }
        self.join_underscores();
        if self.code {
            self.apply_casing_cues();
        }
        self.write_numbers();
    }

    /// A word made only of letters, in any case, that a bare "dot" and a
    /// top-level domain follow: "GitHub dot com" is a web address, even though
    /// "GitHub" would otherwise count as code.
    fn names_a_website(&self, i: usize) -> bool {
        i + 2 < self.len()
            && self.tokens[i].core().chars().all(char::is_alphabetic)
            && self.tokens[i].trail.is_empty()
            && self.lower(i + 1) == "dot"
            && self.tokens[i + 1].lead.is_empty()
            && self.tokens[i + 1].trail.is_empty()
            && self.tokens[i + 2].lead.is_empty()
            && has(lexicon::TOP_LEVEL_DOMAINS, self.lower(i + 2))
    }

    /// A word that the stage may change: not punctuation alone, not quoted,
    /// not code and not part of a dictionary term.
    fn is_free(&self, i: usize) -> bool {
        i < self.len() && {
            let t = &self.tokens[i];
            !t.quoted && !t.is_punctuation_only() && !self.frozen.contains(&t.origin)
        }
    }

    /// A free word with no punctuation around it.
    fn is_bare(&self, i: usize) -> bool {
        self.is_free(i) && self.tokens[i].lead.is_empty() && self.tokens[i].trail.is_empty()
    }

    /// A word that can be the left part of a join: it may have opening
    /// punctuation, but nothing after it.
    fn can_join_left(&self, i: usize) -> bool {
        self.is_free(i) && self.tokens[i].trail.is_empty()
    }

    /// A word that can be the right part of a join: it may have punctuation
    /// after it, but nothing before it.
    fn can_join_right(&self, i: usize) -> bool {
        self.is_free(i) && self.tokens[i].lead.is_empty()
    }

    /// Replaces words `from..=to` with one word whose core is `core`, keeping
    /// the lead of the first word and the trail of the last.
    fn merge(&mut self, from: usize, to: usize, core: String) {
        self.replace_words(from, to, vec![core]);
    }

    /// Replaces words `from..=to` with words whose cores are `cores`. The
    /// first keeps the lead of the first word that it replaces, and the last
    /// keeps the trail of the last. Nothing is recorded when the words are
    /// already written that way.
    fn replace_words(&mut self, from: usize, to: usize, cores: Vec<String>) {
        let removed = text::join(&self.tokens[from..=to]);
        let template = self.tokens[from].clone();
        let count = cores.len();
        let replacement: Vec<text::Token> = cores
            .into_iter()
            .enumerate()
            .map(|(k, core)| {
                let mut token = template.clone();
                token.set_core(core);
                if k > 0 {
                    token.lead.clear();
                    token.break_before = 0;
                }
                token.trail = if k + 1 == count {
                    self.tokens[to].trail.clone()
                } else {
                    String::new()
                };
                token
            })
            .collect();
        let inserted = text::join(&replacement);
        if inserted == removed {
            return;
        }
        self.tokens.splice(from..=to, replacement);
        self.record(EditKind::Formatting, &removed, &inserted, template.origin);
    }

    /// "example dot com" becomes "example.com" and "readme dot md" becomes
    /// "readme.md". It works from the right so that chains join too ("api dot
    /// example dot com"). It returns the origins of every address that it
    /// made, and separately of the web addresses, which are lowercased. File
    /// names keep the speaker's case.
    fn join_dots(&mut self) -> (HashSet<usize>, HashSet<usize>) {
        let mut addresses = HashSet::new();
        let mut web_addresses = HashSet::new();
        let mut made: Option<(usize, bool)> = None;
        if self.len() < 3 {
            return (addresses, web_addresses);
        }
        let mut i = self.len() - 2;
        while i >= 1 {
            if self.lower(i) == "dot"
                && self.is_bare(i)
                && self.can_join_left(i - 1)
                && self.can_join_right(i + 1)
                && !lexicon::is_function_word(self.lower(i - 1))
            {
                let ending = self.lower(i + 1);
                let web = match made {
                    Some((index, web)) if index == i + 1 => Some(web),
                    _ if has(lexicon::TOP_LEVEL_DOMAINS, ending) => Some(true),
                    _ if has(lexicon::FILE_EXTENSIONS, ending) => Some(false),
                    _ => None,
                };
                if let Some(web) = web {
                    let core = format!(
                        "{}.{}",
                        self.tokens[i - 1].core(),
                        self.tokens[i + 1].core()
                    );
                    self.merge(i - 1, i + 1, if web { core.to_lowercase() } else { core });
                    let origin = self.tokens[i - 1].origin;
                    addresses.insert(origin);
                    if web {
                        web_addresses.insert(origin);
                    }
                    made = Some((i - 1, web));
                    if i < 2 {
                        break;
                    }
                    i -= 2;
                    continue;
                }
            }
            i -= 1;
        }
        (addresses, web_addresses)
    }

    /// "name at example.com" becomes "name@example.com", only when the dot
    /// rule made the address. A name said as a word, "dot" and a word ("first
    /// dot last") joins as one local part.
    fn join_emails(&mut self, web_addresses: &HashSet<usize>) {
        let mut i = 1;
        while i + 1 < self.len() {
            let name = self.lower(i - 1);
            if self.lower(i) == "at"
                && self.is_bare(i)
                && self.can_join_left(i - 1)
                && self.can_join_right(i + 1)
                && web_addresses.contains(&self.tokens[i + 1].origin)
                && !lexicon::is_function_word(name)
                && !has(lexicon::NOT_EMAIL_NAMES, name)
            {
                let mut start = i - 1;
                let mut local = self.tokens[i - 1].core().to_string();
                if i >= 3
                    && self.lower(i - 2) == "dot"
                    && self.is_bare(i - 2)
                    && self.tokens[i - 1].lead.is_empty()
                    && self.can_join_left(i - 3)
                    && !lexicon::is_function_word(self.lower(i - 3))
                {
                    start = i - 3;
                    local = format!("{}.{local}", self.tokens[i - 3].core());
                }
                let core = format!("{local}@{}", self.tokens[i + 1].core());
                self.merge(start, i + 1, core.to_lowercase());
                i = start + 1;
                continue;
            }
            i += 1;
        }
    }

    /// "example.com slash pricing" becomes "example.com/pricing", and "docs
    /// slash readme.md" becomes "docs/readme.md". A slash joins only when one
    /// of its two words is an address that the dot rule made, or a path that
    /// was joined onto one. People say "slash" as a word far more often than
    /// they dictate a path, so "a forward slash in the terminal" and "slash
    /// command" stay as words.
    fn join_slashes(&mut self, addresses: HashSet<usize>) {
        let mut paths = addresses;
        let mut joined = true;
        while joined {
            joined = false;
            let mut i = 1;
            while i + 1 < self.len() {
                if self.lower(i) == "slash"
                    && self.is_bare(i)
                    && self.can_join_left(i - 1)
                    && self.can_join_right(i + 1)
                    && (paths.contains(&self.tokens[i - 1].origin)
                        || paths.contains(&self.tokens[i + 1].origin))
                {
                    let core = format!(
                        "{}/{}",
                        self.tokens[i - 1].core(),
                        self.tokens[i + 1].core()
                    );
                    self.merge(i - 1, i + 1, core);
                    paths.insert(self.tokens[i - 1].origin);
                    joined = true;
                } else {
                    i += 1;
                }
            }
        }
    }

    /// A word that may be part of a flag or an identifier: free, with no
    /// opening punctuation, no digit and not a number word.
    fn is_name_part(&self, i: usize) -> bool {
        self.can_join_right(i)
            && !self.tokens[i].core().chars().any(|c| c.is_ascii_digit())
            && !is_number(&self.tokens[i])
            && self.tokens[i].core().chars().any(char::is_alphabetic)
    }

    /// "dash dash dry run" becomes "--dry-run": two bare "dash" words and one
    /// to three flag words, which stop after a word with punctuation. A flag
    /// word is not a function word, except "no" first (`--no-verify`).
    fn join_flags(&mut self) {
        let mut i = 0;
        while i + 2 < self.len() {
            if !(self.lower(i) == "dash"
                && self.can_join_left(i)
                && self.lower(i + 1) == "dash"
                && self.is_bare(i + 1))
            {
                i += 1;
                continue;
            }
            let mut words: Vec<String> = Vec::new();
            let mut k = i + 2;
            while k < self.len() && words.len() < 3 && self.is_name_part(k) {
                let word = self.lower(k);
                if lexicon::is_function_word(word) && !(word == "no" && words.is_empty()) {
                    break;
                }
                words.push(word.to_string());
                k += 1;
                if !self.tokens[k - 1].trail.is_empty() {
                    break;
                }
            }
            if words.is_empty() {
                i += 1;
                continue;
            }
            self.merge(i, k - 1, format!("--{}", words.join("-")));
            i += 1;
        }
    }

    /// In code, "ls dash l" becomes "ls -l": a bare "dash" and a single
    /// letter. In prose "a dash of salt" keeps its word.
    fn join_short_flags(&mut self) {
        let mut i = 0;
        while i + 1 < self.len() {
            let letter = self.tokens[i + 1].core();
            if self.lower(i) == "dash"
                && self.can_join_left(i)
                && self.can_join_right(i + 1)
                && letter.chars().count() == 1
                && letter.chars().all(|c| c.is_ascii_alphabetic())
            {
                let core = format!("-{letter}");
                self.merge(i, i + 1, core);
            }
            i += 1;
        }
    }

    /// "user underscore id" becomes "user_id", and joins chain: "max
    /// underscore retry underscore count" becomes "max_retry_count". Neither
    /// word may be a function word, so "to underscore the point" stays.
    fn join_underscores(&mut self) {
        let mut i = 1;
        while i + 1 < self.len() {
            if self.lower(i) == "underscore"
                && self.is_bare(i)
                && self.can_join_left(i - 1)
                && self.can_join_right(i + 1)
                && !lexicon::is_function_word(self.lower(i - 1))
                && !lexicon::is_function_word(self.lower(i + 1))
            {
                let core = format!(
                    "{}_{}",
                    self.tokens[i - 1].core(),
                    self.tokens[i + 1].core()
                );
                self.merge(i - 1, i + 1, core);
                continue;
            }
            i += 1;
        }
    }

    /// In code, a casing cue and two to four words become one identifier:
    /// "camel case user name" is `userName`. The words stop before a function
    /// word or a number and after a word with punctuation. With fewer than two
    /// words the cue stays a phrase ("we use camel case for variables").
    fn apply_casing_cues(&mut self) {
        let mut i = 0;
        while i + 3 < self.len() {
            let style = lexicon::CASING_CUES.iter().find_map(|(cue, style)| {
                let (first, second) = cue.split_once(' ')?;
                (self.lower(i) == first
                    && self.lower(i + 1) == second
                    && self.can_join_left(i)
                    && self.is_bare(i + 1))
                .then_some(*style)
            });
            let Some(style) = style else {
                i += 1;
                continue;
            };
            let mut words: Vec<String> = Vec::new();
            let mut k = i + 2;
            while k < self.len()
                && words.len() < 4
                && self.is_name_part(k)
                && !lexicon::is_function_word(self.lower(k))
            {
                words.push(self.lower(k).to_string());
                k += 1;
                if !self.tokens[k - 1].trail.is_empty() {
                    break;
                }
            }
            if words.len() < 2 {
                i += 1;
                continue;
            }
            self.merge(i, k - 1, identifier(style, &words));
            i += 1;
        }
    }
}

/// Lowercase words joined in a casing style: `camel`, `pascal`, `snake` or
/// `kebab`.
fn identifier(style: &str, words: &[String]) -> String {
    let capitalised = |word: &String| {
        let mut chars = word.chars();
        chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect::<String>())
            .unwrap_or_default()
    };
    match style {
        "camel" => words
            .iter()
            .enumerate()
            .map(|(k, w)| if k == 0 { w.clone() } else { capitalised(w) })
            .collect(),
        "pascal" => words.iter().map(capitalised).collect(),
        "snake" => words.join("_"),
        _ => words.join("-"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary_match::DictionaryEntry;
    use crate::polish_input::Format;

    fn forms(text: &str) -> String {
        write_spoken_forms(text, &StageOptions::new("en"))
    }

    fn code(text: &str) -> String {
        let options = StageOptions {
            format: Format::Code,
            ..StageOptions::new("en")
        };
        write_spoken_forms(text, &options)
    }

    #[test]
    fn joins_addresses_paths_and_emails() {
        assert_eq!(
            forms("go to example dot com slash pricing"),
            "go to example.com/pricing"
        );
        assert_eq!(
            forms("mail jane at Example dot com."),
            "mail jane@example.com."
        );
        assert_eq!(forms("open README dot md"), "open README.md");
        assert_eq!(
            forms("a forward slash in the terminal"),
            "a forward slash in the terminal"
        );
        assert_eq!(forms("look at example dot com"), "look at example.com");
        assert_eq!(
            forms("write to first dot last at example dot com"),
            "write to first.last@example.com"
        );
    }

    #[test]
    fn writes_flags_underscores_and_identifiers() {
        assert_eq!(
            forms("run it with dash dash dry run."),
            "run it with --dry-run."
        );
        assert_eq!(forms("add a dash of salt"), "add a dash of salt");
        assert_eq!(code("run ls dash l"), "run ls -l");
        assert_eq!(forms("set max underscore retries"), "set max_retries");
        assert_eq!(code("let pascal case user profile"), "let UserProfile");
        assert_eq!(code("call fetch user"), "call fetch user");
        assert_eq!(
            forms("call camel case user name"),
            "call camel case user name"
        );
    }

    #[test]
    fn leaves_quotes_code_and_terms_alone() {
        assert_eq!(
            forms("he said \"example dot com\" twice"),
            "he said \"example dot com\" twice"
        );
        assert_eq!(forms("set src/main dot rs"), "set src/main dot rs");
        assert_eq!(forms("visit GitHub dot com"), "visit github.com");
        assert_eq!(
            forms("the GitHub dot product idea"),
            "the GitHub dot product idea"
        );
        assert_eq!(forms("open fetchUser dot json"), "open fetchUser dot json");
        let options = StageOptions {
            dictionary: vec![DictionaryEntry::new("Dash Dash Go")],
            ..StageOptions::new("en")
        };
        assert_eq!(
            write_spoken_forms("play dash dash go now", &options),
            "play dash dash go now"
        );
    }

    #[test]
    fn leaves_other_languages_alone() {
        assert_eq!(
            write_spoken_forms("example dot com", &StageOptions::new("de")),
            "example dot com"
        );
    }
}
