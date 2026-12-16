import Foundation

// Protocol seams. The app, the future in-app host and tests depend on these, never on
// FluidAudio or URLSession types directly (plan §2.4). Phase 1/2 features plug in here.

public struct TranscriptionOutput: Sendable, Equatable {
    public var text: String
    /// Time the speech model itself spent (ms); for remote hosts the round trip.
    public var modelMs: Int
    public var model: String
    public var backend: String
    public var placement: ComputePlacement

    public init(text: String, modelMs: Int, model: String, backend: String = RemoteProtocol.backendID, placement: ComputePlacement) {
        self.text = text
        self.modelMs = modelMs
        self.model = model
        self.backend = backend
        self.placement = placement
    }
}

public struct TranscriptionRequestOptions: Sendable, Equatable {
    public var language: String
    public var vocabularyHints: [String]
    public init(language: String = "en", vocabularyHints: [String] = []) {
        self.language = language
        self.vocabularyHints = vocabularyHints
    }
}

/// A local speech engine that transcribes whole 16 kHz mono recordings.
public protocol SpeechEngine: Sendable {
    func transcribe(_ samples16k: [Float], options: TranscriptionRequestOptions) async throws -> TranscriptionOutput
}

/// One dictation's worth of transcription. Local sessions buffer and transcribe on
/// `finish`; remote sessions stream frames to the host while the user speaks.
/// `LiveTranscriptionSession` also shows the words while the user speaks.
public protocol TranscriptionSession: AnyObject, Sendable {
    /// Called from the audio thread with 16 kHz mono samples; must not block.
    func append(_ samples16k: [Float])
    func finish(allSamples: [Float]) async throws -> TranscriptionOutput
    func cancel()
}

/// Phase 1 seam: deterministic tidy, corrections/snippets and LLM polish run here.
public protocol TranscriptPostProcessor: Sendable {
    func process(_ text: String, context: PostProcessContext) async -> String
}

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

/// The plain path that the self-test uses: the user's dictionary, corrections and snippets with
/// no cleanup or layout (the verbatim style). Dictations go through `DictationPipeline` with
/// their own style.
public struct BasicPostProcessor: TranscriptPostProcessor {
    public init() {}
    public func process(_ text: String, context: PostProcessContext) async -> String {
        var verbatim = context
        verbatim.style = .verbatim
        return DictationPipeline.process(text, context: verbatim).plainText
    }
}

/// Phase 2 seam: the in-app host ("Serve this Mac"). Its event stream feeds the same
/// `HostLiveState` the Server view uses for remote hosts.
public protocol HostServing: AnyObject, Sendable {
    var isRunning: Bool { get }
    func start(port: Int, token: String) async throws
    func stop() async
    func events() -> AsyncStream<HostEvent>
}

/// Deterministic engine for tests and screenshots (plan's `StubEngine`).
public struct StubSpeechEngine: SpeechEngine {
    public var text: String
    public init(text: String = "The quick brown fox jumps over the lazy dog.") { self.text = text }
    public func transcribe(_ samples16k: [Float], options: TranscriptionRequestOptions) async throws -> TranscriptionOutput {
        TranscriptionOutput(text: text, modelMs: samples16k.count / 1600, model: "stub", placement: .cpu)
    }
}
