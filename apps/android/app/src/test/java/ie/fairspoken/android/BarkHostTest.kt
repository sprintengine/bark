package ie.fairspoken.android

import java.io.DataInputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class BarkHostTest {
    private class Request(val line: String, val headers: Map<String, String>, val body: ByteArray)

    /** Answers one request after another with the given statuses and bodies, and keeps what it was sent. */
    private class FakeServer(vararg answers: Pair<Int, String>) : AutoCloseable {
        private val socket = ServerSocket(0, 10, InetAddress.getByName("127.0.0.1"))
        val url = "http://127.0.0.1:${socket.localPort}"
        val requests = mutableListOf<Request>()
        private val worker = thread(isDaemon = true) {
            for ((status, body) in answers) socket.accept().use { client ->
                val input = DataInputStream(client.getInputStream().buffered())
                @Suppress("DEPRECATION") fun line() = input.readLine().orEmpty()
                val first = line()
                val headers = generateSequence { line().ifEmpty { null } }
                    .associate { it.substringBefore(':').lowercase() to it.substringAfter(':').trim() }
                val sent = ByteArray(headers["content-length"]?.toInt() ?: 0).also(input::readFully)
                requests += Request(first, headers, sent)
                client.getOutputStream().write(
                    "HTTP/1.1 $status X\r\nContent-Length: ${body.toByteArray().size}\r\nConnection: close\r\n\r\n$body".toByteArray())
            }
        }

        override fun close() {
            worker.join(5_000)
            socket.close()
        }
    }

    private val host = BarkHost(mayUsePlainHttp = { true })
    private val nowhere = Destination(null, null, null, multiline = true)

    private fun hello(auth: String, protocol: Int = 2) =
        200 to """{"service":"fairspoken-host","protocol":$protocol,"name":"Studio Mac","auth":"$auth"}"""

    private fun expect(message: Int, call: () -> Unit) {
        try {
            call()
        } catch (error: BarkException) {
            assertEquals(message, error.messageId)
            return
        }
        fail("Nothing went wrong")
    }

    @Test fun pairingTradesThePasswordForTheToken() = FakeServer(
        hello("password"), 200 to """{"token":"secret","name":"Studio Mac"}""",
    ).use { server ->
        assertEquals(Pairing(server.url, "secret", "Studio Mac"), host.connect(server.url, "123456", "Phone"))
        val sent = JSONObject(server.requests[1].body.toString(Charsets.UTF_8))
        assertEquals("POST /v1/pair HTTP/1.1", server.requests[1].line)
        assertEquals("123456", sent.getString("password"))
        assertEquals("Phone", sent.getString("clientName"))
    }

    @Test fun pairingSaysWhatWentWrong() {
        FakeServer(hello("password"), 401 to "{}").use { expect(R.string.error_wrong_password) { host.connect(it.url, "x", "Phone") } }
        FakeServer(hello("password"), 429 to "{}").use { expect(R.string.error_too_many_attempts) { host.connect(it.url, "x", "Phone") } }
        FakeServer(hello("token")).use { expect(R.string.error_no_password) { host.connect(it.url, "x", "Phone") } }
        FakeServer(hello("password", protocol = 1)).use { expect(R.string.error_version) { host.connect(it.url, "x", "Phone") } }
        FakeServer(200 to "<html>").use { expect(R.string.error_not_found) { host.connect(it.url, "x", "Phone") } }
    }

    @Test fun plainHttpOutsideTheTailnetIsRefused() {
        val pairing = Pairing("http://127.0.0.1:1", "secret", "Studio Mac")
        expect(R.string.error_not_tailnet) { BarkHost().transcribe(pairing, ByteArray(2), "en", nowhere) }
    }

    @Test fun aRecordingIsARequestFrameAndAWavFile() = FakeServer(200 to """{"text":"Hello."}""").use { server ->
        val pcm = byteArrayOf(1, 2, 3, 4)
        val into = Destination("com.example.mail", "Hi", "", multiline = false)
        assertEquals("Hello.", host.transcribe(Pairing(server.url, "secret", ""), pcm, "en-IE", into))

        val request = server.requests.single()
        assertEquals("Bearer secret", request.headers["authorization"])
        val body = ByteBuffer.wrap(request.body).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(0, body.getInt())
        val options = JSONObject(ByteArray(body.getInt()).also(body::get).toString(Charsets.UTF_8))
        assertEquals("en-IE", options.getString("language"))
        assertEquals("com.example.mail", options.getJSONObject("app").getString("bundleId"))
        assertEquals("Hi", options.getString("textBefore"))
        assertEquals("", options.getString("textAfter"))
        assertEquals(false, options.getBoolean("multiline"))
        val wav = ByteArray(body.remaining()).also(body::get)
        assertEquals("RIFF", wav.copyOf(4).toString(Charsets.US_ASCII))
        assertEquals(48, wav.size)
        assertArrayEquals(pcm, wav.copyOfRange(44, 48))
    }

    @Test fun aFailedRecordingSaysWhy() {
        for ((status, message) in mapOf(
            401 to R.string.error_unauthorized, 413 to R.string.error_too_long, 429 to R.string.error_busy, 500 to R.string.error_failed,
        )) FakeServer(status to "{}").use { server ->
            expect(message) { host.transcribe(Pairing(server.url, null, ""), ByteArray(2), "en", nowhere) }
        }
    }

    @Test fun wordsAreSpacedFromTheWordBefore() {
        assertEquals(" there", BarkHost.spaced("there", "Hi"))
        assertEquals("there", BarkHost.spaced("there", "Hi "))
        assertEquals("there", BarkHost.spaced("there", "("))
        assertEquals(", there", BarkHost.spaced(", there", "Hi"))
        assertEquals("There", BarkHost.spaced("There", null))
        assertTrue(BarkHost.spaced("", "Hi").isEmpty())
    }
}
