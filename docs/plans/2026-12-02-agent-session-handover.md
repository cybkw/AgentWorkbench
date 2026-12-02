# Agent 会话交接至新会话（Session Handover）实施方案

- **目标仓库**：`F:\AgentWorkbench`
- **日期**：2026-12-02
- **状态**：待实施（供 Codex 读取执行）
- **参考视觉截图**：
  - 交接弹窗参考：`C:\Users\Administrator\Pictures\Screenshots\ScreenShot_2026-12-02_111448_782.png`
  - 左侧列表徽章与关联箭头参考：`C:\Users\Administrator\Pictures\Screenshots\ScreenShot_2026-12-02_112216_941.png`

---

## 1. 背景与功能目标

为左侧项目树下的 Agent 子节点增加「交接至新会话」能力，实现一键无感接棒：

1. **右键入口**：在左侧项目 item 下的 Agent 子节点右键菜单中增加「交接至新会话」项。
2. **交接弹窗**（对齐参考截图 1）：
   - 默认沿用当前会话的 Agent，也支持切换为其他受支持 Agent 跨 Agent 接棒（`Antigravity`、`Codex`、`Claude Code`、`OpenCode`、`Kimi Code`）。
   - 支持选填「下一阶段目标」。
   - **无需用户先手动点生成摘要**：选定目标 Agent 后点击弹窗内「交接至新会话」，立即关闭弹窗并全自动执行完整链路。
3. **全自动交接链路**：
   - 自动向原会话发送固定交接提示词，要求生成 3 段 400 字内极简 Markdown 交接摘要。
   - 自动等待原会话生成完成并精准提取摘要（同项目多开同 Agent 不串台，覆盖全部 5 种 Agent）。
   - 自动采集当前工作目录的客观 Git 变更快照，连同摘要和可选「下一阶段目标」落盘为交接文档。
   - 摘要提取成功后，自动在同项目同工作目录打开新会话并启动目标 Agent，向新会话投递 **1 行读取引导**（终端不刷屏），并在新会话顶部工具栏提供「交接文档」入口随时查阅。
4. **左侧关联标识**（对齐参考截图 2）：
   - 交接成功后**保留原会话不自动关闭**，自动切焦至新会话。
   - 在左侧项目树中，新会话紧排在原会话正上方，旧会话显示灰色 `已交棒` 徽章，新会话显示绿色 `接棒 #2`（链式递进 `#3`、...）徽章，且在两个 Agent 图标框之间绘制一条**绿色竖向带向上箭头的关联连线**，清晰标识旧会话 -> 新会话的接棒方向。

---

## 2. 实施红线与约束

Codex 实施时必须严格遵守以下约束：

1. **保留既有未提交改动**：当前工作区已存在未提交修改（`README.md`、`src/app.rs`、`src/projects.rs`、`src/ui.rs`）。必须在现有工作区上增量修改，**严禁**执行 `git checkout` / `git restore` / `git reset` 或覆盖无关代码。
2. **锁定构建与零新依赖**：遵循 `AGENTS.md`，所有 Cargo 命令统一携带 `--locked`；**严禁**修改 `Cargo.toml` / `Cargo.lock` 中的 `rune` revision、`[patch.crates-io]` 或新增第三方 crate。
3. **安全与审批门禁**：
   - 原会话处于 `Status::Working` 或 `Status::Blocked` 时，禁止自动发起交接注入。
   - 自动化管线运行期间，若原会话或新会话进入 `Status::Blocked`（例如工具审批、目录信任确认、登录提示），**严禁自动发送回车或确认按键**；必须暂停管线并在 UI 提示用户人工处理，待其恢复就绪/完成后再自动继续。
4. **Windows 子进程无黑框**：后台调用 `git` 采集客观变更快照时，Windows 必须设置 `creation_flags(0x0800_0000)`（`CREATE_NO_WINDOW`），防止弹出控制台窗口闪烁。
5. **非阻塞 UI 主循环**：读取 `.agents-go/history.jsonl`、Antigravity 原生日志、执行 `git` 与写交接文档均须在后台线程执行，通过 `mpsc` + `Waker` 通知 `State::poll`，严禁在 UI 线程同步阻塞。
6. **视觉验收**：涉及 Rune UI 改动，必须实际构建并运行截图/真机核验视觉效果与对齐，不以编译通过代替界面验收。

