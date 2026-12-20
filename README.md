# AWok

AWok 是独立的 Windows x64 多 Agent CLI 桌面工作台。通过 Rune 绘制界面，直接调用 Windows ConPTY 运行交互式终端。项目、终端进程和对话列表各自独立。

## 运行

从本仓库根目录打开 PowerShell。构建固定使用 Rust 1.99.1 和 Windows MSVC 工具链，需要 Visual Studio 的 C++ 构建工具与 Windows SDK。

```powershell
cargo build --release --locked
& .\target\release\AWok.exe
```

该构建命令会同时生成桌面端 `target\release\AWok.exe` 与配套命令行采集工具 `target\release\AWok-cli.exe`。复制到新电脑或移动目录时，将这两个 `.exe` 保持在同一目录即可开箱即用，无需额外安装旧版 `agents-go`／`herdr` 或配置全局 `PATH`。更新时继续执行同一条构建命令。升级到 AWok 时，启动 `AWok.exe` 即可使用原有项目列表，项目的受管 Hook 和恢复技能会自动更新为 `AWok-cli.exe`。如果 AWok 还在运行，先点击标题栏的「×」，再选择「完全退出」。

「新建项目」在当前目录打开 PowerShell。它优先使用所选终端最近报告的目录，其次使用所选项目的工作目录，最后使用 AWok 的启动目录。若目录已作为项目添加，就在该项目下增加一个终端。「添加项目」通过文件夹选择器添加其他目录。

左侧「项目」标题行从左到右依次是「新建」「添加」「设置」和「收起项目树」。点击齿轮按钮可查看工作台功能介绍和当前版本，点击「关闭」或按 `Esc` 返回。收起项目树后，点击窄栏顶部的展开按钮即可恢复。

点击项目根节点右侧的「＋」（或右键项目选择「新建终端…」），会弹出环形启动轮盘，仅展示本机已检测到的已集成 Agent CLI（Codex、Claude Code、Antigravity、OpenCode、Kimi Code）以及普通 PowerShell 终端（`>_`）。若所选 Agent 检测到多个本地配置账号（例如 Codex 的默认目录 `~/.codex` 与 `%USERPROFILE%\.codex-account-*`），点击后会进一步展开账号选择面板，按所选账号启动并在侧栏会话行与顶栏持续显示对应账号角标和胶囊标签；仅单账号时点击即直接启动。项目名称、路径与对话记录始终锁定为添加项目时的根目录；在项目内部子目录切换时，会记住最新的子目录作为默认启动位置。如果终端 `cd` 离开当前项目根目录（进入另一个项目或目录），终端顶部会提示当前位置并提供一键「迁入」或「添加并切到」按钮，仅将该终端切入目标项目而不影响原项目及其他终端。项目树会在名称前显示检测到的 Agent 的产品图标，支持 Codex、Claude Code、Antigravity、OpenCode 和 Kimi Code。蓝色像素方块动效表示正在执行任务，绿点表示任务完成，橙色菱形表示等待人工确认。点击待确认提示可在项目树中依次定位对应的会话行。展开项目后，点击会话行即可切换 Agent 或 PowerShell 终端。

AWok 打开的 Agent 终端默认使用各 CLI 的完全授权或自动批准模式，包括新建、交接、续接历史和 Codex 分叉。Codex 跳过工具审批与沙箱，Claude Code 和 Antigravity 跳过工具权限审批，OpenCode 和 Kimi Code 使用 `--auto`。OpenCode 仍执行显式拒绝规则。普通 PowerShell 使用常规启动方式。

双击终端输出中带下划线的路径或 HTTP(S) 网址，即可用系统默认应用打开。相对路径先从当前会话的工作目录查找，再从项目根目录查找。`workflow/02-选题.md:34` 会打开对应的 Markdown 文件。带空格的路径可用引号或反引号包住。

拖动项目列表右侧的分隔线即可调整宽度。

在侧栏搜索项目名、目录、Agent、会话名或 `#编号`，按 `Enter` 进入匹配项。按 `Esc` 清空搜索并返回当前终端。`Ctrl+Shift+K` 可直接打开搜索，项目树收起时也可使用。焦点在终端外时还可以按 `Ctrl+K`。终端中的 `Ctrl+K` 仍由命令行处理。

右键 Agent 会话行可选择「重命名…」，自定义名称随该终端会话保留，清空名称即可恢复默认。右键会话行也可关闭对应终端。右键项目可置顶、取消置顶或关闭。置顶随项目列表保存。关闭项目会结束该项目的终端，并把项目从列表中移除。项目目录和历史记录可在重新添加该目录后继续访问。

