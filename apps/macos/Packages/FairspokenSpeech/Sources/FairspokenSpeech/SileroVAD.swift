@preconcurrency import CoreML
import CryptoKit
import FairspokenCore
import Foundation
import Synchronization

/// Silero VAD, the voice activity model behind `VoiceActivity` in both apps, through Core ML on
/// the CPU.
///
/// FluidAudio ships Silero too (`VadManager`), but only its 256 ms build: one probability for
/// every 256 ms, which can't tell a 64 ms start from a 250 ms one or place a cut inside a short
/// pause. Bark uses the 32 ms build from the same Core ML conversion instead (one probability
/// per 512 samples, the frame Silero was trained on) and runs it here.
///
/// The model is under a megabyte. It is downloaded once per Mac into Bark's own models folder,
/// from a pinned revision, and every file is checked against its SHA-256 before each load, so a
/// changed or damaged file is never used. Until it is installed, or if it fails, dictation uses
/// the energy rules as before (`VoiceActivityAnalyzer`).
public final class SileroVAD: Sendable {
    /// The Core ML conversion of Silero VAD v6.0.0 (MIT licence), at a fixed revision.
    public static let repository = "FluidInference/silero-vad-coreml"
    public static let revision = "b419383c55c110e2c9271fa6ee0ea83d03c70d96"
    public static let bundleName = "silero-vad-unified-v6.0.0.mlmodelc"
    /// Every file in the bundle, with its size and SHA-256 at `revision`.
    public static let files: [(path: String, bytes: Int, sha256: String)] = [
        ("coremldata.bin", 593, "f460dcdf796b19c04bc38ab6e69601831f634e5e74d499487f0c8fe17ca12f0f"),
        ("analytics/coremldata.bin", 243, "2141be60ea0adf7acb1232fbcfaffb2be308ae02e6672d3762aedf36611ea9fd"),
        ("metadata.json", 3232, "282b1b788b5d4d66d6a70d468464a7ada71d2469a8705526b741fd9ab841295a"),
        ("model.mil", 25126, "79eea23c368f3e7edf85af798a953f5b0910e4b08ff48e55fff8545dd05fd047"),
        ("weights/weight.bin", 882_304, "853cf34740d3f5061f977ebe2976f7c921b064261c9c4753b3a1196f2dba42b4"),
    ]

    /// After a failed download or load, how long before the next try.
    static let retryAfter: Duration = .seconds(300)

    public typealias Fetch = @Sendable (URL) async throws -> Data

    /// The one instance both apps use, in `ModelStorage.defaultRoot`.
    public static let shared = SileroVAD(root: ModelStorage.defaultRoot.appendingPathComponent("silero-vad", isDirectory: true))

    private struct State {
        var model: SileroVoiceActivityModel?
        var preparing: Task<Void, Never>?
        var lastFailure: ContinuousClock.Instant?
    }

    /// The folder that holds one folder per revision.
    public let root: URL
    private let fetch: Fetch
    private let state = Mutex(State())

    public init(root: URL, fetch: @escaping Fetch = SileroVAD.download) {
        self.root = root
        self.fetch = fetch
    }

    /// Where the pinned bundle lives.
    public var bundleURL: URL {
        root.appendingPathComponent(Self.revision, isDirectory: true).appendingPathComponent(Self.bundleName, isDirectory: true)
    }

    /// The loaded model, or nil while it isn't ready. Never waits: a recording that starts
    /// before the model is ready uses the energy rules.
    public var model: (any VoiceActivityModel)? { state.withLock { $0.model } }

    /// Loads the model, downloading it first when it isn't installed. Cheap once loaded, and a
    /// call while another is under way waits for that one. After a failure, calls do nothing for
    /// `retryAfter`, so a Mac that can't reach the download isn't asked to on every dictation.
    public func prepare() async {
        let task = state.withLock { s -> Task<Void, Never>? in
            if s.model != nil { return nil }
            if let running = s.preparing { return running }
            if let failed = s.lastFailure, ContinuousClock.now - failed < Self.retryAfter { return nil }
            let task = Task { await self.loadOrInstall() }
            s.preparing = task
            return task
        }
        await task?.value
    }

    /// The model when it is ready. When it isn't, starts preparing it and returns nil, so the
    /// recording asking for it uses the energy rules and a later one gets the model.
    public func modelOrPrepare() -> (any VoiceActivityModel)? {
        if let model { return model }
        prepareInBackground()
        return nil
    }

    /// Starts `prepare` without waiting for it.
    public func prepareInBackground() {
        Task.detached(priority: .utility) { await self.prepare() }
    }

    private func loadOrInstall() async {
        let started = ContinuousClock.now
        do {
            if !isInstalled() { try await install() }
            let model = try load()
            state.withLock {
                $0.model = model
                $0.preparing = nil
                $0.lastFailure = nil
            }
            let ms = (ContinuousClock.now - started) / .milliseconds(1)
            voiceActivityLog.info("Silero VAD ready in \(Int(ms)) ms")
        } catch {
            state.withLock {
                $0.preparing = nil
                $0.lastFailure = .now
            }
            voiceActivityLog.error("Silero VAD isn't available, so dictation uses the energy rules: \(error.localizedDescription, privacy: .public)")
        }
    }

    /// True when every file is in place with the pinned size and hash. A file that is there but
    /// doesn't match makes it false, so the model is downloaded again rather than loaded.
    func isInstalled() -> Bool {
        var missing = false
        for file in Self.files {
            let url = bundleURL.appendingPathComponent(file.path)
            guard let data = FileManager.default.contents(atPath: url.path) else {
                missing = true
                continue
            }
            guard Self.matches(data, file) else { return false }
        }
        return !missing
    }

