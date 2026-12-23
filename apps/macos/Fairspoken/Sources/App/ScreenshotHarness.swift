import FairspokenUI
import FairspokenUpdates
import AppKit
import FairspokenCore
import SwiftUI

/// `--screenshots <dir>`: renders the real windows (demo data)
/// in light and dark (the painted themes, or the plain ones with `--plain`), captures each window's own pixels and quits. `--screenshots <dir> --updates`
/// captures the update UI instead: every update state, the toast and Settings › Updates; `--speed-test` captures
/// Home's time saved before and after a test, and every step of the test (sample runs, nothing recorded). Capturing our *own*
/// windows needs no Screen Recording permission, so this works from the command line.
@MainActor
final class ScreenshotHarness {
    private let model: AppModel
    private let windows: WindowCoordinator
    private let output: URL
    private var showcaseWindow: NSWindow?
    private let statusItem: StatusItemController?

    init(model: AppModel, windows: WindowCoordinator, statusItem: StatusItemController? = nil, output: URL) {
        self.model = model
        self.windows = windows
        self.statusItem = statusItem
        self.output = output
    }

    /// The painted themes are "light" and "dark"; `--plain` captures the plain ones instead.
    private static var themes: [(String, Theme)] {
        AppInfo.arguments.contains("--plain") ? [("plain-light", .light), ("plain-dark", .dark)]
            : [("light", .barkLight), ("dark", .barkDark)]
    }

    func run() {
        try? FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        AppWindow.appearsActive = true
        Self.drawAsActiveApp()
        // Every shot shows the sidebar unless it says otherwise.
        model.sidebarVisible = true
        NSApp.setActivationPolicy(.regular)
        Task {
            windows.showDashboard(.home)
            // Activation is cooperative on macOS 14+; keep asking until we're frontmost so
            // windows render in their active state.
            for _ in 0..<40 where !NSApp.isActive {
                NSApp.activate()
                // Dev-only: the cooperative API can't take focus from a terminal; the legacy
                // call still can. Invoked dynamically to keep the build warning-free.
                _ = NSApp.perform(NSSelectorFromString("activateIgnoringOtherApps:"), with: true as NSNumber)
                try? await Task.sleep(for: .milliseconds(100))
            }
            try? await Task.sleep(for: .seconds(1))
            if AppInfo.arguments.contains("--updates") {
                await updateShots()
                NSApp.terminate(nil)
                return
            }
            // No server runs for screenshots: the model and this Mac's server read as ready.
            model.models.showcaseReady()
            model.server.showcaseRunning()
            if AppInfo.arguments.contains("--speed-test") {
                for (name, theme) in Self.themes {
                    model.appearance.showcase(theme)
                    await speedTestShots(suffix: name)
                }
                NSApp.terminate(nil)
                return
            }
            for (name, theme) in Self.themes {
                model.appearance.showcase(theme)
                // `--stage3`: the pill, the menu-bar menu and the palette, for quick review.
                if AppInfo.arguments.contains("--stage3") {
                    await pillShots(suffix: name)
                    await menuBarShots(suffix: name)
                    await paletteShots(suffix: name)
                    continue
                }
                // `--pill-only`: just the recording pill, for quick review of its states.
                if !AppInfo.arguments.contains("--pill-only") {
                    await dashboardShots(suffix: name)
                    // `--dashboard-only`: the main window alone, for quick review of the shell.
                    if !AppInfo.arguments.contains("--dashboard-only") { await onboardingShots(suffix: name) }
                }
                if !AppInfo.arguments.contains("--dashboard-only") {
                    await pillShots(suffix: name)
                    await menuBarShots(suffix: name)
                }
                if !AppInfo.arguments.contains("--pill-only") { await paletteShots(suffix: name) }
            }
            NSApp.terminate(nil)
        }
    }

