import AppKit
import SwiftUI

/// Brand tokens for the dictation client: the one blue for the action about to happen, neutral
/// greys, and the red of a live microphone.
public enum Brand {
    public static var accent: Color { Crystal.clientAccent }
    public static var secondary: Color { Crystal.ink2 }
    public static var live: Color { Crystal.live }
}

/// Whether the painted themes are on. Every `Crystal` token reads it, so a view that draws with
/// one redraws when it changes. Bark sets it; Bark Server never does and stays plain.
@Observable
public final class Look {
    public static let shared = Look()
    public var painted = false
}

/// The shared tokens, for Bark and Bark Server, in one of two palettes: `Palette.plain` (neutral
/// greys) and `Palette.painted` (cream and midnight blue, to sit with the paintings). Each has a
/// light and a dark side. Every surface is opaque: nothing lets the desktop show through. Text
/// tokens hold at least 4.5:1 on every surface that they sit on.
public enum Crystal {
    private static var palette: Palette { Look.shared.painted ? .painted : .plain }

    // MARK: Surfaces

    /// Behind the sidebar and round the main area, where there is no painting.
    public static var window: Color { palette.window }
    /// The ground that pages sit on.
    public static var canvas: Color { palette.canvas }
    /// A card, popover, menu or composer: one step up from the ground.
    public static var card: Color { palette.card }
    /// What you said: the bubble of a dictation, a step above a card.
    public static var message: Color { palette.message }
    /// The selected row in a list (the sidebar's thread list, menus).
    public static var selected: Color { palette.selected }

    // MARK: Text

    /// Primary text.
    public static var ink: Color { palette.ink }
    /// Muted text: descriptions, controls at rest.
    public static var ink2: Color { palette.ink2 }
    /// Secondary labels: timestamps, metadata, group headings.
    public static var ink3: Color { palette.ink3 }

    // MARK: Lines and fills

    /// Borders and dividers.
    public static var hairline: Color { palette.hairline }
    /// Fainter dividers between rows inside a grouped card.
    public static var hairlineSoft: Color { palette.hairlineSoft }
    /// The edge of an outline control (buttons, selects, fields).
    public static var input: Color { palette.input }
    /// The flat fill of an outline control, a field or a keycap.
    public static var well: Color { palette.well }
    /// A keyboard hint's fill.
    public static var keyFill: Color { palette.keyFill }

    // MARK: Rows

    /// A row under the pointer.
    public static var rowHover: Color { palette.rowHover }
    /// A row under the pointer, in the sidebar.
    public static var chromeHover: Color { rowHover }
    /// The selected row in the sidebar.
    public static var chromeSelected: Color { selected }

    // MARK: Accents and status

    /// The primary action: Bark's blue.
    public static var primary: Color { palette.primary }
    /// The client's accent is the primary blue.
    public static var clientAccent: Color { primary }
    /// Text and glyphs on `primary`: white in light mode, near-black on the lighter blue of dark mode.
    public static var onAccent: Color { palette.onAccent }
    /// Bark Server shares the same blue.
    public static var serverAccent: Color { primary }
    /// Information and diff additions.
    public static var info: Color { palette.info }
    /// Diff removals.
    public static var removed: Color { palette.removed }
    /// The microphone is on.
    public static var recording: Color { palette.recording }
    /// "Ready" and other good news stay neutral: the brand has no green.
    public static var ok: Color { ink2 }
    public static var warn: Color { palette.warn }
    public static var error: Color { palette.error }
    /// The microphone is on.
    public static var live: Color { recording }

    /// Fills for small icon tiles (permissions, settings): kept to the palette's hues, no green
    /// or purple.
    public enum Tile {
        public static let orange = Color(hex: 0xEA6A0A, dark: 0xFF8904)
        public static let indigo = Color(hex: 0x2350D8, dark: 0x7BA4FF)
        public static let purple = indigo
        public static let gray = Color(hex: 0x71717A, dark: 0x99A1AF)
        public static let green = gray
        public static let blue = indigo
        public static let red = Color(hex: 0xDC2626, dark: 0xFB5A4A)
        public static let teal = Color(hex: 0x0284C7, dark: 0x00BCFF)
    }
}

/// One look's colours, each with a light and a dark side.
struct Palette {
    var window, canvas, card, message, selected: Color
    var ink, ink2, ink3: Color
    var hairline, hairlineSoft, input, well, keyFill, rowHover: Color
    var primary, onAccent, info, removed, recording, warn, error: Color

