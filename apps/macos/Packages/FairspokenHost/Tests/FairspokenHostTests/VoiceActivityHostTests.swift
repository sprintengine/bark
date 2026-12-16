import FairspokenCore
import Foundation
import Synchronization
import Testing
@testable import FairspokenHost

/// The server with a voice activity model: what it decodes, what it skips, and that it decodes
/// everything as before when the model is off or fails.
@Suite("Host voice activity")
struct VoiceActivityHostTests {
    static let frame = VoiceActivity.frameSamples

    /// Says whether each 32 ms frame is speech from its position in the job's audio.
    struct ScriptedModel: VoiceActivityModel {
        var speech: @Sendable (Int) -> Bool
        var failAfter: Int?
        func makeStream() throws -> any VoiceActivityStream { Stream(speech: speech, failAfter: failAfter) }

        final class Stream: VoiceActivityStream {
            let speech: (Int) -> Bool
            let failAfter: Int?
            var index = 0
            init(speech: @escaping (Int) -> Bool, failAfter: Int?) {
                self.speech = speech
                self.failAfter = failAfter
            }
            func probability(of frame: ArraySlice<Float>) throws -> Float {
                defer { index += 1 }
                if let failAfter, index >= failAfter { throw NSError(domain: "test", code: 1) }
                return speech(index) ? 0.95 : 0.02
            }
        }
    }

    /// Frames of speech between `from` and `to` seconds.
    static func speech(from: Double, to: Double) -> @Sendable (Int) -> Bool {
        let first = Int(from * 16_000) / frame
        let last = Int(to * 16_000) / frame
        return { (first..<last).contains($0) }
    }

    func streamRequest(_ h: Harness, seconds: Double, silent: Bool = false) async -> ParsedResponse? {
        let samples = silent ? [Int16](repeating: 0, count: Int(seconds * 16_000)) : TestAudio.samples(seconds: seconds)
        let (pipe, task) = h.connect()
        pipe.write("POST /v1/transcriptions/stream HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer secret\r\nTransfer-Encoding: chunked\r\nContent-Type: \(StreamFrameCodec.contentType)\r\nConnection: close\r\n\r\n")
        for start in stride(from: 0, to: samples.count, by: 1_600) {
            let frame = StreamFrameCodec.encode(sampleRate: 16_000, samples: Array(samples[start..<min(start + 1_600, samples.count)]))
            pipe.write(TestAudio.chunked([UInt8](frame)))
            try? await Task.sleep(for: .milliseconds(1))
        }
        pipe.write("0\r\n\r\n")
        await task.value
        return ParsedResponse.parse(pipe.outputText)
    }

    func wavRequest(_ h: Harness, seconds: Double, silent: Bool = false) async -> ParsedResponse {
        let samples = silent ? [Int16](repeating: 0, count: Int(seconds * 16_000)) : TestAudio.samples(seconds: seconds)
        let wav = WAVFile.encode(samples, sampleRate: 16_000)
        return await h.request("POST", "/v1/transcriptions", headers: ["Content-Type": "audio/wav"], body: [UInt8](wav))
    }