    private func dashboardShots(suffix: String) async {
        windows.showDashboard(.home)
        // One size for every shot, whatever the window was last left at.
        windows.dashboard?.setContentSize(NSSize(width: 1180, height: 800))
        model.dictation.showcase(.idle, inAppResult: .init(
            text: "Please book a follow-up appointment in ten days and request a chest X-ray.",
            words: 14, delivery: .shownInApp, latencyMs: 74, placement: .neuralEngine))
        for section in AppModel.Section.allCases {
            windows.showDashboard(section)
            if section == .settings { model.settingsTab = .general }
            try? await Task.sleep(for: .milliseconds(1600))
            await freshFrame()
            if let window = windows.dashboard { await capture(window, as: "\(section.rawValue)-\(suffix)") }
        }
        await dictationShots(suffix: suffix)
        await modelLinkShots(suffix: suffix)
        // Home's lower half: the recent dictations, the speech engine and the speed test.
        windows.showDashboard(.home)
        try? await Task.sleep(for: .milliseconds(1200))
        await captureScrolledToBottom(as: "home-lower-\(suffix)")
        // Home while listening: the level and the words so far in the dictate bar.
        windows.showDashboard(.home)
        model.dictation.showcase(.listening(since: Date().addingTimeInterval(-7)),
                                 liveText: "Can we move the Thursday practice meeting to")
        let feeder = feedLevels(into: model.dictation.meter)
        try? await Task.sleep(for: .milliseconds(1400))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "home-listening-\(suffix)") }
        feeder.cancel()
        model.dictation.showcase(.idle)
        // The sidebar collapsed, through the action View › Hide Sidebar (⌃⌘S) sends.
        NSApp.sendAction(#selector(DashboardWindow.toggleDashboardSidebar(_:)), to: windows.dashboard, from: nil)
        try? await Task.sleep(for: .milliseconds(900))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "home-sidebar-hidden-\(suffix)") }
        model.sidebarVisible = true
        // Before the first dictation.
        model.history.showcaseEmpty(true)
        model.dictation.showcaseClearResult()
        try? await Task.sleep(for: .milliseconds(900))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "home-first-use-\(suffix)") }
        model.history.showcaseEmpty(false)
        // `--small-windows`: Home and Models at the smallest window size, for layout review.
        if AppInfo.arguments.contains("--small-windows") {
            windows.dashboard?.setContentSize(NSSize(width: 960, height: 640))
            for section in [AppModel.Section.home, .models, .settings] {
                windows.showDashboard(section)
                try? await Task.sleep(for: .milliseconds(1000))
                await freshFrame()
                if let window = windows.dashboard { await capture(window, as: "small-\(section.rawValue)-\(suffix)") }
            }
            windows.dashboard?.setContentSize(NSSize(width: 1180, height: 800))
        }
        await settingsShots(suffix: suffix)
        windows.dashboard?.orderOut(nil)
    }

    /// The thread list and the dictation view: an email with cleanup edits, code, a note, a
    /// clipboard fallback, one kept before cleanup was recorded and one run on Bark Server; then
    /// the list searched, and filtered to notes.
    private func dictationShots(suffix: String) async {
        model.history.showcase(DemoHistory.items())
        windows.showDashboard(.home)
        // Home with a row under the pointer: copy in place of the time.
        model.showcaseHoveredRow = "demo-1"
        try? await Task.sleep(for: .milliseconds(900))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "home-row-hover-\(suffix)") }
        model.showcaseHoveredRow = nil
        let shots: [(String, String)] = [("demo-0", "email"), ("demo-2", "code"), ("demo-3", "clipboard"),
                                         ("demo-4", "server"), ("demo-5", "note"), ("demo-10", "before-cleanup"),
                                         ("demo-9", "slow")]
        for (id, name) in shots {
            model.open(dictation: id)
            try? await Task.sleep(for: .milliseconds(1000))
            await freshFrame()
            if let window = windows.dashboard { await capture(window, as: "dictation-\(name)-\(suffix)") }
            if name == "slow" {
                // Resting on the timeline's speech-model step.
                model.showcaseTimelineStep = DictationTimeline.Kind.speechModel.rawValue
                model.open(dictation: nil)
                model.open(dictation: id)
                try? await Task.sleep(for: .milliseconds(800))
                await freshFrame()
                if let window = windows.dashboard { await capture(window, as: "dictation-slow-hover-\(suffix)") }
                model.showcaseTimelineStep = nil
            }
        }
        // Restyled from the actions card: the Slack message as Clean, by the real formatter.
        if let slack = model.history.item("demo-1") {
            model.restyle(slack, as: .clean)
            model.open(dictation: "demo-1")
            try? await Task.sleep(for: .milliseconds(1000))
            await freshFrame()
            if let window = windows.dashboard { await capture(window, as: "dictation-restyled-\(suffix)") }
            model.history.showcase(DemoHistory.items())
        }
        // The changes folded away.
        model.open(dictation: "demo-0")
        UserDefaults.standard.set(false, forKey: "DictationChangesShown")
        try? await Task.sleep(for: .milliseconds(900))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "dictation-folded-\(suffix)") }
        UserDefaults.standard.set(true, forKey: "DictationChangesShown")
        // The actions card hidden from the top bar.
        UserDefaults.standard.set(true, forKey: "DictationPanelHidden")
        try? await Task.sleep(for: .milliseconds(900))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "dictation-no-panel-\(suffix)") }
        UserDefaults.standard.set(false, forKey: "DictationPanelHidden")
        // Search and filter.
        model.open(dictation: nil)
        model.historyQuery = "quote"
        try? await Task.sleep(for: .milliseconds(900))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "sidebar-search-\(suffix)") }
        model.historyQuery = ""
        model.historyFilter = .notes
        try? await Task.sleep(for: .milliseconds(900))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "sidebar-notes-\(suffix)") }
        model.historyFilter = .all
        model.open(dictation: nil)
    }

    /// Every settings page, the search, App styles with a preview open and its add sheet, and
    /// Transcription with Bark Server chosen. Screenshot settings are never saved.
    private func settingsShots(suffix: String) async {
        model.history.showcase(DemoHistory.items())
        // Entries learned from corrections beside the user's own, and a few style rules.
        model.settings.update { s in
            for term in ["Beaumont", "Niamh"] where !s.vocabularyHints.contains(term) {
                s.vocabularyHints.append(term)
                if term == "Niamh" { s.learnedVocabularyHints.append(term) }
            }
            if !s.transcriptCorrections.contains(where: { $0.from == "cloud code" }) {
                s.transcriptCorrections.append(TranscriptCorrection(from: "h b a one c", to: "HbA1c"))
                s.transcriptCorrections.append(TranscriptCorrection(from: "cloud code", to: "Claude Code", origin: .learned,
                                                                    models: ["parakeet-tdt-0.6b-v3"]))
            }
            s.styleRules = StyleRules()
            s.styleRules.setApp("com.apple.MobileSMS", appName: "Messages", style: .clean)
            s.styleRules.setSite("docs.google.com", style: .document)
        }
        func shoot(_ tab: SettingsView.Tab, as name: String, query: String = "", wait: Int = 900) async {
            model.settingsTab = tab
            windows.showDashboard(.settings)
            model.settingsQuery = query
            try? await Task.sleep(for: .milliseconds(wait))
            await freshFrame()
            if let window = windows.dashboard { await capture(window, as: "settings-\(name)-\(suffix)") }
        }
        model.settingsQuery = ""
        for tab in SettingsView.Tab.allCases where tab != .appStyles {
            await shoot(tab, as: tab.rawValue)
        }
        await captureScrolledToBottom(as: "settings-general-lower-\(suffix)")
        model.settingsTab = .transcription
        try? await Task.sleep(for: .milliseconds(500))
        await captureScrolledToBottom(as: "settings-transcription-lower-\(suffix)")
        // App styles: closed, then Mail's preview open.
        model.appStylesOpenRow = nil
        await shoot(.appStyles, as: "app-styles")
        model.appStylesOpenRow = "com.apple.mail"
        await shoot(.appStyles, as: "app-styles-preview")
        await captureScrolledToBottom(as: "settings-app-styles-lower-\(suffix)")
        model.appStylesOpenRow = "com.tinyspeck.slackmacgap"
        try? await Task.sleep(for: .milliseconds(700))
        await captureScrolledToBottom(as: "settings-app-styles-preview-casual-\(suffix)")
        model.appStylesOpenRow = nil
        model.appStylesAddPresented = true
        try? await Task.sleep(for: .milliseconds(1200))
        await captureSheet(as: "settings-app-styles-add-\(suffix)")
        model.appStylesAddPresented = false
        try? await Task.sleep(for: .milliseconds(600))
        // Cleanup with one switch off, so Reset to Defaults shows.
        model.settings.update { $0.cleanupSelfCorrections = false }
        model.settingsTab = .transcription
        try? await Task.sleep(for: .milliseconds(600))
        await captureScrolledToBottom(as: "settings-transcription-cleanup-off-\(suffix)")
        model.settings.update { $0.cleanupSelfCorrections = true }
        // Bark Server chosen (the sample host; no tailnet scan, so no real machines).
        let location = model.settings.settings.transcriptionLocation
        let url = model.settings.settings.remoteUrl
        model.settings.update {
            $0.transcriptionLocation = .remoteHost
            if $0.remoteUrl.isEmpty { $0.remoteUrl = "http://practice-mini.local:48173" }
        }
        model.hostStatus.refresh(force: true)
        await shoot(.transcription, as: "transcription-server")
        await shoot(.host, as: "host-in-use")
        model.settings.update {
            $0.transcriptionLocation = location
            $0.remoteUrl = url
        }
        model.hostStatus.refresh(force: true)
        // Search across pages.
        await shoot(.general, as: "search", query: "paste")
        await shoot(.general, as: "search-empty", query: "zzz")
        model.settingsQuery = ""
        model.settingsTab = .general
    }

    /// The Models library with a download in progress and a favourite, a model's detail sheet,
    /// and "Download from Link…" open in a sheet, then with the link saved. Screenshot settings
    /// are never saved, and nothing downloads.
    private func modelLinkShots(suffix: String) async {
        let id = "parakeet-tdt-0.6b-v2"
        let sample = "https://artifactory.example.org/artifactory/models/parakeet-tdt-0.6b-v2-mac.zip"
        model.models.presentedAsAvailable = [id]
        model.models.refresh()
        model.models.showcase("large-v3-turbo", .downloading(0.42))
        model.settings.update { $0.favoriteModels = ["small.en"] }
        windows.showDashboard(.models)
        try? await Task.sleep(for: .milliseconds(1200))
        await freshFrame()
        if let window = windows.dashboard { await capture(window, as: "models-library-\(suffix)") }

        model.modelDetailID = "large-v3"
        try? await Task.sleep(for: .milliseconds(1200))
        await captureSheet(as: "models-detail-\(suffix)")
        model.modelDetailID = nil
        try? await Task.sleep(for: .milliseconds(600))

        model.linkDraft = sample
        model.linkEditorModel = id
        model.modelDetailID = id
        try? await Task.sleep(for: .milliseconds(1200))
        await captureSheet(as: "models-link-open-\(suffix)")
        model.linkEditorModel = nil
        // The query (a token) is never shown.
        model.settings.update { $0.modelLinks[id] = sample + "?X-JFrog-Art-Api=sample-token" }
        try? await Task.sleep(for: .milliseconds(600))
        await captureSheet(as: "models-link-saved-\(suffix)")
        model.modelDetailID = nil
        try? await Task.sleep(for: .milliseconds(600))
        model.settings.update {
            $0.modelLinks = [:]
            $0.favoriteModels = []
        }
        model.models.presentedAsAvailable = []
        model.models.refresh()
    }

    /// Home's time saved (at the typical pace, then at a measured one) and each step of the test: typing
    /// part-way, speaking (ready, listening, transcribing), and the results of a clean run and of a
    /// rough one. Sample runs: nothing records and nothing is saved.
    private func speedTestShots(suffix: String) async {
        let test = model.speedTest
        let passage = SpeedTest.passages[0]
        let typing = SpeedTest.TypingResult(seconds: 112, wpm: 44, accuracy: 96)
        windows.showDashboard(.home)
        windows.dashboard?.setContentSize(NSSize(width: 1180, height: 800))
        model.dictation.showcase(.idle)
        model.dictation.showcaseClearResult()

        func shoot(_ name: String) async {
            try? await Task.sleep(for: .milliseconds(1200))
            await freshFrame()
            if let window = windows.dashboard { await capture(window, as: "speed-test-\(name)-\(suffix)") }
        }
        func shootSheet(_ name: String, wait: Int = 1200) async {
            try? await Task.sleep(for: .milliseconds(wait))
            await captureSheet(as: "speed-test-\(name)-\(suffix)")
        }

        // Home before any test: the invitation, time saved against the typical pace.
        test.showcaseSummary(SpeedTest.Summary())
        model.history.showcaseTypingWPM(nil)
        await shoot("home-invite")
        await captureScrolledToBottom(as: "speed-test-home-invite-lower-\(suffix)")
        // Home after one: the last result, time saved against the measured pace.
        test.showcaseSummary(SpeedTestController.demoSummary)
        model.history.showcaseTypingWPM(44)
        await shoot("home-result")
        await captureScrolledToBottom(as: "speed-test-home-result-lower-\(suffix)")

        // 1 Type: part-way, with a wrong key and a skipped space.
        let typed = String(passage.prefix(172))
            .replacingOccurrences(of: "evening fog", with: "eveninf fog")
            .replacingOccurrences(of: "turned for", with: "turnedfor")
        test.showcaseTyping(passage: passage, typed: typed, seconds: 41)
        await shootSheet("1-typing", wait: 1600)

        // 2 Speak: ready, listening (words so far), transcribing.
        test.showcaseSpeaking(passage: passage, typing: typing)
        await shootSheet("2-speak-ready")
        model.dictation.showcase(.listening(since: Date().addingTimeInterval(-14)),
                                 liveText: "The harbor lights came on one by one as the evening fog rolled in, and the small boats turned",
                                 trigger: .button, measuring: true)
        let feeder = feedLevels(into: model.dictation.meter)
        await shootSheet("2-speak-listening")
        feeder.cancel()
        model.dictation.showcase(.transcribing, measuring: true)
        await shootSheet("2-speak-transcribing")
        model.dictation.showcase(.idle)

        // 3 Results: a clean run (one word heard differently), a new best, its typing speed not yet chosen for Home.
        model.history.showcaseTypingWPM(nil)
        let clean = passage.replacingOccurrences(of: "notebook he had", with: "notebook he'd")
        test.showcaseResults(passage: passage, typing: typing, transcript: clean, speakingSeconds: 32.6, newBest: true)
        await shootSheet("3-results")
        // A rough one: gated, then with its times shown anyway.
        let words = passage.split(separator: " ")
        let rough = (words.prefix(30) + ["and", "the", "harbour", "master", "stood"] + words.suffix(20)).joined(separator: " ")
        test.showcaseResults(passage: passage, typing: typing, transcript: rough, speakingSeconds: 29.1)
        await shootSheet("3-results-gated")
        test.showcaseResults(passage: passage, typing: typing, transcript: rough, speakingSeconds: 29.1, gatedTimes: true)
        await shootSheet("3-results-gated-times")
        // A clean reading after typing that stopped for a while: not kept either.
        let paused = SpeedTest.TypingResult(seconds: 196, wpm: 25, accuracy: 97, longestPause: 48)
        test.showcaseResults(passage: passage, typing: paused, transcript: clean, speakingSeconds: 32.6)
        await shootSheet("3-results-typing-paused")
        test.isPresented = false
        try? await Task.sleep(for: .milliseconds(600))
    }

    /// The sheet attached to the dashboard, captured on its own.
    private func captureSheet(as name: String) async {
        guard let sheet = windows.dashboard?.attachedSheet else { return }
        sheet.displayIfNeeded()
        await capture(sheet, as: name)
    }

    /// The sidebar update button in each state (the window, Home), the available toast, and
    /// Settings › Updates with an update ready. Simulated: Sparkle is never started here.
    private func updateShots() async {
        for (suffix, theme) in Self.themes {
            model.appearance.showcase(theme)
            for name in UpdateState.sampleNames {
                guard let state = UpdateState.sample(named: name) else { continue }
                model.updates.simulate(state, toast: name == "available")
                windows.showDashboard(.home)
                try? await Task.sleep(for: .milliseconds(900))
                await freshFrame()
                if let window = windows.dashboard { await capture(window, as: "update-\(name)-\(suffix)") }
                model.updates.dismissToast()
            }
            model.updates.simulate(.available(version: "0.3.0"))
            model.settingsTab = .updates
            windows.showDashboard(.settings)
            try? await Task.sleep(for: .milliseconds(1000))
            await freshFrame()
            if let window = windows.dashboard { await capture(window, as: "settings-updates-\(suffix)") }
        }
    }

    /// Every step of the setup guide. The microphone test is fed sample levels and "Try it" shows
    /// a dictated message with the next one arriving; nothing records and nothing downloads.
    private func onboardingShots(suffix: String) async {
        let names: [OnboardingView.Step: String] = [.welcome: "welcome", .permissions: "permissions", .microphone: "microphone",
                                                    .model: "model", .shortcut: "shortcut", .tryIt: "try-it", .finish: "finish"]
        for step in OnboardingView.Step.allCases {
            var feeder: Task<Void, Never>?
            if step == .microphone {
                model.micTest.showcase(listening: true, peak: 0.7)
                feeder = feedLevels(into: model.micTest.meter)
            }
            if step == .tryIt {
                model.dictation.showcase(.listening(since: Date().addingTimeInterval(-4)), liveText: "And copy in the practice nurse so she")
                feeder = feedLevels(into: model.dictation.meter)
            }
            let view = OnboardingView(initialStep: step, showcase: true) {}.environment(model)
            let hosting = NSHostingController(rootView: view)
            hosting.sizingOptions = []
            let window = AppWindow(contentViewController: hosting)
            window.styleMask = [.titled, .closable, .miniaturizable, .fullSizeContentView]
            window.titlebarAppearsTransparent = true
            window.titleVisibility = .hidden
            window.isReleasedWhenClosed = false
            window.setContentSize(OnboardingView.size)
            window.center()
            window.makeKeyAndOrderFront(nil)
            try? await Task.sleep(for: .milliseconds(1400))
            await capture(window, as: "onboarding-\(step.rawValue + 1)-\(names[step] ?? "step")-\(suffix)")
            feeder?.cancel()
            model.micTest.stop()
            model.dictation.showcase(.idle)
            window.orderOut(nil)
        }
    }

    /// Every pill state, staged in a showcase window over a plain ground (the floating panel
    /// can't be captured on its own): the listening family with the style chip, the outcomes, and
    /// the style menu open. Then the levels and the live text scrolled.
    private func pillShots(suffix: String) async {
        let words = "The patient reports a dry cough for two weeks, with no fever, and mild shortness of breath when climbing stairs"
        let mail = DictationDestination(bundleID: "com.apple.mail", appName: "Mail")
        let slack = DictationDestination(bundleID: "com.tinyspeck.slackmacgap", appName: "Slack")
        let terminal = DictationDestination(bundleID: "com.apple.Terminal", appName: "Terminal")
        func done(_ delivery: DictationController.Delivery, words: Int, remote: Bool = false) -> DictationController.Phase {
            .done(.init(text: "x", words: words, delivery: delivery, latencyMs: 68, placement: remote ? .remoteHost : .neuralEngine))
        }
        let states: [PillShowcase.Row] = [
            .init("1", "Ready", .idle),
            .init("2", "Listening", .listening(since: Date().addingTimeInterval(-7)), destination: mail),
            .init("2b", "Listening, with live words", .listening(since: Date().addingTimeInterval(-9)), liveText: words, destination: mail),
            .init("2c", "A terminal: always verbatim", .listening(since: Date().addingTimeInterval(-4)), destination: terminal),
            .init("3", "Transcribing", .transcribing),
            .init("3b", "After the server failed", .transcribing, note: "Transcribing on this Mac"),
        ]
        let outcomes: [PillShowcase.Row] = [
            .init("4", "Pasted", done(.pasted(app: "Mail"), words: 38)),
            .init("4b", "Where it ran, said once", done(.pasted(app: "Slack"), words: 8, remote: true)),
            .init("4c", "Nothing could take the paste", done(.copied("Copied to clipboard"), words: 9)),
            .init("4d", "No text field", done(.copied(TextInserter.noTextTargetReason), words: 9)),
            .init("5", "Nothing heard", .failed("No speech detected")),
            .init("5b", "Too short", .failed("Too short — hold the shortcut while you speak")),
            .init("5c", "Failed, saved to retry", .failed("Couldn't transcribe — saved to retry")),
            .init("5d", "Microphone unavailable", .failed("Couldn't start the microphone: The operation couldn’t be completed.")),
        ]
        for (name, rows, height) in [("pill-states", states, 640.0), ("pill-outcomes", outcomes, 640.0)] {
            let staged = rows.map { stage($0) }
            let view = PillShowcase(rows: staged.map(\.0), shortcut: HotkeyController.currentShortcutSymbols)
            let window = stageShowcase(view, size: NSSize(width: 760, height: height))
            try? await Task.sleep(for: .milliseconds(1500))
            window.contentViewController = NSHostingController(rootView: view)
            window.setContentSize(NSSize(width: 760, height: height))
            try? await Task.sleep(for: .milliseconds(300))
            await capture(window, as: "\(name)-\(suffix)")
            staged.forEach { $0.1.cancel() }
            window.orderOut(nil)
        }
        await pillMenuShots(suffix: suffix, mail: mail, slack: slack)
        await pillLevelShots(suffix: suffix)
        await pillScrollShots(suffix: suffix)
    }

    /// A showcase row's controller, fed speech-like levels while it listens.
    private func stage(_ row: PillShowcase.Row) -> (PillShowcase.Staged, Task<Void, Never>) {
        let c = DictationController(settings: model.settings, models: model.models, history: model.history,
                                    permissions: model.permissions, pending: model.pending)
        c.showcase(row.phase, liveText: row.liveText)
        if let destination = row.destination { c.showcaseStyle(destination, override: row.override) }
        if let note = row.note { c.showcaseTranscribingNote(note) }
        return (PillShowcase.Staged(row: row, controller: c), feedLevels(into: c.meter))
    }

    /// The style chip under the pointer with its menu open, as the floating panel shows it: first
    /// with the rules' style ticked and Casual under the pointer, then after choosing Casual.
    private func pillMenuShots(suffix: String, mail: DictationDestination, slack: DictationDestination) async {
        let rows: [PillShowcase.Row] = [
            .init("6", "Resting on the style", .listening(since: Date().addingTimeInterval(-6)), destination: mail,
                  menu: true, highlight: "style-casual"),
            .init("6b", "After choosing Casual", .listening(since: Date().addingTimeInterval(-8)), destination: mail,
                  override: .casual, menu: true, highlight: "rules"),
        ]
        let staged = rows.map { stage($0) }
        let view = PillMenuShowcase(rows: staged.map(\.0), shortcut: HotkeyController.currentShortcutSymbols)
        let size = NSSize(width: 1040, height: 560)
        let window = stageShowcase(view, size: size)
        try? await Task.sleep(for: .milliseconds(1500))
        window.contentViewController = NSHostingController(rootView: view)
        window.setContentSize(size)
        try? await Task.sleep(for: .milliseconds(400))
        await capture(window, as: "pill-style-menu-\(suffix)")
        staged.forEach { $0.1.cancel() }
        window.orderOut(nil)
    }

    /// The menu-bar menu, popped up in a window of Bark's own (a status item's menu can't be
    /// opened from code) and captured while it is open, with the demo history's last dictation.
    private func menuBarShots(suffix: String) async {
        guard let statusItem else { return }
        model.history.showcase(DemoHistory.items())
        let host = NSView(frame: NSRect(x: 0, y: 0, width: 420, height: 560))
        let window = AppWindow(contentViewController: NSViewController())
        window.contentViewController?.view = host
        window.styleMask = [.titled, .fullSizeContentView]
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.setContentSize(host.frame.size)
        window.center()
        window.makeKeyAndOrderFront(nil)
        try? await Task.sleep(for: .milliseconds(600))
        let menu = statusItem.screenshotMenu
        statusItem.refresh()
        let name = "menu-bar-\(suffix)"
        let timer = Timer(timeInterval: 1.0, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.captureOpenMenu(as: name) }
        }
        RunLoop.main.add(timer, forMode: .common)
        menu.popUp(positioning: nil, at: NSPoint(x: 40, y: host.frame.height - 30), in: host)
        window.orderOut(nil)
    }

    /// The ⌘K palette over the main window: as it opens (recent dictations and actions), and
    /// searching for "quote".
    private func paletteShots(suffix: String) async {
        model.history.showcase(DemoHistory.items())
        windows.showDashboard(.home)
        windows.dashboard?.setContentSize(NSSize(width: 1180, height: 800))
        for (query, name) in [("", "palette"), ("quote", "palette-search"), ("transcr", "palette-settings")] {
            model.showcasePaletteQuery = query
            model.paletteOpen = true
            try? await Task.sleep(for: .milliseconds(900))
            await freshFrame()
            try? await Task.sleep(for: .milliseconds(300))
            if let window = windows.dashboard { await capture(window, as: "\(name)-\(suffix)") }
        }
        model.paletteOpen = false
        model.showcasePaletteQuery = nil
    }

    private func captureOpenMenu(as name: String) {
        if let png = Self.pngOfOwnMenuWindow() {
            try? png.write(to: output.appendingPathComponent("\(name).png"))
        }
        statusItem?.screenshotMenu.cancelTracking()
    }

    /// The topmost window of this app at the menu level (an open menu), as PNG.
    private static func pngOfOwnMenuWindow() -> Data? {
        guard let info = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] else { return nil }
        let pid = Int(ProcessInfo.processInfo.processIdentifier)
        guard let menuWindow = info.first(where: {
            ($0[kCGWindowOwnerPID as String] as? Int) == pid && (($0[kCGWindowLayer as String] as? Int) ?? 0) >= 101
        }), let number = menuWindow[kCGWindowNumber as String] as? Int else { return nil }
        return png(windowNumber: number)
    }

    /// The level indicator at a few voice levels (peak dBFS RMS), with and without Reduce Motion.
    private func pillLevelShots(suffix: String) async {
        let levels: [Float?] = [nil, -42, -32, -22]
        for reduceMotion in [false, true] {
            var controllers: [DictationController] = []
            var feeders: [Task<Void, Never>] = []
            for peak in levels {
                let c = DictationController(settings: model.settings, models: model.models, history: model.history,
                                            permissions: model.permissions, pending: model.pending)
                c.showcase(.listening(since: Date().addingTimeInterval(-4)))
                feeders.append(feedLevels(into: c.meter, peakDB: peak))
                controllers.append(c)
            }
            let showcase = PillShowcase(controllers: controllers, shortcut: HotkeyController.currentShortcutSymbols)
                .environment(\.showcaseReduceMotion, reduceMotion)
            let window = stageShowcase(showcase, size: NSSize(width: 760, height: 380))
            try? await Task.sleep(for: .milliseconds(1800))
            // A fresh hosting controller renders the level as it is now (see `freshFrame`).
            window.contentViewController = NSHostingController(rootView: showcase)
            window.setContentSize(NSSize(width: 760, height: 380))
            try? await Task.sleep(for: .milliseconds(250))
            await capture(window, as: "pill-levels\(reduceMotion ? "-reduce-motion" : "")-\(suffix)")
            feeders.forEach { $0.cancel() }
            window.orderOut(nil)
        }
    }

    /// Long live text: following the newest words, then scrolled partway up by a real scroll
    /// event (which pauses the following while more words arrive).
    private func pillScrollShots(suffix: String) async {
        let text = Self.longDictation
        let c = DictationController(settings: model.settings, models: model.models, history: model.history,
                                    permissions: model.permissions, pending: model.pending)
        c.showcase(.listening(since: Date().addingTimeInterval(-48)), liveText: text)
        let feeder = feedLevels(into: c.meter)
        let window = stageShowcase(PillShowcase(controllers: [c], shortcut: HotkeyController.currentShortcutSymbols),
                                    size: NSSize(width: 760, height: 260))
        try? await Task.sleep(for: .milliseconds(1500))
        await capture(window, as: "pill-scroll-bottom-\(suffix)")
        if let scroll = Self.scrollViews(in: window.contentView).first,
           let cg = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: 14, wheel2: 0, wheel3: 0),
           let event = NSEvent(cgEvent: cg) {
            scroll.scrollWheel(with: event)
        }
        try? await Task.sleep(for: .milliseconds(400))
        // More words arrive while scrolled up: the view stays where it was.
        c.showcase(.listening(since: Date().addingTimeInterval(-50)), liveText: text + " Please also send a copy to the practice nurse.")
        try? await Task.sleep(for: .milliseconds(600))
        await capture(window, as: "pill-scroll-up-\(suffix)")
        feeder.cancel()
        window.orderOut(nil)
    }

    static let longDictation = "The patient reports a dry cough for two weeks, with no fever, and mild shortness of breath when "
        + "climbing stairs. She has no chest pain. She stopped smoking three years ago. On examination her chest is clear "
        + "and her oxygen saturation is ninety seven percent on room air. Plan: a chest X-ray, bloods including a full "
        + "blood count, and review in ten days, sooner if she gets worse."

    private static func scrollViews(in view: NSView?) -> [NSScrollView] {
        guard let view else { return [] }
        return (view as? NSScrollView).map { [$0] } ?? view.subviews.flatMap { scrollViews(in: $0) }
    }

    private func stageShowcase(_ view: some View, size: NSSize = NSSize(width: 760, height: 600)) -> NSWindow {
        let window = AppWindow(contentViewController: NSHostingController(rootView: view))
        window.styleMask = [.titled, .fullSizeContentView]
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isReleasedWhenClosed = false
        window.setContentSize(size)
        window.center()
        window.makeKeyAndOrderFront(nil)
        showcaseWindow = window
        return window
    }

    /// Dev-only: the session may be locked while screenshots run, and then the app can't become
    /// active, so AppKit draws every switch and button as in a background window. Reporting the
    /// app as active for this run draws them as a person sees them.
    private static func drawAsActiveApp() {
        #if DEBUG
        guard let method = class_getInstanceMethod(NSApplication.self, #selector(getter: NSApplication.isActive)) else { return }
        let block: @convention(block) (AnyObject) -> Bool = { _ in true }
        method_setImplementation(method, imp_implementationWithBlock(block))
        #endif
    }

    /// Speech-like levels: syllables peaking near `peakDB` (dBFS RMS) over a quiet room, or only
    /// the room (about -62 dBFS) when nil.
    private func feedLevels(into meter: LevelMeter, peakDB: Float? = -28) -> Task<Void, Never> {
        Task {
            var t = 0.0
            while !Task.isCancelled {
                t += 0.03
                let db: Float
                if let peakDB {
                    // Syllables about five a second near the peak, dipping 18 dB between them.
                    let syllable = pow(abs(sin(t * 5.5)), 0.6) * (0.75 + 0.25 * sin(t * 1.3))
                    db = peakDB - 18 * (1 - Float(syllable))
                } else {
                    db = -62 + Float(2 * sin(t * 7))
                }
                meter.push(rms: pow(10, db / 20))
                try? await Task.sleep(for: .milliseconds(30))
            }
        }
    }

    /// When the session's windows are occluded (screen locked, display asleep) AppKit stops
    /// driving SwiftUI frame updates; a fresh hosting controller always renders once.
    /// The dashboard with its page scrolled to the bottom (the lower cards on Home), then back.
    private func captureScrolledToBottom(as name: String) async {
        guard let window = windows.dashboard, let content = window.contentView else { return }
        func scrollViews(in view: NSView) -> [NSScrollView] {
            (view as? NSScrollView).map { [$0] } ?? view.subviews.flatMap(scrollViews(in:))
        }
        // The page's scroll view is the tallest one.
        guard let scroll = scrollViews(in: content).max(by: { $0.frame.height < $1.frame.height }),
              let document = scroll.documentView else { return }
        let bottom = max(0, document.frame.height - scroll.contentView.bounds.height)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: document.isFlipped ? bottom : 0))
        scroll.reflectScrolledClipView(scroll.contentView)
        try? await Task.sleep(for: .milliseconds(700))
        await capture(window, as: name)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: document.isFlipped ? 0 : bottom))
        scroll.reflectScrolledClipView(scroll.contentView)
    }

    private func freshFrame() async {
        if windows.dashboard != nil {
            windows.rebuildDashboardContent()
            try? await Task.sleep(for: .milliseconds(350))
        }
    }

    // MARK: Capture

    private typealias CreateImage = @convention(c) (CGRect, UInt32, UInt32, UInt32) -> Unmanaged<CGImage>?

    /// `CGWindowListCreateImage` is unavailable to Swift in the macOS 15+ SDK but still works at
    /// runtime for the calling app's own windows (no Screen Recording grant needed). Dev-only.
    private func capture(_ window: NSWindow, as name: String) async {
        // Activation is cooperative and can lag; wait (briefly) for the window to be key so it
        // renders in its active state (coloured controls, prominent buttons).
        for _ in 0..<20 where !window.isKeyWindow || !NSApp.isActive {
            window.makeKeyAndOrderFront(nil)
            _ = NSApp.perform(NSSelectorFromString("activateIgnoringOtherApps:"), with: true as NSNumber)
            try? await Task.sleep(for: .milliseconds(100))
        }
        window.displayIfNeeded()
        try? Self.png(of: window)?.write(to: output.appendingPathComponent("\(name).png"))
    }

    /// The window's own pixels as PNG.
    static func png(of window: NSWindow) -> Data? { png(windowNumber: window.windowNumber) }

    static func png(windowNumber: Int) -> Data? {
        guard windowNumber > 0 else { return nil }
        guard let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGWindowListCreateImage") else { return nil }
        let create = unsafeBitCast(symbol, to: CreateImage.self)
        // includingWindow = 1 << 3; boundsIgnoreFraming = 1 << 0, bestResolution = 1 << 3
        guard let image = create(.null, 1 << 3, UInt32(windowNumber), (1 << 0) | (1 << 3))?.takeRetainedValue() else { return nil }
        return NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
    }
}