    /// Neutral greys, with an Increase Contrast variant for text and lines.
    static let plain = Palette(
        window: Color(hex: 0xF4F4F6, dark: 0x000000),
        canvas: Color(hex: 0xFFFFFF, dark: 0x0B0B0B),
        card: Color(hex: 0xFFFFFF, dark: 0x141414, highContrast: (0xFFFFFF, 0x181818)),
        message: Color(hex: 0xEBEBED, dark: 0x1E1E1E, highContrast: (0xE2E2E5, 0x262626)),
        selected: Color(hex: 0xE6E6E9, dark: 0x1F2023, highContrast: (0xD8D8DC, 0x2A2B2F)),
        ink: Color(hex: 0x18181B, dark: 0xF5F5F5, highContrast: (0x000000, 0xFFFFFF)),
        ink2: Color(hex: 0x52525B, dark: 0xA3A3A3, highContrast: (0x2E2E33, 0xD6D6D6)),
        ink3: Color(hex: 0x63636B, dark: 0x8F8F8F, highContrast: (0x46464B, 0xB8B8B8)),
        hairline: line(0.10, 0.09, 0.32, 0.30),
        hairlineSoft: line(0.07, 0.06, 0.28, 0.26),
        input: line(0.16, 0.12, 0.45, 0.40),
        well: line(0.035, 0.035),
        keyFill: line(0.06, 0.07),
        rowHover: line(0.04, 0.05),
        primary: Color(hex: 0x2350D8, dark: 0x5B8CFF, highContrast: (0x123A9E, 0x8FB2FF)),
        onAccent: Color(hex: 0xFFFFFF, dark: 0x04102E),
        info: Color(hex: 0x2350D8, dark: 0x7BA4FF, highContrast: (0x1E3A8A, 0xA9C4FF)),
        removed: Color(hex: 0xB23A1C, dark: 0xFF9A72, highContrast: (0x8A2A12, 0xFFB79B)),
        recording: Color(hex: 0xDC2626, dark: 0xFB5A4A),
        warn: Color(hex: 0x92400E, dark: 0xFFB900),
        error: Color(hex: 0xB91C1C, dark: 0xFF6467))

    /// Cream paper and warm ink by day, midnight blue and cream by night. With Increase Contrast
    /// Bark uses `plain` instead, so there is no variant for it here.
    static let painted = Palette(
        window: Color(hex: 0xE9E6D6, dark: 0x0A0F20),
        canvas: Color(hex: 0xF9F1DF, dark: 0x090D1B),
        card: Color(hex: 0xFFFAF0, dark: 0x111729),
        message: Color(hex: 0xF0E6CF, dark: 0x1A2136),
        selected: wash(0.10, 0.14),
        ink: Color(hex: 0x190D08, dark: 0xF9F1DF),
        ink2: Color(hex: 0x55463B, dark: 0xBDBBC0),
        ink3: Color(hex: 0x665648, dark: 0xA09FAB),
        hairline: wash(0.13, 0.12),
        hairlineSoft: wash(0.09, 0.08),
        input: wash(0.20, 0.17),
        well: wash(0.035, 0.04),
        keyFill: wash(0.06, 0.08),
        rowHover: wash(0.055, 0.07),
        primary: Color(hex: 0x2350D8, dark: 0x7BA4FF),
        onAccent: Color(hex: 0xFFFFFF, dark: 0x081030),
        info: Color(hex: 0x2350D8, dark: 0x7BA4FF),
        removed: Color(hex: 0xA3341F, dark: 0xFF9B80),
        recording: Color(hex: 0xD82D1C, dark: 0xFF6B4A),
        warn: Color(hex: 0x86400A, dark: 0xFFC24A),
        error: Color(hex: 0xB0201A, dark: 0xFF8070))

    /// Black over light, white over dark.
    private static func line(_ light: CGFloat, _ dark: CGFloat, _ strongLight: CGFloat? = nil, _ strongDark: CGFloat? = nil) -> Color {
        Color(light: NSColor(white: 0, alpha: light), dark: NSColor(white: 1, alpha: dark),
              highContrastLight: strongLight.map { NSColor(white: 0, alpha: $0) },
              highContrastDark: strongDark.map { NSColor(white: 1, alpha: $0) })
    }

    /// Warm ink over cream, cream over midnight.
    private static func wash(_ light: CGFloat, _ dark: CGFloat) -> Color {
        Color(light: NSColor(srgbRed: 25 / 255, green: 13 / 255, blue: 8 / 255, alpha: light),
              dark: NSColor(srgbRed: 249 / 255, green: 241 / 255, blue: 223 / 255, alpha: dark))
    }
}

/// Corner radii: controls, cards and grouped settings, the composer.
public enum Radius {
    /// Buttons, rows, selects, menus.
    public static let control: CGFloat = 8
    /// Cards and grouped lists.
    public static let card: CGFloat = 12
    /// The composer and the dictation bubble.
    public static let composer: CGFloat = 16
}

/// How content surfaces are drawn. Bark Server keeps `.solid`; Bark sets `.plain`. Both are now
/// the same opaque card on the ground (`Crystal.card`, a hairline edge, 12 pt corners); the
/// distinction stays so either app can diverge again without touching every screen.
public enum SurfaceStyle: Sendable {
    case solid, plain
}

