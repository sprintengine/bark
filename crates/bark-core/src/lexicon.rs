//! The word lists that the cleanup rules use. Every entry is lowercase with
//! straight apostrophes.
//!
//! The lists from `DETERMINERS` to `CASING_CUES` are the shared lexicon in
//! `shared/cleanup-conformance/lexicon.json`, in the same order and under the
//! same names in upper case. A test loads that file and fails when the two
//! differ, so change both together. The lists after them are Bark's own: they
//! serve rules that the corpus leaves to each app, such as stray capitals.
//!
//! The structure of a correction follows the usual account of a self-repair in
//! speech: a reparandum (what is taken back), an optional interregnum (a filler
//! or an editing term such as "I mean", "sorry" or "no wait") and the repair.

// The corpus lists for the number grammar and casing cues are here so that
// the lexicon test compares every list, before the rules that use them exist.
#![allow(dead_code)]

use std::collections::HashSet;
use std::sync::OnceLock;

pub const DETERMINERS: &[&str] = &[
    "a", "an", "the", "my", "your", "our", "his", "her", "their", "its", "this", "that", "these",
    "those", "some", "another", "any", "each", "every", "no",
];

pub const SUBJECT_PRONOUNS: &[&str] = &[
    "i", "we", "you", "he", "she", "they", "it", "i'm", "i'll", "i've", "i'd", "we're", "we'll",
    "we've", "you're", "you'll", "he's", "she's", "they're", "it's", "there's", "that's", "let's",
];

pub const AUXILIARIES: &[&str] = &[
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "being",
    "am",
    "have",
    "has",
    "had",
    "do",
    "does",
    "did",
    "can",
    "could",
    "will",
    "would",
    "shall",
    "should",
    "may",
    "might",
    "must",
    "won't",
    "can't",
    "don't",
    "doesn't",
    "didn't",
    "isn't",
    "wasn't",
    "aren't",
    "weren't",
    "wouldn't",
    "couldn't",
    "shouldn't",
    "going",
    "gonna",
    "got",
    "need",
    "needs",
    "want",
    "wanted",
    "wants",
];

pub const PREPOSITIONS: &[&str] = &[
    "to", "of", "in", "on", "at", "for", "with", "from", "by", "about", "into", "onto", "over",
    "under", "after", "before", "between", "through", "during", "without", "within", "towards",
    "around", "until", "till",
];

pub const CONJUNCTIONS: &[&str] = &[
    "and", "but", "or", "nor", "so", "because", "if", "when", "while", "that", "than", "then",
    "whether", "where", "which", "who", "what", "how", "why",
];

/// Words that count as function words besides the determiners, pronouns, auxiliaries, prepositions
/// and conjunctions.
pub const FUNCTION_WORD_EXTRAS: &[&str] = &[
    "not", "just", "also", "as", "there", "here", "me", "him", "them", "us", "too", "very",
    "really", "then", "now",
];

/// Abbreviations whose full stop does not end a sentence.
pub const ABBREVIATIONS: &[&str] = &[
    "dr", "mr", "mrs", "ms", "mx", "st", "prof", "e.g", "i.e", "vs", "approx", "dept", "fig", "jr",
    "sr", "mt", "rev", "fr", "cllr", "sgt", "capt", "lt", "col", "cf", "ref",
];

/// Words that a sentence cannot end on. A full stop after one is a pause.
pub const CANNOT_END_SENTENCE: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "nor", "my", "your", "our", "their", "its", "than",
    "because", "whether", "every",
];

/// Function words that may end a finished clause, so a fragment that ends on one is not taken as
/// abandoned.
pub const INCOMPLETE_END_EXCLUSIONS: &[&str] = &[
    "that", "this", "these", "those", "some", "any", "no", "it", "what", "who", "why", "how",
    "need", "needs", "want", "wanted", "wants", "got", "going", "then", "so",
];

/// Filled pauses that are not words in any language that the speech models cover, so they are
/// fillers whatever the language.
pub const FILLERS_UNIVERSAL: &[&str] = &[
    "uh", "uhh", "uhm", "umm", "ummm", "ehm", "hm", "hmm", "hmmm", "mmm", "mhm", "mmhmm",
];

/// Filled pauses that are words in other languages ("um" in Portuguese and German, "er" in German),
/// so they are fillers only in English.
pub const FILLERS_ENGLISH: &[&str] = &["um", "er", "erm"];

