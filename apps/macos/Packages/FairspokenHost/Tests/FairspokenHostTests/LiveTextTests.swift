import FairspokenCore
import Foundation
import Testing
@testable import FairspokenHost

/// `GET /v1/transcriptions/live`: the registry's waiting, retention and limits, and the text
/// of a real stream as it is heard.
@Suite("Live text")
struct LiveTextTests {
    static let id = "8f3c0e9a1b2d4c5e"

    /// A pace that decodes the tail as soon as there is new audio, so a test sees partials.
    static var fast: LiveDecodeTiming {
        var t = LiveDecodeTiming()
        t.interval = .milliseconds(5)
        t.minimumNewSeconds = 0.1
        t.minimumSeconds = 0.2
        return t
    }

    /// Opens a `GET` whose answer the test reads as it arrives.
    func watch(_ h: Harness, id: String = id, query: String? = nil) -> (PipeTransport, Task<Void, Never>) {
        let (pipe, task) = h.connect()
        pipe.write("GET /v1/transcriptions/live?\(query ?? "id=\(id)") HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer secret\r\n\r\n")
        return (pipe, task)
    }

    /// The events in a raw answer. Each `data:` line is whole, so the chunk sizes between frames
    /// need no decoding.
    func events(_ text: String) -> [(type: String, json: [String: Any])] {
        text.components(separatedBy: "event: ").dropFirst().compactMap { block in
            let lines = block.components(separatedBy: "\n")
            guard lines.count >= 2, lines[1].hasPrefix("data: ") else { return nil }
            let json = (try? JSONSerialization.jsonObject(with: Data(lines[1].dropFirst(6).utf8))) as? [String: Any] ?? [:]
            return (lines[0].trimmingCharacters(in: .whitespaces), json)
        }
    }

    func audio(seconds: Double, per: Int = 1_600) -> [[UInt8]] {
        let samples = TestAudio.samples(seconds: seconds)
        return stride(from: 0, to: samples.count, by: per).map { TestFrames.audio(16_000, Array(samples[$0..<min($0 + per, samples.count)])) }
    }

