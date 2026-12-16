//! A small stand-in for a part-of-speech tagger, for the one rule that needs
//! word classes: a noun-phrase correction ("the blue folder, sorry, the red
//! folder"). The Swift app used the system tagger here. This library runs on
//! every platform, so it uses word lists and endings instead, and it errs on
//! the side of keeping words: anything that looks like a verb or an adverb
//! ends the noun phrase, and the correction is not made.

use crate::lexicon::has;

/// Common verbs, in the forms that follow a determiner in a clause that is
/// not a noun phrase ("the plan is", "my code works").
const VERBS: &[&str] = &[
    "is", "are", "was", "were", "be", "been", "has", "have", "had", "do", "does", "did", "go",
    "goes", "went", "gone", "get", "gets", "got", "make", "makes", "made", "take", "takes", "took",
    "come", "comes", "came", "see", "sees", "saw", "know", "knows", "knew", "think", "thinks",
    "thought", "say", "says", "said", "want", "wants", "need", "needs", "work", "works", "worked",
    "look", "looks", "looked", "seem", "seems", "seemed", "feel", "feels", "felt", "keep", "keeps",
    "kept", "give", "gives", "gave", "find", "finds", "found", "tell", "tells", "told", "call",
    "calls", "called", "try", "tries", "tried", "use", "uses", "used", "run", "runs", "ran",
    "start", "starts", "started", "stop", "stops", "stopped", "send", "sends", "sent", "put",
    "puts", "let", "lets", "help", "helps", "helped", "show", "shows", "showed", "break", "breaks",
    "broke", "fail", "fails", "failed", "open", "opens", "opened", "close", "closes", "closed",
    "should", "would", "could", "will", "can", "may", "might", "must", "shall",
];

/// Whether `word` (lowercase) may stand in a noun phrase after a determiner:
/// an adjective or a noun, as far as the lists can tell. Verbs, adverbs in
/// "-ly", numbers written in digits and words with no letters may not.
pub(crate) fn can_be_in_noun_phrase(word: &str) -> bool {
    if !word.chars().any(char::is_alphabetic) || word.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    if has(VERBS, word) {
        return false;
    }
    let letters = word.chars().count();
    !(letters > 4
        && word.ends_with("ly")
        && !matches!(
            word,
            "family"
                | "supply"
                | "reply"
                | "assembly"
                | "rally"
                | "belly"
                | "jelly"
                | "holly"
                | "italy"
        ))
}
