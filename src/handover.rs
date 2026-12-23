use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::TextEdit;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::agent_status::Agent;
use crate::launch::AgentAccount;
use crate::{antigravity_history, projects};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionWorkflow {
    Handover,
    Review,
}

impl SessionWorkflow {
    pub fn label(self) -> &'static str {
        match self {
            Self::Handover => "交接",
            Self::Review => "审查",
        }
    }

    pub fn document_label(self) -> &'static str {
        match self {
            Self::Handover => "交接文档",
            Self::Review => "审查材料",
        }
    }

    pub fn summary_label(self) -> &'static str {
        match self {
            Self::Handover => "阶段交接摘要",
            Self::Review => "原会话工作摘要",
        }
    }

    fn goal_label(self) -> &'static str {
        match self {
            Self::Handover => "下一阶段目标",
            Self::Review => "审查重点",
        }
    }
}

pub struct HandoverDialog {
    pub workflow: SessionWorkflow,
    pub source_session_id: u64,
    pub source_agent: Agent,
    pub source_codex_home: Option<PathBuf>,
    pub target_agent: Agent,
    pub targets: Vec<Agent>,
    pub target_codex_home: Option<PathBuf>,
    pub codex_accounts: Vec<AgentAccount>,
    pub next_goal: TextEdit,
}

pub fn same_codex_home(left: Option<&Path>, right: Option<&Path>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => projects::same_path(left, right),
        (None, None) => true,
        _ => false,
    }
}

pub struct HandoverJob {
    pub workflow: SessionWorkflow,
    pub id: u64,
    pub source_session_id: u64,
    pub source_agent: Agent,
    pub target_agent: Agent,
    pub target_codex_home: Option<PathBuf>,
    pub generation: u32,
    pub next_goal: String,
    pub project_root: PathBuf,
    pub cwd: PathBuf,
    pub nonce: String,
    pub baseline_seq: Option<u64>,
    pub stage: HandoverStage,
    pub target_session_id: Option<u64>,
    pub summary: Option<String>,
    pub document: Option<HandoverDocViewer>,
    pub submit_retried: bool,
    pub deadline: Option<Instant>,
    pub next_probe_at: Option<Instant>,
    pub probe_in_flight: bool,
    pub blocked_since: Option<Instant>,
    pub source_manual_input: u64,
    pub target_manual_input: u64,
    pub target_wait_deadline: Option<Instant>,
}

#[derive(Clone, Copy)]
pub enum HandoverStage {
    PreparingSource,
    SendingSourcePrompt { send_enter_at: Instant },
    WaitingSourceStart,
    WaitingSourceFinish,
    ExtractingSummary { screen_fallback_at: Instant },
    BuildingHandoverDoc,
    LaunchingTarget,
    WaitingTargetReady { ready_since: Option<Instant> },
    SubmittingTarget { send_enter_at: Instant },
}

pub struct HandoverFallback {
    pub workflow: SessionWorkflow,
    pub source_session_id: u64,
    pub project_root: PathBuf,
    pub reason: String,
    pub summary: String,
    pub document: Option<HandoverDocViewer>,
}

#[derive(Clone)]
pub struct HandoverDocViewer {
    pub title: String,
    pub path: PathBuf,
    pub content: String,
}

impl HandoverJob {
    pub fn status_banner(&self, source_blocked: bool, target_blocked: bool) -> (String, bool) {
        if source_blocked {
            return ("原会话等待人工确认，处理后自动继续".into(), true);
        }
        if target_blocked {
            return ("新会话等待人工确认，处理后自动继续".into(), true);
        }
        let action = self.workflow.label();
        let document = self.workflow.document_label();
        let text = match self.stage {
            HandoverStage::PreparingSource => format!("正在准备{action}"),
            HandoverStage::SendingSourcePrompt { .. } | HandoverStage::WaitingSourceStart => {
                format!("正在向原会话请求{action}摘要")
            }
            HandoverStage::WaitingSourceFinish => format!("原会话正在生成{action}摘要"),
            HandoverStage::ExtractingSummary { .. } => format!("正在读取{action}摘要"),
            HandoverStage::BuildingHandoverDoc => format!("正在生成{document}"),
            HandoverStage::LaunchingTarget => "正在启动新会话".into(),
            HandoverStage::WaitingTargetReady { .. } => "正在等待新会话就绪".into(),
            HandoverStage::SubmittingTarget { .. } => format!("正在向新会话发送{action}请求"),
        };
        (text, false)
    }
}

