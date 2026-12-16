import AVFoundation
import AppKit
import FairspokenCore
import FairspokenHost
import FairspokenSpeech
import FairspokenWhisper
import Foundation
import Synchronization

/// Headless end-to-end check of a dictation without the microphone or its permission:
///
///   Contents/MacOS/Fairspoken --selftest <file.wav> [--model parakeet-ultra | large-v3-turbo | …] [--host URL --token T]
///
/// 1. Starts the server that the app runs inside itself, privately and with its own settings in
///    a temporary folder, and waits for its model to load.
/// 2. Streams the file to it as a dictation does (`HostStreamSession`, paced at twice real time)
///    while reading its live text, and checks that live text arrived before the answer. Then
///    sends the whole file again as a kept dictation is sent (`POST /v1/transcriptions`).
/// 3. With `--host`: streams the file to that host too, with its live text and `/v1/events`.
///
///   Contents/MacOS/Fairspoken --discover [name | name:port [--password P]]
///
/// Scans the tailnet the way Settings › Find my host does (or probes one typed entry) and
/// prints what answered; with `--password`, pairs with the typed host (nothing is saved).
///
///   Contents/MacOS/Fairspoken --pipeline-demo        (Debug builds only)
///
/// Runs sample transcripts through post-processing (cleanup, corrections, each style's layout)
/// as a dictation into Mail, Slack, Notes and so on would, and prints plain text, HTML and edits.
@MainActor
enum SelfTest {
    static func runIfRequested() -> Bool {
        let args = AppInfo.arguments
        #if DEBUG
        if args.contains("--pipeline-demo") {
            pipelineDemo()
            exit(0)
        }
        #endif
        if let i = args.firstIndex(of: "--discover") {
            let entry = i + 1 < args.count && !args[i + 1].hasPrefix("-") ? args[i + 1] : nil
            let password = args.firstIndex(of: "--password").flatMap { $0 + 1 < args.count ? args[$0 + 1] : nil }
            Task {
                await discover(entry: entry, password: password)
                exit(0)
            }
            return true
        }
        if let i = args.firstIndex(of: "--ax-probe") {
            let delay = i + 1 < args.count ? Int(args[i + 1]) ?? 5 : 5
            Task {
                await axProbe(after: delay)
                exit(0)
            }
            return true
        }
        guard let i = args.firstIndex(of: "--selftest"), i + 1 < args.count else { return false }
        let file = URL(fileURLWithPath: args[i + 1])
        func value(_ flag: String) -> String? {
            args.firstIndex(of: flag).flatMap { $0 + 1 < args.count ? args[$0 + 1] : nil }
        }
        Task {
            await run(file: file, model: value("--model") ?? SpeechModelCatalog.defaultModelID,
                      host: value("--host"), token: value("--token") ?? "")
            exit(0)
        }
        return true
    }

    private static func say(_ s: String) { FileHandle.standardOutput.write(Data((s + "\n").utf8)) }

    #if DEBUG
    /// Sample dictations through the real pipeline, for each style, with the rules a fresh
    /// install has. Nothing is pasted, saved or sent anywhere.
    private static func pipelineDemo() {
        let rules = StyleRules()
        let samples: [(DictationDestination, String)] = [
            (.init(bundleID: "com.apple.mail", appName: "Mail", windowTitle: "Re: Thursday's clinic"),
             "Hi Aoife, um, thanks for sending these on. I've looked at the audit results and we can go through them on Thursday, no wait, Friday at 2 pm. Kind regards, Pádraig."),
            (.init(bundleID: "com.google.Chrome", appName: "Chrome", url: "https://mail.google.com/mail/u/0/?compose=new#inbox"),
             "Dear Mr Byrne, thank you for your letter. New paragraph. Your appointment is confirmed for the 4th at 3 pm, sorry, 4 pm. Many thanks."),
            (.init(bundleID: "com.tinyspeck.slackmacgap", appName: "Slack"),
             "So I was thinking we could, we could move standup to, uh, 10 tomorrow."),
            (.init(bundleID: "com.apple.Notes", appName: "Notes"),
             "Heading: shopping list. Bullet point milk bullet point eggs, bullet point the, the brown bread and"),
            (.init(bundleID: "com.microsoft.Word", appName: "Word"),
             "First, we need to update the consent form. Second, the audit is due on the 12th. Third, the new nurse starts Monday."),
            (.init(bundleID: "com.example.unknown", appName: "Another app"),
             "We need a feature where you can fix a sentence if the user says, where you can fix a sentence if the user says the wrong thing."),
            (.init(bundleID: "com.apple.dt.Xcode", appName: "Xcode"),
             "um the getUserName function should, should return nil when the cache is empty"),
            (.init(bundleID: "com.apple.Terminal", appName: "Terminal"),
             "um git commit dash m fix the build new line"),
            (.init(bundleID: "com.apple.Safari", appName: "Safari", url: "https://example.com/search", isSingleLineField: true),
             "Clinics in Cork, um, open on Saturday new line"),
        ]
        var settings = AppSettings()
        settings.vocabularyHints = ["getUserName"]
        for (destination, raw) in samples {
            let resolution = rules.resolve(destination)
            let start = ContinuousClock.now
            let r = DictationPipeline.process(raw, context: PostProcessContext(settings: settings, appBundleID: destination.bundleID, resolution: resolution))
            let us = (ContinuousClock.now - start) / .microseconds(1)
            say("== \(destination.appName ?? "?")\(destination.host.map { " (\($0))" } ?? ""): \(resolution.style.rawValue), \(resolution.reason), \(Int(us)) µs")
            say("heard: \(raw)")
            say("plain:\n\(r.plainText)")
            if let html = r.html { say("html:  \(html)") }
            say("edits: " + r.edits.map { "\($0.kind.rawValue) \"\($0.removed)\" → \"\($0.inserted.replacingOccurrences(of: "\n", with: "⏎"))\"" }.joined(separator: "; "))
            say("")
        }
    }
    #endif