    func stream(_ h: Harness, _ frames: [[UInt8]], pace: Duration = .milliseconds(20)) async -> ParsedResponse? {
        let (pipe, task) = h.connect()
        pipe.write("POST /v1/transcriptions/stream HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer secret\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
        for frame in frames {
            pipe.write(TestAudio.chunked(frame))
            try? await Task.sleep(for: pace)
        }
        pipe.write("0\r\n\r\n")
        await task.value
        return ParsedResponse.parse(pipe.outputText)
    }

    // MARK: Over HTTP

    @Test func aGetThatComesFirstSeesPartialsThenTheFinalAnswer() async throws {
        let h = Harness(transcribeDelay: .milliseconds(2), liveTiming: Self.fast)
        await h.startWorkers()
        let events = FrameCollector(h.runtime.observe().frames)
        let (pipe, task) = watch(h)
        #expect(await pipe.waitForOutput(containing: "200 OK"))
        let response = await stream(h, [TestFrames.request(["liveId": Self.id, "language": "en"])] + audio(seconds: 1.5))
        #expect(response?.status == 200)
        await task.value
        let head = try #require(pipe.outputText.components(separatedBy: "\r\n\r\n").first)
        #expect(head.contains("Content-Type: text/event-stream") && head.contains("Cache-Control: no-cache"))
        let seen = self.events(pipe.outputText)
        let partials = seen.filter { $0.type == "partial" }
        #expect(!partials.isEmpty)
        #expect(partials.map { $0.json["revision"] as? Int ?? 0 } == Array(1...partials.count))
        #expect(partials.allSatisfy { $0.json["committed"] is String && $0.json["tentative"] is String })
        #expect((partials.last?.json["tentative"] as? String)?.hasPrefix("Stub transcript") == true)
        // One cleaned event comes after the partials, with the answer's text: this host has no
        // polish model, so the text without polish is the text.
        let cleaned = seen.enumerated().filter { $0.element.type == "cleaned" }
        #expect(cleaned.count == 1)
        #expect(cleaned.first?.offset == seen.count - 2)
        #expect(cleaned.first?.element.json["text"] as? String == response?.json["text"] as? String)
        #expect(response?.json["polishFailed"] as? Bool == false)
        // The final event is exactly the stream's answer, and the GET ends after it.
        #expect(seen.last?.type == "final")
        #expect(seen.last?.json["rawText"] as? String == response?.json["rawText"] as? String)
        #expect(seen.last?.json["text"] as? String == response?.json["text"] as? String)
        // Live text never appears in /v1/events.
        #expect(!events.types.contains("partial") && !events.all.contains { "\($0.json)".contains("Stub transcript") })
        await h.shutdown()
    }

    @Test func aGetAfterTheStreamEndedGetsItsAnswerAtOnce() async throws {
        let h = Harness(liveTiming: Self.fast)
        await h.startWorkers()
        let response = await stream(h, [TestFrames.request(["liveId": Self.id])] + audio(seconds: 0.5), pace: .milliseconds(1))
        #expect(response?.status == 200)
        let (pipe, task) = watch(h)
        await task.value
        let seen = events(pipe.outputText)
        #expect(seen.map(\.type) == ["final"])
        #expect(seen.first?.json["text"] as? String == response?.json["text"] as? String)
        await h.shutdown()
    }

    @Test func aStreamThatFailsSendsItsErrorToItsReaders() async throws {
        let h = Harness(liveTiming: Self.fast)
        await h.startWorkers()
        let (pipe, task) = watch(h)
        #expect(await pipe.waitForOutput(containing: "200 OK"))
        // Only zero-count frames: the stream answers 400.
        let response = await stream(h, [TestFrames.request(["liveId": Self.id]), TestFrames.audio(16_000, [])])
        #expect(response?.status == 400)
        await task.value
        let seen = events(pipe.outputText)
        #expect(seen.last?.type == "error")
        #expect(seen.last?.json["status"] as? Int == 400 && seen.last?.json["error"] as? String == "No audio samples were captured")
        await h.shutdown()
    }

    @Test func aSecondStreamWithAnIDInUseAnswers409() async throws {
        let h = Harness(workers: 2, liveTiming: Self.fast)
        await h.startWorkers()
        let first = Task { await stream(h, [TestFrames.request(["liveId": Self.id])] + audio(seconds: 1), pace: .milliseconds(30)) }
        try await Task.sleep(for: .milliseconds(100))
        let second = await stream(h, [TestFrames.request(["liveId": Self.id])] + audio(seconds: 0.2))
        #expect(second?.status == 409)
        #expect(await first.value?.status == 200)
        // Once the first one has ended, its id may be used again.
        #expect(await stream(h, [TestFrames.request(["liveId": Self.id])] + audio(seconds: 0.2))?.status == 200)
        await h.shutdown()
    }

    @Test func aGetWithNoStreamGets404AfterTheWait() async throws {
        let h = Harness(liveRetention: .milliseconds(100))
        let (pipe, task) = watch(h)
        await task.value
        let seen = events(pipe.outputText)
        #expect(seen.map(\.type) == ["error"])
        #expect(seen.first?.json["status"] as? Int == 404 && seen.first?.json["error"] as? String == "No stream with this id")
        #expect(h.runtime.liveText.count == 0)
        await h.shutdown()
    }

    @Test func malformedIDsAndAFifthReaderAreRefused() async throws {
        let h = Harness()
        #expect(await h.request("GET", "/v1/transcriptions/live?id=short").status == 400)
        #expect(await h.request("GET", "/v1/transcriptions/live").status == 400)
        #expect(await h.request("GET", "/v1/transcriptions/live?id=\(Self.id)", auth: false).status == 401)
        let readers = (0..<4).map { _ in watch(h) }
        for (pipe, _) in readers { #expect(await pipe.waitForOutput(containing: "200 OK")) }
        #expect(await h.request("GET", "/v1/transcriptions/live?id=\(Self.id)").status == 503)
        // As a GET it may carry the token in the query.
        let (pipe, task) = h.connect()
        pipe.write("GET /v1/transcriptions/live?id=aaaaaaaaaaaaaaaaaaaa&token=secret HTTP/1.1\r\nHost: t\r\n\r\n")
        #expect(await pipe.waitForOutput(containing: "200 OK"))
        await h.shutdown()
        for (_, task) in readers { await task.value }
        await task.value
    }

    // MARK: The registry

    @Test func theRegistryKeepsAnEndedStreamForItsRetentionTime() async throws {
        let registry = LiveRegistry(retention: .milliseconds(100))
        let stream = try registry.claim(Self.id)
        stream.publish(committed: "one", tentative: "two")
        stream.publish(committed: "one", tentative: "two") // unchanged: not sent again
        let (_, late) = try registry.watch(Self.id)
        // A reader that joins late gets the newest partial first.
        #expect(await late.next(timeout: .seconds(1)) == .frame(LiveRegistry.partialFrame(revision: 1, committed: "one", tentative: "two")))
        // The cleaned text is sent once, and no partial follows it, even to a reader that joins late.
        stream.cleaned("One two.")
        stream.cleaned("Something else.")
        stream.publish(committed: "one two", tentative: "three")
        #expect(await late.next(timeout: .seconds(1)) == .frame(LiveRegistry.cleanedFrame(text: "One two.")))
        let (_, later) = try registry.watch(Self.id)
        #expect(await later.next(timeout: .seconds(1)) == .frame(LiveRegistry.partialFrame(revision: 1, committed: "one", tentative: "two")))
        #expect(await later.next(timeout: .seconds(1)) == .frame(LiveRegistry.cleanedFrame(text: "One two.")))
        stream.finish(.object([("text", .string("One two."))]))
        #expect(await late.next(timeout: .seconds(1)) == .frame(LiveRegistry.finalFrame(.object([("text", .string("One two."))]))))
        #expect(await late.next(timeout: .seconds(1)) == .closed)
        #expect(throws: Never.self) { _ = try registry.claim(Self.id) } // an ended stream's id may be taken again
        let other = "bbbbbbbbbbbbbbbb"
        try registry.claim(other).fail(status: 500, message: "worker failed")
        try await Task.sleep(for: .milliseconds(250))
        // After the retention time, a GET waits for a new stream again.
        let (_, waiting) = try registry.watch(other)
        #expect(await waiting.next(timeout: .milliseconds(20)) == .timeout)
        registry.closeAll()
    }
}
