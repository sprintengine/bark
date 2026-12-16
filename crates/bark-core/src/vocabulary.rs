//! The user's dictionary terms around the polish model: which terms something
//! in a transcript plausibly refers to, and which term in a model's output
//! nothing in the transcript sounded like.
//!
//! A small model treats every term that it is shown as a candidate word, so
//! terms that nobody said are never shown to it, and a term that shows up in
//! its output without having been spoken rejects the pass.

fn normalized_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

fn normalize_term(term: &str) -> String {
    term.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn levenshtein_within(a: &[char], b: &[char], budget: usize) -> bool {
    if a.len().abs_diff(b.len()) > budget {
        return false;
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            current.push(
                (previous[j + 1] + 1)
                    .min(current[j] + 1)
                    .min(previous[j] + cost),
            );
        }
        previous = current;
    }
    previous[b.len()] <= budget
}

/// Whether one to three consecutive words of `words` spell `term` within
/// `budget` edits ("rail way" and "railway" both reach "Railway").
fn sounds_like(words: &[String], term: &str, budget: usize) -> bool {
    let term: Vec<char> = term.chars().collect();
    if term.is_empty() {
        return false;
    }
    for start in 0..words.len() {
        let mut joined = String::new();
        for word in words.iter().skip(start).take(3) {
            joined.push_str(word);
            if joined.chars().count() > term.len() + budget {
                break;
            }
            let candidate: Vec<char> = joined.chars().collect();
            if levenshtein_within(&candidate, &term, budget) {
                return true;
            }
        }
    }
    false
}

/// Whether `word` (lowercase, alphanumeric) is a plausible rendering of
/// something in `spoken_words` — the same word, a respelling of it, or a run
/// of words joined up ("rocket deck" for "rocketdeck").
pub fn was_spoken(spoken_words: &[String], word: &str) -> bool {
    sounds_like(spoken_words, word, mishearing_budget(word))
}

/// Short terms must be spoken exactly; longer ones may be misheard by about
/// one letter in five.
fn mishearing_budget(term: &str) -> usize {
    let len = term.chars().count();
    if len <= 4 {
        0
    } else {
        (len / 5).max(1)
    }
}

/// Whether `intended` could be what the speaker said when the model wrote
/// `heard` ("cloud" for "Claude", "rocket deck" for "RocketDeck"). Spacing,
/// case and punctuation are ignored, and the user's fix gets one letter more
/// leeway than `mishearing_budget`, because a person confirmed it.
pub fn misheard_as(heard: &str, intended: &str) -> bool {
    let heard: Vec<char> = normalize_term(heard).chars().collect();
    let intended_key = normalize_term(intended);
    let intended: Vec<char> = intended_key.chars().collect();
    if heard.is_empty() || intended.is_empty() {
        return false;
    }
    levenshtein_within(&heard, &intended, mishearing_budget(&intended_key) + 1)
}

/// The dictionary terms that something in `raw` plausibly refers to. A small
/// model treats every term it is shown as a candidate word, so terms nobody
/// said are never shown to it.
pub fn relevant_vocabulary(raw: &str, vocabulary: &[String]) -> Vec<String> {
    let words = normalized_words(raw);
    vocabulary
        .iter()
        .filter(|term| {
            let key = normalize_term(term);
            sounds_like(&words, &key, mishearing_budget(&key))
        })
        .cloned()
        .collect()
}

/// A dictionary term that appears in `edited` although nothing in `raw`
/// sounded like it — the model made it up.
pub fn ungrounded_vocabulary<'a>(
    raw: &str,
    edited: &str,
    vocabulary: &'a [String],
) -> Option<&'a str> {
    let raw_words = normalized_words(raw);
    let edited_words = normalized_words(edited);
    vocabulary.iter().map(String::as_str).find(|term| {
        let key = normalize_term(term);
        sounds_like(&edited_words, &key, 0)
            && !sounds_like(&raw_words, &key, mishearing_budget(&key))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocabulary() -> Vec<String> {
        ["Hypercube", "RocketDeck", "Railway", "Claude", "AI", "MCP"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    #[test]
    fn only_spoken_vocabulary_is_relevant() {
        let vocabulary = vocabulary();
        assert_eq!(
            relevant_vocabulary(
                "i deployed the hyper cube backend to rail way with claud",
                &vocabulary
            ),
            vec!["Hypercube", "Railway", "Claude"]
        );
        assert!(relevant_vocabulary("So we don't need to worry about the", &vocabulary).is_empty());
        // Short terms need an exact hit: "a" and "air" are not "AI".
        assert!(relevant_vocabulary("a breath of fresh air", &vocabulary).is_empty());
        assert_eq!(
            relevant_vocabulary("the ai agrees", &vocabulary),
            vec!["AI"]
        );
    }

    #[test]
    fn invented_vocabulary_is_caught() {
        let vocabulary = vocabulary();
        assert_eq!(
            ungrounded_vocabulary(
                "So we don't need to worry about the",
                "So we don't need to worry about the rocket deck.",
                &vocabulary
            ),
            Some("RocketDeck")
        );
        assert_eq!(
            ungrounded_vocabulary(
                "we moved it to rail way last week",
                "We moved it to Railway last week.",
                &vocabulary
            ),
            None
        );
    }

    #[test]
    fn misheard_as_accepts_close_respellings_only() {
        assert!(misheard_as("cloud code", "Claude Code"));
        assert!(misheard_as("rocket deck", "RocketDeck"));
        assert!(misheard_as("jon", "John"));
        assert!(misheard_as("siobhan", "Siobhán"));
        assert!(!misheard_as("board", "committee"));
        assert!(!misheard_as("dog", "cat"));
        assert!(!misheard_as("", "anything"));
    }
}
