import Foundation
import Testing
@testable import FairspokenCore

/// The pieces that make the app a client of a transcription server: the request that it builds
/// from the person's settings and the destination, the rule that decides where audio may go,
/// and the sharing setting.
@Suite("Thin client")
struct ThinClientTests {
    static let thisMac = TranscriptionServer(baseURL: URL(string: "http://127.0.0.1:48173")!, token: "local", placement: .neuralEngine)

    func settings() -> AppSettings {
        var s = AppSettings()
        s.language = "en"
        s.vocabularyHints = ["Kubernetes", "  ", String(repeating: "x", count: 201)]
        s.enabledPacks = ["software-engineering"]
        var correction = TranscriptCorrection()
        correction.from = "cube cuddle"
        correction.to = "Kubernetes"
        correction.models = ["parakeet-ultra"]
        s.transcriptCorrections = [correction]
        var snippet = Snippet()
        snippet.trigger = "my email"
        snippet.expansion = "dev@example.com"
        s.snippets = [snippet]
        s.cleanupFillers = false
        return s
    }

    // MARK: The request

    @Test func theFirstFrameCarriesThePersonsSettingsAndTheDestination() throws {
        let s = settings()
        let mail = DictationDestination(bundleID: "com.apple.mail", appName: "Mail")
        let resolution = s.styleRules.resolve(mail)
        let r = TranscriptionRequest.dictation(settings: s, resolution: resolution, destination: mail, liveID: "abcdefghijklmnop0123")
        #expect(r.language == "en")
        // Blank terms and terms over the protocol's limit are left out.
        #expect(r.vocabulary == ["Kubernetes"] && r.vocabularyHints == ["Kubernetes"])
        #expect(r.vocabularyPacks == ["software-engineering"])
        #expect(r.corrections == [.init(from: "cube cuddle", to: "Kubernetes", caseSensitive: false, wholePhrase: true,
                                        models: ["parakeet-ultra"], enabled: true)])
        #expect(r.snippets == [.init(trigger: "my email", expansion: "dev@example.com", enabled: true)])
        #expect(r.style == "email")
        #expect(r.cleanup == .init(fillers: false, selfCorrections: true, spokenCommands: true))
        #expect(r.app == .init(bundleId: "com.apple.mail", name: "Mail", category: "email"))
        #expect(r.multiline == true && r.richText == true)
        #expect(r.liveId == "abcdefghijklmnop0123" && r.textBefore == nil)
        #expect(r.withoutLiveID.liveId == nil)

        // The frame is a zero, the JSON's length and the JSON.
        let frame = r.frame()
        #expect(frame.prefix(4) == Data([0, 0, 0, 0]))
        let length = Int(frame[4]) | Int(frame[5]) << 8 | Int(frame[6]) << 16 | Int(frame[7]) << 24
        #expect(frame.count == 8 + length)
        let json = try #require(try JSONSerialization.jsonObject(with: frame.subdata(in: 8..<frame.count)) as? [String: Any])
        #expect(json["style"] as? String == "email" && json["liveId"] as? String == "abcdefghijklmnop0123")
        // Fields left out are not sent as null, so a later frame never clears them.
        #expect(json["textBefore"] == nil)
        // The settings that belong to the server never travel with a dictation.
        #expect(json["model"] == nil && json["voiceActivityDetection"] == nil)
    }

    @Test func correctionsAndSnippetsStayHomeWithPostProcessingOff() {
        var s = settings()
        s.postProcess = false
        let r = TranscriptionRequest.dictation(settings: s, resolution: s.styleRules.resolve(DictationDestination()), destination: nil)
        #expect(r.corrections == [] && r.snippets == [] && r.app == nil)
    }

    @Test func aTerminalAndASingleLineFieldAreSaidSo() {
        let s = AppSettings()
        let terminal = DictationDestination(bundleID: "com.apple.Terminal", appName: "Terminal")
        let t = TranscriptionRequest.destination(resolution: s.styleRules.resolve(terminal), destination: terminal, settings: s)
        #expect(t.app?.category == "terminal" && t.style == "verbatim" && t.multiline == false && t.richText == false)
        let search = DictationDestination(bundleID: "com.apple.Safari", appName: "Safari", url: "https://example.com/search",
                                          isSingleLineField: true)
        let f = TranscriptionRequest.destination(resolution: s.styleRules.resolve(search), destination: search, settings: s)
        #expect(f.multiline == false)
    }

    @Test func theFinalFrameReplacesWhatChangedAndKeepsTheRest() {
        let s = settings()
        let slack = DictationDestination(bundleID: "com.tinyspeck.slackmacgap", appName: "Slack")
        let first = TranscriptionRequest.dictation(settings: s, resolution: s.styleRules.resolve(slack), destination: slack,
                                                   liveID: "abcdefghijklmnop0123")
        // Notes chosen on the pill, and the text around the cursor read from the field.
        let final = TranscriptionRequest.destination(resolution: s.styleRules.resolve(slack, override: .notes), destination: slack,
                                                     settings: s, context: CursorContext(textBefore: "Hi Sam, ", textAfter: ""))
        #expect(final.language == nil && final.vocabulary == nil && final.liveId == nil)
        let merged = final.merged(over: first)
        #expect(merged.style == "notes" && merged.textBefore == "Hi Sam, " && merged.textAfter == "")
        #expect(merged.vocabulary == ["Kubernetes"] && merged.liveId == "abcdefghijklmnop0123")
    }

    @Test func liveIDsAreLongRandomAndWellFormed() {
        let a = TranscriptionRequest.newLiveID()
        let b = TranscriptionRequest.newLiveID()
        #expect(a != b && a.count == 32 && a.allSatisfy { $0.isLetter || $0.isNumber })
    }

    // MARK: The text around the cursor

    @Test func theCursorContextSplitsAtTheSelection() throws {
        // "Dear Sam, [selected] thanks" with the selection replaced by the dictation.
        let value = "Dear Sam, OLD thanks"
        let c = try #require(CursorContext(value: value, selectionStart: 10, selectionLength: 3))
        #expect(c.textBefore == "Dear Sam, " && c.textAfter == " thanks")
        // UTF-16 offsets, as Accessibility gives them: an emoji is two units.
        let emoji = try #require(CursorContext(value: "👋 hi", selectionStart: 2, selectionLength: 0))
        #expect(emoji.textBefore == "👋" && emoji.textAfter == " hi")
        #expect(CursorContext(value: "short", selectionStart: 4, selectionLength: 9) == nil)
        let long = String(repeating: "a", count: 1000)
        let capped = try #require(CursorContext(value: long + long, selectionStart: 1000, selectionLength: 0, limit: 10))
        #expect(capped.textBefore.count == 10 && capped.textAfter.count == 10)
    }

    // MARK: Where audio may go

    @Test func thisMacIsTheDefaultServer() throws {
        let chosen = try ServerRouting.chosen(settings: AppSettings(), remoteToken: "", thisMac: Self.thisMac)
        #expect(chosen == Self.thisMac && chosen.isThisMac)
        #expect(throws: RemoteTranscriptionError.self) { try ServerRouting.chosen(settings: AppSettings(), remoteToken: "", thisMac: nil) }
    }

    @Test func aHostIsUsedOnlyWhenChosen() throws {
        var s = AppSettings()
        s.remoteUrl = "http://build-box.tail1234.ts.net:48173"
        // An address saved but not chosen is never used.
        #expect(try ServerRouting.chosen(settings: s, remoteToken: "t", thisMac: Self.thisMac) == Self.thisMac)
        s.transcriptionLocation = .remoteHost
        let host = try ServerRouting.chosen(settings: s, remoteToken: "t", thisMac: Self.thisMac)
        #expect(host.placement == .remoteHost && host.token == "t" && host.baseURL.host() == "build-box.tail1234.ts.net")
        s.remoteUrl = "http://203.0.113.9:48173"
        #expect(throws: RemoteURLPolicy.ValidationError.self) { try ServerRouting.chosen(settings: s, remoteToken: "t", thisMac: Self.thisMac) }
    }

    @Test func audioNeverMovesFromThisMacToAnotherMachine() {
        let host = TranscriptionServer(baseURL: URL(string: "http://build-box.tail1234.ts.net:48173")!, token: "t", placement: .remoteHost)
        // A chosen host that fails may fall back to this Mac's own server…
        #expect(ServerRouting.fallback(for: host, thisMac: Self.thisMac) == Self.thisMac)
        // …but a dictation on this Mac has nowhere else to go,
        #expect(ServerRouting.fallback(for: Self.thisMac, thisMac: Self.thisMac) == nil)
        // and nothing that isn't this Mac's own server is ever a fallback.
        #expect(ServerRouting.fallback(for: host, thisMac: host) == nil)
        #expect(ServerRouting.fallback(for: host, thisMac: nil) == nil)
    }

    // MARK: The answer

    @Test func historyKeepsTheAnswerAsTheServerMadeIt() {
        let answer = HostAnswer(text: "Can we meet at ten?", rawText: "um can we meet at ten",
                                edits: [CleanupEdit(kind: .filler, removed: "um", inserted: "")],
                                timings: HostAnswer.Timings(queueMs: 2, transcribeMs: 81, cleanupMs: 3, totalMs: 90),
                                durationSeconds: 2.4, backend: "whisper", model: "large-v3-turbo")
        let style = StyleRules().resolve(DictationDestination(bundleID: "com.apple.mail", appName: "Mail"))
        let entry = TranscriptHistoryItem(TranscriptionOutput(answer: answer, placement: .remoteHost, roundTripMs: 140),
                                          id: "transcript-1", createdAt: 1, durationSeconds: 2.4, appName: "Mail",
                                          appBundleId: "com.apple.mail", style: style, roundTripMs: 140, totalMs: 190)
        #expect(entry.text == "Can we meet at ten?")
        #expect(entry.rawText == "um can we meet at ten")
        #expect(entry.cleanupEdits == answer.edits)
        #expect(entry.style == style.style.rawValue && entry.styleReason == style.reason)
        #expect(entry.timings == DictationTimings(transcribeMs: 140, speechModelMs: 81, totalMs: 190))
        #expect(entry.cleanupMs == 3)
        #expect(entry.model == "large-v3-turbo" && entry.backend == "whisper" && entry.location == "remote-host")
        let local = TranscriptHistoryItem(TranscriptionOutput(answer: answer, placement: .neuralEngine), id: "t", createdAt: 1,
                                          durationSeconds: 1, appName: nil, appBundleId: nil, style: style, roundTripMs: 0, totalMs: 0)
        #expect(local.location == "local")
    }

    // MARK: Sharing

    @Test func sharingThisMacsServerIsOnByDefaultAndKept() throws {
        #expect(AppSettings().shareThisMacServer)
        var s = AppSettings()
        s.shareThisMacServer = false
        let decoded = try JSONDecoder().decode(AppSettings.self, from: JSONEncoder().encode(s))
        #expect(!decoded.shareThisMacServer)
        // An older file without the key shares.
        #expect(try JSONDecoder().decode(AppSettings.self, from: Data("{}".utf8)).shareThisMacServer)
    }

    @Test func sharingWithMyDevicesIsOffByDefaultAndKept() throws {
        #expect(!AppSettings().shareWithMyDevices)
        var s = AppSettings()
        s.shareWithMyDevices = true
        #expect(try JSONDecoder().decode(AppSettings.self, from: JSONEncoder().encode(s)).shareWithMyDevices)
        #expect(try !JSONDecoder().decode(AppSettings.self, from: Data("{}".utf8)).shareWithMyDevices)
    }

    @Test func tailnetAddressesAreTheSharedAddressSpace() {
        #expect(TailnetAddress.isTailnet("100.64.0.1") && TailnetAddress.isTailnet("100.127.255.254"))
        #expect(!TailnetAddress.isTailnet("100.128.0.1") && !TailnetAddress.isTailnet("100.63.0.1"))
        #expect(!TailnetAddress.isTailnet("192.168.1.20") && !TailnetAddress.isTailnet("100.64.0") && !TailnetAddress.isTailnet("100..1.2"))
    }
}
