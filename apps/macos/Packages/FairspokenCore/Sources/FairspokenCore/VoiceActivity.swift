import Foundation
import OSLog
import Synchronization

/// Logs when voice activity detection is unavailable or fails, and a recording falls back to
/// the energy rules.
public let voiceActivityLog = Logger(subsystem: "ie.fairspoken.speech", category: "voice-activity")

// MARK: The model seam

/// A voice activity model: the chance that each 32 ms frame of 16 kHz audio holds speech.
/// Bark uses Silero VAD through Core ML (`SileroVAD` in FairspokenSpeech). This seam keeps the
/// decisions below testable without it.
public protocol VoiceActivityModel: Sendable {
    /// A fresh pass for one recording. Throws when the model can't run.
    func makeStream() throws -> any VoiceActivityStream
}

/// One recording's pass through a voice activity model. It carries the model's recurrent state
/// from one frame to the next, so frames must arrive in order, and one stream must never be
/// shared between recordings.
public protocol VoiceActivityStream: AnyObject {
    /// The probability, from 0 to 1, that `frame` holds speech. `frame` is exactly
    /// `VoiceActivity.frameSamples` samples of 16 kHz mono audio.
    func probability(of frame: ArraySlice<Float>) throws -> Float
}

public enum VoiceActivityError: LocalizedError, Sendable {
    /// The model returned something that isn't a probability (NaN, infinity, or out of range).
    case invalidProbability(Float)

    public var errorDescription: String? {
        switch self {
        case .invalidProbability(let p): "The voice activity model returned \(p), which isn't a probability"
        }
    }
}

// MARK: Hysteresis

/// When a run of frames counts as speech, and when speech counts as over.
///
/// Two thresholds and two run lengths keep a wavering probability from flipping the state on
/// every frame. The values are Silero's own recommended thresholds, with run lengths chosen for
/// dictation.
public struct SpeechHysteresis: Sendable, Equatable {
    /// A frame at or above this counts toward speech starting, and it cancels a pending end.
    /// 0.5 is Silero's default threshold.
    public var startThreshold: Float = 0.5
    /// A frame below this counts toward speech ending. Silero recommends 0.15 below the start
    /// threshold. A frame between the two thresholds changes nothing, which is what stops a
    /// probability hovering around 0.5 from starting and ending speech over and over.
    public var endThreshold: Float = 0.35
    /// Speech starts after this many frames in a row at or above `startThreshold`: 2 frames, or
    /// 64 ms. A single 32 ms frame is too easily a click, a key press or a bump of the
    /// microphone, while even the shortest words ("no", "yes") last 150 ms or more, so waiting
    /// for a second frame costs nothing. The start is then dated back to the first frame of the
    /// run, so no speech is lost to the wait.
    public var startFrames = 2
    /// Speech ends once this many frames have passed since the probability first fell below
    /// `endThreshold`: 10 frames, or 320 ms. The gaps between words inside a phrase, and the
    /// closure before a "t" or a "k", are mostly under 250 ms, so they never end speech. A
    /// silence of a third of a second or more is a real pause between phrases or sentences,
    /// which is a safe place to cut. The end is dated back to where the probability first fell,
    /// so the 320 ms of waiting is not counted as speech.
    public var endFrames = 10

    public init() {}

    public init(startThreshold: Float, endThreshold: Float, startFrames: Int, endFrames: Int) {
        self.startThreshold = startThreshold
        self.endThreshold = endThreshold
        self.startFrames = max(1, startFrames)
        self.endFrames = max(1, endFrames)
    }
}

// MARK: Speech found so far

/// The speech found in a recording so far: per-frame probabilities run through
/// `SpeechHysteresis`. Positions in the methods below are in 16 kHz samples from the start of
/// the recording, and audio past the last analysed frame is treated as speech, so nothing that
/// hasn't been judged is ever trimmed or cut.
public struct VoiceActivity: Sendable, Equatable {
    public static let sampleRate = 16_000
    /// Silero's frame: 512 samples, 32 ms at 16 kHz.
    public static let frameSamples = 512

