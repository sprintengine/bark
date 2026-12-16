import AVFoundation
import FairspokenCore
import Foundation
import Testing
@testable import FairspokenSpeech

/// Compares the energy rules with Silero VAD on noisy recordings, on the installed Parakeet
/// model, and prints a table: the "no speech" gate, the word error rate of the whole-recording
/// pass (Bark on this Mac), the word error rate of the segmented pass (Bark Server and the live
/// text) and whether its cuts fall inside a word. Skipped unless `FAIRSPOKEN_VAD_CLIPS` names a
/// folder made by `scripts/vad-clips.py`:
///
///     python3 scripts/vad-clips.py /tmp/vad-clips          # in apps/macos
///     FAIRSPOKEN_VAD_CLIPS=/tmp/vad-clips swift test --filter VoiceActivityMeasurement
///
/// The Silero model is downloaded into a temporary folder. Not part of scripts/test.sh.
@Suite("Voice activity on noisy recordings (opt-in)", .serialized)
struct VoiceActivityMeasurementTests {
    static let folder = ProcessInfo.processInfo.environment["FAIRSPOKEN_VAD_CLIPS"]
    /// `FAIRSPOKEN_VAD_PADS=lead,trail` (seconds) tries other trimming pads on the whole pass.
    static let pads: (lead: Double, trail: Double) = {
        let parts = (ProcessInfo.processInfo.environment["FAIRSPOKEN_VAD_PADS"] ?? "").split(separator: ",").compactMap { Double($0) }
        return parts.count == 2 ? (parts[0], parts[1]) : (VoiceActivity.leadingPadSeconds, VoiceActivity.trailingPadSeconds)
    }()

    struct Clip: Decodable {
        var file: String
        var clean: String?
        var text: String
        var speech: [[Int]]
        var noise: String
        var snr: Int?
    }

    struct Row {
        var clip: Clip
        var oldGate: RecordingGate.Verdict
        var newGate: RecordingGate.Verdict
        var oldWhole: String
        var newWhole: String
        var oldSegmented: String
        var newSegmented: String
        var oldCuts: [Int]
        var newCuts: [Int]
        var oldCutsInWords: Int
        var newCutsInWords: Int
        var trimmedSeconds: Double
        var vadMsPerSecond: Double
        var oldDecodeMs: Double
        var newDecodeMs: Double
    }