/// Pills staged for screenshots, each under a small caption, over a plain ground like the
/// desktop the real one floats above.
private struct PillShowcase: View {
    struct Row {
        var number: String
        var caption: String
        var phase: DictationController.Phase
        var liveText = ""
        var destination: DictationDestination?
        var override: DictationStyle.ID?
        var note: String?
        var menu = false
        var highlight: String?

        init(_ number: String, _ caption: String, _ phase: DictationController.Phase, liveText: String = "",
             destination: DictationDestination? = nil, override: DictationStyle.ID? = nil, note: String? = nil,
             menu: Bool = false, highlight: String? = nil) {
            self.number = number
            self.caption = caption
            self.phase = phase
            self.liveText = liveText
            self.destination = destination
            self.override = override
            self.note = note
            self.menu = menu
            self.highlight = highlight
        }
    }

    struct Staged {
        var row: Row
        var controller: DictationController
    }

    var rows: [Staged]
    var shortcut: String

    init(rows: [Staged], shortcut: String) {
        self.rows = rows
        self.shortcut = shortcut
    }

    /// Pills without captions (the levels and the scrolled text).
    init(controllers: [DictationController], shortcut: String) {
        rows = controllers.map { Staged(row: Row("", "", $0.phase), controller: $0) }
        self.shortcut = shortcut
    }