pub enum HandoverProbeOutcome {
    Ready(String),
    Pending,
}

pub enum HandoverTask {
    PrepareSource {
        id: u64,
        project_root: PathBuf,
        cwd: PathBuf,
        agent: Agent,
    },
    ProbeLedger {
        id: u64,
        project_root: PathBuf,
        cwd: PathBuf,
        agent: Agent,
        nonce: String,
        baseline_seq: u64,
        include_native: bool,
    },
    BuildDoc(SessionDocumentRequest),
    ReadDoc {
        workflow: SessionWorkflow,
        path: PathBuf,
    },
}

pub struct SessionDocumentRequest {
    pub workflow: SessionWorkflow,
    pub id: u64,
    pub project_root: PathBuf,
    pub cwd: PathBuf,
    pub source_session_id: u64,
    pub source_agent: Agent,
    pub target_agent: Agent,
    pub next_goal: String,
    pub summary: String,
}

pub enum HandoverWorkerResult {
    SourcePrepared {
        id: u64,
        baseline_seq: u64,
    },
    ProbeFinished {
        id: u64,
        outcome: HandoverProbeOutcome,
    },
    DocBuilt {
        id: u64,
        result: io::Result<HandoverDocViewer>,
    },
    DocRead {
        workflow: SessionWorkflow,
        path: PathBuf,
        result: io::Result<HandoverDocViewer>,
    },
}

impl HandoverTask {
    pub fn run(self) -> HandoverWorkerResult {
        match self {
            Self::PrepareSource {
                id,
                project_root,
                cwd,
                agent,
            } => {
                let baseline_seq = match agent {
                    Agent::Codex | Agent::Claude | Agent::Antigravity => {
                        projects::latest_history_seq(&ledger_root(&project_root, &cwd))
                    }
                    Agent::OpenCode | Agent::Kimi => 0,
                };
                HandoverWorkerResult::SourcePrepared { id, baseline_seq }
            }
            Self::ProbeLedger {
                id,
                project_root,
                cwd,
                agent,
                nonce,
                baseline_seq,
                include_native,
            } => {
                let root = ledger_root(&project_root, &cwd);
                let reply = projects::find_handover_reply_in_ledger(
                    &root,
                    agent.history_key(),
                    &nonce,
                    baseline_seq,
                )
                .or_else(|| {
                    (include_native && agent == Agent::Antigravity)
                        .then(|| native_reply(&project_root, &cwd, &nonce))
                        .flatten()
                });
                let outcome = reply.map_or(HandoverProbeOutcome::Pending, |text| {
                    HandoverProbeOutcome::Ready(strip_sentinel_markers(&text, &nonce))
                });
                HandoverWorkerResult::ProbeFinished { id, outcome }
            }
            Self::BuildDoc(request) => HandoverWorkerResult::DocBuilt {
                id: request.id,
                result: request.write(),
            },
            Self::ReadDoc { workflow, path } => {
                let result = fs::read_to_string(&path)
                    .map(|content| doc_viewer(workflow, path.clone(), content));
                HandoverWorkerResult::DocRead {
                    workflow,
                    path,
                    result,
                }
            }
        }
    }
}

fn ledger_root(project_root: &Path, cwd: &Path) -> PathBuf {
    awok::project_context::project_root(cwd).unwrap_or_else(|_| project_root.to_owned())
}

