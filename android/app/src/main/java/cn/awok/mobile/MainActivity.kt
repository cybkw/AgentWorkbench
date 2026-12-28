package cn.awok.mobile

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.net.toUri
import com.journeyapps.barcodescanner.CaptureActivity
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions

private val Ink = Color(0xff0b1018)
internal val Panel = Color(0xff161f2c)
internal val Mint = Color(0xff65e6ca)
internal val Light = Color(0xffecf2fa)
internal val Muted = Color(0xffa5b4c8)
internal val Gold = Color(0xffffc675)
private val Blue = Color(0xff86bfff)
internal val Rounded = RoundedCornerShape(18.dp)
private val Palette = darkColorScheme(
    primary = Mint, onPrimary = Ink, surface = Panel, onSurface = Light,
    background = Ink, onBackground = Light, onSurfaceVariant = Muted
)

class ScannerActivity : CaptureActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        super.onCreate(savedInstanceState)
    }
}

class MainActivity : ComponentActivity() {
    private val model by viewModels<Workbench>()
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        setContent {
            MaterialTheme(colorScheme = Palette) {
                val state by model.ui.collectAsState()
                Column(
                    Modifier.fillMaxSize().background(Ink).safeDrawingPadding()
                        .padding(horizontal = 20.dp, vertical = 10.dp)
                        .widthIn(max = 720.dp)
                ) {
                    Header(state, model)
                    if (state.connectionIssue.isNotEmpty()) {
                        Text(state.connectionIssue, color = Gold, fontSize = 14.sp,
                            modifier = Modifier.padding(bottom = 10.dp))
                    }
                    if (state.notice.isNotEmpty()) {
                        val color = if (state.problem) Gold else Mint
                        Text(state.notice, color = color, fontSize = 14.sp, modifier = Modifier
                            .fillMaxWidth().clip(Rounded).background(color.copy(.08f))
                            .clickable { model.dismissNotice() }.padding(14.dp))
                        Spacer(Modifier.height(10.dp))
                    }
                    when {
                        state.host.isBlank() -> PairDevice(model)
                        !state.paired -> Pending(state, model)
                        state.showLaunch -> LaunchScreen(state, model)
                        state.current == null -> Dashboard(state, model)
                        else -> key(state.selected) { Terminal(state, model) }
                    }
                }
            }
        }
    }

    override fun onStart() {
        model.active(true)
        super.onStart()
    }

    override fun onStop() {
        model.active(false)
        super.onStop()
    }
}

@Composable
private fun Header(state: WorkbenchState, model: Workbench) {
    var disconnect by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(bottom = 14.dp), verticalAlignment = Alignment.CenterVertically) {
        Canvas(Modifier.size(34.dp).background(Mint, RoundedCornerShape(10.dp)).padding(8.dp)) {
            val w = size.width
            drawLine(Ink, Offset(.06f*w, .19f*w), Offset(.40f*w, .50f*w), w*.13f, StrokeCap.Round)
            drawLine(Ink, Offset(.40f*w, .50f*w), Offset(.06f*w, .81f*w), w*.13f, StrokeCap.Round)
            drawLine(Ink, Offset(.55f*w, .81f*w), Offset(.95f*w, .81f*w), w*.13f, StrokeCap.Round)
        }
        Spacer(Modifier.width(10.dp))
        Text("AWok", fontSize = 21.sp, fontWeight = FontWeight.Bold, color = Light)
        Spacer(Modifier.weight(1f))
        if (state.paired) {
            Badge(if (state.online) "已连接" else "重新连接中", if (state.online) Mint else Gold)
            TextButton(onClick = { disconnect = true }) { Text("断开", color = Muted) }
        } else Text("MOBILE", letterSpacing = 2.sp, color = Muted, fontSize = 11.sp)
    }
    if (disconnect) Confirm("断开连接？", "手机将清除连接凭据，再次连接需要重新配对。电脑上的任务会继续执行。", {
        disconnect = false
    }) { model.disconnect() }
}

@Composable
private fun Badge(label: String, color: Color) {
    Row(Modifier.background(color.copy(.1f), CircleShape).padding(horizontal = 10.dp, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(6.dp).background(color, CircleShape))
        Spacer(Modifier.width(6.dp))
        Text(label, fontSize = 12.sp, color = color)
    }
}

