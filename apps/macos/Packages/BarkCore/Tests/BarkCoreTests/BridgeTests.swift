import Testing
@testable import BarkCore

/// The bridge reaches the Rust library and back. The behaviour itself is
/// tested in crates/bark-core.
@Suite("Bridge")
struct BridgeTests {
    @Test func aDictationGoesThroughThePipeline() {
        let input = PipelineInput(language: "en", style: .clean,
                                  cleanup: CleanupSettings(removeFillers: true, fixSelfCorrections: true, spokenCommands: true),
                                  vocabulary: ["Amoxicillin"], corrections: [], snippets: [], speechModel: "",
                                  allowsMultiline: true, allowsRichText: true)
        let output = processDictation(raw: "um give amoxicillin twice daily", input: input)
        #expect(output.plainText == "Give Amoxicillin twice daily")
        #expect(output.edits.first?.kind == .filler)
    }
}
