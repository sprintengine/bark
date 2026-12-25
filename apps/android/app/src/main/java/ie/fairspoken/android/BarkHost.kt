package ie.fairspoken.android

import java.io.IOException
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.URL
import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.json.JSONException
import org.json.JSONObject

/** Something that went wrong, with the sentence that the person reads. */
class BarkException(val messageId: Int, cause: Throwable? = null) : IOException(cause)

/** A server that the phone is connected to. A server that needs no token has none. */
data class Pairing(val url: String, val token: String?, val name: String)

/** What a dictation says about the box that its words go into. */
data class Destination(
    val packageName: String?,
    val before: String?,
    val after: String?,
    val multiline: Boolean,
)

/**
 * The calls to a Bark server (src-tauri/src/host/PROTOCOL.md). They block, so
 * they never run on the main thread.
 */
class BarkHost(private val mayUsePlainHttp: (InetAddress) -> Boolean = HostAddress::isTailnet) {

    /** Finds the server that the person named and trades the pairing password for its token. */
    fun connect(typed: String, password: String, phoneName: String): Pairing {
        val candidates = HostAddress.candidates(typed)
        if (candidates.isEmpty()) throw BarkException(R.string.error_address)
        var failure = BarkException(R.string.error_not_found)
        for (url in candidates) {
            val hello = try {
                hello(url)
            } catch (error: BarkException) {
                if (error.messageId == R.string.error_not_tailnet) failure = error
                null
            } ?: continue
            if (hello.optInt("protocol") != PROTOCOL) throw BarkException(R.string.error_version)
            return pair(url, hello, password, phoneName)
        }
        throw failure
    }

    /** The server's own description, or null when what answers is not a Bark server. */
    private fun hello(url: String): JSONObject? {
        val answer = request(url, "/v1/hello", null, null, HELLO_TIMEOUT_MS)
        val body = answer.json ?: return null
        return body.takeIf { answer.status == 200 && it.optString("service") == "fairspoken-host" }
    }

    private fun pair(url: String, hello: JSONObject, password: String, phoneName: String): Pairing {
        val name = hello.optString("name")
        when (hello.optString("auth")) {
            "none" -> return Pairing(url, null, name)
            "token" -> throw BarkException(R.string.error_no_password)
        }
        val body = JSONObject().put("password", password).put("clientName", phoneName)
        val answer = request(url, "/v1/pair", null, listOf(body.toString().toByteArray()), ANSWER_TIMEOUT_MS)
        return when (answer.status) {
            200 -> Pairing(url, answer.json?.optString("token")?.takeIf { it.isNotEmpty() && it != "null" }, name)
            401 -> throw BarkException(R.string.error_wrong_password)
            404 -> throw BarkException(R.string.error_no_password)
            429 -> throw BarkException(R.string.error_too_many_attempts)
            else -> throw BarkException(R.string.error_unreachable)
        }
    }

    /** The finished text of a recording of 16 kHz mono PCM16. Empty when no words were heard. */
    fun transcribe(pairing: Pairing, pcm: ByteArray, language: String, destination: Destination): String {
        val body = listOf(requestFrame(options(language, destination)), wavHeader(pcm.size), pcm)
        val answer = request(pairing.url, "/v1/transcriptions", pairing.token, body, TRANSCRIBE_TIMEOUT_MS)
        return when (answer.status) {
            200 -> answer.json?.optString("text") ?: throw BarkException(R.string.error_failed)
            401 -> throw BarkException(R.string.error_unauthorized)
            413 -> throw BarkException(R.string.error_too_long)
            429, 503 -> throw BarkException(R.string.error_busy)
            else -> throw BarkException(R.string.error_failed)
        }
    }

    private class Answer(val status: Int, val json: JSONObject?)

    private fun request(url: String, path: String, token: String?, body: List<ByteArray>?, timeoutMs: Int): Answer {
        val address = URL(url + path)
        try {
            // Without this, a phone whose Tailscale is off could hand its token
            // and the recording to whatever answers to that name on a café's Wi-Fi.
            if (address.protocol == "http" && !InetAddress.getAllByName(address.host).all(mayUsePlainHttp))
                throw BarkException(R.string.error_not_tailnet)
            val connection = address.openConnection() as HttpURLConnection
            try {
                connection.connectTimeout = CONNECT_TIMEOUT_MS
                connection.readTimeout = timeoutMs
                connection.instanceFollowRedirects = false
                if (token != null) connection.setRequestProperty("Authorization", "Bearer $token")
                if (body != null) {
                    connection.requestMethod = "POST"
                    connection.doOutput = true
                    connection.setRequestProperty("Content-Type", "application/octet-stream")
                    connection.setFixedLengthStreamingMode(body.sumOf { it.size })
                    connection.outputStream.use { out -> body.forEach(out::write) }
                }
                val status = connection.responseCode
                val stream = if (status < 400) connection.inputStream else connection.errorStream
                val text = stream?.use { it.readBytes().toString(Charsets.UTF_8) }.orEmpty()
                val json = try {
                    JSONObject(text)
                } catch (_: JSONException) {
                    null
                }
                return Answer(status, json)
            } finally {
                connection.disconnect()
            }
        } catch (error: BarkException) {
            throw error
        } catch (error: IOException) {
            throw BarkException(R.string.error_unreachable, error)
        }
    }

    companion object {
        const val PROTOCOL = 2
        const val SAMPLE_RATE = 16_000
        private const val CONNECT_TIMEOUT_MS = 4_000
        private const val HELLO_TIMEOUT_MS = 4_000
        private const val ANSWER_TIMEOUT_MS = 10_000
        private const val TRANSCRIBE_TIMEOUT_MS = 120_000

        fun options(language: String, destination: Destination): JSONObject = JSONObject()
            .put("language", language)
            .put("multiline", destination.multiline)
            .apply {
                destination.packageName?.let { put("app", JSONObject().put("bundleId", it)) }
                destination.before?.let { put("textBefore", it) }
                destination.after?.let { put("textAfter", it) }
            }

        /** A zero that marks the frame, the length of the JSON, and the JSON. */
        fun requestFrame(options: JSONObject): ByteArray {
            val json = options.toString().toByteArray()
            return littleEndian(8 + json.size).putInt(0).putInt(json.size).put(json).array()
        }

        fun wavHeader(pcmBytes: Int): ByteArray = littleEndian(44)
            .put("RIFF".toByteArray()).putInt(36 + pcmBytes).put("WAVE".toByteArray())
            .put("fmt ".toByteArray()).putInt(16)
            .putShort(1).putShort(1).putInt(SAMPLE_RATE).putInt(SAMPLE_RATE * 2).putShort(2).putShort(16)
            .put("data".toByteArray()).putInt(pcmBytes)
            .array()

        private fun littleEndian(size: Int) = ByteBuffer.allocate(size).order(ByteOrder.LITTLE_ENDIAN)

        /** The text with a space in front when it would otherwise run into the word before the cursor. */
        fun spaced(text: String, before: String?): String {
            val last = before?.lastOrNull() ?: return text
            val first = text.firstOrNull() ?: return text
            val joins = last.isWhitespace() || last in "([{\"“‘/@#" || first.isWhitespace() || first in ",.;:!?)]}"
            return if (joins) text else " $text"
        }
    }
}
