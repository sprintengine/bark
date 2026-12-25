package ie.fairspoken.android

import java.net.InetAddress
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class HostAddressTest {
    @Test fun aNameIsTriedOnBarksPortFirst() {
        assertEquals(listOf("http://mac-mini:48173", "http://mac-mini"), HostAddress.candidates(" mac-mini "))
        assertEquals(
            listOf("http://mac-mini.tail1234.ts.net:48173", "https://mac-mini.tail1234.ts.net", "http://mac-mini.tail1234.ts.net"),
            HostAddress.candidates("mac-mini.tail1234.ts.net."))
    }

    @Test fun aPortOrAUrlIsTakenAsTyped() {
        assertEquals(listOf("http://mac-mini:9000"), HostAddress.candidates("mac-mini:9000"))
        assertEquals(listOf("https://mac-mini.tail1234.ts.net"), HostAddress.candidates("https://mac-mini.tail1234.ts.net/"))
    }

    @Test fun whatIsNoAddressGivesNothing() {
        for (typed in listOf("", "  ", "my mac", "ftp://mac-mini")) assertTrue(typed, HostAddress.candidates(typed).isEmpty())
    }

    @Test fun onlyTailscalesAddressesCount() {
        for (yes in listOf("100.64.0.1", "100.127.255.254", "fd7a:115c:a1e0::1")) assertTrue(yes, HostAddress.isTailnet(InetAddress.getByName(yes)))
        for (no in listOf("100.63.0.1", "100.128.0.1", "192.168.1.4", "127.0.0.1", "fd00::1")) assertFalse(no, HostAddress.isTailnet(InetAddress.getByName(no)))
    }
}
