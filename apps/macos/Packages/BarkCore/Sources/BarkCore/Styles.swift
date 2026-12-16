import Foundation

// The Swift names and methods for the style types that bark-core defines. The logic is in
// crates/bark-core/src/style.rs; these extensions only forward to the generated bindings and add
// the conformances that the app needs to store the types in its settings.

/// How a dictation is shaped for where it is going.
public struct DictationStyle: Identifiable, Equatable, Sendable {
    public typealias ID = DictationStyleId

    public var id: ID
    public var name: String
    public var summary: String

    public static let all: [DictationStyle] = ID.allCases.map(DictationStyle.init(id:))

    public init(id: ID) {
        self.id = id
        name = id.displayName
        summary = id.summary
    }
}

extension DictationStyleId: RawRepresentable, CaseIterable, Codable {
    public init?(rawValue: String) {
        guard let style = dictationStyleFromRawValue(rawValue: rawValue) else { return nil }
        self = style
    }

    public var rawValue: String { dictationStyleRawValue(style: self) }

    public static var allCases: [DictationStyleId] { allDictationStyles() }

    public var displayName: String { dictationStyleDisplayName(style: self) }
    public var summary: String { dictationStyleSummary(style: self) }
    /// Styles whose layout is pasted as rich text too.
    public var producesHTML: Bool { dictationStyleProducesHtml(style: self) }
}

extension DictationDestination {
    /// Where a dictation is going. The address keeps only its scheme, host and path.
    public init(bundleID: String? = nil, appName: String? = nil, windowTitle: String? = nil, url: String? = nil,
                isSingleLineField: Bool = false, isSecureField: Bool = false) {
        self = makeDestination(bundleId: bundleID, appName: appName, windowTitle: windowTitle, url: url,
                               isSingleLineField: isSingleLineField, isSecureField: isSecureField)
    }

    public var bundleID: String? {
        get { bundleId }
        set { bundleId = newValue }
    }

    public var isTerminal: Bool { destinationIsTerminal(destination: self) }

    /// A reply ("Re: Thursday's clinic"), from the window title.
    public var isReply: Bool { destinationIsReply(destination: self) }

    /// Only http and https addresses, cut to the scheme, the host (lowercased, without "www.")
    /// and the path.
    public static func sanitize(_ raw: String) -> (url: String, host: String, path: String)? {
        sanitizeUrl(raw: raw).map { ($0.url, $0.host, $0.path) }
    }
}

extension AppStyleRule: Identifiable, Codable {
    public init(bundleID: String, appName: String? = nil, style: DictationStyle.ID) {
        self.init(bundleId: bundleID, appName: appName, style: style)
    }

    public var bundleID: String {
        get { bundleId }
        set { bundleId = newValue }
    }

    public var id: String { bundleId }

    enum CodingKeys: String, CodingKey { case bundleID, appName, style }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.init(bundleId: c.lenient(String.self, .bundleID) ?? "", appName: c.lenient(String.self, .appName),
                  style: c.lenient(DictationStyle.ID.self, .style) ?? .clean)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(bundleId, forKey: .bundleID)
        try c.encodeIfPresent(appName, forKey: .appName)
        try c.encode(style, forKey: .style)
    }
}

extension SiteStyleRule: Identifiable, Codable {
    public init(host: String, style: DictationStyle.ID) {
        self.init(host: host, pathPrefix: nil, style: style)
    }

    public var id: String { host + (pathPrefix ?? "") }

    enum CodingKeys: String, CodingKey { case host, pathPrefix, style }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.init(host: c.lenient(String.self, .host) ?? "", pathPrefix: c.lenient(String.self, .pathPrefix),
                  style: c.lenient(DictationStyle.ID.self, .style) ?? .clean)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(host, forKey: .host)
        try c.encodeIfPresent(pathPrefix, forKey: .pathPrefix)
        try c.encode(style, forKey: .style)
    }
}

extension StyleCategory: RawRepresentable, CaseIterable, Identifiable, Codable {
    public init?(rawValue: String) {
        guard let category = styleCategoryFromRawValue(rawValue: rawValue) else { return nil }
        self = category
    }

    public var rawValue: String { styleCategoryRawValue(category: self) }
    public static var allCases: [StyleCategory] { allStyleCategories() }
    public var id: String { rawValue }
    public var name: String { styleCategoryName(category: self) }
    /// A few of the apps and sites in the kind, for the settings row.
    public var examples: String { styleCategoryExamples(category: self) }
    /// The style that Bark gives the kind unless the user changes it.
    public var builtInStyle: DictationStyle.ID { styleCategoryBuiltInStyle(category: self) }

    /// The kind that a built-in default belongs to.
    public static func of(builtIn style: DictationStyle.ID) -> StyleCategory? {
        styleCategoryOfBuiltIn(style: style)
    }
}

extension StyleResolution {
    public typealias Source = StyleSource

    public init(style: DictationStyle.ID, reason: String, source: Source) {
        self.init(style: style, reason: reason, source: source, allowsMultiline: true, allowsRichText: true)
    }
}

extension RuleTarget {
    /// "Mail", "mail.example.com".
    public var label: String { ruleTargetLabel(target: self) }
}