    /// Kept before the first speech when trimming: 250 ms. Silero's probability rises a frame or
    /// two after a soft onset such as an "h", an "f" or a breathy vowel, and the speech model
    /// recognises the first word better with a little silence before it.
    public static let leadingPadSeconds = 0.25
    /// Kept after the last speech when trimming: 400 ms. Word endings such as a trailing "s",
    /// "th" or a released "t" are quiet and fall below the end threshold before the sound has
    /// finished, so the end gets more room than the start.
    public static let trailingPadSeconds = 0.4

    public let hysteresis: SpeechHysteresis
    /// Frames analysed so far.
    public private(set) var frameCount = 0
    /// Stretches of speech that have ended, in frames.
    public private(set) var closedSegments: [Range<Int>] = []
    /// The first frame of the speech under way, if any.
    private var speechStart: Int?
    /// Frames in a row at or above the start threshold, while there is no speech.
    private var aboveRun = 0
    /// While there is speech: the frame where the probability first fell below the end
    /// threshold, if it hasn't come back above the start threshold since.
    private var fallStart: Int?

    public init(hysteresis: SpeechHysteresis = SpeechHysteresis()) {
        self.hysteresis = hysteresis
    }

    /// Adds the next frame's probability.
    public mutating func push(_ probability: Float) {
        let frame = frameCount
        frameCount += 1
        let h = hysteresis
        if let start = speechStart {
            if probability >= h.startThreshold {
                fallStart = nil
            } else if probability < h.endThreshold {
                let fall = fallStart ?? frame
                fallStart = fall
                if frame - fall + 1 >= h.endFrames {
                    closedSegments.append(start..<fall)
                    speechStart = nil
                    fallStart = nil
                    aboveRun = 0
                }
            }
        } else if probability >= h.startThreshold {
            aboveRun += 1
            if aboveRun >= h.startFrames {
                speechStart = frame - h.startFrames + 1
                aboveRun = 0
            }
        } else {
            aboveRun = 0
        }
    }

    /// True while speech is under way at the last analysed frame.
    public var isSpeaking: Bool { speechStart != nil }

    /// Every stretch of speech so far, in frames. Speech still under way ends where the
    /// probability last fell, or at the last analysed frame.
    public var segments: [Range<Int>] {
        guard let start = speechStart else { return closedSegments }
        return closedSegments + [start..<(fallStart ?? frameCount)]
    }

    /// True when any speech was found. `RecordingGate` calls a recording silent only when this
    /// is false and the energy thresholds hear nothing either.
    public var hasSpeech: Bool { speechStart != nil || !closedSegments.isEmpty }

    /// The first sample that hasn't been analysed yet.
    public var judgedSamples: Int { frameCount * Self.frameSamples }

    /// Speech and unanalysed audio in samples, clipped to `range`. Less than one frame of
    /// unanalysed audio is left out: it is the end of a recording too short to fill a frame,
    /// and calling it speech would make a silent recording look like it had some.
    private func speechSpans(in range: Range<Int>) -> [Range<Int>] {
        var spans = segments.map { ($0.lowerBound * Self.frameSamples)..<($0.upperBound * Self.frameSamples) }
        if range.upperBound - judgedSamples >= Self.frameSamples { spans.append(judgedSamples..<range.upperBound) }
        return spans.compactMap { span in
            let lower = max(span.lowerBound, range.lowerBound)
            let upper = min(span.upperBound, range.upperBound)
            return lower < upper ? lower..<upper : nil
        }
    }

    /// True when `range` holds any speech, or audio not analysed yet.
    public func hasSpeech(in range: Range<Int>) -> Bool { !speechSpans(in: range).isEmpty }

    /// The part of `range` to decode: from the first speech to the last, padded with
    /// `leadingPadSeconds` and `trailingPadSeconds` and kept inside `range`. Nil when `range`
    /// holds no speech at all.
    public func speechRange(in range: Range<Int>, leadingPad: Double = leadingPadSeconds,
                            trailingPad: Double = trailingPadSeconds) -> Range<Int>? {
        let spans = speechSpans(in: range)
        guard let first = spans.first, let last = spans.last else { return nil }
        let rate = Double(Self.sampleRate)
        let lower = max(range.lowerBound, first.lowerBound - Int(leadingPad * rate))
        let upper = min(range.upperBound, last.upperBound + Int(trailingPad * rate))
        return lower..<upper
    }

