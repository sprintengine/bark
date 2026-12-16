import Foundation

/// Text that a speech model made up from noise rather than heard. The phrase lists and the text
/// matching are bark-core's (`phantom`), shared with the Rust app. Measuring how much voiced
/// sound the audio held stays here, with the audio.
public enum PhantomChunk {
    /// The Rust app's voiced-window test: 30 ms windows with a peak of at least 0.020 or an RMS of
    /// at least 0.004 (`SPEECH_WINDOW_*`).
    static let windowMs = 30
    static let windowPeak: Float = 0.020
    static let windowRMS: Float = 0.004

    /// True when `text`, ignoring punctuation, case and spacing, is a single filler.
    public static func isLoneFiller(_ text: String) -> Bool { phantomIsLoneFiller(text: text) }

    /// True when `text` is a chunk to drop: a lone filler, or a stock phrase decoded from
    /// `audio` (the 16 kHz audio that was decoded) that holds too little voiced sound for anyone
    /// to have said it. The phrase alone is something people really dictate ("Thank you." closes
    /// many emails), and quiet audio alone is often real speech, so both must hold.
    public static func isPhantom(_ text: String, audio: ArraySlice<Float>) -> Bool {
        if phantomIsLoneFiller(text: text) { return true }
        return phantomIsStockPhrase(text: text) && voicedMs(audio) < Int(phantomMinVoicedMs())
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