/// Back-channel noises. They are removed only when they are a sentence of their own, because "Uh-
/// huh, that's right." is a reply.
pub const BACKCHANNELS: &[&str] = &["mm-hmm", "uh-huh"];

/// The same noises written as two words.
pub const BACKCHANNEL_PAIRS: &[(&str, &str)] = &[("mm", "hmm"), ("uh", "huh")];

/// Short words that a speaker repeats while finding the next word. A run of one of them keeps one
/// copy.
pub const STUTTER_WORDS: &[&str] = &[
    "the", "a", "an", "i", "we", "they", "he", "she", "to", "of", "at", "for", "with", "and",
    "but", "or", "my", "your", "our", "their", "this", "if", "because", "can", "will", "would",
    "should", "could", "i'm", "i'll", "i've", "i'd", "it's", "we're", "we'll", "there's", "what",
    "when", "where", "how", "are", "were", "am", "have", "has", "just", "it", "from", "be", "into",
];

/// Two-word and longer phrases that people repeat on purpose.
pub const EMPHATIC_PHRASES: &[&str] = &[
    "i know",
    "come on",
    "go on",
    "well done",
    "thank you",
    "hurry up",
    "oh my",
    "oh dear",
    "oh no",
    "my god",
    "you know",
    "hang on",
    "hold on",
    "wait a minute",
    "not now",
    "never again",
    "excuse me",
    "listen to me",
    "look at me",
    "slow down",
    "calm down",
    "shut up",
    "see you",
    "bye now",
    "all right",
    "right right",
    "okay okay",
    "yes please",
    "no thanks",
    "thank you so much",
    "thanks very much",
];

pub const SUBORDINATORS: &[&str] = &[
    "if", "when", "whenever", "as", "because", "since", "while", "though", "although", "unless",
    "until", "before", "after", "once", "whether", "wherever", "whatever", "however",
];

/// Words that make a sentence on their own. A sentence that is only these is not a filler sentence.
pub const INTERJECTIONS: &[&str] = &[
    "yes",
    "yeah",
    "yep",
    "no",
    "nope",
    "thanks",
    "ok",
    "okay",
    "well",
    "right",
    "sure",
    "hi",
    "hello",
    "hey",
    "sorry",
    "look",
    "listen",
    "honestly",
    "anyway",
    "grand",
    "great",
    "cheers",
    "morning",
    "afternoon",
];

/// Conjunctions that keep the comma before them when a filler between is removed.
pub const COMMA_KEEPING_CONJUNCTIONS: &[&str] = &[
    "and", "but", "or", "because", "then", "which", "although", "though",
];

/// Words before "you know" that make it a verb ("if you know the way").
pub const YOU_KNOW_VERB_CUES: &[&str] = &[
    "do", "did", "don't", "didn't", "if", "as", "what", "would", "could", "should", "might", "may",
    "can", "when", "once", "until", "unless", "how", "sure", "think",
];

/// Words after a set-off "like" that show it is a filler.
pub const LIKE_FOLLOWERS: &[&str] = &[
    "so",
    "really",
    "very",
    "totally",
    "completely",
    "just",
    "literally",
    "actually",
    "super",
    "i",
    "i'm",
    "i've",
    "i'd",
    "i'll",
    "you",
    "we",
    "he",
    "she",
    "they",
    "it",
    "it's",
    "that's",
    "there's",
    "honestly",
    "basically",
    "seriously",
    "absolutely",
    "not",
    "never",
    "always",
    "what",
];

/// Editing terms that announce a correction, longest first.
pub const CUES: &[&[&str]] = &[
    &["sorry", "i", "mean"],
    &["no", "i", "mean"],
    &["let", "me", "rephrase", "that"],
    &["let", "me", "rephrase"],
    &["no", "wait"],
    &["wait", "no"],
    &["no", "sorry"],
    &["sorry", "no"],
    &["no", "actually"],
    &["actually", "no"],
    &["or", "rather"],
    &["i", "mean"],
    &["scratch", "that"],
    &["make", "that"],
    &["sorry"],
    &["actually"],
    &["correction"],
    &["wait"],
];

/// Cues that take back the clause before them when no typed repair follows.
pub const CLAUSE_CUES: &[&[&str]] = &[
    &["scratch", "that"],
    &["let", "me", "rephrase"],
    &["let", "me", "rephrase", "that"],
];

/// Words that may sit between a cue and a repair, and that the repair may repeat ("on Tuesday,
/// sorry, on Wednesday").
pub const REPAIR_PREFIXES: &[&str] = &[
    "on", "at", "by", "in", "for", "from", "to", "until", "till", "before", "after", "next",
    "this", "last", "around", "about", "maybe", "say",
];