    /// What to do with the part of a recording at `range` (`samples` is that part's audio).
    public enum PartDecision: Equatable, Sendable {
        /// Decode this range: the speech in the part, with its pads, or all of it.
        case decode(Range<Int>)
        /// Nothing to decode.
        case skip
        /// The model has heard no speech anywhere yet, but the energy thresholds hear sound in
        /// this part. Decode it only if the model hears no speech in the whole recording either.
        case undecided
    }

    /// Whether to decode a part of the recording. Once the model has heard speech anywhere in the
    /// recording, it is trusted: a part with speech is trimmed to it and a part without is
    /// skipped, because the energy thresholds hear sound in any noisy part and the speaker's
    /// voice has been found. Only while the model has heard no speech at all do the energy
    /// thresholds break the tie, so a whisper the model misses entirely is never lost.
    public func decision(for range: Range<Int>, samples: ArraySlice<Float>) -> PartDecision {
        if let speech = speechRange(in: range) { return .decode(speech) }
        if hasSpeech { return .skip }
        return RecordingGate.isEnergySilent(AudioStats(samples: Array(samples), sampleRate: Double(Self.sampleRate))) ? .skip : .undecided
    }

    /// `samples` (the whole recording) without the silence before the first speech and after
    /// the last, keeping the pads. The whole recording when it holds no speech, since the gate,
    /// not trimming, decides that a recording is empty.
    public func trimmed(_ samples: [Float]) -> ArraySlice<Float> {
        guard let range = speechRange(in: 0..<samples.count) else { return samples[...] }
        return samples[range]
    }

    /// Pauses at least `endFrames` long, in samples: before the first speech, between two
    /// stretches of speech, and after the last one up to the last analysed frame.
    public func pauses() -> [Range<Int>] {
        let f = Self.frameSamples
        var result: [Range<Int>] = []
        var previousEnd = 0
        for segment in segments {
            if segment.lowerBound - previousEnd >= hysteresis.endFrames {
                result.append((previousEnd * f)..<(segment.lowerBound * f))
            }
            previousEnd = segment.upperBound
        }
        // The silence at the end counts only once the hysteresis has ended the speech before
        // it. While speech is under way, a fall that hasn't lasted the whole tail isn't a pause.
        if !isSpeaking, frameCount - previousEnd >= hysteresis.endFrames {
            result.append((previousEnd * f)..<(frameCount * f))
        }
        return result
    }

    /// Where to cut audio between `earliest` and `latest`: in the longest pause that overlaps that
    /// window, or nil when there is none. Only analysed audio is considered.
    ///
    /// The cut goes in the middle of the part of the pause inside the window, moved if it can be
    /// so that the trimming pads on both sides stay with their speech. A part without speech may
    /// be skipped, and the pads would go with it. A pause that runs to the end of the analysed
    /// audio may already hold the start of speech that the model hasn't confirmed yet. The cut
    /// keeps the leading pad clear of that too, and when the window leaves no room for both pads
    /// there is no cut yet, since more audio is on its way.
    public func pauseCut(earliest: Int, latest: Int) -> Int? {
        let latest = min(latest, judgedSamples)
        guard earliest < latest else { return nil }
        var best: (overlap: Range<Int>, pause: Range<Int>)?
        for pause in pauses() {
            let lower = max(pause.lowerBound, earliest)
            let upper = min(pause.upperBound, latest)
            guard lower < upper else { continue }
            if best == nil || upper - lower > best!.overlap.count { best = (lower..<upper, pause) }
        }
        guard let (overlap, pause) = best else { return nil }
        let middle = overlap.lowerBound + overlap.count / 2
        let rate = Double(Self.sampleRate)
        // No speech before a pause that starts the recording, so no trailing pad to keep.
        let afterPad = pause.lowerBound == 0 ? 0 : pause.lowerBound + Int(Self.trailingPadSeconds * rate)
        // The earliest that speech not yet confirmed can turn out to have started.
        let open = pause.upperBound == judgedSamples
        let speechStart = open ? max(0, frameCount - hysteresis.startFrames + 1) * Self.frameSamples : pause.upperBound
        let beforePad = speechStart - Int(Self.leadingPadSeconds * rate)
        let lower = max(overlap.lowerBound, afterPad)
        let upper = min(overlap.upperBound - 1, beforePad)
        if lower <= upper { return min(max(middle, lower), upper) }
        return open ? nil : middle
    }
}

