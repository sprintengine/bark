import FairspokenCore
import Foundation
import OSLog
import Synchronization

/// One dictation streamed to a server while the person speaks (`POST /v1/transcriptions/stream`):
/// a request frame with the person's settings first, then the audio as it is captured, later
/// request frames as the destination is read, and a last one at release. The answer is read once
/// the upload ends.
///
/// The connection has no overall timeout while audio flows. `timeoutSeconds` is the connect
/// timeout and the wait for the answer after the stream ends.
nonisolated final class HostStreamSession: TranscriptionSession, @unchecked Sendable {
    typealias RemoteError = RemoteTranscriptionError

    /// The protocol allows eight request frames in a stream. One is kept for the last.
    static let maxFrames = 8

    let server: TranscriptionServer
    private let writer: BodyStreamWriter
    private let responseTask: Task<(Data, URLResponse), Error>
    private let timeoutSeconds: Int
    private let started = ContinuousClock.now
    /// The request frames sent so far, and the request as the host sees it.
    private let sent: Mutex<(frames: Int, request: TranscriptionRequest)>

    init(server: TranscriptionServer, request: TranscriptionRequest, timeoutSeconds: Int) {
        self.server = server
        var input: InputStream?
        var output: OutputStream?
        Stream.getBoundStreams(withBufferSize: 64 * 1024, inputStream: &input, outputStream: &output)
        writer = BodyStreamWriter(stream: output!)
        self.timeoutSeconds = max(5, timeoutSeconds)
        sent = Mutex((1, request))

        var http = URLRequest(url: RemoteURLPolicy.endpoint(server.baseURL, RemoteProtocol.streamPath))
        http.httpMethod = "POST"
        http.httpBodyStream = input
        for (k, v) in RemoteProtocol.authHeaders(token: server.token) { http.setValue(v, forHTTPHeaderField: k) }
        http.setValue(RemoteProtocol.transcriptionContentType, forHTTPHeaderField: "Content-Type")

        let config = URLSessionConfiguration.ephemeral
        // The wait between packets. Audio keeps flowing while the person speaks.
        config.timeoutIntervalForRequest = TimeInterval(max(5, timeoutSeconds))
        config.timeoutIntervalForResource = 3600
        config.waitsForConnectivity = false
        let session = URLSession(configuration: config)
        responseTask = Task.detached {
            defer { session.finishTasksAndInvalidate() }
            return try await session.data(for: http)
        }
        writer.open()
        writer.enqueue(request.frame())
    }

    func append(_ samples16k: [Float]) {
        guard !samples16k.isEmpty else { return }
        writer.enqueue(StreamFrameCodec.encodeFrames(sampleRate: 16_000, samples: PCM.int16(from: samples16k)))
    }

    /// Sends the fields of `request` that differ from what the host has, while a frame is left
    /// for them.
    func update(_ request: TranscriptionRequest) {
        send(request, last: false)
    }

    func finish(final: TranscriptionRequest?) async throws -> TranscriptionOutput {
        if let final { send(final, last: true) }
        writer.close()
        let timeout = timeoutSeconds
        let (data, response) = try await withThrowingTaskGroup(of: (Data, URLResponse).self) { group in
            group.addTask { [responseTask] in
                // Awaiting an unstructured task's value ignores cancellation, so the timeout
                // below could never end the group: cancelling this child cancels the request.
                do {
                    return try await withTaskCancellationHandler {
                        try await responseTask.value
                    } onCancel: {
                        responseTask.cancel()
                    }
                } catch let error as URLError {
                    throw RemoteError.unreachable(error.localizedDescription)
                }
            }
            group.addTask {
                try await Task.sleep(for: .seconds(timeout))
                throw RemoteError.timedOut(timeout)
            }
            defer { group.cancelAll() }
            return try await group.next()!
        }
        guard let http = response as? HTTPURLResponse else { throw RemoteError.invalidResponse("The answer wasn't HTTP") }
        let ms = Int((ContinuousClock.now - started) / .milliseconds(1))
        return try RemoteError.interpret(status: http.statusCode, body: data, elapsedMs: ms, placement: server.placement)
    }

    func cancel() {
        writer.close()
        responseTask.cancel()
    }

    private func send(_ request: TranscriptionRequest, last: Bool) {
        var frame = request
        // Only a stream's first frame may carry these.
        frame.language = nil
        frame.vocabularyHints = nil
        frame.liveId = nil
        let data: Data? = sent.withLock { state in
            guard state.frames < (last ? Self.maxFrames : Self.maxFrames - 1) else { return nil }
            let next = frame.merged(over: state.request)
            guard next != state.request else { return nil }
            state.frames += 1
            state.request = next
            return frame.frame()
        }
        if let data { writer.enqueue(data) }
    }
}