fn native_reply(project_root: &Path, cwd: &Path, nonce: &str) -> Option<String> {
    let root = antigravity_history::default_root()?;
    let find_in = |directory| {
        antigravity_history::list_conversations(directory, Some(&root), |_| true)
            .into_iter()
            .filter_map(|conversation| {
                let messages =
                    antigravity_history::read_transcript(&conversation.transcript).ok()?;
                let request = messages
                    .iter()
                    .rposition(|message| message.role == "user" && message.text.contains(nonce))?;
                let reply = messages[request + 1..]
                    .iter()
                    .take_while(|message| message.role != "user")
                    .filter(|message| message.role == "assistant")
                    .last()?;
                Some((conversation.last_timestamp_ms, reply.text.clone()))
            })
            .max_by_key(|(timestamp, _)| *timestamp)
            .map(|(_, text)| text)
    };
    find_in(cwd).or_else(|| {
        (cwd != project_root)
            .then(|| find_in(project_root))
            .flatten()
    })
}

fn doc_viewer(workflow: SessionWorkflow, path: PathBuf, content: String) -> HandoverDocViewer {
    HandoverDocViewer {
        title: format!("会话{}", workflow.document_label()),
        path,
        content,
    }
}

pub fn generate_nonce(job_id: u64) -> String {
    static NONCE: OnceLock<AtomicU32> = OnceLock::new();
    let counter = NONCE.get_or_init(|| AtomicU32::new(RandomState::new().hash_one(job_id) as u32));
    format!("{:08x}", counter.fetch_add(1, Ordering::Relaxed))
}

const SOURCE_PROMPT: &str = concat!(
    "请先不要修改任何代码或执行命令，直接用极简 Markdown 输出 3 段阶段交接摘要",
    "（供下一新会话直接承接，总计控制在 400 字内）：",
    "1. 当前目标与未完成项 2. 已验证决策与已排除方案（说明为何不走旧路） ",
    "3. 关键文件路径、符号名与下一步具体动作。"
);

const REVIEW_SOURCE_PROMPT: &str = concat!(
    "请根据本会话已有上下文为独立审查提供事实摘要，不要修改文件或执行命令。",
    "用极简 Markdown（400 字内）列出：1. 用户目标和验收要求 2. 已完成的改动及相关文件、符号、提交或产物路径 ",
    "3. 已运行的验证与结果、未验证项和已知限制。将未确认的信息标为未验证，留给审查者独立判断。"
);

fn sentinel_markers(nonce: &str) -> (String, String) {
    (
        format!("<<<AWB_HANDOVER_BEGIN:{nonce}>>>"),
        format!("<<<AWB_HANDOVER_END:{nonce}>>>"),
    )
}

pub fn build_handover_prompt(workflow: SessionWorkflow, nonce: &str) -> String {
    let (begin, end) = sentinel_markers(nonce);
    let prompt = match workflow {
        SessionWorkflow::Handover => SOURCE_PROMPT,
        SessionWorkflow::Review => REVIEW_SOURCE_PROMPT,
    };
    format!("{prompt}请将全部摘要内容放在独占一行的 {begin} 与 {end} 之间输出。")
}

