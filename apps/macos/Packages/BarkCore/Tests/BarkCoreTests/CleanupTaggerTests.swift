import Foundation
import Testing
@testable import BarkCore

/// The cleanup tagger through the bridge. The decoder and the pipeline are tested in
/// crates/bark-core. A real model is used only when `BARK_CLEANUP_TAGGER_TEST_MODEL` names a
/// model directory, because no model is kept in the repository.
@Suite("Cleanup tagger")
struct CleanupTaggerTests {
    static let input = PipelineInput(language: "en", style: .clean,
                                     cleanup: CleanupSettings(removeFillers: true, fixSelfCorrections: true, spokenCommands: true),
                                     vocabulary: [], keptTerms: [], corrections: [], snippets: [], speechModel: "",
                                     allowsMultiline: true, allowsRichText: false)

    @Test func aMissingModelIsRefusedWithAReason() {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("no-such-tagger-\(UUID().uuidString)")
        #expect(throws: (any Error).self) { try CleanupTagger.load(directory: folder.path, threads: 1) }
        do {
            _ = try CleanupTagger.load(directory: folder.path, threads: 1)
        } catch {
            #expect(CleanupTagger.message(for: error) == "the model directory does not exist")
        }
    }

    @Test func aRealModelCleansADictation() throws {
        guard let folder = ProcessInfo.processInfo.environment["BARK_CLEANUP_TAGGER_TEST_MODEL"] else { return }
        let tagger = try CleanupTagger.load(directory: folder, threads: 1)
        #expect(tagger.modelId().count == 12)
        let output = processDictationWithTagger(raw: "um so we should ship it on friday", input: Self.input, tagger: tagger)
        #expect(!output.plainText.isEmpty)
        #expect(output.plainText.lowercased().contains("ship it"))
    }
}
