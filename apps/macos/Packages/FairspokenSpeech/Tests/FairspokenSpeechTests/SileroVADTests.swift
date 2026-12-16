import FairspokenCore
import Foundation
import Synchronization
import Testing
@testable import FairspokenSpeech

/// The Silero VAD install: pinned files, checked before they are used, and no model (so the
/// energy rules) whenever that fails. These run with no network. The opt-in suite below
/// downloads the real model into a temporary folder and runs it:
///
///     FAIRSPOKEN_REAL_VAD=1 swift test --filter Silero   # in Packages/FairspokenSpeech
@Suite("Silero VAD install")
struct SileroVADInstallTests {
    static func temporaryRoot() -> URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("silero-vad-\(UUID().uuidString)", isDirectory: true)
    }

    @Test func aFailedDownloadLeavesNoModelAndNothingInstalled() async {
        let root = Self.temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let calls = Mutex(0)
        let vad = SileroVAD(root: root) { _ in
            calls.withLock { $0 += 1 }
            throw URLError(.notConnectedToInternet)
        }
        await vad.prepare()
        #expect(vad.model == nil)
        #expect(!FileManager.default.fileExists(atPath: vad.bundleURL.path))
        // A second dictation straight after doesn't try the network again.
        await vad.prepare()
        #expect(calls.withLock { $0 } == 1)
    }

    @Test func aFileThatDoesNotMatchItsHashIsRefused() async {
        let root = Self.temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let vad = SileroVAD(root: root) { _ in Data("not the model".utf8) }
        await vad.prepare()
        #expect(vad.model == nil)
        #expect(!FileManager.default.fileExists(atPath: vad.bundleURL.path))
        // Nothing half-downloaded is left behind either.
        let leftovers = (try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? []
        #expect(leftovers.allSatisfy { !$0.hasPrefix(".staging-") })
    }

    @Test func aDamagedInstallIsNotLoaded() throws {
        let root = Self.temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let vad = SileroVAD(root: root) { _ in throw URLError(.notConnectedToInternet) }
        for file in SileroVAD.files {
            let url = vad.bundleURL.appendingPathComponent(file.path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(repeating: 0, count: file.bytes).write(to: url)
        }
        #expect(!vad.isInstalled())
        #expect(throws: SileroVADError.self) { try vad.load() }
    }

    @Test func everyPinnedFileHasAHash() {
        #expect(SileroVAD.files.count == 5)
        #expect(SileroVAD.files.allSatisfy { $0.sha256.count == 64 && $0.bytes > 0 })
        #expect(SileroVAD.revision.count == 40)
    }
}

@Suite("Silero VAD on real audio (opt-in)")
struct SileroVADRealTests {
    static let enabled = ProcessInfo.processInfo.environment["FAIRSPOKEN_REAL_VAD"] != nil

    /// Speech made with macOS's own voice, at 16 kHz.
    static func spoken(_ text: String) throws -> [Float] {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("silero-say-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let wav = dir.appendingPathComponent("speech.wav")
        let say = Process()
        say.executableURL = URL(fileURLWithPath: "/usr/bin/say")
        say.arguments = ["--file-format=WAVE", "--data-format=LEI16@16000", "-o", wav.path, text]
        try say.run()
        say.waitUntilExit()
        let data = try Data(contentsOf: wav)
        // A canonical WAV header is 44 bytes, but `say` may add chunks: find "data".
        guard let marker = data.range(of: Data("data".utf8)) else { return [] }
        let body = data[(marker.upperBound + 4)...]
        return stride(from: body.startIndex, to: body.endIndex - 1, by: 2).map { i in
            Float(Int16(bitPattern: UInt16(body[i]) | UInt16(body[i + 1]) << 8)) / 32768
        }
    }

    static func analyse(_ model: any VoiceActivityModel, _ samples: [Float]) -> VoiceActivity? {
        let analyzer = VoiceActivityAnalyzer(model: model)
        analyzer.append(samples)
        return analyzer.result
    }

    @Test(.enabled(if: enabled, "Set FAIRSPOKEN_REAL_VAD=1 to download and run the real model"))
    func findsSpeechAndIgnoresNoise() async throws {
        let root = SileroVADInstallTests.temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let vad = SileroVAD(root: root)
        await vad.prepare()
        let model = try #require(vad.model)

        let second = 16_000
        let silence = [Float](repeating: 0, count: 2 * second)
        var generator = SystemRandomNumberGenerator()
        let noise = (0..<(3 * second)).map { _ in Float.random(in: -0.05...0.05, using: &generator) }
        let speech = try Self.spoken("Please send the referral letter to the clinic on Tuesday.")
        #expect(speech.count > second)

        let quiet = try #require(Self.analyse(model, silence))
        #expect(!quiet.hasSpeech)
        let hiss = try #require(Self.analyse(model, noise))
        #expect(!hiss.hasSpeech)

        let recording = silence + speech + silence
        let found = try #require(Self.analyse(model, recording))
        #expect(found.hasSpeech)
        let range = try #require(found.speechRange(in: 0..<recording.count))
        // The trimmed part starts near the end of the leading silence and ends near the start of
        // the trailing one.
        #expect(abs(range.lowerBound - (silence.count - 4000)) < 8000)
        #expect(abs(range.upperBound - (silence.count + speech.count + 6400)) < 12_000)

        // Two streams on one model keep separate state.
        let a = try model.makeStream()
        let b = try model.makeStream()
        let frame = speech[0..<VoiceActivity.frameSamples]
        let pa = try a.probability(of: frame)
        _ = try b.probability(of: frame)
        let pb = try b.probability(of: frame)
        let fresh = try model.makeStream().probability(of: frame)
        #expect(pa == fresh)
        #expect(pb.isFinite)
    }
}
