import FairspokenCore
import Foundation

/// A problem with a request that the host answers with `status` and `message`. No message
/// quotes the request, because the request holds what the person said and typed.
public struct RequestProblem: Error, Equatable, Sendable {
    public var status: Int
    public var message: String

    public init(_ status: Int, _ message: String) {
        self.status = status
        self.message = message
    }

    static func badRequest(_ message: String) -> RequestProblem { RequestProblem(400, message) }
    static func tooLarge(_ message: String) -> RequestProblem { RequestProblem(413, message) }
}

/// One of the person's corrections, as a request frame carries it.
public struct RequestCorrection: Sendable, Equatable {
    public var from: String
    public var to: String
    public var caseSensitive = false
    public var wholePhrase = false
    /// The speech models that it applies to; empty means every model.
    public var models: [String] = []
    public var enabled = true

    public init(from: String, to: String, caseSensitive: Bool = false, wholePhrase: Bool = false, models: [String] = [],
                enabled: Bool = true) {
        self.from = from
        self.to = to
        self.caseSensitive = caseSensitive
        self.wholePhrase = wholePhrase
        self.models = models
        self.enabled = enabled
    }
}

/// One of the person's snippets: a spoken trigger and the text that it expands into.
public struct RequestSnippet: Sendable, Equatable {
    public var trigger: String
    public var expansion: String
    public var enabled = true

    public init(trigger: String, expansion: String, enabled: Bool = true) {
        self.trigger = trigger
        self.expansion = expansion
        self.enabled = enabled
    }
}

/// The options of a transcription (PROTOCOL.md, "Options"). Every field has the documented
/// default, so a body without a request frame is transcribed with `TranscriptionOptions()`.
public struct TranscriptionOptions: Sendable, Equatable {
    public var language = "auto"
    public var vocabularyHints: [String] = []
    public var vocabulary: [String] = []
    public var vocabularyPacks: [String] = []
    public var corrections: [RequestCorrection] = []
    public var snippets: [RequestSnippet] = []
    public var style: DictationStyle.ID = .clean
    public var cleanup: CleanupSettings = .all
    public var appBundleID: String?
    public var appName: String?
    /// The category that the client named. The host works it out from the bundle id when the
    /// client leaves it out.
    public var appCategory: AppCategory?
    public var format: String?
    public var multiline = true
    public var richText = false
    public var polish = false
    public var tone = "default"
    public var textBefore: String?
    public var textAfter: String?
    public var superMode = false
    public var liveID: String?

    public init() {}

    // MARK: Limits

    public static let maxFrameBytes = 512 * 1024
    public static let maxTerms = 1000
    public static let maxTermCharacters = 200
    public static let maxPacks = 64
    public static let maxCorrections = 2000
    public static let maxSnippets = 500
    public static let maxPhraseCharacters = 8000
    public static let maxCursorTextCharacters = 8000
    public static let maxLanguageCharacters = 35
    public static let liveIDLength = 16...64

    public static let styles = DictationStyle.ID.allCases.map(\.rawValue)
    public static let formats = ["email", "chat", "document", "notes", "code", "plain"]
    public static let tones = ["default", "casual", "formal"]
    public static let categories = AppCategory.allCases.map(\.rawValue)

    /// The fields that only the first request frame of a stream may set, because the speech
    /// model is already running when a later one arrives.
    static let firstFrameOnly: Set<String> = ["language", "vocabularyHints", "superMode", "liveId"]

    /// What the speech model hears in: the language and the words that it is primed with.
    public var speechHints: SpeechHints { SpeechHints(language: language, vocabulary: vocabularyHints) }

    /// The category of the destination: the client's, else the one that its bundle id belongs to.
    public var category: AppCategory { appCategory ?? AppCategory.of(bundleID: appBundleID) }

    /// The text around the cursor was given, even as an empty string, so the host fits the
    /// edges to it.
    public var fitsEdges: Bool { textBefore != nil || textAfter != nil }

