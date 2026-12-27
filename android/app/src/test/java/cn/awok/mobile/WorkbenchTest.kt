package cn.awok.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestCoroutineScheduler
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import java.io.IOException
import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.SocketTimeoutException
import java.security.cert.CertificateException
import java.security.cert.CertificateExpiredException
import java.util.UUID
import javax.net.ssl.SSLHandshakeException

@OptIn(ExperimentalCoroutinesApi::class)
class WorkbenchTest {
    private class Transport : WebSocket.Factory {
        val sent = mutableListOf<String>()
        val commands = mutableListOf<JSONObject>()
        private lateinit var requestId: String
        lateinit var socket: WebSocket
        lateinit var listener: WebSocketListener

        override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket {
            this.listener = listener
            socket = object : WebSocket {
                override fun request() = request
                override fun queueSize() = 0L
                override fun send(text: String): Boolean {
                    val frame = JSONObject(text)
                    sent.add(frame.getString("type"))
                    if (frame.has("requestId")) {
                        requestId = frame.getString("requestId")
                        commands.add(frame)
                    }
                    return true
                }
                override fun send(bytes: ByteString) = error("unexpected binary frame")
                override fun close(code: Int, reason: String?) = true
                override fun cancel() {}
            }
            return socket
        }

        fun open() {
            val response = Response.Builder().request(socket.request()).code(101)
                .protocol(Protocol.HTTP_1_1).message("Switching Protocols").build()
            listener.onOpen(socket, response)
        }

        fun reply(json: String) = listener.onMessage(socket, json)

        fun result(ok: Boolean = true) {
            val message = if (ok) "已提交" else "追问失败，请核对终端"
            reply("""{"type":"result","requestId":"$requestId","ok":$ok,"message":"$message"}""")
        }

        fun state(revision: String, status: String = "ready", canFollowUp: Boolean? = null) {
            val id = if (revision.isEmpty()) "null" else "7"
            val permission = canFollowUp?.let { ""","canFollowUp":$it""" }.orEmpty()
            reply("""{"type":"state","id":$id,"screen":"终端",
               "sessions":[{"id":7,"project":"项目","name":"测试","agent":"Codex",
               "status":"$status","revision":"$revision"$permission},
               {"id":8,"project":"项目","name":"审批","agent":"Claude Code",
               "status":"blocked","revision":""}]}""")
        }
    }

    private val clock = TestCoroutineScheduler()
    private val ws = Transport()
    private lateinit var model: Workbench
    private val selected get() = model.ui.value.current!!

    private fun scan(host: String = "100.64.0.7") {
        val random = UUID.randomUUID().toString().replace("-", "")
        model.pair("awok://pair?host=$host&port=9443&pin=$random$random&code=$random")
    }

    @Before fun connected() {
        Dispatchers.setMain(UnconfinedTestDispatcher(clock))
        model = Workbench({ ws }, { clock.currentTime })
        model.active(true)
        val random = UUID.randomUUID().toString().replace("-", "")
        model.pair("awok://pair?host=10.0.2.2&port=9443&pin=$random$random&code=$random")
        ws.open()
        ws.reply("""{"type":"pending","digits":"123456"}""")
        assertFalse(model.ui.value.paired)
        ws.reply("""{"type":"paired","token":"$random"}""")
        ws.state("")
        model.select(7)
        ws.state("1")
        assertEquals(listOf("pair", "state", "state"), ws.sent)
    }

    @After fun close() {
        model.disconnect()
        Dispatchers.resetMain()
    }

    @Test fun scanBeforeOnStartConnectsExactlyOnceOnReturn() {
        model.active(false)
        val old = ws.socket
        scan()
        assertSame(old, ws.socket)
        model.active(true)
        val pairing = ws.socket
        assertNotSame(old, pairing)
        assertEquals("100.64.0.7", pairing.request().url.host)
        model.active(true)
        assertSame(pairing, ws.socket)
        ws.open()
        assertEquals(2, ws.sent.count { it == "pair" })
        ws.reply("""{"type":"pending","digits":"012345"}""")
        assertEquals("012345", model.ui.value.digits)
    }

    @Test fun cancelledDeferredScanNeverConnects() {
        model.active(false)
        val old = ws.socket
        scan()
        model.disconnect()
        model.active(true)
        assertSame(old, ws.socket)
    }