    private static func discover(entry: String?, password: String?) async {
        let discovery = TailnetDiscovery()
        say("tailscale: \(discovery.locateCLI() ?? "not found")")
        let t = ContinuousClock.now
        do {
            if let entry {
                let host = try await discovery.probe(entry: entry)
                say(String(describing: host))
                if let password {
                    let response = try await HostPairingClient().pair(url: host.url, password: password, clientName: HostFinder.computerName)
                    say("paired: name=\(response.name ?? "?") token=\(response.token.map { "\($0.prefix(4))… (\($0.count) chars)" } ?? "none")")
                }
            } else {
                let status = try await discovery.status()
                let candidates = TailnetDiscovery.candidates(from: status)
                say("probing \(candidates.count) machines: " + candidates.map { "\($0.machine) \($0.urls.map(\.absoluteString))" }.joined(separator: ", "))
                let hosts = await discovery.probe(candidates)
                if hosts.isEmpty { say("no Bark hosts answered") }
                for host in hosts { say(String(describing: host)) }
            }
        } catch {
            say("FAIL: \(error.localizedDescription)")
        }
        say("took \((ContinuousClock.now - t) / .milliseconds(1)) ms, client name “\(HostFinder.computerName)”")
    }

    /// `--ax-probe [seconds]`: waits, then says whether the edit watcher could read the focused
    /// field of the app in front, before and after asking a Chromium-based app for its
    /// accessibility tree. Prints lengths and offsets only, never the text.
    private static func axProbe(after seconds: Int) async {
        say("Accessibility trusted: \(AXIsProcessTrusted())")
        say("Focus a text field in the app to check; reading in \(seconds) s…")
        try? await Task.sleep(for: .seconds(seconds))
        guard let app = NSWorkspace.shared.frontmostApplication, let bundleID = app.bundleIdentifier else {
            say("FAIL: no frontmost app")
            return
        }
        let pid = app.processIdentifier
        let chromium = FieldReader.isChromiumBased(bundleURL: app.bundleURL, bundleID: bundleID)
        say("app: \(bundleID) (Chromium-based: \(chromium))")
        func describe(_ label: String) async {
            let read = await FieldReader.withTimeout(.seconds(2)) { FieldReader.snapshot(pid: pid, bundleID: bundleID) }
            switch read {
            case .success(let field)?:
                say("\(label): readable, \(field.value.utf16.count) UTF-16 units, selection \(field.selectionStart)+\(field.selectionLength)")
            case .failure(let skip)?: say("\(label): not watched (\(skip.rawValue))")
            case nil: say("\(label): timed out")
            }
        }
        await describe("before")
        guard chromium else { return }
        let enabled = await FieldReader.withTimeout { FieldReader.enableManualAccessibility(pid: pid) }
        say("AXManualAccessibility: \(enabled == true ? "set" : "not supported")")
        try? await Task.sleep(for: .seconds(1))
        await describe("after")
    }

