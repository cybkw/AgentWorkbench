package cn.awok.mobile

import android.os.SystemClock
import android.system.ErrnoException
import android.system.OsConstants
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONObject
import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.Proxy
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.CertificateExpiredException
import java.security.cert.CertificateNotYetValidException
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLException
import javax.net.ssl.SSLPeerUnverifiedException
import javax.net.ssl.X509TrustManager

// The certificate presented by this private host is the sole trust anchor for
// this pairing. OkHttp also checks the IP address against the certificate SAN.
private class PinnedCertificate(hex: String) : X509TrustManager {
    private val pin = hex.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
    override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
        val leaf = chain.firstOrNull() ?: throw CertificateException()
        leaf.checkValidity()
        val actual = MessageDigest.getInstance("SHA-256").digest(leaf.encoded)
        if (!MessageDigest.isEqual(pin, actual)) throw CertificateException()
    }
    override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) {
        throw CertificateException()
    }
    override fun getAcceptedIssuers() = emptyArray<X509Certificate>()
}

private fun pinnedClient(pin: String): OkHttpClient {
    val trust = PinnedCertificate(pin)
    val tls = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), null) }
    return OkHttpClient.Builder()
        .proxy(Proxy.NO_PROXY)
        .sslSocketFactory(tls.socketFactory, trust)
        .followRedirects(false)
        .followSslRedirects(false)
        .retryOnConnectionFailure(false)
        .connectTimeout(8, TimeUnit.SECONDS)
        .pingInterval(12, TimeUnit.SECONDS)
        .build()
}

internal data class WorkbenchState(
    val host: String = "",
    val tailscaleAddress: Boolean = false,
    val connectionIssue: String = "",
    val digits: String = "",
    val paired: Boolean = false,
    val online: Boolean = false,
    val sessions: List<Session> = emptyList(),
    val selected: Long? = null,
    val screen: String? = null,
    val refreshing: Boolean = false,
    val sendingTo: Long? = null,
    val notice: String = "",
    val problem: Boolean = false
) {
    val current get() = sessions.firstOrNull { it.id == selected }
    val sending get() = sendingTo != null
    val canAct get() = online && !sending && !refreshing && screen != null &&
        !current?.revision.isNullOrBlank()
    val addressLabel get() = if (tailscaleAddress) "Tailscale · $host" else host
    val networkAdvice get() = if (tailscaleAddress) {
        "请确认手机和电脑均已连接同一 Tailscale 网络，并允许访问此端口。"
    } else {
        "请确认两端在同一局域网，并在电脑选择手机可访问的地址。"
    }
    fun noticeFor(id: Long?) = if (selected == id || problem) notice else ""
}

