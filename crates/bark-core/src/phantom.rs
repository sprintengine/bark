//! Text that a speech model made up from noise rather than heard.
//!
//! Speech models decode a breath, a key click or room noise into a lone filler
//! or into a stock phrase from the end of their training data ("Thank you.",
//! "Thanks for watching!"). This module holds those lists and the text side of
//! the decision. The other side is how much voiced audio the chunk held, and
//! that stays with the engines, which own the audio: a caller measures it and
//! compares it with [`MIN_VOICED_MS`].
//!
//! A chunk whose whole text is a lone filler says nothing, so it is dropped
//! whatever its audio holds. A stock phrase is something people really
//! dictate ("Thank you." closes many emails), and quiet audio alone is often
//! real speech, so a stock phrase is dropped only when its audio holds too
//! little voiced sound for anyone to have said it.

/// The stock phrases that speech models decode from noise once the speaker has
/// stopped: the closing lines of their training data. The ensemble merge also
/// uses this list to refuse such a phrase from the second model.
pub const STOCK_PHRASES: &[&str] = &[
    "thank you",
    "thank you very much",
    "thank you so much",
    "thanks for watching",
    "thank you for watching",
    "please subscribe",
    "bye",
    "bye bye",
    "you",
    "mm hmm",
    "mhm",
    "uh huh",
];

/// Fillers that a chunk of background noise often decodes to. "Yeah" is left
/// out because people dictate it.
pub const LONE_FILLERS: &[&str] = &["uh", "um", "er", "erm", "hmm"];

/// Saying the shortest stock phrase aloud takes about this much voiced audio.
/// A chunk with less that still "says" one did not hear it.
pub const MIN_VOICED_MS: u32 = 450;

/// The words of `text` in lower case, with everything that is not a letter or
/// a digit treated as a separator, joined by single spaces. "Mm-hmm." becomes
/// "mm hmm".
pub fn spoken_words(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// True when `text`, ignoring punctuation, case and spacing, is a single
/// filler such as "Um.".
pub fn is_lone_filler(text: &str) -> bool {
    LONE_FILLERS.contains(&spoken_words(text).as_str())
}

/// True when the whole of `text`, ignoring punctuation, case and spacing, is
/// one of the stock phrases. "Thank you, Sam." is not.
pub fn is_stock_phrase(text: &str) -> bool {
    STOCK_PHRASES.contains(&spoken_words(text).as_str())
}

/// True when a chunk that decoded to `text` from audio that held `voiced_ms`
/// milliseconds of voiced sound should be dropped: a lone filler, or a stock
/// phrase with less voiced sound than [`MIN_VOICED_MS`].
pub fn is_phantom(text: &str, voiced_ms: u32) -> bool {
    is_lone_filler(text) || (is_stock_phrase(text) && voiced_ms < MIN_VOICED_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_words_ignore_punctuation_case_and_spacing() {
        assert_eq!(spoken_words("Mm-hmm."), "mm hmm");
        assert_eq!(
            spoken_words("  Thanks for   watching! "),
            "thanks for watching"
        );
        assert_eq!(spoken_words("\"Um,\""), "um");
        assert_eq!(spoken_words("..."), "");
    }

    #[test]
    fn a_lone_filler_is_dropped_whatever_the_audio_holds() {
        for filler in ["Uh.", "um", "Er...", "ERM!", "Hmm?", " uh ", "\"Um,\""] {
            assert!(is_lone_filler(filler), "{filler}");
            assert!(is_phantom(filler, 2_000), "{filler}");
        }
        for kept in [
            "Yeah.",
            "Um, okay.",
            "",
            "...",
            "Hum.",
            "Uhm, no",
            "Er, Tuesday",
            "Hmmm",
        ] {
            assert!(!is_lone_filler(kept), "{kept}");
            assert!(!is_phantom(kept, 0), "{kept}");
        }
    }

    #[test]
    fn a_stock_phrase_is_dropped_only_with_too_little_voiced_sound() {
        for phrase in [
            "Thank you.",
            "Thanks for watching!",
            "Bye-bye.",
            "Mm-hmm.",
            "you",
            "Uh huh.",
        ] {
            assert!(is_stock_phrase(phrase), "{phrase}");
            assert!(is_phantom(phrase, 0), "{phrase}");
            assert!(is_phantom(phrase, 300), "{phrase}");
            assert!(!is_phantom(phrase, 600), "{phrase}");
        }
        // Only a whole chunk that is the phrase counts.
        assert!(!is_stock_phrase("Thank you, Sam."));
        assert!(!is_phantom("Thank you, Sam.", 0));
        assert!(!is_phantom("Yeah.", 0));
    }
}
