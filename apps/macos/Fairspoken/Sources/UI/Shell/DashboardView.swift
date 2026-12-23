import FairspokenCore
import FairspokenUI
import FairspokenUpdates
import SwiftUI

/// The main window: the dictation history as a thread list down the left, and the main area
/// beside it as an inset card under a breadcrumb top bar. On the painted themes one painting fills
/// the window: the sidebar sits on its quiet copy, Home shows it in full, and every other page
/// covers it with an opaque ground. The sidebar collapses with its button, View › Hide Sidebar
/// or ⌃⌘S. With nothing selected the main area is Home, the new-dictation screen; a selected row
/// opens that dictation; Models, Post-training and Settings come from the sidebar's foot.
struct DashboardView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static let sidebarWidth: CGFloat = 276
    /// The main area's gap to the window's edges, and its corners.
    static let inset: CGFloat = 8
    static let corner: CGFloat = 14

    /// Home without a dictation open, the one page that shows the painting.
    private var isHome: Bool { model.section == .home && model.history.item(model.selectedDictationID) == nil }

    var body: some View {
        HStack(spacing: 0) {
            if model.sidebarVisible {
                Group {
                    if model.section == .settings { SettingsSidebar() } else { HistorySidebar() }
                }
                    .frame(width: Self.sidebarWidth)
                    .frame(maxHeight: .infinity)
                    .transition(.move(edge: .leading))
            }
            VStack(spacing: 0) {
                // Above the page, on the ground colour: a page scrolled up passes under it.
                TopBar()
                    .background(isHome ? .clear : Crystal.canvas)
                    .zIndex(1)
                detail
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .updateToast(model.updates, style: .client)
            .clipShape(.rect(cornerRadius: Self.corner, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: Self.corner, style: .continuous).strokeBorder(Crystal.hairline)
                    .allowsHitTesting(false)
            }
            .padding([.top, .bottom, .trailing], Self.inset)
            .padding(.leading, model.sidebarVisible ? 0 : Self.inset)
        }
        // The top bar and the sidebar's header take the title bar's place, beside the traffic lights.
        .ignoresSafeArea(.container, edges: .top)
        .background { WindowGround(showsPainting: isHome, leading: model.sidebarVisible ? Self.sidebarWidth : Self.inset) }
        .environment(\.surfaceStyle, .plain)
        .tint(Crystal.primary)
        .animation(Motion.unlessReduced(Motion.normal, reduceMotion), value: model.sidebarVisible)
        .screenshotActive()
        .frame(minWidth: 960, minHeight: 640)
        .overlay {
            if model.paletteOpen {
                CommandPalette().transition(.opacity)
            }
        }
        .animation(Motion.unlessReduced(Motion.fast, reduceMotion), value: model.paletteOpen)
        .background {
            // ⌘K: the search-and-commands palette.
            Button("Search and Commands") { model.paletteOpen.toggle() }
                .keyboardShortcut("k", modifiers: .command)
                .hidden()
                .accessibilityHidden(true)
            // ⌘F: in Settings the settings' search field, elsewhere the thread list's. One
            // button, since of two with the same key equivalent SwiftUI only ever runs the first.
            Button(model.section == .settings ? "Search Settings" : "Find") {
                if !model.sidebarVisible { model.sidebarVisible = true }
                if model.section == .settings {
                    model.settingsSearchFocusPending = true
                } else {
                    model.searchFocusPending = true
                }
            }
            .keyboardShortcut("f", modifiers: .command)
            .hidden()
            .accessibilityHidden(true)
            // In Settings, esc goes back to the dictations. A key equivalent beats the focused
            // field, so esc is left to the search while it holds a query (it clears it), to a
            // pairing in progress (it cancels it) and to the ⌘K palette while it is open (it
            // closes it).
            if model.section == .settings {
                if model.settingsQuery.isEmpty && model.hostFinder.pairing == nil && !model.paletteOpen {
                    Button("Back") { model.open(dictation: nil) }
                        .keyboardShortcut(.cancelAction)
                        .hidden()
                        .accessibilityHidden(true)
                }
            }
        }
        .onAppear { if model.settings.settings.transcriptionLocation == .remoteHost { model.hostStatus.refresh() } }
        // On the dashboard rather than Home, so moving to another section never drops the test
        // without ending it.
        .sheet(isPresented: Binding(get: { model.speedTest.isPresented }, set: { model.speedTest.isPresented = $0 })) {
            SpeedTestSheet().environment(model)
        }
        .sheet(isPresented: Binding(get: { model.appStylesAddPresented }, set: { model.appStylesAddPresented = $0 })) {
            AddStyleRuleSheet().environment(model)
        }
    }

    @ViewBuilder private var detail: some View {
        Group {
            switch model.section {
            case .home:
                if let item = model.history.item(model.selectedDictationID) {
                    DictationDetailView(item: item).id(item.id)
                } else {
                    HomeView()
                }
            case .models: ModelsView()
            case .training: PostTrainingView()
            case .settings: SettingsView()
            }
        }
        .transition(.opacity)
        .animation(Motion.unlessReduced(Motion.fast, reduceMotion), value: model.section)
    }
}

