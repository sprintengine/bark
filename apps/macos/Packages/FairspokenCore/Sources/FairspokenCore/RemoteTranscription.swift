import Foundation

/// The `200` answer of both transcription routes (PROTOCOL.md, "The answer"): the text to
/// insert, finished, and what the history keeps about how it was made.
public struct HostAnswer: Codable, Sendable, Equatable {
    public struct Timings: Codable, Sendable, Equatable {
        public var queueMs: Int
        public var transcribeMs: Int
        public var cleanupMs: Int
        public var polishMs: Int
        public var totalMs: Int

        public init(queueMs: Int = 0, transcribeMs: Int = 0, cleanupMs: Int = 0, polishMs: Int = 0, totalMs: Int = 0) {
            self.queueMs = queueMs
            self.transcribeMs = transcribeMs
            self.cleanupMs = cleanupMs
            self.polishMs = polishMs
            self.totalMs = totalMs
        }

        public init(from decoder: any Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            queueMs = try c.decodeIfPresent(Int.self, forKey: .queueMs) ?? 0
            transcribeMs = try c.decodeIfPresent(Int.self, forKey: .transcribeMs) ?? 0
            cleanupMs = try c.decodeIfPresent(Int.self, forKey: .cleanupMs) ?? 0
            polishMs = try c.decodeIfPresent(Int.self, forKey: .polishMs) ?? 0
            totalMs = try c.decodeIfPresent(Int.self, forKey: .totalMs) ?? 0
        }
    }

    public var text: String
    public var rawText: String
    public var cleanedText: String
    public var polishedText: String?
    public var html: String?
    public var edits: [CleanupEdit]
    public var steps: [String]
    public var timings: Timings
    public var durationSeconds: Double
    public var backend: String
    public var model: String
    public var serverVersion: String?

    public init(text: String, rawText: String? = nil, cleanedText: String? = nil, polishedText: String? = nil, html: String? = nil,
                edits: [CleanupEdit] = [], steps: [String] = ["transcribe", "cleanup"], timings: Timings = Timings(),
                durationSeconds: Double = 0, backend: String = "parakeet", model: String, serverVersion: String? = nil) {
        self.text = text
        self.rawText = rawText ?? text
        self.cleanedText = cleanedText ?? text
        self.polishedText = polishedText
        self.html = html
        self.edits = edits
        self.steps = steps
        self.timings = timings
        self.durationSeconds = durationSeconds
        self.backend = backend
        self.model = model
        self.serverVersion = serverVersion
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        text = try c.decode(String.self, forKey: .text)
        rawText = try c.decodeIfPresent(String.self, forKey: .rawText) ?? text
        cleanedText = try c.decodeIfPresent(String.self, forKey: .cleanedText) ?? text
        polishedText = try c.decodeIfPresent(String.self, forKey: .polishedText)
        html = try c.decodeIfPresent(String.self, forKey: .html)
        // An edit that doesn't parse is left out rather than failing the answer.
        edits = (try? c.decodeIfPresent([LenientElement<CleanupEdit>].self, forKey: .edits))?.compactMap(\.value) ?? []
        steps = try c.decodeIfPresent([String].self, forKey: .steps) ?? []
        timings = try c.decodeIfPresent(Timings.self, forKey: .timings) ?? Timings()
        durationSeconds = try c.decodeIfPresent(Double.self, forKey: .durationSeconds) ?? 0
        backend = try c.decodeIfPresent(String.self, forKey: .backend) ?? ""
        model = try c.decodeIfPresent(String.self, forKey: .model) ?? ""
        serverVersion = try c.decodeIfPresent(String.self, forKey: .serverVersion)
    }
}

/// A transcription's answer and where it was made.
public struct TranscriptionOutput: Sendable, Equatable {
    public var answer: HostAnswer
    /// This Mac's own server, or a host on the network.
    public var placement: ComputePlacement
    /// From the end of the upload to the answer, as this client measured it.
    public var roundTripMs: Int

    public init(answer: HostAnswer, placement: ComputePlacement, roundTripMs: Int = 0) {
        self.answer = answer
        self.placement = placement
        self.roundTripMs = roundTripMs
    }

    public var text: String { answer.text }
    public var model: String { answer.model }
    public var backend: String { answer.backend }
}

