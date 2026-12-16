//! The spoken forms stage: symbols that a speech model leaves as words. "dot"
//! in web addresses and file names, "slash" in the paths that lead to or from
//! them, "at" in email addresses, and amounts of money and per cent.
//!
//! Each rule joins a few words into one, keeps the punctuation that followed
//! the last of them, and records one formatting edit. Quoted words are never
//! touched. The number grammar of `shared/cleanup-conformance` ("twenty
//! three" as "23", times, units and years) is not built yet, so its cases are
//! expected failures in the corpus test.

use std::collections::HashSet;

use crate::lexicon::{self, has};
use crate::text;
use crate::transcript_cleanup::{self, EditKind, StageOptions, Work};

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

fn cardinal(word: &str) -> Option<u32> {
    const VALUES: &[u32] = &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 30, 40, 50, 60,
        70, 80, 90,
    ];
    lexicon::CARDINALS
        .iter()
        .position(|w| *w == word)
        .map(|i| VALUES[i])
}

/// Zero to ninety-nine as one word ("seven", "forty-two").
fn spelled_number(word: &str) -> Option<u32> {
    if let Some(value) = cardinal(word) {
        return Some(value);
    }
    let (tens, units) = word.split_once('-')?;
    let tens = cardinal(tens).filter(|t| *t >= 20 && t % 10 == 0)?;
    let units = cardinal(units).filter(|u| (1..10).contains(u))?;
    Some(tens + units)
}

fn currency_symbol(word: &str) -> Option<&'static str> {
    lexicon::CURRENCY_WORDS
        .iter()
        .find(|(w, _)| *w == word)
        .map(|(_, symbol)| *symbol)
}

impl Work {
    pub fn apply_spoken_forms(&mut self) {
        let (addresses, web_addresses) = self.join_dots();
        self.join_emails(&web_addresses);
        self.join_slashes(addresses);
        self.format_amounts();
    }

    /// A word with no punctuation around it, outside quotes.
    fn is_bare(&self, i: usize) -> bool {
        i < self.len() && {
            let t = &self.tokens[i];
            !t.quoted && !t.is_punctuation_only() && t.lead.is_empty() && t.trail.is_empty()
        }
    }

    /// A word that can be the left part of a join: it may have opening
    /// punctuation, but nothing after it.
    fn can_join_left(&self, i: usize) -> bool {
        i < self.len() && {
            let t = &self.tokens[i];
            !t.quoted && !t.is_punctuation_only() && t.trail.is_empty()
        }
    }

    /// A word that can be the right part of a join: it may have punctuation
    /// after it, but nothing before it.
    fn can_join_right(&self, i: usize) -> bool {
        i < self.len() && {
            let t = &self.tokens[i];
            !t.quoted && !t.is_punctuation_only() && t.lead.is_empty()
        }
    }

    /// Replaces words `from..=to` with one word whose core is `core`, keeping
    /// the lead of the first word and the trail of the last.
    fn merge(&mut self, from: usize, to: usize, core: String) {
        let removed = text::join(&self.tokens[from..=to]);
        let mut merged = self.tokens[from].clone();
        merged.set_core(core);
        merged.trail = self.tokens[to].trail.clone();
        let inserted = merged.text();
        let origin = merged.origin;
        self.tokens.splice(from..=to, [merged]);
        self.record(EditKind::Formatting, &removed, &inserted, origin);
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
    /// rule made the address.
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
                let core = format!(
                    "{}@{}",
                    self.tokens[i - 1].core(),
                    self.tokens[i + 1].core()
                );
                self.merge(i - 1, i + 1, core.to_lowercase());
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

    /// "two euros" becomes "€2", "2.50 euro" becomes "€2.50" and "five per
    /// cent" becomes "5%".
    fn format_amounts(&mut self) {
        let mut i = 1;
        while i < self.len() {
            let unit = self.lower(i);
            let symbol = currency_symbol(unit);
            let percent_end = if unit == "percent" {
                Some(i)
            } else if unit == "per"
                && self.is_bare(i)
                && i + 1 < self.len()
                && self.lower(i + 1) == "cent"
                && self.can_join_right(i + 1)
            {
                Some(i + 1)
            } else {
                None
            };
            if (symbol.is_none() && percent_end.is_none()) || !self.can_join_right(i) {
                i += 1;
                continue;
            }
            let Some((start, digits)) = self.amount(i - 1) else {
                i += 1;
                continue;
            };
            if let Some(symbol) = symbol {
                self.merge(start, i, format!("{symbol}{digits}"));
            } else if let Some(end) = percent_end {
                self.merge(start, end, format!("{digits}%"));
            }
            i = start + 1;
        }
    }

    /// The number that ends at word `e`, in digits or spelled out from zero to
    /// ninety-nine, or "a hundred" and "one hundred". It returns where the
    /// number starts and its digits. A number that is part of a larger one
    /// ("one hundred twenty") is left alone.
    fn amount(&self, e: usize) -> Option<(usize, String)> {
        if !self.can_join_left(e) {
            return None;
        }
        let word = self.lower(e);
        let mut start = e;
        let digits;
        let is_digits = word.chars().next().is_some_and(|c| c.is_ascii_digit())
            && word.chars().last().is_some_and(|c| c.is_ascii_digit())
            && word
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == ',');
        if is_digits {
            digits = self.tokens[e].core().to_string();
        } else if word == "hundred"
            && self.tokens[e].lead.is_empty()
            && e > 0
            && self.can_join_left(e - 1)
            && matches!(self.lower(e - 1), "a" | "one")
        {
            start = e - 1;
            digits = "100".to_string();
        } else if let Some(value) = spelled_number(word) {
            let mut value = value;
            if (1..10).contains(&value)
                && self.tokens[e].lead.is_empty()
                && e > 0
                && self.can_join_left(e - 1)
            {
                if let Some(tens) = cardinal(self.lower(e - 1)).filter(|t| *t >= 20) {
                    start = e - 1;
                    value += tens;
                }
            }
            digits = value.to_string();
        } else {
            return None;
        }
        if start > 0
            && self.tokens[start - 1].trail.is_empty()
            && transcript_cleanup::is_number(&self.tokens[start - 1])
        {
            return None;
        }
        Some((start, digits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forms(text: &str) -> String {
        write_spoken_forms(text, &StageOptions::new("en"))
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
    }

    #[test]
    fn writes_amounts() {
        assert_eq!(forms("it costs twenty five euros"), "it costs €25");
        assert_eq!(forms("about five per cent."), "about 5%.");
        assert_eq!(
            forms("one hundred twenty euros"),
            "one hundred twenty euros"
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