---

## 3. 提示词规范与交接文档格式

### 3.1 发给原会话的单行提示词

必须以**单行纯文本（不含任何 `\r` / `\n`）**发送，保留用户指定的完整中文提示词，并在末尾追加独占行起止哨兵约束（用于屏幕兜底精确提取且彻底杜绝匹配到提示词回显本身）：

```text
请先不要修改任何代码或执行命令，直接用极简 Markdown 输出 3 段阶段交接摘要（供下一新会话直接承接，总计控制在 400 字内）：1. 当前目标与未完成项 2. 已验证决策与已排除方案（说明为何不走旧路） 3. 关键文件路径、符号名与下一步具体动作。请将全部摘要内容放在独占一行的 <<<AWB_HANDOVER_BEGIN:<nonce>>>> 与 <<<AWB_HANDOVER_END:<nonce>>>> 之间输出。
```

- `<nonce>` 为每次交接生成的 8 位十六进制唯一令牌（例如基于时间戳 + 自增 job id 混合生成，不引入新依赖）。
- 写入策略：先调用 `process.write(prompt.into_bytes())`，延迟 **120ms** 后单独发送 `b"\r"`；若原会话为 `Agent::Codex`，同步调用 `session.display.note_codex_submit()`。

### 3.2 落盘交接文档格式

写入路径：`<project_root>/.agents-go/handovers/handover-<timestamp_secs>-<job_id>.md`（先写同目录 `.tmp` 再原子 rename；`.agents-go/` 已在 `.gitignore` 中，不污染 Git 工作区）。

文档模板：

```markdown
# 会话交接文档

- 来源会话：<SourceAgent> · <SourceSessionId>
- 目标 Agent：<TargetAgent>
- 工作目录：<cwd>
- 生成时间：<YYYY-MM-DD HH:MM:SS>

## 下一阶段目标
<若用户填写了下一阶段目标则输出此节；未填则省略>

## 阶段交接摘要
<提取并去除哨兵后的纯净 Markdown 摘要>

## 当前 Git 变更快照（客观采集）
- 分支：<branch>
- 工作区状态：
```text
<git status --short 输出，限制最多 80 行>
```
- 变更统计：
```text
<git diff --stat 输出，限制最多 60 行>
```
```

（若当前目录不是 Git 仓库、本机无 `git` 或执行超过 2 秒，则静默省略「当前 Git 变更快照」章节，不阻塞交接流程。）

### 3.3 投递给新会话的 1 行读取引导

新会话目标 Agent 就绪后，仅投递**单行纯文本**（不刷屏、无需多行 Bracketed Paste，兼容全部 5 种 CLI），延迟 **150ms** 后单独发送 `b"\r"`（若目标为 `Agent::Codex`，同步调用 `note_codex_submit()`）：

- **未填写下一阶段目标**：
  ```text
  请先读取交接文档 "<doc_path>" 完整承接上一会话上下文，用 2-3 句话确认已接手并等待我的下一步指令，暂不要修改代码或执行命令。
  ```
- **填写了下一阶段目标**（将目标文本中的换行压缩为空格）：
  ```text
  请先读取交接文档 "<doc_path>" 完整承接上一会话上下文，本阶段目标：<next_goal>。请先简短确认已接手并说明接下来的执行思路。
  ```

---

## 4. 自动化状态机与三级摘要提取设计

### 4.1 状态机流转（`HandoverStage`）

注意核心前提：**发提示词前，原会话往往本身就处于 `Status::Done`**，因此绝不能直接用 `status == Status::Done` 判完成，必须按阶段严格推进：

1. **`SendingSourcePrompt { send_enter_at: Instant }`**
   - 发起时已完成提示词字节写入，等待 `send_enter_at`（+120ms）后发送 `b"\r"`，转入 `WaitingSourceStart`。
2. **`WaitingSourceStart`**（总超时 **12s**）
   - 若原会话状态变为 `Status::Working` -> 转入 `WaitingSourceFinish`。
   - **极快响应捷径**：若尚未观察到 `Working`，但异步探针已命中本轮 `nonce` 对应的账本 `assistant` 回复，或屏幕逻辑行已出现完整闭合哨兵块 -> 直接转入 `ExtractingSummary` / `BuildingHandoverDoc`。
   - **回车防吞重试**：满 5s 仍未见 `Working` 且未见摘要时，最多补发 1 次 `b"\r"`（`submit_retried = true`）。
   - 超时仍无响应 -> 标记失败，在 `state.notice` 提示原因，不打开新会话。
