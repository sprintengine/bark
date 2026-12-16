import FairspokenCore
import Foundation
import Synchronization

/// Workers, queue, live configuration and metrics of a running host, without the network
/// layer (`HostRouter` speaks HTTP on top of it). Semantics follow `HostRuntime` and
/// `run_host_worker` in src-tauri/src/host/mod.rs: N workers share one bounded queue, each
/// worker serves its assigned model (the host's choice, never the client's), models are
/// preloaded while idle, and every `job_queued` gets exactly one terminal event.
public final class HostRuntime: Sendable {
    static let streamAborted = "Stream upload aborted"
    static let workerIdlePoll: Duration = .milliseconds(250)

    public enum RuntimeError: Error, Equatable, Sendable {
        case queueFull(String)
        case workerFailed(String)
    }

    public let configuration: HostConfiguration
    public let metrics: HostMetrics
    public let backend: any HostSpeechBackend
    public let serverVersion: String
    public let pairingLimiter: PairingLimiter
    let queue: JobQueue
    /// The live text of streams that asked for it (`GET /v1/transcriptions/live`).
    public let liveText: LiveRegistry
    /// How often a stream's unfinished tail is decoded again for its live text.
    let liveTiming: LiveDecodeTiming
    private let live: Mutex<HostLiveSettings>
    private let access: Mutex<HostCredentials>
    /// Where the credentials belong. `saved`: the token and password are the config file's,
    /// and changes are written back. Not saved (an app's host with sharing off): the token
    /// lives in memory only, pairing stays off, and a pairing password that `POST /v1/config`
    /// sets is saved for later without turning pairing on.
    private let credentialPolicy: Mutex<(saved: Bool, passwordFromEnvironment: Bool)>
    private let boundAddress: Mutex<String>
    private let name: Mutex<String>
    private let configURL: URL?
    private let nextJobID = Atomic<UInt64>(1)
    private let workerTasks = Mutex<[Task<Void, Never>]>([])
    private let sizes = Mutex<[String: Int64]>([:])
    /// Called (on an arbitrary thread) after the live settings change.
    private let onLiveChange = Mutex<(@Sendable (HostLiveSettings) -> Void)?>(nil)
    /// The cleanup tagger and its model id, once its model has loaded.
    private let loadedTagger = Mutex<(tagger: CleanupTagger, model: String)?>(nil)

    public var knownModels: Set<String> { Set(backend.catalog.map(\.id)) }

    public init(configuration: HostConfiguration, configURL: URL?, backend: any HostSpeechBackend, serverVersion: String,
                pairingLimiter: PairingLimiter = PairingLimiter(), credentialsSaved: Bool = true,
                liveText: LiveRegistry = LiveRegistry(), liveTiming: LiveDecodeTiming = LiveDecodeTiming()) {
        var config = configuration.normalized(knownModels: Set(backend.catalog.map(\.id)))
        if credentialsSaved && config.pairingEnabled && config.authToken == nil {
            // Pairing hands out the token, so a password needs one: make it and keep it.
            config.token = HostConfiguration.generateToken()
            if let configURL {
                var persisted = (try? HostConfigurationStore.load(configURL)) ?? config
                persisted.token = config.token
                // Unsaved, the token still works until the next start; clients then pair again.
                try? HostConfigurationStore.save(persisted, to: configURL)
            }
        }
        self.configuration = config
        self.configURL = configURL
        self.backend = backend
        self.serverVersion = serverVersion
        self.pairingLimiter = pairingLimiter
        access = Mutex(HostCredentials(token: config.authToken,
                                       pairingPassword: credentialsSaved && config.pairingEnabled ? config.pairingPassword : nil))
        credentialPolicy = Mutex((credentialsSaved, config.pairingPasswordFromEnvironment))
        boundAddress = Mutex(config.bindAddr)
        self.liveText = liveText
        self.liveTiming = liveTiming
        name = Mutex(config.displayName.isEmpty ? MachineName.current() : config.displayName)
        metrics = HostMetrics(workerCount: config.workerCount, queueCapacity: config.queueCapacity)
        queue = JobQueue(capacity: config.queueCapacity)
        live = Mutex(HostLiveSettings(maxActiveStreams: config.maxActiveStreams, maxRecordingSeconds: config.maxRecordingSeconds,
                                      useGpu: config.useGpu, workerModels: config.workerModels,
                                      voiceActivityDetection: config.voiceActivityDetection))
        refreshModelSizes()
    }

