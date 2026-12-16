//! The number grammar of the spoken forms stage
//! (`shared/cleanup-conformance/README.md`, "The number grammar" to "Units and
//! percentages").
//!
//! The stage first finds every number on a line: the "twenty four seven"
//! idiom, clock times, years, and number phrases with what follows them (a
//! currency, cents or pence, per cent, a unit). It then decides how each one is
//! written, because a range ("between five and twelve") depends on the
//! numbers on both sides of it. Last, it rewrites the line from the right, so
//! that the positions it found stay valid.
//!
//! The house style is that zero to nine stay as words and 10 and up become
//! digits, unless a forcing context (an amount, per cent, a unit, a time, a
//! year, a decimal, a counter such as "page", or a range) asks for digits. A
//! number that starts a sentence stays as words unless it is an amount, per
//! cent, a unit, a time or a decimal. Two number phrases side by side ("twenty
//! twenty four" with nothing to say it is a year) are not clearly one number,
//! so both stay as spoken.

use crate::lexicon::{self, has};
use crate::transcript_cleanup::{is_number, Work};

/// The scale words above a hundred and their values.
const BIG_SCALES: [(&str, u64); 4] = [
    ("thousand", 1_000),
    ("million", 1_000_000),
    ("billion", 1_000_000_000),
    ("trillion", 1_000_000_000_000),
];

/// The values of `lexicon::CARDINALS`, in the same order.
const CARDINAL_VALUES: [u64; 28] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 30, 40, 50, 60, 70,
    80, 90,
];

/// The values of `lexicon::ORDINALS`, in the same order.
const ORDINAL_VALUES: [u64; 30] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 30, 40, 50, 60, 70, 80,
    90, 100, 1_000, 1_000_000,
];

fn cardinal(word: &str) -> Option<u64> {
    lexicon::CARDINALS
        .iter()
        .position(|w| *w == word)
        .map(|i| CARDINAL_VALUES[i])
}

/// A tens word and a unit joined by a hyphen: "twenty-two" is 22.
fn hyphenated_tens(word: &str) -> Option<u64> {
    let (tens, unit) = word.split_once('-')?;
    let tens = cardinal(tens).filter(|t| *t >= 20)?;
    let unit = cardinal(unit).filter(|u| (1..10).contains(u))?;
    Some(tens + unit)
}

/// An ordinal word, or a tens word and an ordinal joined by a hyphen
/// ("twenty-second" is 22).
fn ordinal(word: &str) -> Option<u64> {
    if let Some(i) = lexicon::ORDINALS.iter().position(|w| *w == word) {
        return Some(ORDINAL_VALUES[i]);
    }
    let (tens, unit) = word.split_once('-')?;
    let tens = cardinal(tens).filter(|t| *t >= 20)?;
    let unit = ordinal(unit).filter(|u| (1..10).contains(u))?;
    Some(tens + unit)
}

/// A decade said as a plural: "eighties" is 80 and "hundreds" is 0, as in
/// "the nineteen hundreds".
fn decade(word: &str) -> Option<u64> {
    if word == "hundreds" {
        return Some(0);
    }
    let tens = format!("{}y", word.strip_suffix("ies")?);
    cardinal(&tens).filter(|t| *t >= 20)
}

fn big_scale(word: &str) -> Option<u64> {
    BIG_SCALES
        .iter()
        .find(|(w, _)| *w == word)
        .map(|(_, value)| *value)
}

/// "zero" to "nine", and "oh", as the digit that they say.
fn digit_word(word: &str) -> Option<u64> {
    if word == "oh" {
        return Some(0);
    }
    cardinal(word).filter(|v| *v < 10)
}

fn is_am_pm(word: &str) -> bool {
    matches!(word, "am" | "pm" | "a.m" | "p.m")
}

fn currency_symbol(word: &str) -> Option<&'static str> {
    lexicon::CURRENCY_WORDS
        .iter()
        .find(|(w, _)| *w == word)
        .map(|(_, symbol)| *symbol)
}

fn ordinal_suffix(value: u64) -> &'static str {
    match (value % 100, value % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    }
}

