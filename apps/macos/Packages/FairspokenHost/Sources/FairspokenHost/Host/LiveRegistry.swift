import Foundation
import Synchronization

/// The live text of streams, by `liveId` (PROTOCOL.md, `GET /v1/transcriptions/live`). A
/// stream and its `GET`s may arrive in either order. The id is kept for 30 seconds while one
/// waits for the other, and for 30 seconds after the stream ends, so that a late `GET` still
/// gets the stream's `final` or `error`. Live text never goes to `/v1/events`.
public final class LiveRegistry: Sendable {
    public static let defaultRetention: Duration = .seconds(30)
    public static let maxWatchers = 4

    enum Phase {
        /// `GET`s are waiting for a stream with this id.
        case waiting
        case streaming
        /// The stream ended with this `final` or `error` frame.
        case ended(String)
    }

    struct Entry {
        var phase: Phase
        var watchers: [UInt64: EventSubscription] = [:]
        /// The newest `partial` frame, which a `GET` that joins late gets first.
        var latest: String?
        /// The `cleaned` frame once it was sent, which a `GET` that joins late gets after `latest`.
        var cleaned: String?
        var timer: Task<Void, Never>?
        /// Tells this entry's timer apart from the timer of an entry that replaced it.
        var generation: UInt64
    }

    public enum ClaimError: Error, Equatable { case inUse }
    public enum WatchError: Error, Equatable { case tooMany }

    private let entries = Mutex<[String: Entry]>([:])
    private let counter = Atomic<UInt64>(1)
    let retention: Duration

    public init(retention: Duration = LiveRegistry.defaultRetention) {
        self.retention = retention
    }

    private func next() -> UInt64 { counter.add(1, ordering: .relaxed).oldValue }

    /// Ids that the registry holds now, for tests.
    var count: Int { entries.withLock { $0.count } }

    // MARK: The stream's side

    /// Takes `id` for a stream. Another stream that is still running with it answers 409. A
    /// stream that ended with it, and is only kept for late `GET`s, is replaced.
    public func claim(_ id: String) throws(ClaimError) -> LiveStream {
        try entries.withLock { (all: inout [String: Entry]) throws(ClaimError) -> Void in
            if var entry = all[id] {
                switch entry.phase {
                case .streaming:
                    throw .inUse
                case .waiting:
                    entry.timer?.cancel()
                    entry.timer = nil
                    entry.phase = .streaming
                    entry.generation = next()
                    all[id] = entry
                case .ended:
                    entry.timer?.cancel()
                    all[id] = Entry(phase: .streaming, generation: next())
                }
            } else {
                all[id] = Entry(phase: .streaming, generation: next())
            }
        }
        return LiveStream(id: id, registry: self)
    }

    func publish(_ id: String, partial frame: String) {
        let watchers = entries.withLock { all -> [EventSubscription] in
            guard var entry = all[id], case .streaming = entry.phase else { return [] }
            entry.latest = frame
            all[id] = entry
            return Array(entry.watchers.values)
        }
        for watcher in watchers where !watcher.push(frame) {
            // A watcher that fell this far behind is let go; it may ask again.
            watcher.close()
        }
    }

    /// Sends the stream's `cleaned` frame once, and keeps it for a `GET` that joins late.
    func publish(_ id: String, cleaned frame: String) {
        let watchers = entries.withLock { all -> [EventSubscription] in
            guard var entry = all[id], case .streaming = entry.phase, entry.cleaned == nil else { return [] }
            entry.cleaned = frame
            all[id] = entry
            return Array(entry.watchers.values)
        }
        for watcher in watchers where !watcher.push(frame) {
            watcher.close()
        }
    }

    /// Ends the stream's live text with its `final` or `error` frame, which is kept for late
    /// `GET`s for the retention time.
    func end(_ id: String, frame: String) {
        let watchers = entries.withLock { all -> [EventSubscription] in
            guard var entry = all[id], case .streaming = entry.phase else { return [] }
            let generation = next()
            entry.phase = .ended(frame)
            entry.generation = generation
            entry.latest = nil
            entry.cleaned = nil
            let watchers = Array(entry.watchers.values)
            entry.watchers = [:]
            entry.timer = expiry(id, generation)
            all[id] = entry
            return watchers
        }
        for watcher in watchers {
            _ = watcher.push(frame)
            watcher.close()
        }
    }

    // MARK: The GET's side