    public var liveSettings: HostLiveSettings { live.withLock { $0 } }

    /// The token and pairing password in force now (the router checks every request against them).
    public var credentials: HostCredentials { access.withLock { $0 } }
    public var authToken: String? { credentials.token }
    public var pairingEnabled: Bool { credentials.pairingEnabled }

    /// `/v1/stats` `pairingPasswordSource`: `env`, `saved`, or nil with pairing off.
    public var pairingPasswordSource: String? {
        guard pairingEnabled else { return nil }
        return credentialPolicy.withLock { $0.passwordFromEnvironment } ? "env" : "saved"
    }

    /// Whether the token and pairing password are the config file's (see `credentialPolicy`).
    public var credentialsSaved: Bool { credentialPolicy.withLock { $0.saved } }

    /// Replaces the token and pairing password, and says where they belong. An app's host
    /// does this when the person turns sharing on or off; the model stays loaded.
    public func replaceCredentials(_ next: HostCredentials, saved: Bool) {
        access.withLock { $0 = next }
        credentialPolicy.withLock { $0 = (saved, false) }
    }

    /// `host:port` as `/v1/stats` reports it.
    public var bindAddr: String { boundAddress.withLock { $0 } }

    /// The address that the host answers on now (an app's host moves when sharing changes, and
    /// a port of 0 becomes the one that the system chose).
    public func setBindAddr(host: String, port: UInt16) {
        let text = host.contains(":") ? "[\(host)]:\(port)" : "\(host):\(port)"
        boundAddress.withLock { $0 = text }
    }

    /// The name `/v1/hello` and `/v1/pair` report.
    public var displayName: String { name.withLock { $0 } }

    /// The cleanup tagger for the pipeline, or nil while the rules make the deletions.
    public var cleanupTagger: CleanupTagger? { loadedTagger.withLock { $0?.tagger } }

    /// The loaded tagger's model id for `/v1/stats` and `/v1/hello`, never its path.
    public var cleanupTaggerModel: String? { loadedTagger.withLock { $0?.model } }

    /// Loads the cleanup tagger that the environment or the config file names, or the one in
    /// the default folder, in the background, so that the host starts at once. Dictations
    /// before it is ready use the rules.
    public func loadCleanupTagger(environment: [String: String] = ProcessInfo.processInfo.environment) {
        let source = CleanupTaggerLoader.source(environment: environment, saved: configuration.cleanupTagger,
                                                configURL: configURL)
        Task.detached(priority: .utility) { [weak self] in
            guard let tagger = CleanupTaggerLoader.load(source) else { return }
            let model = tagger.modelId()
            self?.loadedTagger.withLock { $0 = (tagger, model) }
        }
    }

    /// Renames the host (app only); empty goes back to this Mac's name.
    public func setDisplayName(_ next: String) {
        let clean = HostConfiguration.cleanName(next)
        name.withLock { $0 = clean ?? MachineName.current() }
    }

    /// Whether new jobs find speech with the voice activity model (`voiceActivityDetection`). A job already
    /// running keeps the choice it started with.
    public var voiceActivityEnabled: Bool { liveSettings.voiceActivityDetection }

    public func setVoiceActivityEnabled(_ on: Bool) { live.withLock { $0.voiceActivityDetection = on } }

    /// A voice activity pass for one job, or nil when it is turned off or the model isn't ready,
    /// in which case the job is decoded whole and cut by loudness, as before.
    private func voiceActivityAnalyzer(job: UInt64) -> VoiceActivityAnalyzer? {
        guard voiceActivityEnabled, let model = backend.voiceActivity else { return nil }
        let analyzer = VoiceActivityAnalyzer(model: model)
        if let failure = analyzer.failure {
            voiceActivityLog.error("Job \(job): voice activity detection is off for this job; \(failure, privacy: .public)")
            return nil
        }
        return analyzer
    }

