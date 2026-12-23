import FairspokenCore
import FairspokenUI
import FairspokenUpdates
import KeyboardShortcuts
import SwiftUI

// MARK: - General

/// The shortcut, the microphone, what happens when you stop speaking, startup, permissions and
/// the recordings kept for post-training.
enum GeneralSettings {
    typealias Row = SettingsCatalog.Row
    typealias Section = SettingsCatalog.Section

    @MainActor
    static func sections(_ model: AppModel) -> [Section] {
        let s = model.settings.settings
        var shortcut: [Row] = [
            Row("Dictation shortcut",
                keywords: "hotkey keyboard key record") {
                KeyboardShortcuts.Recorder(for: .dictation) { _ in model.mirrorShortcut() }
            },
            Row("Paste last dictation",
                keywords: "hotkey keyboard key paste again repeat") {
                KeyboardShortcuts.Recorder(for: .pasteLast)
            },
            Row("Shortcut mode",
                keywords: "toggle push to talk hold press") {
                SegmentedChoice("Shortcut mode", selection: Binding(get: { s.recordingShortcutMode },
                                                                    set: { v in model.settings.update { $0.recordingShortcutMode = v } }),
                                options: [.init(.toggle, "Press to start and stop"), .init(.pushToTalk, "Hold to talk")])
            },
            Row("Hold fn to dictate",
                keywords: "globe function key push to talk") {
                SettingSwitch(label: "Hold fn to dictate", isOn: Binding(get: { s.fnPushToTalk }, set: { v in
                    model.settings.update { $0.fnPushToTalk = v }
                    if v && !model.permissions.inputMonitoring.isGranted { model.permissions.request(.inputMonitoring) }
                    model.applyFnSetting()
                }))
            },
        ]
        if s.fnPushToTalk && Permissions.globeKeyAction != 0 {
            shortcut.append(Row(id: "globe-warning", searchText: "globe fn key keyboard settings",
                                view: GlobeKeyWarning()))
        }

        return [
            Section("Appearance", rows: [
                Row(id: "theme", searchText: "Appearance theme colour painting light dark mode look", view: ThemeCards()),
                Row(id: "match-mode", searchText: "Match my Mac's light and dark mode system automatic appearance", view: MatchModeRow()),
            ]),
            Section("Shortcut", rows: shortcut),
            Section("Microphone", rows: [
                Row(id: "microphone", searchText: "Microphone input device audio mic",
                    view: MicrophoneRow()),
                Row(id: "level", searchText: "Level test microphone input meter audio",
                    view: MicLevelRow()),
                Row("Longest recording",
                    keywords: "maximum length duration limit audio") {
                    ValueStepper(value: Binding(get: { s.maxRecordingSeconds }, set: { v in model.settings.update { $0.maxRecordingSeconds = v } }),
                                 range: 10...600, step: 10, label: "Longest recording") { Format.duration(Double($0)) }
                },
            ]),
            Section("When you stop speaking", rows: [
                Row("Paste into the current app",
                    keywords: "insert cursor command v accessibility") {
                    SettingSwitch(label: "Paste into the current app", isOn: model.setting(\.insertAtCursor))
                },
                Row("Restore the clipboard afterwards",
                    keywords: "pasteboard copy") {
                    SettingSwitch(label: "Restore the clipboard afterwards", isOn: model.setting(\.restoreClipboard))
                        .disabled(!s.insertAtCursor)
                },
                Row("Show text while speaking",
                    detail: "The words appear in the pill as the server hears them.",
                    keywords: "live transcript pill preview words") {
                    SettingSwitch(label: "Show text while speaking", isOn: model.setting(\.showTextWhileSpeaking))
                },
                Row("Start and stop sounds",
                    keywords: "audio feedback chime sound") {
                    SettingSwitch(label: "Start and stop sounds", isOn: model.setting(\.interactionSounds))
                },
            ]),
            Section("Startup", rows: [
                Row(id: "login", searchText: "Launch at login start open when you log in startup", view: LaunchAtLoginRow()),
            ]),
            Section("Permissions", rows: [
                Row(id: "perm-mic", searchText: "Permissions Microphone allow privacy", view: PermissionRow(kind: .microphone)),
                Row(id: "perm-ax", searchText: "Permissions Accessibility allow type paste privacy", view: PermissionRow(kind: .accessibility)),
                Row(id: "perm-input", searchText: "Permissions Input Monitoring fn globe allow privacy",
                    view: PermissionRow(kind: .inputMonitoring, optional: !s.fnPushToTalk)),
                Row("Setup guide",
                    keywords: "onboarding welcome tutorial") {
                    Button("Open Setup Guide…") { model.openOnboarding?() }.cardButton()
                },
            ]),
            Section("Post-training recordings", rows: [
                Row("Save recordings to improve models",
                    keywords: "training capture audio keep voice") {
                    SettingSwitch(label: "Save recordings to improve models", isOn: model.setting(\.trainingCapture))
                },
                Row(id: "saved-to", searchText: "Saved to folder recordings training data location",
                    view: SettingsRow("Saved to", detail: model.training.folder.path.replacingOccurrences(of: NSHomeDirectory(), with: "~"),
                                      mono: true) {
                        Button("Review Recordings") { model.section = .training }.cardButton()
                            .help("Choose the folder and review recordings in Post-training")
                    }),
            ]),
        ]
    }
}

