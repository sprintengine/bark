import FairspokenCore
import FairspokenHost
import FairspokenSpeech
import Foundation

/// The transcription host's speech engine: Parakeet TDT v3 and Parakeet Ultra on the Apple
/// Neural Engine through FluidAudio. Workers serving the same model share its weights. Bark
/// Server's host and the host that the Mac app runs inside itself both use it.
public final class FluidAudioBackend: HostSpeechBackend {
    /// Parakeet Redux is not offered, because its encoder runs mostly on the CPU on M4 with macOS 26.
    public static let servedModels = ["parakeet-tdt-0.6b-v3", "parakeet-ultra"]

    let pool = ParakeetWorkerPool()

    /// `models` are the Parakeet ids that this host offers: Bark Server's by default. The Mac
    /// app's own host offers every Parakeet model that the app lists.
    public init(models: [String] = FluidAudioBackend.servedModels) {
        catalog = SpeechModelCatalog.all
            .filter { models.contains($0.id) && ParakeetModels.isSupported($0.id) }
            .map { HostModelDescriptor(id: $0.id, name: $0.name, publisher: $0.publisher, approxBytes: $0.approxBytes) }
    }

    public let catalog: [HostModelDescriptor]

    public func isInstalled(_ model: String) -> Bool { ParakeetModels.isInstalled(model) }
    public func installedBytes(_ model: String) -> Int64? { ParakeetModels.installedBytes(model) }
    public func installStamp(_ model: String) -> Date? { ParakeetModels.installStamp(model) }

    public func prepare(worker: Int, model: String, accelerated: Bool) async throws {
        try await pool.prepare(worker: worker, model: model, accelerated: accelerated)
    }

    public func release(worker: Int) async { await pool.release(worker: worker) }

    public func transcribe(worker: Int, samples16k: [Float], language: String) async throws -> String {
        try await pool.transcribe(worker: worker, samples16k: samples16k)
    }

    public func download(_ model: String, progress: @escaping @Sendable (ModelDownloadStage, Int) -> Void) async throws {
        try await ParakeetModels.download(model) { stage in
            switch stage {
            case .downloading(let fraction): progress(.downloading, max(1, min(95, Int(fraction * 95))))
            // A model from a download link: unpacked, copied into place and checked.
            case .unpacking: progress(.validating, 97)
            case .compiling: progress(.validating, 96)
            default: break
            }
        }
    }

    /// Silero VAD once it is loaded. Until then each job is decoded whole, and asking starts
    /// the download or load in the background (at most once every few minutes after a failure).
    public var voiceActivity: (any VoiceActivityModel)? { SileroVAD.shared.modelOrPrepare() }

    public func delete(_ model: String) throws {
        try ParakeetModels.delete(model)
        Task { await pool.forget(model: model) }
    }
}