/// Digits, with a comma between each group of three from 10,000 up, except
/// in code.
fn format_integer(value: u64, code: bool) -> String {
    let digits = value.to_string();
    if code || value < 10_000 {
        return digits;
    }
    let mut out = String::new();
    for (k, c) in digits.chars().enumerate() {
        if k > 0 && (digits.len() - k).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Where a number phrase is in the grammar after its last word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    Zero,
    Unit,
    Teen,
    Tens,
    TensUnit,
    Hundred,
    BigScale,
}

/// A number said in words, or written in digits.
#[derive(Clone, Debug)]
struct Phrase {
    start: usize,
    /// The last word, inclusive.
    end: usize,
    /// The whole part.
    value: u64,
    /// The digits after each "point": "three point one four" has `["14"]`.
    decimals: Vec<String>,
    ordinal: bool,
    /// "a hundred" or "a million": a scale word with only "a" before it.
    scale_alone: bool,
    /// One word from zero to nine.
    small_word: bool,
    /// A scale word that is written as a word after the digits, with the
    /// value that comes before it: "three million" is `(3, "million")`.
    kept_scale: Option<(String, String)>,
    /// The number was written in digits, as they were written.
    digits: Option<String>,
}

/// What follows a number and decides how it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Context {
    None,
    /// A currency symbol, and the cents or pence that joined the amount.
    Amount {
        symbol: &'static str,
        cents: Option<u64>,
    },
    /// Pence, written as a "p" suffix.
    Pence,
    /// Cents, which keep their word.
    Cents,
    Percent,
    /// A unit written as a symbol after a space.
    Unit(&'static str),
    /// A unit that keeps its word.
    UnitWord,
}

enum Kind {
    /// Words that are always written one way: a time, a year or the idiom.
    Fixed(Vec<String>),
    /// Words that could be read two ways, which stay as spoken.
    Keep,
    Number {
        phrase: Phrase,
        context: Context,
    },
}

struct Item {
    start: usize,
    /// The last word that the item replaces, inclusive.
    end: usize,
    kind: Kind,
}

impl Work {
    /// The number grammar over the line.
    pub(super) fn write_numbers(&mut self) {
        let items = self.find_numbers();
        let decisions = self.decide(&items);
        for (item, cores) in items.iter().zip(decisions).rev() {
            if let Some(cores) = cores {
                self.replace_words(item.start, item.end, cores);
            }
        }
    }

    /// Word `k` may be part of a number: free, with no opening punctuation
    /// unless it opens the number, and not a capitalised word in the middle
    /// of a sentence, which is part of a name ("Apollo Eleven").
    fn number_word_usable(&self, k: usize, first: bool) -> bool {
        self.is_free(k)
            && (first || self.tokens[k].lead.is_empty())
            && (!self.tokens[k].is_capitalised() || (first && self.is_sentence_start(k)))
    }

    fn has_trail(&self, k: usize) -> bool {
        !self.tokens[k].trail.is_empty()
    }

    fn find_numbers(&self) -> Vec<Item> {
        let mut items = Vec::new();
        let mut i = 0;
        while i < self.len() {
            let item = if self.is_free(i) {
                self.idiom(i)
                    .or_else(|| self.clock_time(i))
                    .or_else(|| self.year(i))
                    .or_else(|| self.number_item(i))
            } else {
                None
            };
            match item {
                Some(item) => {
                    i = item.end + 1;
                    items.push(item);
                }
                None => i += 1,
            }
        }
        items
    }

    /// "twenty four seven" is written 24/7. It is the only idiom.
    fn idiom(&self, i: usize) -> Option<Item> {
        let words: Vec<&str> = (i..self.len().min(i + 3)).map(|k| self.lower(k)).collect();
        let end = match words.as_slice() {
            ["twenty", "four", "seven", ..] => i + 2,
            ["twenty-four", "seven", ..] => i + 1,
            _ => return None,
        };
        let usable = (i..=end)
            .all(|k| self.number_word_usable(k, k == i) && (k == end || !self.has_trail(k)));
        usable.then(|| Item {
            start: i,
            end,
            kind: Kind::Fixed(vec!["24/7".to_string()]),
        })
    }

    /// A clock time: an hour from one to twelve, then minutes from 10 to 59 or
    /// "oh" and a digit, then an optional am or pm word, which is kept as it
    /// was written. Without am or pm the time needs a cue such as "at" before
    /// it. An hour followed directly by am or pm is written in digits.
    ///
    /// "about" and "around" also mean "roughly", so after them a time needs
    /// more evidence: it ends the clause, or "o'clock" or a day such as
    /// "tomorrow" follows. Otherwise the words stay as spoken, because "about
    /// twelve thirty people" could be a count.
    fn clock_time(&self, i: usize) -> Option<Item> {
        let hour = cardinal(self.lower(i)).filter(|h| (1..=12).contains(h))?;
        if !self.number_word_usable(i, true) || self.has_trail(i) || self.number_before(i) {
            return None;
        }
        let minutes = self.minutes(i + 1);
        let last = minutes.map_or(i, |(_, end)| end);
        let am_pm = last + 1 < self.len()
            && !self.has_trail(last)
            && is_am_pm(self.lower(last + 1))
            && !self.tokens[last + 1].quoted;
        let cue = i > 0 && has(lexicon::TIME_CUES, self.lower(i - 1)) && !self.has_trail(i - 1);
        if cue && minutes.is_some() && !am_pm && matches!(self.lower(i - 1), "about" | "around") {
            let follower = if last + 1 < self.len() && !self.has_trail(last) {
                self.lower(last + 1)
            } else {
                ""
            };
            let confirmed = self.boundary_after(last)
                || follower == "o'clock"
                || has(lexicon::RELATIVE_DAYS, follower)
                || has(lexicon::WEEKDAYS, follower);
            if !confirmed {
                return Some(Item {
                    start: i,
                    end: last,
                    kind: Kind::Keep,
                });
            }
        }
        let written = match minutes {
            Some((minutes, _)) if am_pm || cue => format!("{hour}:{minutes:02}"),
            None if am_pm => hour.to_string(),
            _ => return None,
        };
        Some(Item {
            start: i,
            end: last,
            kind: Kind::Fixed(vec![written]),
        })
    }

    /// The minutes of a clock time that start at word `k`, and their last
    /// word.
    fn minutes(&self, k: usize) -> Option<(u64, usize)> {
        if k >= self.len() || !self.number_word_usable(k, false) {
            return None;
        }
        let word = self.lower(k);
        if word == "oh" {
            return self.oh_digit(k).map(|digit| (digit, k + 1));
        }
        if let Some(value) = hyphenated_tens(word).filter(|v| (21..60).contains(v)) {
            return Some((value, k));
        }
        let value = cardinal(word).filter(|v| (10..60).contains(v))?;
        if value >= 20 && !self.has_trail(k) && k + 1 < self.len() {
            if let Some(unit) = cardinal(self.lower(k + 1)).filter(|u| (1..10).contains(u)) {
                if self.number_word_usable(k + 1, false) {
                    return Some((value + unit, k + 1));
                }
            }
        }
        Some((value, k))
    }

    /// A year said in two pairs, "nineteen" or "twenty" and then 10 to 99 or
    /// "oh" and a digit ("twenty twenty four" is 2024), or a decade ("the
    /// nineteen eighties" is "the 1980s"). Only the 1900s and 2000s count.
    ///
    /// A year from the 1900s needs no cue, because nothing else is said that
    /// way, but it stays as words when it starts a sentence. A year from the
    /// 2000s needs a cue, because "twenty twenty" is also said of eyesight:
    /// a word such as "in" or a capitalised month before it, or "the" before
    /// it and a word after it ("the twenty twenty four budget"). "two thousand
    /// and five" is an ordinary number, which the number grammar writes as
    /// 2005.
    fn year(&self, i: usize) -> Option<Item> {
        let century = match self.lower(i) {
            "nineteen" => 19,
            "twenty" => 20,
            _ => return None,
        };
        let next = i + 1;
        if next >= self.len()
            || self.has_trail(i)
            || !self.number_word_usable(i, true)
            || !self.number_word_usable(next, false)
            || self.number_before(i)
        {
            return None;
        }
        let (written, end) = if let Some(decade) = decade(self.lower(next)) {
            (format!("{}s", century * 100 + decade), next)
        } else {
            let (second, end) = if self.lower(next) == "oh" {
                (self.oh_digit(next)?, next + 1)
            } else {
                self.two_digit_group(next, false)?
            };
            if self.number_after(end) {
                return None;
            }
            ((century * 100 + second).to_string(), end)
        };
        let before = (i > 0 && !self.has_trail(i - 1)).then(|| &self.tokens[i - 1]);
        let cue = before.is_some_and(|t| {
            has(lexicon::YEAR_CUES, t.lower())
                || (has(lexicon::MONTHS, t.lower()) && t.is_capitalised())
        });
        let after_the = before.is_some_and(|t| t.lower() == "the");
        let noun_after = !self.has_trail(end)
            && end + 1 < self.len()
            && self.tokens[end + 1].lead.is_empty()
            && self.tokens[end + 1].core().chars().all(char::is_lowercase)
            && !lexicon::is_function_word(self.lower(end + 1))
            && !self.is_number_like(end + 1);
        let clear = cue
            || (century == 19 && !self.is_sentence_start(i))
            || (after_the && ((end == next && decade(self.lower(next)).is_some()) || noun_after));
        clear.then(|| Item {
            start: i,
            end,
            kind: Kind::Fixed(vec![written]),
        })
    }

    /// The digit from one to nine after "oh" at word `k` ("seven oh five").
    fn oh_digit(&self, k: usize) -> Option<u64> {
        if k + 1 >= self.len() || self.has_trail(k) || !self.number_word_usable(k + 1, false) {
            return None;
        }
        cardinal(self.lower(k + 1)).filter(|d| (1..10).contains(d))
    }

    /// A number from 10 to 99 said as a teen, a tens word, or a tens word and
    /// a unit, and its last word.
    fn two_digit_group(&self, k: usize, first: bool) -> Option<(u64, usize)> {
        if k >= self.len() || !self.number_word_usable(k, first) {
            return None;
        }
        let word = self.lower(k);
        if let Some(value) = hyphenated_tens(word) {
            return Some((value, k));
        }
        let value = cardinal(word).filter(|v| *v >= 10)?;
        if value >= 20 && !self.has_trail(k) && k + 1 < self.len() {
            if let Some(unit) = cardinal(self.lower(k + 1)).filter(|u| (1..10).contains(u)) {
                if self.number_word_usable(k + 1, false) {
                    return Some((value + unit, k + 1));
                }
            }
        }
        Some((value, k))
    }

    /// A number word, a number written in digits or a plural number word
    /// ("eighties", "hundreds") right before word `k`, with nothing between
    /// them.
    fn number_before(&self, k: usize) -> bool {
        k > 0 && !self.has_trail(k - 1) && self.is_number_like(k - 1)
    }

    /// A number word, a number written in digits or a plural number word right
    /// after word `k`, with nothing between them. "the nineteen eighties" is a
    /// decade, not 19.
    fn number_after(&self, k: usize) -> bool {
        k + 1 < self.len()
            && !self.has_trail(k)
            && self.tokens[k + 1].lead.is_empty()
            && self.is_number_like(k + 1)
    }

    fn is_number_like(&self, k: usize) -> bool {
        let word = self.lower(k);
        let singular = word
            .strip_suffix("ies")
            .map(|stem| format!("{stem}y"))
            .or_else(|| word.strip_suffix('s').map(str::to_string));
        is_number(&self.tokens[k])
            || singular.is_some_and(|w| cardinal(&w).is_some() || has(lexicon::SCALES, &w))
    }

    /// A number phrase that starts at word `start` and what follows it.
    fn number_item(&self, start: usize) -> Option<Item> {
        let phrase = self
            .number_phrase(start)
            .or_else(|| self.digits_phrase(start))?;
        let (context, end) = if phrase.ordinal {
            (Context::None, phrase.end)
        } else {
            self.context_after(&phrase)
        };
        Some(Item {
            start,
            end,
            kind: Kind::Number { phrase, context },
        })
    }

    /// A number written in digits, with inner "." or "," only.
    fn digits_phrase(&self, k: usize) -> Option<Phrase> {
        let core = self.tokens[k].core();
        let plain = core.chars().next().is_some_and(|c| c.is_ascii_digit())
            && core.chars().last().is_some_and(|c| c.is_ascii_digit())
            && core
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == ',');
        if !plain || !self.is_free(k) {
            return None;
        }
        let whole: String = core
            .split('.')
            .next()
            .unwrap_or_default()
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        Some(Phrase {
            start: k,
            end: k,
            value: whole.parse().unwrap_or(u64::MAX),
            decimals: Vec::new(),
            ordinal: false,
            scale_alone: false,
            small_word: false,
            kept_scale: None,
            digits: Some(core.to_string()),
        })
    }

    /// The longest number phrase said in words that starts at word `start`.
    /// Its words have no punctuation inside it, except on its last word.
    fn number_phrase(&self, start: usize) -> Option<Phrase> {
        let mut k = start;
        let mut total = 0u64;
        let mut current = 0u64;
        let mut state = State::Start;
        let mut end: Option<usize> = None;
        let mut words = 0;
        let mut smallest_big_scale = u64::MAX;
        let mut ordinal_value = false;
        // "a" counts as one before a scale word.
        let mut leading_a = false;
        if self.lower(start) == "a"
            && start + 1 < self.len()
            && !self.has_trail(start)
            && self.number_word_usable(start, true)
            && self.number_word_usable(start + 1, false)
            && (self.lower(start + 1) == "hundred" || big_scale(self.lower(start + 1)).is_some())
        {
            leading_a = true;
            current = 1;
            state = State::Unit;
            k = start + 1;
        }
        let grows = |state: State| matches!(state, State::Start | State::Hundred | State::BigScale);
        let counted = |state: State| {
            matches!(
                state,
                State::Unit | State::Teen | State::Tens | State::TensUnit
            )
        };
        while k < self.len() && self.number_word_usable(k, k == start) {
            let word = self.lower(k);
            if word == "and" {
                // "one hundred and five": only after a scale word and before
                // more cardinals.
                let next_counts = k + 1 < self.len()
                    && self.number_word_usable(k + 1, false)
                    && (cardinal(self.lower(k + 1)).is_some_and(|v| v > 0)
                        || hyphenated_tens(self.lower(k + 1)).is_some());
                if matches!(state, State::Hundred | State::BigScale)
                    && !self.has_trail(k)
                    && next_counts
                {
                    k += 1;
                    continue;
                }
                break;
            }
            if let Some(value) = cardinal(word) {
                state = match value {
                    0 if state == State::Start => State::Zero,
                    1..=9 if state == State::Tens => State::TensUnit,
                    1..=9 if grows(state) => State::Unit,
                    10..=19 if grows(state) => State::Teen,
                    20.. if grows(state) => State::Tens,
                    _ => break,
                };
                current += value;
            } else if let Some(value) = hyphenated_tens(word) {
                if !grows(state) {
                    break;
                }
                current += value;
                state = State::TensUnit;
            } else if word == "hundred" {
                if !counted(state) || current >= 100 {
                    break;
                }
                current *= 100;
                state = State::Hundred;
            } else if let Some(scale) = big_scale(word) {
                if !(counted(state) || state == State::Hundred)
                    || current == 0
                    || scale >= smallest_big_scale
                {
                    break;
                }
                total += current * scale;
                current = 0;
                smallest_big_scale = scale;
                state = State::BigScale;
            } else if let Some(value) = ordinal(word) {
                match value {
                    1..=9 if state == State::Tens || grows(state) => current += value,
                    10..=99 if grows(state) => current += value,
                    100 if state == State::Start => current = 100,
                    100 if counted(state) && current < 100 => current *= 100,
                    1_000.. if state == State::Start => current = value,
                    1_000..
                        if (counted(state) || state == State::Hundred)
                            && value < smallest_big_scale =>
                    {
                        total += current * value;
                        current = 0;
                    }
                    _ => break,
                }
                ordinal_value = true;
            } else {
                break;
            }
            end = Some(k);
            words += 1;
            if ordinal_value || state == State::Zero || self.has_trail(k) {
                break;
            }
            k += 1;
        }
        let mut end = end?;
        let value = total + current;
        let mut kept_scale = None;
        let last = self.lower(end);
        if state == State::BigScale && last != "thousand" {
            let scale = big_scale(last).unwrap_or(1);
            if value.is_multiple_of(scale) && value / scale < 1000 {
                kept_scale = Some(((value / scale).to_string(), last.to_string()));
            }
        }
        let mut decimals = Vec::new();
        if !ordinal_value && kept_scale.is_none() && !leading_a {
            while !self.has_trail(end) && end + 1 < self.len() {
                let point = end + 1;
                if self.lower(point) != "point" || !self.is_bare(point) {
                    break;
                }
                let mut digits = String::new();
                let mut j = point + 1;
                while j < self.len() && self.number_word_usable(j, false) {
                    let Some(digit) = digit_word(self.lower(j)) else {
                        break;
                    };
                    digits.push_str(&digit.to_string());
                    j += 1;
                    if self.has_trail(j - 1) {
                        break;
                    }
                }
                if digits.is_empty() {
                    break;
                }
                decimals.push(digits);
                end = j - 1;
            }
            // "two point five billion" keeps its scale word.
            let next = end + 1;
            if decimals.len() == 1
                && value < 1000
                && next < self.len()
                && !self.has_trail(end)
                && self.number_word_usable(next, false)
                && matches!(self.lower(next), "million" | "billion" | "trillion")
            {
                kept_scale = Some((
                    format!("{value}.{}", decimals[0]),
                    self.lower(next).to_string(),
                ));
                end = next;
            }
        }
        Some(Phrase {
            start,
            end,
            value,
            decimals,
            ordinal: ordinal_value,
            scale_alone: leading_a && words == 1,
            small_word: words == 1 && !leading_a && value < 10 && hyphenated_tens(last).is_none(),
            kept_scale,
            digits: None,
        })
    }

    /// What follows a phrase and forces its digits, and the last word that
    /// the number takes with it.
    fn context_after(&self, phrase: &Phrase) -> (Context, usize) {
        let none = (Context::None, phrase.end);
        let next = phrase.end + 1;
        if self.has_trail(phrase.end) || next >= self.len() || !self.can_join_right(next) {
            return none;
        }
        let word = self.lower(next);
        if let Some(symbol) = currency_symbol(word) {
            let weight = matches!(word, "pound" | "pounds")
                && ((!self.has_trail(next)
                    && next + 1 < self.len()
                    && self.lower(next + 1) == "of")
                    || (phrase.start > 0
                        && has(lexicon::WEIGHT_CUES, self.lower(phrase.start - 1))));
            if weight {
                return (Context::UnitWord, phrase.end);
            }
            if let Some((cents, end)) = self.cents_after(phrase, next) {
                return (
                    Context::Amount {
                        symbol,
                        cents: Some(cents),
                    },
                    end,
                );
            }
            return (
                Context::Amount {
                    symbol,
                    cents: None,
                },
                next,
            );
        }
        if let Some((_, written)) = lexicon::MINOR_CURRENCY_WORDS
            .iter()
            .find(|(w, _)| *w == word)
        {
            return if *written == "p" {
                (Context::Pence, next)
            } else {
                (Context::Cents, phrase.end)
            };
        }
        if word == "percent" {
            return (Context::Percent, next);
        }
        if word == "per"
            && !self.has_trail(next)
            && next + 1 < self.len()
            && self.lower(next + 1) == "cent"
            && self.can_join_right(next + 1)
        {
            return (Context::Percent, next + 1);
        }
        if let Some((_, symbol)) = lexicon::ABBREVIATED_UNITS.iter().find(|(w, _)| *w == word) {
            return (Context::Unit(symbol), next);
        }
        if has(lexicon::DIGIT_UNIT_WORDS, word) {
            return (Context::UnitWord, phrase.end);
        }
        none
    }

    /// "and fifty cents" after "five dollars": the cents, from 0 to 99, and
    /// the word that names them.
    fn cents_after(&self, phrase: &Phrase, currency: usize) -> Option<(u64, usize)> {
        if !phrase.decimals.is_empty()
            || phrase.kept_scale.is_some()
            || phrase
                .digits
                .as_deref()
                .is_some_and(|d| !d.chars().all(|c| c.is_ascii_digit()))
            || self.has_trail(currency)
            || currency + 2 >= self.len()
            || self.lower(currency + 1) != "and"
            || !self.is_bare(currency + 1)
        {
            return None;
        }
        let minor = self
            .number_phrase(currency + 2)
            .or_else(|| self.digits_phrase(currency + 2))
            .filter(|p| {
                p.value < 100
                    && p.decimals.is_empty()
                    && !p.ordinal
                    && !p.scale_alone
                    && p.digits
                        .as_deref()
                        .is_none_or(|d| d.chars().all(|c| c.is_ascii_digit()))
            })?;
        let word = minor.end + 1;
        let names_minor = word < self.len()
            && !self.has_trail(minor.end)
            && self.can_join_right(word)
            && lexicon::MINOR_CURRENCY_WORDS
                .iter()
                .any(|(w, _)| *w == self.lower(word));
        names_minor.then_some((minor.value, word))
    }

    /// How each number is written, or `None` to leave it as spoken.
    fn decide(&self, items: &[Item]) -> Vec<Option<Vec<String>>> {
        let mut range_digits = vec![false; items.len()];
        let mut range_words = vec![false; items.len()];
        for n in 1..items.len() {
            let (a, b) = (&items[n - 1], &items[n]);
            let (
                Kind::Number {
                    phrase: left,
                    context: left_context,
                },
                Kind::Number {
                    phrase: right,
                    context: right_context,
                },
            ) = (&a.kind, &b.kind)
            else {
                continue;
            };
            let joiner = a.end + 1;
            if b.start != joiner + 1
                || self.has_trail(a.end)
                || !self.is_bare(joiner)
                || !has(lexicon::RANGE_JOINERS, self.lower(joiner))
                || left.ordinal
                || right.ordinal
                || left.scale_alone
                || right.scale_alone
            {
                continue;
            }
            let forced = |phrase: &Phrase, context: &Context| {
                *context != Context::None || !phrase.decimals.is_empty()
            };
            let left_forced = forced(left, left_context);
            if self.is_sentence_start(a.start) && !left_forced {
                // "Five to twelve people came." stays as words throughout.
                range_words[n - 1] = true;
                range_words[n] = true;
            } else if left.value >= 10
                || right.value >= 10
                || left_forced
                || forced(right, right_context)
                || self.counter_before(left.start)
            {
                range_digits[n - 1] = true;
                range_digits[n] = true;
            }
        }
        items
            .iter()
            .enumerate()
            .map(|(n, item)| match &item.kind {
                Kind::Fixed(cores) => Some(cores.clone()),
                Kind::Keep => None,
                Kind::Number { phrase, context } => {
                    if range_words[n] {
                        return None;
                    }
                    self.write_number(phrase, context, range_digits[n])
                }
            })
            .collect()
    }

    /// A word in `counters` right before word `start` ("page seven").
    fn counter_before(&self, start: usize) -> bool {
        start > 0 && !self.has_trail(start - 1) && has(lexicon::COUNTERS, self.lower(start - 1))
    }

    /// The day of a month: right after a capitalised month, or before "of"
    /// and a capitalised month.
    fn is_day_of_month(&self, phrase: &Phrase) -> bool {
        let month = |k: usize| {
            k < self.len() && has(lexicon::MONTHS, self.lower(k)) && self.tokens[k].is_capitalised()
        };
        (phrase.start > 0 && !self.has_trail(phrase.start - 1) && month(phrase.start - 1))
            || (!self.has_trail(phrase.end)
                && phrase.end + 2 < self.len()
                && self.lower(phrase.end + 1) == "of"
                && !self.has_trail(phrase.end + 1)
                && month(phrase.end + 2))
    }

    /// A spoken fraction of the hour or an "o'clock" time, which stays as
    /// words: "half two", "ten past six", "five o'clock".
    fn is_hour_phrase(&self, phrase: &Phrase) -> bool {
        let before = |k: usize, word: &str| k > 0 && self.lower(k - 1) == word;
        let after = phrase.end + 1;
        before(phrase.start, "half")
            || before(phrase.start, "past")
            || (before(phrase.start, "to")
                && phrase.start > 1
                && matches!(self.lower(phrase.start - 2), "quarter" | "half"))
            || (after < self.len() && matches!(self.lower(after), "o'clock" | "past"))
    }

    fn write_number(
        &self,
        phrase: &Phrase,
        context: &Context,
        range_digits: bool,
    ) -> Option<Vec<String>> {
        let spoken = phrase.digits.is_none();
        // Two numbers side by side are not clearly one number.
        if spoken && (self.number_before(phrase.start) || self.number_after(phrase.end)) {
            return None;
        }
        if spoken && *context == Context::None && self.is_hour_phrase(phrase) {
            return None;
        }
        if phrase.ordinal {
            let digits = self.is_day_of_month(phrase)
                || (phrase.value >= 10 && !self.is_sentence_start(phrase.start));
            return digits
                .then(|| vec![format!("{}{}", phrase.value, ordinal_suffix(phrase.value))]);
        }
        let forced = *context != Context::None || !phrase.decimals.is_empty();
        if !forced {
            if !spoken || self.is_sentence_start(phrase.start) {
                return None;
            }
            let counted = range_digits || self.counter_before(phrase.start);
            if !counted && (phrase.scale_alone || phrase.small_word || phrase.value < 10) {
                return None;
            }
        }
        let (number, scale) = match (&phrase.digits, &phrase.kept_scale) {
            (Some(digits), _) => (digits.clone(), None),
            (None, Some((head, scale))) => (head.clone(), Some(scale.clone())),
            (None, None) => {
                let mut number = format_integer(phrase.value, self.code);
                for group in &phrase.decimals {
                    number.push('.');
                    number.push_str(group);
                }
                (number, None)
            }
        };
        let mut cores = match context {
            Context::Amount {
                symbol,
                cents: Some(cents),
            } => vec![format!("{symbol}{number}.{cents:02}")],
            Context::Amount { symbol, .. } => vec![format!("{symbol}{number}")],
            Context::Pence => vec![format!("{number}p")],
            Context::Percent if scale.is_none() => vec![format!("{number}%")],
            _ => vec![number],
        };
        if let Some(scale) = scale {
            cores.push(if *context == Context::Percent {
                format!("{scale}%")
            } else {
                scale
            });
        }
        if let Context::Unit(symbol) = context {
            cores.push(symbol.to_string());
        }
        Some(cores)
    }
}

