import FairspokenCore
import Foundation
import Testing
@testable import FairspokenHost

/// Protocol 2's transcription request and answer: request frames, options, the text pipeline
/// that the host runs and the answer's shape.
@Suite("Transcription requests")
struct TranscriptionRequestTests {
    // MARK: Options

    @Test func everyOptionHasItsDocumentedDefault() throws {
        let o = try TranscriptionOptions.parse([:])
        #expect(o == TranscriptionOptions())
        #expect(o.language == "auto" && o.style == .clean && o.cleanup == .all)
        #expect(o.multiline && !o.richText && !o.polish && o.tone == "default" && !o.superMode && o.liveID == nil)
        #expect(!o.fitsEdges)
    }

    @Test func readsEveryField() throws {
        let o = try TranscriptionOptions.parse([
            "language": "de", "vocabularyHints": ["Railway"], "vocabulary": ["Kubernetes"], "vocabularyPacks": ["software-engineering", "unknown-pack"],
            "corrections": [["from": "cube cuddle", "to": "Kubernetes", "wholePhrase": true, "models": ["parakeet-ultra"]]],
            "snippets": [["trigger": "my email", "expansion": "dev@example.com", "enabled": false]],
            "style": "email", "cleanup": ["fillers": false], "app": ["bundleId": "com.apple.mail", "name": "Mail"],
            "format": "email", "multiline": false, "richText": true, "polish": true, "tone": "formal",
            "textBefore": "Hi Sam,", "textAfter": "Thanks", "superMode": true, "liveId": "8f3c0e9a1b2d4c5e",
            "somethingNew": [1, 2, 3],
        ])
        #expect(o.language == "de" && o.vocabularyHints == ["Railway"] && o.vocabulary == ["Kubernetes"])
        #expect(o.corrections == [RequestCorrection(from: "cube cuddle", to: "Kubernetes", wholePhrase: true, models: ["parakeet-ultra"])])
        #expect(o.snippets == [RequestSnippet(trigger: "my email", expansion: "dev@example.com", enabled: false)])
        #expect(o.style == .email)
        #expect(o.cleanup == CleanupSettings(removeFillers: false, fixSelfCorrections: true, spokenCommands: true))
        #expect(o.appBundleID == "com.apple.mail" && o.appName == "Mail" && o.appCategory == nil)
        #expect(o.format == "email" && !o.multiline && o.richText && o.polish && o.tone == "formal")
        #expect(o.textBefore == "Hi Sam," && o.textAfter == "Thanks" && o.superMode && o.liveID == "8f3c0e9a1b2d4c5e")
        #expect(o.fitsEdges)
        // The hints and the terms of the packs that this host knows keep their capitals.
        #expect(o.keptTerms.first == "Railway" && o.keptTerms.contains("GraphQL"))
        // null reads as a field left out.
        #expect(try TranscriptionOptions.parse(["style": NSNull(), "textBefore": NSNull()]) == TranscriptionOptions())
    }

    @Test func wrongTypesAndUnknownValuesAnswer400WithoutQuotingTheRequest() {
        let bad: [[String: Any]] = [
            ["style": "shouting"], ["format": "poem"], ["tone": "angry"], ["app": ["category": "games"]],
            ["language": String(repeating: "x", count: 36)], ["liveId": "short"], ["liveId": "has spaces in it, sixteen+"],
            ["multiline": "yes"], ["vocabulary": "Kubernetes"], ["vocabulary": [1]], ["cleanup": true],
            ["corrections": [["from": "a"]]], ["snippets": [["trigger": 1, "expansion": "x"]]], ["polish": 1],
        ]
        for object in bad {
            #expect(throws: RequestProblem.self) { try TranscriptionOptions.parse(object) }
            do { _ = try TranscriptionOptions.parse(object) } catch {
                #expect(error.status == 400)
                #expect(!error.message.contains("shouting") && !error.message.contains("Kubernetes"))
            }
        }
    }

    @Test func overALimitAnswers413() {
        let long = String(repeating: "a", count: 8001)
        let over: [[String: Any]] = [
            ["vocabulary": Array(repeating: "a", count: 1001)], ["vocabularyHints": [String(repeating: "a", count: 201)]],
            ["vocabularyPacks": Array(repeating: "p", count: 65)],
            ["corrections": Array(repeating: ["from": "a", "to": "b"], count: 2001)], ["corrections": [["from": long, "to": "b"]]],
            ["snippets": Array(repeating: ["trigger": "a", "expansion": "b"], count: 501)], ["snippets": [["trigger": "a", "expansion": long]]],
            ["textBefore": long], ["textAfter": long],
        ]
        for object in over {
            do {
                _ = try TranscriptionOptions.parse(object)
                Issue.record("accepted \(object.keys.sorted())")
            } catch {
                #expect(error.status == 413)
            }
        }
    }

