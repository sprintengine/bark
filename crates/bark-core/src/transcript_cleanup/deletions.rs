//! The deletions stage: fillers, stutters and repeated phrases, cue
//! corrections and clause takebacks, partial restarts and soft fillers, in
//! that order (`shared/cleanup-conformance/README.md`, "Stage 2").

use std::ops::Range;

use super::{CleanupOptions, EditKind, Work};
use crate::lexicon::{self, has};
use crate::text;

use lexicon::{CLAUSE_CUES, CUES, LIKE_FOLLOWERS, YOU_KNOW_VERB_CUES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RepairClass {
    Day,
    Month,
    Number,
    Name,
    Term,
    NounPhrase,
}

#[derive(Clone, Debug)]
struct Repair {
    /// The first word, prefixes such as "on" included.
    start: usize,
    /// The first word of the typed phrase.
    core_start: usize,
    /// The last word, inclusive.
    end: usize,
    class: RepairClass,
    /// The index of a counted word after a number.
    unit: Option<usize>,
    prefixes: Vec<String>,
}

impl Work {
    pub fn remove_disfluencies(&mut self, cleanup: CleanupOptions) {
        if self.tokens.is_empty() {
            return;
        }
        if cleanup.fillers {
            self.remove_hard_fillers();
        }
        if cleanup.repeats || cleanup.restarts {
            self.remove_repeats(cleanup.repeats, cleanup.restarts);
        }
        if self.english && cleanup.corrections {
            self.apply_cue_corrections();
        }
        if self.english && cleanup.restarts {
            self.remove_partial_restarts();
        }
        if self.english && cleanup.fillers {
            self.remove_soft_fillers();
        }
    }

    // 1. Hard fillers and back-channel noises.

    fn is_hard_filler(&self, lower: &str) -> bool {
        has(lexicon::FILLERS_UNIVERSAL, lower)
            || (self.english && has(lexicon::FILLERS_ENGLISH, lower))
    }

    fn remove_hard_fillers(&mut self) {
        let mut i = 0;
        while i < self.len() {
            let t = &self.tokens[i];
            if !t.quoted
                && !t.is_all_caps()
                && t.lead.is_empty()
                && self.is_hard_filler(t.lower())
                && self.guard_allows(i..i + 1, 0..0, i + 1..i + 1)
            {
                self.remove(i, i + 1, EditKind::Filler, true, true);
                continue;
            }
            if let Some(length) = self.back_channel(i) {
                if self.guard_allows(i..i + length, 0..0, i + length..i + length) {
                    self.remove(i, i + length, EditKind::Filler, false, true);
                    continue;
                }
            }
            i += 1;
        }
    }

    /// A back-channel noise that is a sentence of its own: "Mm-hmm." after a
    /// finished sentence. "Uh-huh, that's right." is a reply and stays.
    fn back_channel(&self, i: usize) -> Option<usize> {
        let t = &self.tokens[i];
        if t.quoted || !t.lead.is_empty() {
            return None;
        }
        let length = if has(lexicon::BACKCHANNELS, t.lower()) {
            1
        } else if i + 1 < self.len()
            && t.trail.is_empty()
            && lexicon::BACKCHANNEL_PAIRS
                .iter()
                .any(|(a, b)| t.lower() == *a && self.lower(i + 1) == *b)
        {
            2
        } else {
            return None;
        };
        let alone = (i == 0 || self.tokens[i - 1].ends_sentence())
            && self.tokens[i + length - 1].ends_sentence();
        alone.then_some(length)
    }

    // 2. Stutters and repeated phrases.

    fn remove_repeats(&mut self, words: bool, phrases: bool) {
        if words && self.english {
            self.collapse_hyphen_stutters();
            self.remove_cut_off_fragments();
            self.remove_word_runs();
        }
        self.remove_phrase_repeats(words, phrases);
    }

    /// "I-I-I think" becomes "I think". Only words in the stutter list:
    /// "bye-bye" and "so-so" are words.
    fn collapse_hyphen_stutters(&mut self) {
        for (i, in_term) in self.term_mask().into_iter().enumerate() {
            let t = &self.tokens[i];
            if t.quoted || !t.core().contains('-') || in_term {
                continue;
            }
            let parts: Vec<&str> = t.core().split('-').collect();
            let first = parts[0];
            if parts.len() < 2
                || first.is_empty()
                || !parts
                    .iter()
                    .all(|p| p.to_lowercase() == first.to_lowercase())
                || !has(lexicon::STUTTER_WORDS, &text::lowered(first))
            {
                continue;
            }
            let before = t.text();
            let last = parts[parts.len() - 1].to_string();
            let upper = first.chars().next().is_some_and(char::is_uppercase);
            self.tokens[i].set_core(last);
            if upper {
                self.tokens[i].capitalise();
            }
            let after = self.tokens[i].text();
            let origin = self.tokens[i].origin;
            self.record(EditKind::Repetition, &before, &after, origin);
        }
    }

    /// "th- the" becomes "the": a cut-off start of the next word.
    fn remove_cut_off_fragments(&mut self) {
        let mut i = 0;
        while i + 1 < self.len() {
            let t = &self.tokens[i];
            let next = &self.tokens[i + 1];
            let letters = t.core().chars().count();
            if !t.quoted
                && t.trail == "-"
                && t.lead.is_empty()
                && (1..=4).contains(&letters)
                && t.core().chars().all(char::is_alphabetic)
                && next.core().chars().count() > letters
                && next.lower().starts_with(t.lower())
                && self.guard_allows(i..i + 1, 0..0, i + 1..i + 1)
            {
                self.remove(i, i + 1, EditKind::Repetition, false, true);
                continue;
            }
            i += 1;
        }
    }

    /// "the the", "I, I" and "to to to": runs of one word from the stutter
    /// list keep their last copy.
    fn remove_word_runs(&mut self) {
        let mut i = 0;
        while i + 1 < self.len() {
            let word = self.lower(i).to_string();
            if self.tokens[i].quoted
                || self.tokens[i].is_punctuation_only()
                || !has(lexicon::STUTTER_WORDS, &word)
            {
                i += 1;
                continue;
            }
            let mut j = i;
            while j + 1 < self.len()
                && self.lower(j + 1) == word
                && !self.tokens[j + 1].quoted
                && (self.tokens[j].trail.is_empty()
                    || self.tokens[j].trail == ","
                    || self.tokens[j].ends_with_cut_off())
                && self.tokens[j + 1].break_before == 0
            {
                j += 1;
            }
            // "If you need it, it is in the drawer": a comma that closes a
            // clause separates two words.
            if j > i
                && (i..j).any(|k| self.tokens[k].ends_with_comma())
                && self.clause_opens_with_subordinator(i)
            {
                i = j + 1;
                continue;
            }
            // "We hired With With": a stutter that holds a dictionary term,
            // a negation or a number is never removed.
            if j > i && self.guard_allows(i..j, 0..0, j..j) {
                self.remove(i, j, EditKind::Repetition, false, true);
                continue;
            }
            i += 1;
        }
    }

    /// Two adjacent copies of the same 2 to 12 words, with more of the
    /// sentence after them, lose the first copy. Two words are a repetition
    /// ("I think I think we") and three or more a restart. For other languages
    /// the phrase needs at least three words.
    fn remove_phrase_repeats(&mut self, short: bool, long: bool) {
        if !short && !long {
            return;
        }
        let shortest = if self.english { 2 } else { 3 };
        let mut i = 0;
        while i + 3 < self.len() {
            let max_n = 12.min((self.len() - i) / 2);
            let mut matched = 0;
            for n in (shortest..=max_n).rev() {
                if (n == 2 && !short) || (n > 2 && !long) {
                    continue;
                }
                if self.is_phrase_repeat(i, n)
                    && self.guard_allows(i..i + n, 0..0, self.window_after(i + n, n))
                {
                    matched = n;
                    break;
                }
            }
            if matched > 0 {
                let kind = if matched == 2 {
                    EditKind::Repetition
                } else {
                    EditKind::Restart
                };
                self.remove(i, i + matched, kind, false, true);
                continue;
            }
            i += 1;
        }
    }

    fn is_phrase_repeat(&self, a: usize, n: usize) -> bool {
        let b = a + n;
        // Something must follow the second copy.
        if b + n >= self.len() {
            return false;
        }
        for k in 0..n {
            let (x, y) = (&self.tokens[a + k], &self.tokens[b + k]);
            if x.lower() != y.lower()
                || x.quoted
                || y.quoted
                || x.is_punctuation_only()
                || y.is_punctuation_only()
            {
                return false;
            }
            if k < n - 1 && (!x.trail.is_empty() || !y.trail.is_empty()) {
                return false;
            }
            if k > 0 && (x.break_before > 0 || y.break_before > 0) {
                return false;
            }
        }
        let first_end = &self.tokens[b - 1];
        // "I love you. I love you more every day.": a finished sentence is not
        // a restart.
        if first_end.ends_sentence() || first_end.trail.contains(['?', '!']) {
            return false;
        }
        if self.tokens[b + n - 1].ends_sentence() {
            return false;
        }
        let follower = &self.tokens[b + n];
        if follower.is_punctuation_only() || follower.break_before > 0 {
            return false;
        }
        let phrase = (a..b).map(|k| self.lower(k)).collect::<Vec<_>>().join(" ");
        if has(lexicon::EMPHATIC_PHRASES, &phrase) {
            return false;
        }
        // "New York, New York": a repeated name is a name.
        if (b..b + n).all(|k| self.tokens[k].is_capitalised() && !Self::is_i_form(self.lower(k))) {
            return false;
        }
        // Digit runs and phone numbers.
        if (a..b).all(|k| is_number(&self.tokens[k])) {
            return false;
        }
        // "Fine thanks, fine thanks": two content words repeated across a
        // pause are emphasis.
        if n == 2 && first_end.has_pause() && !lexicon::is_function_word(self.lower(b - 1)) {
            return false;
        }
        // "If you can, you can come": the first copy closes a subordinate
        // clause.
        if a > 0 && has(lexicon::SUBORDINATORS, self.lower(a - 1)) && first_end.has_pause() {
            return false;
        }
        true
    }

    // 3. Cue corrections and clause takebacks.

    fn apply_cue_corrections(&mut self) {
        let mut c = 0;
        while c < self.len() {
            let Some(cue) = self.match_cue(c) else {
                c += 1;
                continue;
            };
            let cue_end = c + cue.len();
            if c > 0 {
                if let Some((repair, reparandum)) =
                    self.first_correction(c, cue_end)
                        .filter(|(repair, reparandum)| {
                            self.correction_is_allowed(*reparandum, repair, c..cue_end)
                        })
                {
                    let restart_at = reparandum.0;
                    self.apply_correction(reparandum, repair);
                    c = restart_at;
                    continue;
                }
            }
            if CLAUSE_CUES.contains(&cue) && self.take_back_clause(c, cue_end) {
                c = 0;
                continue;
            }
            c += 1;
        }
    }

    /// The sentence rule and the guard for a cue correction. The removed words
    /// may cross a sentence end only where the cue opens the sentence right
    /// after the reparandum ("See you on Tuesday. Sorry, Wednesday."). Each
    /// negation, number or term that they remove, other than the cue's own
    /// words, needs one of its kind in the repair.
    fn correction_is_allowed(
        &self,
        reparandum: (usize, usize),
        repair: &Repair,
        cue: Range<usize>,
    ) -> bool {
        let (from, to) = (reparandum.0, repair.start);
        let crosses = (from..to.saturating_sub(1))
            .any(|k| self.tokens[k].ends_sentence() && k + 1 != cue.start);
        !crosses && self.guard_allows(from..to, cue, repair.start..repair.end + 1)
    }

    fn first_correction(
        &self,
        cue_start: usize,
        cue_end: usize,
    ) -> Option<(Repair, (usize, usize))> {
        self.parse_repairs(cue_end).into_iter().find_map(|repair| {
            self.parse_reparandum(cue_start - 1, &repair)
                .map(|r| (repair, r))
        })
    }

    fn match_cue(&self, c: usize) -> Option<&'static [&'static str]> {
        for cue in CUES {
            let end = c + cue.len();
            if end > self.len() {
                continue;
            }
            if !(0..cue.len()).all(|k| self.lower(c + k) == cue[k] && !self.tokens[c + k].quoted) {
                continue;
            }
            // Inside a cue only a comma may sit between words ("no, wait").
            if !(c..end - 1).all(|k| self.tokens[k].trail.is_empty() || self.tokens[k].trail == ",")
            {
                continue;
            }
            // "I can't do Monday, sorry. Tuesday?": a cue that ends its
            // sentence is an apology, not a correction.
            if self.tokens[end - 1].ends_sentence() && !CLAUSE_CUES.contains(cue) {
                continue;
            }
            return Some(cue);
        }
        None
    }

    /// Every reading of the words after a cue as a typed repair that stands
    /// alone.
    fn parse_repairs(&self, s: usize) -> Vec<Repair> {
        let mut j = s;
        let mut prefixes: Vec<String> = Vec::new();
        while j < self.len() && self.tokens[j].is_punctuation_only() {
            j += 1;
        }
        let start = j;
        while j < self.len()
            && prefixes.len() < 2
            && has(lexicon::REPAIR_PREFIXES, self.lower(j))
            && self.tokens[j].trail.is_empty()
            && !self.tokens[j].quoted
        {
            prefixes.push(self.lower(j).to_string());
            j += 1;
        }
        if j >= self.len() || self.tokens[j].quoted {
            return Vec::new();
        }
        let mut candidates = Vec::new();
        // A dictionary term written exactly as the term.
        for (term_start, term_end) in self.written_terms() {
            if term_start == j {
                candidates.push(Repair {
                    start,
                    core_start: j,
                    end: term_end - 1,
                    class: RepairClass::Term,
                    unit: None,
                    prefixes: prefixes.clone(),
                });
            }
        }
        let word = &self.tokens[j];
        let make = |end: usize, class: RepairClass, unit: Option<usize>| Repair {
            start,
            core_start: j,
            end,
            class,
            unit,
            prefixes: prefixes.clone(),
        };
        if has(lexicon::WEEKDAYS, word.lower()) || has(lexicon::RELATIVE_DAYS, word.lower()) {
            candidates.push(make(j, RepairClass::Day, None));
        } else if has(lexicon::MONTHS, word.lower()) && word.is_capitalised() {
            candidates.push(make(j, RepairClass::Month, None));
        } else if is_number(word) {
            let mut e = j;
            while let Some(next) = self.number_run_continues(e) {
                e = next;
            }
            if e + 1 < self.len() && self.tokens[e].trail.is_empty() && self.is_counted_word(e + 1)
            {
                candidates.push(make(e + 1, RepairClass::Number, Some(e + 1)));
            }
            candidates.push(make(e, RepairClass::Number, None));
        } else if has(lexicon::DETERMINERS, word.lower())
            && word.lower() != "no"
            && word.trail.is_empty()
            && prefixes.iter().all(|p| has(lexicon::PREPOSITIONS, p))
        {
            for length in 1..=3 {
                let e = j + length;
                if e >= self.len()
                    || !(j..e).all(|k| self.tokens[k].trail.is_empty() && !self.tokens[k].quoted)
                {
                    break;
                }
                candidates.push(make(e, RepairClass::NounPhrase, None));
            }
        } else if self.is_name_word(j) {
            let mut e = j;
            while e + 1 < self.len()
                && e - j < 2
                && self.tokens[e].trail.is_empty()
                && self.is_name_word(e + 1)
                && !has(lexicon::WEEKDAYS, self.lower(e + 1))
            {
                e += 1;
            }
            candidates.push(make(e, RepairClass::Name, None));
        }
        candidates
            .into_iter()
            .filter(|r| self.repair_ends_cleanly(r))
            .filter(|r| {
                r.class != RepairClass::NounPhrase || self.is_noun_phrase(r.core_start + 1, r.end)
            })
            .collect()
    }

    /// A repair stands alone: it ends the clause, or only a linking word
    /// follows it.
    fn repair_ends_cleanly(&self, r: &Repair) -> bool {
        self.boundary_after(r.end) || has(lexicon::FOLLOWS_REPAIR, self.lower(r.end + 1))
    }

    /// The words before a cue that the repair replaces: `(start, end)` with
    /// `end` exclusive.
    fn parse_reparandum(&self, e: usize, repair: &Repair) -> Option<(usize, usize)> {
        let t = &self.tokens[e];
        if t.quoted || t.is_punctuation_only() {
            return None;
        }
        // An answered question ("Is it Tuesday? No, Wednesday") is not a
        // correction.
        if t.trail.contains(['?', '!']) {
            return None;
        }
        let mut start = match repair.class {
            RepairClass::Day => {
                if !(has(lexicon::WEEKDAYS, t.lower()) || has(lexicon::RELATIVE_DAYS, t.lower())) {
                    return None;
                }
                e
            }
            RepairClass::Month => {
                if !(has(lexicon::MONTHS, t.lower()) && t.is_capitalised()) {
                    return None;
                }
                e
            }
            RepairClass::Number => {
                let mut s = e;
                let mut our_unit = None;
                if !is_number(t)
                    && e > 0
                    && self.is_counted_word(e)
                    && is_number(&self.tokens[e - 1])
                    && self.tokens[e - 1].trail.is_empty()
                {
                    s = e - 1;
                    our_unit = Some(e);
                }
                if !is_number(&self.tokens[s]) {
                    return None;
                }
                // "20 chairs, no wait, 30 chairs" or "6 places, actually 8";
                // never "2 kids, sorry, 3 dogs".
                if let Some(theirs) = repair.unit {
                    let ours = our_unit?;
                    if !same_unit(self.tokens[ours].lower(), self.tokens[theirs].lower()) {
                        return None;
                    }
                }
                while let Some(previous) = self.number_run_reaches_back(s) {
                    s = previous;
                }
                s
            }
            RepairClass::Name => {
                if !self.is_name_word(e) {
                    return None;
                }
                let mut s = e;
                while s > 0
                    && e - s < 2
                    && self.tokens[s - 1].trail.is_empty()
                    && self.is_name_word(s - 1)
                    && !self.tokens[s - 1].quoted
                {
                    s -= 1;
                }
                // A capital that only starts the sentence proves nothing.
                if self.is_sentence_start(s) {
                    return None;
                }
                s
            }
            RepairClass::Term => self
                .term_occurrences()
                .into_iter()
                .filter(|(s, end)| *end == e + 1 && !self.any_quoted(*s, *end))
                .map(|(s, _)| s)
                .min()?,
            RepairClass::NounPhrase => {
                let mut found = None;
                for length in 1..=3 {
                    if length > e {
                        break;
                    }
                    let d = e - length;
                    if !(d..e).all(|k| self.tokens[k].trail.is_empty() && !self.tokens[k].quoted) {
                        break;
                    }
                    if has(lexicon::DETERMINERS, self.lower(d))
                        && self.lower(d) != "no"
                        && self.is_noun_phrase(d + 1, e)
                    {
                        found = Some(d);
                        break;
                    }
                }
                let d = found?;
                let repair_words = repair.end - repair.core_start;
                if repair_words.abs_diff(e - d) > 1 {
                    return None;
                }
                // The guard keeps "the 5 boxes, sorry, the boxes", which would
                // lose a number that nothing replaces.
                d
            }
        };
        // "on Tuesday, sorry, on Wednesday": the wrong preposition goes too.
        for prefix in repair.prefixes.iter().rev() {
            if start == 0
                || self.lower(start - 1) != prefix
                || !self.tokens[start - 1].trail.is_empty()
                || self.tokens[start - 1].quoted
            {
                break;
            }
            start -= 1;
        }
        Some((start, e + 1))
    }

    fn apply_correction(&mut self, reparandum: (usize, usize), repair: Repair) {
        let (remove_from, remove_to) = (reparandum.0, repair.start);
        // A repair without the reparandum's unit keeps it: "50 euros, sorry,
        // 60" becomes "60 euros".
        let last = reparandum.1 - 1;
        let carried = (repair.class == RepairClass::Number
            && !is_number(&self.tokens[last])
            && repair.unit.is_none())
        .then(|| self.tokens[last].clone());
        match carried {
            Some(mut unit) => {
                let removed = text::join(&self.tokens[reparandum.0..=repair.end]);
                let position = self.tokens[reparandum.0].origin;
                unit.trail = std::mem::take(&mut self.tokens[repair.end].trail);
                unit.break_before = 0;
                self.tokens.insert(repair.end + 1, unit);
                let new_end = repair.end + 1 - (remove_to - remove_from);
                self.remove(
                    remove_from,
                    remove_to,
                    EditKind::SelfCorrection,
                    false,
                    false,
                );
                let inserted =
                    text::join(&self.tokens[new_end - (repair.end - repair.start)..=new_end]);
                self.record(EditKind::SelfCorrection, &removed, &inserted, position);
            }
            None => self.remove(
                remove_from,
                remove_to,
                EditKind::SelfCorrection,
                false,
                true,
            ),
        }
    }

    /// "Scratch that" and "let me rephrase" take back the clause before them,
    /// or the sentence before them when the cue starts a sentence. Only when
    /// the cue is set off on both sides.
    fn take_back_clause(&mut self, c: usize, cue_end: usize) -> bool {
        if c == 0 {
            return false;
        }
        let set_off_before = self.is_sentence_start(c) || self.tokens[c - 1].has_pause();
        let set_off_after = cue_end == self.len()
            || self.tokens[cue_end - 1].has_pause()
            || self.tokens[cue_end].break_before > 0;
        if !set_off_before || !set_off_after {
            return false;
        }
        let from = if self.is_sentence_start(c) {
            self.sentence_start(c - 1)
        } else {
            self.sentence_start(c)
        };
        if from >= c || self.any_quoted(from, cue_end) {
            return false;
        }
        self.remove(from, cue_end, EditKind::SelfCorrection, false, true);
        true
    }

    // 4. Partial restarts.

    /// "where you could, where you can find it": a fragment that ends on an
    /// unfinished word or a cut-off mark, restarted with the same two or more
    /// opening words.
    fn remove_partial_restarts(&mut self) {
        let mut k = 0;
        while k + 2 < self.len() {
            match self.partial_restart(k) {
                Some((p, c)) => {
                    self.remove(p, c, EditKind::Restart, false, true);
                    k = p;
                }
                None => k += 1,
            }
        }
    }

    fn partial_restart(&self, k: usize) -> Option<(usize, usize)> {
        let t = &self.tokens[k];
        if t.quoted || t.is_punctuation_only() || t.ends_sentence() {
            return None;
        }
        let mut c = k + 1;
        let mut cut_off = t.ends_with_cut_off();
        while c < self.len() && self.tokens[c].is_punctuation_only() {
            let p = &self.tokens[c];
            cut_off = cut_off || p.lead.contains('…') || p.trail.contains(['…', '—', '-']);
            c += 1;
        }
        if !(t.ends_with_comma() || cut_off)
            || c + 2 >= self.len()
            || self.tokens[c].break_before != 0
        {
            return None;
        }
        if !cut_off && !lexicon::incomplete_end().contains(t.lower()) {
            return None;
        }
        let floor = self.sentence_start(k).max(k.saturating_sub(12));
        let mut p = k;
        while p > floor {
            p -= 1;
            if self.lower(p) == self.lower(c) && p < k && self.lower(p + 1) == self.lower(c + 1) {
                let mut m = 0;
                while p + m <= k && c + m < self.len() && self.lower(p + m) == self.lower(c + m) {
                    m += 1;
                }
                let tail = (k + 1).saturating_sub(p + m);
                if m >= 2
                    && (1..=3).contains(&tail)
                    && c + m < self.len()
                    && (p..k).all(|i| self.tokens[i].trail.is_empty())
                    && !self.any_quoted(p, c + m)
                    && !(p > 0 && has(lexicon::SUBORDINATORS, self.lower(p - 1)))
                    && !self.crosses_sentence_end(p, c)
                    && self.guard_allows(p..c, 0..0, self.window_after(c, c - p))
                {
                    return Some((p, c));
                }
            }
        }
        None
    }

    /// The next word of a run of number tokens after word `e`: the next
    /// number token, or the cardinal after an "and" that follows a scale word
    /// ("one hundred and six"). No punctuation may sit between them.
    fn number_run_continues(&self, e: usize) -> Option<usize> {
        let joins =
            |k: usize| k < self.len() && is_number(&self.tokens[k]) && !self.tokens[k].quoted;
        if !self.tokens[e].trail.is_empty() {
            return None;
        }
        if joins(e + 1) {
            return Some(e + 1);
        }
        let after_and = e + 2;
        (has(lexicon::SCALES, self.lower(e))
            && joins(after_and)
            && self.lower(e + 1) == "and"
            && self.tokens[e + 1].trail.is_empty()
            && !self.tokens[e + 1].quoted
            && has(
                lexicon::CARDINALS,
                self.lower(after_and).split('-').next().unwrap_or(""),
            ))
        .then_some(after_and)
    }

    /// The word before word `s` that extends a run of number tokens back, as
    /// `number_run_continues` reads it forward.
    fn number_run_reaches_back(&self, s: usize) -> Option<usize> {
        if s == 0 {
            return None;
        }
        if is_number(&self.tokens[s - 1])
            && !self.tokens[s - 1].quoted
            && self.number_run_continues(s - 1) == Some(s)
        {
            return Some(s - 1);
        }
        (s >= 2 && self.number_run_continues(s - 2) == Some(s) && !self.tokens[s - 2].quoted)
            .then(|| s - 2)
    }

    // The guard and the sentence rule.

    /// The words after removed words that may hold what replaces them: as
    /// many as were removed, stopping after a sentence end or at the end of
    /// the line.
    fn window_after(&self, from: usize, count: usize) -> Range<usize> {
        let mut end = from;
        while end < self.len() && end - from < count {
            end += 1;
            if self.tokens[end - 1].ends_sentence() {
                break;
            }
        }
        from..end
    }

    /// Words `from..to` have a sentence end before their last word.
    fn crosses_sentence_end(&self, from: usize, to: usize) -> bool {
        (from..to.saturating_sub(1)).any(|k| self.tokens[k].ends_sentence())
    }

    /// The guard (`shared/cleanup-conformance/README.md`, "The guard"): for
    /// each kind of protected item that removing `removed` would lose, other
    /// than in the cue's own words `cue`, the repair window `window` must hold
    /// an item of the same kind. The kinds are negations, numbers and
    /// dictionary terms, and a term needs a whole occurrence in the window.
    /// "We should not be, we should be there" stays, because removing "not"
    /// would flip what was said.
    pub(super) fn guard_allows(
        &self,
        removed: Range<usize>,
        cue: Range<usize>,
        window: Range<usize>,
    ) -> bool {
        let terms = self.term_occurrences();
        let removed: Vec<usize> = removed.filter(|k| !cue.contains(k)).collect();
        let window_has =
            |kind: fn(&text::Token) -> bool| window.clone().any(|k| kind(&self.tokens[k]));
        let removes =
            |kind: fn(&text::Token) -> bool| removed.iter().any(|&k| kind(&self.tokens[k]));
        let removes_term = removed
            .iter()
            .any(|&k| terms.iter().any(|&(s, e)| s <= k && k < e));
        let window_has_term = terms
            .iter()
            .any(|&(s, e)| s >= window.start && e <= window.end);
        (!removes(is_negation) || window_has(is_negation))
            && (!removes(is_number) || window_has(is_number))
            && (!removes_term || window_has_term)
    }

    /// The occurrences of dictionary terms that are written exactly as the
    /// term, for a repair of the term class.
    fn written_terms(&self) -> Vec<(usize, usize)> {
        self.term_occurrences()
            .into_iter()
            .filter(|&(s, e)| {
                !self.any_quoted(s, e)
                    && self.is_written_term(&text::join_cores(&self.tokens[s..e]))
            })
            .collect()
    }

    // 5. Soft fillers: "you know", "I mean" and "like".

    fn remove_soft_fillers(&mut self) {
        let mut i = 0;
        while i < self.len() {
            if let Some(length) = self
                .soft_filler(i)
                .filter(|&length| self.guard_allows(i..i + length, 0..0, i + length..i + length))
            {
                self.remove(i, i + length, EditKind::Filler, true, true);
                continue;
            }
            i += 1;
        }
    }

    fn soft_filler(&self, i: usize) -> Option<usize> {
        let t = &self.tokens[i];
        if t.quoted || !t.lead.is_empty() {
            return None;
        }
        let set_off_before = self.is_sentence_start(i) || self.tokens[i - 1].ends_with_comma();
        let pair = |a: &str, b: &str| {
            t.lower() == a
                && i + 1 < self.len()
                && t.trail.is_empty()
                && !self.tokens[i + 1].quoted
                && self.lower(i + 1) == b
        };
        // A word follows in the same sentence.
        let continues = |second: usize| {
            second + 1 < self.len()
                && !self.tokens[second + 1].is_punctuation_only()
                && self.tokens[second + 1].break_before == 0
        };
        let comma_before = i > 0 && self.tokens[i - 1].ends_with_comma();
        if pair("you", "know") {
            let know = &self.tokens[i + 1];
            let verb = i > 0 && has(YOU_KNOW_VERB_CUES, self.lower(i - 1));
            if know.ends_with_comma() && continues(i + 1) && !verb {
                return Some(2);
            }
            if know.ends_sentence() && comma_before {
                return Some(2);
            }
            return None;
        }
        if pair("i", "mean") {
            let mean = &self.tokens[i + 1];
            if set_off_before && mean.ends_with_comma() && continues(i + 1) {
                return Some(2);
            }
            if mean.ends_sentence() && comma_before {
                return Some(2);
            }
            return None;
        }
        if set_off_before
            && t.lower() == "like"
            && t.ends_with_comma()
            && i + 1 < self.len()
            && has(LIKE_FOLLOWERS, self.lower(i + 1))
            && !self.tokens[i + 1].quoted
        {
            return Some(1);
        }
        None
    }

    // Word classes.

    /// A unit ("mg", "pm") or a counted noun after a number ("tablets",
    /// "chairs"): a lowercase word of letters that is not a function word, a
    /// linking word, a day or a number.
    fn is_counted_word(&self, i: usize) -> bool {
        let t = &self.tokens[i];
        if t.quoted || t.is_punctuation_only() || is_number(t) {
            return false;
        }
        if has(lexicon::COUNTED_UNITS, t.lower().trim_end_matches('.')) {
            return true;
        }
        t.core().chars().all(char::is_alphabetic)
            && !t.is_capitalised()
            && !lexicon::is_function_word(t.lower())
            && !has(lexicon::FOLLOWS_REPAIR, t.lower())
            && !has(lexicon::WEEKDAYS, t.lower())
            && !has(lexicon::RELATIVE_DAYS, t.lower())
    }

    /// A capitalised word that could be part of a name.
    fn is_name_word(&self, i: usize) -> bool {
        let t = &self.tokens[i];
        let letters = t.core().chars().count();
        t.is_capitalised()
            && !t.quoted
            && (letters > 1 || t.core() == "O")
            && t.core()
                .chars()
                .all(|c| c.is_alphabetic() || c == '\'' || c == '’' || c == '-')
            && !t.lower().ends_with("'s")
            && !has(lexicon::NOT_NAMES, t.lower())
            && !has(lexicon::WEEKDAYS, t.lower())
            && !has(lexicon::MONTHS, t.lower())
            && !has(lexicon::RELATIVE_DAYS, t.lower())
    }

    /// The words `from..=to` after a determiner are a noun phrase: numbers, or
    /// words that are not function words, verbs or adverbs
    /// (`crate::word_class`).
    fn is_noun_phrase(&self, from: usize, to: usize) -> bool {
        if from > to || to >= self.len() {
            return false;
        }
        (from..=to).all(|i| {
            let t = &self.tokens[i];
            is_number(t)
                || (!lexicon::is_function_word(t.lower())
                    && crate::word_class::can_be_in_noun_phrase(t.lower()))
        })
    }
}