#[cfg(test)]
mod tests {
    use crate::polish_input::Format;
    use crate::spoken_forms::write_spoken_forms;
    use crate::transcript_cleanup::StageOptions;

    fn forms(text: &str) -> String {
        write_spoken_forms(text, &StageOptions::new("en"))
    }

    #[test]
    fn follows_the_house_style() {
        assert_eq!(forms("we invited twelve people"), "we invited 12 people");
        assert_eq!(forms("we invited seven people"), "we invited seven people");
        assert_eq!(forms("Twelve people came."), "Twelve people came.");
        assert_eq!(forms("it took a hundred tries"), "it took a hundred tries");
        assert_eq!(
            forms("they sold one hundred and five copies"),
            "they sold 105 copies"
        );
        assert_eq!(forms("it holds forty five thousand"), "it holds 45,000");
        let code = StageOptions {
            format: Format::Code,
            ..StageOptions::new("en")
        };
        assert_eq!(
            write_spoken_forms("set it to ten thousand", &code),
            "set it to 10000"
        );
    }

    #[test]
    fn writes_amounts_units_and_per_cent() {
        assert_eq!(forms("it costs twenty five euros"), "it costs €25");
        assert_eq!(forms("about five per cent."), "about 5%.");
        assert_eq!(forms("one hundred twenty euros"), "€120");
        assert_eq!(
            forms("it was five dollars and fifty cents."),
            "it was $5.50."
        );
        assert_eq!(
            forms("they raised two million dollars"),
            "they raised $2 million"
        );
        assert_eq!(forms("it took five hundred milliseconds"), "it took 500 ms");
        assert_eq!(forms("buy five pounds of flour"), "buy 5 pounds of flour");
        assert_eq!(forms("it was five pence"), "it was 5p");
    }

