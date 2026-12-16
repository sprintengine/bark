import Foundation

public struct AudioStats: Equatable, Sendable {
    public var durationSeconds: Double
    public var rms: Float
    public var peak: Float

    public init(samples: [Float], sampleRate: Double) {
        durationSeconds = sampleRate > 0 ? Double(samples.count) / sampleRate : 0
        var sum: Float = 0
        var peak: Float = 0
        for s in samples {
            sum += s * s
            peak = max(peak, abs(s))
        }
        rms = samples.isEmpty ? 0 : (sum / Float(samples.count)).squareRoot()
        self.peak = peak
    }
}

/// Rejects recordings that cannot contain a dictation, with the Rust app's thresholds
/// (`MIN_RECORDING_SECONDS`, `SILENCE_RMS_THRESHOLD`, `SILENCE_PEAK_THRESHOLD` in lib.rs).
///
/// With voice activity detection, a recording is silent only when the model and the energy
/// thresholds both find no speech in it. Losing a whispered dictation is worse than decoding
/// some background noise, so when the model hears nothing but the energy thresholds hear
/// sound, the recording is transcribed anyway and the disagreement is logged. When the model
/// didn't run (turned off, missing or failed), the energy thresholds decide alone, as before.
public enum RecordingGate {
    public static let minimumSeconds = 0.35
    public static let silenceRMS: Float = 0.001
    public static let silencePeak: Float = 0.008

    public enum Verdict: Equatable, Sendable {
        case accept
        case tooShort
        case silent
    }

    public static func evaluate(_ stats: AudioStats, speech: VoiceActivity? = nil) -> Verdict {
        if stats.durationSeconds < minimumSeconds { return .tooShort }
        let energySilent = isEnergySilent(stats)
        guard let speech, !speech.hasSpeech else { return speech == nil && energySilent ? .silent : .accept }
        if !energySilent {
            voiceActivityLog.notice("The model heard no speech in \(stats.durationSeconds, format: .fixed(precision: 1)) s of audio that the energy thresholds say holds sound, so it is transcribed anyway")
            return .accept
        }
        return .silent
    }

    /// True when the energy thresholds hear nothing: the old gate on its own.
    public static func isEnergySilent(_ stats: AudioStats) -> Bool {
        stats.rms < silenceRMS && stats.peak < silencePeak
    }
}

public enum PCM {
    /// Float [-1, 1] → Int16, clamped (wire format for the host).
    public static func int16(from samples: [Float], gain: Float = 1) -> [Int16] {
        samples.map { s in
            let v = max(-1, min(1, s * gain))
            return Int16((v * 32767).rounded())
        }
    }
}
