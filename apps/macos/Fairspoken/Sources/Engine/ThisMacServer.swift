import FairspokenCore
import FairspokenHost
import FairspokenWhisper
import Foundation
import Observation
import OSLog

/// This Mac's own transcription server: the Swift host that Bark Server runs, started inside
/// Bark's process on 127.0.0.1 (PROTOCOL.md, "App servers"). It loads the speech model once and
/// does all the text work. Bark is a client of it like any other app: every dictation goes to it
/// by its address and token, unless the person chose a host on their network.
///
/// With sharing on (the default) it listens on port 48173, or a free port when another server
/// has that one, and other apps on this Mac may use it with its token or its pairing password.
/// With sharing off it listens on a private port with a token that only Bark knows.
///
/// The settings that belong to the server (the speech model and speech detection) are sent to
/// it with `POST /v1/config`, as to any host.
@Observable
final class ThisMacServer {
    enum State: Equatable {
        case starting
        case running
        case failed(String)
    }

    /// Where the speech model stands on the server's workers.
    enum ModelStatus: Equatable {
        case loading
        case ready
        case unavailable(String)
    }

    private(set) var state: State = .starting
    /// Its address and token now (they change when sharing is turned on or off).
    private(set) var endpoint: EmbeddedHost.Endpoint?
    /// The host's own report: its workers and the models that they hold.
    private(set) var stats: HostStats?
    /// A pairing password is saved, so other apps can pair while sharing is on.
    private(set) var hasPairingPassword = false
    /// Why the last change to sharing or the pairing password failed, until the next change.
    private(set) var settingError: String?

    /// Called when the workers report on the model (loading, ready or why not).
    @ObservationIgnored var onModelStatus: ((String, ModelStatus) -> Void)?
    @ObservationIgnored private var host: EmbeddedHost?
    @ObservationIgnored private var feed: Task<Void, Never>?
    /// The settings that belong to the server, as last asked for. Sent again after a restart.
    @ObservationIgnored private var wanted = HostConfigClient.Update()
    private static let log = Logger(subsystem: AppInfo.bundleID, category: "server")

    static let configURL = AppInfo.supportDirectory.appendingPathComponent("host-config.json")
    /// Two workers: one dictation decodes while another app's waits less. They share the
    /// model's weights, so the second costs little memory.
    static let workerCount = 2

    /// The token that other apps on this Mac use, while it runs.
    var token: String? { endpoint?.token }

    /// Its address now, as Settings shows it.
    var address: URL? { endpoint?.baseURL ?? (showcased ? URL(string: "http://127.0.0.1:\(HostConfiguration.defaultPort)") : nil) }
    /// Screenshots: shown as running, with nothing started.
    @ObservationIgnored private var showcased = false

    /// Screenshots: shows the server running on its usual port.
    func showcaseRunning() {
        showcased = true
        state = .running
    }

    /// The server as a client sees it, while it runs.
    var server: TranscriptionServer? {
        guard state == .running, let endpoint else { return nil }
        return TranscriptionServer(baseURL: endpoint.baseURL, token: endpoint.token, placement: .neuralEngine)
    }

    /// Starts the server with the model and speech detection given, and sharing as set.
    func start(sharing: Bool, model: String, voiceActivityDetection: Bool) async {
        wanted = HostConfigClient.Update(model: model, voiceActivityDetection: voiceActivityDetection)
        guard host == nil else { return }
        state = .starting
        Self.writeFirstConfig(model: model, voiceActivityDetection: voiceActivityDetection)
        do {
            let started = try await EmbeddedHost.start(configURL: Self.configURL, sharing: sharing, backend: ThisMacSpeech.backend(),
                                                       serverVersion: AppInfo.version)
            host = started
            endpoint = started.endpoint
            state = .running
            Self.log.notice("This Mac's server is listening at \(started.baseURL.absoluteString, privacy: .public) (sharing \(sharing ? "on" : "off", privacy: .public))")
            observe(started.runtime)
            readPairing()
            await applyWanted()
        } catch {
            Self.log.error("This Mac's server didn't start: \(error.localizedDescription, privacy: .public)")
            state = .failed("This Mac's transcription server didn't start: \(error.localizedDescription)")
        }
    }

