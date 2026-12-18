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
/// With sharing on, the person may also share it with their other devices. It then listens on
/// this Mac's Tailscale address too, at the same port and with the same token or pairing
/// password, so that Find Servers on their other computers finds it. Tailscale often connects
/// after Bark starts, and its address can change, so the address is checked again every 15 s.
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
    /// Sharing with other devices is on (it needs sharing with other apps on too).
    private(set) var sharingWithDevices = false
    /// Why other devices can't reach the server now, while sharing with them is on.
    private(set) var deviceError: String?

    /// Where other devices reach the server, while they can.
    var deviceURL: URL? { endpoint?.deviceURL }

    /// Called when the workers report on the model (loading, ready or why not).
    @ObservationIgnored var onModelStatus: ((String, ModelStatus) -> Void)?
    @ObservationIgnored private var host: EmbeddedHost?
    @ObservationIgnored private var feed: Task<Void, Never>?
    /// Keeps the devices' listener on this Mac's current Tailscale address.
    @ObservationIgnored private var deviceWatch: Task<Void, Never>?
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
    func start(sharing: Bool, sharingWithDevices devices: Bool = false, model: String, voiceActivityDetection: Bool) async {
        sharingWithDevices = devices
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
            watchDeviceAddress()
            await applyWanted()
        } catch {
            Self.log.error("This Mac's server didn't start: \(error.localizedDescription, privacy: .public)")
            state = .failed("This Mac's transcription server didn't start: \(error.localizedDescription)")
        }
    }

    func stop() async {
        feed?.cancel()
        feed = nil
        deviceWatch?.cancel()
        deviceWatch = nil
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
        // The devices' listener moves with the main one, or closes with sharing off.
        await shareWithDevicesNow()
    }

    /// Shares the server with the person's other devices on Tailscale, or stops.
    func setSharingWithDevices(_ on: Bool) async {
        sharingWithDevices = on
        await shareWithDevicesNow()
        watchDeviceAddress()
    }

    /// Opens or closes the devices' listener to match the setting, sharing and this Mac's
    /// Tailscale address now.
    private func shareWithDevicesNow() async {
        guard let host else { return }
        let sharing = endpoint?.sharing ?? false
        let address = sharingWithDevices && sharing ? TailnetAddress.current() : nil
        var problem: String?
        do {
            try await host.shareOn(address: address)
            if sharingWithDevices && sharing && address == nil { problem = "Tailscale isn't connected on this Mac." }
        } catch {
            problem = Self.deviceFailure(error, port: host.endpoint.port)
        }
        // Checked every 15 s: only a change is published, so Settings doesn't redraw for nothing.
        if endpoint != host.endpoint { endpoint = host.endpoint }
        if problem != deviceError {
            if let problem {
                Self.log.error("Other devices can't reach this Mac's server: \(problem, privacy: .public)")
            } else if let url = host.endpoint.deviceURL {
                Self.log.notice("Other devices can reach this Mac's server at \(url.absoluteString, privacy: .public)")
            }
            deviceError = problem
        }
    }

    /// While sharing with devices is on, checks the Tailscale address every 15 s.
    private func watchDeviceAddress() {
        deviceWatch?.cancel()
        deviceWatch = nil
        guard sharingWithDevices, host != nil else { return }
        deviceWatch = Task { [weak self] in
            await self?.shareWithDevicesNow()
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                guard let self, !Task.isCancelled else { return }
                await self.shareWithDevicesNow()
            }
        }
    }

    private static func deviceFailure(_ error: any Error, port: UInt16?) -> String {
        if case HTTPListener.ListenError.portInUse = error {
            return "Another server already uses port \(port.map(String.init) ?? "48173") on this Mac's Tailscale address. If it's Bark Server, other devices can use that instead."
        }
        return error.localizedDescription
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
