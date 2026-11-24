# Agent Workbench for Windows

独立的 Windows x64 多 Agent CLI 桌面工作台。通过 Rune 绘制界面，直接调用 Windows ConPTY 运行交互式终端。项目、终端进程和对话列表各自独立。

## 运行

从本仓库根目录打开 PowerShell。构建固定使用 Rust 1.99.1 和 Windows MSVC 工具链，需要 Visual Studio 的 C++ 构建工具与 Windows SDK。

```powershell
cargo build --release --locked
& .\target\release\agent-workbench.exe
```

「新建项目」在当前目录打开 PowerShell。它优先使用所选终端最近报告的目录，其次使用所选项目目录，最后使用工作台启动目录。若目录已在项目列表中，就在该项目下增加一个终端。「添加项目」通过文件夹选择器添加其他目录。

点击项目根节点右侧的「＋ 终端」，即可在该项目打开 PowerShell，再输入 `codex`、`claude`、`agy` 等命令。项目树会在名称前显示检测到的 Agent 的产品图标，支持 Codex、Claude Code、Antigravity、OpenCode 和 Kimi Code。转圈表示正在执行任务，绿点表示任务完成，红点表示等待人工确认。普通 PowerShell 可从右侧标签页切换。

拖动项目列表右侧的分隔线即可调整宽度。

右键 Agent 节点可关闭对应终端。右键项目可置顶、取消置顶或关闭。置顶随项目列表保存。关闭项目会结束该项目的终端，并把项目从列表中移除。项目目录和历史记录可在重新添加该目录后继续访问。

切换项目或标签页时，终端进程继续运行。关闭应用会结束由它启动的进程。

## 项目对话记录

「对话记录」按会话列出所选目录 `.agents-go/history.jsonl` 中的消息，支持查看正文和手动刷新。项目列表持久保存在 `%LOCALAPPDATA%\AgentWorkbench\projects.json`。

可在已有 Agents Go 的终端执行 `herdr context enable --project .` 为当前项目配置 Codex 和 Claude Code 的消息采集。此版本直接读取已有账本。对话续接和其他 CLI 的结构化历史采集尚未接入。

## 验证

```powershell
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

终端后端测试使用真实 ConPTY 和 PowerShell，覆盖工作目录、中文与 emoji 往返、窗口尺寸及关闭。项目测试覆盖历史分组、并发读写与损坏记录。Rune 版界面使用项目列表、终端和对话详情布局，技术栈参考见 [oneAI](https://github.com/Qingxuan365/oneAI/tree/44d4f2321ebea745202827031e2216b1a5e8fcd5)、[Rune](https://github.com/anomalyco/rune/tree/02042d8e7cf1dea94eb3e84879b228e8de6b8324) 和 [微软 ConPTY 文档](https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session)。

产品图标用于标识本地启动的 CLI。来源为 [Codex Windows 应用包](https://openai.com/codex/)、[Claude Code 文档](https://code.claude.com/docs/en/overview)、[Antigravity 媒体资源](https://antigravity.google/press)、[OpenCode 仓库图标](https://github.com/anomalyco/opencode/blob/dev/packages/ui/src/assets/favicon/favicon-96x96-v3.png) 和 [Kimi Code 仓库图标](https://github.com/MoonshotAI/kimi-code/tree/main/KIMI%20CODE%20LOGO)。