    var body: some View {
        ZStack(alignment: .top) {
            ShowcaseGround()
            VStack(alignment: .leading, spacing: 14) {
                ForEach(Array(rows.enumerated()), id: \.offset) { _, staged in
                    HStack(alignment: .center, spacing: 0) {
                        if !staged.row.caption.isEmpty {
                            ShowcaseCaption(number: staged.row.number, caption: staged.row.caption).frame(width: 200, alignment: .leading)
                        }
                        PillView(dictation: staged.controller, shortcut: shortcut, serverName: "build-box")
                        Spacer(minLength: 0)
                    }
                }
            }
            .padding(.horizontal, 28)
            .padding(.top, 44)
        }
        .ignoresSafeArea()
    }
}

/// The style menu open over the pill, placed as the floating panel places it: above the pill,
/// its left edge under the chip's.
private struct PillMenuShowcase: View {
    var rows: [PillShowcase.Staged]
    var shortcut: String

    var body: some View {
        ZStack(alignment: .top) {
            ShowcaseGround()
            HStack(alignment: .bottom, spacing: 40) {
                ForEach(Array(rows.enumerated()), id: \.offset) { _, staged in
                    MenuColumn(staged: staged, shortcut: shortcut)
                }
            }
            .padding(.top, 44)
            .padding(.horizontal, 28)
        }
        .ignoresSafeArea()
    }

