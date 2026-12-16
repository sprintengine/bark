import Foundation

/// The HTTP side of the host: authentication, routing and the endpoint handlers of
/// PROTOCOL.md, mirroring `handle_request` and friends in src-tauri/src/host/mod.rs.
public final class HostRouter: Sendable {
    public let runtime: HostRuntime
    private let dashboardHTML: [UInt8]
    let heartbeat: Duration

    static let maxConfigBodyBytes = 4 * 1024
    static let maxClientNameLength = 64
    /// The rate limiter's key for a request with no peer address.
    static let unknownClient = "unknown"
    static let maxBatchHeaderBytes = 64 * 1024
    static let maxBatchBytesPerSecond = 192_000 * 2
    /// The protocol version that `/v1/hello` reports (PROTOCOL.md).
    public static let protocolVersion = 2

    public init(runtime: HostRuntime, dashboardHTML: [UInt8], heartbeat: Duration = .seconds(15)) {
        self.runtime = runtime
        self.dashboardHTML = dashboardHTML
        self.heartbeat = heartbeat
    }

    public func handle(_ request: HTTPServerRequest) async {
        let head = request.head
        let method = head.method
        let path = head.path
        // The dashboard page holds no secrets and authenticates its own calls.
        if method == "GET" && path == "/" {
            await request.respond(status: 200, contentType: "text/html; charset=utf-8", body: dashboardHTML)
            return
        }
        if method == "GET" && path == "/favicon.ico" {
            await request.respond(status: 204)
            return
        }
        // Discovery and pairing come before the client has the token.
        if method == "GET" && path == "/v1/hello" {
            await hello(request)
            return
        }
        if method == "POST" && path == "/v1/pair" {
            await pair(request)
            return
        }
        guard authorized(head) else {
            await request.respondJSON(401, .object([("error", .string("unauthorized"))]))
            return
        }
        switch (method, path) {
        case ("GET", "/v1/health"):
            await request.respondJSON(200, .object([
                ("ok", .bool(true)), ("mode", .string("standalone-host")), ("backend", .string(runtime.backend.backendName(for: runtime.liveSettings.workerModels.first ?? HostConfiguration.defaultModel))),
                ("serverVersion", .string(runtime.serverVersion)),
            ]))
        case ("GET", "/v1/stats"):
            await request.respondJSON(200, runtime.statsJSON())
        case ("GET", "/v1/events"):
            await events(request)
        case ("POST", "/v1/config"):
            await config(request)
        case ("POST", "/v1/models/download"):
            await download(request)
        case ("POST", "/v1/transcriptions"):
            await batch(request)
        case ("POST", "/v1/transcriptions/stream"):
            await stream(request)
        case ("GET", "/v1/transcriptions/live"):
            await liveText(request)
        case ("POST", "/v1/polish"):
            await polish(request)
        default:
            await request.respondJSON(404, .object([("error", .string("not_found"))]))
        }
    }

    // MARK: Auth and client identity

    /// `Authorization: Bearer <token>` on any method, or `?token=` on GET only.
    func authorized(_ head: HTTPRequestHead) -> Bool {
        guard let token = runtime.authToken else { return true }
        if let auth = head.header("authorization"), auth.hasPrefix("Bearer "),
           Self.constantTimeEqual(Array(auth.dropFirst(7).utf8), Array(token.utf8)) {
            return true
        }
        if head.method == "GET", let q = head.queryParameter("token"), Self.constantTimeEqual(Array(q.utf8), Array(token.utf8)) {
            return true
        }
        return false
    }

    public static func constantTimeEqual(_ a: [UInt8], _ b: [UInt8]) -> Bool {
        guard a.count == b.count else { return false }
        var diff: UInt8 = 0
        for i in 0..<a.count { diff |= a[i] ^ b[i] }
        return diff == 0
    }

    /// The peer IP; behind `tailscale serve` (loopback), the first `X-Forwarded-For` or
    /// `Tailscale-User-Login` value, which are trusted only from loopback.
    public static func clientAddress(peer: String?, head: HTTPRequestHead) -> String? {
        guard let peer else { return nil }
        if isLoopback(peer) {
            for name in ["x-forwarded-for", "tailscale-user-login"] {
                if let value = head.header(name)?.split(separator: ",", omittingEmptySubsequences: false).first?
                    .trimmingCharacters(in: .whitespaces), !value.isEmpty {
                    return value
                }
            }
        }
        return peer
    }

