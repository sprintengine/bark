import Foundation

/// The options of one transcription, as its request frames carry them (PROTOCOL.md, "The
/// request frame" and "Options"). Every field is optional: a later frame of a stream carries
/// only what changed, and the host keeps the earlier frames' values for the rest.
///
/// The person's own settings (dictionary, packs, corrections, snippets, cleanup switches and
/// the style that their rules give the destination) travel with every request. The settings
/// that belong to the server, such as the speech model, never do.
public struct TranscriptionRequest: Codable, Sendable, Equatable {
    public struct App: Codable, Sendable, Equatable {
        public var bundleId: String?
        public var name: String?
        public var category: String?
    }

    public struct Cleanup: Codable, Sendable, Equatable {
        public var fillers: Bool
        public var selfCorrections: Bool
        public var spokenCommands: Bool
    }

    public struct Correction: Codable, Sendable, Equatable {
        public var from: String
        public var to: String
        public var caseSensitive: Bool
        public var wholePhrase: Bool
        public var models: [String]
        public var enabled: Bool
    }

    public struct SnippetEntry: Codable, Sendable, Equatable {
        public var trigger: String
        public var expansion: String
        public var enabled: Bool
    }

    public var language: String?
    public var vocabularyHints: [String]?
    public var vocabulary: [String]?
    public var vocabularyPacks: [String]?
    public var corrections: [Correction]?
    public var snippets: [SnippetEntry]?
    public var style: String?
    public var cleanup: Cleanup?
    public var app: App?
    public var multiline: Bool?
    public var richText: Bool?
    public var textBefore: String?
    public var textAfter: String?
    public var liveId: String?

    public init() {}

    // MARK: Limits (PROTOCOL.md, "Options")

    public static let maxTerms = 1000
    public static let maxTermCharacters = 200
    public static let maxPacks = 64
    public static let maxCorrections = 2000
    public static let maxSnippets = 500
    public static let maxPhraseCharacters = 8000
    /// How much of the text either side of the cursor is sent. The host needs only the edge, so
    /// far less than the protocol's 8,000 characters.
    public static let cursorContextCharacters = 400

    // MARK: Building

    /// The first frame of a dictation: the person's settings, the destination as far as it is
    /// known, the style that the rules give it, and the id of its live text (a stream only).
    public static func dictation(settings s: AppSettings, resolution: StyleResolution, destination: DictationDestination?,
                                 liveID: String? = nil) -> TranscriptionRequest {
        var r = TranscriptionRequest.destination(resolution: resolution, destination: destination, settings: s)
        r.language = s.language
        let terms = Self.terms(s.vocabularyHints)
        r.vocabularyHints = terms
        r.vocabulary = terms
        r.vocabularyPacks = Array(s.enabledPacks.prefix(maxPacks))
        r.corrections = s.postProcess ? Array(s.transcriptCorrections.prefix(maxCorrections).compactMap(Correction.init)) : []
        r.snippets = s.postProcess ? Array(s.snippets.prefix(maxSnippets).compactMap(SnippetEntry.init)) : []
        r.liveId = liveID
        return r
    }

    /// A later frame: where the text goes and the style that it gets, as they stand now. The
    /// destination is read while the person speaks, and the style may be changed on the pill.
    public static func destination(resolution: StyleResolution, destination: DictationDestination?, settings s: AppSettings,
                                   context: CursorContext? = nil) -> TranscriptionRequest {
        var r = TranscriptionRequest()
        r.style = resolution.style.rawValue
        let c = s.cleanupSettings
        r.cleanup = Cleanup(fillers: c.removeFillers, selfCorrections: c.fixSelfCorrections, spokenCommands: c.spokenCommands)
        if let destination {
            let category: AppCategory = destination.isTerminal ? .terminal : .of(bundleID: destination.bundleID)
            r.app = App(bundleId: destination.bundleID, name: destination.appName, category: category.rawValue)
        }
        r.multiline = resolution.allowsMultiline
        r.richText = resolution.allowsRichText
        r.textBefore = context?.textBefore
        r.textAfter = context?.textAfter
        return r
    }

    /// The same request without its live text id, for a complete recording sent again.
    public var withoutLiveID: TranscriptionRequest {
        var r = self
        r.liveId = nil
        return r
    }

