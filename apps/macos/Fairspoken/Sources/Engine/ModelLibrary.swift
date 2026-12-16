import FairspokenSpeech
import FairspokenWhisper
import Foundation
import FairspokenCore
import Observation
import OSLog

/// The Models library: which models are on this Mac, downloads in flight, and the model that
/// this Mac's own server runs (Parakeet or Whisper). The files are shared with the server, which
/// loads them; this only downloads, deletes and chooses.
@Observable
final class ModelLibrary {
    /// The model on this Mac's server: loading, ready, or why not.
    enum EngineState: Equatable {
        case idle
        case loading
        case ready
        case failed(String)

        var isReady: Bool { self == .ready }
        var isBusy: Bool { self == .loading }

        var label: String {
            switch self {
            case .idle: "Not loaded"
            case .loading: "Loading…"
            case .ready: "Ready"
            case .failed(let m): m
            }
        }
    }

    enum ItemState: Equatable {
        case available
        case downloading(Double)
        case unpacking
        case compiling
        case installed

        var isBusy: Bool {
            switch self {
            case .downloading, .unpacking, .compiling: true
            default: false
            }
        }
    }

    private(set) var engineState: EngineState = .idle
    private(set) var activeModelID: String = SpeechModelCatalog.defaultModelID
    private(set) var items: [String: ItemState] = [:]
    private(set) var diskBytes: [String: Int64] = [:]

    /// The size every screen shows for a model: its files on disk once installed, else the
    /// catalogue's download size. One figure, so Home, Settings and Models never disagree.
    func shownBytes(_ info: SpeechModelInfo) -> Int64 { diskBytes[info.id] ?? info.approxBytes }
    private(set) var lastLoadSeconds: Double?
    /// Why the last download of a model failed (says what and where), until the next try.
    private(set) var downloadErrors: [String: String] = [:]

    /// Gives this Mac's server the model to load (`ThisMacServer.useModel`).
    @ObservationIgnored var onLoad: ((String) -> Void)?
    @ObservationIgnored private var loadStarted: Date?
    /// True while a dictation is recording or transcribing (set by the app); a model chosen then
    /// is loaded when it ends.
    @ObservationIgnored var isDictating: () -> Bool = { false }
    @ObservationIgnored private var activation = ModelActivation()
    @ObservationIgnored private var downloads: [String: Task<Void, Never>] = [:]
    private static let log = Logger(subsystem: AppInfo.bundleID, category: "models")

    var activeModel: SpeechModelInfo { SpeechModelCatalog.resolve(activeModelID) }

    /// Models on this Mac (what the "Downloaded" filter keeps).
    var installedIDs: Set<String> { Set(items.filter { $0.value == .installed }.map(\.key)) }

    init() {
        refresh()
    }

    func state(of id: String) -> ItemState { items[id] ?? .available }

    func refresh() {
        for model in SpeechModelCatalog.all {
            if items[model.id]?.isBusy == true { continue }
            items[model.id] = SpeechModels.isInstalled(model.id) && !presentedAsAvailable.contains(model.id) ? .installed : .available
        }
        let hidden = presentedAsAvailable
        Task.detached(priority: .utility) {
            var sizes: [String: Int64] = [:]
            for model in SpeechModelCatalog.all where !hidden.contains(model.id) {
                if let bytes = SpeechModels.installedBytes(model.id) { sizes[model.id] = bytes }
            }
            await MainActor.run { self.diskBytes = sizes }
        }
    }

    /// Asks this Mac's server to load `requested` (it must be installed). Safe to call
    /// repeatedly. An id that the catalogue doesn't know loads the default model instead. The
    /// server's workers say when it is ready (`serverReported`).
    func prepare(_ requested: String) {
        let id = SpeechModelCatalog.resolve(requested).id
        guard !(activeModelID == id && (engineState.isReady || engineState == .loading)) else { return }
        activeModelID = id
        engineState = .loading
        downloadErrors[id] = nil
        loadStarted = Date()
        onLoad?(id)
    }