    @Test fun unreachableNetworkDistinguishesTailnetAndLocalTargets() {
        for (host in listOf("100.64.0.0", "100.127.255.255", "172.18.0.1", "192.168.1.4")) {
            scan(host)
            ws.listener.onFailure(ws.socket, NoRouteToHostException("internal"), null)
            val message = model.ui.value.notice
            assertTrue(message.contains("不可达"))
            assertTrue(message.contains("$host:9443"))
            assertTrue(message.contains(if (host.startsWith("100.")) "同一 Tailscale 网络" else "同一局域网"))
            assertFalse(message.contains("internal"))
        }
    }

    @Test fun failuresKeepDistinctCausesAndDoNotExposeDetails() {
        for ((error, hint) in listOf(
            SocketTimeoutException("internal") to "超时",
            ConnectException("internal") to "拒绝",
            SSLHandshakeException("internal").apply { initCause(CertificateException()) } to "证书不匹配",
            CertificateExpiredException("internal") to "有效期",
            SSLHandshakeException("internal") to "加密握手"
        )) {
            scan()
            ws.listener.onFailure(ws.socket, error, null)
            assertTrue(model.ui.value.notice.contains(hint))
            assertFalse(model.ui.value.notice.contains("internal"))
        }
    }

    @Test fun authFailureAndInitialTimeoutAreDifferent() {
        scan()
        ws.open()
        ws.reply("""{"type":"error","message":"internal"}""")
        assertTrue(model.ui.value.notice.contains("认证失败"))
        assertFalse(model.ui.value.notice.contains("internal"))
        scan()
        clock.advanceTimeBy(12_001)
        assertTrue(model.ui.value.notice.contains("超时"))
        assertTrue(model.ui.value.notice.contains("Tailscale"))
        assertFalse(model.ui.value.paired)
    }

    @Test fun serializesPollAndCommandAndRejectsDoubleTap() {
        clock.advanceTimeBy(1001)
        assertTrue(model.act(selected, "继续"))
        assertEquals("state", ws.sent.last())
        assertFalse(model.act(selected, "继续"))
        ws.state("1")
        assertEquals("send", ws.sent.last())
        clock.advanceTimeBy(3000)
        assertEquals("send", ws.sent.last())
        assertEquals(1, ws.sent.count { it == "send" })
    }

    @Test fun changedRevisionDropsQueuedCommand() {
        clock.advanceTimeBy(1001)
        assertTrue(model.act(selected, "继续"))
        ws.state("2")
        assertTrue(model.ui.value.problem)
        assertFalse(model.ui.value.sending)
        assertFalse(ws.sent.contains("send"))
    }

    @Test fun completedReceiptIsClearedWhenSessionChanges() {
        assertTrue(model.act(selected, "继续"))
        ws.result()
        assertTrue(model.ui.value.notice.contains("已提交"))
        model.select(null)
        assertEquals("", model.ui.value.notice)
        model.select(8)
        assertEquals("", model.ui.value.notice)
    }

    @Test fun delayedReceiptNamesOriginalSession() {
        assertTrue(model.act(selected, "继续"))
        model.select(8)
        ws.result()
        assertEquals(8L, selected.id)
        assertTrue(model.ui.value.notice.startsWith("#7 "))
        assertTrue(model.ui.value.notice.contains("已提交"))
    }

    @Test fun lostReceiptNamesOriginalSession() {
        assertTrue(model.act(selected, "继续"))
        model.select(8)
        ws.listener.onFailure(ws.socket, IOException(), null)
        assertTrue(model.ui.value.notice.startsWith("#7 "))
        assertTrue(model.ui.value.notice.contains("未收到回执"))
    }

    @Test fun reconnectDoesNotRepeatCommandOrAcceptOldSocketEvents() {
        assertTrue(model.act(selected, "继续"))
        val old = ws.socket
        val oldListener = ws.listener
        oldListener.onFailure(old, IOException(), null)
        assertFalse(model.ui.value.online)
        assertTrue(model.ui.value.notice.contains("未自动重发"))
        clock.advanceTimeBy(1001)
        ws.open()
        assertEquals("auth", ws.sent.last())
        ws.reply("""{"type":"ready"}""")
        oldListener.onMessage(old, """{"type":"error","message":"过期"}""")
        ws.state("3")
        assertTrue(model.ui.value.online)
        assertEquals(1, ws.sent.count { it == "send" })
        assertEquals("3", selected.revision)
    }

    @Test fun backgroundDropsQueuedCommandAndStopsPolling() {
        clock.advanceTimeBy(1001)
        assertTrue(model.act(selected, "继续"))
        model.active(false)
        val count = ws.sent.size
        clock.advanceTimeBy(30_000)
        assertEquals(count, ws.sent.size)
        model.active(true)
        ws.open()
        ws.reply("""{"type":"ready"}""")
        ws.state("1")
        assertFalse(ws.sent.contains("send"))
        assertTrue(model.ui.value.online)
    }

