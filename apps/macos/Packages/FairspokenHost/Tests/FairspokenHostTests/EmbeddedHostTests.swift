import FairspokenCore
import Foundation
import Network
import Testing
@testable import FairspokenHost

/// The settings that protocol 2 added to `POST /v1/config` and `/v1/stats`.
@Suite("Host settings")
struct HostSettingsTests {
    func tempConfig() -> URL {
        FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString).appendingPathComponent("host-config.json")
    }

    @Test func speechDetectionAndThePolishModelAreLiveSettings() async throws {
        let url = tempConfig()
        let h = Harness(configURL: url)
        let off = await h.request("POST", "/v1/config", body: Array(#"{"voiceActivityDetection":false,"polishModel":null}"#.utf8))
        #expect(off.status == 200)
        #expect(off.json["voiceActivityDetection"] as? Bool == false && off.json["polishModel"] is NSNull)
        #expect(!h.runtime.voiceActivityEnabled)
        #expect(try HostConfigurationStore.load(url)?.voiceActivityDetection == false)
        let stats = await h.request("GET", "/v1/stats").json
        #expect(stats["voiceActivityDetection"] as? Bool == false && stats["polishModel"] is NSNull)
        #expect(stats["pairingPasswordSource"] is NSNull)

        // This host has no polish models: any id answers 400, and nothing else in the update applies.
        let model = await h.request("POST", "/v1/config", body: Array(#"{"polishModel":"qwen3.5-2b","voiceActivityDetection":true}"#.utf8))
        #expect(model.status == 400)
        #expect(!h.runtime.voiceActivityEnabled)
        #expect(await h.request("POST", "/v1/config", body: Array(#"{"voiceActivityDetection":"yes"}"#.utf8)).status == 400)
        #expect(await h.request("POST", "/v1/config", body: Array(#"{"polishModel":3}"#.utf8)).status == 400)
        await h.shutdown()
    }

    @Test func aPairingPasswordFromTheEnvironmentCannotBeChanged() async throws {
        let h = Harness(pairingPassword: "from-the-env", pairingFromEnvironment: true)
        let stats = await h.request("GET", "/v1/stats").json
        #expect(stats["pairingEnabled"] as? Bool == true && stats["pairingPasswordSource"] as? String == "env")
        let change = await h.request("POST", "/v1/config", body: Array(#"{"pairingPassword":null,"maxActiveStreams":9}"#.utf8))
        #expect(change.status == 409)
        #expect(h.runtime.liveSettings.maxActiveStreams == 4 && h.runtime.pairingEnabled)
        let saved = Harness(pairingPassword: "from-the-file")
        #expect(await saved.request("GET", "/v1/stats").json["pairingPasswordSource"] as? String == "saved")
        await h.shutdown()
    }

    @Test func theEnvironmentMarksItsPairingPassword() throws {
        let resolved = try HostConfigurationStore.resolve(file: nil, environment: ["FAIRSPOKEN_HOST_PAIRING_PASSWORD": "env-password"],
                                                          knownModels: [HostConfiguration.defaultModel])
        #expect(resolved.pairingPasswordFromEnvironment)
        // It is never written to the file.
        let data = try JSONEncoder().encode(resolved)
        #expect(!String(decoding: data, as: UTF8.self).contains("FromEnvironment"))
    }
}

/// `EmbeddedHost`: an app's own host on 127.0.0.1, with sharing on or off.
@Suite("Embedded host", .serialized)
struct EmbeddedHostTests {
    func tempConfig() -> URL {
        FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString).appendingPathComponent("host-config.json")
    }

    func get(_ host: EmbeddedHost, _ path: String, token: String?) async throws -> Int {
        var request = URLRequest(url: host.baseURL.appendingPathComponent(path))
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        let (_, response) = try await URLSession.shared.data(for: request)
        return (response as? HTTPURLResponse)?.statusCode ?? 0
    }

    /// A port that something else holds, as another host would.
    func occupiedPort() async throws -> HTTPListener {
        let other = try HTTPListener(host: "127.0.0.1", port: 0) { await $0.respondError(500, "other host") }
        try await other.start()
        return other
    }

    @Test func sharingOnKeepsItsTokenInTheConfigFileAndMovesOffATakenPort() async throws {
        let url = tempConfig()
        let other = try await occupiedPort()
        defer { other.stop() }
        let backend = StubSpeechBackend()
        let host = try await EmbeddedHost.start(configURL: url, backend: backend, serverVersion: "1.0.0-test", preferredPort: other.boundPort)
        let endpoint = host.endpoint
        #expect(endpoint.sharing && endpoint.port != other.boundPort && endpoint.port != 0)
        #expect(endpoint.baseURL.absoluteString == "http://127.0.0.1:\(endpoint.port)")
        let saved = try #require(try HostConfigurationStore.load(url))
        #expect(saved.token == endpoint.token && endpoint.token.count == 43)
        #expect(try await get(host, "v1/stats", token: endpoint.token) == 200)
        #expect(try await get(host, "v1/stats", token: nil) == 401)
        #expect(host.runtime.bindAddr == "127.0.0.1:\(endpoint.port)")
        await host.stop()

        // The next start keeps the saved token.
        let again = try await EmbeddedHost.start(configURL: url, backend: backend, serverVersion: "1.0.0-test", preferredPort: other.boundPort)
        #expect(again.token == endpoint.token)
        await again.stop()
    }

    @Test func sharingOffUsesATokenOnlyThisProcessKnowsAndNoPairing() async throws {
        let url = tempConfig()
        var file = HostConfiguration()
        file.token = "saved-token-for-sharing"
        file.pairingPassword = "pair-with-me"
        try HostConfigurationStore.save(file, to: url)
        let host = try await EmbeddedHost.start(configURL: url, sharing: false, backend: StubSpeechBackend(), serverVersion: "1.0.0-test",
                                                preferredPort: 0)
        let token = host.token
        #expect(!host.endpoint.sharing && token != file.token)
        #expect(!host.runtime.pairingEnabled && host.runtime.credentials.authMode == "token")
        #expect(try await get(host, "v1/health", token: token) == 200)
        #expect(try await get(host, "v1/health", token: file.token) == 401)
        // A pairing password set now is saved for later and does not turn pairing on.
        try host.setPairingPassword("a-new-password")
        #expect(!host.runtime.pairingEnabled)
        let saved = try #require(try HostConfigurationStore.load(url))
        #expect(saved.pairingPassword == "a-new-password" && saved.token == file.token)
        await host.stop()

        let next = try await EmbeddedHost.start(configURL: url, sharing: false, backend: StubSpeechBackend(), serverVersion: "1.0.0-test",
                                                preferredPort: 0)
        #expect(next.token != token)
        await next.stop()
    }

    @Test func changingSharingReplacesTheListenerAndKeepsTheModel() async throws {
        let url = tempConfig()
        let other = try await occupiedPort()
        defer { other.stop() }
        let backend = StubSpeechBackend()
        let host = try await EmbeddedHost.start(configURL: url, sharing: false, backend: backend, serverVersion: "1.0.0-test",
                                                preferredPort: other.boundPort)
        for _ in 0..<200 where !host.runtime.metrics.locked({ $0.workers.allSatisfy { $0.loadedModel != nil } }) {
            try await Task.sleep(for: .milliseconds(5))
        }
        let before = host.endpoint
        let prepared = backend.prepareCalls

        let shared = try await host.setSharing(true)
        #expect(shared.sharing && shared.port != before.port && shared.token != before.token)
        #expect(try HostConfigurationStore.load(url)?.token == shared.token)
        #expect(try await get(host, "v1/health", token: shared.token) == 200)
        // The old listener is gone.
        await #expect(throws: (any Error).self) {
            var request = URLRequest(url: before.baseURL.appendingPathComponent("v1/health"))
            request.timeoutInterval = 2
            _ = try await URLSession.shared.data(for: request)
        }

        try host.setPairingPassword("pair-with-me")
        #expect(host.runtime.pairingEnabled)
        let off = try await host.setSharing(false)
        #expect(!off.sharing && off.token != shared.token && !host.runtime.pairingEnabled)
        #expect(try await get(host, "v1/health", token: off.token) == 200)
        // The workers kept their model through both changes.
        #expect(backend.prepareCalls == prepared)
        await host.stop()
        await #expect(throws: EmbeddedHostError.stopped) { try await host.setSharing(true) }
    }

    func status(_ url: URL, _ path: String, token: String?) async throws -> Int {
        var request = URLRequest(url: url.appendingPathComponent(path))
        request.timeoutInterval = 2
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        let (_, response) = try await URLSession.shared.data(for: request)
        return (response as? HTTPURLResponse)?.statusCode ?? 0
    }

    /// The devices' listener, tested on `::1` because a test machine has no Tailscale address.
    @Test func sharingWithDevicesAddsAListenerWithTheSameTokenThatClosesWithSharing() async throws {
        let url = tempConfig()
        let host = try await EmbeddedHost.start(configURL: url, backend: StubSpeechBackend(), serverVersion: "1.0.0-test", preferredPort: 0)
        let shared = try await host.shareOn(address: "::1")
        let device = try #require(shared.deviceURL)
        #expect(device.absoluteString == "http://[::1]:\(shared.port)")
        #expect(try await status(device, "v1/health", token: shared.token) == 200)
        #expect(try await status(device, "v1/health", token: nil) == 401)
        #expect(try await status(device, "v1/hello", token: nil) == 200)
        // The same address again keeps the listener.
        #expect(try await host.shareOn(address: "::1").deviceURL == device)

        // Sharing off closes it, and the devices' listener can't open without sharing.
        let off = try await host.setSharing(false)
        #expect(off.deviceURL == nil)
        await #expect(throws: (any Error).self) { _ = try await status(device, "v1/hello", token: nil) }
        await #expect(throws: EmbeddedHostError.notSharing) { try await host.shareOn(address: "::1") }

        // Back on, it opens again at the new port, and nil closes it.
        let on = try await host.setSharing(true)
        let again = try #require(try await host.shareOn(address: "::1").deviceURL)
        #expect(again.port == Int(on.port))
        #expect(try await status(again, "v1/health", token: on.token) == 200)
        #expect(try await host.shareOn(address: nil).deviceURL == nil)
        await #expect(throws: (any Error).self) { _ = try await status(again, "v1/hello", token: nil) }
        await host.stop()
    }

    @Test func aTakenPortOnTheDevicesAddressFailsAndLeavesNoListener() async throws {
        let host = try await EmbeddedHost.start(configURL: tempConfig(), backend: StubSpeechBackend(), serverVersion: "1.0.0-test",
                                                preferredPort: 0)
        let other = try HTTPListener(host: "::1", port: host.endpoint.port) { await $0.respondError(500, "other host") }
        try await other.start()
        defer { other.stop() }
        await #expect(throws: HTTPListener.ListenError.self) { try await host.shareOn(address: "::1") }
        #expect(host.endpoint.deviceURL == nil)
        await host.stop()
    }
}