    private static func run(file: URL, model requested: String, host: String?, token: String) async {
        guard let samples = try? load16k(file) else { say("FAIL: cannot read \(file.path)"); return }
        let seconds = Double(samples.count) / 16_000
        say(String(format: "audio: %@ (%.2f s)", file.lastPathComponent, seconds))
        let gate = RecordingGate.evaluate(AudioStats(samples: samples, sampleRate: 16_000))
        say("gate: \(gate)")
        let model = SpeechModelCatalog.resolve(requested).id

        // This Mac's server, as the app starts it, with its settings in a temporary folder.
        if !SpeechModels.isInstalled(model) {
            say("downloading \(model)…")
            do {
                try await SpeechModels.download(model) { stage in
                    if case .downloading(let f) = stage, Int(f * 100) % 10 == 0 { print("download \(Int(f * 100))%") }
                }
            } catch {
                say("FAIL download: \(error.localizedDescription)")
                return
            }
        }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("bark-selftest-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let configURL = folder.appendingPathComponent("host-config.json")
        var config = HostConfiguration()
        config.workerCount = 1
        config.workerModels = [model]
        config.queueCapacity = 4
        let embedded: EmbeddedHost
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try HostConfigurationStore.save(config, to: configURL)
            embedded = try await EmbeddedHost.start(configURL: configURL, sharing: false, backend: ThisMacSpeech.backend(),
                                                    serverVersion: AppInfo.version)
        } catch {
            say("FAIL server: \(error.localizedDescription)")
            return
        }
        say("server: listening at \(embedded.baseURL.absoluteString) (private, with its own token)")
        let t0 = ContinuousClock.now
        guard await waitForModel(model, on: embedded.runtime, limit: .seconds(600)) else {
            await embedded.stop()
            return
        }
        say(String(format: "server: %@ loaded in %.0f ms", model, (ContinuousClock.now - t0) / .milliseconds(1)))
        let thisMac = TranscriptionServer(baseURL: embedded.baseURL, token: embedded.token, placement: .neuralEngine)
        for run in 1...2 {
            await dictate(samples, to: thisMac, label: "this Mac, run \(run)")
        }
        do {
            let wav = WAVFile.encode(PCM.int16(from: samples), sampleRate: 16_000)
            let t = ContinuousClock.now
            let out = try await RemoteBatchClient(server: thisMac, request: request(liveID: nil)).transcribe(wav: wav, timeout: .seconds(60))
            say(String(format: "this Mac, whole file again: %.0f ms (model %d ms): %@", (ContinuousClock.now - t) / .milliseconds(1),
                       out.answer.timings.transcribeMs, out.text))
        } catch {
            say("FAIL whole file: \(error.localizedDescription)")
        }
        await embedded.stop()

        // A host on the network, with the events that it sends while it works.
        guard let host else { return }
        do {
            let base = try RemoteURLPolicy.validateBaseURL(host)
            let health = try await HostHealthClient.health(baseURL: host, token: token)
            say("host: health ok=\(health.ok) backend=\(health.backend) version=\(health.serverVersion ?? "?")")
            let events = Task.detached { await watchEvents(base: base, token: token, seconds: 3 + seconds / 2 + 10) }
            try? await Task.sleep(for: .milliseconds(400))
            await dictate(samples, to: TranscriptionServer(baseURL: base, token: token, placement: .remoteHost), label: "host")
            let seen = await events.value
            say("events: " + seen.joined(separator: ", "))
        } catch {
            say("FAIL host: \(error.localizedDescription)")
        }
    }

    /// The request that a dictation into TextEdit sends, with two vocabulary terms.
    private static func request(liveID: String?) -> TranscriptionRequest {
        var settings = AppSettings()
        settings.vocabularyHints = ["X-ray", "Parakeet"]
        let destination = DictationDestination(bundleID: "com.apple.TextEdit", appName: "TextEdit")
        return TranscriptionRequest.dictation(settings: settings, resolution: StyleRules().resolve(destination),
                                              destination: destination, liveID: liveID)
    }