    public func setLiveChangeHandler(_ handler: (@Sendable (HostLiveSettings) -> Void)?) {
        onLiveChange.withLock { $0 = handler }
    }

    // MARK: Lifecycle

    public func startWorkers() {
        let tasks = (0..<configuration.workerCount).map { index in
            Task.detached(priority: .userInitiated) { [weak self] in
                guard let self else { return }
                await self.runWorker(index)
            }
        }
        workerTasks.withLock { $0 = tasks }
    }

    /// Stops the workers. Waiting jobs fail; running jobs finish or are cancelled.
    public func stop() async {
        for job in queue.close() {
            metrics.dropQueuedJob(job.id, error: "Transcription host is shutting down", rejectClient: false)
            job.result.fulfil(.failure(.workerFailed("Transcription host is shutting down")))
            if case .stream(let feed) = job.audio { feed.finish() }
        }
        let tasks = workerTasks.withLock { t in defer { t.removeAll() }; return t }
        tasks.forEach { $0.cancel() }
        for t in tasks { await t.value }
        for i in 0..<configuration.workerCount { await backend.release(worker: i) }
        metrics.events.closeAll()
        liveText.closeAll()
    }

    // MARK: Stats

    func modelInfos() -> [HostMetrics.ModelInfo] {
        let sizes = sizes.withLock { $0 }
        return backend.catalog.map { d in
            let installed = backend.isInstalled(d.id)
            return HostMetrics.ModelInfo(descriptor: d, installed: installed, installedBytes: installed ? sizes[d.id] : nil)
        }
    }

    public func refreshModelSizes() {
        var next: [String: Int64] = [:]
        for d in backend.catalog where backend.isInstalled(d.id) {
            next[d.id] = backend.installedBytes(d.id)
        }
        sizes.withLock { $0 = next }
    }

    public func statsJSON() -> HostJSON {
        let live = liveSettings
        let pairing = pairingEnabled
        let source = pairingPasswordSource
        let bindAddr = bindAddr
        let models = modelInfos()
        let tagger = cleanupTaggerModel
        return metrics.locked { s in
            HostMetrics.snapshot(s, bindAddr: bindAddr, serverVersion: serverVersion, live: live, models: models,
                                 pairingEnabled: pairing, pairingSource: source, cleanupTagger: tagger)
        }
    }

    /// Subscribes to `/v1/events` and takes the snapshot atomically (both under the metrics lock).
    public func subscribe() throws(EventHub.SubscribeError) -> (EventSubscription, HostJSON) {
        let live = liveSettings
        let pairing = pairingEnabled
        let source = pairingPasswordSource
        let bindAddr = bindAddr
        let models = modelInfos()
        let tagger = cleanupTaggerModel
        let result = metrics.locked { s -> Result<(EventSubscription, HostJSON), EventHub.SubscribeError> in
            do {
                let sub = try metrics.events.subscribe()
                return .success((sub, HostMetrics.snapshot(s, bindAddr: bindAddr, serverVersion: serverVersion, live: live, models: models,
                                 pairingEnabled: pairing, pairingSource: source, cleanupTagger: tagger)))
            } catch let error as EventHub.SubscribeError {
                return .failure(error)
            } catch {
                return .failure(.tooMany)
            }
        }
        return try result.get()
    }

    /// The in-process equivalent of `/v1/events` for the app's own UI: a snapshot and the frames
    /// that follow it, with no subscriber limit.
    public func observe() -> (snapshot: HostJSON, frames: AsyncStream<String>) {
        let live = liveSettings
        let pairing = pairingEnabled
        let source = pairingPasswordSource
        let bindAddr = bindAddr
        let models = modelInfos()
        let tagger = cleanupTaggerModel
        return metrics.locked { s in
            let frames = metrics.events.observe()
            return (HostMetrics.snapshot(s, bindAddr: bindAddr, serverVersion: serverVersion, live: live, models: models,
                                 pairingEnabled: pairing, pairingSource: source, cleanupTagger: tagger), frames)
        }
    }

    // MARK: Configuration

