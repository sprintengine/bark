import FairspokenCore
import Foundation
import Synchronization

/// A speech engine made of several: each model goes to the engine whose catalogue lists it.
/// The Mac app's own host uses it to serve Parakeet through FluidAudio and Whisper through
/// WhisperKit from one set of workers.
///
/// A worker holds a model in one engine at a time. When it is given a model of another engine,
/// the engine that it held one in lets go first, so that two sets of weights are never kept for
/// the same worker.
public final class RoutingSpeechBackend: HostSpeechBackend {
    private let engines: [any HostSpeechBackend]
    /// Which engine each worker holds a model in.
    private let holders = Mutex<[Int: Int]>([:])

    public init(_ engines: [any HostSpeechBackend]) {
        self.engines = engines
        var seen = Set<String>()
        catalog = engines.flatMap(\.catalog).filter { seen.insert($0.id).inserted }
    }

    public let catalog: [HostModelDescriptor]

    /// The index of the engine that serves `model`, or nil for a model that none of them lists.
    func engineIndex(for model: String) -> Int? {
        engines.firstIndex { $0.catalog.contains { $0.id == model } }
    }

    private func engine(for model: String) throws -> any HostSpeechBackend {
        guard let index = engineIndex(for: model) else { throw HostBackendError.unknownModel(model) }
        return engines[index]
    }

    public func isInstalled(_ model: String) -> Bool { (try? engine(for: model))?.isInstalled(model) ?? false }
    public func installedBytes(_ model: String) -> Int64? { (try? engine(for: model))?.installedBytes(model) }
    public func installStamp(_ model: String) -> Date? { (try? engine(for: model))?.installStamp(model) }

    public func prepare(worker: Int, model: String, accelerated: Bool) async throws {
        guard let index = engineIndex(for: model) else { throw HostBackendError.unknownModel(model) }
        let previous = holders.withLock { $0[worker] }
        if let previous, previous != index {
            await engines[previous].release(worker: worker)
            holders.withLock { _ = $0.removeValue(forKey: worker) }
        }
        try await engines[index].prepare(worker: worker, model: model, accelerated: accelerated)
        holders.withLock { $0[worker] = index }
    }

    public func release(worker: Int) async {
        guard let index = holders.withLock({ $0.removeValue(forKey: worker) }) else { return }
        await engines[index].release(worker: worker)
    }

    private func holder(of worker: Int) throws -> any HostSpeechBackend {
        guard let index = holders.withLock({ $0[worker] }) else { throw HostBackendError.notLoaded("worker \(worker)") }
        return engines[index]
    }

    public func transcribe(worker: Int, samples16k: [Float], language: String) async throws -> String {
        try await holder(of: worker).transcribe(worker: worker, samples16k: samples16k, language: language)
    }

    public func transcribe(worker: Int, samples16k: [Float], hints: SpeechHints) async throws -> String {
        try await holder(of: worker).transcribe(worker: worker, samples16k: samples16k, hints: hints)
    }

    public func backendName(for model: String) -> String {
        (try? engine(for: model))?.backendName(for: model) ?? "parakeet"
    }

    public func download(_ model: String, progress: @escaping @Sendable (ModelDownloadStage, Int) -> Void) async throws {
        try await engine(for: model).download(model, progress: progress)
    }

    public func delete(_ model: String) throws { try engine(for: model).delete(model) }

    /// The first engine's voice activity model that is ready.
    public var voiceActivity: (any VoiceActivityModel)? {
        for engine in engines { if let model = engine.voiceActivity { return model } }
        return nil
    }
}
