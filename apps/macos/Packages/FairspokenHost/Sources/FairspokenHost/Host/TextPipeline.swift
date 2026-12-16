import FairspokenCore
import Foundation

/// What the host does with the speech model's text (PROTOCOL.md, "What the host does"), with
/// bark-core: the dictionary, the cleanup that the style and the switches allow, the
/// corrections and snippets, the style's layout and the fit to the cursor. This host has no
/// polish model, so `polishedText` is always null and `polishFailed` is always false.
public enum HostTextPipeline {
    public struct Result: Sendable, Equatable {
        public var text: String
        public var rawText: String
        public var cleanedText: String
        public var html: String?
        public var edits: [CleanupEdit]
        public var steps: [String]
    }

    /// The pipeline input for a dictation that `model` heard, from the request's options.
    public static func input(_ options: TranscriptionOptions, model: String) -> PipelineInput {
        PipelineInput(
            language: options.language, style: options.style, cleanup: options.cleanup,
            vocabulary: options.vocabulary, keptTerms: options.keptTerms,
            corrections: options.corrections.map {
                PipelineCorrection(enabled: $0.enabled, from: $0.from, to: $0.to, caseSensitive: $0.caseSensitive,
                                   wholePhrase: $0.wholePhrase, models: $0.models)
            },
            snippets: options.snippets.map { PipelineSnippet(enabled: $0.enabled, trigger: $0.trigger, expansion: $0.expansion) },
            speechModel: model, allowsMultiline: options.multiline, allowsRichText: options.richText)
    }

    /// Steps 2 and 4 on `raw`. When the speech model heard nothing, every text is empty and
    /// `steps` is `["transcribe"]`. With a cleanup `tagger`, it makes the deletions of English
    /// text instead of the rules.
    public static func run(raw: String, options: TranscriptionOptions, model: String, tagger: CleanupTagger? = nil) -> Result {
        let rawText = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawText.isEmpty else {
            return Result(text: "", rawText: "", cleanedText: "", html: nil, edits: [], steps: ["transcribe"])
        }
        let output = if let tagger {
            processDictationWithTagger(raw: rawText, input: input(options, model: model), tagger: tagger)
        } else {
            processDictation(raw: rawText, input: input(options, model: model))
        }
        var steps = ["transcribe", "cleanup"]
        var text = output.plainText
        if options.fitsEdges {
            text = fitToCursor(raw: rawText, text: text, before: options.textBefore, after: options.textAfter)
            steps.append("edges")
        }
        return Result(text: text, rawText: rawText, cleanedText: output.plainText, html: output.html, edits: output.edits,
                      steps: steps)
    }

    public struct Timings: Sendable, Equatable {
        public var queueMs: UInt64
        public var transcribeMs: UInt64
        public var cleanupMs: UInt64
        public var totalMs: UInt64
    }

    /// The `200` answer of both transcription routes, in the documented order.
    public static func answer(_ result: Result, timings: Timings, durationSeconds: Double, backend: String, model: String,
                              serverVersion: String) -> HostJSON {
        .object([
            ("text", .string(result.text)),
            ("rawText", .string(result.rawText)),
            ("cleanedText", .string(result.cleanedText)),
            ("polishedText", .null),
            ("html", .optionalString(result.html)),
            ("edits", .array(result.edits.map { edit in
                .object([("kind", .string(edit.kind.rawValue)), ("removed", .string(edit.removed)), ("inserted", .string(edit.inserted))])
            })),
            ("steps", .array(result.steps.map { .string($0) })),
            ("polishFailed", .bool(false)),
            ("timings", .object([
                ("queueMs", .int(Int64(timings.queueMs))), ("transcribeMs", .int(Int64(timings.transcribeMs))),
                ("cleanupMs", .int(Int64(timings.cleanupMs))), ("polishMs", .int(0)), ("totalMs", .int(Int64(timings.totalMs))),
            ])),
            ("durationSeconds", .double(durationSeconds)),
            ("backend", .string(backend)),
            ("model", .string(model)),
            ("serverVersion", .string(serverVersion)),
        ])
    }
}

/// `POST /v1/polish` on a host without a polish model: the deterministic tidy, then the
/// edges fitted to the cursor. The answer is never `polished`.
public enum PolishRoute {
    public static let maxBodyBytes = 256 * 1024
    public static let maxTextCharacters = 8000

    public struct Request: Sendable, Equatable {
        public var text: String
        public var language: String?
        public var surroundingText: String?
        public var afterText: String?
        public var vocabulary: [String] = []
        public var format: String?
    }

    /// The Bark Cloud `/v1/polish` body plus `afterText`. Unknown fields are ignored; the
    /// accepted `appContext` fields are checked for their types only, since this host runs no
    /// model that would read them.
    public static func parse(_ body: [UInt8]) throws(RequestProblem) -> Request {
        guard let object = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any] else {
            throw .badRequest("Invalid polish request: expected {\"text\": \"<string>\"} with the documented optional fields")
        }
        let reader = FieldReader(object: object)
        guard let text = try reader.string("text") else { throw .badRequest("Invalid polish request: text is missing") }
        var request = Request(text: text)
        request.language = try reader.string("language")
        request.surroundingText = try reader.string("surroundingText")
        request.afterText = try reader.string("afterText")
        request.vocabulary = try reader.strings("vocabulary") ?? []
        request.format = try reader.string("format")
        if let app = try reader.object("appContext") {
            let r = FieldReader(object: app, prefix: "appContext.")
            for key in ["bundleId", "appName", "category", "tone"] { _ = try r.string(key) }
        }
        for (name, value) in [("text", request.text), ("surroundingText", request.surroundingText ?? ""), ("afterText", request.afterText ?? "")]
        where value.unicodeScalars.count > maxTextCharacters {
            throw .tooLarge("\(name) is longer than \(maxTextCharacters) characters")
        }
        if request.vocabulary.count > TranscriptionOptions.maxTerms {
            throw .tooLarge("vocabulary has more than \(TranscriptionOptions.maxTerms) terms")
        }
        if request.vocabulary.contains(where: { $0.unicodeScalars.count > TranscriptionOptions.maxTermCharacters }) {
            throw .tooLarge("a vocabulary term is longer than \(TranscriptionOptions.maxTermCharacters) characters")
        }
        if let language = request.language, language.unicodeScalars.count > TranscriptionOptions.maxLanguageCharacters {
            throw .badRequest("language is not a language tag")
        }
        if let format = request.format, !TranscriptionOptions.formats.contains(format) {
            throw .badRequest("format must be one of \(TranscriptionOptions.formats.joined(separator: ", "))")
        }
        return request
    }

    /// The tidied text with its edges fitted, as the Rust host answers without a model.
    public static func answer(_ request: Request) -> HostJSON {
        let language = request.language?.trimmingCharacters(in: .whitespaces).nilIfEmpty ?? "auto"
        let terms = request.vocabulary.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        let tidied = tidyTranscript(text: request.text, language: language, capitalisedTerms: terms)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let text = fitToCursor(raw: request.text, text: tidied, before: request.surroundingText, after: request.afterText)
        return .object([("text", .string(text)), ("polished", .bool(false)), ("steps", .array([.string("tidy")]))])
    }
}

extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