    private struct MenuColumn: View {
        var staged: PillShowcase.Staged
        var shortcut: String
        @State private var interaction = PillInteraction()

        var body: some View {
            let c = staged.controller
            VStack(alignment: .leading, spacing: 10) {
                ShowcaseCaption(number: staged.row.number, caption: staged.row.caption)
                VStack(alignment: .leading, spacing: 6) {
                    if let state = StyleChipState(resolution: c.currentStyle, rulesResolution: c.rulesStyle, target: c.alwaysUseTarget) {
                        StyleMenuView(state: state, onStyle: { _ in }, onRules: {}, onAlwaysUse: { _ in },
                                      showcaseHighlight: staged.row.highlight)
                            .padding(.leading, max(0, chipOffset - 4))
                    }
                    PillView(dictation: c, shortcut: shortcut, interaction: interaction, showcaseChipHover: true)
                }
            }
            .frame(minWidth: 460, alignment: .leading)
        }

        /// The chip's left edge within the pill.
        private var chipOffset: CGFloat {
            guard let chip = interaction.chipFrame else { return 0 }
            return chip.minX - interaction.capsuleFrame.minX
        }
    }
}

private struct ShowcaseCaption: View {
    var number: String
    var caption: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(number).font(.system(size: 12, weight: .medium, design: .monospaced)).foregroundStyle(Crystal.ink3)
            Text(caption).font(.system(size: 13, weight: .medium)).foregroundStyle(Crystal.ink)
        }
    }
}

