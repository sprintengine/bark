package ie.fairspoken.android

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread
import kotlin.math.abs

/** What was recorded: 16 kHz mono PCM16. It is silent when every sample was zero, as when Android withholds the microphone. */
class Recording(val pcm: ByteArray, val silent: Boolean)

/**
 * Records until [stop]. [onLevel] hears how loud the voice is, from 0 to 1,
 * and [onFull] that the longest recording was reached. Both are called on the
 * recording thread.
 */
class Recorder(private val onLevel: (Float) -> Unit, private val onFull: () -> Unit) {
    private val pcm = ByteArrayOutputStream()
    private var peak = 0
    @Volatile private var recording = true
    private val worker: Thread

    init {
        val audio = open()
        worker = thread(name = "bark-recorder") { record(audio) }
    }

    /** The caller has checked the permission. Throws IllegalStateException when the microphone cannot be opened. */
    @SuppressLint("MissingPermission")
    private fun open(): AudioRecord {
        val smallest = AudioRecord.getMinBufferSize(
            BarkHost.SAMPLE_RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val audio = AudioRecord(
            MediaRecorder.AudioSource.VOICE_RECOGNITION, BarkHost.SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(smallest, BarkHost.SAMPLE_RATE))
        try {
            check(audio.state == AudioRecord.STATE_INITIALIZED)
            audio.startRecording()
            check(audio.recordingState == AudioRecord.RECORDSTATE_RECORDING)
        } catch (error: IllegalStateException) {
            audio.release()
            throw error
        }
        return audio
    }

    private fun record(audio: AudioRecord) {
        val piece = ShortArray(BarkHost.SAMPLE_RATE / 20)
        val bytes = ByteBuffer.allocate(piece.size * 2).order(ByteOrder.LITTLE_ENDIAN)
        try {
            while (recording) {
                val count = audio.read(piece, 0, piece.size)
                if (count <= 0) break
                bytes.clear()
                var loudest = 0
                for (index in 0 until count) {
                    bytes.putShort(piece[index])
                    loudest = maxOf(loudest, abs(piece[index].toInt()))
                }
                pcm.write(bytes.array(), 0, count * 2)
                peak = maxOf(peak, loudest)
                onLevel((loudest / 12_000f).coerceAtMost(1f))
                if (pcm.size() >= MAX_BYTES) {
                    onFull()
                    break
                }
            }
        } finally {
            audio.release()
        }
    }

    fun stop(): Recording {
        recording = false
        worker.join()
        return Recording(pcm.toByteArray(), silent = peak == 0)
    }

    private companion object {
        /** A server takes at most ten minutes. */
        const val MAX_BYTES = 598 * BarkHost.SAMPLE_RATE * 2
    }
}