    /// A subscription to `id`'s live text, already holding what the `GET` should send first:
    /// the newest partial, or the stream's end. A fifth `GET` for one id answers 503.
    public func watch(_ id: String) throws(WatchError) -> (UInt64, EventSubscription) {
        let token = next()
        let subscription = EventSubscription(id: token, hub: nil)
        try entries.withLock { (all: inout [String: Entry]) throws(WatchError) -> Void in
            var entry = all[id] ?? {
                let generation = next()
                return Entry(phase: .waiting, timer: expiry(id, generation), generation: generation)
            }()
            switch entry.phase {
            case .ended(let frame):
                _ = subscription.push(frame)
                subscription.close()
                return
            case .waiting, .streaming:
                guard entry.watchers.count < Self.maxWatchers else { throw .tooMany }
                if let latest = entry.latest { _ = subscription.push(latest) }
                if let cleaned = entry.cleaned { _ = subscription.push(cleaned) }
                entry.watchers[token] = subscription
                all[id] = entry
            }
        }
        return (token, subscription)
    }

    /// The `GET` went away.
    public func unwatch(_ id: String, token: UInt64) {
        let subscription = entries.withLock { all -> EventSubscription? in
            guard var entry = all[id], let s = entry.watchers.removeValue(forKey: token) else { return nil }
            all[id] = entry
            return s
        }
        subscription?.close()
    }

    /// The timer of an entry that waits: a `GET` with no stream gets 404, and an ended stream's
    /// answer is dropped. The timer is created under the lock, so it is stored before it can fire.
    private func expiry(_ id: String, _ generation: UInt64) -> Task<Void, Never> {
        Task { [weak self, retention] in
            try? await Task.sleep(for: retention)
            if !Task.isCancelled { self?.expire(id, generation) }
        }
    }

    private func expire(_ id: String, _ generation: UInt64) {
        let watchers = entries.withLock { all -> [EventSubscription] in
            guard let entry = all[id], entry.generation == generation else { return [] }
            switch entry.phase {
            case .streaming:
                return []
            case .waiting, .ended:
                all.removeValue(forKey: id)
                return Array(entry.watchers.values)
            }
        }
        let frame = Self.errorFrame(status: 404, message: "No stream with this id")
        for watcher in watchers {
            _ = watcher.push(frame)
            watcher.close()
        }
    }

    /// Stops every timer and lets every `GET` go (host shutdown).
    func closeAll() {
        let all = entries.withLock { all in defer { all.removeAll() }; return Array(all.values) }
        for entry in all {
            entry.timer?.cancel()
            entry.watchers.values.forEach { $0.close() }
        }
    }

    // MARK: Frames

    static func partialFrame(revision: Int, committed: String, tentative: String) -> String {
        SSE.frame(event: "partial", data: HostJSON.object([
            ("revision", .int(revision)), ("committed", .string(committed)), ("tentative", .string(tentative)),
        ]).serialized)
    }

    static func cleanedFrame(text: String) -> String {
        SSE.frame(event: "cleaned", data: HostJSON.object([("text", .string(text))]).serialized)
    }

    static func finalFrame(_ answer: HostJSON) -> String { SSE.frame(event: "final", data: answer.serialized) }

    static func errorFrame(status: Int, message: String) -> String {
        SSE.frame(event: "error", data: HostJSON.object([("status", .int(status)), ("error", .string(message))]).serialized)
    }
}

/// A stream's hold on its live id. The worker publishes partials through it, and the request
/// handler ends it with the stream's answer.
public final class LiveStream: Sendable {
    public let id: String
    private let registry: LiveRegistry
    private let state = Mutex<(revision: Int, committed: String, tentative: String, ended: Bool, cleaned: Bool)>(
        (0, "", "", false, false))

    init(id: String, registry: LiveRegistry) {
        self.id = id
        self.registry = registry
    }

    /// Sends a `partial` when the text changed.
    func publish(committed: String, tentative: String) {
        // Published under the lock, so that a partial that races `cleaned` can never follow it.
        state.withLock { s in
            guard !s.ended, !s.cleaned, s.committed != committed || s.tentative != tentative else { return }
            s.revision += 1
            s.committed = committed
            s.tentative = tentative
            registry.publish(id, partial: LiveRegistry.partialFrame(revision: s.revision, committed: committed, tentative: tentative))
        }
    }

    /// The text without polish, once the upload has ended and the cleanup is done. It is sent
    /// once, and no partial follows it.
    func cleaned(_ text: String) {
        state.withLock { s in
            guard !s.ended, !s.cleaned else { return }
            s.cleaned = true
            registry.publish(id, cleaned: LiveRegistry.cleanedFrame(text: text))
        }
    }

    /// The stream's answer, exactly as its `POST` answers it.
    func finish(_ answer: HostJSON) { end(LiveRegistry.finalFrame(answer)) }

    /// The status and message of the stream's error answer.
    func fail(status: Int, message: String) { end(LiveRegistry.errorFrame(status: status, message: message)) }

    private func end(_ frame: String) {
        let first = state.withLock { s -> Bool in defer { s.ended = true }; return !s.ended }
        if first { registry.end(id, frame: frame) }
    }
}