3. **`WaitingSourceFinish`**（总超时 **90s**）
   - 等待原会话从 `Status::Working` 回到 `Status::Done` 或 `Status::Ready` -> 转入 `ExtractingSummary`。
   - 若中途进入 `Status::Blocked`：暂停超时计时（或放宽），在顶部进度横幅用橙色高亮提示「原会话等待人工确认，处理后自动继续」，严禁自动发按键。
4. **`ExtractingSummary { deadline: Instant, next_probe_at: Instant, probe_in_flight: bool }`**（账本宽限窗 **4s**）
   - 优先异步轮询渠道 1 与 2（每 200ms 触发一次后台探针，同一任务同时只允许 1 个在飞探针）；任一命中立即校验并转入 `BuildingHandoverDoc`。
   - 若 4s 账本宽限窗届满仍未命中（或原会话为无 Hook 的 `OpenCode` / `Kimi`），确认原会话距离 `last_output_at` 已静默 >= **400ms** 后，执行渠道 3 屏幕逻辑行提取。
   - **有效性校验**（`validate_summary`）：剥离空白与哨兵后，长度须 >= 12 字符且不为典型取消/报错短句（如仅含 `cancelled` / `interrupted` / `aborted`），不合格则中止并报明确错误，不打开新会话。
5. **`BuildingHandoverDoc`**（异步后台任务）
   - 后台采集 Git 快照并原子写入 `.agents-go/handovers/handover-<ts>-<job_id>.md`。
   - 落盘成功后，立即调用 `start_terminal` 启动目标 Agent 新会话（携带 `handover_from = Some(source_session_id)`、`handover_generation = Some(next_gen)`、`handover_doc = Some(doc_path)`），自动聚焦新会话，转入 `LaunchingTarget`。
6. **`LaunchingTarget`**（超时 **15s**）
   - 等待 `finish_launch` 收到对应新会话 ID 的成功回调；若启动失败，保存 `handover_fallback`（保留交接文档路径与摘要正文，供用户一键复制/打开）。
7. **`WaitingTargetReady { ready_since: Option<Instant> }`**（默认超时 **35s**；遇 `Blocked` 延至 **120s**）
   - 等待新会话满足 `session.detected == Some(target_agent)` 且 `session.agent == Some((target_agent, Status::Ready))` 连续保持 **500ms**。
   - 若新会话停在 `Status::Blocked`（如目录信任确认、首次登录），在顶部进度条橙色提示用户确认，确认回到 `Ready` 后自动继续。
   - 稳定就绪后写入 1 行读取引导，转入 `SubmittingTarget { send_enter_at: Instant::now() + 150ms }`。
8. **`SubmittingTarget { send_enter_at: Instant }`**
   - 到达 `send_enter_at` 后向新会话发送 `b"\r"`（Codex 同步 `note_codex_submit()`），任务完成并从 `state.handovers` 移除。

### 4.2 三级摘要提取优先级

1. **优先级 1：`.agents-go/history.jsonl` 精确配对（Codex / Claude Code / Antigravity）**
   - 仅读取文件尾部窗口（如末尾 256 KiB，防止大文件反复全量扫描）。
   - 在 `seq > baseline_seq` 的记录中定位 `agent == expected_key && role == "user" && text.contains(nonce)`，获取 `(user_seq, session_id, turn_id)`。
   - 再查找同 `session_id` 且 `seq > user_seq && role == "assistant"`，满足 `reply_to == Some(user_seq)` 或（`turn_id.is_some() && turn_id == user_turn_id`）的记录。
   - 拿到 `assistant.text` 后，若包含起止哨兵则提取哨兵中间内容，若模型未按格式输出哨兵则直接取完整 `assistant.text`。
2. **优先级 2：Antigravity 原生日志兜底（仅 `Agent::Antigravity`）**
   - 当项目 `.agents/hooks.json` 尚未在当前会话重载导致账本未写入时，后台调用 `antigravity_history::load_conversations` 查找包含 `nonce` 的最新 `user` 消息紧随其后的 `assistant` 正文并剥离哨兵。