    static func isLoopback(_ address: String) -> Bool {
        address == "::1" || address.hasPrefix("127.")
    }

    // MARK: Events

    private func events(_ request: HTTPServerRequest) async {
        let subscription: EventSubscription
        let snapshot: HostJSON
        do {
            (subscription, snapshot) = try runtime.subscribe()
        } catch {
            await request.respondError(503, error.message)
            return
        }
        defer { subscription.cancel() }
        await serveEvents(request, first: [SSE.frame(event: "snapshot", data: snapshot.serialized)], subscription: subscription)
    }

    /// Writes a Server-Sent Events answer: the `first` frames, then the subscription's frames
    /// as they come, with a `: ping` heartbeat while it is idle, until the subscription closes
    /// or the client goes away. `/v1/events` and `/v1/transcriptions/live` both answer with it.
    private func serveEvents(_ request: HTTPServerRequest, first: [String], subscription: EventSubscription) async {
        let chunked = !request.head.isHTTP10
        var headers: [(String, String)] = [
            ("Content-Type", "text/event-stream"), ("Cache-Control", "no-cache"), ("Connection", "close"), ("X-Accel-Buffering", "no"),
        ]
        if chunked { headers.append(("Transfer-Encoding", "chunked")) }
        func write(_ frame: String) async throws {
            let bytes = Array(frame.utf8)
            try await request.writeRaw(chunked ? HTTPStatus.chunk(bytes) : bytes)
        }
        // A closed tab is noticed straight away rather than at the next heartbeat.
        let watcher = Task { [request] in
            await request.waitForPeerClose()
            subscription.cancel()
        }
        defer { watcher.cancel() }
        do {
            try await request.startStreaming(status: 200, headers: headers)
            for frame in first { try await write(frame) }
            loop: while true {
                switch await subscription.next(timeout: heartbeat) {
                case .frame(let frame): try await write(frame)
                case .timeout: try await write(SSE.heartbeat)
                case .closed: break loop
                }
            }
            // The last chunk, so that a client sees the answer end cleanly.
            if chunked { try await request.writeRaw(Array("0\r\n\r\n".utf8)) }
        } catch {
            // A write failed: the client went away. Dropping the subscription frees its slot.
        }
    }

    // MARK: Discovery and pairing

    /// Who this is, for a client scanning the tailnet. Nothing else: no models, clients or stats.
    private func hello(_ request: HTTPServerRequest) async {
        await request.respondJSON(200, .object([
            ("service", .string("fairspoken-host")), ("protocol", .int(Self.protocolVersion)), ("name", .string(runtime.displayName)),
            ("serverVersion", .string(runtime.serverVersion)), ("auth", .string(runtime.credentials.authMode)),
            ("features", .array(runtime.cleanupTaggerModel == nil
                ? [.string("polish")] : [.string("polish"), .string("cleanupTagger")])),
        ]))
    }

    struct RequestError: Error {
        var message: String
    }

    struct PairRequest: Equatable {
        var password: String
        var clientName: String?
    }