@Composable
internal fun Confirm(title: String, text: String, dismiss: () -> Unit, approve: () -> Unit) {
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) }, text = { Text(text) },
        dismissButton = { TextButton(onClick = dismiss) { Text("取消") } },
        confirmButton = { Button(onClick = { dismiss(); approve() }) { Text("确认") } })
}

@Composable
private fun PairDevice(model: Workbench) {
    var manual by remember { mutableStateOf(false) }
    var value by remember { mutableStateOf("") }
    val scanner = rememberLauncherForActivityResult(ScanContract()) {
        it.contents?.let(model::pair)
    }
    BackHandler(manual) { value = ""; manual = false }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        Spacer(Modifier.height(18.dp))
        Text("连接工作台", color = Light, fontSize = 31.sp, fontWeight = FontWeight.Bold)
        Spacer(Modifier.height(10.dp))
        Text("查看进度，继续电脑上的会话。", color = Muted, lineHeight = 23.sp)
        Spacer(Modifier.height(22.dp))
        TailscaleEntry()
        Spacer(Modifier.height(14.dp))
        Column(Modifier.fillMaxWidth().background(Panel, Rounded).padding(18.dp)) {
            listOf("在电脑的 AWok 设置中打开手机连接。", "选择对应的网络地址，开启配对。", "扫码并核对两端的六位数字。").forEachIndexed { index, hint ->
                Row(Modifier.padding(vertical = 9.dp)) {
                    Text("0${index + 1}", color = Mint, fontSize = 14.sp, fontFamily = FontFamily.Monospace)
                    Spacer(Modifier.width(15.dp))
                    Text(hint, color = Light, fontSize = 15.sp, lineHeight = 22.sp)
                }
            }
        }
        Spacer(Modifier.height(20.dp))
        if (manual) {
            OutlinedTextField(value, { value = it }, Modifier.fillMaxWidth(), singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                visualTransformation = PasswordVisualTransformation(), label = { Text("粘贴配对串") })
            Spacer(Modifier.height(12.dp))
            Button(onClick = { model.pair(value); value = "" }, enabled = value.isNotBlank(),
                modifier = Modifier.fillMaxWidth().height(52.dp)) { Text("连接电脑") }
            TextButton(onClick = { value = ""; manual = false }, modifier = Modifier.align(Alignment.CenterHorizontally)) { Text("返回扫码") }
        } else {
            Button(onClick = {
                scanner.launch(ScanOptions().setCaptureActivity(ScannerActivity::class.java)
                    .setDesiredBarcodeFormats(ScanOptions.QR_CODE).setBeepEnabled(false)
                    .setPrompt("扫描 AWok 电脑端的配对二维码"))
            }, modifier = Modifier.fillMaxWidth().height(52.dp)) { Text("扫码配对", fontSize = 16.sp) }
            TextButton(onClick = { manual = true }, modifier = Modifier.align(Alignment.CenterHorizontally)) { Text("手动配对") }
        }
    }
}

private const val INSTALL_URL = "https://tailscale.com/docs/install/android"

private fun Context.tryOpen(intent: Intent): Boolean = try {
    startActivity(intent)
    true
} catch (_: ActivityNotFoundException) {
    false
} catch (_: SecurityException) {
    false
}

@Composable
private fun TailscaleEntry() {
    val context = LocalContext.current
    var showGuide by remember { mutableStateOf(false) }
    var missingBrowser by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().background(Mint.copy(.08f), Rounded).padding(18.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween) {
            Text("异地连接", color = Light, fontWeight = FontWeight.SemiBold)
            TextButton(onClick = {
                // Restrict this launch to the official package. No account,
                // pairing data or endpoint is attached to either intent.
                val launch = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
                    .setPackage("com.tailscale.ipn").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                showGuide = !context.tryOpen(launch)
            }) { Text("打开 Tailscale ↗") }
        }
        Text("两端接入同一 Tailscale 网络后，在电脑选择「跨网」地址。同一局域网可直接配对。",
            color = Muted, lineHeight = 21.sp, fontSize = 14.sp)
    }
    if (showGuide) {
        val dismiss = { showGuide = false; missingBrowser = false }
        AlertDialog(
            onDismissRequest = dismiss,
            title = { Text("无法打开 Tailscale") },
            text = {
                if (missingBrowser) {
                    SelectionContainer { Text("未找到可用浏览器，请复制官方安装指南网址。\n$INSTALL_URL") }
                } else Text("请确认已安装并启用 Tailscale。安装后，将手机和电脑接入同一网络。")
            },
            dismissButton = { TextButton(onClick = dismiss) { Text("取消") } },
            confirmButton = {
                Button(onClick = {
                    if (context.tryOpen(Intent(Intent.ACTION_VIEW, INSTALL_URL.toUri()))) dismiss()
                    else missingBrowser = true
                }) { Text("查看官方安装指南") }
            }
        )
    }
}

