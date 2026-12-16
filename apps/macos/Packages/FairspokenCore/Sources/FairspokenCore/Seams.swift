import Foundation

/// One dictation's transcription on a server: the audio streamed while the person speaks, the
/// request frames that say what is learned meanwhile, and the answer at release.
public protocol TranscriptionSession: AnyObject, Sendable {
    /// Called from the audio thread with 16 kHz mono samples; must not block.
    func append(_ samples16k: [Float])
    /// Sends a request frame whose fields replace the earlier ones (a later frame of a stream).
    func update(_ request: TranscriptionRequest)
    /// Ends the upload (after `final`, when given) and waits for the answer.
    func finish(final: TranscriptionRequest?) async throws -> TranscriptionOutput
    func cancel()
}

/// What bark-core's pipeline needs to style a dictation's words. The host builds the same from
/// a request; the app builds it to restyle a saved dictation, which is a text edit rather than a
/// transcription, and for the previews in Settings.
public struct PostProcessContext: Sendable {
    public var appBundleID: String?
    public var vocabulary: [String]
    /// Terms that keep their capitals where the text writes them but that the dictionary stage
    /// does not write in: the speech model's hints and the vocabulary pack terms.
    public var keptTerms: [String] = []
    /// The user's corrections, manual and learned.
    public var corrections: [TranscriptCorrection]
    /// The user's snippets: spoken triggers that expand into longer text.
    public var snippets: [Snippet]
    /// The dictation language. The English cleanup rules run only for English.
    public var language: String
    /// `AppSettings.speechModelID` of the model that heard it, for scoped corrections.
    public var speechModel: String
    /// The style chosen for this dictation (`StyleRules.resolve`), and why.
    public var style: DictationStyle.ID
    public var styleReason: String?
    /// The user's cleanup switches.
    public var cleanup: CleanupSettings
    /// The destination takes more than one line (not a single-line field or a terminal).
    public var allowsMultiline: Bool
    /// The destination may be given rich text alongside plain.
    public var allowsRichText: Bool

    public init(appBundleID: String?, vocabulary: [String], corrections: [TranscriptCorrection] = [], snippets: [Snippet] = [],
                language: String = "en", speechModel: String = "", style: DictationStyle.ID = .clean, styleReason: String? = nil,
                cleanup: CleanupSettings = .all, allowsMultiline: Bool = true, allowsRichText: Bool = true) {
        self.appBundleID = appBundleID
        self.vocabulary = vocabulary
        self.corrections = corrections
        self.snippets = snippets
        self.language = language
        self.speechModel = speechModel
        self.style = style
        self.styleReason = styleReason
        self.cleanup = cleanup
        self.allowsMultiline = allowsMultiline
        self.allowsRichText = allowsRichText
    }

    /// The context for a dictation going where `resolution` says, with the user's settings.
    public init(settings s: AppSettings, appBundleID: String?, resolution: StyleResolution) {
        self.init(appBundleID: appBundleID, vocabulary: s.vocabularyHints,
                  corrections: s.postProcess ? s.transcriptCorrections : [], snippets: s.postProcess ? s.snippets : [],
                  language: s.language, speechModel: s.speechModelID,
                  style: resolution.style, styleReason: resolution.reason, cleanup: s.cleanupSettings,
                  allowsMultiline: resolution.allowsMultiline, allowsRichText: resolution.allowsRichText)
    }
}
