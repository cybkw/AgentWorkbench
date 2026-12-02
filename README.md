# Agent Workbench for Windows

独立的 Windows x64 多 Agent CLI 桌面工作台。通过 Rune 绘制界面，直接调用 Windows ConPTY 运行交互式终端。项目、终端进程和对话列表各自独立。

## 运行

从本仓库根目录打开 PowerShell。构建固定使用 Rust 1.99.1 和 Windows MSVC 工具链，需要 Visual Studio 的 C++ 构建工具与 Windows SDK。

```powershell
cargo build --release --locked
& .\target\release\agent-workbench.exe
```

该构建命令会同时生成桌面端 `target\release\agent-workbench.exe` 与配套命令行采集工具 `target\release\agent-workbench-cli.exe`。复制到新电脑或移动目录时，将这两个 `.exe` 保持在同一目录即可开箱即用，无需额外安装旧版 `agents-go`／`herdr` 或配置全局 `PATH`。更新时继续执行同一条构建命令覆盖现有产物；如果工作台还在运行，先在顶栏点击「退出」。

「新建项目」在当前目录打开 PowerShell。它优先使用所选终端最近报告的目录，其次使用所选项目的工作目录，最后使用工作台启动目录。若目录已作为项目添加，就在该项目下增加一个终端。「添加项目」通过文件夹选择器添加其他目录。

点击项目根节点右侧的「＋」，即可在该项目的工作目录打开 PowerShell，再输入 `codex`、`claude`、`agy` 等命令。项目名称、路径与对话记录始终锁定为添加项目时的根目录；在项目内部子目录切换时，会记住最新的子目录作为默认启动位置。如果终端 `cd` 离开当前项目根目录（进入另一个项目或目录），终端顶部会提示当前位置并提供一键「迁入」或「添加并切到」按钮，仅将该终端切入目标项目而不影响原项目及其他终端。项目树会在名称前显示检测到的 Agent 的产品图标，支持 Codex、Claude Code、Antigravity、OpenCode 和 Kimi Code。转圈表示正在执行任务，绿点表示任务完成，橙色菱形表示等待人工确认。点击左侧的待确认提示可切到对应终端。有多个待确认会话时，连续点击可逐个查看。普通 PowerShell 可从右侧标签页切换。

拖动项目列表右侧的分隔线即可调整宽度。

右键 Agent 节点可关闭对应终端。右键项目可置顶、取消置顶或关闭。置顶随项目列表保存。关闭项目会结束该项目的终端，并把项目从列表中移除。项目目录和历史记录可在重新添加该目录后继续访问。

右键空闲的 Agent 节点，选择「交接至新会话」，可沿用当前 Agent 或换另一种 Agent 接棒，并选填下一阶段目标。工作台从原会话提取摘要，把摘要和可用的 Git 变更快照保存到项目的 `.agents-go/handovers/`，然后在原工作目录启动新会话并发送一行读取引导。已有的会话保留在项目树中，接棒会话显示编号和关联箭头。新会话顶部的「交接文档」可查看和复制正文。遇到目录信任或工具审批时，交接会暂停，等待你在终端中处理。

切换项目或标签页时，终端进程继续运行。点击窗口右上角的「×」会最小化到任务栏，顶栏的「退出」会结束工作台及它启动的终端。

终端工具栏的青色「复制屏幕」按钮会复制当前可见内容。拖选文字后，按钮变为「复制选中文字」，也可用 `Ctrl+C`、`Ctrl+Shift+C` 或右键复制。没有选中文字时，`Ctrl+C` 仍用于中断终端中的命令。

点击终端标签右侧的红色「×」会弹出关闭确认。点击「关闭终端」后，标签会关闭，其中仍在运行的进程会结束。点击「取消」或按 `Esc` 可继续使用会话。

### 查看终端上下文

鼠标停在右侧终端上时，用滚轮或拖动右侧滚动条查看上下文。终端获得焦点后，可用 `Shift+Page Up` 和 `Shift+Page Down` 翻页。点击滚动条下方的「↓」可回到最新输出。运行中的终端最多保留最近 2,000 行滚出屏幕的内容。终端退出后，标签保留最后一屏和已识别的 Codex 消息摘要。工作台最多保留 8 个已退出的标签，优先保留正在查看的标签。

右侧用 60 个逻辑像素高的亮青色滑块指示滚动位置。有可滚动内容时，拖动滑块或使用滚轮会实时更新位置。滚动条下方显示当前位置百分比，鼠标悬停可查看当前显示的行号范围。`100%` 表示位于最新输出。全屏应用管理自己的滚动位置时，滑块停在轨道底部，百分比显示为 `—`。