    @Test func liveIDsAreSixteenToSixtyFourSafeCharacters() {
        #expect(TranscriptionOptions.isValidLiveID("abcdefghij-_0123"))
        #expect(TranscriptionOptions.isValidLiveID(String(repeating: "Z", count: 64)))
        #expect(!TranscriptionOptions.isValidLiveID(String(repeating: "Z", count: 65)))
        #expect(!TranscriptionOptions.isValidLiveID("abcdefghij-_012"))
        #expect(!TranscriptionOptions.isValidLiveID("abcdefghij-_012é"))
    }

    // MARK: Frames

    @Test func laterFramesReplaceFieldsButNotTheFirstFramesOwn() throws {
        var frames = RequestFrames()
        try frames.add(Array(#"{"language":"en","style":"email","liveId":"aaaaaaaaaaaaaaaa","vocabularyHints":["Railway"]}"#.utf8), firstOfBody: true)
        try frames.add(Array(#"{"style":"notes","language":"fr","liveId":"bbbbbbbbbbbbbbbb","textBefore":"Hi"}"#.utf8), firstOfBody: false)
        #expect(frames.options.style == .notes)
        #expect(frames.options.textBefore == "Hi")
        #expect(frames.options.language == "en")
        #expect(frames.options.liveID == "aaaaaaaaaaaaaaaa")
        #expect(frames.options.vocabularyHints == ["Railway"])
        // A frame after audio is a later frame, even when it is the first request frame.
        var late = RequestFrames()
        try late.add(Array(#"{"liveId":"cccccccccccccccc","style":"code"}"#.utf8), firstOfBody: false)
        #expect(late.options.liveID == nil && late.options.style == .code)
    }

    @Test func aNinthFrameOrABadOneAnswers400() throws {
        var frames = RequestFrames()
        for _ in 0..<8 { try frames.add(Array("{}".utf8), firstOfBody: frames.count == 0) }
        #expect(throws: RequestProblem.badRequest("A transcription body may carry at most 8 request frames")) {
            try frames.add(Array("{}".utf8), firstOfBody: false)
        }
        var other = RequestFrames()
        #expect(throws: RequestProblem.self) { try other.add(Array("[1]".utf8), firstOfBody: true) }
        #expect(throws: RequestProblem.self) { try other.add(Array(#"{"style":"loud"}"#.utf8), firstOfBody: true) }
    }

    @Test func aBatchBodySplitsIntoItsFrameAndItsWAV() throws {
        let wav = TestAudio.wav(seconds: 0.1)
        let plain = try RequestFrameSplitter.split(wav)
        #expect(plain.options == TranscriptionOptions() && Array(plain.wav) == wav)
        let framed = try RequestFrameSplitter.split(TestFrames.request(#"{"style":"casual"}"#) + wav)
        #expect(framed.options.style == .casual && Array(framed.wav) == wav)
        #expect(throws: RequestProblem.tooLarge("The request frame is larger than 524288 bytes")) {
            try RequestFrameSplitter.split([0, 0, 0, 0] + TestFrames.le32(524_289) + wav)
        }
        // The batch route ignores a liveId, even a malformed one.
        let live = try RequestFrameSplitter.split(TestFrames.request(#"{"liveId":"bad id","style":"notes"}"#) + wav)
        #expect(live.options.liveID == nil && live.options.style == .notes)
        #expect(throws: RequestProblem.badRequest("The request frame ended early")) {
            try RequestFrameSplitter.split([0, 0, 0, 0] + TestFrames.le32(100) + [1, 2])
        }
    }

    // MARK: Pipeline

    @Test func thePipelineCleansLaysOutAndFitsTheEdges() {
        var options = TranscriptionOptions()
        options.language = "en"
        let clean = HostTextPipeline.run(raw: "um so i think we should uh go with the second option", options: options, model: "m")
        #expect(clean.rawText == "um so i think we should uh go with the second option")
        #expect(clean.cleanedText == clean.text)
        #expect(!clean.cleanedText.lowercased().hasPrefix("um"))
        #expect(clean.edits.contains { $0.kind == .filler })
        #expect(clean.steps == ["transcribe", "cleanup"])
        #expect(clean.html == nil)

        options.textBefore = "and then"
        options.textAfter = ", if that works"
        let fitted = HostTextPipeline.run(raw: "we ship it.", options: options, model: "m")
        #expect(fitted.steps == ["transcribe", "cleanup", "edges"])
        #expect(fitted.text == fitToCursor(raw: "we ship it.", text: fitted.cleanedText, before: "and then", after: ", if that works"))

        // An empty textBefore still asks for the edges to be fitted.
        var empty = TranscriptionOptions()
        empty.textBefore = ""
        #expect(HostTextPipeline.run(raw: "we ship it", options: empty, model: "m").steps == ["transcribe", "cleanup", "edges"])

        let nothing = HostTextPipeline.run(raw: "  ", options: options, model: "m")
        #expect(nothing.steps == ["transcribe"] && nothing.text.isEmpty && nothing.cleanedText.isEmpty && nothing.edits.isEmpty)
    }

    @Test func correctionsSnippetsStyleAndRichTextReachThePipeline() {
        var options = TranscriptionOptions()
        options.language = "en"
        options.corrections = [RequestCorrection(from: "cube cuddle", to: "Kubernetes")]
        options.snippets = [RequestSnippet(trigger: "my email", expansion: "dev@example.com")]
        let text = HostTextPipeline.run(raw: "deploy cube cuddle and send it to my email", options: options, model: "m").text
        #expect(text.contains("Kubernetes") && text.contains("dev@example.com"))

        // A correction scoped to another speech model does not apply.
        options.corrections = [RequestCorrection(from: "cube cuddle", to: "Kubernetes", models: ["parakeet-ultra"])]
        #expect(!HostTextPipeline.run(raw: "deploy cube cuddle", options: options, model: "parakeet-tdt-0.6b-v3").text.contains("Kubernetes"))

        var email = TranscriptionOptions()
        email.style = .email
        email.richText = true
        let laidOut = HostTextPipeline.run(raw: "hi sam new paragraph thanks for the notes", options: email, model: "m")
        #expect(laidOut.html != nil)
        email.richText = false
        #expect(HostTextPipeline.run(raw: "hi sam new paragraph thanks for the notes", options: email, model: "m").html == nil)

        var verbatim = TranscriptionOptions()
        verbatim.style = .verbatim
        #expect(HostTextPipeline.run(raw: "um so we go", options: verbatim, model: "m").text.lowercased().contains("um"))
    }

    // MARK: Routes

    @Test func aBatchAnswerHasTheDocumentedShape() async throws {
        let h = Harness()
        h.backend.cannedText = "um so we ship it on friday"
        await h.startWorkers()
        let body = TestFrames.request(["language": "en", "textBefore": "Then"]) + TestAudio.wav(seconds: 1)
        let response = await h.request("POST", "/v1/transcriptions", headers: ["Content-Type": "application/vnd.fairspoken.transcription"], body: body)
        #expect(response.status == 200)
        // The fields come in the documented order.
        let order = ["text", "rawText", "cleanedText", "polishedText", "html", "edits", "steps", "polishFailed", "timings",
                     "durationSeconds", "backend", "model", "serverVersion"].map { response.body.range(of: "\"\($0)\":")?.lowerBound }
        #expect(order.allSatisfy { $0 != nil } && order.compactMap { $0 } == order.compactMap { $0 }.sorted())
        #expect(response.body.hasPrefix(#"{"text":"#))
        let json = response.json
        #expect(json["rawText"] as? String == "um so we ship it on friday")
        #expect(json["polishedText"] is NSNull && json["html"] is NSNull)
        // This host has no polish model, so its polish never fails.
        #expect(json["polishFailed"] as? Bool == false)
        #expect((json["text"] as? String)?.lowercased().hasPrefix("so we ship") == true)
        #expect(json["steps"] as? [String] == ["transcribe", "cleanup", "edges"])
        #expect((json["edits"] as? [[String: Any]])?.first?["kind"] as? String == "filler")
        let timings = try #require(json["timings"] as? [String: Any])
        #expect(Set(timings.keys) == ["queueMs", "transcribeMs", "cleanupMs", "polishMs", "totalMs"])
        #expect(timings["polishMs"] as? Int == 0)
        #expect(json["durationSeconds"] as? Double == 1.0 && json["backend"] as? String == "parakeet")
        #expect(json["model"] as? String == "parakeet-tdt-0.6b-v3" && json["serverVersion"] as? String == "9.9.9-test")

        let badStyle = await h.request("POST", "/v1/transcriptions", body: TestFrames.request(#"{"style":"shouting"}"#) + TestAudio.wav(seconds: 0.2))
        #expect(badStyle.status == 400 && !badStyle.body.contains("shouting"))
        let huge = await h.request("POST", "/v1/transcriptions", body: [0, 0, 0, 0] + TestFrames.le32(600_000) + TestAudio.wav(seconds: 0.2))
        #expect(huge.status == 413)
        // Only one request frame, at the start: a second one is not a WAV file.
        let twice = await h.request("POST", "/v1/transcriptions", body: TestFrames.request("{}") + TestFrames.request("{}") + TestAudio.wav(seconds: 0.2))
        #expect(twice.status == 400)
        await h.shutdown()
    }

    @Test func aSilentDictationAnswersOnlyTheTranscribeStep() async throws {
        let h = Harness()
        h.backend.cannedText = ""
        await h.startWorkers()
        let json = await h.request("POST", "/v1/transcriptions", body: TestAudio.wav(seconds: 0.5)).json
        #expect(json["text"] as? String == "" && json["rawText"] as? String == "" && json["cleanedText"] as? String == "")
        #expect(json["steps"] as? [String] == ["transcribe"])
        await h.shutdown()
    }

    @Test func aStreamTakesItsOptionsFromEveryFrame() async throws {
        let h = Harness()
        h.backend.cannedText = "um we ship it"
        await h.startWorkers()
        var body = [TestFrames.request(["language": "en", "style": "verbatim"])]
        body += streamFrames(seconds: 1)
        // What the client knows at release: the style changed and the text before the cursor.
        body.append(TestFrames.request(["style": "clean", "textBefore": "and", "language": "fr"]))
        let response = await stream(h, body)
        #expect(response?.status == 200)
        let json = response?.json ?? [:]
        #expect(json["rawText"] as? String == "um we ship it")
        #expect((json["text"] as? String)?.hasPrefix("we ship it") == true)
        #expect(json["steps"] as? [String] == ["transcribe", "cleanup", "edges"])

        let nine = await stream(h, Array(repeating: TestFrames.request("{}"), count: 9) + streamFrames(seconds: 0.5))
        #expect(nine?.status == 400)
        let tooLarge = await stream(h, [[0, 0, 0, 0] + TestFrames.le32(600_000)])
        #expect(tooLarge?.status == 413)
        await h.shutdown()
    }

    @Test func polishAnswersTheTidiedTextWithItsEdgesFitted() async throws {
        let h = Harness()
        let ok = await h.request("POST", "/v1/polish", body: Array(#"{"text":"um so i think we should uh go with the second option","language":"en","afterText":", then","appContext":{"tone":"casual"},"unknown":1}"#.utf8))
        #expect(ok.status == 200)
        #expect(ok.json["polished"] as? Bool == false && ok.json["steps"] as? [String] == ["tidy"])
        let text = try #require(ok.json["text"] as? String)
        #expect(!text.lowercased().contains("um ") && !text.hasSuffix("."))
        #expect(await h.request("POST", "/v1/polish", body: Array(#"{"text":""}"#.utf8)).json["text"] as? String == "")
        let bad = await h.request("POST", "/v1/polish", body: Array(#"{"text":"secret words","format":"poem"}"#.utf8))
        #expect(bad.status == 400 && !bad.body.contains("secret"))
        #expect(await h.request("POST", "/v1/polish", body: Array(#"{"text":1}"#.utf8)).status == 400)
        #expect(await h.request("POST", "/v1/polish", body: Array(#"{"nope":1}"#.utf8)).status == 400)
        let long = String(repeating: "a", count: 8001)
        #expect(await h.request("POST", "/v1/polish", body: Array(#"{"text":"\#(long)"}"#.utf8)).status == 413)
        #expect(await h.request("POST", "/v1/polish", body: Array(#"{"text":"a","afterText":"\#(long)"}"#.utf8)).status == 413)
        #expect(await h.request("POST", "/v1/polish", body: Array(#"{"text":"a"}"#.utf8), auth: false).status == 401)
        await h.shutdown()
    }

    // MARK: Helpers

    func streamFrames(seconds: Double, per: Int = 1_600) -> [[UInt8]] {
        let samples = TestAudio.samples(seconds: seconds)
        return stride(from: 0, to: samples.count, by: per).map { TestFrames.audio(16_000, Array(samples[$0..<min($0 + per, samples.count)])) }
    }

    func stream(_ h: Harness, _ frames: [[UInt8]], pace: Duration = .milliseconds(1)) async -> ParsedResponse? {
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
}
