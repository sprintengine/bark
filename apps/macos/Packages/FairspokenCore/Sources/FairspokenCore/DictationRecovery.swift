import Foundation

/// The ways to transcribe a kept recording, in the order they are tried. Each one sends the
/// whole recording (a WAV file's bytes) to a server, within the timeout.
public struct TranscriptionRoutes: Sendable {
    public typealias Send = @Sendable (_ wav: Data, _ timeout: Duration) async throws -> TranscriptionOutput

    /// The server that the person chose. Nil when it can't be reached at all (no address).
    public var remote: Send?
    /// This Mac's own server, when the chosen server is another machine: the audio then stays
    /// on this Mac (`ServerRouting`). Nil otherwise.
    public var fallback: Send?

    public init(remote: Send? = nil, fallback: Send? = nil) {
        self.remote = remote
        self.fallback = fallback
    }
}

/// How hard to try before keeping a dictation for later.
public struct DictationRetryPolicy: Sendable, Equatable {
    /// The wait before each re-send to the host.
    public var delays: [Duration]
    /// The longest all the re-sends may take together before falling back to this Mac's server.
    public var budget: Duration
    /// The longest one re-send may take.
    public var attemptTimeout: Duration

    public init(delays: [Duration], budget: Duration, attemptTimeout: Duration) {
        self.delays = delays
        self.budget = budget
        self.attemptTimeout = attemptTimeout
    }

    /// Right after the live attempt failed, while the user waits: two quick re-sends (a host
    /// that is restarting or briefly busy answers within seconds), then this Mac's own server.
    public static func live(timeoutSeconds: Int) -> DictationRetryPolicy {
        DictationRetryPolicy(delays: [.seconds(1), .seconds(3)], budget: .seconds(30), attemptTimeout: .seconds(max(5, timeoutSeconds)))
    }

    /// A kept dictation, retried in the background or with the Retry button: one re-send.
    public static func later(timeoutSeconds: Int) -> DictationRetryPolicy {
        DictationRetryPolicy(delays: [.zero], budget: .seconds(max(5, timeoutSeconds)), attemptTimeout: .seconds(max(5, timeoutSeconds)))
    }

    /// When a kept dictation is retried on its own, after `attempts` failures: 30 s, 1, 2, 5, 10,
    /// then every 30 minutes.
    public static func backoff(afterAttempts attempts: Int) -> Duration {
        let steps: [Duration] = [.seconds(30), .seconds(60), .seconds(120), .seconds(300), .seconds(600), .seconds(1800)]
        return steps[min(max(0, attempts - 1), steps.count - 1)]
    }

    public static func isDue(_ item: PendingDictation, now: Date = Date()) -> Bool {
        guard item.state == .failed else { return false }
        guard let last = item.lastAttemptDate else { return true }
        return now.timeIntervalSince(last) >= Double(backoff(afterAttempts: item.attempts).components.seconds)
    }

    /// Whether sending the same audio again could succeed.
    public static func isRetryable(_ error: Error) -> Bool {
        switch error {
        case let error as RemoteTranscriptionError: error.isRetryable
        case is RemoteURLPolicy.ValidationError: false
        default: true
        }
    }
}

/// What became of a dictation.
public enum DictationOutcome: Sendable, Equatable {
    /// Transcribed and delivered; the audio is deleted.
    case delivered(TranscriptionOutput)
    /// The host or the engine heard no speech. Right after recording the audio is deleted, as
    /// for a silent recording; a kept dictation's audio goes to the Trash instead.
    case noSpeech
    /// Every attempt failed; the audio is kept for a later retry.
    case kept(PendingDictation)
}

/// Gets a kept recording transcribed without ever losing it: the live attempt (the stream that
/// ran while the user spoke), then re-sends of the whole recording from disk to the chosen
/// server, then this Mac's own server when the chosen one is another machine. The audio is
/// deleted only after `deliver` took the transcript; if everything fails it stays on disk as a
/// failed dictation.
public struct DictationRecovery: Sendable {
    public enum Progress: Sendable, Equatable {
        /// Re-sending to the host, `attempt` of `of`.
        case retrying(attempt: Int, of: Int)
        case transcribingOnThisMac
    }

    public var store: PendingDictationStore
    var sleep: @Sendable (Duration) async throws -> Void

