# AWok 项目规范

## 项目定位

AWok 是独立的 Windows x64 多 Agent CLI 桌面工作台，使用 Rust（2024 edition，工具链由 `rust-toolchain.toml` 锁定为 `1.99.1`）开发。界面通过 Rune 绘制，终端直接调用 Windows ConPTY，项目、终端进程与对话历史相互解耦。功能与交互细节见 `README.md`。

## 核心顶层目录

- `src/`：应用状态与事件轮询、Rune 界面与终端视图、ConPTY 进程管理、Agent 状态识别、项目历史加载（含 Antigravity 原生历史），以及共享 `project_context` 模块（Hook 安装、编号账本、手动恢复技能与 `src/bin/awok-cli.rs` 配套 CUI 入口）。
- `tests/`：基于真实 Windows PowerShell 管道的 CLI Hook 集成测试。
- `assets/`：窗口与各 Agent 产品图标资源，通过 `include_bytes!` 和 `app.rc` 静态嵌入。

## 开发约定与坑点

- **锁定构建**：编译、测试和检查统一携带 `--locked`，依赖 Windows MSVC 工具链与 Windows SDK。
- **功能变更递增版本**：每次修改现有功能（含修复）或新增功能，都在同一次变更中递增 `Cargo.toml` 的 `[package].version`，默认将补丁号加一，并同步更新 `Cargo.lock` 的 `awok` 包版本。桌面端和 CLI 共用该版本号。
- **Rune 图形选型**：静态精致图标使用 `Icon` + `icon(&ICON, size)`（抗锯齿 SVG 光栅化，支持平滑圆角与 `fill-opacity`）；动态几何路径或导轨连线使用 `canvas(Shape)` 或布局元素组合。
- **侧栏绝对定位耦合**：`src/ui.rs` 的玻璃胶囊与流光边框按固定高度和缩进常量（`PROJECT_ROW_HEIGHT`、`AGENT_ROW_HEIGHT`、`AGENT_TREE_ML`、`AGENT_TREE_PL` 等）计算绝对位置；调整侧栏尺寸或缩进时同步更新 `compute_sidebar_layout` 与对应单元测试。
- **双二进制部署**：`cargo build --release --locked` 同目录产出 `AWok.exe`（GUI）与 `AWok-cli.exe`（Console CLI）；桌面端自动定位同目录 CLI 写入项目 Hook 与 `project-resume` 技能，迁移到新 PC 需同时携带两者。
- **覆盖可执行文件**：重新执行 `cargo build --release --locked` 前，若 `target\release\AWok.exe` 正在运行，需先通过顶栏「退出」关闭进程，防止链接被文件锁阻塞。
- **本地数据兼容**：项目列表持久化于 `%LOCALAPPDATA%\AgentWorkbench\projects.json`，对话历史读取项目目录 `.agents-go/history.jsonl` 并合并本机 Antigravity CLI 原生对话，变更序列化结构或 Hook 标记时保持向后兼容。

## 常用命令与验证

```powershell
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
```

## 项目红线

- 未经明确要求，不擅自升级 `Cargo.toml` / `Cargo.lock` 中的 `rune` revision 或 `[patch.crates-io]`。
- UI 改动完成后须结合真实渲染画面或截图验收视觉效果，不以编译通过代替界面验收。
