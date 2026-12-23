import AppKit
import FairspokenUI
import SwiftUI

/// The four themes: painted or plain, each by day and by night.
enum Theme: CaseIterable {
    case barkLight, barkDark, light, dark

    var painted: Bool { self == .barkLight || self == .barkDark }
    var isDark: Bool { self == .barkDark || self == .dark }

    var title: String {
        switch self {
        case .barkLight: "Bark Light"
        case .barkDark: "Bark Dark"
        case .light: "Light"
        case .dark: "Dark"
        }
    }

    init(painted: Bool, dark: Bool) {
        self = painted ? (dark ? .barkDark : .barkLight) : (dark ? .dark : .light)
    }
}

/// How Bark looks, kept in the user defaults: painted unless someone chose plain, and following
/// the Mac's light and dark mode unless someone chose one. With Increase Contrast the paintings
/// go and the plain colours, which have stronger variants, take over.
@MainActor
@Observable
final class Appearance {
    enum Mode: String { case system, light, dark }

    private static let paintedKey = "AppearancePainted", modeKey = "AppearanceMode"

    private(set) var painted: Bool
    private(set) var mode: Mode
    @ObservationIgnored private var contrastObserver: NSObjectProtocol?

    init() {
        let defaults = UserDefaults.standard
        painted = defaults.object(forKey: Self.paintedKey) as? Bool ?? true
        mode = defaults.string(forKey: Self.modeKey).flatMap(Mode.init) ?? .system
        contrastObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.apply() }
        }
        apply()
    }

    /// Takes a theme. One of the Mac's other mode stops the matching, as it could not show otherwise.
    func choose(_ theme: Theme, systemIsDark: Bool) {
        painted = theme.painted
        if mode != .system || theme.isDark != systemIsDark { mode = theme.isDark ? .dark : .light }
        save()
    }

    /// Follows the Mac, or stays with the mode that shows now.
    func setMatching(_ on: Bool, currentIsDark: Bool) {
        mode = on ? .system : currentIsDark ? .dark : .light
        save()
    }

    /// Screenshots: a theme that is never saved.
    func showcase(_ theme: Theme) {
        painted = theme.painted
        mode = theme.isDark ? .dark : .light
        apply()
    }

    private func save() {
        if AppInfo.screenshotDirectory == nil {
            UserDefaults.standard.set(painted, forKey: Self.paintedKey)
            UserDefaults.standard.set(mode.rawValue, forKey: Self.modeKey)
        }
        apply()
    }

    private func apply() {
        Look.shared.painted = painted && !NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
        NSApp.appearance = switch mode {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
    }
}

/// A theme's painting, filling the space it is given. The quiet copy's tones are squeezed toward
/// the theme's ground, so that sidebar text reads on it.
struct Painting: View {
    var dark: Bool
    var quiet = false

    var body: some View {
        Color.clear
            .overlay {
                Image("Painting-\(dark ? "howl" : "call")\(quiet ? "-quiet" : "")")
                    .resizable()
                    .scaledToFill()
            }
            .clipped()
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}