/// Words that may follow a repair and still leave it a repair rather than the start of a new
/// clause.
pub const FOLLOWS_REPAIR: &[&str] = &[
    "at",
    "on",
    "in",
    "for",
    "with",
    "and",
    "or",
    "then",
    "instead",
    "please",
    "if",
    "because",
    "so",
    "to",
    "by",
    "from",
    "until",
    "till",
    "before",
    "after",
    "but",
    "as",
    "of",
    "rather",
    "morning",
    "afternoon",
    "evening",
    "night",
    "week",
    "thanks",
    "next",
    "this",
    "the",
    "a",
];

/// Capitalised words that are not names.
pub const NOT_NAMES: &[&str] = &[
    "i",
    "i'm",
    "i'll",
    "i've",
    "i'd",
    "the",
    "a",
    "an",
    "this",
    "that",
    "it",
    "it's",
    "we",
    "you",
    "he",
    "she",
    "they",
    "my",
    "our",
    "your",
    "his",
    "her",
    "their",
    "there",
    "here",
    "what",
    "when",
    "where",
    "who",
    "why",
    "how",
    "yes",
    "no",
    "ok",
    "okay",
    "so",
    "and",
    "but",
    "or",
    "if",
    "then",
    "let's",
    "let",
    "please",
    "thanks",
    "thank",
    "sorry",
    "hi",
    "hello",
    "dear",
    "well",
    "actually",
    "also",
    "just",
    "can",
    "could",
    "would",
    "should",
    "will",
    "is",
    "are",
    "was",
    "were",
    "do",
    "does",
    "did",
    "maybe",
    "great",
    "good",
    "fine",
    "right",
    "see",
    "send",
    "tell",
    "ask",
    "call",
    "meet",
    "on",
    "at",
    "in",
    "wait",
    "mean",
    "scratch",
    "correction",
    "rather",
];

pub const WEEKDAYS: &[&str] = &[
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "mondays",
    "tuesdays",
    "wednesdays",
    "thursdays",
    "fridays",
    "saturdays",
    "sundays",
];

pub const RELATIVE_DAYS: &[&str] = &["today", "tomorrow", "tonight", "yesterday"];

