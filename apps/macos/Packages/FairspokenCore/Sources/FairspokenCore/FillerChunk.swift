import Foundation

/// A decoded chunk that is nothing but a hesitation. Background noise that reaches the speech
/// model, such as the tail of a recording or a pause between sentences, often comes back as a
/// lone "Uh." or "Um.", which nobody means to dictate. The Rust app drops the same chunks.
public enum FillerChunk {
    /// The hesitations dropped when they are a chunk's whole text. "Yeah" is not one of them:
    /// people dictate it as an answer.
    public static let fillers: Set<String> = ["uh", "um", "er", "erm", "hmm"]

    /// True when `text`, ignoring punctuation, case and spacing, is a single filler.
    public static func isLoneFiller(_ text: String) -> Bool {
        let words = text.lowercased()
            .split(whereSeparator: { !($0.isLetter || $0.isNumber) })
        return words.count == 1 && fillers.contains(String(words[0]))
    }
}
