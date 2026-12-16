import Foundation
import Synchronization
import Testing
@testable import FairspokenCore

/// Frames in, synthetic probabilities: the hysteresis, the gate, trimming and cutting, without a
/// model.
@Suite("Voice activity")
struct VoiceActivityTests {
    static let frame = VoiceActivity.frameSamples

    static func activity(_ probabilities: [Float]) -> VoiceActivity {
        var a = VoiceActivity()
        probabilities.forEach { a.push($0) }
        return a
    }

    static func run(_ parts: [(Float, Int)]) -> [Float] { parts.flatMap { Array(repeating: $0.0, count: $0.1) } }

    // MARK: Hysteresis

    @Test func oneLoudFrameIsNotSpeech() {
        let a = Self.activity(Self.run([(0.1, 5), (0.9, 1), (0.1, 5), (0.9, 1), (0.1, 20)]))
        #expect(!a.hasSpeech)
        #expect(a.segments.isEmpty)
    }

    @Test func twoFramesStartSpeechDatedBackToTheFirst() {
        let a = Self.activity(Self.run([(0.1, 5), (0.8, 2)]))
        #expect(a.isSpeaking)
        #expect(a.segments == [5..<7])
    }

    @Test func speechEndsAfterTheTailDatedBackToTheFall() {
        let a = Self.activity(Self.run([(0.1, 3), (0.9, 20), (0.1, 10)]))
        #expect(!a.isSpeaking)
        #expect(a.closedSegments == [3..<23])
    }

    @Test func aDipShorterThanTheTailDoesNotEndSpeech() {
        // A 9-frame (288 ms) gap between words, then more speech: one stretch.
        let a = Self.activity(Self.run([(0.9, 10), (0.1, 9), (0.9, 10), (0.1, 12)]))
        #expect(a.closedSegments == [0..<29])
    }

    @Test func framesBetweenTheThresholdsChangeNothing() {
        // 0.4 is below the start threshold and above the end threshold: it neither starts
        // speech from silence nor ends it, however long it lasts.
        let silence = Self.activity(Self.run([(0.4, 50)]))
        #expect(!silence.hasSpeech)
        let speech = Self.activity(Self.run([(0.9, 5), (0.4, 50)]))
        #expect(speech.isSpeaking)
        #expect(speech.segments == [0..<55])
    }

    @Test func aRiseAboveTheStartThresholdCancelsTheFall() {
        // Six frames low, one loud frame, six frames low: neither fall lasts the tail.
        let a = Self.activity(Self.run([(0.9, 5), (0.1, 6), (0.9, 1), (0.1, 6)]))
        #expect(a.isSpeaking)
        // The fall still under way is where speech currently seems to end.
        #expect(a.segments == [0..<12])
        #expect(a.pauses().isEmpty)
    }

    @Test func aFrameBetweenTheThresholdsDuringAFallKeepsCountingTowardTheEnd() {
        // Silero's rule: once the probability has fallen below the end threshold, frames that
        // aren't back above the start threshold count toward the end.
        let a = Self.activity(Self.run([(0.9, 5), (0.1, 4), (0.4, 4), (0.1, 2)]))
        #expect(!a.isSpeaking)
        #expect(a.closedSegments == [0..<5])
    }

    @Test func customHysteresis() {
        let h = SpeechHysteresis(startThreshold: 0.6, endThreshold: 0.2, startFrames: 3, endFrames: 2)
        var a = VoiceActivity(hysteresis: h)
        for p: Float in [0.7, 0.7, 0.1, 0.7, 0.7, 0.7, 0.1, 0.1] { a.push(p) }
        #expect(a.closedSegments == [3..<6])
    }

    // MARK: The gate

    @Test func silentOnlyWhenTheModelAndTheEnergyThresholdsAgree() {
        let loud = AudioStats(samples: [Float](repeating: 0.2, count: 32_000), sampleRate: 16_000)
        let quiet = AudioStats(samples: [Float](repeating: 0.0005, count: 32_000), sampleRate: 16_000)
        let none = Self.activity(Self.run([(0.1, 62)]))
        let some = Self.activity(Self.run([(0.1, 20), (0.9, 3), (0.1, 39)]))
        // Both hear nothing: silent.
        #expect(RecordingGate.evaluate(quiet, speech: none) == .silent)
        // The model hears nothing but there is sound: it could be a whisper, so it is transcribed.
        #expect(RecordingGate.evaluate(loud, speech: none) == .accept)
        // The model hears speech in what the energy thresholds call silence: a whisper on a quiet
        // microphone, transcribed.
        #expect(RecordingGate.evaluate(quiet, speech: some) == .accept)
        #expect(RecordingGate.evaluate(loud, speech: some) == .accept)
    }