    /// The terms whose capitals the cleanup keeps but that the dictionary stage does not write
    /// in: the speech model's hints, then the terms of the vocabulary packs that the person
    /// turned on and that this host knows. Pack ids that it does not know are ignored.
    public var keptTerms: [String] {
        vocabularyHints + VocabularyPacks.all.filter { vocabularyPacks.contains($0.id) }.flatMap(\.terms)
    }

    public static func isValidLiveID(_ id: String) -> Bool {
        liveIDLength.contains(id.utf8.count) && id.utf8.allSatisfy { byte in
            switch byte {
            case UInt8(ascii: "A")...UInt8(ascii: "Z"), UInt8(ascii: "a")...UInt8(ascii: "z"),
                 UInt8(ascii: "0")...UInt8(ascii: "9"), UInt8(ascii: "-"), UInt8(ascii: "_"): true
            default: false
            }
        }
    }

    // MARK: Parsing

    /// The JSON object of one request frame. Anything but an object answers 400.
    static func object(_ bytes: [UInt8]) throws(RequestProblem) -> [String: Any] {
        guard let object = try? JSONSerialization.jsonObject(with: Data(bytes)) as? [String: Any] else {
            throw .badRequest("The request frame is not a JSON object")
        }
        return object
    }

    /// The options in one JSON object, checked against the documented types and limits.
    /// Unknown fields are ignored, and `null` reads as a field left out.
    public static func parse(_ object: [String: Any]) throws(RequestProblem) -> TranscriptionOptions {
        var o = TranscriptionOptions()
        let reader = FieldReader(object: object)
        if let v = try reader.string("language") {
            guard v.unicodeScalars.count <= maxLanguageCharacters else { throw .badRequest("language is not a language tag") }
            let trimmed = v.trimmingCharacters(in: .whitespaces)
            o.language = trimmed.isEmpty ? "auto" : trimmed
        }
        if let v = try reader.terms("vocabularyHints") { o.vocabularyHints = v }
        if let v = try reader.terms("vocabulary") { o.vocabulary = v }
        if let v = try reader.strings("vocabularyPacks") {
            guard v.count <= maxPacks else { throw .tooLarge("vocabularyPacks has more than \(maxPacks) ids") }
            o.vocabularyPacks = v
        }
        if let list = try reader.objects("corrections") {
            guard list.count <= maxCorrections else { throw .tooLarge("corrections has more than \(maxCorrections) entries") }
            o.corrections = try list.map { item throws(RequestProblem) in
                let r = FieldReader(object: item, prefix: "corrections[].")
                let from = try r.phrase("from", required: true) ?? ""
                let to = try r.phrase("to", required: true) ?? ""
                return RequestCorrection(from: from, to: to, caseSensitive: try r.bool("caseSensitive") ?? false,
                                         wholePhrase: try r.bool("wholePhrase") ?? false, models: try r.strings("models") ?? [],
                                         enabled: try r.bool("enabled") ?? true)
            }
        }
        if let list = try reader.objects("snippets") {
            guard list.count <= maxSnippets else { throw .tooLarge("snippets has more than \(maxSnippets) entries") }
            o.snippets = try list.map { item throws(RequestProblem) in
                let r = FieldReader(object: item, prefix: "snippets[].")
                return RequestSnippet(trigger: try r.phrase("trigger", required: true) ?? "",
                                      expansion: try r.phrase("expansion", required: true) ?? "",
                                      enabled: try r.bool("enabled") ?? true)
            }
        }
        if let v = try reader.string("style") {
            guard let style = DictationStyle.ID(rawValue: v) else {
                throw .badRequest("style must be one of \(styles.joined(separator: ", "))")
            }
            o.style = style
        }
        if let cleanup = try reader.object("cleanup") {
            let r = FieldReader(object: cleanup, prefix: "cleanup.")
            o.cleanup = CleanupSettings(removeFillers: try r.bool("fillers") ?? true,
                                        fixSelfCorrections: try r.bool("selfCorrections") ?? true,
                                        spokenCommands: try r.bool("spokenCommands") ?? true)
        }
        if let app = try reader.object("app") {
            let r = FieldReader(object: app, prefix: "app.")
            o.appBundleID = try r.string("bundleId")
            o.appName = try r.string("name")
            if let v = try r.string("category") {
                guard let category = AppCategory(rawValue: v) else {
                    throw .badRequest("app.category must be one of \(categories.joined(separator: ", "))")
                }
                o.appCategory = category
            }
        }
        if let v = try reader.string("format") {
            guard formats.contains(v) else { throw .badRequest("format must be one of \(formats.joined(separator: ", "))") }
            o.format = v
        }
        if let v = try reader.bool("multiline") { o.multiline = v }
        if let v = try reader.bool("richText") { o.richText = v }
        if let v = try reader.bool("polish") { o.polish = v }
        if let v = try reader.string("tone") {
            guard tones.contains(v) else { throw .badRequest("tone must be one of \(tones.joined(separator: ", "))") }
            o.tone = v
        }
        if let v = try reader.string("textBefore") {
            guard v.unicodeScalars.count <= maxCursorTextCharacters else {
                throw .tooLarge("textBefore is longer than \(maxCursorTextCharacters) characters")
            }
            o.textBefore = v
        }
        if let v = try reader.string("textAfter") {
            guard v.unicodeScalars.count <= maxCursorTextCharacters else {
                throw .tooLarge("textAfter is longer than \(maxCursorTextCharacters) characters")
            }
            o.textAfter = v
        }
        if let v = try reader.bool("superMode") { o.superMode = v }
        if let v = try reader.string("liveId") {
            guard isValidLiveID(v) else {
                throw .badRequest("liveId must be 16 to 64 letters, digits, hyphens or underscores")
            }
            o.liveID = v
        }
        return o
    }
}