/// Why a transcription on the host failed. The messages are the Rust client's.
public enum RemoteTranscriptionError: LocalizedError, Equatable, Sendable {
    case timedOut(Int)
    case invalidResponse(String)
    case noSpeech
    case http(status: Int, message: String)
    case unreachable(String)
    /// This Mac's own server isn't running (it failed to start, or is still starting).
    case serverNotRunning(String)

    public var errorDescription: String? {
        switch self {
        case .timedOut(let s): "The transcription server did not answer within \(s) seconds of the recording ending"
        case .invalidResponse(let d): "The transcription server sent an answer that could not be read: \(d)"
        case .noSpeech: "No speech was heard"
        case .http(_, let m): m
        case .unreachable(let d): "The transcription server could not be reached: \(d)"
        case .serverNotRunning(let why): why
        }
    }

    /// Worth sending the recording again: the host was down, busy, timed out or failed on its
    /// side. A refusal (bad token, too long, bad request) or "no speech" would only repeat.
    public var isRetryable: Bool {
        switch self {
        case .timedOut, .invalidResponse, .unreachable, .serverNotRunning: true
        case .http(let status, _): status == 408 || status == 429 || status >= 500
        case .noSpeech: false
        }
    }

    /// The answer to a stream or batch upload: the text to insert, or why there isn't any. An
    /// answer with no text means that no speech was heard (or the cleanup left nothing).
    public static func interpret(status: Int, body: Data, elapsedMs: Int, placement: ComputePlacement) throws(RemoteTranscriptionError) -> TranscriptionOutput {
        guard (200..<300).contains(status) else {
            throw .http(status: status, message: RemoteProtocol.errorMessage(statusCode: status, body: body))
        }
        let answer: HostAnswer
        do { answer = try JSONDecoder().decode(HostAnswer.self, from: body) } catch {
            throw .invalidResponse(error.localizedDescription)
        }
        guard !answer.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw .noSpeech }
        return TranscriptionOutput(answer: answer, placement: placement, roundTripMs: elapsedMs)
    }
}

/// A server that a dictation can go to: its address and token, and whether it is this Mac's own.
public struct TranscriptionServer: Sendable, Equatable {
    public var baseURL: URL
    public var token: String
    /// Where its text is made, for the history and the pill.
    public var placement: ComputePlacement

    public init(baseURL: URL, token: String, placement: ComputePlacement) {
        self.baseURL = baseURL
        self.token = token
        self.placement = placement
    }

    public var isThisMac: Bool { placement != .remoteHost }
}

/// `POST /v1/transcriptions`: a whole recording as one WAV upload after its request frame. This
/// is how a kept dictation is sent again. A stream can't be resumed, so a retry always sends all
/// of the audio.
public struct RemoteBatchClient: Sendable {
    public var server: TranscriptionServer
    public var request: TranscriptionRequest
    public var transport: any HTTPTransport

    public init(server: TranscriptionServer, request: TranscriptionRequest, transport: any HTTPTransport = URLSessionTransport()) {
        self.server = server
        self.request = request.withoutLiveID
        self.transport = transport
    }

    /// `timeout` bounds the whole exchange: upload, the host's queue and the decode.
    public func transcribe(wav: Data, timeout: Duration) async throws -> TranscriptionOutput {
        var http = URLRequest(url: RemoteURLPolicy.endpoint(server.baseURL, RemoteProtocol.batchPath))
        http.httpMethod = "POST"
        http.httpBody = request.frame() + wav
        http.timeoutInterval = max(1, Double(timeout.components.seconds))
        for (k, v) in RemoteProtocol.authHeaders(token: server.token) { http.setValue(v, forHTTPHeaderField: k) }
        http.setValue(RemoteProtocol.transcriptionContentType, forHTTPHeaderField: "Content-Type")
        let started = ContinuousClock.now
        let seconds = Int(timeout.components.seconds)
        let (data, response) = try await withThrowingTaskGroup(of: (Data, HTTPURLResponse).self) { group in
            group.addTask { [transport, http] in
                do { return try await transport.data(for: http) } catch let error as URLError {
                    throw error.code == .timedOut ? RemoteTranscriptionError.timedOut(seconds)
                        : RemoteTranscriptionError.unreachable(error.localizedDescription)
                }
            }
            group.addTask {
                try await Task.sleep(for: timeout)
                throw RemoteTranscriptionError.timedOut(seconds)
            }
            defer { group.cancelAll() }
            return try await group.next()!
        }
        let ms = Int((ContinuousClock.now - started) / .milliseconds(1))
        return try RemoteTranscriptionError.interpret(status: response.statusCode, body: data, elapsedMs: ms, placement: server.placement)
    }
}

