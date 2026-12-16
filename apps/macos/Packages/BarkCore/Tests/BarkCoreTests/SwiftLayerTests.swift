import Foundation
import Testing
@testable import BarkCore

/// The Swift names and Codable shapes that the app stores in its settings and history.
@Suite("Swift layer")
struct SwiftLayerTests {
    @Test func stylesKeepTheirSettingsIds() {
        #expect(DictationStyle.ID.allCases.map(\.rawValue) == ["verbatim", "casual", "clean", "email", "document", "notes", "code"])
        #expect(DictationStyle.ID(rawValue: "notes") == .notes)
        #expect(DictationStyle.ID(rawValue: "loud") == nil)
        #expect(DictationStyle.all.first?.name == "Verbatim")
    }

    @Test func styleRulesKeepTheirJSONShapeAndDropBadRules() throws {
        let json = #"{"defaultStyle":"casual","apps":[{"bundleID":"com.apple.mail","style":"clean"},{"bundleID":7}],"sites":[{"host":"example.com","pathPrefix":"/docs","style":"code"}],"categories":{"chat":"clean","nonsense":"clean"}}"#
        let rules = try JSONDecoder().decode(StyleRules.self, from: Data(json.utf8))
        #expect(rules.defaultStyle == .casual)
        #expect(rules.apps.count == 2)
        #expect(rules.apps[0].bundleID == "com.apple.mail")
        #expect(rules.sites[0].id == "example.com/docs")
        #expect(rules.categories == [.chat: .clean])
        let again = try JSONDecoder().decode(StyleRules.self, from: JSONEncoder().encode(rules))
        #expect(again == rules)
    }

    @Test func rulesResolveThroughTheLibrary() {
        var rules = StyleRules()
        let mail = DictationDestination(bundleID: "com.apple.mail", appName: "Mail")
        #expect(rules.resolve(mail).style == .email)
        rules.setApp("com.apple.mail", appName: "Mail", style: .clean)
        #expect(rules.resolve(mail).reason == "Your rule for Mail")
        let page = DictationDestination(bundleID: "com.example.browser", url: "https://www.Example.com/a?q=1")
        #expect(page.host == "example.com")
        #expect(rules.alwaysUseTarget(for: page)?.label == "example.com")
        let applied = rules.alwaysUse(.code, for: page)
        #expect(applied)
        #expect(rules.resolve(page).style == .code)
        #expect(DictationDestination(bundleID: "com.apple.Terminal").isTerminal)
    }

    @Test func editsKeepTheirHistoryShape() throws {
        let edit = CleanupEdit(kind: .selfCorrection, removed: "Tuesday, no wait,")
        let data = try JSONEncoder().encode(edit)
        #expect(String(data: data, encoding: .utf8)?.contains(#""kind":"selfCorrection""#) == true)
        #expect(try JSONDecoder().decode(CleanupEdit.self, from: data) == edit)
        let unknown = try JSONDecoder().decode(CleanupEdit.self, from: Data(#"{"kind":"future","removed":"x"}"#.utf8))
        #expect(unknown.kind == .formatting)
    }

    @Test func appCategoriesUseTheSharedIds() {
        #expect(AppCategory.of(bundleID: "com.tinyspeck.slackmacgap").rawValue == "messaging")
        #expect(AppCategory.of(bundleID: nil) == .other)
    }
}
