import Foundation

/// Where a dictation's audio may go (PROTOCOL.md, "App servers"). This Mac's own server is the
/// default. A host on the network is used only when the person chose it in Settings. When a
/// chosen host fails, the recording may go to this Mac's own server instead, because the audio
/// then stays on this Mac. It never goes the other way: a dictation on this Mac never moves to
/// another machine.
public enum ServerRouting {
    /// The server that the person chose. Throws when the chosen host's address is not valid, or
    /// when this Mac's server is chosen and isn't running.
    public static func chosen(settings s: AppSettings, remoteToken: String, thisMac: TranscriptionServer?) throws -> TranscriptionServer {
        if s.transcriptionLocation == .remoteHost {
            let base = try RemoteURLPolicy.validateBaseURL(s.remoteUrl)
            return TranscriptionServer(baseURL: base, token: remoteToken, placement: .remoteHost)
        }
        guard let thisMac else { throw RemoteTranscriptionError.serverNotRunning("This Mac's transcription server isn't running") }
        return thisMac
    }

    /// Where a dictation that `chosen` failed may be sent instead: this Mac's own server when
    /// `chosen` is another machine, and nowhere when it is this Mac's. Never another machine.
    public static func fallback(for chosen: TranscriptionServer, thisMac: TranscriptionServer?) -> TranscriptionServer? {
        guard !chosen.isThisMac, let thisMac, thisMac.isThisMac else { return nil }
        return thisMac
    }
}