    /// Validates and applies a live update, then persists it (Rust `handle_config_update`).
    /// A pairing password on a host without a token also generates and saves the token, which
    /// every request then needs.
    public func applyConfigUpdate(_ update: HostConfigUpdate) throws(ConfigUpdateError) -> HostLiveSettings {
        let known = knownModels
        let policy = credentialPolicy.withLock { $0 }
        if update.pairingPassword != nil && policy.passwordFromEnvironment {
            throw .conflict("pairingPassword is set by FAIRSPOKEN_HOST_PAIRING_PASSWORD; change or unset that variable instead")
        }
        // Checked before anything applies, like every other field.
        if let password = update.pairingPassword, let problem = HostConfiguration.pairingPasswordProblem(password) {
            throw .invalid(problem)
        }
        let next: HostLiveSettings
        do {
            next = try live.withLock { current throws(HostConfigUpdate.ParseError) -> HostLiveSettings in
                let n = try current.applying(update, knownModels: known)
                current = n
                return n
            }
        } catch {
            throw .invalid(error.message)
        }
        var generatedToken: String?
        if let password = update.pairingPassword, policy.saved {
            access.withLock { a in
                a.pairingPassword = password.isEmpty ? nil : password
                if a.pairingPassword != nil && a.token == nil {
                    a.token = HostConfiguration.generateToken()
                    generatedToken = a.token
                }
            }
        }
        queue.wakeIdleWorkers()
        onLiveChange.withLock { $0 }?(next)
        if let configURL {
            var persisted = (try? HostConfigurationStore.load(configURL)) ?? {
                // An in-memory token never reaches the file.
                var fresh = configuration
                if !policy.saved { fresh.token = "" }
                return fresh
            }()
            persisted.maxActiveStreams = next.maxActiveStreams
            persisted.maxRecordingSeconds = next.maxRecordingSeconds
            persisted.useGpu = next.useGpu
            persisted.workerModels = next.workerModels
            persisted.voiceActivityDetection = next.voiceActivityDetection
            if let password = update.pairingPassword { persisted.pairingPassword = password }
            if let generatedToken { persisted.token = generatedToken }
            do { try HostConfigurationStore.save(persisted, to: configURL) } catch {
                throw .notSaved("Config applied for this session only — saving it failed: \(error.localizedDescription)")
            }
        }
        return next
    }

    public enum ConfigUpdateError: Error, Equatable {
        case invalid(String)
        /// The update conflicts with the environment, which would win again at the next start.
        case conflict(String)
        case notSaved(String)
    }

    // MARK: Pairing

    public enum PairResult: Equatable, Sendable {
        /// The password matched (or the host has no token: `token` is nil).
        case paired(token: String?)
        case wrongPassword
        case disabled
        case limited(retryAfterSeconds: Int)
    }

    /// `POST /v1/pair` without the HTTP: rate limit, constant-time compare, `pairing` event.
    public func pair(password: String, clientName: String?, client: String?) -> PairResult {
        let current = credentials
        let result: PairResult
        let outcome: PairingAttempt.Outcome
        if current.token == nil {
            (result, outcome) = (.paired(token: nil), .open)
        } else if !current.pairingEnabled {
            (result, outcome) = (.disabled, .disabled)
        } else {
            switch pairingLimiter.attempt(address: client ?? HostRouter.unknownClient, { current.passwordMatches(password) }) {
            case .matched: (result, outcome) = (.paired(token: current.token), .paired)
            case .mismatched: (result, outcome) = (.wrongPassword, .wrongPassword)
            case .limited(let seconds): (result, outcome) = (.limited(retryAfterSeconds: seconds), .limited)
            }
        }
        metrics.recordPairing(client: client, clientName: clientName, outcome: outcome)
        return result
    }

    /// Recent pairing attempts, newest first (app only; not part of the protocol).
    public func pairingAttempts() -> [PairingAttempt] { metrics.locked { $0.pairings } }

    // MARK: Models

    public enum DownloadStartError: Error, Equatable {
        case unsupported(String)
        case inProgress
    }