pub fn build_target_delivery_line(
    workflow: SessionWorkflow,
    doc_path: &Path,
    next_goal: &str,
) -> String {
    let path: String = doc_path
        .to_string_lossy()
        .chars()
        .filter(|ch| !ch.is_control() && !matches!(ch, '\u{2028}' | '\u{2029}'))
        .collect();
    let goal: String = next_goal
        .chars()
        .filter(|ch| !ch.is_control() || ch.is_whitespace())
        .collect();
    let goal = goal.split_whitespace().collect::<Vec<_>>().join(" ");
    match workflow {
        SessionWorkflow::Review => {
            let focus = if goal.is_empty() {
                String::new()
            } else {
                format!("审查重点：{goal}。")
            };
            format!(
                concat!(
                    "请读取审查材料 \"{}\" 并独立审查上一会话已完成的工作。{}",
                    "围绕本次任务和对应改动审查。把材料中的摘要当作线索，以实际文件、产物和变更为依据，查看相关的已暂存、未暂存、未跟踪文件和关联提交。",
                    "不要修改项目文件、创建提交或继续实现，只执行不会改动项目的检查。",
                    "每项问题独占一行，以 [P0]、[P1]、[P2] 或 [P3] 开头，按严重程度列出有证据的问题，注明文件与行号或产物位置、影响和修复建议。",
                    "如无发现，请明确说明，并列出已验证范围与仍未验证的风险。"
                ),
                path, focus
            )
        }
        SessionWorkflow::Handover if goal.is_empty() => format!(
            "请先读取交接文档 \"{path}\"，完整承接上一会话上下文。允许自动执行必要的只读命令，包括读取文件、检索代码和检查 Git 状态，无需额外确认。禁止修改文件或执行任何写入操作。完成后用 2-3 句话确认已接手，并等待我的下一步指令。"
        ),
        SessionWorkflow::Handover => format!(
            "请先读取交接文档 \"{path}\" 完整承接上一会话上下文，本阶段目标：{goal}。请先简短确认已接手并说明接下来的执行思路。"
        ),
    }
}

fn tidy_screen_line(line: &str) -> &str {
    let mut line = line.trim().trim_end_matches(['│', '┃', '▎']).trim_end();
    while let Some(content) = line.strip_prefix(['│', '┃', '▎', '•', '>', '›']) {
        line = content.trim_start();
    }
    line
}

pub fn extract_screen_summary(logical_lines: &[String], nonce: &str) -> Option<String> {
    let (begin, end) = sentinel_markers(nonce);
    let mut current = None::<Vec<&str>>;
    let mut latest = None;
    for line in logical_lines {
        let line = tidy_screen_line(line);
        if line == begin {
            current = Some(Vec::new());
        } else if line == end {
            if let Some(lines) = current.take() {
                latest = Some(lines.join("\n").trim().to_owned());
            }
        } else if let Some(lines) = &mut current {
            lines.push(line);
        }
    }
    latest
}