pub const MONTHS: &[&str] = &[
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Words that flip what a clause says. A partial restart never removes one unless one follows.
pub const NEGATIONS: &[&str] = &[
    "not", "no", "never", "nor", "neither", "none", "nothing", "nobody", "nowhere", "cannot",
];

/// Units and time markers that may follow a number ("50 mg", "3 pm", "five o'clock").
pub const COUNTED_UNITS: &[&str] = &[
    "pm",
    "am",
    "a.m",
    "p.m",
    "o'clock",
    "euro",
    "euros",
    "pound",
    "pounds",
    "quid",
    "dollar",
    "dollars",
    "percent",
    "cent",
    "cents",
    "pence",
    "p",
    "k",
    "grand",
    "minute",
    "minutes",
    "mins",
    "min",
    "hour",
    "hours",
    "hrs",
    "day",
    "days",
    "week",
    "weeks",
    "month",
    "months",
    "year",
    "years",
    "mg",
    "milligrams",
    "mcg",
    "micrograms",
    "ml",
    "millilitres",
    "kg",
    "kilos",
    "kilograms",
    "g",
    "grams",
    "metres",
    "meters",
    "miles",
    "km",
    "kilometres",
    "litres",
    "seconds",
    "secs",
    "units",
    "tablets",
    "times",
    "mmol",
    "mmhg",
];

pub const CARDINALS: &[&str] = &[
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
    "thirty",
    "forty",
    "fifty",
    "sixty",
    "seventy",
    "eighty",
    "ninety",
];

pub const SCALES: &[&str] = &["hundred", "thousand", "million", "billion", "trillion"];

pub const ORDINALS: &[&str] = &[
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "thirteenth",
    "fourteenth",
    "fifteenth",
    "sixteenth",
    "seventeenth",
    "eighteenth",
    "nineteenth",
    "twentieth",
    "thirtieth",
    "fortieth",
    "fiftieth",
    "sixtieth",
    "seventieth",
    "eightieth",
    "ninetieth",
    "hundredth",
    "thousandth",
    "millionth",
];

pub const COUNTERS: &[&str] = &[
    "version", "page", "step", "chapter", "section", "line", "row", "column", "issue", "ticket",
    "port", "room", "figure", "table", "level", "phase", "episode", "season", "volume", "gate",
    "platform",
];

pub const TIME_CUES: &[&str] = &[
    "at", "by", "until", "till", "from", "before", "after", "around", "about",
];

pub const YEAR_CUES: &[&str] = &[
    "in", "since", "from", "until", "till", "by", "before", "after", "year", "of",
];

pub const RANGE_JOINERS: &[&str] = &["to", "and", "or", "through"];

pub const WEIGHT_CUES: &[&str] = &[
    "weigh", "weighs", "weighed", "weighing", "lost", "lose", "gained", "gain", "heavy",
];

pub const CURRENCY_WORDS: &[(&str, &str)] = &[
    ("dollar", "$"),
    ("dollars", "$"),
    ("euro", "€"),
    ("euros", "€"),
    ("pound", "£"),
    ("pounds", "£"),
];

pub const MINOR_CURRENCY_WORDS: &[(&str, &str)] = &[
    ("cent", "cents"),
    ("cents", "cents"),
    ("penny", "p"),
    ("pence", "p"),
];

pub const ABBREVIATED_UNITS: &[(&str, &str)] = &[
    ("millisecond", "ms"),
    ("milliseconds", "ms"),
    ("microsecond", "µs"),
    ("microseconds", "µs"),
    ("nanosecond", "ns"),
    ("nanoseconds", "ns"),
    ("kilobyte", "KB"),
    ("kilobytes", "KB"),
    ("megabyte", "MB"),
    ("megabytes", "MB"),
    ("gigabyte", "GB"),
    ("gigabytes", "GB"),
    ("terabyte", "TB"),
    ("terabytes", "TB"),
    ("hertz", "Hz"),
    ("kilohertz", "kHz"),
    ("megahertz", "MHz"),
    ("gigahertz", "GHz"),
    ("milligram", "mg"),
    ("milligrams", "mg"),
    ("gram", "g"),
    ("grams", "g"),
    ("kilogram", "kg"),
    ("kilograms", "kg"),
    ("kilo", "kg"),
    ("kilos", "kg"),
    ("millimetre", "mm"),
    ("millimetres", "mm"),
    ("millimeter", "mm"),
    ("millimeters", "mm"),
    ("centimetre", "cm"),
    ("centimetres", "cm"),
    ("centimeter", "cm"),
    ("centimeters", "cm"),
    ("metre", "m"),
    ("metres", "m"),
    ("meter", "m"),
    ("meters", "m"),
    ("kilometre", "km"),
    ("kilometres", "km"),
    ("kilometer", "km"),
    ("kilometers", "km"),
    ("millilitre", "ml"),
    ("millilitres", "ml"),
    ("milliliter", "ml"),
    ("milliliters", "ml"),
];

pub const DIGIT_UNIT_WORDS: &[&str] = &[
    "byte", "bytes", "bit", "bits", "pixel", "pixels", "degree", "degrees", "mile", "miles",
    "foot", "feet", "inch", "inches", "litre", "litres", "liter", "liters", "volt", "volts",
    "watt", "watts",
];

pub const TOP_LEVEL_DOMAINS: &[&str] = &[
    "com", "org", "net", "io", "dev", "ai", "app", "co", "uk", "ie", "eu", "edu", "gov", "de", "fr",
];

pub const FILE_EXTENSIONS: &[&str] = &[
    "md", "json", "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "swift", "py", "rb", "java", "kt",
    "cpp", "sql", "txt", "yml", "yaml", "html", "css", "scss", "sh", "toml", "csv", "xml", "svg",
    "png", "jpg", "pdf", "lock", "log",
];

pub const NOT_EMAIL_NAMES: &[&str] = &[
    "look",
    "looks",
    "looked",
    "looking",
    "go",
    "goes",
    "went",
    "available",
    "online",
    "live",
    "hosted",
    "out",
];

pub const DIACRITIC_FOLDING: &[(&str, &str)] = &[
    ("à", "a"),
    ("á", "a"),
    ("â", "a"),
    ("ã", "a"),
    ("ä", "a"),
    ("å", "a"),
    ("ā", "a"),
    ("ă", "a"),
    ("ą", "a"),
    ("ç", "c"),
    ("ć", "c"),
    ("č", "c"),
    ("ď", "d"),
    ("đ", "d"),
    ("è", "e"),
    ("é", "e"),
    ("ê", "e"),
    ("ë", "e"),
    ("ē", "e"),
    ("ė", "e"),
    ("ę", "e"),
    ("ě", "e"),
    ("ì", "i"),
    ("í", "i"),
    ("î", "i"),
    ("ï", "i"),
    ("ī", "i"),
    ("į", "i"),
    ("ł", "l"),
    ("ľ", "l"),
    ("ĺ", "l"),
    ("ñ", "n"),
    ("ń", "n"),
    ("ň", "n"),
    ("ò", "o"),
    ("ó", "o"),
    ("ô", "o"),
    ("õ", "o"),
    ("ö", "o"),
    ("ø", "o"),
    ("ō", "o"),
    ("ő", "o"),
    ("ŕ", "r"),
    ("ř", "r"),
    ("ś", "s"),
    ("š", "s"),
    ("ş", "s"),
    ("ť", "t"),
    ("ţ", "t"),
    ("ù", "u"),
    ("ú", "u"),
    ("û", "u"),
    ("ü", "u"),
    ("ū", "u"),
    ("ů", "u"),
    ("ű", "u"),
    ("ý", "y"),
    ("ÿ", "y"),
    ("ź", "z"),
    ("ż", "z"),
    ("ž", "z"),
];

pub const CASING_CUES: &[(&str, &str)] = &[
    ("camel case", "camel"),
    ("pascal case", "pascal"),
    ("snake case", "snake"),
    ("kebab case", "kebab"),
];

// Bark's own lists.

/// Given names that are also everyday words. Seeing the word in lowercase
/// elsewhere in a dictation is no evidence that its capitalised use is not the
/// name.
pub const NAME_WORDS: &[&str] = &[
    "will", "bill", "mark", "may", "grace", "hope", "faith", "joy", "rose", "jack", "frank", "pat",
    "bob", "sue", "dawn", "art", "rob", "drew", "chase", "ray", "rich", "summer", "iris", "ivy",
    "amber", "ruby", "pearl", "penny", "lily", "holly", "june", "april", "august", "gene", "grant",
    "lance", "miles", "pierce", "reed", "sandy", "victor", "wade", "carol", "cliff", "dale",
    "dean", "don", "earl", "glen", "hazel", "heather", "jade", "jay", "matt", "max", "nick",
    "norm", "olive", "page", "rod", "sage", "skip", "stone", "sterling", "win",
];

/// Words that open a continuation of a sentence far more often than they are
/// names. A capital on one in the middle of a sentence is a pause artefact.
pub const CONTINUATION_WORDS: &[&str] = &[
    "a", "an", "the", "to", "of", "for", "and", "but", "or", "with", "in", "on", "at", "that",
    "is", "are", "was", "were", "it", "we", "you", "they", "he", "she", "this", "these", "those",
    "from", "by", "as", "if", "so", "because", "than", "into", "about", "which", "who", "when",
    "while", "then", "also", "not", "just", "like", "there", "here", "what", "how", "why", "where",
];

/// Continuation words that almost never open a sentence. A full stop before
/// one of them in lowercase is a pause, whatever else the dictation shows.
pub const NEVER_OPENS_SENTENCE: &[&str] = &[
    "and", "or", "but", "nor", "of", "to", "for", "with", "in", "on", "at", "is", "are", "was",
    "were", "from", "by", "than", "into", "about", "which", "whom", "whose",
];

/// Words that an unfinished clause cannot end on: a fragment that ends on one
/// was abandoned.
pub fn incomplete_end() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        DETERMINERS
            .iter()
            .chain(SUBJECT_PRONOUNS)
            .chain(AUXILIARIES)
            .chain(PREPOSITIONS)
            .chain(CONJUNCTIONS)
            .copied()
            .filter(|word| !INCOMPLETE_END_EXCLUSIONS.contains(word))
            .collect()
    })
}

