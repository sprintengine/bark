import FairspokenCore
import FairspokenHost
import FairspokenSpeech
import FairspokenSpeechHost
import Foundation
import Synchronization

/// Whisper as a speech engine of a transcription host: the Mac app's own host runs it beside
/// Parakeet (`RoutingSpeechBackend`). Every worker shares one loaded model, because a second
/// copy of Whisper's weights would cost memory and the Neural Engine decodes one recording at a
/// time anyway, so the workers take turns.
public final class WhisperHostBackend: HostSpeechBackend {
    private let engine = WhisperKitEngine()
    /// The workers that hold the loaded model.
    private let holders = Mutex<Set<Int>>([])

    public init() {}

    public let catalog: [HostModelDescriptor] = SpeechModelCatalog.all
        .filter { $0.engine == .whisper && WhisperModels.isSupported($0.id) }
        .map { HostModelDescriptor(id: $0.id, name: $0.name, publisher: $0.publisher, approxBytes: $0.approxBytes) }

    public func isInstalled(_ model: String) -> Bool { WhisperModels.isInstalled(model) }
    public func installedBytes(_ model: String) -> Int64? { WhisperModels.installedBytes(model) }

    public func installStamp(_ model: String) -> Date? {
        guard let dir = WhisperModels.directory(for: model) else { return nil }
        return (try? dir.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
    }

    public func prepare(worker: Int, model: String, accelerated: Bool) async throws {
        guard WhisperModels.isInstalled(model) else { throw HostBackendError.notInstalled(model) }
        try await engine.load(model) { _ in }
        holders.withLock { _ = $0.insert(worker) }
    }

    public func release(worker: Int) async {
        let empty = holders.withLock { held in
            held.remove(worker)
            return held.isEmpty
        }
        if empty { await engine.unload() }
    }

    public func transcribe(worker: Int, samples16k: [Float], language: String) async throws -> String {
        try await engine.transcribe(samples16k, language: language, hints: [])
    }

    public func transcribe(worker: Int, samples16k: [Float], hints: SpeechHints) async throws -> String {
        try await engine.transcribe(samples16k, language: hints.language, hints: hints.vocabulary)
    }

    public func backendName(for model: String) -> String { "whisper" }

    public func download(_ model: String, progress: @escaping @Sendable (ModelDownloadStage, Int) -> Void) async throws {
        try await WhisperModels.download(model) { stage in
            switch stage {
            case .downloading(let fraction): progress(.downloading, max(1, min(95, Int(fraction * 95))))
            case .compiling: progress(.validating, 96)
            default: break
            }
        }
    }

    public func delete(_ model: String) throws { try WhisperModels.delete(model) }
}

/// The speech engines of the Mac app's own host: every Parakeet model that the app lists,
/// through FluidAudio, and every Whisper model, through WhisperKit.
public enum ThisMacSpeech {
    public static func backend() -> RoutingSpeechBackend {
        let parakeet = SpeechModelCatalog.all.filter { $0.engine == .parakeet }.map(\.id)
        return RoutingSpeechBackend([FluidAudioBackend(models: parakeet), WhisperHostBackend()])
    }
}