@Composable
private fun Pending(state: WorkbenchState, model: Workbench) {
    BackHandler { model.disconnect() }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(75.dp))
        Text(if (state.digits.isEmpty()) "正在连接电脑" else "等待电脑确认", color = Light,
            fontSize = 24.sp, fontWeight = FontWeight.Bold)
        Text(state.addressLabel, color = Muted, modifier = Modifier.padding(12.dp))
        if (state.digits.isNotEmpty()) {
            Text(state.digits, color = Mint, fontFamily = FontFamily.Monospace, letterSpacing = 6.sp,
                fontSize = 38.sp, modifier = Modifier.background(Panel, Rounded).padding(20.dp))
            Text("请核对两端数字，一致后在电脑上确认。", color = Muted, modifier = Modifier.padding(16.dp))
        } else {
            CircularProgressIndicator()
            if (state.tailscaleAddress) Text("请确认两端已接入同一 Tailscale 网络。",
                color = Muted, modifier = Modifier.padding(16.dp))
        }
        TextButton(onClick = { model.disconnect() }) { Text("取消配对") }
    }
}

@Composable
private fun SessionStatus(session: Session) {
    when (session.status) {
        "ready" -> Badge("空闲", Mint)
        "working" -> Badge("执行中", Blue)
        "blocked" -> Badge("待确认", Gold)
        else -> Badge("忙碌", Muted)
    }
}

@Composable
private fun Dashboard(state: WorkbenchState, model: Workbench) {
    LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text("工作台", color = Light, fontSize = 28.sp, fontWeight = FontWeight.Bold,
                    modifier = Modifier.weight(1f))
                if (state.canCreate == true && state.creation == null) {
                    Button(enabled = state.online && !state.launchBusy && !state.sending,
                        onClick = { model.openLaunch() }) { Text("新建会话") }
                }
            }
            Text("${state.addressLabel}  ·  ${state.sessions.size} 个会话", color = Muted, fontSize = 14.sp,
                modifier = Modifier.padding(top = 6.dp))
        }
        if (state.creation != null) item {
            CreationCard(state.creation) { model.openLaunch() }
        } else if (state.canCreate == false && state.online) item {
            Text("如需新建会话，请在电脑端的「手机连接」中开启权限。", color = Gold, fontSize = 14.sp)
        }
        if (state.sessions.isEmpty()) item {
            Text(when {
                !state.online -> "正在同步会话…"
                state.creation != null -> "暂时没有活跃会话。"
                state.canCreate == true -> "暂无活跃会话。点击「新建会话」启动 Agent。"
                else -> "当前没有活跃会话。请先在电脑上启动 Agent。"
            },
                color = Muted, modifier = Modifier.padding(vertical = 24.dp))
        }
        state.sessions.groupBy { it.project }.forEach { (project, sessions) ->
            item {
                Text(project, color = Mint, fontWeight = FontWeight.Medium, fontSize = 15.sp,
                    modifier = Modifier.padding(top = 12.dp))
            }
            items(sessions.sortedByDescending { it.status == "blocked" }, key = { it.id }) { item ->
                Row(Modifier.fillMaxWidth().clip(Rounded).background(Panel)
                    .clickable(enabled = state.online) { model.select(item.id) }.padding(17.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f).padding(end = 10.dp)) {
                        Text(item.name.ifBlank { item.agent }, color = Light, fontSize = 17.sp,
                            fontWeight = FontWeight.Medium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        Spacer(Modifier.height(4.dp))
                        Text(listOf("#${item.id}", item.agent, item.account).filter { it.isNotBlank() }
                            .joinToString("  ·  "), color = Muted, fontSize = 13.sp)
                    }
                    SessionStatus(item)
                }
            }
        }
    }
}