    /// Starts a model download in the background (Rust `handle_model_download`).
    public func startDownload(_ model: String) throws(DownloadStartError) {
        guard knownModels.contains(model) else { throw .unsupported("Unsupported model: \(model)") }
        guard metrics.beginModelDownload(model) else { throw .inProgress }
        Task.detached { [self] in
            do {
                try await backend.download(model) { [metrics] stage, pct in
                    metrics.setModelDownload(ModelDownloadState(model: model, stage: stage.rawValue, percentage: min(100, max(0, pct)), error: nil))
                }
                refreshModelSizes()
                metrics.setModelDownload(ModelDownloadState(model: model, stage: ModelDownloadStage.ready.rawValue, percentage: 100, error: nil))
            } catch {
                metrics.setModelDownload(ModelDownloadState(model: model, stage: ModelDownloadStage.error.rawValue, percentage: 0,
                                                            error: error.localizedDescription))
            }
            queue.wakeIdleWorkers()
        }
    }

    /// Removes an installed model (app only; not part of the protocol).
    public func deleteModel(_ model: String) throws {
        try backend.delete(model)
        refreshModelSizes()
        queue.wakeIdleWorkers()
    }

    // MARK: Requests

    func validateDuration(_ seconds: Double) -> String? {
        let max = liveSettings.maxRecordingSeconds
        return seconds > Double(max) ? "Recording exceeds host maximum of \(max) seconds" : nil
    }

    /// Queues a job (publishing `job_queued`); a full queue publishes `job_failed` with no worker.
    func enqueue(_ audio: JobAudio, speech: SpeechHints, source: String, client: String?, audioSeconds: Double) -> Result<JobResult, RuntimeError> {
        let id = nextJobID.add(1, ordering: .relaxed).oldValue
        let result = JobResult()
        let job = TranscriptionJob(id: id, audio: audio, speech: speech, source: source, client: client, acceptedAt: .now, result: result)
        metrics.enqueueJob(QueuedJobInfo(id: id, model: liveSettings.modelSummary, source: source, client: client,
                                         audioSeconds: audioSeconds, enqueuedAt: .now))
        switch queue.tryEnqueue(job) {
        case .accepted:
            return .success(result)
        case .full:
            let message = "Transcription queue is full"
            metrics.dropQueuedJob(id, error: message, rejectClient: true)
            return .failure(.queueFull(message))
        case .closed:
            let message = "Transcription worker queue is unavailable"
            metrics.dropQueuedJob(id, error: message, rejectClient: false)
            return .failure(.workerFailed(message))
        }
    }

    // MARK: Workers

    private struct Target: Equatable {
        var model: String
        var accelerated: Bool
    }

    private func runWorker(_ index: Int) async {
        var loaded: Target?
        var lastFailed: (Target, Date?)?
        while !Task.isCancelled {
            let settings = liveSettings
            let model = index < settings.workerModels.count ? settings.workerModels[index] : HostConfiguration.defaultModel
            let target = Target(model: model, accelerated: settings.useGpu)
            if loaded != target {
                if !backend.isInstalled(model) {
                    if loaded != nil {
                        // Serving the previous model would be a silent fallback: hold nothing.
                        await backend.release(worker: index)
                        loaded = nil
                    }
                    lastFailed = nil
                    metrics.workerModelUnavailable(index, model: model, message: "Model \(model) is not installed on this host")
                } else {
                    let stamp = backend.installStamp(model)
                    if !(lastFailed.map { $0.0 == target && $0.1 == stamp } ?? false) {
                        metrics.workerPreloading(index, model: model)
                        do {
                            try await backend.prepare(worker: index, model: model, accelerated: target.accelerated)
                            loaded = target
                            lastFailed = nil
                            metrics.workerPreloadReady(index, model: model)
                        } catch {
                            if Task.isCancelled { return }
                            lastFailed = (target, stamp)
                            metrics.workerModelUnavailable(index, model: model, message: error.localizedDescription)
                        }
                    }
                }
            }

            guard let job = await queue.next(timeout: Self.workerIdlePoll) else { continue }
            await run(job, worker: index, target: target, loaded: &loaded)
        }
    }

    private struct StreamAborted: Error {}