3. **优先级 3：终端逻辑行哨兵兜底（OpenCode / Kimi 及无 Hook 兜底）**
   - 调用 `TerminalDisplay::logical_lines(200)` 读取近期 scrollback（非 alt-screen 时）与当前完整视口，并按 `vt100::Screen::row_wrapped(row)` 还原被终端宽度软折断的逻辑行。
   - 逐行清理首尾空白及常见 TUI 边框/列表前缀（如 `│`、`┃`、`• `、`▎`、`>` 等），**仅识别整行精确等于 `<<<AWB_HANDOVER_BEGIN:<nonce>>>>` 与 `<<<AWB_HANDOVER_END:<nonce>>>>` 的独立行**，取最后一个完整闭合块的正文。
   - 因提示词为单行文本，标记不独占一行，故绝不会误匹配提示词本身。

---

## 5. 逐文件实施清单

### 5.1 新增 `src/handover.rs`（并在 `src/main.rs` 注册 `mod handover;`）

集中定义与实现：
- `pub struct HandoverDialog { pub source_session_id: u64, pub source_agent: Agent, pub target_agent: Agent, pub next_goal: TextEdit }`
- `pub struct HandoverJob`、`pub enum HandoverStage`、`pub struct HandoverFallback`、`pub struct HandoverDocViewer { pub title: String, pub path: PathBuf, pub content: String }`
- `pub enum HandoverProbeOutcome { Ready(String), Pending }` 与后台工作线程任务类型（`ProbeLedger`、`BuildDoc`）
- 纯函数：
  - `pub fn generate_nonce(job_id: u64) -> String`
  - `pub fn build_handover_prompt(nonce: &str) -> String`
  - `pub fn build_target_delivery_line(doc_path: &Path, next_goal: &str) -> String`
  - `pub fn extract_screen_summary(logical_lines: &[String], nonce: &str) -> Option<String>`
  - `pub fn strip_sentinel_markers(text: &str, nonce: &str) -> String`
  - `pub fn validate_summary(raw: &str) -> Result<String, &'static str>`
  - `pub fn collect_git_snapshot(cwd: &Path) -> Option<String>`（Windows 必须带 `CREATE_NO_WINDOW`，单命令超时保护）
  - `pub fn write_handover_doc(...) -> io::Result<(PathBuf, String)>`
- 辅助方法：`HandoverJob::status_banner(&self, source_blocked: bool, target_blocked: bool) -> (String, bool)` 返回进度条文案及是否需要橙色告警高亮。

### 5.2 修改 `src/agent_status.rs`

- 为 `Agent` 增加轻量辅助方法（不改变现有枚举成员名与 `label()`）：
  - `pub const ALL: [Agent; 5] = [Agent::Antigravity, Agent::Codex, Agent::Claude, Agent::OpenCode, Agent::Kimi];`（供弹窗稳定顺序渲染）
  - `pub fn history_key(self) -> &'static str`（返回 `"codex"` / `"claude"` / `"agy"` / `"opencode"` / `"kimi"`）

### 5.3 修改 `src/terminal_view.rs`

- 在 `TerminalDisplay` 新增 `pub fn logical_lines(&mut self, max_history_lines: usize) -> Vec<String>`：
  - 保存并最终恢复 `screen.scrollback()`；
  - 遍历非 alternate screen 的近期 `max_history_lines` 历史行 + 当前可见视口行；
  - 使用 `screen.row_wrapped(row)` 将软折行拼接为完整逻辑行；
  - **不改动**现有 `live_screen()`（第 989–1010 行）。

### 5.4 修改 `src/launch.rs`

- 新增 `pub fn powershell_for_agent(agent: Agent, codex_home: Option<PathBuf>) -> io::Result<Launch>`：
  - 复用 `PROMPT_SETUP` 维持 OSC `9;9;` 目录跟踪。
  - 按白名单候选命令顺序通过 `Get-Command '<cmd>' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1` 查找可执行文件（兼容原生 `.exe` 与 npm `.cmd` shim 且绕过 ExecutionPolicy）：
    - `Agent::Codex` -> `&["codex"]`
    - `Agent::Claude` -> `&["claude", "claude-code"]`
    - `Agent::Antigravity` -> `&["agy", "antigravity-cli"]`
    - `Agent::OpenCode` -> `&["opencode"]`
    - `Agent::Kimi` -> `&["kimi", "kimi-code"]`
  - 若所有候选命令均未找到，在 `-NoExit` PowerShell 输出清晰中文错误提示（如 `未找到 <Agent> 命令，请先确认已安装并加入 PATH。`）并停留在终端，不异常闪退。
  - 保持现有 `powershell(resume: Option<ResumeSession>)` 签名与全部单测完全兼容。