/// The four themes as small windows.
private struct ThemeCards: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let appearance = model.appearance
        let current = Theme(painted: appearance.painted, dark: scheme == .dark)
        HStack(spacing: 14) {
            ForEach(Theme.allCases, id: \.self) { theme in
                Button { appearance.choose(theme, systemIsDark: scheme == .dark) } label: {
                    VStack(alignment: .leading, spacing: 8) {
                        ThemePreview(theme: theme)
                            .overlay {
                                if theme == current {
                                    RoundedRectangle(cornerRadius: Radius.card + 4, style: .continuous)
                                        .strokeBorder(Crystal.primary, lineWidth: 2.5)
                                        .padding(-4)
                                }
                            }
                        Text(theme.title).font(.system(size: 13, weight: .medium)).foregroundStyle(Crystal.ink)
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(theme.title)
                .accessibilityAddTraits(theme == current ? .isSelected : [])
            }
        }
        .padding(.horizontal, SettingsMetrics.rowH)
        .padding(.vertical, 16)
    }
}

/// A theme's window in miniature: its sidebar, its ground and a composer.
private struct ThemePreview: View {
    var theme: Theme

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.card, style: .continuous)
        let grey: (Double) -> Color = { Color(white: $0) }
        ZStack {
            if theme.painted { Painting(dark: theme.isDark) } else { theme.isDark ? grey(0.043) : grey(1) }
        }
        .overlay(alignment: .leading) {
            Group {
                if theme.painted { Painting(dark: theme.isDark, quiet: true) } else { theme.isDark ? grey(0.11) : grey(0.93) }
            }
            .frame(width: 34)
        }
        .overlay {
            RoundedRectangle(cornerRadius: 5, style: .continuous)
                .fill(theme.isDark ? grey(0.12) : grey(1))
                .strokeBorder(.gray.opacity(0.3))
                .frame(height: 22)
                .padding(.leading, 50)
                .padding(.trailing, 16)
        }
        .frame(height: 92)
        .frame(maxWidth: .infinity)
        .clipShape(shape)
        .overlay(shape.strokeBorder(Crystal.hairline))
    }
}

private struct MatchModeRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        SettingsRow("Match my Mac's light and dark mode") {
            SettingSwitch(label: "Match my Mac's light and dark mode",
                          isOn: Binding(get: { model.appearance.mode == .system },
                                        set: { model.appearance.setMatching($0, currentIsDark: scheme == .dark) }))
        }
    }
}