    private func run(_ job: TranscriptionJob, worker index: Int, target: Target, loaded: inout Target?) async {
        let queueWait = ContinuousClock.now - job.acceptedAt
        let model = target.model
        let needsLoad = loaded != target
        var duration: Double
        if case .recording(let r) = job.audio { duration = r.durationSeconds } else { duration = 0 }
        metrics.startJob(worker: index, queueWait: queueWait, needsLoad: needsLoad,
                         job: RunningJobInfo(id: job.id, model: model, source: job.source, client: job.client, audioSeconds: duration,
                                             startedAt: .now))
        let jobStarted = ContinuousClock.now
        var started = jobStarted
        let result: Result<String, Error>
        do {
            if needsLoad {
                try await backend.prepare(worker: index, model: model, accelerated: target.accelerated)
                loaded = target
            }
            metrics.workerModelReady(index, model: model)
            switch job.audio {
            case .recording(let recording):
                let samples = Resampler.to16k(recording.samples[...], sampleRate: recording.sampleRate)
                let analyzer = voiceActivityAnalyzer(job: job.id)
                analyzer?.append(samples)
                logFailure(analyzer, job: job.id)
                result = .success(try await decodeFinal(samples, at: 0, activity: analyzer?.result, job: job.id, worker: index, speech: job.speech) ?? "")
            case .stream(let feed):
                let streamed = try await transcribeStream(feed, job: job.id, worker: index, speech: job.speech)
                duration = streamed.duration
                // Report the wait after the client stopped sending, not the time spent listening.
                started = streamed.uploadFinishedAt
                result = .success(streamed.text)
            }
        } catch {
            result = .failure(error)
        }
        let rawReadyAt = ContinuousClock.now
        let processing = rawReadyAt - started

        switch result {
        case .failure(let error) where error is StreamAborted:
            metrics.abandonJob(worker: index)
            job.result.fulfil(.failure(.workerFailed(Self.streamAborted)))
        case .success(let text):
            metrics.completeJob(worker: index, durationSeconds: duration, backend: backend.backendName(for: model), model: model, source: job.source,
                                client: job.client, queueWait: queueWait, processing: processing)
            job.result.fulfil(.success(TranscriptionOutcome(rawText: text, backend: backend.backendName(for: model), model: model, durationSeconds: duration,
                                                            queueWait: queueWait, startedAt: jobStarted, rawReadyAt: rawReadyAt)))
        case .failure(let error):
            let message = error.localizedDescription
            if needsLoad && loaded != target {
                // The load itself failed; the idle loop re-reports the worker's model state.
                loaded = nil
            }
            metrics.failJob(worker: index, client: job.client, error: message)
            job.result.fulfil(.failure(.workerFailed(message)))
        }
    }

    /// Every decode goes through here, so none is too short for the engine (`DecodePadding`).
    private func decode(_ samples16k: [Float], worker: Int, speech: SpeechHints) async throws -> String {
        try await backend.transcribe(worker: worker, samples16k: DecodePadding.padded(samples16k), hints: speech)
    }

    private struct StreamedTranscript {
        var text: String
        var duration: Double
        var uploadFinishedAt: ContinuousClock.Instant
    }

    /// Decodes `samples16k`, all of it or the range given, and drops text that noise decoded to
    /// (`PhantomChunk`): nil when there is nothing to keep.
    private func decodeKept(_ samples16k: ArraySlice<Float>, worker: Int, speech: SpeechHints) async throws -> String? {
        guard !samples16k.isEmpty else { return nil }
        let text = try await decode(Array(samples16k), worker: worker, speech: speech)
        return PhantomChunk.isPhantom(text, audio: samples16k) ? nil : text
    }

    /// The part of a job's audio to decode, given the voice activity so far
    /// (`VoiceActivity.decision`). `start` is where `samples16k` begins in the job, at 16 kHz.
    /// Without voice activity, all of it.
    private func decision(_ samples16k: [Float], at start: Int, activity: VoiceActivity?) -> VoiceActivity.PartDecision {
        guard let activity else { return .decode(start..<(start + samples16k.count)) }
        return activity.decision(for: start..<(start + samples16k.count), samples: samples16k[...])
    }