### 5.5 修改 `src/projects.rs`

- 保留现有 `load_history` 与 `HistoryRecord` 逻辑不动，新增轻量尾部查询接口供 `handover` 后台探针使用：
  - `pub fn latest_history_seq(project_path: &Path) -> u64`：读取 `.agents-go/history.jsonl` 末尾至多 256 KiB，返回解析到的最大 `seq`（文件不存在返回 `0`）。
  - `pub fn find_handover_reply_in_ledger(project_path: &Path, agent_key: &str, nonce: &str, baseline_seq: u64) -> Option<String>`：仅读取末尾 256 KiB（处理首行可能半截的情况），反序列化包含 `seq`、`agent`、`session_id`、`role`、`text`、`reply_to`、`turn_id` 的轻量结构，按第 4.2 节规则精确配对返回 `assistant.text`。

### 5.6 修改 `src/app.rs`

1. **扩展 `Session`（第 75–89 行）**：
   - `pub handover_from: Option<u64>`（来源会话的 `Session.id`）
   - `pub handover_generation: Option<u32>`（接棒代数：首棒原会话为 `None`，首次接棒新会话为 `Some(2)`，再次接棒为 `Some(3)`，以此类推）
   - `pub handover_doc: Option<PathBuf>`（关联交接文档路径）
   - `last_output_at: Option<Instant>`（在 `poll` 收到 `TerminalEvent::Output` 时更新）
   - 同步更新 `add_session_for_test` 与测试构造点。
2. **扩展终端启动（第 849–943 行）**：
   - 定义 `LaunchTarget { Shell, Resume(ResumeSession), Agent { agent: Agent, codex_home: Option<PathBuf> } }` 与 `SessionHandoverMeta { from: u64, generation: u32, doc: PathBuf }`。
   - `start_terminal` 接受 `LaunchTarget` 与 `Option<SessionHandoverMeta>`，返回 `Option<u64>`（新分配的 `session.id`），存入 `pending_launches` 并在 `finish_launch` 写入新建的 `Session`。
3. **扩展 `State`（第 211–253 行）与 `poll()`（第 1175–1388 行）**：
   - 新增字段：
     - `pub handover_dialog: Option<HandoverDialog>`
     - `pub handovers: Vec<HandoverJob>`
     - `pub handover_fallback: Option<HandoverFallback>`
     - `pub handover_doc_viewer: Option<HandoverDocViewer>`
     - `next_handover_job: u64`
     - `handover_worker_tx` / `handover_worker_rx`（后台探针与写文档结果通道，回传后触发 `Waker`）
   - 新增交互方法：
     - `pub fn can_handover_session(&self, session_id: u64) -> bool`
     - `pub fn open_handover_dialog(&mut self, session_id: u64)`
     - `pub fn set_handover_target(&mut self, agent: Agent)`
     - `pub fn confirm_handover(&mut self, tx: &mut Tx)`
     - `pub fn cancel_handover(&mut self, job_id: u64)`
     - `pub fn open_handover_doc(&mut self, session_id: u64)`（读取 `session.handover_doc` 或 `handover_fallback` 打开只读预览）
   - 在 `poll()` 末尾执行 `self.poll_handovers(tx)`：消费后台探针/文档结果，推进每个活跃 `HandoverJob`；只要 `!self.handovers.is_empty()`，按下一到期点调用 `tx.wake_after(Duration::from_millis(100))`。
   - **生命周期同步清理**：在 `close()`、`close_project()` 与 `TerminalEvent::Exited` 中同步中止引用已关闭源会话/目标会话的 `HandoverJob`（若已产出摘要则转存 `handover_fallback`），并关闭指向已移除会话的 `handover_dialog`。

### 5.7 修改 `src/ui.rs`

#### （1）左侧 Agent 子节点右键菜单（第 1057–1064 行）