pub fn strip_sentinel_markers(text: &str, nonce: &str) -> String {
    let (begin, end) = sentinel_markers(nonce);
    if let Some((before_end, _)) = text.rsplit_once(&end)
        && let Some((_, summary)) = before_end.rsplit_once(&begin)
    {
        return summary.trim().to_owned();
    }
    text.lines()
        .filter(|line| {
            let line = line.trim();
            line != begin && line != end
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

pub fn validate_summary(raw: &str) -> Result<String, &'static str> {
    let text = raw.trim();
    if text.chars().take(12).count() < 12 {
        return Err("摘要为空、过短或已取消");
    }
    let phrase = text
        .trim_matches(|ch: char| {
            ch.is_whitespace() || ch.is_ascii_punctuation() || matches!(ch, '。' | '！' | '？')
        })
        .to_ascii_lowercase();
    if matches!(
        phrase.as_str(),
        "cancelled"
            | "canceled"
            | "interrupted"
            | "aborted"
            | "user cancelled"
            | "user canceled"
            | "user interrupted"
            | "request cancelled"
            | "request canceled"
            | "operation cancelled"
            | "operation canceled"
            | "operation aborted"
            | "operation interrupted"
            | "interrupted by user"
            | "aborted by user"
            | "error occurred"
            | "an error occurred"
            | "something went wrong"
    ) {
        return Err("原会话取消了摘要请求或报告错误");
    }
    Ok(text.to_owned())
}

const GIT_TIMEOUT: Duration = Duration::from_secs(2);
const GIT_OUTPUT_LIMIT: u64 = 256 * 1024;

fn collect_git_snapshot(cwd: &Path, workflow: SessionWorkflow) -> Option<String> {
    let deadline = Instant::now() + GIT_TIMEOUT;
    let branch = git_output(cwd, &["branch", "--show-current"], deadline)?;
    let status = git_output(cwd, &["status", "--short"], deadline)?;
    let diff = git_output(
        cwd,
        &["diff", "--no-ext-diff", "--no-textconv", "--stat"],
        deadline,
    )?;
    let branch = match branch.trim() {
        "" => "（分离的 HEAD）",
        name => name,
    };
    let status = status.lines().take(80).collect::<Vec<_>>().join("\n");
    let diff = diff.lines().take(60).collect::<Vec<_>>().join("\n");
    let mut snapshot = format!(
        "## 当前 Git 变更快照（客观采集）\n- 分支：{branch}\n- 工作区状态：\n```text\n{status}\n```\n- 变更统计：\n```text\n{diff}\n```\n"
    );
    if workflow == SessionWorkflow::Review {
        if let Some(head) = git_output(cwd, &["rev-parse", "HEAD"], deadline) {
            writeln!(snapshot, "- 采集时 HEAD：{}", head.trim()).expect("write to String");
        }
        if let Some(staged) = git_output(
            cwd,
            &[
                "diff",
                "--cached",
                "--no-ext-diff",
                "--no-textconv",
                "--stat",
            ],
            deadline,
        ) && !staged.trim().is_empty()
        {
            let staged = staged.lines().take(60).collect::<Vec<_>>().join("\n");
            writeln!(snapshot, "- 已暂存变更统计：\n```text\n{staged}\n```")
                .expect("write to String");
        }
    }
    Some(snapshot)
}

pub(crate) fn git_output(cwd: &Path, args: &[&str], deadline: Instant) -> Option<String> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut child = Command::new("git.exe")
        .current_dir(cwd)
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotepath=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take().expect("Git stdout is piped");
    let (sender, reader) = mpsc::channel();
    let reader_started = thread::Builder::new()
        .name("workbench-handover-git-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let result = (&mut stdout)
                .take(GIT_OUTPUT_LIMIT)
                .read_to_end(&mut bytes)
                .and_then(|_| io::copy(&mut stdout, &mut io::sink()))
                .map(|_| bytes);
            let _ = sender.send(result);
        });
    if reader_started.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }

    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    if Instant::now() >= deadline {
        return None;
    }
    let bytes = reader
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()?
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