/// What the window's content sits on. The painting is laid out once for the whole window, so the
/// quiet copy under the sidebar and the full one on Home line up as a single picture.
private struct WindowGround: View {
    var showsPainting: Bool
    /// Where the main area starts.
    var leading: CGFloat
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let painted = Look.shared.painted
        ZStack {
            if painted { Painting(dark: scheme == .dark, quiet: true) } else { Crystal.window }
            Group {
                if painted && showsPainting { Painting(dark: scheme == .dark) } else { Crystal.canvas }
            }
            .mask {
                RoundedRectangle(cornerRadius: DashboardView.corner, style: .continuous)
                    .padding([.top, .bottom, .trailing], DashboardView.inset)
                    .padding(.leading, leading)
            }
        }
        .ignoresSafeArea()
        .accessibilityHidden(true)
    }
}

extension AppModel.Section {
    /// Its key with ⌘ (View menu): 1 for Home through 4 for Settings.
    var shortcutNumber: Int { (Self.allCases.firstIndex(of: self) ?? 0) + 1 }

    /// The section's glyph at the sidebar's foot.
    var sidebarSymbol: String {
        switch self {
        case .home: "house"
        case .models: "square.3.layers.3d"
        case .training: "waveform.path.ecg"
        case .settings: "slider.horizontal.3"
        }
    }
}

/// Room for the traffic lights at the window's top leading corner.
enum WindowChrome {
    /// Where the first control after the traffic lights starts.
    static let afterLights: CGFloat = 90
}

// MARK: - Top bar

/// The main area's top bar: where you are as a breadcrumb, and the tools for that screen (the
/// microphone on Home; the actions card's toggle on a dictation). Dragging its empty space moves
/// the window, as a title bar does.
private struct TopBar: View {
    @Environment(AppModel.self) private var model
    @AppStorage("DictationPanelHidden") private var panelHidden = false

    var body: some View {
        HStack(spacing: 10) {
            if !model.sidebarVisible {
                // Where the sidebar's header puts it, so it never moves under the traffic lights.
                SidebarToggle().padding(.leading, WindowChrome.afterLights - DashboardView.inset)
            }
            Breadcrumb()
            Spacer(minLength: 12)
            tools
        }
        .padding(.leading, model.sidebarVisible ? 24 : 0)
        .padding(.trailing, 12)
        // Centred on the traffic lights, although the card starts below the window's edge.
        .frame(height: Layout.topBar - 2 * DashboardView.inset)
        .padding(.bottom, DashboardView.inset)
        .background {
            Color.clear.contentShape(.rect).gesture(WindowDragGesture())
        }
    }