extension EnvironmentValues {
    @Entry public var surfaceStyle: SurfaceStyle = .solid
}

/// Bark's surfaces under their older names.
public enum Plain {
    /// The window's ground behind the content.
    public static var ground: Color { Crystal.canvas }
    /// A content card's fill.
    public static var card: Color { Crystal.card }
    /// A raised control on a card.
    public static var raised: Color { Crystal.message }
    /// A card's edge.
    public static var edge: Color { Crystal.hairline }
    /// Corner radius of a content card.
    public static let radius: CGFloat = Radius.card
}

/// The type scale: the system font (and system mono for data), 13 pt controls, 14 pt rows.
public enum TypeScale {
    /// 11 pt: keycaps, badges, column headings.
    public static let micro = Font.system(size: 11)
    /// 12 pt: captions and secondary lines.
    public static let meta = Font.system(size: 12)
    /// 13 pt: body text and controls.
    public static let body = Font.system(size: 13)
    /// 15 pt: card and section headings.
    public static let heading = Font.system(size: 15, weight: .semibold)
    /// 14 pt medium: row titles.
    public static let row = Font.system(size: 14, weight: .medium)
    /// 15 pt: dictated text.
    public static let dictated = Font.system(size: 15)
    /// 22 pt semibold: page titles.
    public static let title = Font.system(size: 22, weight: .semibold)
    /// 28 pt: onboarding titles and headline numbers.
    public static let display = Font.system(size: 28, weight: .semibold)
}

/// Motion: 120–260 ms, ease-out, and none at all with Reduce Motion.
public enum Motion {
    public static let fastDuration = 0.12
    public static let normalDuration = 0.18
    public static let deliberateDuration = 0.26

    /// The standard ease-out curve (0.2, 0.8, 0.2, 1).
    public static func ease(_ duration: Double) -> Animation {
        .timingCurve(0.2, 0.8, 0.2, 1, duration: duration)
    }

    public static var fast: Animation { ease(fastDuration) }
    public static var normal: Animation { ease(normalDuration) }
    public static var deliberate: Animation { ease(deliberateDuration) }

    /// `animation`, or nil with Reduce Motion.
    public static func unlessReduced(_ animation: Animation, _ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : animation
    }
}

/// Bark Server's window ground: the plain canvas. (It was a sheen with a wash of colour; the
/// look has no gradients now.) `accent` is ignored and kept for source compatibility.
public struct CrystalBackground: View {
    public var accent: Color
    public init(accent: Color = Crystal.serverAccent) { self.accent = accent }

    public var body: some View {
        Crystal.canvas
            .ignoresSafeArea()
            .accessibilityHidden(true)
    }
}

/// The plain ground of a sheet or the setup guide.
public struct PlainBackground: View {
    public init() {}

    public var body: some View {
        Crystal.canvas
            .ignoresSafeArea()
            .accessibilityHidden(true)
    }
}

extension Color {
    public init(light: NSColor, dark: NSColor, highContrastLight: NSColor? = nil, highContrastDark: NSColor? = nil) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            switch appearance.bestMatch(from: [.aqua, .darkAqua, .vibrantLight, .vibrantDark,
                                               .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua]) {
            case .accessibilityHighContrastDarkAqua?: highContrastDark ?? dark
            case .accessibilityHighContrastAqua?: highContrastLight ?? light
            case .darkAqua?, .vibrantDark?: dark
            default: light
            }
        })
    }

    public init(hex: UInt32, dark: UInt32, highContrast: (light: UInt32, dark: UInt32)? = nil) {
        func ns(_ v: UInt32) -> NSColor {
            NSColor(srgbRed: CGFloat((v >> 16) & 0xFF) / 255, green: CGFloat((v >> 8) & 0xFF) / 255, blue: CGFloat(v & 0xFF) / 255, alpha: 1)
        }
        self.init(light: ns(hex), dark: ns(dark),
                  highContrastLight: highContrast.map { ns($0.light) }, highContrastDark: highContrast.map { ns($0.dark) })
    }
}

extension Font {
    /// Numerals for stats: the system face with tabular digits.
    public static func mvNumber(_ size: CGFloat, weight: Font.Weight = .semibold) -> Font {
        .system(size: size, weight: weight).monospacedDigit()
    }

    /// System mono at `size` (timings, word diffs, model sizes).
    public static func mono(_ size: CGFloat, weight: Font.Weight = .regular) -> Font {
        .system(size: size, weight: weight, design: .monospaced)
    }

    /// Measured data (timings, addresses): the brand sets data in mono.
    public static func fsData(_ style: Font.TextStyle = .callout, weight: Font.Weight = .regular) -> Font {
        .system(style, design: .monospaced).weight(weight)
    }
}