/// Function words. A capital on one after a comma is a pause artefact, and
/// they are not content when counting what cleanup removed.
pub fn function_words() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        DETERMINERS
            .iter()
            .chain(SUBJECT_PRONOUNS)
            .chain(AUXILIARIES)
            .chain(PREPOSITIONS)
            .chain(CONJUNCTIONS)
            .chain(FUNCTION_WORD_EXTRAS)
            .copied()
            .collect()
    })
}

pub fn is_function_word(word: &str) -> bool {
    function_words().contains(word)
}

/// Whether `list` contains `word`.
pub fn has(list: &[&str], word: &str) -> bool {
    list.contains(&word)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn words(list: &[&str]) -> Value {
        json!(list)
    }

    fn lists(list: &[&[&str]]) -> Value {
        json!(list)
    }

    fn pair_lists(list: &[(&str, &str)]) -> Value {
        Value::Array(list.iter().map(|(a, b)| json!([a, b])).collect())
    }

    fn pairs(list: &[(&str, &str)]) -> Value {
        Value::Object(
            list.iter()
                .map(|(a, b)| (a.to_string(), json!(b)))
                .collect(),
        )
    }

    /// Every list in `shared/cleanup-conformance/lexicon.json` is compiled in
    /// here with the same words in the same order.
    #[test]
    fn the_lists_match_the_shared_lexicon() {
        let shared: Value = serde_json::from_str(include_str!(
            "../../../shared/cleanup-conformance/lexicon.json"
        ))
        .unwrap();
        let shared = shared["lists"].as_object().unwrap();
        let compiled = [
            ("determiners", words(DETERMINERS)),
            ("subject_pronouns", words(SUBJECT_PRONOUNS)),
            ("auxiliaries", words(AUXILIARIES)),
            ("prepositions", words(PREPOSITIONS)),
            ("conjunctions", words(CONJUNCTIONS)),
            ("function_word_extras", words(FUNCTION_WORD_EXTRAS)),
            ("abbreviations", words(ABBREVIATIONS)),
            ("cannot_end_sentence", words(CANNOT_END_SENTENCE)),
            (
                "incomplete_end_exclusions",
                words(INCOMPLETE_END_EXCLUSIONS),
            ),
            ("fillers_universal", words(FILLERS_UNIVERSAL)),
            ("fillers_english", words(FILLERS_ENGLISH)),
            ("backchannels", words(BACKCHANNELS)),
            ("backchannel_pairs", pair_lists(BACKCHANNEL_PAIRS)),
            ("stutter_words", words(STUTTER_WORDS)),
            ("emphatic_phrases", words(EMPHATIC_PHRASES)),
            ("subordinators", words(SUBORDINATORS)),
            ("interjections", words(INTERJECTIONS)),
            (
                "comma_keeping_conjunctions",
                words(COMMA_KEEPING_CONJUNCTIONS),
            ),
            ("you_know_verb_cues", words(YOU_KNOW_VERB_CUES)),
            ("like_followers", words(LIKE_FOLLOWERS)),
            ("cues", lists(CUES)),
            ("clause_cues", lists(CLAUSE_CUES)),
            ("repair_prefixes", words(REPAIR_PREFIXES)),
            ("follows_repair", words(FOLLOWS_REPAIR)),
            ("not_names", words(NOT_NAMES)),
            ("weekdays", words(WEEKDAYS)),
            ("relative_days", words(RELATIVE_DAYS)),
            ("months", words(MONTHS)),
            ("negations", words(NEGATIONS)),
            ("counted_units", words(COUNTED_UNITS)),
            ("cardinals", words(CARDINALS)),
            ("scales", words(SCALES)),
            ("ordinals", words(ORDINALS)),
            ("counters", words(COUNTERS)),
            ("time_cues", words(TIME_CUES)),
            ("year_cues", words(YEAR_CUES)),
            ("range_joiners", words(RANGE_JOINERS)),
            ("weight_cues", words(WEIGHT_CUES)),
            ("currency_words", pairs(CURRENCY_WORDS)),
            ("minor_currency_words", pairs(MINOR_CURRENCY_WORDS)),
            ("abbreviated_units", pairs(ABBREVIATED_UNITS)),
            ("digit_unit_words", words(DIGIT_UNIT_WORDS)),
            ("top_level_domains", words(TOP_LEVEL_DOMAINS)),
            ("file_extensions", words(FILE_EXTENSIONS)),
            ("not_email_names", words(NOT_EMAIL_NAMES)),
            ("diacritic_folding", pairs(DIACRITIC_FOLDING)),
            ("casing_cues", pairs(CASING_CUES)),
        ];
        let mut names: Vec<&str> = compiled.iter().map(|(name, _)| *name).collect();
        let mut shared_names: Vec<&str> = shared.keys().map(String::as_str).collect();
        names.sort_unstable();
        shared_names.sort_unstable();
        assert_eq!(
            names, shared_names,
            "the lexicon has lists that the code does not, or the other way round"
        );
        for (name, list) in compiled {
            assert_eq!(
                list, shared[name],
                "the list {name} differs from lexicon.json"
            );
        }
    }
}