/// Reads typed fields from a parsed JSON object. Each wrong type answers 400 with the field's
/// name and never its value.
struct FieldReader {
    let object: [String: Any]
    var prefix = ""

    private func value(_ key: String) -> Any? {
        guard let v = object[key], !(v is NSNull) else { return nil }
        return v
    }

    private func wrongType(_ key: String, _ expected: String) -> RequestProblem {
        .badRequest("\(prefix)\(key) must be \(expected)")
    }

    func string(_ key: String) throws(RequestProblem) -> String? {
        guard let v = value(key) else { return nil }
        guard let s = v as? String else { throw wrongType(key, "a string") }
        return s
    }

    func bool(_ key: String) throws(RequestProblem) -> Bool? {
        guard let v = value(key) else { return nil }
        guard JSONInput.isBool(v), let b = v as? Bool else { throw wrongType(key, "true or false") }
        return b
    }

    func object(_ key: String) throws(RequestProblem) -> [String: Any]? {
        guard let v = value(key) else { return nil }
        guard let o = v as? [String: Any] else { throw wrongType(key, "an object") }
        return o
    }

    func strings(_ key: String) throws(RequestProblem) -> [String]? {
        guard let v = value(key) else { return nil }
        guard let list = v as? [Any], let strings = list as? [String], strings.count == list.count else {
            throw wrongType(key, "a list of strings")
        }
        return strings
    }

    func objects(_ key: String) throws(RequestProblem) -> [[String: Any]]? {
        guard let v = value(key) else { return nil }
        guard let list = v as? [Any], let objects = list as? [[String: Any]], objects.count == list.count else {
            throw wrongType(key, "a list of objects")
        }
        return objects
    }

