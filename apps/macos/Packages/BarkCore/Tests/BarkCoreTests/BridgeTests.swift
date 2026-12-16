import Testing
@testable import BarkCore

/// The bridge reaches the Rust library and back. The behaviour itself is
/// tested in crates/bark-core.
@Suite("Bridge")
struct BridgeTests {
    @Test func aDictationGoesThroughThePipeline() {
        let input = PipelineInput(language: "en", style: .clean,
                                  cleanup: CleanupSettings(removeFillers: true, fixSelfCorrections: true, spokenCommands: true),
                                  vocabulary: ["Amoxicillin"], keptTerms: [], corrections: [], snippets: [], speechModel: "",
                                  allowsMultiline: true, allowsRichText: true)
        let output = processDictation(raw: "um give amoxicillin twice daily", input: input)
        #expect(output.plainText == "Give Amoxicillin twice daily")
        #expect(output.edits.first?.kind == .filler)
    }

    @Test func keptTermsKeepTheirCapitals() {
        let input = PipelineInput(language: "en", style: .clean, cleanup: CleanupSettings(), vocabulary: [], keptTerms: ["GraphQL"],
                                  corrections: [], snippets: [], speechModel: "", allowsMultiline: true, allowsRichText: false)
        #expect(processDictation(raw: "we moved the api to GraphQL", input: input).plainText.contains("GraphQL"))
    }

    @Test func theEdgesFitTheCursor() {
        #expect(fitToCursor(raw: "we ship it", text: "We ship it.", before: "and then", after: nil) == "we ship it.")
        #expect(fitToCursor(raw: "we ship it", text: "We ship it.", before: nil, after: ", then") == "We ship it")
    }

    /// A filler without a capital hands none on, so "um so" becomes "so".
    @Test func tidyRemovesFillers() {
        #expect(tidyTranscript(text: "um so we ship it", language: "en", capitalisedTerms: []) == "so we ship it")
    }
}