在 `agent_node` 的 `on_secondary_press` 中：
- 检查 `let can_handover = state.can_handover_session(id);`
- 构造菜单：
  1. `PopupItem::new("handover-agent", "交接至新会话").enabled(can_handover)`
  2. `.separator()`
  3. `PopupItem::new("close-agent", "关闭")`
- 选中 `"handover-agent"` 时调用 `state.open_handover_dialog(id)`。

#### （2）交接至新会话弹窗（对齐参考截图 1，挂在 `view()` 遮罩层）

复用 `destructive_confirmation` 的全屏半透明遮罩 + `.modal_tx(false, dismiss)`（`Esc` 取消），卡片宽度 `520.0`（小窗口自适应不超过 `window_width - 32.0`），深色表面 + 淡绿/青细边框（`color_alpha(COMPLETE, 0.34)`），圆角 `16.0`，内边距 `22.0`，间距 `14.0`：

1. **标题**：`交接至新会话`（17px 粗体 `FOREGROUND`）
2. **来源副标题**：`来源「<SourceAgent> · <SourceId>」`（12.5px `MUTED`，单行省略）
3. **机制说明卡片**：圆角 `10.0`、深色微绿底（`color_alpha(COMPLETE, 0.06)`）、细边框（`color_alpha(COMPLETE, 0.24)`）、内边距 `12.0`，文案：
   > 自动向当前会话提炼「目标 / 已验证决策 / 精确路径」并叠加客观 Git 变更生成交接文档，完成后自动打开新会话并仅投递 1 行读取引导（终端不刷屏，顶部可随时打开交接文档）。
4. **目标 Agent 选择区**：
   - 小标题：`目标 Agent（默认沿用当前，也可跨 Agent 接棒）`（12.5px `MUTED`）
   - 选项按钮组：渲染 `Agent::ALL` 全部 5 个 Agent 胶囊按钮（图标 16×16 + 名称，支持换行或紧凑排布确保 5 个按钮不溢出 520px 卡片）；选中态使用绿色/青色微底（`color_alpha(COMPLETE, 0.16)`）+ 清晰边框（`color_alpha(COMPLETE, 0.65)`），未选中态使用 `RAISED` + `LINE` 边框。
5. **下一阶段目标（选填）**：
   - 小标题：`下一阶段目标（选填）`（12.5px `MUTED`）
   - 输入框容器：圆角 `8.0`、高 `36.0`、内边距 `10.0`、`SURFACE` 底 + `LINE` 边框，内置 Rune `text_input(&dialog.next_goal, ...)`，placeholder：`例如：进入编码阶段，或补齐跨平台回归测试`。
6. **底部按钮栏**（右对齐，间距 `8.0`）：
   - `取消`（次级按钮）
   - `交接至新会话`（主高亮按钮：绿/青色调底 + 清晰亮边框，点击调用 `State::confirm_handover`）

#### （3）交接文档只读预览弹窗 & 顶部工具栏入口 / 进度横幅

- **终端顶栏**（`terminals()` 第 1536 行 `terminal_copy_button` 左侧）：当选中会话存在 `session.handover_doc.is_some()` 时，显示紧凑按钮 `交接文档`（点击调用 `state.open_handover_doc(id)`）。
- **交接文档预览弹窗**（挂在 `view()` 遮罩层）：当 `state.handover_doc_viewer` 为 `Some` 时弹出，展示文档路径 + 可滚动只读正文 +「复制全文」「关闭」按钮（支持 `Esc` 关闭）。
- **工作区交接进度条 & 失败兜底横幅**（`workspace()` 顶部，风格对齐 `external_project_banner`）：
  - 若当前项目存在活跃 `HandoverJob`，显示单行状态横幅（旋转指示或橙色菱形告警 + 阶段文案 +「取消」按钮）。
  - 若存在 `state.handover_fallback`，显示恢复提示条（说明原因 +「查看/复制摘要」按钮 +「关闭」按钮）。

#### （4）左侧项目树：排序、两行节点卡片、徽章与图标间竖向绿色箭头（对齐参考截图 2）

