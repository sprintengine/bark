import Foundation

extension CleanupTagger {
    /// Why `load` failed, in the words that bark-core used, for a log line.
    public static func message(for error: any Error) -> String {
        if case CleanupTaggerError.Unavailable(let message) = error { return message }
        return error.localizedDescription
    }
}