    /// A list of terms: at most 1,000, each at most 200 characters.
    func terms(_ key: String) throws(RequestProblem) -> [String]? {
        guard let list = try strings(key) else { return nil }
        guard list.count <= TranscriptionOptions.maxTerms else {
            throw .tooLarge("\(prefix)\(key) has more than \(TranscriptionOptions.maxTerms) terms")
        }
        guard list.allSatisfy({ $0.unicodeScalars.count <= TranscriptionOptions.maxTermCharacters }) else {
            throw .tooLarge("A term in \(prefix)\(key) is longer than \(TranscriptionOptions.maxTermCharacters) characters")
        }
        return list
    }

    /// A correction's or snippet's text: at most 8,000 characters.
    func phrase(_ key: String, required: Bool) throws(RequestProblem) -> String? {
        guard let s = try string(key) else {
            if required { throw .badRequest("\(prefix)\(key) is missing") }
            return nil
        }
        guard s.unicodeScalars.count <= TranscriptionOptions.maxPhraseCharacters else {
            throw .tooLarge("\(prefix)\(key) is longer than \(TranscriptionOptions.maxPhraseCharacters) characters")
        }
        return s
    }
}

/// The request frames of one body, merged. Each frame's fields replace the same fields of the
/// frames before it. The fields in `TranscriptionOptions.firstFrameOnly` count only when the
/// frame is the first frame of the body; in a later frame they are ignored.
public struct RequestFrames: Sendable {
    /// At most this many request frames in one body; another answers 400.
    public static let maxFrames = 8

    public private(set) var count = 0
    public private(set) var options = TranscriptionOptions()
    // The merged JSON, kept as serialized bytes so that the struct stays Sendable.
    private var merged: [String: JSONValueBox] = [:]

    public init() {}

    /// Adds one frame's JSON. `firstOfBody` is true when nothing, audio included, came before it.
    public mutating func add(_ bytes: [UInt8], firstOfBody: Bool) throws(RequestProblem) {
        guard count < Self.maxFrames else {
            throw .badRequest("A transcription body may carry at most \(Self.maxFrames) request frames")
        }
        let object = try TranscriptionOptions.object(bytes)
        // Each frame is checked on its own, so that a bad one is answered when it arrives.
        _ = try TranscriptionOptions.parse(object)
        count += 1
        for (key, value) in object where firstOfBody || !TranscriptionOptions.firstFrameOnly.contains(key) {
            merged[key] = JSONValueBox(value)
        }
        options = try TranscriptionOptions.parse(merged.mapValues(\.value))
    }
}

/// A JSON value from `JSONSerialization`, which is immutable once parsed.
struct JSONValueBox: @unchecked Sendable {
    let value: Any
    init(_ value: Any) { self.value = value }
}

/// Splits a `POST /v1/transcriptions` body into its request frame, if it has one, and the WAV
/// file after it.
enum RequestFrameSplitter {
    static func split(_ body: [UInt8]) throws(RequestProblem) -> (options: TranscriptionOptions, wav: ArraySlice<UInt8>) {
        guard body.count >= 4, body[0] == 0, body[1] == 0, body[2] == 0, body[3] == 0 else {
            return (TranscriptionOptions(), body[...])
        }
        guard body.count >= 8 else { throw .badRequest("The request frame ended early") }
        let length = Int(UInt32(body[4]) | UInt32(body[5]) << 8 | UInt32(body[6]) << 16 | UInt32(body[7]) << 24)
        guard length <= TranscriptionOptions.maxFrameBytes else {
            throw .tooLarge("The request frame is larger than \(TranscriptionOptions.maxFrameBytes) bytes")
        }
        guard body.count >= 8 + length else { throw .badRequest("The request frame ended early") }
        // The batch route ignores `liveId` without checking it: it has no live text.
        var object = try TranscriptionOptions.object(Array(body[8..<(8 + length)]))
        object.removeValue(forKey: "liveId")
        return (try TranscriptionOptions.parse(object), body[(8 + length)...])
    }
}