/// The microphone dictation listens on.
private struct MicrophoneRow: View {
    @Environment(AppModel.self) private var model
    @State private var names: [String] = []

    var body: some View {
        let current = model.settings.settings.audioDevice
        SettingsRow("Microphone") {
            SelectMenu(Microphones.displayName(for: current), label: "Microphone", minWidth: 200) {
                Picker("Microphone", selection: Binding(get: { current }, set: { v in model.settings.update { $0.audioDevice = v } })) {
                    Text("System default\(Microphones.defaultName().map { " (\($0))" } ?? "")").tag("")
                    ForEach(names, id: \.self) { Text($0).tag($0) }
                }
                .pickerStyle(.inline)
            }
        }
        .onAppear { names = Microphones.names() }
    }
}

/// The level meter with a test that listens until stopped.
private struct MicLevelRow: View {
    @Environment(AppModel.self) private var model
    @State private var testing = false
    /// The capture's ownership token from `start`: a dictation that takes the microphone over
    /// makes it stale, so stopping the test then leaves the dictation's recording alone.
    @State private var token: Int?

    var body: some View {
        let live = testing || model.dictation.phase.isListening
        SettingsRow("Level", detail: testing ? "Speak as you would when dictating. The bars should go past halfway." : nil) {
            LevelBars(meter: model.dictation.meter, active: live, bars: 24, color: Crystal.primary)
                .frame(width: 140, height: 18)
                .accessibilityHidden(true)
            Button(testing ? "Stop" : "Test") { toggle() }
                .cardButton()
                .disabled(model.dictation.phase.isActive && !testing)
        }
        .onDisappear { if testing { toggle() } }
        // A dictation started from the keyboard took the microphone over: the test is over.
        .onChange(of: model.dictation.phase.isActive) { _, active in
            if active && testing {
                token = nil
                testing = false
            }
        }
    }

    private func toggle() {
        if testing {
            if let token { model.dictation.capture.stop(owner: token) }
            token = nil
            testing = false
        } else if model.permissions.microphone.isGranted {
            do {
                token = try model.dictation.capture.start(deviceName: model.settings.settings.audioDevice, maxSeconds: 30, sink: nil)
                testing = true
            } catch {
                token = nil
                testing = false
            }
        } else {
            model.permissions.request(.microphone)
        }
    }
}

/// "Launch at login" through SMAppService, read back from the system each time it changes.
private struct LaunchAtLoginRow: View {
    @State private var enabled = LoginItem.isEnabled
    @State private var needsApproval = LoginItem.needsApproval
    @State private var error: String?

    var body: some View {
        SettingsRow("Launch at login",
                    detail: error ?? (needsApproval ? "To finish turning this on, allow Bark in System Settings › General › Login Items." : nil)) {
            if needsApproval {
                Button("Open Login Items") { LoginItem.openSystemSettings() }.cardButton()
            }
            SettingSwitch(label: "Launch at login", isOn: Binding(get: { enabled }, set: { v in
                do {
                    try LoginItem.set(v)
                    error = nil
                } catch {
                    self.error = "Couldn't change it: \(error.localizedDescription)"
                }
                enabled = LoginItem.isEnabled
                needsApproval = LoginItem.needsApproval
            }))
        }
    }
}

/// fn is set to do something else in Keyboard settings.
private struct GlobeKeyWarning: View {
    var body: some View {
        SettingsRow("fn is set to “\(Permissions.globeKeyActionName)”",
                    detail: "Holding fn will do that as well as dictate. To stop it, set “Press fn key to” to “Do Nothing” in Keyboard Settings.") {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Crystal.warn).accessibilityHidden(true)
        } control: {
            Button("Keyboard Settings…") {
                if let url = URL(string: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension") { NSWorkspace.shared.open(url) }
            }
            .cardButton()
        }
    }
}