右键空闲的 Agent 节点，选择「交接至新会话」，可沿用当前 Agent 或换另一种 Agent 接棒，并选填下一阶段目标。AWok 从原会话提取摘要，把摘要和可用的 Git 变更快照保存到项目的 `.agents-go/handovers/`，然后在原工作目录启动新会话并发送一行读取引导。项目下的所有终端会话默认按创建时间倒序排列（最新在最上）；新旧会话交接后仍保留原会话，并将接棒会话与原会话紧密聚合在一起，在两者之间显示绿色已交接连接线标识，同时分别标注「接棒 #N」与「已交接」徽章。新会话顶部的「交接文档」可查看和复制正文。遇到目录信任或工具审批时，交接会暂停，等待你在终端中处理。

配置了多个 Codex 账号时，选择 Codex 作为交接目标即可在弹窗中切换账号。Codex 会话默认沿用当前账号，从其他 Agent 接棒时预选默认账号。

一项工作完成后，右键空闲的 Agent 节点并选择「发起审查…」。从已安装的其他类型 Agent 中选择审查者，可选填审查重点。AWok 将原会话提供的任务要求、交付内容、验证记录和可用的 Git 快照保存到 `.agents-go/reviews/`，随后在原工作目录启动独立的审查会话。审查提示要求核对实际产物、按严重程度报告问题和证据，并列出验证缺口，期间不修改项目文件。结论显示在审查会话中，顶部「审查材料」可查看和复制材料。选择 Codex 审查时也可以切换账号。

标题栏左侧显示 `AWok / 项目名称` 和工作目录。点击复制图标可复制路径，窄窗下只保留图标。右侧提供「终端」和「对话记录」切换入口。在终端视图中，标题栏中央显示当前会话的图标、名称、编号和状态。切换项目或会话时，终端进程继续运行。点击窗口右上角的「×」会打开退出确认。选择「最小化到托盘」可保留后台终端，选择「完全退出」会结束 AWok 及其启动的终端。

同时运行多个终端时，宽窗默认在右侧显示「并行监看」，待确认会话排在最前。点卡片切换终端，再点工具栏的「返回 #编号」切回。窄窗底部最多显示两条待确认摘要，点击「并行监看」可打开浮层。收起摘要后，重新打开监看可恢复显示。

点击侧栏琥珀色横幅查看全部待确认会话，右侧定位按钮只在项目树中逐个定位。摘要来自终端最近的输出。选择会话只切换焦点，确认操作仍需在对应终端中完成。

Codex 和 Antigravity 会话的名称后显示账号剩余额度，例如 `5h 10% 7d 12%`。短周期用青色，周额度用淡紫色。选择会话时自动读取，后台每 5 分钟刷新。Antigravity 按周期显示账号各模型组中最低的剩余百分比。悬停可查看更新时间和刷新状态。

终端内容区右上角的「复制屏幕」按钮会复制当前可见内容。拖选文字后，按钮变为「复制选中文字」，也可用 `Ctrl+C`、`Ctrl+Shift+C` 或右键复制。没有选中文字时，`Ctrl+C` 仍用于中断终端中的命令。

鼠标悬停在会话行时，点击右侧的「×」会弹出关闭确认。点击「关闭终端」后，会话会从项目树中移除，其中仍在运行的进程会结束。点击「取消」或按 `Esc` 可继续使用会话。

### 查看终端上下文

鼠标停在右侧终端上时，用滚轮或拖动右侧滚动条查看上下文。终端获得焦点后，可用 `Shift+Page Up` 和 `Shift+Page Down` 翻页。点击滚动条下方的「↓」可回到最新输出。运行中的终端最多保留最近 2,000 行滚出屏幕的内容。终端退出后，项目下的会话行仍可打开最后一屏和已识别的提示词摘要。AWok 最多保留 8 个已退出的会话，优先保留正在查看的会话。

右侧用 60 个逻辑像素高的亮青色滑块指示滚动位置。有可滚动内容时，拖动滑块或使用滚轮会实时更新位置。滚动条下方显示当前位置百分比，鼠标悬停可查看当前显示的行号范围。`100%` 表示位于最新输出。全屏应用管理自己的滚动位置时，滑块停在轨道底部，百分比显示为 `—`。

终端的「提示词足迹」按提交顺序编号，显示当前 Codex 或 Antigravity CLI 终端的用户提示词摘要。Codex 支持全屏和 `codex --no-alt-screen`。Antigravity 由项目采集 Hook 确认提交，从 AWok 中新启动或续接的终端开始记录。出现首条足迹后，点终端顶部的「提示词足迹」可以展开或收起列表。窄窗或右侧空间不足时，足迹会显示在终端下方。点一条足迹可定位并高亮原行。普通缓冲区直接滚动，全屏模式在终端区域显示保留的画面，可按 `Esc`、点击「返回实时」或「↓」返回实时输出。终端回显无法唯一定位或超出保留范围时仍可查看摘要。运行中的终端最多保留最近 2,000 条提示词摘要和 128 个全屏画面，画面内存上限为 8 MiB。