    @Test(.enabled(if: folder != nil, "Set FAIRSPOKEN_VAD_CLIPS to a folder of clips"))
    func comparesEnergyWithSilero() async throws {
        let folder = URL(fileURLWithPath: try #require(Self.folder))
        let clips = try JSONDecoder().decode([Clip].self, from: Data(contentsOf: folder.appendingPathComponent("manifest.json")))
        let id = ProcessInfo.processInfo.environment["FAIRSPOKEN_REAL_MODEL_ID"] ?? "parakeet-tdt-0.6b-v3"
        try #require(ParakeetModels.isInstalled(id), "\(id) is not installed")
        let engine = ParakeetWorkerPool()
        try await engine.prepare(worker: 0, model: id, accelerated: true)
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("silero-measure-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let vad = SileroVAD(root: root)
        await vad.prepare()
        let model = try #require(vad.model)

        var rows: [Row] = []
        for clip in clips {
            let samples = try Self.read(folder.appendingPathComponent(clip.file))
            let clean = try clip.clean.map { try Self.read(folder.appendingPathComponent($0)) }
            let stats = AudioStats(samples: samples, sampleRate: 16_000)

            let started = ContinuousClock.now
            let analyzer = VoiceActivityAnalyzer(model: model)
            analyzer.append(samples)
            let vadMs = Double((ContinuousClock.now - started) / .microseconds(1)) / 1000
            let activity = try #require(analyzer.result)

            let oldGate = RecordingGate.evaluate(stats)
            let newGate = RecordingGate.evaluate(stats, speech: activity)
            let trimmed = Array(samples[activity.speechRange(in: 0..<samples.count, leadingPad: Self.pads.lead, trailingPad: Self.pads.trail) ?? 0..<samples.count])
            var clock = ContinuousClock.now
            let oldWhole = oldGate == .accept ? try await engine.transcribe(worker: 0, samples16k: samples) : ""
            let oldDecodeMs = Double((ContinuousClock.now - clock) / .microseconds(1)) / 1000
            clock = ContinuousClock.now
            var newWhole = newGate == .accept ? try await engine.transcribe(worker: 0, samples16k: trimmed) : ""
            if PhantomChunk.isPhantom(newWhole, audio: trimmed[...]) { newWhole = "" }
            let newDecodeMs = Double((ContinuousClock.now - clock) / .microseconds(1)) / 1000
            let (oldSegmented, oldCuts) = try await Self.segmented(samples, engine: engine, model: nil)
            let (newSegmented, newCuts) = try await Self.segmented(samples, engine: engine, model: model)
            rows.append(Row(clip: clip, oldGate: oldGate, newGate: newGate, oldWhole: oldWhole, newWhole: newWhole,
                            oldSegmented: oldSegmented, newSegmented: newSegmented, oldCuts: oldCuts, newCuts: newCuts,
                            oldCutsInWords: clean.map { c in oldCuts.filter { Self.insideAWord(c, at: $0) }.count } ?? 0,
                            newCutsInWords: clean.map { c in newCuts.filter { Self.insideAWord(c, at: $0) }.count } ?? 0,
                            trimmedSeconds: Double(samples.count - trimmed.count) / 16_000,
                            vadMsPerSecond: vadMs / (Double(samples.count) / 16_000),
                            oldDecodeMs: oldDecodeMs, newDecodeMs: newDecodeMs))
        }
        Self.report(rows)
    }

    /// The segmented pass: audio arrives in 100 ms frames, segments are cut as Bark Server and
    /// the live text cut them, and each is decoded. With a model, it follows Bark Server: cuts go
    /// at pauses, a segment is trimmed to its speech or skipped (`VoiceActivity.decision`), a
    /// segment with sound from before the model has heard any speech waits for the end, and text
    /// that noise decoded to is dropped (`PhantomChunk`).
    static func segmented(_ samples: [Float], engine: ParakeetWorkerPool, model: (any VoiceActivityModel)?) async throws -> (String, [Int]) {
        let analyzer = model.map { VoiceActivityAnalyzer(model: $0) }
        let segmenter = LiveSegmenter()
        var start = 0
        var arrived = 0
        var cuts: [Int] = []
        var texts: [String] = []
        var undecided: [Range<Int>] = []
        func decode(_ range: Range<Int>) async throws -> String {
            guard !range.isEmpty else { return "" }
            let text = try await engine.transcribe(worker: 0, samples16k: Array(samples[range]))
            return model != nil && PhantomChunk.isPhantom(text, audio: samples[range]) ? "" : text
        }
        func part(_ range: Range<Int>, _ activity: VoiceActivity?, final: Bool) async throws {
            guard let activity else { texts.append(try await decode(range)); return }
            switch activity.decision(for: range, samples: samples[range]) {
            case .decode(let speech): texts.append(try await decode(speech))
            case .skip: break
            case .undecided:
                if final { texts.append(try await decode(range)) } else { undecided.append(range) }
            }
        }
        while arrived < samples.count {
            let next = min(samples.count, arrived + 1_600)
            analyzer?.append(samples[arrived..<next])
            arrived = next
            let activity = analyzer?.result
            if let cut = segmenter.cutPoint(samples[start..<arrived], sampleRate: 16_000, activity: activity, offset: start) {
                try await part(start..<(start + cut), activity, final: false)
                start += cut
                cuts.append(start)
            }
        }
        // The model heard no speech anywhere: the segments that waited are decoded, in order.
        var waited: [String] = []
        if analyzer?.result?.hasSpeech != true {
            for range in undecided { waited.append(try await decode(range)) }
        }
        try await part(start..<samples.count, analyzer?.result, final: true)
        return ((waited + texts).filter { !$0.isEmpty }.joined(separator: " "), cuts)
    }

    /// A cut is inside a word when the clean speech around it (±15 ms) is louder than -45 dBFS.
    static func insideAWord(_ clean: [Float], at position: Int) -> Bool {
        let lower = max(0, position - 240)
        let upper = min(clean.count, position + 240)
        guard lower < upper else { return false }
        let rms = (clean[lower..<upper].reduce(0) { $0 + $1 * $1 } / Float(upper - lower)).squareRoot()
        return 20 * log10(max(rms, 1e-9)) > -45
    }

    static func words(_ text: String) -> [String] {
        let kept = text.lowercased().map { (c: Character) -> Character in c.isLetter || c.isNumber || c == "'" ? c : " " }
        return String(kept).split(separator: " ").map(String.init)
    }

    /// Word error rate against `reference`; for a clip with no speech, the number of words made up.
    static func errors(_ text: String, _ reference: String) -> (errors: Int, words: Int) {
        let hyp = words(text)
        let ref = words(reference)
        var row = Array(0...hyp.count)
        for (i, r) in ref.enumerated() {
            var next = [i + 1] + [Int](repeating: 0, count: hyp.count)
            for (j, h) in hyp.enumerated() {
                next[j + 1] = min(row[j] + (r == h ? 0 : 1), row[j + 1] + 1, next[j] + 1)
            }
            row = next
        }
        return (row[hyp.count], ref.count)
    }

    static func report(_ rows: [Row]) {
        func gate(_ v: RecordingGate.Verdict) -> String { v == .accept ? "accept" : "silent" }
        func rate(_ e: (errors: Int, words: Int)) -> String {
            e.words == 0 ? "\(e.errors) made up" : String(format: "%.1f%%", 100 * Double(e.errors) / Double(e.words))
        }
        print("clip | gate old/new | whole WER old/new | segmented WER old/new | cuts in words old/new | trimmed s | VAD ms per s | decode ms old/new")
        var totals = (oldWhole: 0, newWhole: 0, oldSeg: 0, newSeg: 0, words: 0, oldCuts: 0, newCuts: 0, oldIn: 0, newIn: 0)
        for r in rows {
            let ow = errors(r.oldWhole, r.clip.text), nw = errors(r.newWhole, r.clip.text)
            let os = errors(r.oldSegmented, r.clip.text), ns = errors(r.newSegmented, r.clip.text)
            print("\(r.clip.file) | \(gate(r.oldGate))/\(gate(r.newGate)) | \(rate(ow))/\(rate(nw)) | \(rate(os))/\(rate(ns)) | "
                + "\(r.oldCutsInWords) of \(r.oldCuts.count)/\(r.newCutsInWords) of \(r.newCuts.count) | "
                + String(format: "%.2f | %.2f | %.0f/%.0f", r.trimmedSeconds, r.vadMsPerSecond, r.oldDecodeMs, r.newDecodeMs))
            if r.clip.text.isEmpty {
                print("    made up, old whole: \"\(r.oldWhole)\" old segmented: \"\(r.oldSegmented)\" new: \"\(r.newWhole)\"")
            } else {
                totals.oldWhole += ow.errors; totals.newWhole += nw.errors
                totals.oldSeg += os.errors; totals.newSeg += ns.errors
                totals.words += ow.words
                totals.oldCuts += r.oldCuts.count; totals.newCuts += r.newCuts.count
                totals.oldIn += r.oldCutsInWords; totals.newIn += r.newCutsInWords
                if ow.errors != nw.errors || os.errors != ns.errors {
                    print("    old whole: \(r.oldWhole)\n    new whole: \(r.newWhole)\n    old segmented: \(r.oldSegmented)\n    new segmented: \(r.newSegmented)")
                }
            }
        }
        let noise = rows.filter { $0.clip.text.isEmpty }
        func empty(_ text: String) -> Bool { words(text).isEmpty }
        print("noise-only clips with no text: whole \(noise.filter { empty($0.oldWhole) }.count) -> \(noise.filter { empty($0.newWhole) }.count), "
            + "segmented \(noise.filter { empty($0.oldSegmented) }.count) -> \(noise.filter { empty($0.newSegmented) }.count), of \(noise.count); "
            + "gate says silent: \(noise.filter { $0.newGate == .silent }.count)")
        // "Yeah" that a speech clip's reference doesn't hold: what trailing noise tends to decode to.
        func yeahs(_ text: String, _ reference: String) -> Int {
            max(0, words(text).filter { $0 == "yeah" }.count - words(reference).filter { $0 == "yeah" }.count)
        }
        let speech = rows.filter { !$0.clip.text.isEmpty }
        print("inserted \"yeah\": whole \(speech.reduce(0) { $0 + yeahs($1.oldWhole, $1.clip.text) }) -> \(speech.reduce(0) { $0 + yeahs($1.newWhole, $1.clip.text) }), "
            + "segmented \(speech.reduce(0) { $0 + yeahs($1.oldSegmented, $1.clip.text) }) -> \(speech.reduce(0) { $0 + yeahs($1.newSegmented, $1.clip.text) })")
        let vad = rows.map(\.vadMsPerSecond).sorted()
        print(String(format: "VAD cost: median %.2f ms per second of audio, longest %.2f; whole decode total %.0f ms -> %.0f ms",
                     vad[vad.count / 2], vad.last ?? 0, rows.reduce(0) { $0 + $1.oldDecodeMs }, rows.reduce(0) { $0 + $1.newDecodeMs }))
        print(String(format: "speech clips: whole WER %.2f%% -> %.2f%%, segmented WER %.2f%% -> %.2f%%, cuts inside words %d of %d -> %d of %d",
                     100 * Double(totals.oldWhole) / Double(totals.words), 100 * Double(totals.newWhole) / Double(totals.words),
                     100 * Double(totals.oldSeg) / Double(totals.words), 100 * Double(totals.newSeg) / Double(totals.words),
                     totals.oldIn, totals.oldCuts, totals.newIn, totals.newCuts))
    }

    static func read(_ url: URL) throws -> [Float] {
        let file = try AVAudioFile(forReading: url)
        let format = file.processingFormat
        try #require(format.sampleRate == 16_000 && format.channelCount == 1, "\(url.lastPathComponent) must be 16 kHz mono")
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(file.length)))
        try file.read(into: buffer)
        let data = try #require(buffer.floatChannelData)
        return Array(UnsafeBufferPointer(start: data[0], count: Int(buffer.frameLength)))
    }
}