    @Test func aStreamWithNoSpeechAndNoSoundIsNotDecoded() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: { _ in false })
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 3, silent: true))
        #expect(response.status == 200)
        #expect(response.json["text"] as? String == "")
        #expect(h.backend.transcribeCalls.isEmpty)
        let wav = await wavRequest(h, seconds: 2, silent: true)
        #expect(wav.status == 200)
        #expect(wav.json["text"] as? String == "")
        #expect(h.backend.transcribeCalls.isEmpty)
        await h.shutdown()
    }

    @Test func theSilenceAroundTheSpeechIsTrimmed() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: Self.speech(from: 2, to: 3))
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 5))
        #expect(response.status == 200)
        let speechStart = (2 * 16_000 / Self.frame) * Self.frame
        let speechEnd = (3 * 16_000 / Self.frame) * Self.frame
        let expected = (speechEnd + 6_400) - (speechStart - 4_000)
        #expect(h.backend.transcribeCalls.map(\.samples) == [expected])
        // The same for a recording sent whole.
        let wav = await wavRequest(h, seconds: 5)
        #expect(wav.status == 200)
        #expect(h.backend.transcribeCalls.map(\.samples) == [expected, expected])
        await h.shutdown()
    }

    @Test func longStreamsAreCutAtAPause() async throws {
        let h = Harness()
        // Speech everywhere but a 0.6 s pause at 8 s: the cut lands in it, before 12 s.
        let pause = Self.speech(from: 8, to: 8.6)
        h.backend.voiceActivityModel = ScriptedModel(speech: { !pause($0) })
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 14))
        #expect(response.status == 200)
        let calls = h.backend.transcribeCalls.map(\.samples)
        #expect(calls.count == 2)
        // The cut is made as soon as the pause is confirmed, in the middle of the part heard so
        // far, so the first segment ends inside the pause (its trailing pad is cut short there).
        let pauseStart = (8 * 16_000 / Self.frame) * Self.frame
        #expect(calls[0] > pauseStart && calls[0] < Int(8.6 * 16_000))
        await h.shutdown()
    }

    /// The model hears nothing, but the energy thresholds hear sound: a whisper the model missed
    /// is worth more than the noise it costs to decode, so it is all decoded.
    @Test func soundTheModelCallsSilentIsDecodedAnyway() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: { _ in false })
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 3))
        #expect(response.status == 200)
        #expect(h.backend.transcribeCalls.map(\.samples) == [48_000])
        let wav = await wavRequest(h, seconds: 2)
        #expect(wav.status == 200)
        #expect(h.backend.transcribeCalls.map(\.samples) == [48_000, 32_000])
        await h.shutdown()
    }

    /// Where speech that the model hears between `from` and `to` seconds is decoded from and to,
    /// with the trimming pads.
    static func padded(from: Double, to: Double) -> Int {
        let start = (Int(from * 16_000) / frame) * frame
        let end = (Int(to * 16_000) / frame) * frame
        return (end + 6_400) - (start - 4_000)
    }

    /// A long stream in which the model never hears speech, but the energy thresholds hear sound:
    /// the segments wait for the end of the stream and are then all decoded, in order.
    @Test func aLongStreamTheModelCallsSilentIsDecodedWhole() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: { _ in false })
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 20))
        #expect(response.status == 200)
        let calls = h.backend.transcribeCalls.map(\.samples)
        #expect(calls.count > 1)
        #expect(calls.reduce(0, +) == 320_000)
        let expected = calls.map { String(format: "Stub transcript of %.2f seconds.", Double($0) / 16_000) }.joined(separator: " ")
        #expect(response.json["text"] as? String == expected)
        await h.shutdown()
    }

    /// Noise before the speech is cut off into a segment before the model has heard anything.
    /// Once it hears speech later in the stream, that segment is dropped.
    @Test func noiseBeforeTheSpeechIsDroppedOnceTheModelHearsSpeech() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: Self.speech(from: 14, to: 16))
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 20))
        #expect(response.status == 200)
        #expect(h.backend.transcribeCalls.map(\.samples) == [Self.padded(from: 14, to: 16)])
        await h.shutdown()
    }

    /// Noise after the speech is skipped, though the energy thresholds hear sound in it: the
    /// model has found the speaker's voice and it isn't there.
    @Test func aNoisyTailAfterTheSpeechIsSkipped() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: Self.speech(from: 1, to: 3))
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 20))
        #expect(response.status == 200)
        #expect(h.backend.transcribeCalls.map(\.samples) == [Self.padded(from: 1, to: 3)])
        await h.shutdown()
    }

    @Test func aStockPhraseFromNearSilenceIsDropped() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: { _ in true })
        h.backend.cannedText = "Thank you."
        await h.startWorkers()
        let silent = try #require(await streamRequest(h, seconds: 2, silent: true))
        #expect(silent.status == 200)
        #expect(silent.json["text"] as? String == "")
        // Over voiced audio, someone said it.
        let voiced = try #require(await streamRequest(h, seconds: 2))
        #expect(voiced.json["text"] as? String == "Thank you.")
        let wav = await wavRequest(h, seconds: 2, silent: true)
        #expect(wav.json["text"] as? String == "")
        await h.shutdown()
    }

    @Test func aSegmentThatDecodesToALoneFillerIsDropped() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: { _ in true })
        h.backend.cannedText = "Uh."
        await h.startWorkers()
        let filler = try #require(await streamRequest(h, seconds: 2))
        #expect(filler.status == 200)
        #expect(filler.json["text"] as? String == "")
        h.backend.cannedText = "Yeah."
        let yeah = try #require(await streamRequest(h, seconds: 2))
        #expect(yeah.json["text"] as? String == "Yeah.")
        await h.shutdown()
    }

    @Test func aModelThatFailsMidStreamDecodesEverything() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: { _ in false }, failAfter: 20)
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 3))
        #expect(response.status == 200)
        #expect(h.backend.transcribeCalls.map(\.samples) == [48_000])
        await h.shutdown()
    }

    @Test func turnedOffDecodesEverything() async throws {
        let h = Harness()
        h.backend.voiceActivityModel = ScriptedModel(speech: { _ in false })
        h.runtime.setVoiceActivityEnabled(false)
        await h.startWorkers()
        let response = try #require(await streamRequest(h, seconds: 3))
        #expect(response.status == 200)
        #expect(h.backend.transcribeCalls.map(\.samples) == [48_000])
        await h.shutdown()
    }

    @Test func theEnvironmentSeedsTheSettingOnAFirstBootOnly() throws {
        let off = ["FAIRSPOKEN_HOST_VAD": "0"]
        let known: Set<String> = [HostConfiguration.defaultModel]
        #expect(try HostConfigurationStore.resolve(file: nil, environment: off, knownModels: known).voiceActivityDetection == false)
        #expect(try HostConfigurationStore.resolve(file: nil, environment: ["FAIRSPOKEN_HOST_VAD": "true"], knownModels: known).voiceActivityDetection)
        #expect(try HostConfigurationStore.resolve(file: nil, environment: [:], knownModels: known).voiceActivityDetection)
        // A saved file wins, as in the Rust host.
        #expect(try HostConfigurationStore.resolve(file: HostConfiguration(), environment: off, knownModels: known).voiceActivityDetection)
    }

    @Test func theSettingIsSavedUnderRustsName() throws {
        var config = HostConfiguration()
        #expect(config.voiceActivityDetection)
        config.voiceActivityDetection = false
        let data = try JSONEncoder().encode(config)
        let json = try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(json["voiceActivityDetection"] as? Bool == false)
        #expect(try JSONDecoder().decode(HostConfiguration.self, from: data).voiceActivityDetection == false)
        #expect(try JSONDecoder().decode(HostConfiguration.self, from: Data("{}".utf8)).voiceActivityDetection)
    }
}