// MARK: - History

/// How much history is kept, and deleting it.
enum HistorySettings {
    typealias Row = SettingsCatalog.Row
    typealias Section = SettingsCatalog.Section

    @MainActor
    static func sections(_ model: AppModel) -> [Section] {
        let history = model.history
        let notes = history.items.filter(\.isBarkNote).count
        let dictations = history.items.count - notes
        return [
            Section("Keep", rows: [
                Row(id: "keep", searchText: "Keep the last retention limit cap history count older removed", view: RetentionRow()),
                Row("On this Mac",
                    detail: "\(Format.number(dictations)) dictation\(dictations == 1 ? "" : "s") and \(Format.number(notes)) note\(notes == 1 ? "" : "s").",
                    keywords: "file storage disk folder") {
                    Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([history.historyURL]) }.cardButton()
                },
            ]),
            Section("Delete", rows: [
                Row(id: "delete-all", searchText: "Delete all dictations notes clear erase history remove", view: DeleteAllRow()),
            ]),
        ]
    }
}

/// How many to keep. A smaller number that would remove dictations at once asks first.
private struct RetentionRow: View {
    @Environment(AppModel.self) private var model
    @State private var pending: Int?

    var body: some View {
        let history = model.history
        SettingsRow("Keep the last") {
            SelectMenu("\(Format.number(history.retentionLimit)) dictations", label: "Keep the last", minWidth: 150) {
                Picker("Keep the last", selection: Binding(get: { history.retentionLimit }, set: { limit in
                    if history.items.count > limit { pending = limit } else { history.setRetentionLimit(limit) }
                })) {
                    ForEach(HistoryStore.retentionChoices, id: \.self) { Text("\(Format.number($0)) dictations").tag($0) }
                }
                .pickerStyle(.inline)
            }
        }
        .confirmationDialog("Remove the \(Format.number(max(0, history.items.count - (pending ?? 0)))) oldest dictations and notes?",
                            isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
                            presenting: pending) { limit in
            Button("Keep the Last \(Format.number(limit))", role: .destructive) { history.setRetentionLimit(limit) }
        } message: { _ in
            Text("They are removed from this Mac now. This can't be undone.")
        }
    }
}

private struct DeleteAllRow: View {
    @Environment(AppModel.self) private var model
    @State private var confirm = false

    var body: some View {
        let count = model.history.items.count
        SettingsRow("Delete all dictations and notes") {
            Button("Delete All…", role: .destructive) { confirm = true }
                .cardButton()
                .foregroundStyle(Crystal.error)
                .disabled(count == 0)
        }
        .confirmationDialog("Delete all \(count) dictations and notes?", isPresented: $confirm) {
            Button("Delete All", role: .destructive) {
                model.open(dictation: nil)
                model.section = .settings
                model.history.deleteAll()
            }
        } message: {
            Text("This can't be undone.")
        }
    }
}

// MARK: - Updates

enum UpdatesSettings {
    typealias Row = SettingsCatalog.Row
    typealias Section = SettingsCatalog.Section

    @MainActor
    static func sections(_ model: AppModel) -> [Section] {
        let updates = model.updates
        return [
            Section("This version", rows: [
                Row(id: "status", searchText: "Updates status check install new version", view: UpdateStatusRow()),
                Row("Current version", detail: nil, keywords: "build number") {
                    Text("\(updates.currentVersion) (\(updates.build))")
                        .font(.mono(12)).foregroundStyle(Crystal.ink2).textSelection(.enabled)
                },
                Row("Channel", detail: updates.channel.explanation + (updates.showsMoveToStableNote ? " You'll move to Stable with the next stable release." : ""),
                    keywords: "nightly stable beta release") {
                    SegmentedChoice("Update channel", selection: Binding(get: { updates.channel }, set: { updates.setChannel($0) }),
                                    options: UpdateChannel.allCases.map { .init($0, $0.title) })
                },
                Row("Last checked", detail: nil, keywords: "updates") {
                    Text(updates.lastChecked.map { $0.formatted(date: .abbreviated, time: .shortened) } ?? "Never")
                        .font(.system(size: 13)).foregroundStyle(Crystal.ink2)
                },
            ]),
        ]
    }
}