    @ViewBuilder private var tools: some View {
        switch model.section {
        case .home:
            if model.history.item(model.selectedDictationID) != nil {
                IconButton(symbol: "sidebar.right", label: panelHidden ? "Show actions" : "Hide actions", on: !panelHidden) {
                    panelHidden.toggle()
                }
            } else {
                MicPicker()
            }
        default:
            EmptyView()
        }
    }
}

/// "Home", "Mail / Revised quote for Aoife", "Settings / Transcription".
private struct Breadcrumb: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack(spacing: 8) {
            switch model.section {
            case .home:
                if let item = model.history.item(model.selectedDictationID) {
                    AppMonogram(appName: DictationText.monogramName(item), bundleID: item.appBundleId, isNote: item.isBarkNote, size: 20)
                    Button(DictationText.appName(item)) { model.open(dictation: nil) }
                        .buttonStyle(.plain)
                        .foregroundStyle(Crystal.ink2)
                        .help("Back to Home (esc)")
                    separator
                    Text(DictationText.title(item)).foregroundStyle(Crystal.ink).fontWeight(.medium)
                        .lineLimit(1).truncationMode(.tail)
                        .frame(maxWidth: 440, alignment: .leading)
                }
            case .settings:
                Button("Settings") { model.settingsQuery = ""; model.settingsTab = .general }
                    .buttonStyle(.plain).foregroundStyle(Crystal.ink2)
                separator
                current(model.settingsQuery.trimmingCharacters(in: .whitespaces).isEmpty ? model.settingsTab.title : "Search")
            default:
                current(model.section.title)
            }
        }
        .font(.system(size: 15))
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    private var separator: some View {
        Text("/").foregroundStyle(Crystal.ink3.opacity(0.6)).accessibilityHidden(true)
    }

    private func current(_ title: String) -> some View {
        Text(title).fontWeight(.medium).foregroundStyle(Crystal.ink).lineLimit(1)
    }
}

/// The sidebar's button, beside the traffic lights.
struct SidebarToggle: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        IconButton(symbol: "sidebar.left", label: model.sidebarVisible ? "Hide sidebar" : "Show sidebar",
                   help: model.sidebarVisible ? "Hide sidebar (⌃⌘S)" : "Show sidebar (⌃⌘S)") {
            model.sidebarVisible.toggle()
        }
    }
}

// MARK: - Microphone

/// The microphone dictation listens on: an outline button that opens the list.
struct MicPicker: View {
    @Environment(AppModel.self) private var model
    @State private var names: [String] = []
    @State private var hovered = false

    var body: some View {
        let current = model.settings.settings.audioDevice
        Menu {
            Picker("Microphone", selection: Binding(get: { current }, set: { v in model.settings.update { $0.audioDevice = v } })) {
                Text("System default\(Microphones.defaultName().map { " (\($0))" } ?? "")").tag("")
                ForEach(names, id: \.self) { Text($0).tag($0) }
            }
            .pickerStyle(.inline)
            Divider()
            Button("Microphone Settings…") { model.settingsTab = .general; model.section = .settings }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "mic").font(.system(size: 12)).foregroundStyle(Crystal.ink2)
                Text(Microphones.displayName(for: current)).lineLimit(1)
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(Crystal.ink2)
            }
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(Crystal.ink)
            .padding(.horizontal, 9)
            .frame(height: 28)
            .background(hovered ? Crystal.rowHover : Crystal.well, in: .rect(cornerRadius: Radius.control, style: .continuous))
            // Opaque, as it sits on Home's painting.
            .background(Crystal.card, in: .rect(cornerRadius: Radius.control, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: Radius.control, style: .continuous).strokeBorder(Crystal.input))
            .contentShape(.rect)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        .onHover { hovered = $0 }
        .help("Microphone")
        .accessibilityLabel("Microphone, \(Microphones.displayName(for: current))")
        .onAppear { names = Microphones.names() }
    }
}

extension UpdateStyle {
    /// The client's blue, with the warning colour.
    static var client: UpdateStyle {
        UpdateStyle(accent: Crystal.primary, warning: Crystal.warn, onAccent: Crystal.onAccent, surface: Crystal.card)
    }
}
