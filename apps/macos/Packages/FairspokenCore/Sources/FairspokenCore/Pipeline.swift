// The text pipeline is bark-core, the Rust library that the desktop app and the transcription
// host use too. Re-exporting its Swift package keeps one import for the app's files.
@_exported import BarkCore

/// What post-processing hands the delivery step.
public struct PostProcessResult: Equatable, Sendable {
    /// The cleaned words, before a style's layout: what the dictation view diffs against
    /// `rawText`. Line breaks that the speaker asked for ("new line") are kept.
    public var text: String
    /// What is pasted as plain text: `text` laid out by the style (greeting lines, lists).
    public var plainText: String
    /// The same layout as minimal HTML, for apps that take rich text (email, notes, documents).
    public var html: String?
    public var edits: [CleanupEdit]
    public var style: DictationStyle.ID?
    public var styleReason: String?

    public init(text: String, plainText: String, html: String? = nil, edits: [CleanupEdit] = [],
                style: DictationStyle.ID? = nil, styleReason: String? = nil) {
        self.text = text
        self.plainText = plainText
        self.html = html
        self.edits = edits
        self.style = style
        self.styleReason = styleReason
    }
}

/// Post-processing for one dictation, in bark-core (`pipeline::process`): the user's
/// dictionary, the cleanup that the style asks for within the user's switches, the user's
/// corrections and snippets, then the style's layout. It is pure and synchronous, and a typical
/// dictation takes well under two milliseconds.
public enum DictationPipeline {
    public static func process(_ raw: String, context: PostProcessContext) -> PostProcessResult {
        let input = PipelineInput(
            language: context.language, style: context.style, cleanup: context.cleanup,
            vocabulary: context.vocabulary, keptTerms: context.keptTerms,
            corrections: context.corrections.map {
                PipelineCorrection(enabled: $0.enabled, from: $0.from, to: $0.to, caseSensitive: $0.caseSensitive,
                                   wholePhrase: $0.wholePhrase, models: $0.models)
            },
            snippets: context.snippets.map { PipelineSnippet(enabled: $0.enabled, trigger: $0.trigger, expansion: $0.expansion) },
            speechModel: context.speechModel, allowsMultiline: context.allowsMultiline, allowsRichText: context.allowsRichText)
        let output = processDictation(raw: raw, input: input)
        return PostProcessResult(text: output.text, plainText: output.plainText, html: output.html, edits: output.edits,
                                 style: context.style, styleReason: context.styleReason)
    }
}