// All protocol state transitions happen on the main dispatcher. Socket identity
// fences off callbacks from a previous connection, even when reconnecting rapidly.
internal class Workbench(
    private val newClient: (String) -> WebSocket.Factory = ::pinnedClient,
    private val nowMillis: () -> Long = SystemClock::elapsedRealtime
) : ViewModel() {
    private val state = MutableStateFlow(WorkbenchState())
    val ui = state.asStateFlow()
    private var current: WorkbenchState
        get() = state.value
        set(value) { state.value = value }
    private var foreground = false
    private var client: WebSocket.Factory? = null
    private var socket: WebSocket? = null
    private var token: String? = null
    private var deferredCode: String? = null
    private var loop: Job? = null
    private var attempts = 0
    private var pollStarted: Long? = null
    private var requestedSession: Long? = null
    private var sentAt = 0L
    private var inFlight: String? = null
    private var pendingCheck: Pair<Session, JSONObject>? = null
    private var authenticated = false

    fun pair(value: String) {
        val target = Pairing.parse(value)
            ?: return disconnect("配对串无效，请使用电脑上显示的局域网或 Tailscale 地址。")
        disconnect()
        client = newClient(target.fingerprint)
        current = WorkbenchState(host = "${target.host}:${target.port}", tailscaleAddress = target.tailscaleAddress)
        // A scanner activity may deliver its result before this activity starts.
        // Keep only an unconsumed code and never retry it after a connection attempt.
        deferredCode = target.code
        if (foreground) connect()
    }

    fun active(visible: Boolean) {
        foreground = visible
        if (visible) {
            if (socket == null && (deferredCode != null || token != null)) connect()
        } else {
            if (token == null && socket != null) disconnect("配对已中断，请在电脑重新开启配对并扫码。")
            else stop()
        }
    }

    private fun connect() {
        if (!foreground || socket != null) return
        val code = deferredCode
        deferredCode = null
        val request = Request.Builder().url("wss://${current.host}/v1/events").build()
        socket = client!!.newWebSocket(request, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                onCurrent(webSocket) {
                    if (code != null) {
                        send(JSONObject().put("type", "pair").put("code", code))
                    } else {
                        send(JSONObject().put("type", "auth").put("token", token))
                    }
                }
            }
            override fun onMessage(webSocket: WebSocket, text: String) {
                onCurrent(webSocket) {
                    runCatching { receive(JSONObject(text)) }.onFailure {
                        disconnect("响应格式不兼容，请检查电脑端版本。")
                    }
                }
            }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                onCurrent(webSocket) { failed(t, response?.code) }
            }
            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                onCurrent(webSocket) { retry() }
            }
        })
        loop?.cancel()
        loop = viewModelScope.launch {
            delay(12_000)
            if (!authenticated && current.digits.isEmpty()) retry("握手超时。${current.networkAdvice}")
        }
    }

    private fun failed(error: Throwable, status: Int?) {
        // Only fixed descriptions reach the UI. Transport exceptions can include
        // remote-controlled response text and must not be displayed or logged.
        val causes = generateSequence(error) { it.cause }.take(12).toList()
        val errno = causes.filterIsInstance<ErrnoException>().firstOrNull()?.errno
        val target = current.addressLabel
        val advice = current.networkAdvice
        when {
            causes.any { it is CertificateExpiredException || it is CertificateNotYetValidException } ->
                disconnect("$target 证书超出有效期，请核对两端时间，并在电脑重新开启配对。")
            causes.any { it is CertificateException || it is SSLPeerUnverifiedException } ->
                disconnect("$target 电脑证书不匹配，请重新扫码。")
            status == 401 || status == 403 -> authFailed()
            status != null -> retry("未能建立 WebSocket 连接，请检查电脑端版本和端口。")
            causes.any { it is SocketTimeoutException } || errno != null && errno == OsConstants.ETIMEDOUT ->
                retry("连接超时。$advice")
            causes.any { it is NoRouteToHostException } ||
                errno != null && (errno == OsConstants.ENETUNREACH || errno == OsConstants.EHOSTUNREACH) ->
                retry("网络不可达。$advice")
            causes.any { it is ConnectException } ->
                retry("连接被拒绝，请核对电脑端的地址和监听端口。$advice")
            causes.any { it is SSLException } -> retry("加密握手失败，请检查电脑端版本和端口。")
            else -> retry()
        }
    }

    private fun authFailed() {
        disconnect("${current.addressLabel} 认证失败。配对已失效或未获批准，请在电脑重新开启配对。")
    }

    private fun onCurrent(ws: WebSocket, action: () -> Unit) {
        viewModelScope.launch { if (socket === ws) action() }
    }

    private fun receive(json: JSONObject) {
        when (json.getString("type")) {
            "pending" -> {
                check(!authenticated && token == null)
                val digits = json.getString("digits")
                require(digits.matches(Regex("[0-9]{6}")))
                current = current.copy(digits = digits)
                loop?.cancel()
                loop = viewModelScope.launch {
                    delay(90_000)
                    disconnect("电脑确认超时，请在电脑重新开启配对并扫码。")
                }
            }
            "paired", "ready" -> {
                check(!authenticated)
                if (json.getString("type") == "paired") {
                    check(token == null && current.digits.isNotEmpty())
                    token = json.getString("token").also { require(it.isNotBlank()) }
                }
                check(token != null)
                authenticated = true
                current = current.copy(digits = "", paired = true)
                loop?.cancel()
                loop = viewModelScope.launch {
                    while (authenticated) {
                        val now = nowMillis()
                        if ((pollStarted?.let { now - it > 8_000 } == true) ||
                            (inFlight != null && now - sentAt > 15_000)) {
                            retry("等待工作台响应超时。${current.networkAdvice}")
                            break
                        }
                        poll()
                        delay(1_000)
                    }
                }
            }
            "state" -> {
                check(authenticated)
                pollStarted = null
                attempts = 0
                val snapshot = Snapshot.parse(json)
                val selected = current.selected?.takeIf { id ->
                    snapshot.sessions.any { it.id == id } &&
                        (requestedSession != id || snapshot.id == id)
                }
                current = current.copy(
                    sessions = snapshot.sessions, selected = selected, online = true, connectionIssue = "",
                    notice = current.noticeFor(selected),
                    refreshing = false,
                    screen = snapshot.screen.takeIf {
                        selected != null && snapshot.id == selected && requestedSession == selected
                    }
                )
                pendingCheck?.let { (expected, frame) ->
                    pendingCheck = null
                    if (current.current == expected && current.screen != null) transmit(frame)
                    else current = current.copy(sendingTo = null, problem = true,
                        notice = "#${expected.id} 会话或画面已变化，操作未发送。")
                }
                if (current.selected != requestedSession) poll()
            }
            "result" -> {
                check(authenticated)
                if (json.getString("requestId") != inFlight) return
                inFlight = null
                // Keep the previous screen visible while awaiting a fresh
                // revision. No operation may reuse the one we just submitted.
                current = current.copy(sendingTo = null, refreshing = true,
                    notice = "#${current.sendingTo} ${json.getString("message")}",
                    problem = !json.getBoolean("ok"))
                poll()
            }
            "error" -> authFailed()
        }
    }

    private fun poll() {
        if (!authenticated || pollStarted != null || inFlight != null) return
        pollStarted = nowMillis()
        requestedSession = current.selected
        send(JSONObject().put("type", "state").put("id", requestedSession))
    }

    private fun send(frame: JSONObject) {
        if (socket?.send(frame.toString()) != true) retry()
    }

    fun select(id: Long?) {
        if (id != null && current.sessions.none { it.id == id }) return
        if (pendingCheck != null) {
            pendingCheck = null
            current = current.copy(sendingTo = null, problem = true,
                notice = "#${current.sendingTo} 已切换会话，操作未发送。")
        }
        current = current.copy(selected = id, screen = null, notice = current.noticeFor(id))
        poll()
    }

    fun act(session: Session, text: String = "", key: String? = null): Boolean {
        if (!current.canAct || current.current != session || !session.allows(key) ||
            key == null && !validTask(text)) return false
        val frame = command(session, text, key)
        current = current.copy(notice = "", sendingTo = session.id)
        // The host accepts exactly one outstanding request. If a poll is on the
        // wire, defer once and re-check the selection against its response.
        if (pollStarted == null) transmit(frame) else pendingCheck = session to frame
        return true
    }

    private fun transmit(frame: JSONObject) {
        sentAt = nowMillis()
        inFlight = frame.getString("requestId")
        send(frame)
    }

    fun dismissNotice() { current = current.copy(notice = "") }

    private fun stop() {
        loop?.cancel()
        socket?.cancel()
        socket = null
        authenticated = false
        pollStarted = null
        val warning = when {
            inFlight != null -> "#${current.sendingTo} 未收到回执，请核对终端。未自动重发。"
            pendingCheck != null -> "#${current.sendingTo} 连接已中断，操作未发送。"
            else -> null
        }
        pendingCheck = null
        inFlight = null
        current = current.copy(
            online = false, sendingTo = null, screen = null, refreshing = false,
            notice = warning ?: current.notice,
            problem = warning != null || current.problem
        )
    }

    private fun retry(reason: String = "连接中断。${current.networkAdvice}") {
        val message = "${current.addressLabel} $reason"
        stop()
        if (token == null) return disconnect(
            if (current.digits.isEmpty()) message else "$message 请在电脑重新开启配对。"
        )
        current = current.copy(connectionIssue = message)
        if (foreground) loop = viewModelScope.launch {
            delay(1_000L shl attempts.coerceAtMost(3))
            attempts++
            connect()
        }
    }

    fun disconnect(message: String = "") {
        stop()
        deferredCode = null
        token = null
        client = null
        attempts = 0
        current = WorkbenchState(notice = message, problem = message.isNotEmpty())
    }

    override fun onCleared() = disconnect()
}