/// One event of `GET /v1/transcriptions/live`.
public enum LiveTextEvent: Sendable, Equatable {
    /// Everything heard so far: `committed`, which won't change, then `tentative`, which may.
    case partial(revision: Int, committed: String, tentative: String)
    /// The stream's answer: the live text is over.
    case final
    /// The stream failed: the live text is over.
    case error(status: Int, message: String)

    /// Nil for an event of a type this client doesn't know, or one that doesn't parse.
    public init?(_ event: SSEEvent) {
        switch event.type {
        case "partial":
            guard let object = try? JSONSerialization.jsonObject(with: Data(event.data.utf8)) as? [String: Any] else { return nil }
            self = .partial(revision: object["revision"] as? Int ?? 0, committed: object["committed"] as? String ?? "",
                            tentative: object["tentative"] as? String ?? "")
        case "final":
            self = .final
        case "error":
            let object = (try? JSONSerialization.jsonObject(with: Data(event.data.utf8)) as? [String: Any]) ?? [:]
            self = .error(status: object["status"] as? Int ?? 0, message: object["error"] as? String ?? "")
        default:
            return nil
        }
    }

    /// The text to show: the committed text followed by the tentative text.
    public var text: String? {
        guard case .partial(_, let committed, let tentative) = self else { return nil }
        return LiveTranscript.join([committed, tentative])
    }
}

/// `POST /v1/config` on this Mac's own server: the settings that belong to the server.
public struct HostConfigClient: Sendable {
    public struct Update: Encodable, Sendable, Equatable {
        public var model: String?
        public var voiceActivityDetection: Bool?

        public init(model: String? = nil, voiceActivityDetection: Bool? = nil) {
            self.model = model
            self.voiceActivityDetection = voiceActivityDetection
        }
    }

    public var server: TranscriptionServer
    public var transport: any HTTPTransport

    public init(server: TranscriptionServer, transport: any HTTPTransport = URLSessionTransport()) {
        self.server = server
        self.transport = transport
    }

    public func apply(_ update: Update) async throws {
        var http = URLRequest(url: RemoteURLPolicy.endpoint(server.baseURL, RemoteProtocol.configPath), timeoutInterval: 10)
        http.httpMethod = "POST"
        http.httpBody = try JSONEncoder().encode(update)
        for (k, v) in RemoteProtocol.authHeaders(token: server.token) { http.setValue(v, forHTTPHeaderField: k) }
        http.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let (data, response) = try await transport.data(for: http)
        guard (200..<300).contains(response.statusCode) else {
            throw RemoteTranscriptionError.http(status: response.statusCode,
                                                message: RemoteProtocol.errorMessage(statusCode: response.statusCode, body: data))
        }
    }
}

extension TranscriptHistoryItem {
    /// A dictation's history entry from the server's answer: the text that was inserted, the
    /// words as heard, the cleanup's edits, the style and why, the server's timings, the model
    /// and the engine. `roundTripMs` runs from release to the answer, and `totalMs` to the text
    /// being inserted (0 for a dictation that was sent again later).
    public init(_ output: TranscriptionOutput, id: String, createdAt: Int64, durationSeconds: Double, appName: String?,
                appBundleId: String?, style: StyleResolution, roundTripMs: Int, totalMs: Int) {
        let answer = output.answer
        self.init(id: id, createdAt: createdAt, text: answer.text, backend: answer.backend,
                  location: output.placement == .remoteHost ? "remote-host" : "local", durationSeconds: durationSeconds,
                  timings: DictationTimings(transcribeMs: roundTripMs, speechModelMs: answer.timings.transcribeMs, totalMs: totalMs),
                  model: answer.model, appName: appName, appBundleId: appBundleId, rawText: answer.rawText,
                  cleanupEdits: answer.edits, style: style.style.rawValue, styleReason: style.reason,
                  cleanupMs: answer.timings.cleanupMs)
    }
}
