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
import java.util.UUID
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
    val canCreate: Boolean? = null,
    val fullAccess: Boolean? = null,
    val showLaunch: Boolean = false,
    val launchBusy: Boolean = false,
    val launchOptions: LaunchOptions? = null,
    val launchError: String = "",
    val creation: Creation? = null,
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
    val canAct get() = online && !sending && !launchBusy && !refreshing && screen != null &&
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

    // Share the single request slot with state polling. Only the first
    // createSession writes to the desktop. Recovery uses its UUID for reads.
    private var deferredLaunch: JSONObject? = null
    private var launchOnWire: JSONObject? = null

    fun openLaunch(): Boolean {
        if (current.selected != null || current.sending) return false
        if (current.creation != null) {
            current = current.copy(showLaunch = true)
            return true
        }
        if (!current.online || current.canCreate != true || current.launchBusy) return false
        current = current.copy(showLaunch = true, launchError = "", launchOptions = null)
        requestLaunch(JSONObject().put("type", "launchOptions"))
        return true
    }

    fun closeLaunch() {
        val unsent = deferredLaunch?.optString("type") == "createSession"
        deferredLaunch = null
        current = current.copy(showLaunch = false, launchOptions = null, launchError = "",
            creation = current.creation.takeUnless { unsent }, launchBusy = launchOnWire != null,
            notice = if (unsent) "已取消，创建请求未发送。" else current.notice)
    }

    fun dismissCreation() {
        if (current.launchBusy || current.creation?.status == "starting") return
        current = current.copy(showLaunch = false, creation = null)
    }

    fun createSession(projectId: String, agentId: String, accountId: String): Boolean {
        val options = current.launchOptions ?: return false
        if (!current.showLaunch || !current.online || current.launchBusy || current.creation != null ||
            current.canCreate != true || current.fullAccess != options.fullAccess) return false
        val project = options.projects.singleOrNull { it.id == projectId } ?: return false
        val agent = options.agents.singleOrNull { it.id == agentId } ?: return false
        val account = agent.accounts.singleOrNull { it.id == accountId }
        if (account == null && (agent.accounts.isNotEmpty() || accountId.isNotEmpty())) return false
        val request = UUID.randomUUID().toString()
        val summary = listOfNotNull(project.descriptor, agent.label, account?.label).joinToString(" · ")
        current = current.copy(creation = Creation(request, summary), launchError = "")
        requestLaunch(JSONObject().put("type", "createSession").put("requestId", request)
            .put("projectId", project.id).put("agentId", agent.id)
            .put("accountId", accountId).put("fullAccess", options.fullAccess))
        return true
    }

    fun refreshCreation() {
        val creation = current.creation ?: return
        if (!current.online || current.launchBusy || current.selected != null || current.sending) return
        requestLaunch(JSONObject().put("type", "createStatus").put("requestId", creation.requestId))
    }

    private fun requestLaunch(frame: JSONObject) {
        current = current.copy(launchBusy = true)
        deferredLaunch = frame
        poll()
    }

    private fun receiveOptions(json: JSONObject) {
        if (launchOnWire?.optString("type") != "launchOptions") return
        pollStarted = null
        launchOnWire = null
        current = current.copy(launchBusy = false)
        if (!current.showLaunch) return
        if (json.opt("ok") != true) {
            current = current.copy(launchError = json.optString("message", "无法获取启动选项。"))
            return
        }
        val options = LaunchOptions.parse(json)
        current = if (current.canCreate == true && options.fullAccess == current.fullAccess) {
            current.copy(launchOptions = options)
        } else current.copy(launchError = "电脑端权限已变化，请刷新。")
    }

    private fun receiveCreation(json: JSONObject) {
        val requestId = launchOnWire?.opt("requestId") as? String ?: return
        if (json.opt("requestId") != requestId) return
        pollStarted = null
        launchOnWire = null
        // The user can open a new terminal from the list before its status
        // reply arrives. Release the wire slot without restoring the wizard.
        val creation = current.creation
        if (creation == null || creation.requestId != requestId) {
            current = current.copy(launchBusy = false)
            poll()
            return
        }
        val id = (json.opt("id") as? Number)?.toString()?.toLongOrNull()?.takeIf { it > 0 }
        val phase = json.optString("status")
        val known = (json.opt("ok") == true || json.opt("ok") == false && phase == "failed") &&
            phase in listOf("starting", "ready", "attention", "failed") &&
            (phase != "ready" || id != null) &&
            (creation.id == null || id == null || creation.id == id)
        val next = creation.copy(
            status = if (known) phase else "unknown",
            id = if (known) id ?: creation.id else creation.id,
            message = json.optString("message", "")
        )
        current = current.copy(creation = next, launchBusy = false, launchOptions = null)
        // Do not start a tight state -> status -> state loop during startup.
        if (next.status != "starting" || current.selected != null) poll()
    }

    private fun afterSnapshot() {
        if (current.launchOptions != null &&
            (current.canCreate != true || current.launchOptions?.fullAccess != current.fullAccess)) {
            if (deferredLaunch?.optString("type") == "createSession") {
                deferredLaunch = null
                current = current.copy(creation = null, launchBusy = false)
            }
            current = current.copy(launchOptions = null, launchError = "电脑端权限已变化，未创建会话。")
        }
        val creation = current.creation
        when {
            deferredLaunch != null || current.selected != requestedSession -> poll()
            current.selected != null || creation == null -> return
            creation.status == "starting" -> refreshCreation()
            creation.status == "ready" && current.showLaunch && creation.id != null &&
                current.sessions.any { it.id == creation.id } -> select(creation.id)
        }
    }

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
                        val budget = if (launchOnWire != null) 15_000 else 8_000
                        if ((pollStarted?.let { now - it > budget } == true) ||
                            (inFlight != null && now - sentAt > 15_000)) {
                            retry("等待工作台响应超时。${current.networkAdvice}")
                            break
                        }
                        poll()
                        delay(1_000)
                    }
                }
            }
            "launchOptions" -> receiveOptions(json)
            "createStatus" -> receiveCreation(json)
            "state" -> {
                check(authenticated)
                if (pollStarted == null || launchOnWire != null) return
                pollStarted = null
                attempts = 0
                val snapshot = Snapshot.parse(json)
                val selected = current.selected?.takeIf { id ->
                    snapshot.sessions.any { it.id == id } &&
                        (requestedSession != id || snapshot.id == id)
                }
                current = current.copy(
                    sessions = snapshot.sessions, selected = selected, online = true, connectionIssue = "",
                    canCreate = json.opt("canCreate") as? Boolean,
                    fullAccess = json.opt("fullAccess") as? Boolean,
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
                afterSnapshot()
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
        deferredLaunch?.let { frame ->
            deferredLaunch = null
            launchOnWire = frame
            if (frame.getString("type") == "createSession") current = current.copy(launchOptions = null)
            send(frame)
            return
        }
        requestedSession = current.selected
        send(JSONObject().put("type", "state").put("id", requestedSession))
    }

    private fun send(frame: JSONObject) {
        if (socket?.send(frame.toString()) != true) retry()
    }

    fun select(id: Long?) {
        if (id != null && current.sessions.none { it.id == id }) return
        if (current.showLaunch) closeLaunch()
        if (id != null && id == current.creation?.id) current = current.copy(creation = null)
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
        val unsent = deferredLaunch?.optString("type") == "createSession"
        val creation = current.creation.takeUnless { unsent }
        current = current.copy(launchBusy = false, launchOptions = null, creation = creation,
            launchError = when {
                unsent -> "连接中断，创建请求未发送。"
                current.showLaunch && creation == null -> "连接已中断，请刷新启动选项。"
                else -> ""
            })
        deferredLaunch = null
        launchOnWire = null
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