    static func matches(_ data: Data, _ file: (path: String, bytes: Int, sha256: String)) -> Bool {
        data.count == file.bytes && SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined() == file.sha256
    }

    /// Downloads every file into a staging folder, checks each one, then moves the bundle into
    /// place, so a half-finished download is never taken for an installed model.
    func install() async throws {
        let fm = FileManager.default
        let staging = root.appendingPathComponent(".staging-\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: staging) }
        let stagedBundle = staging.appendingPathComponent(Self.bundleName, isDirectory: true)
        for file in Self.files {
            let url = URL(string: "https://huggingface.co/\(Self.repository)/resolve/\(Self.revision)/\(Self.bundleName)/\(file.path)")!
            let data = try await fetch(url)
            guard Self.matches(data, file) else { throw SileroVADError.checksumMismatch(file.path) }
            let target = stagedBundle.appendingPathComponent(file.path)
            try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: target, options: .atomic)
        }
        try fm.createDirectory(at: bundleURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        if fm.fileExists(atPath: bundleURL.path) { try fm.removeItem(at: bundleURL) }
        try fm.moveItem(at: stagedBundle, to: bundleURL)
        voiceActivityLog.info("Downloaded Silero VAD (\(Self.repository, privacy: .public) at \(Self.revision.prefix(8), privacy: .public))")
    }

    /// Checks the files again and loads them.
    func load() throws -> SileroVoiceActivityModel {
        guard isInstalled() else { throw SileroVADError.notInstalled }
        let configuration = MLModelConfiguration()
        // The model is tiny and runs a frame in well under a tenth of a millisecond on the CPU;
        // keeping it off the Neural Engine leaves that to the speech model.
        configuration.computeUnits = .cpuOnly
        return try SileroVoiceActivityModel(MLModel(contentsOf: bundleURL, configuration: configuration))
    }

    /// The standard download, with a timeout.
    public static let download: Fetch = { url in
        var request = URLRequest(url: url, timeoutInterval: 30)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        let (data, response) = try await URLSession.shared.data(for: request)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else { throw SileroVADError.http(status, url.lastPathComponent) }
        return data
    }
}

public enum SileroVADError: LocalizedError, Sendable {
    case notInstalled
    case checksumMismatch(String)
    case http(Int, String)
    case missingOutput(String)

    public var errorDescription: String? {
        switch self {
        case .notInstalled: "The Silero VAD model isn't installed."
        case .checksumMismatch(let file): "The downloaded \(file) doesn't match the pinned Silero VAD file."
        case .http(let status, let file): "Downloading \(file) failed with HTTP \(status)."
        case .missingOutput(let name): "The Silero VAD model returned no \(name)."
        }
    }
}

/// The loaded Silero model. One copy serves every recording at once (Bark Server runs one
/// stream per dictation); each stream keeps its own recurrent state, and predictions take turns
/// on a lock, which costs nothing next to a 32 ms frame.
public final class SileroVoiceActivityModel: VoiceActivityModel, @unchecked Sendable {
    static let contextSamples = 64
    static let stateSize = 128

    private let model: MLModel
    private let lock = NSLock()

    init(_ model: MLModel) { self.model = model }

    public func makeStream() throws -> any VoiceActivityStream { try Stream(owner: self) }

    fileprivate func predict(_ input: MLFeatureProvider) throws -> MLFeatureProvider {
        try lock.withLock { try model.prediction(from: input) }
    }

    /// One recording: the LSTM's hidden and cell state, and the last 64 samples of the previous
    /// frame, which Silero reads in front of each new frame.
    final class Stream: VoiceActivityStream {
        private let owner: SileroVoiceActivityModel
        private let audio: MLMultiArray
        private var hidden: MLMultiArray
        private var cell: MLMultiArray

        init(owner: SileroVoiceActivityModel) throws {
            self.owner = owner
            let size = contextSamples + VoiceActivity.frameSamples
            audio = try MLMultiArray(shape: [1, NSNumber(value: size)], dataType: .float32)
            hidden = try MLMultiArray(shape: [1, NSNumber(value: stateSize)], dataType: .float32)
            cell = try MLMultiArray(shape: [1, NSNumber(value: stateSize)], dataType: .float32)
            for array in [audio, hidden, cell] {
                array.dataPointer.assumingMemoryBound(to: Float.self).update(repeating: 0, count: array.count)
            }
        }

        func probability(of frame: ArraySlice<Float>) throws -> Float {
            let context = contextSamples
            let pointer = audio.dataPointer.assumingMemoryBound(to: Float.self)
            // The previous frame's last 64 samples move to the front, then the new frame.
            pointer.update(from: pointer + VoiceActivity.frameSamples, count: context)
            frame.withUnsafeBufferPointer { src in
                (pointer + context).update(from: src.baseAddress!, count: min(src.count, VoiceActivity.frameSamples))
            }
            let input = try MLDictionaryFeatureProvider(dictionary: [
                "audio_input": audio, "hidden_state": hidden, "cell_state": cell,
            ])
            let output = try owner.predict(input)
            guard let p = output.featureValue(for: "vad_output")?.multiArrayValue else { throw SileroVADError.missingOutput("vad_output") }
            guard let h = output.featureValue(for: "new_hidden_state")?.multiArrayValue,
                  let c = output.featureValue(for: "new_cell_state")?.multiArrayValue else { throw SileroVADError.missingOutput("state") }
            hidden = h
            cell = c
            return p[0].floatValue
        }
    }
}
