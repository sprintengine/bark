import FairspokenCore
import Foundation

/// The cleanup tagger that the host's cleanup uses, when the owner has put a model on this Mac
/// (PROTOCOL.md, "The cleanup tagger"). The host looks for a model directory in the
/// `cleanup-tagger` folder next to its config file. `FAIRSPOKEN_HOST_CLEANUP_TAGGER`, then
/// `cleanupTagger` in the config file, can name another folder, or `off`. The Rust host's
/// `cleanup_tagger.rs` does the same.
///
/// A model that cannot be loaded is logged in one line, and the rules clean up dictations as
/// they do without a model. It never stops the host.
public enum CleanupTaggerLoader {
    public static let environmentVariable = "FAIRSPOKEN_HOST_CLEANUP_TAGGER"
    public static let defaultFolder = "cleanup-tagger"
    /// Two threads take a 400-word dictation from 41 ms on one thread to 35 ms. More gain
    /// almost nothing and take cores from the speech model.
    static let threads: UInt32 = 2

    public enum Source: Equatable, Sendable {
        /// The environment or the config file said `off`.
        case off(origin: String)
        /// A folder that the environment or the config file named. It must hold a model.
        case named(URL, origin: String)
        /// The default folder, which may not exist.
        case defaultFolder(URL)
    }

    /// `FAIRSPOKEN_HOST_CLEANUP_TAGGER` when it is set, else `cleanupTagger` in the config file,
    /// else the default folder next to the config file. A relative path in the file is relative
    /// to the file's folder.
    public static func source(environment: [String: String], saved: String, configURL: URL?) -> Source {
        let configFolder = configURL?.deletingLastPathComponent()
            ?? URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
        func named(_ value: String, origin: String, base: URL?) -> Source {
            if value.lowercased() == "off" { return .off(origin: origin) }
            if value.hasPrefix("/") || base == nil { return .named(URL(fileURLWithPath: value, isDirectory: true), origin: origin) }
            return .named(base!.appendingPathComponent(value, isDirectory: true), origin: origin)
        }
        if let value = environment[environmentVariable]?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty {
            return named(value, origin: environmentVariable, base: nil)
        }
        let saved = saved.trimmingCharacters(in: .whitespacesAndNewlines)
        if !saved.isEmpty {
            return named(saved, origin: "cleanupTagger in the host config file", base: configFolder)
        }
        return .defaultFolder(configFolder.appendingPathComponent(defaultFolder, isDirectory: true))
    }

    /// Loads the model that `source` names, logging what happened in one line.
    public static func load(_ source: Source) -> CleanupTagger? {
        let folder: URL
        let origin: String
        switch source {
        case .off(let from):
            print("Cleanup tagger: off (\(from)); the rules clean up dictations")
            return nil
        case .named(let url, let from):
            folder = url
            origin = from
        case .defaultFolder(let url):
            // No default folder is the normal case: there is nothing to say.
            guard FileManager.default.fileExists(atPath: url.path) else { return nil }
            folder = url
            origin = "the default folder"
        }
        do {
            let tagger = try CleanupTagger.load(directory: folder.path, threads: threads)
            print("Cleanup tagger \(tagger.modelId()): loaded from \(origin); it makes the deletions of English dictations")
            return tagger
        } catch {
            let message = "Cleanup tagger: the model in \(folder.path) (\(origin)) could not be loaded, so the rules clean up dictations: \(CleanupTagger.message(for: error))\n"
            FileHandle.standardError.write(Data(message.utf8))
            return nil
        }
    }
}