    private fun working(allowed: Boolean? = true) {
        clock.advanceTimeBy(1001)
        ws.state("2", "working", allowed)
    }

    @Test fun followUpsRequireAnAckAndFreshSnapshotBetweenMessages() {
        working()
        assertTrue(model.act(selected, "第一问"))
        assertFalse(model.act(selected, "第一问"))
        assertFalse(model.act(selected, "第二问"))
        assertEquals("followup", ws.sent.last())
        ws.result()
        assertEquals("终端", model.ui.value.screen)
        assertFalse(model.act(selected, "第二问"))
        ws.state("3", "working", true)
        assertEquals(1, ws.commands.size)
        assertTrue(model.act(selected, "第二问"))
        ws.result()
        ws.state("4", "ready")
        assertEquals(listOf("followup", "followup"), ws.commands.map { it.getString("type") })
        assertEquals(listOf("第一问", "第二问"), ws.commands.map { it.getString("text") })
        assertEquals(listOf("2", "3"), ws.commands.map { it.getString("revision") })
        assertNotEquals(ws.commands[0].getString("requestId"), ws.commands[1].getString("requestId"))
        assertTrue(ws.commands.all { it.getLong("id") == 7L })
        assertTrue(model.act(selected, "新任务"))
        assertEquals("send", ws.sent.last())
    }

    @Test fun oldHostAndUnsupportedWorkingKeepOnlyInterrupt() {
        working(null)
        assertFalse(model.act(selected, "追问"))
        working(false)
        assertFalse(model.act(selected, "追问"))
        assertTrue(model.act(selected, key = "interrupt"))
        assertEquals("key", ws.sent.last())
    }

    @Test fun followUpIsCancelledIfPermissionDisappearsDuringPoll() {
        working()
        clock.advanceTimeBy(1001)
        assertTrue(model.act(selected, "测试"))
        ws.state("2", "working", false)
        assertTrue(model.ui.value.problem)
        assertTrue(ws.commands.isEmpty())
        clock.advanceTimeBy(1001)
        ws.state("3", "blocked", true)
        assertFalse(model.act(selected, "不可发送"))
        assertTrue(model.act(selected, key = "down"))
        assertEquals("key", ws.sent.last())
    }

    @Test fun rejectedFollowUpExplainsFailureAndNeverRetries() {
        working()
        assertTrue(model.act(selected, "测试"))
        ws.result(false)
        assertTrue(model.ui.value.problem)
        assertTrue(model.ui.value.notice.contains("追问失败"))
        ws.state("3", "working", true)
        clock.advanceTimeBy(1001)
        ws.state("4", "working", true)
        assertEquals(1, ws.commands.size)
    }

    @Test fun lostFollowUpIsNotReplayedAfterReconnectingOrSwitchingSessions() {
        working()
        assertTrue(model.act(selected, "测试"))
        model.select(8)
        ws.listener.onFailure(ws.socket, IOException(), null)
        assertTrue(model.ui.value.notice.startsWith("#7 "))
        clock.advanceTimeBy(1001)
        ws.open()
        ws.reply("""{"type":"ready"}""")
        ws.state("3", "working", true)
        assertEquals(1, ws.commands.size)
        assertNull(model.ui.value.screen)
    }

    @Test fun switchingBeforeThePollReturnsCancelsTheFollowUp() {
        working()
        clock.advanceTimeBy(1001)
        val original = selected
        assertTrue(model.act(original, "追问"))
        model.select(8)
        ws.state("2", "working", true)
        assertTrue(ws.commands.isEmpty())
        assertTrue(model.ui.value.notice.startsWith("#7 "))
        assertEquals(8L, selected.id)
        assertNull(model.ui.value.screen)
        assertFalse(model.act(original, "追问"))
    }

    @Test fun aMismatchedReceiptDoesNotPermitTheNextFollowUp() {
        working()
        assertTrue(model.act(selected, "追问"))
        ws.reply("""{"type":"result","requestId":"stale","ok":true,"message":"过期回执"}""")
        assertTrue(model.ui.value.sending)
        assertFalse(model.act(selected, "再次追问"))
        assertEquals(1, ws.commands.size)
        ws.result()
        assertFalse(model.ui.value.canAct)
        ws.state("3", "working", true)
        assertTrue(model.ui.value.canAct)
    }
}