    /// `{"password": "…", "clientName": "…"?}` with unknown fields rejected (serde's
    /// `deny_unknown_fields`). `clientName` is tidied like a host name (trimmed, no control characters, at most 64); it is only shown.
    static func parsePairRequest(_ body: [UInt8]) -> Result<PairRequest, RequestError> {
        guard let object = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any] else {
            return .failure(RequestError(message: "Invalid pair request: expected a JSON object with a password field"))
        }
        for key in object.keys.sorted() where key != "password" && key != "clientName" {
            return .failure(RequestError(message: "Invalid pair request: unknown field `\(key)`, expected `password` or `clientName`"))
        }
        guard let password = object["password"] as? String else {
            return .failure(RequestError(message: object["password"] == nil ? "Invalid pair request: missing field `password`"
                                                                            : "Invalid pair request: password must be a string"))
        }
        var clientName: String?
        switch object["clientName"] {
        case nil, is NSNull: break
        case let name as String: clientName = HostConfiguration.cleanName(name, maxLength: maxClientNameLength)
        default:
            return .failure(RequestError(message: "Invalid pair request: clientName must be a string"))
        }
        return .success(PairRequest(password: password, clientName: clientName))
    }

    private func pair(_ request: HTTPServerRequest) async {
        let body: [UInt8]
        do { body = try await request.readBody(limit: Self.maxConfigBodyBytes) } catch {
            await request.respondError(413, "Pair request body is too large")
            return
        }
        let parsed: PairRequest
        switch Self.parsePairRequest(body) {
        case .success(let p): parsed = p
        case .failure(let e):
            await request.respondError(400, e.message)
            return
        }
        let client = Self.clientAddress(peer: request.peerAddress, head: request.head)
        let name: HostJSON = .string(runtime.displayName)
        switch runtime.pair(password: parsed.password, clientName: parsed.clientName, client: client) {
        case .paired(let token):
            await request.respondJSON(200, .object([("token", .optionalString(token)), ("name", name)]))
        case .wrongPassword:
            await request.respondError(401, "wrong password")
        case .disabled:
            await request.respondError(404, "pairing disabled")
        case .limited(let seconds):
            let body: HostJSON = .object([("error", .string("too many attempts")), ("retryAfterSeconds", .int(seconds))])
            await request.respond(status: 429, contentType: "application/json", body: body.bytes, extraHeaders: [("Retry-After", String(seconds))])
        }
    }

    // MARK: Config and models

    private func config(_ request: HTTPServerRequest) async {
        let body: [UInt8]
        do { body = try await request.readBody(limit: Self.maxConfigBodyBytes) } catch {
            await request.respondError(413, "Transcription request body exceeds host maximum upload size")
            return
        }
        let update: HostConfigUpdate
        do { update = try HostConfigUpdate.parse(body) } catch {
            await request.respondError(400, error.message)
            return
        }
        do {
            let next = try runtime.applyConfigUpdate(update)
            await request.respondJSON(200, next.configResponse(pairingEnabled: runtime.pairingEnabled))
        } catch {
            switch error {
            case .invalid(let m): await request.respondError(400, m)
            case .conflict(let m): await request.respondError(409, m)
            case .notSaved(let m): await request.respondError(500, m)
            }
        }
    }

    private func download(_ request: HTTPServerRequest) async {
        let body: [UInt8]
        do { body = try await request.readBody(limit: Self.maxConfigBodyBytes) } catch {
            await request.respondError(413, "Transcription request body exceeds host maximum upload size")
            return
        }
        guard let object = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any] else {
            await request.respondError(400, "Invalid model download request: expected a JSON object with a model field")
            return
        }
        for key in object.keys.sorted() where key != "model" {
            await request.respondError(400, "Invalid model download request: unknown field `\(key)`, expected `model`")
            return
        }
        guard let model = object["model"] as? String else {
            await request.respondError(400, "Invalid model download request: missing field `model`")
            return
        }
        do {
            try runtime.startDownload(model)
            await request.respondJSON(202, .object([("model", .string(model)), ("status", .string("downloading"))]))
        } catch {
            switch error {
            case .unsupported(let m): await request.respondError(400, m)
            case .inProgress: await request.respondError(409, "A model download is already in progress")
            }
        }
    }

    // MARK: Transcription

    private func status(of error: HostRuntime.RuntimeError) -> RequestProblem {
        switch error {
        case .queueFull(let m): RequestProblem(429, m)
        case .workerFailed(let m): RequestProblem(500, m)
        }
    }

    /// The answer of both transcription routes: the text steps on the speech model's text, and
    /// the timings. `uploadEnded` is when the body was read in full. A stream's `live` text gets
    /// its `cleaned` event as soon as the cleanup is done. This host has no polish model, so that
    /// is the answer's text.
    func answer(_ outcome: TranscriptionOutcome, options: TranscriptionOptions, uploadEnded: ContinuousClock.Instant,
                streamed: Bool, live: LiveStream? = nil) -> HostJSON {
        let cleanupStarted = ContinuousClock.now
        let result = HostTextPipeline.run(raw: outcome.rawText, options: options, model: outcome.model,
                                          tagger: runtime.cleanupTagger)
        live?.cleaned(result.text)
        let done = ContinuousClock.now
        // For a stream the speech model was busy while the client spoke; what counts is the wait
        // after the client stopped.
        let transcribeFrom = streamed ? max(uploadEnded, outcome.startedAt) : outcome.startedAt
        let timings = HostTextPipeline.Timings(
            queueMs: HostMetrics.ms(outcome.queueWait), transcribeMs: HostMetrics.ms(outcome.rawReadyAt - transcribeFrom),
            cleanupMs: HostMetrics.ms(done - cleanupStarted), totalMs: HostMetrics.ms(done - uploadEnded))
        return HostTextPipeline.answer(result, timings: timings, durationSeconds: outcome.durationSeconds, backend: outcome.backend,
                                       model: outcome.model, serverVersion: runtime.serverVersion)
    }

    /// `POST /v1/transcriptions`: an optional request frame, then a WAV file.
    private func batch(_ request: HTTPServerRequest) async {
        let client = Self.clientAddress(peer: request.peerAddress, head: request.head)
        runtime.metrics.clientRequest(client)
        let limit = Self.maxBatchHeaderBytes + Self.maxBatchBytesPerSecond * runtime.liveSettings.maxRecordingSeconds
            + 8 + TranscriptionOptions.maxFrameBytes
        let body: [UInt8]
        do { body = try await request.readBody(limit: limit) } catch {
            runtime.metrics.rejectJob(client: client)
            await request.respondError(413, error is HTTPServerRequest.BodyError
                ? "Transcription request body exceeds host maximum upload size"
                : "Failed to read transcription request body: \(error.localizedDescription)")
            return
        }
        let uploadEnded = ContinuousClock.now
        let options: TranscriptionOptions
        let wav: ArraySlice<UInt8>
        do { (options, wav) = try RequestFrameSplitter.split(body) } catch {
            await request.respondError(error.status, error.message)
            return
        }
        let recording: HostRecording
        do { recording = try WAVDecoder.decode(Array(wav)) } catch {
            await request.respondError(400, error.message)
            return
        }
        if let message = runtime.validateDuration(recording.durationSeconds) {
            runtime.metrics.rejectJob(client: client)
            await request.respondError(413, message)
            return
        }
        switch runtime.enqueue(.recording(recording), speech: options.speechHints, source: "batch", client: client,
                               audioSeconds: recording.durationSeconds) {
        case .failure(let error):
            let problem = status(of: error)
            await request.respondError(problem.status, problem.message)
        case .success(let result):
            switch await result.wait() {
            case .success(let outcome):
                await request.respondJSON(200, answer(outcome, options: options, uploadEnded: uploadEnded, streamed: false))
            case .failure(let error):
                let problem = status(of: error)
                await request.respondError(problem.status, problem.message)
            }
        }
    }

    /// `POST /v1/transcriptions/stream`: request frames and audio frames while the client speaks.
    private func stream(_ request: HTTPServerRequest) async {
        let client = Self.clientAddress(peer: request.peerAddress, head: request.head)
        runtime.metrics.clientRequest(client)
        guard let streamID = runtime.metrics.tryBeginStream(client: client, maxActiveStreams: runtime.liveSettings.maxActiveStreams) else {
            await request.respondError(429, "Server is at active stream capacity")
            return
        }
        // Queue the job before reading the body so a worker decodes while the client speaks. The
        // worker learns the language and the live id from the first frame, through the feed.
        let feed = StreamFeed()
        let result: JobResult
        switch runtime.enqueue(.stream(feed), speech: TranscriptionOptions().speechHints, source: "stream", client: client, audioSeconds: 0) {
        case .failure(let error):
            let problem = status(of: error)
            await request.respondError(problem.status, problem.message)
            runtime.metrics.finishStream(streamID, audioSeconds: 0)
            return
        case .success(let r):
            result = r
        }

        let maxSeconds = runtime.liveSettings.maxRecordingSeconds
        var reader = StreamFrameReader()
        var frames = RequestFrames()
        var live: LiveStream?
        var begun = false
        var samples = 0
        var rate: Int?
        var failure: RequestProblem?
        reading: do {
            while let chunk = try await request.readBodyChunk() {
                reader.feed(chunk)
                while let item = try reader.next() {
                    switch item {
                    case .request(let json):
                        do { try frames.add(json, firstOfBody: !begun) } catch {
                            failure = error
                            break reading
                        }
                        guard !begun else { continue }
                        begun = true
                        if let id = frames.options.liveID {
                            do { live = try runtime.liveText.claim(id) } catch {
                                failure = RequestProblem(409, "Another stream is using this liveId")
                                break reading
                            }
                        }
                        feed.send(.options(speech: frames.options.speechHints, live: live))
                    case .audio(let frame):
                        if !begun {
                            begun = true
                            feed.send(.options(speech: frames.options.speechHints, live: nil))
                        }
                        if frame.samples.isEmpty { continue }
                        if let r = rate, r != frame.sampleRate {
                            failure = RequestProblem(413, "Remote stream sample rate changed during recording")
                            break reading
                        }
                        rate = frame.sampleRate
                        samples += frame.samples.count
                        if samples > frame.sampleRate * maxSeconds {
                            failure = RequestProblem(413, "Recording exceeds host maximum of \(maxSeconds) seconds")
                            break reading
                        }
                        feed.send(.frame(frame.samples, sampleRate: frame.sampleRate))
                    }
                }
            }
            try reader.finish()
            if samples == 0 || rate == nil { failure = RequestProblem(400, "No audio samples were captured") }
        } catch let error as StreamFrameReader.ReadError {
            failure = RequestProblem(error.status, error.message)
        } catch {
            failure = RequestProblem(400, "Failed to read remote stream: \(error.localizedDescription)")
        }

        if let failure {
            feed.send(.abort)
            feed.finish()
            runtime.metrics.rejectJob(client: client)
            live?.fail(status: failure.status, message: failure.message)
            await request.respondError(failure.status, failure.message)
            runtime.metrics.finishStream(streamID, audioSeconds: 0)
            return
        }
        let audioSeconds = Double(samples) / Double(rate ?? 16_000)
        let uploadEnded = ContinuousClock.now
        // The stream's end is published before the worker can finish, so `stream_finished`
        // always precedes the job's terminal event.
        runtime.metrics.finishStream(streamID, audioSeconds: audioSeconds)
        feed.finish()
        switch await result.wait() {
        case .success(let outcome):
            let body = answer(outcome, options: frames.options, uploadEnded: uploadEnded, streamed: true, live: live)
            live?.finish(body)
            await request.respondJSON(200, body)
        case .failure(let error):
            let problem = status(of: error)
            live?.fail(status: problem.status, message: problem.message)
            await request.respondError(problem.status, problem.message)
        }
    }

    /// `GET /v1/transcriptions/live?id=<liveId>`: the text of a stream as it is heard.
    private func liveText(_ request: HTTPServerRequest) async {
        guard let id = request.head.queryParameter("id"), TranscriptionOptions.isValidLiveID(id) else {
            await request.respondError(400, "id must be a liveId: 16 to 64 letters, digits, hyphens or underscores")
            return
        }
        let token: UInt64
        let subscription: EventSubscription
        do { (token, subscription) = try runtime.liveText.watch(id) } catch {
            await request.respondError(503, "Too many live text readers for this stream (limit \(LiveRegistry.maxWatchers))")
            return
        }
        defer { runtime.liveText.unwatch(id, token: token) }
        await serveEvents(request, first: [], subscription: subscription)
    }

    // MARK: Polish

    /// `POST /v1/polish`. This host has no polish model, so the answer is the tidied text.
    private func polish(_ request: HTTPServerRequest) async {
        let body: [UInt8]
        do { body = try await request.readBody(limit: PolishRoute.maxBodyBytes) } catch {
            await request.respondError(413, "Polish request body is larger than 256 KB")
            return
        }
        do {
            let parsed = try PolishRoute.parse(body)
            await request.respondJSON(200, PolishRoute.answer(parsed))
        } catch {
            await request.respondError(error.status, error.message)
        }
    }
}