    private func slice(_ samples16k: [Float], at start: Int, _ range: Range<Int>) -> ArraySlice<Float> {
        let lower = max(0, range.lowerBound - start)
        let upper = min(samples16k.count, range.upperBound - start)
        return lower < upper ? samples16k[lower..<upper] : []
    }

    /// Decodes a part whose voice activity is complete (a WAV upload, or the end of a stream). A
    /// part still undecided then means the model heard no speech anywhere in the job while the
    /// energy thresholds hear sound: it is decoded whole, since losing a whisper is worse than
    /// decoding some noise, and the disagreement is logged.
    private func decodeFinal(_ samples16k: [Float], at start: Int, activity: VoiceActivity?, job: UInt64, worker: Int, speech: SpeechHints) async throws -> String? {
        switch decision(samples16k, at: start, activity: activity) {
        case .decode(let range):
            return try await decodeKept(slice(samples16k, at: start, range), worker: worker, speech: speech)
        case .skip:
            return nil
        case .undecided:
            logUndecided(samples16k.count, job: job)
            return try await decodeKept(samples16k[...], worker: worker, speech: speech)
        }
    }

    private func logUndecided(_ count: Int, job: UInt64) {
        voiceActivityLog.notice("Job \(job): the model heard no speech in the job, but the energy thresholds hear sound in \(Double(count) / 16_000, format: .fixed(precision: 1)) s of it, so that is decoded anyway")
    }

    private func logFailure(_ analyzer: VoiceActivityAnalyzer?, job: UInt64) {
        guard let failure = analyzer?.failure else { return }
        voiceActivityLog.error("Job \(job): voice activity detection stopped, so this job is decoded whole; \(failure, privacy: .public)")
    }