    func stop() async {
        feed?.cancel()
        feed = nil
        await host?.stop()
        host = nil
        endpoint = nil
        state = .starting
    }

    // MARK: The server's settings

    /// The speech model that the server's workers run.
    func useModel(_ id: String) {
        wanted.model = id
        Task { await applyWanted() }
    }

    func setVoiceActivityDetection(_ on: Bool) {
        wanted.voiceActivityDetection = on
        Task { await applyWanted() }
    }

    private func applyWanted() async {
        guard let server else { return }
        do {
            try await HostConfigClient(server: server).apply(wanted)
        } catch {
            Self.log.error("This Mac's server refused its settings: \(error.localizedDescription, privacy: .public)")
        }
        refreshStats()
    }

    // MARK: Sharing

    func setSharing(_ on: Bool) async {
        guard let host else { return }
        settingError = nil
        do {
            endpoint = try await host.setSharing(on)
        } catch {
            settingError = "Couldn't change sharing: \(error.localizedDescription)"
        }
        readPairing()
    }

    /// Sets the pairing password, or turns pairing off with nil. The host saves it in its
    /// config file and never shows it again.
    func setPairingPassword(_ password: String?) {
        guard let host else { return }
        settingError = nil
        do {
            try host.setPairingPassword(password)
        } catch {
            settingError = error.localizedDescription
        }
        readPairing()
    }

    private func readPairing() {
        hasPairingPassword = ((try? HostConfigurationStore.load(Self.configURL)) ?? nil)?.pairingEnabled ?? false
    }

    // MARK: The workers' report

    /// Where `id` stands on the workers that are given it.
    func modelStatus(_ id: String) -> ModelStatus {
        guard let workers = stats?.workers.filter({ $0.assignedModel == id }), !workers.isEmpty else { return .loading }
        if workers.contains(where: { $0.loadedModel == id && $0.state != "loading" && $0.state != "model-unavailable" }) { return .ready }
        if let failed = workers.first(where: { $0.state == "model-unavailable" }) {
            return .unavailable(failed.lastError ?? "The model isn't available")
        }
        return .loading
    }

    /// The host's events say when something changed; the report is read from the host itself.
    private func observe(_ runtime: HostRuntime) {
        feed?.cancel()
        let (_, frames) = runtime.observe()
        refreshStats()
        feed = Task { [weak self] in
            for await _ in frames {
                guard let self, !Task.isCancelled else { return }
                self.refreshStats()
            }
        }
    }

    private func refreshStats() {
        guard let runtime = host?.runtime,
              let next = try? JSONDecoder().decode(HostStats.self, from: Data(runtime.statsJSON().serialized.utf8)) else { return }
        guard next.workers != stats?.workers else { return }
        stats = next
        if let model = wanted.model { onModelStatus?(model, modelStatus(model)) }
    }

    /// The first time, the config file is written for an app's server: two workers on the
    /// chosen model and a short queue. Later starts keep what the file says.
    private static func writeFirstConfig(model: String, voiceActivityDetection: Bool) {
        guard !FileManager.default.fileExists(atPath: configURL.path) else { return }
        var config = HostConfiguration()
        config.workerCount = workerCount
        config.workerModels = Array(repeating: model, count: workerCount)
        config.queueCapacity = 4
        config.voiceActivityDetection = voiceActivityDetection
        do {
            try FileManager.default.createDirectory(at: configURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try HostConfigurationStore.save(config, to: configURL)
        } catch {
            log.error("Couldn't write the server's first settings: \(error.localizedDescription, privacy: .public)")
        }
    }
}