fn is_negation(t: &text::Token) -> bool {
    has(lexicon::NEGATIONS, t.lower()) || t.lower().ends_with("n't")
}

/// A number token: a cardinal, scale or ordinal word, a hyphenated word whose
/// parts are all such words, or digits with inner ".", "," or ":" that may
/// start with a currency symbol and end with a short suffix.
pub(crate) fn is_number(t: &text::Token) -> bool {
    is_number_word(t.lower())
}

pub(crate) fn is_number_word(w: &str) -> bool {
    let spelled = |w: &str| {
        has(lexicon::CARDINALS, w) || has(lexicon::SCALES, w) || has(lexicon::ORDINALS, w)
    };
    if spelled(w) {
        return true;
    }
    if w.contains('-') {
        let parts: Vec<&str> = w.split('-').collect();
        if parts.len() > 1 && parts.iter().all(|p| spelled(p)) {
            return true;
        }
    }
    let s = w.strip_prefix(['£', '€', '$']).unwrap_or(w);
    if !s.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return false;
    }
    let digits_end = s
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_digit() || ".,:".contains(*c)))
        .map_or(s.len(), |(i, _)| i);
    let suffix = &s[digits_end..];
    suffix.is_empty()
        || [
            "st", "nd", "rd", "th", "pm", "am", "k", "m", "p", "%", "mg", "ml", "kg", "g", "s",
        ]
        .contains(&suffix)
}

/// "tablet" and "tablets", "box" and "boxes", "pm" and "a.m".
fn same_unit(a: &str, b: &str) -> bool {
    let x = a.trim_end_matches('.');
    let y = b.trim_end_matches('.');
    if x == y {
        return true;
    }
    if has(lexicon::COUNTED_UNITS, x) && has(lexicon::COUNTED_UNITS, y) {
        let times = ["pm", "am", "a.m", "p.m", "o'clock"];
        return times.contains(&x) && times.contains(&y);
    }
    fn singular(w: &str) -> &str {
        if w.len() > 3
            && w.ends_with("es")
            && ["x", "s", "ch", "sh"]
                .iter()
                .any(|e| w[..w.len() - 2].ends_with(e))
        {
            return &w[..w.len() - 2];
        }
        if w.len() > 2 && w.ends_with('s') {
            return &w[..w.len() - 1];
        }
        w
    }
    singular(x) == singular(y)
}