    @Test func withoutVoiceActivityTheEnergyRulesDecide() {
        let quiet = AudioStats(samples: [Float](repeating: 0.0005, count: 16_000), sampleRate: 16_000)
        let loud = AudioStats(samples: [Float](repeating: 0.2, count: 16_000), sampleRate: 16_000)
        let short = AudioStats(samples: [Float](repeating: 0.2, count: 4000), sampleRate: 16_000)
        #expect(RecordingGate.evaluate(quiet, speech: nil) == .silent)
        #expect(RecordingGate.evaluate(loud, speech: nil) == .accept)
        #expect(RecordingGate.evaluate(short, speech: Self.activity(Self.run([(0.9, 7)]))) == .tooShort)
    }

    // MARK: Parts of a recording

    /// `seconds` of audio at `level`.
    static func audio(_ seconds: Double, _ level: Float) -> [Float] { [Float](repeating: level, count: Int(seconds * 16_000)) }

    @Test func aPartWithSpeechIsTrimmedToIt() {
        // Speech in frames 62..<93 of 156; the part is the whole recording.
        let a = Self.activity(Self.run([(0.05, 62), (0.9, 31), (0.05, 63)]))
        let part = 0..<(156 * Self.frame)
        #expect(a.decision(for: part, samples: Self.audio(5, 0.1)[...]) == .decode(a.speechRange(in: part)!))
    }

    @Test func onceTheModelHasHeardSpeechAPartWithoutAnyIsSkipped() {
        // Speech early on, then a long noisy stretch: the energy thresholds hear sound in it, but
        // the speaker's voice has been found and isn't there, so it is skipped.
        let a = Self.activity(Self.run([(0.9, 31), (0.05, 125)]))
        let tail = (62 * Self.frame)..<(156 * Self.frame)
        #expect(a.decision(for: tail, samples: Self.audio(3, 0.1)[...]) == .skip)
    }

    @Test func whileTheModelHasHeardNoSpeechTheEnergyThresholdsBreakTheTie() {
        let a = Self.activity(Self.run([(0.05, 156)]))
        let part = 0..<(156 * Self.frame)
        // Sound the model calls silence could be a whisper: it waits for the end of the recording.
        #expect(a.decision(for: part, samples: Self.audio(5, 0.1)[...]) == .undecided)
        // Both hear nothing.
        #expect(a.decision(for: part, samples: Self.audio(5, 0.0005)[...]) == .skip)
    }

    // MARK: Phantom chunks

