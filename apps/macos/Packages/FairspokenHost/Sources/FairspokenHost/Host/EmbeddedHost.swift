import FairspokenCore
import Foundation
import Synchronization

/// A transcription host that an app runs inside its own process, on `127.0.0.1` (PROTOCOL.md,
/// "App servers"). The app is a client of it like any other: it sends its dictations to
/// `baseURL` with `token`.
///
/// - Sharing on (the default): the host listens on port 48173, or on a free port when another
///   host already has that one. Its token is kept in the config file (and made there the first
///   time), and other apps on this Mac may use it with that token or with the pairing password
///   that the person sets.
/// - Sharing off: the host listens on a free port. Its token is made anew at each start and
///   kept in memory, and pairing is off, so no other app can use it. A pairing password set
///   meanwhile is saved for when sharing is turned back on.
///
/// Turning sharing on or off replaces the listener and the credentials, and keeps the workers
/// and their loaded model. Requests in flight on the old listener are cut off.
///
/// With sharing on, the app may also open the host to the person's other devices on one more
/// address, this computer's Tailscale address (`shareOn(address:)`). That listener uses the
/// same port and the same token or pairing password, and it closes when sharing is turned off.
public actor EmbeddedHost {
    /// Where the host answers now, and with which token.
    public struct Endpoint: Sendable, Equatable {
        public var baseURL: URL
        public var port: UInt16
        public var token: String
        public var sharing: Bool
        /// Where other devices reach the host (`http://100.101.102.103:48173`), while it listens
        /// on another address as well.
        public var deviceURL: URL?
    }

    public static let loopback = "127.0.0.1"
    /// The port that hosts share, which other apps probe first.
    public static let sharedPort = UInt16(HostConfiguration.defaultPort)

    public nonisolated let runtime: HostRuntime
    public nonisolated let router: HostRouter
    private nonisolated let current: Mutex<Endpoint>
    private let configURL: URL
    private let preferredPort: UInt16
    private let limits: HTTPServerLimits
    private var listener: HTTPListener?
    /// The second listener, on the address that other devices use.
    private var deviceListener: HTTPListener?

    /// The base URL, port, token and sharing mode in force now.
    public nonisolated var endpoint: Endpoint { current.withLock { $0 } }
    public nonisolated var baseURL: URL { endpoint.baseURL }
    public nonisolated var token: String { endpoint.token }

    /// Starts a host with the config file at `configURL` (in the app's support directory), and
    /// starts its workers, which load their model. The file keeps the host's settings, and with
    /// sharing on its token and pairing password; it is made when it is first needed. A file
    /// that cannot be read stops the start, so the app can show why.
    public static func start(configURL: URL, sharing: Bool = true, backend: any HostSpeechBackend, serverVersion: String,
                             dashboardHTML: [UInt8] = Array("<html></html>".utf8), preferredPort: UInt16 = sharedPort,
                             limits: HTTPServerLimits = HTTPServerLimits(), heartbeat: Duration = .seconds(15),
                             liveTiming: LiveDecodeTiming = LiveDecodeTiming()) async throws -> EmbeddedHost {
        let known = Set(backend.catalog.map(\.id))
        var config = try HostConfigurationStore.resolve(file: try HostConfigurationStore.load(configURL), environment: [:],
                                                        knownModels: known)
        config.bindAddress = loopback
        let credentials = try credentials(sharing: sharing, configURL: configURL, config: config)
        config.token = credentials.token ?? ""
        config.pairingPassword = credentials.pairingPassword ?? ""
        let runtime = HostRuntime(configuration: config, configURL: configURL, backend: backend, serverVersion: serverVersion,
                                  credentialsSaved: sharing, liveTiming: liveTiming)
        let router = HostRouter(runtime: runtime, dashboardHTML: dashboardHTML, heartbeat: heartbeat)
        let listener = try await bind(sharing: sharing, preferredPort: preferredPort, limits: limits, router: router)
        runtime.setBindAddr(host: loopback, port: listener.boundPort)
        runtime.startWorkers()
        runtime.loadCleanupTagger()
        let endpoint = Endpoint(baseURL: url(listener.boundPort), port: listener.boundPort, token: credentials.token ?? "", sharing: sharing)
        return EmbeddedHost(runtime: runtime, router: router, endpoint: endpoint, listener: listener, configURL: configURL,
                            preferredPort: preferredPort, limits: limits)
    }

    private init(runtime: HostRuntime, router: HostRouter, endpoint: Endpoint, listener: HTTPListener, configURL: URL,
                 preferredPort: UInt16, limits: HTTPServerLimits) {
        self.runtime = runtime
        self.router = router
        current = Mutex(endpoint)
        self.listener = listener
        self.configURL = configURL
        self.preferredPort = preferredPort
        self.limits = limits
    }

    /// Turns sharing on or off: a new listener and new credentials, and the same workers. The
    /// answer is the new endpoint. On failure the host keeps serving as it was.
    @discardableResult
    public func setSharing(_ on: Bool) async throws -> Endpoint {
        let now = endpoint
        guard listener != nil else { throw EmbeddedHostError.stopped }
        guard on != now.sharing else { return now }
        let config = (try HostConfigurationStore.load(configURL)) ?? HostConfiguration()
        let credentials = try Self.credentials(sharing: on, configURL: configURL, config: config)
        let next = try await Self.bind(sharing: on, preferredPort: preferredPort, limits: limits, router: router)
        runtime.replaceCredentials(credentials, saved: on)
        runtime.setBindAddr(host: Self.loopback, port: next.boundPort)
        let endpoint = Endpoint(baseURL: Self.url(next.boundPort), port: next.boundPort, token: credentials.token ?? "", sharing: on)
        current.withLock { $0 = endpoint }
        let old = listener
        listener = next
        old?.stop()
        // The devices' listener follows the main one: closed with sharing off, and gone from the
        // old port with sharing on. The app opens it again with `shareOn(address:)`.
        closeDeviceListener()
        return self.endpoint
    }

    /// Opens the host to other devices on `address` (this computer's Tailscale address), at the
    /// port and with the credentials that it has now, or closes that listener with nil. It needs
    /// sharing on, because other devices use the saved token or the pairing password. Opening it
    /// on the address that it already has does nothing while it still listens. On failure no
    /// devices' listener is left.
    @discardableResult
    public func shareOn(address: String?) async throws -> Endpoint {
        guard listener != nil else { throw EmbeddedHostError.stopped }
        let now = endpoint
        guard let address else {
            closeDeviceListener()
            return endpoint
        }
        guard now.sharing else { throw EmbeddedHostError.notSharing }
        if let open = deviceListener, open.isListening, open.host == address, open.port == now.port { return now }
        closeDeviceListener()
        let handler: @Sendable (HTTPServerRequest) async -> Void = { [router] in await router.handle($0) }
        let next = try HTTPListener(host: address, port: now.port, limits: limits, handler: handler)
        do {
            try await next.start()
        } catch {
            next.stop()
            throw error
        }
        deviceListener = next
        let url = Self.url(address: address, port: now.port)
        current.withLock { $0.deviceURL = url }
        return endpoint
    }

    private func closeDeviceListener() {
        deviceListener?.stop()
        deviceListener = nil
        current.withLock { $0.deviceURL = nil }
    }

    /// Sets the pairing password, or turns pairing off with nil or "". The same rules as
    /// `pairingPassword` in `POST /v1/config` apply, and the password is saved in the config
    /// file. With sharing off it is only saved, for when sharing is turned on.
    public nonisolated func setPairingPassword(_ password: String?) throws(HostRuntime.ConfigUpdateError) {
        _ = try runtime.applyConfigUpdate(HostConfigUpdate(pairingPassword: password ?? ""))
    }

    /// Stops listening and stops the workers, which release the model.
    public func stop() async {
        guard let listener else { return }
        self.listener = nil
        listener.stop()
        closeDeviceListener()
        await runtime.stop()
    }

    // MARK: Helpers

    static func url(_ port: UInt16) -> URL { url(address: loopback, port: port) }

    static func url(address: String, port: UInt16) -> URL {
        URL(string: address.contains(":") ? "http://[\(address)]:\(port)" : "http://\(address):\(port)")!
    }

    /// Sharing on: the file's token, made and saved when there is none, and its pairing
    /// password. Sharing off: a new token that only this process knows, and no pairing.
    static func credentials(sharing: Bool, configURL: URL, config: HostConfiguration) throws -> HostCredentials {
        guard sharing else { return HostCredentials(token: HostConfiguration.generateToken(), pairingPassword: nil) }
        var token = config.authToken
        if token == nil {
            var saved = (try HostConfigurationStore.load(configURL)) ?? config
            let made = HostConfiguration.generateToken()
            saved.token = made
            try HostConfigurationStore.save(saved, to: configURL)
            token = made
        }
        return HostCredentials(token: token, pairingPassword: config.pairingEnabled ? config.pairingPassword : nil)
    }

    /// Sharing on tries the shared port first and takes a free one when another host has it.
    /// Sharing off always takes a free port.
    static func bind(sharing: Bool, preferredPort: UInt16, limits: HTTPServerLimits, router: HostRouter) async throws -> HTTPListener {
        let handler: @Sendable (HTTPServerRequest) async -> Void = { await router.handle($0) }
        if sharing {
            let listener = try HTTPListener(host: loopback, port: preferredPort, limits: limits, handler: handler)
            do {
                try await listener.start()
                return listener
            } catch HTTPListener.ListenError.portInUse {
                listener.stop()
            }
        }
        let listener = try HTTPListener(host: loopback, port: 0, limits: limits, handler: handler)
        do {
            try await listener.start()
        } catch {
            listener.stop()
            throw error
        }
        return listener
    }
}

public enum EmbeddedHostError: Error, LocalizedError, Equatable {
    case stopped
    case notSharing
    public var errorDescription: String? {
        switch self {
        case .stopped: "The app's transcription host has stopped"
        case .notSharing: "Turn on sharing with other apps first"
        }
    }
}
