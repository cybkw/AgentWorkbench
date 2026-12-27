package cn.awok.mobile

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.security.SecureRandom

class ProtocolTest {
    private val random = SecureRandom()
    private fun hex(n: Int) = List(n) { random.nextInt(16).toString(16) }.joinToString("")
    private fun uri(host: String, port: Int = 47001, code: Int = 32, pin: Int = 64) =
        "awok://pair?host=$host&port=$port&pin=${hex(pin)}&code=${hex(code)}"

    @Test fun pairingAllowsPrivateAddressesAndTailscaleOnly() {
        for (host in listOf("192.168.1.7", "10.0.2.2", "172.16.0.5", "172.31.255.1",
            "100.64.0.1", "100.127.255.254")) {
            assertEquals(host, Pairing.parse(uri(host))?.host)
        }
        for (host in listOf("8.8.8.8", "0.0.0.0", "127.0.0.1", "172.32.0.1", "100.63.1.1",
            "100.128.0.1", "10.0.00.1", "10.0.256.1", "10.a", "10.1.1.1@host", "host")) {
            assertNull(Pairing.parse(uri(host)))
        }
    }

    @Test fun invalidPairingFieldsFailClosed() {
        val host = "10.0.0.1"
        for (item in listOf(uri(host, 0), uri(host, 65536), uri(host, code = 31),
            uri(host, pin = 63), uri(host) + "&host=$host", uri(host) + "#extra", "",
            uri(host).replace("awok://", "http://"), uri(host).replace("pair?", "a@pair?"))) {
            assertNull(Pairing.parse(item))
        }
    }

    @Test fun onlySingleLinePromptsUnderByteLimit() {
        assertTrue(validTask("继续 🦀"))
        assertTrue(validTask("a".repeat(4096)))
        assertTrue(validTask("中".repeat(1365)))
        for (input in listOf("中".repeat(1366), "", "  ", " !command", "/exit", ">run",
            "a\nb", "a\rb", "a\tb", "a\u2028b", "a\u2029b", "a\u001bb")) {
            assertFalse(validTask(input))
        }
    }

    private val ready = Session(7L, "演示", "检查进度", "Codex", "A", "ready", "6")

    @Test fun actionsBoundToStatusAndRevision() {
        val send = command(ready, "继续")
        assertEquals("send", send.getString("type"))
        assertEquals(7L, send.getLong("id"))
        assertEquals("6", send.getString("revision"))
        assertNotEquals(send.getString("requestId"), command(ready, "继续").getString("requestId"))
        assertFalse(send.has("key"))
        val blocked = ready.copy(status = "blocked")
        val working = ready.copy(status = "working")
        for (key in listOf("up", "down", "esc", "enter")) {
            assertEquals(key, command(blocked, key = key).getString("key"))
            assertFalse(working.allows(key))
            assertFalse(ready.allows(key))
        }
        assertTrue(working.allows("interrupt"))
        assertFalse(blocked.allows("interrupt"))
        assertFalse(ready.copy(status = "unknown").allows(null))
        assertThrows(IllegalArgumentException::class.java) { command(ready.copy(revision = ""), "继续") }
        assertThrows(IllegalArgumentException::class.java) { command(ready, "/exit") }
        assertThrows(IllegalArgumentException::class.java) { command(working, "继续") }
        assertThrows(IllegalArgumentException::class.java) { command(blocked, key = "other") }
    }

    @Test fun snapshotParsesSelectionAndMissingAccount() {
        val json = JSONObject("""{"type":"state","id":7,"screen":"进度 50%",
            "sessions":[{"id":7,"project":"演示","name":"检查进度","agent":"Codex",
            "account":null,"status":"ready","revision":"6"}]}""")
        val snapshot = Snapshot.parse(json)
        assertEquals(ready.copy(account = ""), snapshot.sessions.single())
        assertEquals(7L, snapshot.id)
        assertEquals("进度 50%", snapshot.screen)
        assertNull(Snapshot.parse(json.put("id", JSONObject.NULL)).id)
    }

    @Test fun onlyABooleanCapabilityAuthorizesWorkingText() {
        val json = JSONObject("""{"type":"state","id":7,"screen":"测试",
            "sessions":[{"id":7,"project":"演示","name":"检查进度","agent":"Codex",
            "status":"working","revision":"6"}]}""")
        val row = json.getJSONArray("sessions").getJSONObject(0)
        for (flag in listOf(false, "true", 1, JSONObject.NULL, true)) {
            row.put("canFollowUp", flag)
            val session = Snapshot.parse(json).sessions.single()
            assertEquals(flag == true, session.allows(null))
            assertEquals("key", command(session, key = "interrupt").getString("type"))
        }
        val capable = Snapshot.parse(json).sessions.single()
        assertEquals("followup", command(capable, "继续").getString("type"))
        assertEquals("send", command(capable.copy(status = "ready"), "继续").getString("type"))
        for (status in listOf("blocked", "busy", "unknown")) {
            assertFalse(capable.copy(status = status).allows(null))
        }
        assertThrows(IllegalArgumentException::class.java) { command(capable, "一\n二") }
    }
}