    public init(store: PendingDictationStore, sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }) {
        self.store = store
        self.sleep = sleep
    }

    /// `live` is the attempt already under way, nil when retrying a kept dictation. `deliver`
    /// returns false when it delivered nothing (post-processing left no words), which counts as
    /// no speech.
    public func run(_ id: String,
                    live: (@Sendable () async throws -> TranscriptionOutput)?,
                    routes: TranscriptionRoutes,
                    policy: DictationRetryPolicy,
                    progress: @Sendable (Progress) -> Void = { _ in },
                    deliver: @Sendable (TranscriptionOutput) async -> Bool) async -> DictationOutcome {
        store.update(id) { $0.state = .transcribing }
        var failures = 0
        var hostFailure: String?
        var localFailure: String?
        var hostRefused = false
        /// No speech was heard, but the audio couldn't go to the Trash, so it is kept.
        var silentButKept = false
        /// The run was cancelled: whatever comes back is not delivered, and the audio is kept.
        var withdrawn = false

        /// No speech from the first attempt deletes the audio, as for a silent recording. Once an
        /// attempt has failed (or for a kept dictation) an empty answer is no proof the recording
        /// held nothing: it goes to the Trash, where the user can still find it. If the Trash
        /// can't be used it stays kept.
        func noSpeech() -> DictationOutcome? {
            if live != nil && failures == 0 {
                store.remove(id)
                return .noSpeech
            }
            do {
                try store.trash(id)
                return .noSpeech
            } catch {
                return nil
            }
        }

        func finish(_ output: TranscriptionOutput) async -> DictationOutcome? {
            // Cancelled (Escape while transcribing, or it took too long): a transcript that
            // lands now is dropped, and the recording is kept to retry.
            if Task.isCancelled {
                withdrawn = true
                return nil
            }
            guard !output.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                if let outcome = noSpeech() { return outcome }
                silentButKept = true
                return nil
            }
            guard await deliver(output) else {
                // Refused because the run was cancelled meanwhile: not "no speech".
                if Task.isCancelled {
                    withdrawn = true
                    return nil
                }
                if let outcome = noSpeech() { return outcome }
                silentButKept = true
                return nil
            }
            store.remove(id)
            return .delivered(output)
        }

        /// Nil to keep going, an outcome when there is nothing more to try.
        func failed(_ error: Error, onThisMac: Bool = false) -> DictationOutcome? {
            if Task.isCancelled {
                withdrawn = true
                return nil
            }
            if case .noSpeech? = error as? RemoteTranscriptionError {
                if let outcome = noSpeech() { return outcome }
                silentButKept = true
                return nil
            }
            failures += 1
            if onThisMac {
                localFailure = error.localizedDescription
            } else {
                // The first answer is the telling one (later ones tend to be "unreachable").
                hostFailure = hostFailure ?? error.localizedDescription
                if !DictationRetryPolicy.isRetryable(error) { hostRefused = true }
            }
            return nil
        }

        if let live {
            do {
                if let outcome = await finish(try await live()) { return outcome }
            } catch {
                if let outcome = failed(error) { return outcome }
            }
        }

        if let remote = routes.remote, !hostRefused, !silentButKept, !withdrawn, !Task.isCancelled {
            do {
                let wav = try store.wav(id)
                let deadline = ContinuousClock.now + policy.budget
                for (i, delay) in policy.delays.enumerated() {
                    if delay > .zero { try await sleep(delay) }
                    let left = deadline - ContinuousClock.now
                    guard left > .zero else { break }
                    progress(.retrying(attempt: i + 1, of: policy.delays.count))
                    do {
                        if let outcome = await finish(try await remote(wav, min(policy.attemptTimeout, left))) { return outcome }
                    } catch {
                        if let outcome = failed(error) { return outcome }
                    }
                    if hostRefused || silentButKept || withdrawn { break }
                }
            } catch is CancellationError {
                // Fall through: the recording is kept below.
            } catch {
                _ = failed(error)
            }
        }

        if let fallback = routes.fallback, !silentButKept, !withdrawn, !Task.isCancelled {
            progress(.transcribingOnThisMac)
            do {
                if let outcome = await finish(try await fallback(try store.wav(id), policy.attemptTimeout)) { return outcome }
            } catch {
                if let outcome = failed(error, onThisMac: true) { return outcome }
            }
        }

        // Nothing worked: keep it, saying what the host and this Mac answered.
        let silent = silentButKept ? "No speech was heard, and the recording couldn't be moved to the Trash" : nil
        let stopped = withdrawn || Task.isCancelled ? "Stopped before it was transcribed" : nil
        let message = [stopped, silent, hostFailure, localFailure.map { "On this Mac: \($0)" }].compactMap(\.self).joined(separator: " · ")
        store.update(id) {
            $0.state = .failed
            $0.attempts += max(1, failures)
            $0.lastError = message.isEmpty ? "Not transcribed yet" : message
            $0.lastAttemptAt = Int64(Date().timeIntervalSince1970 * 1000)
        }
        return .kept(store.item(id) ?? PendingDictation(id: id, createdAt: Date()))
    }
}
