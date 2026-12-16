import FairspokenCore
import Foundation
import Testing
@testable import FairspokenHost

/// `RoutingSpeechBackend`: one host serving models of two engines, as the Mac app's own host
/// serves Parakeet and Whisper.
@Suite("Routing backend")
struct RoutingBackendTests {
    static let whisperModels = [
        HostModelDescriptor(id: "large-v3-turbo", name: "Whisper large-v3-turbo", publisher: "OpenAI", approxBytes: 626_000_000),
    ]

    func engines() -> (parakeet: StubSpeechBackend, whisper: StubSpeechBackend, routing: RoutingSpeechBackend) {
        let parakeet = StubSpeechBackend(transcribeDelay: .zero)
        let whisper = StubSpeechBackend(installed: ["large-v3-turbo"], transcribeDelay: .zero, catalog: Self.whisperModels, name: "whisper")
        whisper.cannedText = "Heard by Whisper."
        return (parakeet, whisper, RoutingSpeechBackend([parakeet, whisper]))
    }

    @Test func eachModelGoesToTheEngineThatListsIt() async throws {
        let (parakeet, whisper, routing) = engines()
        #expect(routing.catalog.map(\.id) == ["parakeet-tdt-0.6b-v3", "parakeet-ultra", "large-v3-turbo"])
        #expect(routing.isInstalled("large-v3-turbo") && routing.isInstalled("parakeet-ultra") && !routing.isInstalled("tiny"))
        #expect(routing.backendName(for: "large-v3-turbo") == "whisper" && routing.backendName(for: "parakeet-ultra") == "parakeet")

        try await routing.prepare(worker: 0, model: "large-v3-turbo", accelerated: true)
        #expect(whisper.loadedModel(worker: 0) == "large-v3-turbo" && parakeet.loadedModel(worker: 0) == nil)
        let text = try await routing.transcribe(worker: 0, samples16k: [Float](repeating: 0, count: 16_000),
                                                hints: SpeechHints(language: "en", vocabulary: ["Kubernetes"]))
        #expect(text == "Heard by Whisper.")
        #expect(whisper.lastHints == SpeechHints(language: "en", vocabulary: ["Kubernetes"]))
        await #expect(throws: HostBackendError.self) { try await routing.prepare(worker: 0, model: "tiny", accelerated: true) }
    }

    @Test func aWorkerThatChangesEngineLetsGoOfTheOldOne() async throws {
        let (parakeet, whisper, routing) = engines()
        try await routing.prepare(worker: 0, model: "parakeet-tdt-0.6b-v3", accelerated: true)
        try await routing.prepare(worker: 1, model: "parakeet-tdt-0.6b-v3", accelerated: true)
        try await routing.prepare(worker: 0, model: "large-v3-turbo", accelerated: true)
        #expect(parakeet.loadedModel(worker: 0) == nil && whisper.loadedModel(worker: 0) == "large-v3-turbo")
        #expect(parakeet.loadedModel(worker: 1) == "parakeet-tdt-0.6b-v3")
        await routing.release(worker: 0)
        #expect(whisper.loadedModel(worker: 0) == nil)
        await #expect(throws: HostBackendError.self) {
            try await routing.transcribe(worker: 0, samples16k: [0], language: "en")
        }
    }

    /// The hints of a request reach the speech model, and the answer names the engine that ran.
    @Test func theRequestsHintsReachTheEngine() async throws {
        let h = Harness()
        await h.startWorkers()
        let body = TestFrames.request(#"{"language":"de","vocabularyHints":["Railway"]}"#) + TestAudio.wav(seconds: 0.5)
        let json = await h.request("POST", "/v1/transcriptions", body: body).json
        #expect(json["backend"] as? String == "parakeet")
        #expect(h.backend.lastHints == SpeechHints(language: "de", vocabulary: ["Railway"]))
        await h.shutdown()
    }
}