    @Test func thePhraseListsMatchTheRustApp() {
        // Copied from `PHANTOM_PHRASES` and `FILLER_CHUNKS` in src-tauri/src/transcription.rs.
        // The lists move into the shared library later, so they must not drift apart.
        #expect(PhantomChunk.phantomPhrases == [
            "thank you", "thank you very much", "thank you so much", "thanks for watching",
            "thank you for watching", "bye", "bye bye", "you", "mm hmm", "mhm", "uh huh",
        ])
        #expect(PhantomChunk.fillers == ["uh", "um", "er", "erm", "hmm"])
        #expect(PhantomChunk.minimumSpeechMs == 450)
    }

    @Test func aLoneFillerIsDroppedWhateverTheAudioHolds() {
        let voiced = Self.audio(2, 0.1)[...]
        for filler in ["Uh.", "um", "Er...", "ERM!", "Hmm?", " uh ", "\"Um,\""] {
            #expect(PhantomChunk.isPhantom(filler, audio: voiced), "\(filler)")
        }
        for kept in ["Yeah.", "Um, okay.", "", "...", "Hum.", "Uhm, no", "Er, Tuesday"] {
            #expect(!PhantomChunk.isPhantom(kept, audio: []), "\(kept)")
        }
    }

    @Test func aStockPhraseIsDroppedOnlyFromAudioWithTooLittleVoicedSound() {
        // A click: 30 ms of sound in a second of near-silence.
        let click = Self.audio(0.03, 0.2) + Self.audio(1, 0.0005)
        // 300 ms of voiced sound is too little to say "Thank you"; 600 ms is enough.
        let short = Self.audio(0.3, 0.1) + Self.audio(1, 0.0005)
        let said = Self.audio(0.6, 0.1) + Self.audio(1, 0.0005)
        for phrase in ["Thank you.", "Thanks for watching!", "Bye-bye.", "Mm-hmm.", "you", "Uh huh."] {
            #expect(PhantomChunk.isPhantom(phrase, audio: click[...]), "\(phrase)")
            #expect(PhantomChunk.isPhantom(phrase, audio: short[...]), "\(phrase)")
            #expect(!PhantomChunk.isPhantom(phrase, audio: said[...]), "\(phrase)")
        }
        // Only a whole chunk that is the phrase counts.
        #expect(!PhantomChunk.isPhantom("Thank you, Sam.", audio: click[...]))
        #expect(!PhantomChunk.isPhantom("Yeah.", audio: click[...]))
    }

    @Test func voicedSoundIsCountedIn30MsWindows() {
        #expect(PhantomChunk.voicedMs(Self.audio(0.3, 0.1)[...]) == 300)
        // A peak of 0.02 alone makes a window voiced, as does an RMS of 0.004 alone.
        var peaks = Self.audio(0.3, 0)
        stride(from: 0, to: peaks.count, by: 480).forEach { peaks[$0] = 0.02 }
        #expect(PhantomChunk.voicedMs(peaks[...]) == 300)
        #expect(PhantomChunk.voicedMs(Self.audio(0.3, 0.0041)[...]) == 300)
        #expect(PhantomChunk.voicedMs(Self.audio(0.3, 0.003)[...]) == 0)
    }

    @Test func liveTextIgnoresAChunkThatIsAPhantom() async throws {
        let texts = Mutex<[String]>([])
        var timing = LiveTranscriptionSession.Timing()
        timing.interval = .milliseconds(20)
        let session = LiveTranscriptionSession(engine: StubSpeechEngine(text: "Uh."), options: .init(), timing: timing) { text in
            texts.withLock { $0.append(text) }
        }
        session.append([Float](repeating: 0.1, count: 16_000))
        try await Task.sleep(for: .milliseconds(300))
        session.cancel()
        #expect(texts.withLock { $0 }.isEmpty)
    }

    // MARK: Trimming

    @Test func trimmingKeepsThePads() {
        // 2 s of silence, 1 s of speech (frames 62..<93), 2 s of silence.
        let a = Self.activity(Self.run([(0.05, 62), (0.9, 31), (0.05, 63)]))
        let samples = [Float](repeating: 0, count: 156 * Self.frame)
        let range = a.speechRange(in: 0..<samples.count)!
        #expect(range.lowerBound == 62 * Self.frame - 4000)
        #expect(range.upperBound == 93 * Self.frame + 6400)
        #expect(a.trimmed(samples).count == range.count)
    }

    @Test func trimmingStaysInsideTheRecording() {
        let a = Self.activity(Self.run([(0.9, 10), (0.05, 12)]))
        let samples = [Float](repeating: 0, count: 22 * Self.frame)
        #expect(a.speechRange(in: 0..<samples.count) == 0..<(min(samples.count, 10 * Self.frame + 6400)))
    }

    @Test func aRecordingWithoutSpeechIsNotTrimmed() {
        let a = Self.activity(Self.run([(0.05, 40)]))
        let samples = [Float](repeating: 0, count: 40 * Self.frame)
        #expect(a.speechRange(in: 0..<samples.count) == nil)
        #expect(a.trimmed(samples).count == samples.count)
    }

    @Test func audioNotAnalysedYetCountsAsSpeech() {
        // Frames analysed only up to 2 s of a 5 s recording, all silent: the rest is kept.
        let a = Self.activity(Self.run([(0.05, 62)]))
        let total = 5 * 16_000
        #expect(a.hasSpeech(in: 0..<total))
        #expect(a.speechRange(in: 0..<total)!.upperBound == total)
        // Less than a frame left over is the end of the recording, not speech.
        #expect(!a.hasSpeech(in: 0..<(62 * Self.frame + 100)))
    }

    @Test func speechRangeWithinAPart() {
        let a = Self.activity(Self.run([(0.05, 100), (0.9, 50), (0.05, 100)]))
        // A part that is all silence has none; a part that holds the speech is trimmed to it.
        #expect(a.speechRange(in: 0..<(80 * Self.frame)) == nil)
        let part = (90 * Self.frame)..<(200 * Self.frame)
        #expect(a.speechRange(in: part) == (100 * Self.frame - 4000)..<(150 * Self.frame + 6400))
    }

    // MARK: Pauses and cuts

    @Test func pausesAreAtLeastTheTailLong() {
        let a = Self.activity(Self.run([(0.05, 12), (0.9, 20), (0.05, 15), (0.9, 20), (0.05, 5)]))
        // The leading silence and the gap between the two stretches; the last 5 frames are not
        // yet a pause because speech hasn't ended.
        #expect(a.pauses() == [0..<(12 * Self.frame), (32 * Self.frame)..<(47 * Self.frame)])
    }

    @Test func theCutGoesInTheMiddleOfTheLongestPauseInTheWindow() {
        // Speech with a short pause (12 frames) at 3 s and a long one (30 frames) at 6 s.
        let a = Self.activity(Self.run([(0.9, 94), (0.05, 12), (0.9, 82), (0.05, 30), (0.9, 100)]))
        let short = (94 * Self.frame)..<(106 * Self.frame)
        let long = (188 * Self.frame)..<(218 * Self.frame)
        #expect(a.pauseCut(earliest: 0, latest: a.judgedSamples) == long.lowerBound + long.count / 2)
        #expect(a.pauseCut(earliest: 0, latest: 150 * Self.frame) == short.lowerBound + short.count / 2)
        // Only the part of a pause inside the window counts, and the cut leaves the leading pad
        // with the speech after it.
        #expect(a.pauseCut(earliest: 210 * Self.frame, latest: a.judgedSamples) == 218 * Self.frame - 4000)
        #expect(a.pauseCut(earliest: 200 * Self.frame, latest: 205 * Self.frame) == 202 * Self.frame + Self.frame / 2)
        #expect(a.pauseCut(earliest: 230 * Self.frame, latest: a.judgedSamples) == nil)
    }

    @Test func theCutKeepsThePadsWithTheSpeech() {
        // Speech, then a 1 s pause of which the window holds the first half: its middle is too
        // close to the speech, so the cut moves to 400 ms after it.
        let a = Self.activity(Self.run([(0.9, 94), (0.05, 31), (0.9, 50)]))
        #expect(a.pauseCut(earliest: 94 * Self.frame, latest: 110 * Self.frame) == 94 * Self.frame + 6400)
        // When the window is too narrow for that, the middle it is.
        #expect(a.pauseCut(earliest: 94 * Self.frame, latest: 100 * Self.frame) == 97 * Self.frame)
        // But not in a pause at the end of the analysed audio: that waits for more audio.
        let ending = Self.activity(Self.run([(0.9, 94), (0.05, 20)]))
        #expect(ending.pauseCut(earliest: 94 * Self.frame, latest: 100 * Self.frame) == nil)
        // Silence at the end of the analysed audio with one loud frame that speech could start
        // from: the cut stays 250 ms before it.
        let open = Self.activity(Self.run([(0.05, 100), (0.9, 1)]))
        #expect(open.pauseCut(earliest: 90 * Self.frame, latest: open.judgedSamples) == 100 * Self.frame - 4000)
    }

    @Test func theLiveSegmenterCutsAtAPauseAfterSevenSeconds() {
        // 8 s of speech, a 0.5 s pause, then speech: cut in the pause, before 12 s.
        let a = Self.activity(Self.run([(0.9, 250), (0.05, 16), (0.9, 40)]))
        let samples = [Float](repeating: 0.1, count: a.judgedSamples)
        let cut = LiveSegmenter().cutPoint(samples[...], sampleRate: 16_000, activity: a)
        #expect(cut == 258 * Self.frame)
        // Without voice activity it waits for 12 s, as before.
        #expect(LiveSegmenter().cutPoint(samples[...], sampleRate: 16_000) == nil)
    }

    @Test func theLiveSegmenterUsesTheRecordingsPositions() {
        // The tail starts 10 s into the recording; the pause is 8 s into the tail.
        let lead = 10 * 16_000 / Self.frame
        let a = Self.activity(Self.run([(0.9, lead + 250), (0.05, 16), (0.9, 40)]))
        let tailStart = lead * Self.frame
        let samples = [Float](repeating: 0.1, count: a.judgedSamples)
        let cut = LiveSegmenter().cutPoint(samples[tailStart...], sampleRate: 16_000, activity: a, offset: tailStart)
        #expect(cut == 258 * Self.frame)
    }

    @Test func withoutAPauseTheSegmenterFallsBackToTheQuietestSpotAtTwelveSeconds() {
        let a = Self.activity(Self.run([(0.9, 400)]))
        var samples = [Float](repeating: 0.1, count: a.judgedSamples)
        for i in (9 * 16_000)..<(9 * 16_000 + 320) { samples[i] = 0 }
        #expect(LiveSegmenter().cutPoint(samples[..<(11 * 16_000)], sampleRate: 16_000, activity: a) == nil)
        let cut = LiveSegmenter().cutPoint(samples[...], sampleRate: 16_000, activity: a)
        #expect(cut == 9 * 16_000 + 160)
    }

    // MARK: Running a model, and falling back when it fails

    final class ScriptedStream: VoiceActivityStream {
        var probabilities: [Float]
        var failAfter: Int?
        var frames = 0
        init(_ probabilities: [Float], failAfter: Int? = nil) {
            self.probabilities = probabilities
            self.failAfter = failAfter
        }
        func probability(of frame: ArraySlice<Float>) throws -> Float {
            precondition(frame.count == VoiceActivity.frameSamples)
            defer { frames += 1 }
            if let failAfter, frames >= failAfter { throw NSError(domain: "test", code: 1, userInfo: [NSLocalizedDescriptionKey: "prediction failed"]) }
            return probabilities[frames % probabilities.count]
        }
    }

    struct ScriptedModel: VoiceActivityModel {
        var probabilities: [Float]
        var failAfter: Int?
        var failToStart = false
        func makeStream() throws -> any VoiceActivityStream {
            if failToStart { throw NSError(domain: "test", code: 2, userInfo: [NSLocalizedDescriptionKey: "model missing"]) }
            return ScriptedStream(probabilities, failAfter: failAfter)
        }
    }

    @Test func theAnalyzerCarriesPartFramesOver() {
        let analyzer = VoiceActivityAnalyzer(model: ScriptedModel(probabilities: [0.9]))
        analyzer.append([Float](repeating: 0, count: 700))
        #expect(analyzer.activity.frameCount == 1)
        analyzer.append([Float](repeating: 0, count: 330))
        #expect(analyzer.activity.frameCount == 2)
        #expect(analyzer.result?.isSpeaking == true)
    }

    @Test func aModelThatCannotStartFallsBack() {
        let analyzer = VoiceActivityAnalyzer(model: ScriptedModel(probabilities: [0.9], failToStart: true))
        analyzer.append([Float](repeating: 0, count: 4096))
        #expect(analyzer.result == nil)
        #expect(analyzer.failure?.contains("model missing") == true)
    }

    @Test func aModelThatFailsPartWayFallsBackForTheWholeRecording() {
        let analyzer = VoiceActivityAnalyzer(model: ScriptedModel(probabilities: [0.05], failAfter: 3))
        analyzer.append([Float](repeating: 0, count: 10 * Self.frame))
        #expect(analyzer.result == nil)
        // The energy rules then decide: a loud recording is accepted, not dropped as silent.
        let loud = AudioStats(samples: [Float](repeating: 0.2, count: 16_000), sampleRate: 16_000)
        #expect(RecordingGate.evaluate(loud, speech: analyzer.result) == .accept)
    }

    @Test func aProbabilityThatIsNotANumberIsAFailure() {
        // NaN would never pass a threshold, so it would make every recording look silent.
        let analyzer = VoiceActivityAnalyzer(model: ScriptedModel(probabilities: [.nan]))
        analyzer.append([Float](repeating: 0, count: Self.frame))
        #expect(analyzer.result == nil)
        let outOfRange = VoiceActivityAnalyzer(model: ScriptedModel(probabilities: [1.5]))
        outOfRange.append([Float](repeating: 0, count: Self.frame))
        #expect(outOfRange.result == nil)
    }

    @Test func theTrackerAnalysesEverythingBeforeFinishing() {
        let tracker = VoiceActivityTracker(model: ScriptedModel(probabilities: Self.run([(0.05, 10), (0.9, 20), (0.05, 10)])), label: "test")
        for _ in 0..<40 { tracker.append([Float](repeating: 0, count: Self.frame)) }
        let result = tracker.finish()
        #expect(result?.frameCount == 40)
        #expect(result?.closedSegments == [10..<30])
        #expect(tracker.snapshot == result)
    }

    @Test func aTrackerWhoseModelFailsReportsNothing() {
        let tracker = VoiceActivityTracker(model: ScriptedModel(probabilities: [0.9], failAfter: 2), label: "test")
        tracker.append([Float](repeating: 0, count: 5 * Self.frame))
        #expect(tracker.finish() == nil)
        #expect(tracker.snapshot == nil)
    }

    // MARK: The setting

    @Test func theSettingIsOnByDefaultAndSharesRustsName() throws {
        #expect(AppSettings().voiceActivityDetection)
        let off = try JSONDecoder().decode(AppSettings.self, from: Data(#"{"voiceActivityDetection":false}"#.utf8))
        #expect(!off.voiceActivityDetection)
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(AppSettings())) as? [String: Any]
        #expect(json?["voiceActivityDetection"] as? Bool == true)
    }
}