extension StyleRules: Codable {
    public typealias RuleTarget = BarkCore.RuleTarget

    public init(defaultStyle: DictationStyle.ID = .clean, apps: [AppStyleRule] = [], sites: [SiteStyleRule] = []) {
        self.init(defaultStyle: defaultStyle, apps: apps, sites: sites, categories: [:])
    }

    public static var maxRules: Int { Int(styleRulesMaxRules()) }

    enum CodingKeys: String, CodingKey { case defaultStyle, apps, sites, categories }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let raw = c.lenient([String: String].self, .categories) ?? [:]
        var categories: [StyleCategory: DictationStyle.ID] = [:]
        for (key, value) in raw {
            if let category = StyleCategory(rawValue: key), let style = DictationStyle.ID(rawValue: value) {
                categories[category] = style
            }
        }
        self.init(defaultStyle: c.lenient(DictationStyle.ID.self, .defaultStyle) ?? .clean,
                  apps: c.lenient([LenientElement<AppStyleRule>].self, .apps)?.compactMap(\.value) ?? [],
                  sites: c.lenient([LenientElement<SiteStyleRule>].self, .sites)?.compactMap(\.value) ?? [],
                  categories: categories)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(defaultStyle, forKey: .defaultStyle)
        try c.encode(apps, forKey: .apps)
        try c.encode(sites, forKey: .sites)
        let raw = Dictionary(uniqueKeysWithValues: categories.map { ($0.key.rawValue, $0.value.rawValue) })
        try c.encode(raw, forKey: .categories)
    }

    /// The style for `destination`: the user's rule for the app, then for the site, then
    /// Bark's defaults by site and by app, then the user's default.
    public func resolve(_ destination: DictationDestination, override: DictationStyle.ID? = nil) -> StyleResolution {
        resolveStyle(rules: self, destination: destination, chosen: override)
    }

    /// Trimmed, with blank and duplicate rules dropped (the later one wins) and hosts lowercased.
    public func normalized() -> StyleRules { styleRulesNormalized(rules: self) }

    /// The style that a kind of app gets: the user's choice, else the built-in one.
    public func style(for category: StyleCategory) -> DictationStyle.ID {
        styleRulesStyleFor(rules: self, category: category)
    }

    /// Gives a whole kind of app a style. Its built-in style clears the choice.
    public mutating func setCategory(_ category: StyleCategory, style: DictationStyle.ID) {
        self = styleRulesSetCategory(rules: self, category: category, style: style)
    }

    public mutating func setApp(_ bundleID: String, appName: String? = nil, style: DictationStyle.ID) {
        self = styleRulesSetApp(rules: self, bundleId: bundleID, appName: appName, style: style)
    }

    public mutating func removeApp(_ bundleID: String) {
        self = styleRulesRemoveApp(rules: self, bundleId: bundleID)
    }

    public mutating func setSite(_ host: String, pathPrefix: String? = nil, style: DictationStyle.ID) {
        self = styleRulesSetSite(rules: self, host: host, pathPrefix: pathPrefix, style: style)
    }

    public mutating func removeSite(_ host: String, pathPrefix: String? = nil) {
        self = styleRulesRemoveSite(rules: self, host: host, pathPrefix: pathPrefix)
    }

    /// The rule that "Always use this for" would write for `destination`. Nil for a terminal or
    /// a secure field, which are always verbatim, and when there is no app to attach a rule to.
    public func alwaysUseTarget(for destination: DictationDestination) -> RuleTarget? {
        styleRulesAlwaysUseTarget(rules: self, destination: destination)
    }

    /// "Always use this for" the destination's app or site. False when no rule could apply.
    @discardableResult
    public mutating func alwaysUse(_ style: DictationStyle.ID, for destination: DictationDestination) -> Bool {
        guard let rules = styleRulesAlwaysUse(rules: self, style: style, destination: destination) else { return false }
        self = rules
        return true
    }

    /// Bundle id prefixes and the style that Bark gives them unless the user says otherwise.
    public static var builtInApps: [(prefix: String, style: DictationStyle.ID)] {
        builtInAppStyles().map { ($0.prefix, $0.style) }
    }

    public static func builtInAppStyle(bundleID: String?) -> DictationStyle.ID? {
        BarkCore.builtInAppStyle(bundleId: bundleID)
    }

    public static func builtInSiteStyle(host: String, path: String = "/") -> DictationStyle.ID? {
        BarkCore.builtInSiteStyle(host: host, path: path)
    }
}

extension AppCategory: RawRepresentable, CaseIterable {
    public init?(rawValue: String) {
        guard let category = Self.allCases.first(where: { $0.rawValue == rawValue }) else { return nil }
        self = category
    }

    /// The id that the desktop app uses too (`AppCategory::id` in bark-core).
    public var rawValue: String {
        switch self {
        case .messaging: "messaging"
        case .email: "email"
        case .docs: "docs"
        case .code: "code"
        case .terminal: "terminal"
        case .other: "other"
        }
    }

    public static var allCases: [AppCategory] { [.messaging, .email, .docs, .code, .terminal, .other] }

    public static func of(bundleID: String?) -> AppCategory { appCategoryOf(bundleId: bundleID) }
}
