import Foundation
import Testing
@testable import FairspokenCore

@Suite("Spoken symbols")
struct SpokenSymbolsTests {
    static func clean(_ raw: String, _ style: DictationStyle.ID = .clean) -> String {
        TranscriptCleanup.clean(raw, options: style.cleanupOptions).text
    }

    /// Each pair is what was heard and what cleanup should make of it.
    static let changed: [(String, String)] = [
        // Slash, only next to an address or file name.
        ("See example dot com slash pricing", "See example.com/pricing"),
        ("Go to example dot com slash pricing slash plans, then save", "Go to example.com/pricing/plans, then save"),
        ("Open docs slash readme dot md", "Open docs/readme.md"),
        ("Open src slash docs slash readme dot md now", "Open src/docs/readme.md now"),
        ("Go to example dot com, it has a slash through the logo", "Go to example.com, it has a slash through the logo"),
        // Dot in web addresses and file names.
        ("It is on example dot com.", "It is on example.com."),
        ("Call api dot example dot com, then retry", "Call api.example.com, then retry"),
        ("See Example dot co dot uk", "See example.co.uk"),
        ("Update the README dot md and Package dot swift", "Update the README.md and Package.swift"),
        ("The config is in settings dot json", "The config is in settings.json"),
        ("Visit GitHub dot com slash sprintengine slash Bark", "Visit github.com/sprintengine/Bark"),
        // Email addresses.
        ("Write to name at domain dot com.", "Write to name@domain.com."),
        ("Email John at Example dot ie today", "Email john@example.ie today"),
        ("Have a look at example dot com", "Have a look at example.com"),
        ("Find us at example dot org", "Find us at example.org"),
        // Money and per cent.
        ("And then two euros per hour", "And then €2 per hour"),
        ("It was 1 euro per hour", "It was €1 per hour"),
        ("That costs 2.50 euro, I think", "That costs €2.50, I think"),
        ("It costs twenty-two pounds.", "It costs £22."),
        ("It costs twenty two dollars", "It costs $22"),
        ("We raised a hundred euros", "We raised €100"),
        ("We raised one hundred dollars", "We raised $100"),
        ("Five euros each", "€5 each"),
        ("Growth was 5 percent last year", "Growth was 5% last year"),
        ("Growth was twelve per cent.", "Growth was 12%."),
        ("I'm a hundred percent sure", "I'm 100% sure"),
    ]

    /// Ordinary uses of the same words, which must come through unchanged.
    static let unchanged: [String] = [
        "It is like a little pulsing orange dot",
        "Dot the i's and cross the t's",
        "There was a dot on the map",
        "The dot com bubble burst",
        "We wrote it in dot net",
        "Meet at five",
        "Look at the dot",
        "It ends with a slash",
        "Just slash",
        "Essentially, actions is equivalent to me typing a forward slash in the terminal",
        "Show a big list of all the sort of slash command options that I can run",
        "The source code is on GitHub sprintengine slash Bark.",
        "We need a separate route to slash landing",
        "You can use and slash or here",
        "I'm using slash like a word",
        "It costs a few euros",
        "Euros are fine",
        "Five people came",
        "Pay in pounds",
        "We had one hundred twenty euros",
        "The percent sign",
        "He said \"slash landing\" twice",
    ]

    @Test(arguments: changed)
    func formats(_ raw: String, _ expected: String) {
        #expect(Self.clean(raw) == expected)
    }

    @Test(arguments: unchanged)
    func leavesAlone(_ raw: String) {
        let cleaned = Self.clean(raw)
        // Cleanup's other stages may change case or punctuation; the words must stay as heard.
        #expect(cleaned.lowercased() == raw.lowercased())
    }

    @Test func verbatimKeepsSpokenSymbols() {
        #expect(Self.clean("route to slash landing for two euros", .verbatim) == "route to slash landing for two euros")
    }

    @Test func spokenCommandsSwitchTurnsSymbolsOff() {
        let options = CleanupOptions.full.restricted(by: CleanupSettings(spokenCommands: false))
        #expect(TranscriptCleanup.clean("Route to slash landing for two euros", options: options).text == "Route to slash landing for two euros")
    }

    @Test func recordsAFormattingEdit() {
        let edits = TranscriptCleanup.clean("See example dot com", options: .full).edits
        #expect(edits.contains(CleanupEdit(kind: .formatting, removed: "example dot com", inserted: "example.com")))
    }
}
