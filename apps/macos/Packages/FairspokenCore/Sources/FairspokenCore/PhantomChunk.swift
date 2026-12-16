import Foundation

/// Text that a speech model made up from noise rather than heard, ported from the Rust app's
/// `is_phantom_phrase` (src-tauri/src/transcription.rs). The lists and thresholds are kept
/// identical to the Rust ones, so that both apps drop the same chunks.
public enum PhantomChunk {
    /// What speech models decode from a breath, a key click or room noise once the speaker has
    /// stopped: the closing lines of their training data (`PHANTOM_PHRASES`).
    public static let phantomPhrases: Set<String> = [
        "thank you",
        "thank you very much",
        "thank you so much",
        "thanks for watching",
        "thank you for watching",
        "bye",
        "bye bye",
        "you",
        "mm hmm",
        "mhm",
        "uh huh",
    ]
    /// Fillers that a chunk of background noise often decodes to (`FILLER_CHUNKS`). A chunk whose
    /// whole text is one of these says nothing, so it is dropped however much voiced sound it
    /// holds. "Yeah" is left out because people dictate it.
    public static let fillers: Set<String> = ["uh", "um", "er", "erm", "hmm"]
    /// Saying the shortest phantom phrase aloud takes about this much voiced audio. A chunk with
    /// less that still "says" one did not hear it (`PHANTOM_MIN_SPEECH_MS`).
    public static let minimumSpeechMs = 450
    /// The Rust app's voiced-window test: 30 ms windows with a peak of at least 0.020 or an RMS of
    /// at least 0.004 (`SPEECH_WINDOW_*`).
    static let windowMs = 30
    static let windowPeak: Float = 0.020
    static let windowRMS: Float = 0.004

    /// The words of `text`, lower case, with everything that isn't a letter or a digit as a
    /// separator, joined by single spaces ("Mm-hmm." is "mm hmm").
    static func spoken(_ text: String) -> String {
        text.lowercased().split(whereSeparator: { !($0.isLetter || $0.isNumber) }).joined(separator: " ")
    }

    /// True when `text`, ignoring punctuation, case and spacing, is a single filler.
    public static func isLoneFiller(_ text: String) -> Bool { fillers.contains(spoken(text)) }

    /// True when `text` is a chunk to drop: a lone filler, or a phantom phrase decoded from
    /// `audio` (the 16 kHz audio that was decoded) that holds too little voiced sound for anyone
    /// to have said it. The phrase alone is something people really dictate ("Thank you." closes
    /// many emails), and quiet audio alone is often real speech, so both must hold.
    public static func isPhantom(_ text: String, audio: ArraySlice<Float>) -> Bool {
        let words = spoken(text)
        if fillers.contains(words) { return true }
        return phantomPhrases.contains(words) && voicedMs(audio) < minimumSpeechMs
    }

    /// Milliseconds of `audio` (16 kHz) in 30 ms windows loud enough to be voiced.
    static func voicedMs(_ audio: ArraySlice<Float>) -> Int {
        let size = VoiceActivity.sampleRate * windowMs / 1000
        var active = 0
        var start = audio.startIndex
        while start < audio.endIndex {
            let end = min(start + size, audio.endIndex)
            var peak: Float = 0
            var sum: Float = 0
            for s in audio[start..<end] {
                peak = max(peak, abs(s))
                sum += s * s
            }
            let rms = (sum / Float(end - start)).squareRoot()
            if peak >= windowPeak || rms >= windowRMS { active += 1 }
            start = end
        }
        return active * windowMs
    }
}