滚动条旁的「对话目录」按顺序编号，显示从 Codex 画面识别到的已提交消息摘要，支持全屏和 `codex --no-alt-screen`。点击任一条目，左侧终端会定位并高亮原行。普通缓冲区直接滚动，全屏模式在同一区域显示保留的终端画面，可按 `Esc` 或点击「↓」返回实时输出。原始上下文超出保留范围时仍可查看消息摘要。运行中的终端最多保留最近 2,000 条已识别消息和最多 128 个全屏画面，画面内存上限为 8 MiB。恢复会话时，列表从当前终端可识别的输出开始记录。

## 项目对话记录

「对话记录」按会话列出所选目录 `.agents-go/history.jsonl` 以及本机 Antigravity CLI 原生对话存储（`%USERPROFILE%\.gemini\antigravity-cli`）中属于该项目的消息，支持查看正文和手动刷新。大历史文件显示最近 32 MiB 范围内最多 10 万条完整记录。较早的消息可在原始历史文件中查看。长消息可点击「查看全文」分段阅读或一次复制全文。项目列表持久保存在 `%LOCALAPPDATA%\AgentWorkbench\projects.json`。

工作台在启动或添加项目时，会在后台自动通过同目录的 `agent-workbench-cli.exe` 为项目安装／升级 Codex（`.codex/hooks.json`）、Claude Code（`.claude/settings.local.json`）和 Antigravity CLI（`.agents/hooks.json`）的采集 Hook，以及显式恢复技能（Codex `$project-resume`、Claude `/project-resume`），并平滑替换旧版 `herdr` 的受管条目、保留用户自定义 Hook 与既有账本。重开对应 Agent 会话（Codex 需通过 `/hooks` 信任新配置）后，新提交的消息与每轮最终回复会自动写入 `.agents-go/history.jsonl`。也可手动执行：

```powershell
& .\target\release\agent-workbench-cli.exe context enable --project .
```

点击对话详情的「续接历史会话」，或通过列表的「⋯」及右键菜单选择同一操作，即可在新终端使用所选会话的 ID 和记录的工作目录继续。选中 Antigravity 对话时，工作台会运行 `agy --conversation <会话 ID>`。加载完整历史时，缺少工作目录的旧记录使用项目原目录。只加载近期记录时，续接需要近期记录中包含会话的工作目录。续接还需要当前 CLI 配置中仍保留该原生会话。

右键点击对话，或从对话列表的「⋯」菜单选择「删除对话记录…」，确认后即可从本机工作台移除整段会话。删除范围仅限当前项目在工作台中的对话列表。

### 使用其他 Codex 账号继续

在「对话记录」中右键 Codex 会话，打开「使用其他账号继续」，选择目标账号。工作台会列出用户目录中 `.codex-account-*` 命名的配置目录，例如账号 A 和 B。自定义目录可通过「选择其他配置目录…」打开。

工作台使用目标账号核验原会话 ID，找到会话后在续接所用的工作目录启动 `codex fork`。新会话继承原对话历史，并带有来源会话关联。

也可在 PowerShell 手动用账号 B 接手续作。将示例中的目录和会话 ID 换成原会话的实际值，`CODEX_HOME` 在当前 PowerShell 及其子进程中生效。

```powershell
Set-Location -LiteralPath '<原会话工作目录>'
$env:CODEX_HOME = Join-Path $env:USERPROFILE '.codex-account-b'
Remove-Item Env:CODEX_SQLITE_HOME -ErrorAction SilentlyContinue
codex fork '<账号 A 的原会话 ID>'
```

目标账号找不到原生会话时，可在原项目目录用目标账号启动新的 `codex` 会话，在对话框输入 `$project-resume` 和要接手的任务。工作台自动启用项目消息采集后，`$project-resume` 会调用配套 `agent-workbench-cli.exe` 读取项目账本中的近期编号记录。

## 验证

```powershell
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

终端后端测试使用真实 ConPTY 和 PowerShell，覆盖工作目录、中文与 emoji 往返、窗口尺寸及关闭。项目测试覆盖历史分组、并发读写与损坏记录。Rune 版界面使用项目列表、终端和对话详情布局，技术栈参考见 [oneAI](https://github.com/Qingxuan365/oneAI/tree/44d4f2321ebea745202827031e2216b1a5e8fcd5)、[Rune](https://github.com/anomalyco/rune/tree/02042d8e7cf1dea94eb3e84879b228e8de6b8324) 和 [微软 ConPTY 文档](https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session)。

产品图标用于标识本地启动的 CLI。来源为 [Codex Windows 应用包](https://openai.com/codex/)、[Claude Code 文档](https://code.claude.com/docs/en/overview)、[Antigravity 媒体资源](https://antigravity.google/press)、[OpenCode 仓库图标](https://github.com/anomalyco/opencode/blob/dev/packages/ui/src/assets/favicon/favicon-96x96-v3.png) 和 [Kimi Code 仓库图标](https://github.com/MoonshotAI/kimi-code/tree/main/KIMI%20CODE%20LOGO)。