/// A plain ground standing in for the desktop: near-black in dark mode, pale grey in light.
private struct ShowcaseGround: View {
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        (scheme == .dark ? Color(white: 0.03) : Color(white: 0.94)).ignoresSafeArea()
    }
}

// MARK: - Demo history

/// The dictations screenshots and `--demo` show: varied apps and styles, a note written in Bark,
/// a clipboard fallback, a website, a dictation run on Bark Server, a terminal, and one kept
/// before cleanup was recorded. What was heard goes through the real pipeline in the sample's
/// style, so the text, the edits and the timing are what Bark itself would produce.
enum DemoHistory {
    struct Sample {
        var minutesAgo: Double
        var app: String
        var bundle: String
        /// What the speech model heard (it punctuates as it goes); nil for a note or an old item.
        var raw: String?
        /// A note's text, or an old item's.
        var text: String = ""
        var style: DictationStyle.ID?
        var reason: String?
        var seconds: Double
        var ms: Int
        var host: String? = nil
        var note = false
        var clipboard = false
        var remote = false
    }

    static let samples: [Sample] = [
        Sample(minutesAgo: 2, app: "Mail", bundle: "com.apple.mail",
               raw: "Hi Aoife, um, so could you send the revised quote by Thursday, no wait, Friday, and copy in Declan? He's sort of handling the kitchen side now. Thanks, Sam.",
               style: .email, reason: "Mail rule", seconds: 11.4, ms: 182),
        Sample(minutesAgo: 14, app: "Slack", bundle: "com.tinyspeck.slackmacgap",
               raw: "Um, running ten minutes late, start without me.", style: .casual, reason: "Slack rule", seconds: 3.1, ms: 96),
        Sample(minutesAgo: 41, app: "Xcode", bundle: "com.apple.dt.Xcode",
               raw: "Rename fetchQuote to, uh, loadQuote everywhere.", style: .code, reason: "Xcode rule", seconds: 4.2, ms: 88),
        Sample(minutesAgo: 70, app: "Messages", bundle: "com.apple.MobileSMS",
               raw: "Um, on the train now, home by half six.", style: .casual, reason: "Messages rule", seconds: 2.9, ms: 91,
               clipboard: true),
        Sample(minutesAgo: 180, app: "Notes", bundle: "com.apple.Notes",
               raw: "Kitchen quote. Bullet point worktop. Bullet point two wall units. Bullet point, uh, fitters the first week of March.",
               style: .notes, reason: "Notes rule", seconds: 9.8, ms: 141, remote: true),
        Sample(minutesAgo: 205, app: "Bark", bundle: "ie.fairspoken.mac", raw: nil,
               text: "Ideas for the practice newsletter: flu clinic dates, the new nurse, parking.", seconds: 0, ms: 0, note: true),
        Sample(minutesAgo: 26 * 60, app: "Safari", bundle: "com.apple.Safari",
               raw: "Q4 review. Retention is up, you know, four points, I mean three points, on last quarter.",
               style: .document, reason: "docs.google.com", seconds: 6.3, ms: 120, host: "docs.google.com"),
        Sample(minutesAgo: 27 * 60, app: "Terminal", bundle: "com.apple.Terminal",
               raw: "git checkout main", style: .verbatim, reason: "Terminal", seconds: 1.9, ms: 84),
        Sample(minutesAgo: 29 * 60, app: "Mail", bundle: "com.apple.mail",
               raw: "Thanks, Declan, um, Tuesday at ten works for me.", style: .email, reason: "You chose this", seconds: 3.6, ms: 101),
        Sample(minutesAgo: 3 * 24 * 60, app: "Socrates", bundle: "com.socrates.pms",
               raw: "Patient reports, um, intermittent chest tightness on exertion for three weeks, no radiation, settles with rest.",
               // A slow one, as when the speech model came up degraded: the timeline shows where it went.
               style: .clean, reason: "Default", seconds: 8.4, ms: 6870),
        Sample(minutesAgo: 9 * 24 * 60, app: "Outlook", bundle: "com.microsoft.Outlook", raw: nil,
               text: "Thanks for the update. I've attached the audit results and we can go through them on Friday.",
               seconds: 5.4, ms: 117),
    ]