    /// What this Mac's server says about the model that its workers were given.
    func serverReported(_ id: String, _ status: ThisMacServer.ModelStatus) {
        guard id == activeModelID else { return }
        switch status {
        case .ready:
            guard engineState != .ready else { return }
            engineState = .ready
            if let loadStarted { lastLoadSeconds = Date().timeIntervalSince(loadStarted) }
            loadStarted = nil
            refresh()
        case .unavailable(let why):
            // Only once it was asked to load: before that the model may still be downloading.
            guard engineState == .loading || engineState == .ready else { return }
            Self.log.error("The server couldn't load \(id, privacy: .public): \(why, privacy: .public)")
            let message = "Couldn't load the model: \(why)"
            downloadErrors[id] = message
            engineState = .failed(message)
        case .loading:
            if engineState == .ready { engineState = .loading }
        }
    }

    /// Makes `id` the model dictation uses: downloaded first as a library download (shown on its
    /// row, cancellable) if it is missing, and loaded only between dictations. Every way of
    /// choosing a model goes through here. An id the catalogue doesn't know means the default.
    func use(_ requested: String) {
        let id = SpeechModelCatalog.resolve(requested).id
        perform(activation.request(id, installed: SpeechModels.isInstalled(id), downloading: isDownloading(id),
                                   dictationActive: switchMustWait))
    }

    private var switchMustWait: Bool {
        ModelActivation.mustWait(dictating: isDictating(), engineReady: engineState.isReady)
    }

    /// The dictation in progress ended: load a model chosen during it.
    func dictationEnded() { perform(activation.dictationEnded()) }

    private func perform(_ step: ModelActivation.Step) {
        switch step {
        case .none: break
        case .download(let id): download(id)
        case .load(let id): prepare(id)
        }
    }

    /// Library download (not activated unless `use` asked for it).
    func download(_ id: String) {
        guard state(of: id) == .available, SpeechModelCatalog.model(id: id) != nil else { return }
        items[id] = .downloading(0)
        downloadErrors[id] = nil
        let report: @Sendable (ModelStage) -> Void = { [weak self] stage in
            Task { @MainActor in
                guard let self, self.items[id]?.isBusy == true else { return }
                switch stage {
                case .downloading(let f): self.items[id] = .downloading(f)
                case .unpacking: self.items[id] = .unpacking
                case .compiling: self.items[id] = .compiling
                default: break
                }
            }
        }
        downloads[id] = Task { [weak self] in
            var failure: String?
            do {
                try await SpeechModels.download(id, progress: report)
            } catch is CancellationError {
            } catch {
                Self.log.error("Download failed: \(error.localizedDescription, privacy: .public)")
                failure = Task.isCancelled ? nil : error.localizedDescription
            }
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.downloads[id] = nil
                self.items[id] = nil
                self.downloadErrors[id] = failure
                self.refresh()
                // A model chosen before it was downloaded is used now (or after the dictation).
                self.perform(self.activation.downloadFinished(id, success: SpeechModels.isInstalled(id),
                                                              dictationActive: self.switchMustWait))
            }
        }
    }

    /// Stops a library download. Files already fetched stay, so the next try resumes.
    func cancelDownload(_ id: String) {
        downloads[id]?.cancel()
    }

    func isDownloading(_ id: String) -> Bool { downloads[id] != nil }

    func clearDownloadError(_ id: String) { downloadErrors[id] = nil }

    /// Screenshot mode: shows the model in use as ready, with no server.
    func showcaseReady() { engineState = .ready }

    /// Screenshot mode: shows `id` in `state` (a download in progress, say) without doing it.
    func showcase(_ id: String, _ state: ItemState) { items[id] = state }

    /// Screenshot mode: shows a model as not downloaded, whatever is on disk.
    @ObservationIgnored var presentedAsAvailable: Set<String> = []

    /// Removes a model's files, only ever inside its engine's model folder. The active model is
    /// never deleted.
    func delete(_ id: String) {
        guard id != activeModelID, state(of: id) == .installed else { return }
        do {
            try SpeechModels.delete(id)
        } catch {
            Self.log.error("Delete failed: \(error.localizedDescription, privacy: .public)")
            downloadErrors[id] = "Couldn't delete the model: \(error.localizedDescription)"
        }
        items[id] = .available
        diskBytes[id] = nil
        refresh()
    }
}