## 项目对话记录

「对话记录」按会话列出所选目录 `.agents-go/history.jsonl` 以及本机 Antigravity CLI 原生对话存储（`%USERPROFILE%\.gemini\antigravity-cli`）中属于该项目的消息，支持按 Agent 筛选，也可搜索会话 ID、标题和消息正文。搜索范围与已加载的记录一致。点复制图标可复制会话 ID 或单条消息。大历史文件显示最近 32 MiB 范围内最多 10 万条完整记录。较早的消息可在原始历史文件中查看。长消息可点击「查看全文」分段阅读或一次复制全文。项目列表持久保存在 `%LOCALAPPDATA%\AgentWorkbench\projects.json`。

AWok 在启动或添加项目时，会在后台自动通过同目录的 `AWok-cli.exe` 为项目安装／升级 Codex（`.codex/hooks.json`）、Claude Code（`.claude/settings.local.json`）和 Antigravity CLI（`.agents/hooks.json`）的采集 Hook，以及显式恢复技能（Codex `$project-resume`、Claude `/project-resume`），并平滑替换旧版 `herdr` 的受管条目、保留用户自定义 Hook 与既有账本。重开对应 Agent 会话（Codex 需通过 `/hooks` 信任新配置）后，新提交的消息与每轮最终回复会自动写入 `.agents-go/history.jsonl`。也可手动执行：

```powershell
& .\target\release\AWok-cli.exe context enable --project .
```

点击对话详情的「续接历史会话」，或通过列表的「⋯」及右键菜单选择同一操作，核对弹窗中的会话与工作目录，确认后在新终端继续。已有终端会保留。按 `Esc` 可取消。选中 Antigravity 对话时，AWok 会运行 `agy --conversation <会话 ID> --dangerously-skip-permissions`。加载完整历史时，缺少工作目录的旧记录使用项目原目录。只加载近期记录时，续接需要近期记录中包含会话的工作目录。续接还需要当前 CLI 配置中仍保留该原生会话。

右键点击对话，或从对话列表的「⋯」菜单选择「删除对话记录…」，确认后即可从本机 AWok 移除整段会话。删除范围仅限当前项目在 AWok 中的对话列表。

### 使用其他 Codex 账号继续

在「对话记录」中右键 Codex 会话，打开「使用其他账号继续」，选择目标账号。AWok 会列出用户目录中 `.codex-account-*` 命名的配置目录，例如账号 A 和 B。自定义目录可通过「选择其他配置目录…」打开。

AWok 使用目标账号核验原会话 ID，找到会话后在续接所用的工作目录启动 `codex fork`。新会话继承原对话历史，并带有来源会话关联。

也可在 PowerShell 手动用账号 B 接手续作。将示例中的目录和会话 ID 换成原会话的实际值，`CODEX_HOME` 在当前 PowerShell 及其子进程中生效。

```powershell
Set-Location -LiteralPath '<原会话工作目录>'
$env:CODEX_HOME = Join-Path $env:USERPROFILE '.codex-account-b'
Remove-Item Env:CODEX_SQLITE_HOME -ErrorAction SilentlyContinue
codex fork '<账号 A 的原会话 ID>'
```

目标账号找不到原生会话时，可在原项目目录用目标账号启动新的 `codex` 会话，在对话框输入 `$project-resume` 和要接手的任务。AWok 自动启用项目消息采集后，`$project-resume` 会调用配套 `AWok-cli.exe` 读取项目账本中的近期编号记录。

## 验证

```powershell
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

终端后端测试使用真实 ConPTY 和 PowerShell，覆盖工作目录、中文与 emoji 往返、窗口尺寸及关闭。项目测试覆盖历史分组、并发读写与损坏记录。Rune 版界面使用项目列表、终端和对话详情布局，技术栈参考见 [oneAI](https://github.com/Qingxuan365/oneAI/tree/44d4f2321ebea745202827031e2216b1a5e8fcd5)、[Rune](https://github.com/anomalyco/rune/tree/02042d8e7cf1dea94eb3e84879b228e8de6b8324) 和 [微软 ConPTY 文档](https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session)。

产品图标用于标识本地启动的 CLI。来源为 [Codex Windows 应用包](https://openai.com/codex/)、[Claude Code 文档](https://code.claude.com/docs/en/overview)、[Antigravity 媒体资源](https://antigravity.google/press)、[OpenCode 仓库图标](https://github.com/anomalyco/opencode/blob/dev/packages/ui/src/assets/favicon/favicon-96x96-v3.png) 和 [Kimi Code 仓库图标](https://github.com/MoonshotAI/kimi-code/tree/main/KIMI%20CODE%20LOGO)。