/// Feeds a bound `OutputStream` from a serial queue. Writes block briefly when the 64 KB pipe is
/// full, so a slow link delays the audio rather than dropping it.
nonisolated final class BodyStreamWriter: @unchecked Sendable {
    private let stream: OutputStream
    private let queue = DispatchQueue(label: "host-stream-writer", qos: .userInitiated)
    private var closed = false

    init(stream: OutputStream) { self.stream = stream }

    func open() { queue.async { self.stream.open() } }

    func enqueue(_ data: Data) {
        queue.async {
            guard !self.closed else { return }
            data.withUnsafeBytes { raw in
                guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { return }
                var offset = 0
                var stalls = 0
                while offset < data.count, !self.closed {
                    if self.stream.streamStatus == .error || self.stream.streamStatus == .closed { self.closed = true; return }
                    if !self.stream.hasSpaceAvailable {
                        stalls += 1
                        // About 60 seconds with nothing read: give up.
                        if stalls > 30_000 { self.closed = true; return }
                        usleep(2_000)
                        continue
                    }
                    let n = self.stream.write(base + offset, maxLength: data.count - offset)
                    if n < 0 { self.closed = true; return }
                    offset += n
                    stalls = 0
                }
            }
        }
    }

    func close() {
        queue.async {
            guard !self.closed else { return }
            self.closed = true
            self.stream.close()
        }
    }
}

/// The text of a stream as the server hears it (`GET /v1/transcriptions/live`), for the pill.
/// It works the same with this Mac's server and with a host on the network. A failure only
/// means that no text is shown while speaking: the dictation itself carries on.
nonisolated enum LiveTextReader {
    private static let log = Logger(subsystem: AppInfo.bundleID, category: "live-text")

    /// Reads the live text of stream `liveID` until it ends or the task is cancelled. `onEvent`
    /// gets every event that this client knows, on the main actor.
    static func read(server: TranscriptionServer, liveID: String, onEvent: @escaping @MainActor @Sendable (LiveTextEvent) -> Void) async {
        var components = URLComponents(url: RemoteURLPolicy.endpoint(server.baseURL, RemoteProtocol.livePath), resolvingAgainstBaseURL: false)
        components?.queryItems = [URLQueryItem(name: "id", value: liveID)]
        guard let url = components?.url else { return }
        var request = URLRequest(url: url, timeoutInterval: 3600)
        for (k, v) in RemoteProtocol.authHeaders(token: server.token) { request.setValue(v, forHTTPHeaderField: k) }
        request.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 60
        config.waitsForConnectivity = false
        let session = URLSession(configuration: config)
        defer { session.invalidateAndCancel() }
        do {
            let (bytes, response) = try await session.bytes(for: request)
            guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
                log.notice("The server didn't send live text (status \((response as? HTTPURLResponse)?.statusCode ?? 0))")
                return
            }
            var parser = SSEParser()
            for try await byte in bytes {
                guard let message = parser.push(byte), case .event(let raw) = message, let event = LiveTextEvent(raw) else { continue }
                await onEvent(event)
                switch event {
                case .final, .error: return
                case .partial: continue
                }
            }
        } catch {
            if !Task.isCancelled { log.notice("Live text ended early: \(error.localizedDescription, privacy: .public)") }
        }
    }
}

/// `GET /v1/health`: the Settings "Test connection" button and the host's status.
nonisolated enum HostHealthClient {
    static func health(baseURL: String, token: String, timeout: TimeInterval = 8) async throws -> RemoteHealth {
        let base = try RemoteURLPolicy.validateBaseURL(baseURL)
        var request = URLRequest(url: RemoteURLPolicy.endpoint(base, RemoteProtocol.healthPath), timeoutInterval: timeout)
        for (k, v) in RemoteProtocol.authHeaders(token: token) { request.setValue(v, forHTTPHeaderField: k) }
        let (data, response) = try await URLSession.shared.data(for: request)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else {
            throw RemoteTranscriptionError.http(status: status, message: RemoteProtocol.errorMessage(statusCode: status, body: data))
        }
        return try JSONDecoder().decode(RemoteHealth.self, from: data)
    }
}
