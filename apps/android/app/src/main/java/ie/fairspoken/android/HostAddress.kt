package ie.fairspoken.android

import java.net.InetAddress
import java.net.URI
import java.net.URISyntaxException

/** Where a Bark server may be, from what the person typed. */
object HostAddress {
    const val DEFAULT_PORT = 48173

    /**
     * The addresses to try, in order, for a machine name such as `mac-mini`,
     * a name and port such as `mac-mini:9000`, or a URL. Empty when the text
     * is none of these.
     */
    fun candidates(typed: String): List<String> {
        val text = typed.trim().trimEnd('/', '.')
        if (text.isEmpty()) return emptyList()
        val hasScheme = "://" in text
        val uri = try {
            URI(if (hasScheme) text else "http://$text")
        } catch (_: URISyntaxException) {
            return emptyList()
        }
        val host = uri.host ?: return emptyList()
        if (hasScheme) {
            val scheme = uri.scheme.lowercase()
            if (scheme != "http" && scheme != "https") return emptyList()
            return listOf("$scheme://$host" + if (uri.port > 0) ":${uri.port}" else "")
        }
        if (uri.port > 0) return listOf("http://$host:${uri.port}")
        val direct = "http://$host:$DEFAULT_PORT"
        // The certificates of `tailscale serve` cover only the full name.
        return if (host.endsWith(".ts.net")) listOf(direct, "https://$host", "http://$host")
        else listOf(direct, "http://$host")
    }

    /** Whether an address is one that Tailscale gives out: 100.64.0.0/10 or fd7a:115c:a1e0::/48. */
    fun isTailnet(address: InetAddress): Boolean {
        val bytes = address.address.map { it.toInt() and 0xff }
        return when (bytes.size) {
            4 -> bytes[0] == 100 && bytes[1] in 64..127
            16 -> bytes.take(6) == listOf(0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0)
            else -> false
        }
    }
}
