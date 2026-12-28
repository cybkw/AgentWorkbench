package cn.awok.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val Creation.title get() = when (status) {
    "starting" -> "正在启动"
    "ready" -> "会话已创建"
    "attention" -> "需要处理"
    "failed" -> "创建失败"
    else -> "结果待核对"
}

private val Creation.tone get() = if (status == "ready" || status == "starting") Mint else Gold

@Composable
internal fun CreationCard(creation: Creation, open: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(Rounded).background(Panel).clickable(onClick = open)
        .padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(creation.title, color = creation.tone, fontWeight = FontWeight.SemiBold)
            Text(creation.summary, color = Muted, fontSize = 14.sp)
        }
        Text("查看 ›", color = Mint, modifier = Modifier.padding(start = 8.dp))
    }
}

@Composable
internal fun LaunchScreen(state: WorkbenchState, model: Workbench) {
    val options = state.launchOptions
    var query by remember { mutableStateOf("") }
    var selected by remember(options) { mutableStateOf<LaunchProject?>(null) }
    val project = selected
    val focus = LocalFocusManager.current
    val back = {
        if (project != null && state.creation == null) selected = null else model.closeLaunch()
    }
    BackHandler(onBack = back)
    if (state.creation != null) {
        CreationProgress(state, state.creation, model)
        return
    }
    Row(Modifier.fillMaxWidth().padding(bottom = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(if (project == null) "选择项目" else "启动设置",
            color = Light, fontWeight = FontWeight.Bold, fontSize = 24.sp, modifier = Modifier.weight(1f))
        TextButton(onClick = back) { Text(if (project == null) "取消" else "上一步") }
    }
    when {
        state.launchBusy -> {
            LinearProgressIndicator(Modifier.fillMaxWidth())
            Text("正在读取电脑上的项目和 Agent…", color = Muted, modifier = Modifier.padding(top = 12.dp))
        }
        options == null || options.projects.isEmpty() || options.agents.isEmpty() -> {
            Text(when {
                !state.online -> "等待电脑重新连接。"
                state.canCreate != true -> "请在电脑端开启新建会话权限。"
                state.launchError.isNotBlank() -> state.launchError
                options == null -> "无法读取电脑上的启动选项。"
                options.projects.isEmpty() -> "电脑端暂无项目，请先在电脑添加项目。"
                else -> "未找到可用 Agent，请在电脑端检查安装情况。"
            }, color = Muted)
            OutlinedButton(onClick = { model.openLaunch() }, enabled = state.online && state.canCreate == true,
                modifier = Modifier.padding(top = 18.dp)) { Text("刷新选项") }
        }
        project == null -> {
            OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(), singleLine = true,
                shape = Rounded, placeholder = { Text("搜索项目") },
                trailingIcon = if (query.isBlank()) null else {
                    { TextButton(onClick = { query = "" }) { Text("清空") } }
                })
            val projects = remember(options, query) { options.search(query) }
            LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(8.dp),
                contentPadding = PaddingValues(vertical = 14.dp)) {
                if (projects.isEmpty()) item { Text("未找到匹配项目。", color = Muted) }
                items(projects, key = { it.id }) { item ->
                    Row(Modifier.fillMaxWidth().clip(Rounded).background(Panel).clickable {
                        focus.clearFocus()
                        selected = item
                    }.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(item.name, color = Light, fontSize = 17.sp, fontWeight = FontWeight.Medium)
                            if (item.hint.isNotBlank()) {
                                Text(item.hint, color = Muted, fontSize = 13.sp, lineHeight = 18.sp)
                            }
                        }
                        if (item.pinned) Text("置顶", color = Mint, fontSize = 12.sp,
                            modifier = Modifier.padding(start = 8.dp))
                        Text("›", color = Muted, fontSize = 23.sp, modifier = Modifier.padding(start = 12.dp))
                    }
                }
            }
        }
        else -> LaunchSettings(project, options, model)
    }
}