    /// Streams `samples` to `server` at twice real time as a dictation does, reading its live
    /// text, and reports the live text and the answer.
    private static func dictate(_ samples: [Float], to server: TranscriptionServer, label: String) async {
        let liveID = TranscriptionRequest.newLiveID()
        let partials = Seen()
        let live = Task.detached {
            await LiveTextReader.read(server: server, liveID: liveID) { event in
                if let text = event.text { partials.add(text) }
            }
        }
        let session = HostStreamSession(server: server, request: request(liveID: liveID), timeoutSeconds: 60)
        let chunk = 1_600
        var i = 0
        let t = ContinuousClock.now
        while i < samples.count {
            session.append(Array(samples[i..<min(i + chunk, samples.count)]))
            i += chunk
            // 100 ms of audio every 50 ms: twice real time.
            try? await Task.sleep(for: .milliseconds(50))
        }
        let released = ContinuousClock.now
        let heardBeforeRelease = partials.all.count
        do {
            let out = try await session.finish(final: nil)
            let answered = ContinuousClock.now
            // The live text's last events may still be on their way.
            try? await Task.sleep(for: .milliseconds(300))
            live.cancel()
            let seen = partials.all
            say(String(format: "%@: streamed in %.0f ms, release to text %.0f ms (model %d ms, cleanup %d ms), %@ %@",
                       label, (released - t) / .milliseconds(1), (answered - released) / .milliseconds(1),
                       out.answer.timings.transcribeMs, out.answer.timings.cleanupMs, out.backend, out.model))
            say("\(label): heard \"\(out.answer.rawText)\"")
            say("\(label): text \"\(out.text)\"")
            if seen.isEmpty {
                say("FAIL \(label): no live text arrived")
            } else {
                say("\(label): live text: \(seen.count) updates, \(heardBeforeRelease) before release, last \"\(seen.last ?? "")\"")
            }
        } catch {
            live.cancel()
            say("FAIL \(label): \(error.localizedDescription)")
        }
    }

    /// Waits until a worker has `model` loaded, saying why if it can't.
    private static func waitForModel(_ model: String, on runtime: HostRuntime, limit: Duration) async -> Bool {
        let deadline = ContinuousClock.now + limit
        while ContinuousClock.now < deadline {
            if let stats = try? JSONDecoder().decode(HostStats.self, from: Data(runtime.statsJSON().serialized.utf8)) {
                if stats.workers.contains(where: { $0.loadedModel == model && $0.state == "idle" }) { return true }
                if let failed = stats.workers.first(where: { $0.state == "model-unavailable" && $0.lastError != nil }) {
                    say("FAIL server: \(failed.lastError ?? "")")
                    return false
                }
            }
            try? await Task.sleep(for: .milliseconds(200))
        }
        say("FAIL server: the model didn't load in time")
        return false
    }

    nonisolated private static func watchEvents(base: URL, token: String, seconds: Double) async -> [String] {
        var request = URLRequest(url: RemoteURLPolicy.endpoint(base, RemoteProtocol.eventsPath))
        for (k, v) in RemoteProtocol.authHeaders(token: token) { request.setValue(v, forHTTPHeaderField: k) }
        var seen: [String] = []
        let deadline = ContinuousClock.now + .seconds(seconds)
        do {
            let (bytes, response) = try await URLSession.shared.bytes(for: request)
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            guard status == 200 else { return ["HTTP \(status) (would fall back to polling)"] }
            var parser = SSEParser()
            var state = HostLiveState()
            for try await byte in bytes {
                if ContinuousClock.now > deadline { break }
                guard case .event(let e)? = parser.push(byte) else { continue }
                let event = try HostEvent.decode(e)
                state.apply(event)
                seen.append(e.type)
                if case .jobCompleted = event { break }
            }
            seen.append("state: \(state.workers.count) workers, \(state.models.count) models, served \(state.totalTranscriptions)")
        } catch {
            seen.append("error: \(error.localizedDescription)")
        }
        return seen
    }

    static func load16k(_ url: URL) throws -> [Float] {
        let file = try AVAudioFile(forReading: url)
        let target = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false)!
        let input = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length))!
        try file.read(into: input)
        guard let converter = AVAudioConverter(from: file.processingFormat, to: target) else { return [] }
        let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: AVAudioFrameCount(Double(file.length) * 16_000 / file.processingFormat.sampleRate + 1024))!
        let feed = OneShot(input)
        _ = converter.convert(to: out, error: nil) { _, status in
            guard let buffer = feed.take() else { status.pointee = .endOfStream; return nil }
            status.pointee = .haveData
            return buffer
        }
        return Array(UnsafeBufferPointer(start: out.floatChannelData![0], count: Int(out.frameLength)))
    }
}

/// The live text that arrived, in order.
nonisolated private final class Seen: Sendable {
    private let items = Mutex<[String]>([])
    func add(_ text: String) { items.withLock { $0.append(text) } }
    var all: [String] { items.withLock { $0 } }
}

/// Converter input handed over once (the converter calls back synchronously).
nonisolated private final class OneShot: @unchecked Sendable {
    private var buffer: AVAudioPCMBuffer?
    init(_ buffer: AVAudioPCMBuffer) { self.buffer = buffer }
    func take() -> AVAudioPCMBuffer? { defer { buffer = nil }; return buffer }
}
