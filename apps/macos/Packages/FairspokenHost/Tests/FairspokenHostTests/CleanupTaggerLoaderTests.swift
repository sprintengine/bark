import Foundation
import Testing
@testable import FairspokenHost

@Suite("Cleanup tagger loader")
struct CleanupTaggerLoaderTests {
    let config = URL(fileURLWithPath: "/Users/dev/host/host-config.json")

    @Test func theEnvironmentWinsThenTheFileThenTheDefaultFolder() {
        let variable = CleanupTaggerLoader.environmentVariable
        #expect(CleanupTaggerLoader.source(environment: [:], saved: "", configURL: config)
            == .defaultFolder(URL(fileURLWithPath: "/Users/dev/host/cleanup-tagger", isDirectory: true)))
        #expect(CleanupTaggerLoader.source(environment: [variable: "  "], saved: "models/tagger", configURL: config)
            == .named(URL(fileURLWithPath: "/Users/dev/host/models/tagger", isDirectory: true),
                      origin: "cleanupTagger in the host config file"))
        #expect(CleanupTaggerLoader.source(environment: [variable: "/Users/dev/tagger"], saved: "off", configURL: config)
            == .named(URL(fileURLWithPath: "/Users/dev/tagger", isDirectory: true), origin: variable))
        #expect(CleanupTaggerLoader.source(environment: [variable: "OFF"], saved: "/Users/dev/tagger", configURL: config)
            == .off(origin: variable))
    }

    @Test func aMissingOrBrokenModelLeavesTheRules() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("tagger-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        #expect(CleanupTaggerLoader.load(.defaultFolder(folder)) == nil)
        #expect(CleanupTaggerLoader.load(.named(folder, origin: "test")) == nil)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try Data("{}".utf8).write(to: folder.appendingPathComponent("runtime.json"))
        #expect(CleanupTaggerLoader.load(.defaultFolder(folder)) == nil)
        #expect(CleanupTaggerLoader.load(.off(origin: "test")) == nil)
    }

    @Test func theConfigFileKeepsTheSetting() throws {
        var config = HostConfiguration()
        config.cleanupTagger = "models/tagger"
        let data = try JSONEncoder().encode(config)
        #expect(try JSONDecoder().decode(HostConfiguration.self, from: data).cleanupTagger == "models/tagger")
        let plain = try JSONEncoder().encode(HostConfiguration())
        #expect(!String(decoding: plain, as: UTF8.self).contains("cleanupTagger"))
    }
}
