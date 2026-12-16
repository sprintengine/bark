#if DEBUG
import AppKit
import FairspokenCore

/// Dev-only `--dictate-file <file.wav> [--paste]`: one real dictation through the dictation
/// controller and the pill, with the file played as the microphone in real time. It needs no
/// microphone permission. The live text that the pill shows and the text at the end are printed,
/// then the app quits.
///
/// Without `--paste` the text is printed rather than pasted or copied, so nothing reaches the
/// app in front or the clipboard. With `--paste` it is delivered as any dictation is, into the
/// app in front when Accessibility allows it.
@MainActor
enum DictateFile {
    static func run(model: AppModel, file: URL) {
        let paste = AppInfo.arguments.contains("--paste")
        let say: @Sendable (String) -> Void = { s in
            print(s)
            fflush(stdout)
        }
        guard let samples = try? SelfTest.load16k(file), !samples.isEmpty else {
            say("FAIL: cannot read \(file.path)")
            exit(1)
        }
        say(String(format: "audio: %@ (%.2f s), played in real time", file.lastPathComponent, Double(samples.count) / 16_000))
        let dictation = model.dictation
        let started = ContinuousClock.now
        let elapsed: @Sendable () -> String = { String(format: "%6.2f s", Double((ContinuousClock.now - started) / .milliseconds(10)) / 100) }
        dictation.capture.debugFeed = samples
        dictation.capture.onFeedEnded = {
            Task { @MainActor in
                say("\(elapsed())  the file ended; releasing")
                dictation.stop()
            }
        }
        dictation.onLiveText = { text in say("\(elapsed())  live: \(text)") }
        if !paste { dictation.debugDeliver = { text in say("\(elapsed())  final text (not pasted): \(text)") } }
        dictation.onDelivered = { text, delivery in
            say("\(elapsed())  delivered (\(delivery.label)): \(text)")
        }
        Task {
            // The server must be running and its model loaded, as for a first dictation.
            let deadline = ContinuousClock.now + .seconds(900)
            while ContinuousClock.now < deadline, model.server.server == nil || !model.models.engineState.isReady {
                if case .failed(let why) = model.server.state { say("FAIL: \(why)"); exit(1) }
                if case .failed(let why) = model.models.engineState { say("FAIL: \(why)"); exit(1) }
                try? await Task.sleep(for: .milliseconds(250))
            }
            guard let server = model.server.server, model.models.engineState.isReady else {
                say("FAIL: the model didn't load in time")
                exit(1)
            }
            say("server: \(server.baseURL.absoluteString), model \(model.models.activeModelID) ready after \(elapsed())")
            let s = model.settings.settings
            say("dictating to \(s.transcriptionLocation == .remoteHost ? "the chosen host" : "this Mac's server"), "
                + "text while speaking \(s.showTextWhileSpeaking ? "on" : "off"), Accessibility \(AXIsProcessTrusted() ? "on" : "off"), "
                + "app in front: \(NSWorkspace.shared.frontmostApplication?.localizedName ?? "none")")
            dictation.toggleFromUI()
            var last = dictation.phase
            say("\(elapsed())  \(last.label)")
            while ContinuousClock.now < deadline {
                let phase = dictation.phase
                if phase != last {
                    say("\(elapsed())  \(phase.label)\(transcribingNote(dictation))")
                    if case .failed(let message) = phase { say("FAIL: \(message)"); break }
                    if case .done = phase { break }
                    if phase == .idle, !last.isActive { break }
                    last = phase
                }
                try? await Task.sleep(for: .milliseconds(20))
            }
            try? await Task.sleep(for: .seconds(1))
            NSApp.terminate(nil)
        }
    }

    private static func transcribingNote(_ dictation: DictationController) -> String {
        dictation.transcribingNote.map { " (\($0))" } ?? ""
    }
}
#endif