    static func items(now: Date = Date()) -> [TranscriptHistoryItem] {
        samples.enumerated().map { i, s in
            let created = Int64((now.timeIntervalSince1970 - s.minutesAgo * 60) * 1000)
            var text = s.text
            var edits: [CleanupEdit]?
            var cleanupMs: Int?
            if let raw = s.raw, let style = s.style {
                let started = ContinuousClock.now
                let r = DictationPipeline.process(raw, context: PostProcessContext(
                    appBundleID: s.bundle, vocabulary: ["Aoife", "Declan"], style: style, styleReason: s.reason,
                    allowsMultiline: style != .verbatim, allowsRichText: style != .verbatim))
                text = r.plainText
                edits = r.edits
                cleanupMs = max(1, Int((ContinuousClock.now - started) / .milliseconds(1)))
            }
            var item = TranscriptHistoryItem(
                id: "demo-\(i)", createdAt: created, text: text, backend: s.note ? "typed" : "parakeet",
                location: s.remote ? "remote-host" : "local", durationSeconds: s.seconds,
                // Letting go to pasted is `ms`: the model's pass, its hand-over, finding the app,
                // cleanup and the paste, as a real dictation records them.
                timings: s.note ? nil : DictationTimings(transcribeMs: s.ms - 34 - (cleanupMs ?? 0),
                                                         speechModelMs: s.ms - (s.remote ? 74 : 52) - (cleanupMs ?? 0), totalMs: s.ms),
                model: s.note ? nil : "parakeet-tdt-0.6b-v3", appName: s.app, appBundleId: s.bundle)
            item.rawText = s.raw
            item.cleanupEdits = edits
            item.style = s.note ? DictationStyle.ID.notes.rawValue : s.style?.rawValue
            item.styleReason = s.note ? "Note in Bark" : s.reason
            item.destinationHost = s.host
            item.isNote = s.note ? true : nil
            item.cleanupMs = cleanupMs
            if !s.note { item.destinationMs = 4; item.pasteMs = 30 }
            item.clipboardOnly = s.clipboard ? true : nil
            return item
        }
    }
}