@Composable
private fun Choice(label: String, selected: Boolean, choose: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp))
        .background(if (selected) Mint.copy(.1f) else Panel)
        .selectable(selected = selected, role = Role.RadioButton, onClick = choose)
        .heightIn(min = 48.dp).padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Text(label, color = if (selected) Mint else Light, modifier = Modifier.weight(1f))
        RadioButton(selected = selected, onClick = null)
    }
}

@Composable
private fun LaunchSettings(project: LaunchProject, options: LaunchOptions, model: Workbench) {
    var agent by remember(options) { mutableStateOf(options.agents.first()) }
    var accountId by remember(agent.id) { mutableStateOf(agent.defaultAccount) }
    Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(7.dp)) {
            item {
                Text(project.name, color = Mint, fontWeight = FontWeight.SemiBold, fontSize = 18.sp)
                if (project.hint.isNotBlank()) Text(project.hint, color = Muted, fontSize = 13.sp)
                Text("选择 Agent", color = Muted, fontSize = 14.sp, modifier = Modifier.padding(top = 16.dp))
            }
            items(options.agents) { option ->
                Choice(option.label, agent.id == option.id) { agent = option }
            }
            if (agent.accounts.isNotEmpty()) {
                item { Text("选择账号", color = Muted, fontSize = 14.sp, modifier = Modifier.padding(top = 10.dp)) }
                items(agent.accounts) { account ->
                    Choice(account.label, accountId == account.id) { accountId = account.id }
                }
            }
        }
        val account = agent.accounts.firstOrNull { it.id == accountId }
        Column {
            Text(listOfNotNull(project.descriptor, agent.label, account?.label).joinToString(" · "),
                color = Light, fontSize = 14.sp, lineHeight = 18.sp, maxLines = 2,
                overflow = TextOverflow.Ellipsis)
            Text(if (options.fullAccess) "完全权限（电脑已授权）" else "沿用 CLI 配置",
                color = if (options.fullAccess) Gold else Muted, fontSize = 14.sp)
        }
        Button(onClick = { model.createSession(project.id, agent.id, accountId) },
            modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp)) { Text("创建会话") }
    }
}

@Composable
private fun CreationProgress(state: WorkbenchState, creation: Creation, model: Workbench) {
    var confirm by remember { mutableStateOf(false) }
    val active = creation.id != null && state.sessions.any { it.id == creation.id }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()),
        verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Text(creation.title, color = creation.tone, fontWeight = FontWeight.Bold, fontSize = 24.sp)
        Text(creation.summary, color = Light)
        if (creation.status == "starting" && state.online) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (creation.message.isNotBlank()) Text(creation.message, color = Muted)
        when {
            !state.online -> Text("重连后核对创建结果，不会重复创建。", color = Gold)
            creation.status == "ready" && !active -> Text("正在等待电脑同步新会话。", color = Muted)
            creation.status == "unknown" -> Text("请先核对电脑上的会话，避免重复创建。", color = Gold)
        }
        if (active && creation.status == "attention") {
            Button(onClick = { model.select(creation.id) }, enabled = state.online && !state.launchBusy,
                modifier = Modifier.fillMaxWidth()) { Text("进入会话 #${creation.id}") }
        }
        if (creation.status != "failed") {
            OutlinedButton(onClick = { model.refreshCreation() }, enabled = state.online && !state.launchBusy,
                modifier = Modifier.fillMaxWidth()) { Text("刷新状态") }
        }
        Button(onClick = model::closeLaunch, modifier = Modifier.fillMaxWidth()) { Text("返回工作台") }
        if (creation.status != "starting") {
            TextButton(onClick = { confirm = true }, enabled = !state.launchBusy,
                modifier = Modifier.align(Alignment.CenterHorizontally)) { Text("结束跟踪", color = Muted) }
        }
    }
    if (confirm) Confirm("结束跟踪？", "请先核对电脑上的会话。结束跟踪不会关闭终端，也不会重新创建。",
        { confirm = false }, model::dismissCreation)
}
