import Foundation

// The Swift names for the cleanup types that bark-core defines, and the layout and composer
// commands over the generated bindings.

extension CleanupEdit: Codable {
    public typealias Kind = CleanupEditKind

    public init(kind: Kind, removed: String) {
        self.init(kind: kind, removed: removed, inserted: "")
    }

    enum CodingKeys: String, CodingKey { case kind, removed, inserted }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        // An unknown kind, from a newer build, reads as formatting rather than dropping the edit.
        self.init(kind: c.lenient(Kind.self, .kind) ?? .formatting, removed: c.lenient(String.self, .removed) ?? "",
                  inserted: c.lenient(String.self, .inserted) ?? "")
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(kind, forKey: .kind)
        try c.encode(removed, forKey: .removed)
        try c.encode(inserted, forKey: .inserted)
    }
}

extension CleanupEditKind: RawRepresentable, CaseIterable, Codable {
    public init?(rawValue: String) {
        guard let kind = Self.allCases.first(where: { $0.rawValue == rawValue }) else { return nil }
        self = kind
    }

    public var rawValue: String {
        switch self {
        case .filler: "filler"
        case .repetition: "repetition"
        case .restart: "restart"
        case .selfCorrection: "selfCorrection"
        case .spokenCommand: "spokenCommand"
        case .punctuation: "punctuation"
        case .formatting: "formatting"
        case .vocabulary: "vocabulary"
        }
    }

    public static var allCases: [CleanupEditKind] {
        [.filler, .repetition, .restart, .selfCorrection, .spokenCommand, .punctuation, .formatting, .vocabulary]
    }
}

extension CleanupSettings {
    public init() {
        self.init(removeFillers: true, fixSelfCorrections: true, spokenCommands: true)
    }

    /// Every cleanup switch on, as a new install has them.
    public static let all = CleanupSettings()
}

/// A style's layout of words that are already cleaned: plain text, and minimal HTML for email,
/// notes and documents.
public enum StyleFormatter {
    public typealias Output = FormattedText

    /// Lays out `text` for `style`. Without `spokenCues` (the user's spoken commands switch),
    /// "heading", "bullet point" and "number one" stay words.
    public static func format(_ text: String, style: DictationStyle.ID, multiline: Bool = true, richText: Bool = true,
                              spokenCues: Bool = true) -> Output {
        formatText(text: text, style: style, multiline: multiline, richText: richText, spokenCues: spokenCues)
    }
}

/// Simple edit commands for the composer under a dictation: "change X to Y", "replace X with
/// Y", "delete X", "add Y at the end" and "add Y at the start".
public enum NoteEditCommand {
    public typealias Result = NoteEditResult

    /// The first words that start a command.
    public static var verbs: Set<String> { Set(noteEditVerbs()) }

    /// What the composer typed, read as a command for `text`, or nil when it is not a command
    /// that applies. The composer then treats it as a note.
    public static func command(_ typed: String, for text: String) -> Result? {
        noteEditCommand(typed: typed, text: text)
    }
}
