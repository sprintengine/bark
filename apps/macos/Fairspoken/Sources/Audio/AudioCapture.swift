import AVFoundation
import CoreAudio
import Foundation
import FairspokenCore
import OSLog

/// `AVAudioEngine` input tap → 16 kHz mono Float32 (what Parakeet takes; Int16 only at
/// the host boundary). The engine runs only while recording, so the orange mic
/// indicator is never on between dictations (plan §2.3).
///
/// Everything here is `nonisolated`: the tap block runs on a real-time audio thread and
/// must never hop to (or assert) the main actor.
nonisolated final class AudioCapture: @unchecked Sendable {
    enum CaptureError: LocalizedError {
        case noInput
        case converter
        var errorDescription: String? {
            switch self {
            case .noInput: "No microphone is available."
            case .converter: "This microphone's audio format is not supported."
            }
        }
    }

    static let sampleRate: Double = 16_000
    let meter = LevelMeter()

    private let engine = AVAudioEngine()
    private let lock = NSLock()
    private var samples: [Float] = []
    private var maxSamples = Int(sampleRate) * 600
    private var sink: (@Sendable ([Float]) -> Void)?
    private var converter: AVAudioConverter?
    private var running = false
    /// Who started the capture last (a dictation or the setup guide's test).
    private var ownership = CaptureOwnership()
    /// Watches the engine while it runs (`onConfigurationChange`).
    private var configurationObserver: NSObjectProtocol?
    /// Called (on any thread) when the input changed under a running capture (a microphone
    /// unplugged, the default device switched, its format changed): `AVAudioEngine` has
    /// stopped itself, so nothing more is being captured.
    var onConfigurationChange: (@Sendable () -> Void)?
    private let target = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: AudioCapture.sampleRate, channels: 1, interleaved: false)!
    private static let log = Logger(subsystem: AppInfo.bundleID, category: "audio")

    var isRunning: Bool { lock.withLock { running } }

    /// The recording comes from a file rather than the microphone (`--dictate-file`), so no
    /// microphone permission is needed.
    var feedsFromFile: Bool {
        #if DEBUG
        lock.withLock { feedSamples != nil }
        #else
        false
        #endif
    }

    #if DEBUG
    /// `--dictate-file`: 16 kHz samples that the next recordings play in real time instead of
    /// the microphone.
    var debugFeed: [Float]? {
        get { lock.withLock { feedSamples } }
        set { lock.withLock { feedSamples = newValue } }
    }
    private var feedSamples: [Float]?
    private var feedTask: Task<Void, Never>?
    /// Called once the file has played to its end.
    var onFeedEnded: (@Sendable () -> Void)?

    private func startFeed(_ feed: [Float]) {
        let chunk = Int(Self.sampleRate / 10)
        let task = Task.detached(priority: .userInitiated) { [weak self] in
            var i = 0
            let start = ContinuousClock.now
            while i < feed.count, !Task.isCancelled {
                let end = min(i + chunk, feed.count)
                feed[i..<end].withUnsafeBufferPointer { self?.receive($0) }
                i = end
                // In real time: each 100 ms chunk is due 100 ms after the one before.
                try? await Task.sleep(until: start + .milliseconds(i * 1000 / Int(Self.sampleRate)), clock: .continuous)
            }
            if !Task.isCancelled { self?.onFeedEnded?() }
        }
        lock.withLock { feedTask = task }
    }
    #endif

    /// Starts capture. `sink` receives each converted 16 kHz chunk (remote streaming). Returns
    /// the caller's ownership token: a later start takes the capture over (`stop(owner:)`).
    @discardableResult
    func start(deviceName: String, maxSeconds: Int, sink: (@Sendable ([Float]) -> Void)?) throws -> Int {
        let token = lock.withLock { ownership.begin() }
        lock.withLock {
            samples.removeAll(keepingCapacity: true)
            samples.reserveCapacity(Int(Self.sampleRate) * 30)
            maxSamples = Int(Self.sampleRate) * max(10, maxSeconds)
            self.sink = sink
        }
        meter.reset()
        #if DEBUG
        if let feed = lock.withLock({ feedSamples }) {
            startFeed(feed)
            lock.withLock { running = true }
            return token
        }
        #endif
        let input = engine.inputNode
        input.removeTap(onBus: 0)
        if engine.isRunning { engine.stop() }
        Self.selectDevice(named: deviceName, on: input)

        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { throw CaptureError.noInput }
        guard let conv = AVAudioConverter(from: format, to: target) else { throw CaptureError.converter }
        conv.downmix = true
        conv.sampleRateConverterQuality = AVAudioQuality.high.rawValue
        converter = conv

        input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
            self?.process(buffer)
        }
        engine.prepare()
        try engine.start()
        lock.withLock { running = true }
        observeConfiguration()
        return token
    }

    /// Stops the capture only if `token` still owns it, so a test that a dictation took over
    /// never stops the dictation's recording.
    func stop(owner token: Int) {
        guard lock.withLock({ ownership.owns(token) }) else { return }
        stop()
    }

    /// Stops and returns everything captured (16 kHz mono).
    @discardableResult
    func stop() -> [Float] {
        #if DEBUG
        if let feedTask = lock.withLock({ self.feedTask }) {
            feedTask.cancel()
            return lock.withLock {
                self.feedTask = nil
                running = false
                sink = nil
                let out = samples
                samples.removeAll()
                return out
            }
        }
        #endif
        if let configurationObserver {
            NotificationCenter.default.removeObserver(configurationObserver)
            self.configurationObserver = nil
        }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        // Flush the converter's internal resampler state into the tail.
        return lock.withLock {
            running = false
            sink = nil
            let out = samples
            samples.removeAll()
            return out
        }
    }

    private func observeConfiguration() {
        if let configurationObserver { NotificationCenter.default.removeObserver(configurationObserver) }
        configurationObserver = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil) { [weak self] _ in
            guard let self, self.isRunning else { return }
            Self.log.notice("The audio input changed during a recording; the engine stopped")
            self.onConfigurationChange?()
        }
    }

    private func process(_ buffer: AVAudioPCMBuffer) {
        guard let converter else { return }
        let ratio = target.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio + 64)
        guard let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return }
        let feed = InputFeed(buffer)
        var error: NSError?
        let status = converter.convert(to: out, error: &error) { _, inputStatus in
            guard let next = feed.take() else {
                inputStatus.pointee = .noDataNow
                return nil
            }
            inputStatus.pointee = .haveData
            return next
        }
        guard status != .error, out.frameLength > 0, let channel = out.floatChannelData?[0] else { return }
        receive(UnsafeBufferPointer(start: channel, count: Int(out.frameLength)))
    }

    /// One converted 16 kHz chunk: to the meter, the recording and the sink.
    private func receive(_ converted: UnsafeBufferPointer<Float>) {
        meter.process(converted, sampleRate: target.sampleRate)
        let chunk = Array(converted)
        let deliver: (@Sendable ([Float]) -> Void)? = lock.withLock {
            guard running else { return nil }
            let room = maxSamples - samples.count
            if room > 0 { samples.append(contentsOf: chunk.prefix(room)) }
            return sink
        }
        deliver?(chunk)
    }

    /// Hands the tap buffer to the converter exactly once. The converter calls its input
    /// block synchronously on this thread, so the unchecked Sendable is sound.
    private final class InputFeed: @unchecked Sendable {
        private var buffer: AVAudioPCMBuffer?
        init(_ buffer: AVAudioPCMBuffer) { self.buffer = buffer }
        func take() -> AVAudioPCMBuffer? {
            defer { buffer = nil }
            return buffer
        }
    }

    // MARK: Devices

    struct InputDevice: Identifiable, Hashable, Sendable {
        var id: AudioDeviceID
        var name: String
        var uid: String
    }

    /// Input-capable Core Audio devices. Selection is stored by *name* in `audioDevice`
    /// (the Rust app's convention; empty = system default).
    static func inputDevices() -> [InputDevice] {
        var address = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDevices,
                                                 mScope: kAudioObjectPropertyScopeGlobal,
                                                 mElement: kAudioObjectPropertyElementMain)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size) == noErr else { return [] }
        var ids = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &ids) == noErr else { return [] }
        return ids.compactMap { id in
            var streams = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyStreams,
                                                     mScope: kAudioDevicePropertyScopeInput,
                                                     mElement: kAudioObjectPropertyElementMain)
            var streamSize: UInt32 = 0
            guard AudioObjectGetPropertyDataSize(id, &streams, 0, nil, &streamSize) == noErr, streamSize > 0 else { return nil }
            guard let name = stringProperty(id, kAudioObjectPropertyName), let uid = stringProperty(id, kAudioDevicePropertyDeviceUID) else { return nil }
            return InputDevice(id: id, name: name, uid: uid)
        }
    }

    static func defaultInputName() -> String? {
        var address = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultInputDevice,
                                                 mScope: kAudioObjectPropertyScopeGlobal,
                                                 mElement: kAudioObjectPropertyElementMain)
        var id = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &id) == noErr else { return nil }
        return stringProperty(id, kAudioObjectPropertyName)
    }

    private static func stringProperty(_ id: AudioObjectID, _ selector: AudioObjectPropertySelector) -> String? {
        var address = AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
                                                 mElement: kAudioObjectPropertyElementMain)
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(id, &address, 0, nil, &size, &value) == noErr, let value else { return nil }
        return value.takeRetainedValue() as String
    }

    private static func selectDevice(named name: String, on input: AVAudioInputNode) {
        let wanted = name.isEmpty ? nil : inputDevices().first { $0.name == name }
        let target: AudioDeviceID
        if let wanted {
            target = wanted.id
        } else {
            var address = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultInputDevice,
                                                     mScope: kAudioObjectPropertyScopeGlobal,
                                                     mElement: kAudioObjectPropertyElementMain)
            var id = AudioDeviceID(0)
            var size = UInt32(MemoryLayout<AudioDeviceID>.size)
            guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &id) == noErr else { return }
            target = id
        }
        guard let unit = input.audioUnit else { return }
        var device = target
        let status = AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0,
                                          &device, UInt32(MemoryLayout<AudioDeviceID>.size))
        if status != noErr { log.error("Selecting input device failed: \(status)") }
    }
}