    #[test]
    fn writes_times_years_and_ordinals() {
        assert_eq!(forms("meet at two thirty pm"), "meet at 2:30 pm");
        assert_eq!(forms("meet at seven oh five a.m."), "meet at 7:05 a.m.");
        assert_eq!(forms("meet at half ten"), "meet at half ten");
        assert_eq!(forms("come at ten o'clock"), "come at ten o'clock");
        assert_eq!(forms("born in nineteen eighty five"), "born in 1985");
        assert_eq!(forms("the twenty first century"), "the 21st century");
        assert_eq!(forms("due March third"), "due March 3rd");
        assert_eq!(forms("the first time"), "the first time");
    }

    #[test]
    fn leaves_unclear_numbers_as_spoken() {
        assert_eq!(forms("the twenty twenty four budget"), "the 2024 budget");
        assert_eq!(forms("the nineteen eighties"), "the 1980s");
        assert_eq!(forms("meet around two thirty."), "meet around 2:30.");
        assert_eq!(
            forms("we read about Apollo Eleven"),
            "we read about Apollo Eleven"
        );
        assert_eq!(forms("she is twenty-something"), "she is twenty-something");
        assert_eq!(
            forms("he has twenty twenty vision"),
            "he has twenty twenty vision"
        );
        assert_eq!(
            forms("built in eighteen sixty five"),
            "built in eighteen sixty five"
        );
        assert_eq!(
            forms("about twelve thirty people"),
            "about twelve thirty people"
        );
        assert_eq!(
            forms("that's the point five people made"),
            "that's the point five people made"
        );
    }
}