@Composable
private fun ColumnScope.Terminal(state: WorkbenchState, model: Workbench) {
    val session = state.current ?: return
    BackHandler { model.select(null) }
    var draft by remember(session.id) { mutableStateOf("") }
    var confirm by remember(session, state.online) { mutableStateOf<String?>(null) }
    val canAct = state.canAct
    Row(verticalAlignment = Alignment.CenterVertically) {
        TextButton(onClick = { model.select(null) }, contentPadding = PaddingValues(0.dp)) { Text("‹ 返回") }
        Text(session.name.ifBlank { session.agent }, fontSize = 17.sp, color = Light,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).padding(horizontal = 8.dp))
        SessionStatus(session)
    }
    Text(listOf(session.project, "#${session.id}", session.agent, session.account)
        .filter { it.isNotBlank() }.joinToString("  ·  "), color = Muted, fontSize = 13.sp,
        maxLines = 1, overflow = TextOverflow.Ellipsis)
    Spacer(Modifier.height(12.dp))
    Box(Modifier.fillMaxWidth().weight(1f).background(Panel, Rounded).padding(14.dp)) {
        val scroll = rememberScrollState()
        var follow by remember { mutableStateOf(true) }
        LaunchedEffect(scroll.isScrollInProgress) {
            if (!scroll.isScrollInProgress) follow = !scroll.canScrollForward
        }
        LaunchedEffect(scroll.maxValue, follow) {
            if (follow && !scroll.isScrollInProgress) scroll.scrollTo(scroll.maxValue)
        }
        SelectionContainer {
            Text(state.screen?.ifEmpty { "暂无输出" } ?: "正在同步终端…",
                Modifier.fillMaxWidth().verticalScroll(scroll),
                color = Light, fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 19.sp)
        }
    }
    Spacer(Modifier.height(8.dp))
    val followUp = session.status == "working" && session.canFollowUp
    val valid = validTask(draft)
    val hint = when {
        !state.online -> "重连后可发送"
        state.sending -> "#${state.sendingTo} 等待回执，可继续输入"
        state.refreshing -> "正在刷新会话…"
        session.status == "blocked" -> "请先处理确认"
        session.status == "working" && !followUp -> "当前会话暂不能追问"
        !session.allows(null) -> "会话忙碌，可先写草稿"
        followUp -> "执行中可追问"
        else -> ""
    }
    if (session.status == "blocked") {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            listOf("up" to "↑", "down" to "↓", "esc" to "Esc", "enter" to "回车").forEach { (key, label) ->
                OutlinedButton(enabled = canAct, contentPadding = PaddingValues(8.dp), onClick = {
                    if (key == "enter") confirm = key else model.act(session, key = key)
                }) { Text(label, fontSize = 17.sp) }
            }
        }
    }
    if (hint.isNotEmpty()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(hint, color = Muted, fontSize = 13.sp,
                modifier = Modifier.weight(1f).padding(vertical = 5.dp))
            if (session.status == "working") {
                TextButton(enabled = canAct, onClick = { confirm = "interrupt" }) {
                    Text("中断任务", color = if (canAct) Gold else Muted)
                }
            }
        }
    }
    if (draft.isNotEmpty() && !valid) {
        Text("仅限单行任务，最多 4096 字节，不能以 /、! 或 > 开头。", fontSize = 13.sp, color = Gold)
    }
    // Keep a single text field mounted across status changes and receipts.
    // Only the accepted tap clears its own draft; callbacks never clear input.
    Row(verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(draft, { draft = it }, Modifier.weight(1f), singleLine = true,
            placeholder = { Text(if (followUp) "补充要求或追问…" else "继续此会话…") },
            shape = Rounded)
        Spacer(Modifier.width(10.dp))
        Button(enabled = canAct && session.allows(null) && valid, onClick = {
            if (model.act(session, text = draft)) draft = ""
        }) { Text(if (followUp) "追问" else "发送") }
    }
    confirm?.let { action ->
        Confirm(if (action == "enter") "向此会话发送回车？" else "中断正在执行的任务？",
            "${session.project}  ·  ${session.agent}  #${session.id}\n请先核对当前终端内容。",
            { confirm = null }) { model.act(session, key = action) }
    }
}