impl SessionDocumentRequest {
    fn write(self) -> io::Result<HandoverDocViewer> {
        let Self {
            workflow,
            id,
            project_root,
            cwd,
            source_session_id,
            source_agent,
            target_agent,
            next_goal,
            summary,
        } = self;
        let timestamp_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs();
        let document = workflow.document_label();
        let mut content = format!(
            "# 会话{document}\n\n- 来源会话：{} · {source_session_id}\n- 目标 Agent：{}\n- 工作目录：{}\n- 生成时间：{}\n",
            source_agent.label(),
            target_agent.label(),
            cwd.display(),
            crate::platform::local_timestamp(),
        );
        let next_goal = next_goal.trim();
        if !next_goal.is_empty() {
            write!(content, "\n## {}\n{next_goal}\n", workflow.goal_label())
                .expect("write to String");
        }
        write!(
            content,
            "\n## {}\n{}\n",
            workflow.summary_label(),
            summary.trim()
        )
        .expect("write to String");
        if let Some(snapshot) = collect_git_snapshot(&cwd, workflow) {
            content.push('\n');
            content.push_str(&snapshot);
        }

        let (directory, prefix) = match workflow {
            SessionWorkflow::Handover => ("handovers", "handover"),
            SessionWorkflow::Review => ("reviews", "review"),
        };
        let directory = project_root.join(".agents-go").join(directory);
        fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{prefix}-{timestamp_secs}-{id}.md"));
        let staged = path.with_extension("tmp");
        // A fixed sibling temporary name prevents two Workbench instances from
        // replacing each other's document if their timestamp and job ID coincide.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        let result = match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => file
                .write_all(content.as_bytes())
                .and_then(|()| file.sync_all()),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("同名{document}已存在"),
            )),
            Err(error) => Err(error),
        };
        drop(file);
        if let Err(error) = result.and_then(|()| fs::rename(&staged, &path)) {
            let _ = fs::remove_file(staged);
            return Err(error);
        }
        Ok(doc_viewer(workflow, path, content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: &str = "1234abcd";

    #[test]
    fn source_prompt_preserves_the_user_request_and_adds_unique_markers() {
        let nonce = generate_nonce(1);
        assert_eq!(nonce.len(), 8);
        assert!(nonce.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(nonce, generate_nonce(2));

        let prompt = build_handover_prompt(SessionWorkflow::Handover, &nonce);
        assert!(!prompt.contains(['\r', '\n']));
        assert!(prompt.starts_with(
            "请先不要修改任何代码或执行命令，直接用极简 Markdown 输出 3 段阶段交接摘要（供下一新会话直接承接，总计控制在 400 字内）：1. 当前目标与未完成项 2. 已验证决策与已排除方案（说明为何不走旧路） 3. 关键文件路径、符号名与下一步具体动作。"
        ));
        let (begin, end) = sentinel_markers(&nonce);
        assert!(prompt.contains(&begin));
        assert!(prompt.contains(&end));
    }

    #[test]
    fn screen_summary_requires_complete_independent_markers_and_uses_latest_block() {
        let prompt = build_handover_prompt(SessionWorkflow::Handover, NONCE);
        assert_eq!(
            extract_screen_summary(std::slice::from_ref(&prompt), NONCE),
            None
        );
        let (begin, end) = sentinel_markers(NONCE);
        assert_eq!(
            extract_screen_summary(&[begin.clone(), "结束标记还未出现".into()], NONCE),
            None
        );
        let lines = vec![
            prompt,
            begin.clone(),
            "上一段摘要".into(),
            end.clone(),
            format!("│ • {begin} ┃"),
            "│ 1. 当前目标与未完成项 │".into(),
            "▎ 2. 路径 src/handover.rs".into(),
            format!("│ > {end} │"),
            format!("{begin} 另外一行还有文字"),
        ];
        assert_eq!(
            extract_screen_summary(&lines, NONCE).as_deref(),
            Some("1. 当前目标与未完成项\n2. 路径 src/handover.rs")
        );
        assert_eq!(extract_screen_summary(&lines, "1234abce"), None);
    }

    #[test]
    fn structured_reply_can_use_markers_or_plain_markdown() {
        let (begin, end) = sentinel_markers(NONCE);
        let summary = "1. 当前目标与未完成项\n2. 已排除旧路";
        assert_eq!(
            strip_sentinel_markers(&format!("开头\n{begin}\n{summary}\n{end}\n附言"), NONCE),
            summary
        );
        assert_eq!(strip_sentinel_markers(summary, NONCE), summary);
    }

    #[test]
    fn summary_validation_rejects_empty_cancelled_and_error_responses() {
        for text in [
            "",
            "   ",
            "cancelled",
            "Interrupted.",
            "Operation aborted!",
            "An error occurred.",
        ] {
            assert!(validate_summary(text).is_err(), "{text:?}");
        }
        assert_eq!(
            validate_summary("  1. 下一步检查交接文档和 Git 工作区。  ").unwrap(),
            "1. 下一步检查交接文档和 Git 工作区。"
        );
    }

    #[test]
    fn target_delivery_uses_one_line_and_preserves_the_document_path() {
        let path = Path::new(r"F:\项目  两个空格\.agents-go\handovers\handover-32-1.md");
        let no_goal = build_target_delivery_line(SessionWorkflow::Handover, path, "");
        assert!(no_goal.contains("允许自动执行必要的只读命令"));
        assert!(no_goal.contains("无需额外确认"));
        assert!(no_goal.contains("禁止修改文件或执行任何写入操作"));
        assert!(!no_goal.contains("暂不要修改代码或执行命令"));
        assert!(no_goal.contains("等待我的下一步指令"));
        assert!(!no_goal.contains("本阶段目标"));
        let with_goal = build_target_delivery_line(
            SessionWorkflow::Handover,
            path,
            "准备\r\n\t下一步\u{0000}\u{2028}验证",
        );
        assert!(with_goal.contains("本阶段目标：准备 下一步 验证。"));
        for text in [no_goal, with_goal] {
            assert!(text.contains(path.to_str().unwrap()));
            assert!(!text.chars().any(char::is_control));
        }
    }

    #[test]
    fn writes_complete_markdown_via_sibling_tmp_file() {
        let root = std::env::temp_dir().join(format!(
            "workbench-handover-doc-{}-{}",
            std::process::id(),
            generate_nonce(6)
        ));
        fs::create_dir(&root).unwrap();
        let HandoverDocViewer {
            path: file,
            content,
            ..
        } = SessionDocumentRequest {
            workflow: SessionWorkflow::Handover,
            id: 7,
            project_root: root.clone(),
            cwd: root.clone(),
            source_session_id: 41,
            source_agent: Agent::Codex,
            target_agent: Agent::Claude,
            next_goal: "补齐回归测试".into(),
            summary: "1. 现有摘要足以开始下一阶段。\n2. 确认已通过。\n3. 检查 src/handover.rs。"
                .into(),
        }
        .write()
        .unwrap();
        assert_eq!(file.parent().unwrap(), root.join(".agents-go/handovers"));
        assert!(
            file.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .ends_with("-7.md")
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), content);
        assert!(!file.with_extension("tmp").exists());
        assert!(content.contains("- 来源会话：Codex · 41\n- 目标 Agent：Claude Code"));
        assert!(content.contains("## 下一阶段目标\n补齐回归测试"));
        assert!(content.contains("## 阶段交接摘要\n1. 现有摘要足以开始下一阶段。"));
        assert!(!content.contains("## 当前 Git 变更快照"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn review_brief_and_delivery_request_an_independent_assessment() {
        let root = std::env::temp_dir().join(format!("awb-review-{}", generate_nonce(7)));
        let HandoverDocViewer {
            title,
            path,
            content,
        } = SessionDocumentRequest {
            workflow: SessionWorkflow::Review,
            id: 7,
            project_root: root.clone(),
            cwd: root.clone(),
            source_session_id: 41,
            source_agent: Agent::Codex,
            target_agent: Agent::Claude,
            next_goal: "核对验收要求".into(),
            summary: "产物位于 docs/spec.md，尚未验证边界条件。".into(),
        }
        .write()
        .unwrap();
        assert_eq!(title, "会话审查材料");
        assert_eq!(path.parent().unwrap(), root.join(".agents-go/reviews"));
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        assert!(content.contains("## 审查重点\n核对验收要求"));
        assert!(content.contains("## 原会话工作摘要\n产物位于 docs/spec.md"));

        let source = build_handover_prompt(SessionWorkflow::Review, NONCE);
        assert!(source.contains("用户目标和验收要求"));
        assert!(source.contains(&sentinel_markers(NONCE).1));
        let delivery =
            build_target_delivery_line(SessionWorkflow::Review, &path, "核对\r\n验收要求");
        assert!(delivery.contains(path.to_str().unwrap()));
        assert!(delivery.contains("审查重点：核对 验收要求"));
        assert!(delivery.contains("按严重程度列出有证据的问题"));
        assert!(delivery.contains("不要修改项目文件"));
        assert!(!delivery.chars().any(char::is_control));

        fs::remove_dir_all(root).unwrap();
    }
}
