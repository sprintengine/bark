package ie.fairspoken.android

import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test

/**
 * Pairs with a real Bark server and dictates to it. It runs only when
 * BARK_HOST_URL, BARK_HOST_PASSWORD and BARK_HOST_WAV (a 16 kHz mono PCM16
 * file that says "hello") are set.
 */
class RealHostTest {
    @Test fun dictates() {
        val url = System.getenv("BARK_HOST_URL").orEmpty()
        assumeTrue(url.isNotEmpty())
        val host = BarkHost(mayUsePlainHttp = { true })
        val pairing = host.connect(url, System.getenv("BARK_HOST_PASSWORD").orEmpty(), "Test phone")
        val wav = File(System.getenv("BARK_HOST_WAV")!!).readBytes()
        val data = String(wav, Charsets.ISO_8859_1).indexOf("data") + 8
        val text = host.transcribe(pairing, wav.copyOfRange(data, wav.size), "en-IE", Destination(null, "", "", true))
        println("The server wrote: $text")
        assertTrue(text, text.contains("hello", ignoreCase = true))
    }
}