    /// This request's fields over `base`'s: what a host makes of `base` followed by this frame.
    public func merged(over base: TranscriptionRequest) -> TranscriptionRequest {
        var r = base
        r.language = language ?? r.language
        r.vocabularyHints = vocabularyHints ?? r.vocabularyHints
        r.vocabulary = vocabulary ?? r.vocabulary
        r.vocabularyPacks = vocabularyPacks ?? r.vocabularyPacks
        r.corrections = corrections ?? r.corrections
        r.snippets = snippets ?? r.snippets
        r.style = style ?? r.style
        r.cleanup = cleanup ?? r.cleanup
        r.app = app ?? r.app
        r.multiline = multiline ?? r.multiline
        r.richText = richText ?? r.richText
        r.textBefore = textBefore ?? r.textBefore
        r.textAfter = textAfter ?? r.textAfter
        r.liveId = liveId ?? r.liveId
        return r
    }

    /// The request frame: `u32 LE 0 | u32 LE byte_count | UTF-8 JSON`.
    public func frame() -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let json = (try? encoder.encode(self)) ?? Data("{}".utf8)
        var data = Data(capacity: 8 + json.count)
        withUnsafeBytes(of: UInt32(0).littleEndian) { data.append(contentsOf: $0) }
        withUnsafeBytes(of: UInt32(json.count).littleEndian) { data.append(contentsOf: $0) }
        data.append(json)
        return data
    }

    /// The dictionary's terms within the protocol's limits: a term longer than a host takes is
    /// left out rather than failing the dictation.
    static func terms(_ list: [String]) -> [String] {
        Array(list.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && $0.unicodeScalars.count <= maxTermCharacters }
            .prefix(maxTerms))
    }

    /// A new random live text id: 32 letters and digits.
    public static func newLiveID() -> String {
        let alphabet = Array("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789")
        var generator = SystemRandomNumberGenerator()
        return String((0..<32).map { _ in alphabet[Int.random(in: 0..<alphabet.count, using: &generator)] })
    }
}

extension TranscriptionRequest.Correction {
    /// Nil for a correction whose text is over the protocol's limit.
    init?(_ c: TranscriptCorrection) {
        guard c.from.unicodeScalars.count <= TranscriptionRequest.maxPhraseCharacters,
              c.to.unicodeScalars.count <= TranscriptionRequest.maxPhraseCharacters else { return nil }
        self.init(from: c.from, to: c.to, caseSensitive: c.caseSensitive, wholePhrase: c.wholePhrase, models: c.models, enabled: c.enabled)
    }
}

extension TranscriptionRequest.SnippetEntry {
    init?(_ s: Snippet) {
        guard s.trigger.unicodeScalars.count <= TranscriptionRequest.maxPhraseCharacters,
              s.expansion.unicodeScalars.count <= TranscriptionRequest.maxPhraseCharacters else { return nil }
        self.init(trigger: s.trigger, expansion: s.expansion, enabled: s.enabled)
    }
}

/// The text either side of the cursor in the field that a dictation goes into, so that the host
/// can fit the text's edges to it. A selection is replaced by the dictation, so it belongs to
/// neither side.
public struct CursorContext: Sendable, Equatable {
    public var textBefore: String
    public var textAfter: String

    public init(textBefore: String, textAfter: String) {
        self.textBefore = textBefore
        self.textAfter = textAfter
    }

    /// From a field's value and its selection, in UTF-16 units as Accessibility reports them.
    /// Nil when the selection lies outside the value.
    public init?(value: String, selectionStart: Int, selectionLength: Int,
                 limit: Int = TranscriptionRequest.cursorContextCharacters) {
        let utf16 = value.utf16
        guard selectionStart >= 0, selectionLength >= 0, selectionStart + selectionLength <= utf16.count else { return nil }
        let start = utf16.index(utf16.startIndex, offsetBy: selectionStart)
        let end = utf16.index(start, offsetBy: selectionLength)
        guard let before = String(utf16[..<start]), let after = String(utf16[end...]) else { return nil }
        textBefore = String(before.suffix(limit))
        textAfter = String(after.prefix(limit))
    }
}