// MARK: Running the model

/// Runs audio through a voice activity model as it arrives, 32 ms at a time, and keeps what it
/// found. Not thread-safe: feed it from one place (`VoiceActivityTracker` wraps it for the
/// capture thread).
///
/// It never throws. When the model can't start, or fails part-way, it stops, keeps the reason in
/// `failure` and `result` becomes nil, which tells the caller to use the energy rules for this
/// recording instead, so a broken model never costs a dictation.
public final class VoiceActivityAnalyzer {
    public private(set) var activity: VoiceActivity
    /// Why voice activity detection stopped for this recording, if it did.
    public private(set) var failure: String?
    private var stream: (any VoiceActivityStream)?
    private var pending: [Float] = []

    public init(model: any VoiceActivityModel, hysteresis: SpeechHysteresis = SpeechHysteresis()) {
        activity = VoiceActivity(hysteresis: hysteresis)
        do {
            stream = try model.makeStream()
        } catch {
            failure = "the model couldn't start: \(error.localizedDescription)"
        }
    }

    /// Analyses `samples` (16 kHz mono), keeping any part of a frame for the next call.
    public func append<C: Collection>(_ samples: C) where C.Element == Float {
        guard failure == nil, let stream else { return }
        pending.append(contentsOf: samples)
        let size = VoiceActivity.frameSamples
        var offset = 0
        while pending.count - offset >= size {
            do {
                let p = try stream.probability(of: pending[offset..<(offset + size)])
                guard p.isFinite, (0...1).contains(p) else { throw VoiceActivityError.invalidProbability(p) }
                activity.push(p)
            } catch {
                failure = "the model failed after \(activity.frameCount) frames: \(error.localizedDescription)"
                self.stream = nil
                pending = []
                return
            }
            offset += size
        }
        pending.removeFirst(offset)
    }

    /// What was found, or nil when the model failed and the energy rules should decide.
    public var result: VoiceActivity? { failure == nil ? activity : nil }
}

/// Voice activity for a recording that is still being captured. Audio is appended from the
/// capture thread and analysed in order on a queue of its own, so capture never waits for the
/// model. `snapshot` reads the latest result without waiting, and `finish` waits for the rest.
public final class VoiceActivityTracker: @unchecked Sendable {
    private let queue = DispatchQueue(label: "ie.fairspoken.voice-activity", qos: .userInitiated)
    // Touched only on `queue`.
    private let analyzer: VoiceActivityAnalyzer
    private let latest: Mutex<VoiceActivity?>
    private let label: String

    /// `label` names the recording in the log when the model fails.
    public init(model: any VoiceActivityModel, hysteresis: SpeechHysteresis = SpeechHysteresis(), label: String) {
        analyzer = VoiceActivityAnalyzer(model: model, hysteresis: hysteresis)
        latest = Mutex(analyzer.result)
        self.label = label
        if let failure = analyzer.failure {
            voiceActivityLog.error("\(label, privacy: .public): voice activity detection is off for this recording; \(failure, privacy: .public)")
        }
    }

    /// Called from the capture thread; never blocks.
    public func append(_ samples16k: [Float]) {
        guard !samples16k.isEmpty else { return }
        queue.async { [self] in
            let failedBefore = analyzer.failure != nil
            analyzer.append(samples16k)
            let result = analyzer.result
            latest.withLock { $0 = result }
            if !failedBefore, let failure = analyzer.failure {
                voiceActivityLog.error("\(self.label, privacy: .public): voice activity detection stopped, so this recording uses the energy rules; \(failure, privacy: .public)")
            }
        }
    }

    /// The speech found so far, or nil when the model failed.
    public var snapshot: VoiceActivity? { latest.withLock { $0 } }

    /// Waits for every appended sample to be analysed and returns the result, or nil when the
    /// model failed and the energy rules should decide.
    public func finish() -> VoiceActivity? {
        queue.sync { analyzer.result }
    }
}