private struct UpdateStatusRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let updates = model.updates
        let p = updates.presentation
        HStack(spacing: 12) {
            UpdateGlyph(presentation: p, style: .client, size: 28)
            VStack(alignment: .leading, spacing: 3) {
                Text(p.title).font(.system(size: 14, weight: .medium)).foregroundStyle(Crystal.ink)
                Text(p.detail).font(.system(size: 12)).foregroundStyle(Crystal.ink2).lineLimit(2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(p.accessibilityLabel)
            switch updates.state {
            case .available(let version):
                Button("Install \(version)") { updates.installUpdate() }.buttonStyle(PrimaryButtonStyle())
            case .ready:
                Button("Restart to Update") { updates.relaunchToUpdate() }.buttonStyle(PrimaryButtonStyle())
            default:
                EmptyView()
            }
            Button(updates.state == .checking ? "Checking…" : "Check Now") { updates.checkForUpdates() }
                .cardButton()
                .disabled(updates.state == .checking || updates.state.primaryAction == .none)
        }
        .padding(.horizontal, SettingsMetrics.rowH)
        .padding(.vertical, SettingsMetrics.rowV)
    }
}

// MARK: - About

enum AboutSettings {
    typealias Row = SettingsCatalog.Row
    typealias Section = SettingsCatalog.Section

    @MainActor
    static func sections(_ model: AppModel) -> [Section] {
        let limit = Format.number(model.history.retentionLimit)
        return [
            .custom("about-header", AboutHeader()),
            Section("Details", rows: [
                Row("Bundle identifier", keywords: "about id") {
                    Text(AppInfo.bundleID).font(.mono(12)).foregroundStyle(Crystal.ink2).textSelection(.enabled)
                },
                Row("Speech engines", detail: "FluidAudio and WhisperKit",
                    keywords: "about coreml fluidaudio whisperkit") {
                    EmptyView()
                },
                Row("Settings folder", detail: AppInfo.supportDirectory.path.replacingOccurrences(of: NSHomeDirectory(), with: "~"),
                    keywords: "about files support directory") {
                    Button("Show in Finder") { NSWorkspace.shared.open(AppInfo.supportDirectory) }.cardButton()
                },
            ]),
            Section("Privacy", rows: [
                Row(id: "privacy", searchText: "Privacy audio data uploaded network",
                    view: Text("Bark doesn't save your audio unless you turn on Save recordings to improve models. Your last \(limit) dictations are kept on this Mac. If you use Bark Server, your audio goes to that server and nowhere else. When you correct a dictation, Bark keeps only the words you changed.")
                        .font(.system(size: 13))
                        .lineSpacing(3)
                        .foregroundStyle(Crystal.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, SettingsMetrics.rowH)
                        .padding(.vertical, 14)
                        .frame(maxWidth: .infinity, alignment: .leading)),
            ]),
        ]
    }
}

private struct AboutHeader: View {
    var body: some View {
        HStack(spacing: 14) {
            BrandMark(size: 48)
            VStack(alignment: .leading, spacing: 3) {
                Text(AppInfo.displayName).font(.system(size: 22, weight: .semibold)).tracking(-0.33).foregroundStyle(Crystal.ink)
                Text("Version \(AppInfo.version) (\(AppInfo.build))\(AppInfo.isDevBuild ? " · development build" : "")")
                    .font(.system(size: 13)).foregroundStyle(Crystal.ink2).textSelection(.enabled)
            }
            Spacer()
        }
        .padding(.horizontal, SettingsMetrics.rowH)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}