    /// Decodes a live stream in segments while the client speaks (see `StreamSegmenter`),
    /// leaving only the tail for after the upload ends. When the client asked for live text,
    /// the tail that is not yet a segment is also decoded again about every 0.45 s, as
    /// `LiveDecodeTiming` paces it, and each change is published as a `partial`: `committed` is
    /// the text of the finished segments and `tentative` the text of the tail. With voice activity, segments are cut
    /// at pauses and trimmed to their speech, and once the model has heard speech a segment
    /// without any is skipped. A segment with sound in it from before the model has heard any
    /// speech waits until the end: it is dropped if the model hears speech later in the stream,
    /// and decoded if it never does.
    private func transcribeStream(_ feed: StreamFeed, job: UInt64, worker: Int, speech requested: SpeechHints) async throws -> StreamedTranscript {
        let segmenter = StreamSegmenter()
        var speech = requested
        var live: LiveStream?
        // The live text's pace: when the tail may be decoded again, how far it was decoded, and
        // whether that decode ended in silence (more silence then cannot change the text).
        let timing = liveTiming
        var nextLiveDecode = ContinuousClock.now
        var liveDecodedUpTo = 0
        var liveEndedQuiet = false
        var tentative = ""
        let analyzer = voiceActivityAnalyzer(job: job)
        var pending: [Int16] = []
        // Samples (at the stream's rate) already cut off into segments: where `pending` starts.
        var consumed = 0
        var rate = 16_000
        var total = 0
        var texts: [String] = []
        // Segments that wait for the end of the stream (`PartDecision.undecided`), with the place
        // in `texts` where their text belongs.
        var undecided: [(samples: [Float], place: Int)] = []
        func keep(_ text: String?) {
            let clean = (text ?? "").trimmingCharacters(in: .whitespaces)
            if !clean.isEmpty { texts.append(clean) }
        }
        func position16k(_ position: Int) -> Int { Int(Double(position) * Double(VoiceActivity.sampleRate) / Double(max(1, rate))) }
        /// Whether the stream's samples from `start` to `end` (at its rate) hold nothing that a
        /// decode could turn into new words.
        func quiet(_ start: Int, _ end: Int, activity: VoiceActivity?) -> Bool {
            if let activity { return !activity.hasSpeech(in: position16k(start)..<position16k(end)) }
            let lower = max(0, start - consumed)
            let upper = max(lower, min(pending.count, end - consumed))
            return LiveTranscript.isQuiet(pending[lower..<upper].map { Float($0) / 32_768 }[...])
        }
        /// Decodes the tail again and publishes the live text, when the pace allows it or a
        /// segment was just cut off (its text moved from tentative to committed).
        func updateLive(afterCut: Bool) async {
            guard let live, !Task.isCancelled else { return }
            let r = Double(max(1, rate))
            let total = consumed + pending.count
            let minimum = Int(timing.minimumSeconds * r)
            let activity = analyzer?.result
            let newAudioQuiet = quiet(max(liveDecodedUpTo, consumed), total, activity: activity)
            if !afterCut {
                guard ContinuousClock.now >= nextLiveDecode, total - liveDecodedUpTo >= Int(timing.minimumNewSeconds * r),
                      pending.count >= minimum else { return }
                if newAudioQuiet && liveEndedQuiet {
                    nextLiveDecode = .now + timing.interval
                    return
                }
            }
            let started = ContinuousClock.now
            if pending.count >= minimum {
                do {
                    let tail = Resampler.to16k(pending[...], sampleRate: rate)
                    tentative = try await decodeKept(tail[...], worker: worker, speech: speech) ?? ""
                } catch {
                    // Live text is a preview: a failed decode keeps what is shown.
                    if afterCut { tentative = "" }
                }
            } else {
                tentative = ""
            }
            liveDecodedUpTo = total
            liveEndedQuiet = quiet(max(consumed, total - Int(timing.quietEndSeconds * r)), total, activity: activity)
            nextLiveDecode = .now + timing.pause(after: ContinuousClock.now - started)
            live.publish(committed: LiveTranscript.join(texts), tentative: LiveTranscript.join([tentative]))
        }
        for await input in feed.stream {
            switch input {
            case .abort:
                throw StreamAborted()
            case .options(let requested, let stream):
                speech = requested
                live = stream
            case .frame(let samples, let sampleRate):
                rate = sampleRate
                total += samples.count
                pending += samples
                if let analyzer, analyzer.failure == nil {
                    analyzer.append(Resampler.to16k(samples[...], sampleRate: rate))
                    logFailure(analyzer, job: job)
                }
                let activity = analyzer?.result
                var didCut = false
                if let cut = segmenter.cutPoint(pending[...], sampleRate: rate, activity: activity, offset: consumed) {
                    didCut = true
                    let segment = Resampler.to16k(pending[..<cut], sampleRate: rate)
                    let start = position16k(consumed)
                    pending.removeFirst(cut)
                    consumed += cut
                    switch decision(segment, at: start, activity: activity) {
                    case .decode(let range): keep(try await decodeKept(slice(segment, at: start, range), worker: worker, speech: speech))
                    case .skip: break
                    case .undecided: undecided.append((segment, texts.count))
                    }
                }
                await updateLive(afterCut: didCut)
            }
        }
        if Task.isCancelled { throw StreamAborted() }
        let finishedAt = feed.endedAt ?? ContinuousClock.now
        let activity = analyzer?.result
        if activity?.hasSpeech != true {
            // The model heard no speech in the whole stream (or stopped working part-way): the
            // energy thresholds decide, so nothing with sound in it is lost.
            // Later segments may have been decoded already if the model failed, so each text goes
            // back to where its segment was.
            var inserted = 0
            for part in undecided {
                logUndecided(part.samples.count, job: job)
                let text = (try await decodeKept(part.samples[...], worker: worker, speech: speech) ?? "").trimmingCharacters(in: .whitespaces)
                if !text.isEmpty {
                    texts.insert(text, at: part.place + inserted)
                    inserted += 1
                }
            }
        }
        if !pending.isEmpty {
            keep(try await decodeFinal(Resampler.to16k(pending[...], sampleRate: rate), at: position16k(consumed),
                                       activity: activity, job: job, worker: worker, speech: speech))
        }
        return StreamedTranscript(text: texts.joined(separator: " "), duration: Double(total) / Double(max(1, rate)), uploadFinishedAt: finishedAt)
    }
}