1. **常量同步更新**（[ui.rs L45-L53](file:///F:/AgentWorkbench/src/ui.rs#L45-L53)）：
   - 将 `AGENT_ROW_HEIGHT` 调整为 `48.0`（原 `40.0`），`AGENT_ROW_GAP` 调整为 `8.0`（原 `4.0`），为两行内容与图标间竖向箭头留出舒适空间。
   - `compute_sidebar_layout` 与既有单测均已引用 `AGENT_ROW_HEIGHT` / `AGENT_ROW_GAP` 常量，需核对全部布局计算与测试保持全绿。
2. **交接链紧邻排序（纯函数 `order_project_agents`）**：
   - 输入：该项目当前可见的 `(session.id, agent, status, handover_from, handover_generation)` 列表（按原有 `session.id` 升序）。
   - 规则：保持无交接父节点（或父节点已不在当前项目可见）的顶层节点相对顺序不变；对于任意存在可见父节点的接棒会话，将其插入到父节点的**正上方**（同一父节点有多个子会话时，更新的排更上；链式 `A -> B -> C` 最终呈现自上而下 `C` -> `B` -> `A`，与参考截图 2 的 `接棒 #2` 在上、`已交棒` 在下完全一致）。
3. **两行 `agent_node` 布局与双徽章**：
   - 左侧图标框：`28×28` 圆角 `8.0` 容器（暗底 `SURFACE` + 细边框 `LINE`；选中或处于交接链路时轻微提亮边框），居中放置 `18×18` Agent 产品图标。记录图标中心相对 `project-agents` 的精确 X 坐标常量（如 `AGENT_ICON_CENTER_X = AGENT_TREE_PL + 10.0 + 14.0`）。
   - 右侧 `col().grow(1.0).min_w(0.0).gap(3.0)`：
     - **第 1 行**（`row().gap(6.0).center_y()`）：
       - 徽章（仅参与交接的会话显示）：
         - 若 `handover_generation = Some(n)`：绿色胶囊 `接棒 #{n}`（字号 `10.5`，色 `COMPLETE`，底 `color_alpha(COMPLETE, 0.14)`，边 `color_alpha(COMPLETE, 0.45)`，`px(5.0)`，`h(18.0)`，`radius(5.0)`）。
         - 否则若该会话是当前项目内某个可见会话的 `handover_from`：灰色胶囊 `已交棒`（字号 `10.5`，色 `MUTED`，底 `color_alpha(RAISED, 0.85)`，边 `color_alpha(LINE, 0.65)`）。
         - （若同一节点既是上一棒的接棒者、又继续交棒给下一棒，如 `A -> B -> C` 中的 `B`，优先显示 `接棒 #2`，并在 `help` tooltip 标注完整链路「承接自 A · 已交棒给 C」。）
       - 会话标题：`<Agent> · <id>`（13px，单行截断，tooltip 附带交接来源信息）。
     - **第 2 行**：状态指示 `status_chip(status, status_label(status))`（紧凑 `11.5px`）。
4. **图标间竖向绿色关联箭头 `project_handover_links`**：
   - 叠加在 `project-agents-{index}` 内的 `canvas(Shape)`（位于 `project_agent_tree_guides` 之上，不遮挡节点文字）。
   - 遍历所有两端均在当前可见有序列表中的交接边 `(src_idx, dst_idx)`：
     - 图标框在 `project-agents` 局部坐标中的中心 Y 为 `row_mid_y(i) = i as f32 * (AGENT_ROW_HEIGHT + AGENT_ROW_GAP) + AGENT_ROW_HEIGHT * 0.5`，图标框半高 `ICON_BOX_HALF = 14.0`。
     - **相邻行（主路径，`src_idx == dst_idx + 1`，即旧会话在下、新会话在正上方）**：
       - 在 `x = AGENT_ICON_CENTER_X` 处画一条绿色（`COMPLETE` `0x8fdca0`）竖线，从 `y_start = row_mid_y(src_idx) - ICON_BOX_HALF - 1.0` 连至 `y_end = row_mid_y(dst_idx) + ICON_BOX_HALF + 1.0`。
       - 在竖线中点 `mid_y = (y_start + y_end) * 0.5` 绘制向上方向小箭头 `^`（`[x - 3.5, mid_y + 3.0] -> [x, mid_y - 1.5] -> [x + 3.5, mid_y + 3.0]`，线宽 `1.5`，`LineCap::Round`）。
     - **非相邻行（同一旧会话扇出多个新会话的少数场景）**：
       - 从源图标左侧边缘轻微向外偏出圆角绕轨（避开中间节点图标框），向上连至目标图标左侧边缘并绘制指向箭头，保证不穿过中间图标。
   - **视觉边界**：当任一端会话被关闭、退出或迁出当前项目时，该条连线自动不再绘制，不出现悬空线段。

---

## 6. 边界与异常场景核对表

- [ ] 原会话发提示词前处于 `Status::Done`，不会误判为已完成；极快回复跳过 `Working` 时通过 `nonce` 命中正常推进。
- [ ] 同项目同时运行 2 个以上同类 Agent（例如 2 个 Codex）时，借助 `nonce` + `session_id` + `reply_to`/`turn_id`，摘要提取零串台。
- [ ] `OpenCode` / `Kimi` 无 Hook，走 `logical_lines` + 独立行哨兵 + 400ms 静默防抖正常提取，且不会误匹配单行提示词回显。
- [ ] 原会话或新会话中途进入 `Status::Blocked` 时绝不自动确认，提示人工处理，处理后自动续跑。
- [ ] 交接进行中用户点击「取消」、关闭原终端或关闭项目时，后台任务 cleanly 中止，不泄漏悬空状态或误弹新会话。
- [ ] 摘要已生成但目标 Agent 未安装/启动超时时，交接文档已落盘且 `handover_fallback` 允许用户一键查看/复制摘要。
- [ ] 左侧玻璃选中胶囊（`sidebar_glass_pill`）与项目流光边框（`project_border_beam`）在新 `AGENT_ROW_HEIGHT` / `AGENT_ROW_GAP` 与交接链排序下坐标严丝合缝。

---

## 7. 验证与验收标准

实施完成后必须依次执行以下验证并确认全部通过：

### 7.1 自动化测试与静态检查

```powershell
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

新增单元测试覆盖清单：
1. `src/handover.rs`：
   - 单行提示词不包含 `\r`/`\n` 且包含完整用户原文与 `nonce`；
   - `extract_screen_summary`：软折行拼接、提示词单行回显防自匹配、TUI 边框前缀剥离、多闭合块取最后一块、缺失结束标记返回 `None`；
   - `validate_summary`：拒绝空文本与取消报错短句；
   - `build_target_delivery_line`：含/不含下一阶段目标均为单行且无控制字符；
   - `write_handover_doc`：正确生成 Markdown 文档并原子落盘。
2. `src/projects.rs`：
   - `find_handover_reply_in_ledger`：同项目双会话并发写入时按 `nonce + session_id + reply_to/turn_id` 精确提取，且忽略 `seq <= baseline_seq` 的历史记录。
3. `src/launch.rs`：
   - `powershell_for_agent` 覆盖全部 5 种 `Agent` 的白名单候选命令与 `-NoExit` 启动脚本。
4. `src/ui.rs`：
   - `order_project_agents`：单链 `A -> B -> C` 呈 `C / B / A` 排列，独立会话保持原序，扇出不丢节点；
   - 右键菜单含「交接至新会话」，`Working`/`Blocked` 状态禁用；
   - 弹窗默认选中原 Agent、可切换其他 Agent、可编辑「下一阶段目标」、按 `Esc` 关闭；
   - 左侧 `接棒 #2` / `已交棒` 徽章与 `project-handover-links-*` 在两端可见时渲染、关闭一端后自动消失；
   - 既有 `compute_sidebar_layout` 与 `expanded_project_tree_guides_keep_agent_rows_aligned` 单测全绿。

### 7.2 Release 构建与真实 UI / 端到端验收

1. 如旧版 `target\release\agent-workbench.exe` 正在运行，先通过顶栏「退出」关闭进程，避免链接被锁。
2. 执行 `cargo build --release --locked`。
3. 启动 `.\target\release\agent-workbench.exe` 实测：
   - 同 Agent 交接（如 `Codex -> Codex`）与跨 Agent 交接（如 `Codex -> Claude Code` 或 `Antigravity -> Codex`）。
   - 核验实际渲染画面并截图确认：
     - 交接弹窗与参考截图 1 结构、配色、对齐一致；
     - 左侧列表 `接棒 #2`、`已交棒` 与图标间绿色竖向向上箭头位置精准、不遮挡文字、不与项目左侧树干和玻璃胶囊冲突；
     - 新会话仅收到 1 行读取引导、终端不刷屏，且点击顶栏「交接文档」可完整查看并复制交接摘要。
