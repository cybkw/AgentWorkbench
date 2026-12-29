use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use awok::prompt_trail::Inbox;
use awok::{APP_NAME, project_context};
use rune::{FileDialogOptions, Ime, Latest, TextEdit, Tx, Waker};

use crate::agent_icons::AgentIcons;
use crate::agent_status::{self, Agent, Status};
use crate::codex_preflight;
use crate::conpty::{TerminalEvent, TerminalSession};
use crate::handover::{
    HandoverDialog, HandoverDocViewer, HandoverFallback, HandoverJob, HandoverProbeOutcome,
    HandoverStage, HandoverTask, HandoverWorkerResult, SessionDocumentRequest, SessionWorkflow,
    build_handover_prompt, build_target_delivery_line, extract_screen_summary, generate_nonce,
    same_codex_home, validate_summary,
};
use crate::launch::{
    AGENT_LAUNCH_FAILED, AgentAccount, ResumeSession, SessionAccount, agent_accounts,
    agent_direct_command, codex_accounts, detect_installed_agents, powershell,
    powershell_for_agent,
};
use crate::projects::{
    Catalog, Conversation, ConversationMessages, HistoryMatches, HistorySnapshot, Project,
    SearchDocument, canonical_compatible_path, delete_conversation, load_history,
    normalized_path_len, prompt_title, same_path, search_history,
};
use crate::quota::{QuotaAccount, QuotaLabel, QuotaRefresh};
use crate::terminal_links::{LinkTarget, resolve_local};
use crate::terminal_view::{TerminalDisplay, terminal_key};
pub mod desk;
pub mod remote;

const EXITED_TERMINAL_LIMIT: usize = 8;
pub const HISTORY_PAGE: usize = 30;
const SOURCE_START_TIMEOUT: Duration = Duration::from_secs(12);
const SOURCE_FINISH_TIMEOUT: Duration = Duration::from_secs(90);
const LEDGER_GRACE: Duration = Duration::from_secs(4);
const TARGET_LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);
const TARGET_READY_TIMEOUT: Duration = Duration::from_secs(35);
const TARGET_BLOCKED_TIMEOUT: Duration = Duration::from_secs(120);
const HANDOVER_PROBE_INTERVAL: Duration = Duration::from_millis(200);
const HANDOVER_SCREEN_QUIET: Duration = Duration::from_millis(400);
const PTY_EVENTS_PER_SESSION: usize = 24;
const PTY_EVENTS_PER_POLL: usize = 96;
const PTY_POLL_TIME: Duration = Duration::from_millis(5);
const SHELL_PREPARATION_TTL: Duration = Duration::from_secs(30);
const LAUNCHER_DISCOVERY_TTL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Terminal,
    History,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarSort {
    #[default]
    PinnedFirst,
    RecentActive,
}

#[derive(Default)]
pub enum History {
    #[default]
    Empty,
    Loading,
    Ready(HistorySnapshot),
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingStatus {
    Pending,
    Ready,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalProjectTarget {
    pub session_id: u64,
    pub root: PathBuf,
    pub existing_project: Option<usize>,
}

impl ExternalProjectTarget {
    pub fn name(&self) -> String {
        self.root
            .file_name()
            .unwrap_or(self.root.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LauncherHover {
    Agent(Agent),
    Shell,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalLauncher {
    pub project: usize,
    pub anchor_key: String,
    pub agents: Vec<Agent>,
    pub accounts: Vec<(Agent, Vec<AgentAccount>)>,
    pub selected_agent: Option<Agent>,
    pub hovered: Option<LauncherHover>,
    pub pointer_entered: bool,
}

impl TerminalLauncher {
    pub fn accounts_for(&self, agent: Agent) -> &[AgentAccount] {
        self.accounts
            .iter()
            .find(|(candidate, _)| *candidate == agent)
            .map_or(&[], |(_, accounts)| accounts.as_slice())
    }

    pub fn has_multiple_accounts(&self, agent: Agent) -> bool {
        self.accounts_for(agent).len() > 1
    }
}

pub struct HistoryResume {
    project_path: PathBuf,
    pub cwd: PathBuf,
    session: ResumeSession,
    pub title: String,
    pub agent: String,
    pub session_id: String,
}

pub struct HistorySearch {
    pub query: TextEdit,
    documents: Option<Arc<[SearchDocument]>>,
    request: Latest<HistoryMatches>,
    active: Option<Arc<()>>,
    pub hits: Option<HistoryMatches>,
}

impl HistorySearch {
    fn reset(&mut self) {
        self.request.cancel();
        self.active = None;
        self.hits = None;
        self.documents = None;
    }
    pub fn pending(&self) -> bool {
        self.active.is_some()
    }
}

pub struct HistoryDeletion {
    project_path: PathBuf,
    agent: String,
    session_id: String,
    pub title: String,
}

pub struct TerminalRename {
    pub id: u64,
    pub name: TextEdit,
}

pub struct Session {
    pub id: u64,
    pub project: usize,
    pub agent: Option<(Agent, Status)>,
    pub custom_name: Option<String>,
    pub auto_name: Option<String>,
    submitted_title: Option<(Agent, String)>,
    pub display: TerminalDisplay,
    pub process: Option<TerminalSession>,
    pub handover_from: Option<u64>,
    pub handover_generation: Option<u32>,
    pub review_from: Option<u64>,
    pub workflow_doc: Option<(SessionWorkflow, PathBuf)>,
    codex_home: Option<PathBuf>,
    last_output_at: Option<Instant>,
    watch_preview_dirty: bool,
    watch_preview_refreshed_at: Option<Instant>,
    pty_pending: bool,
    manual_input: u64,
    handover_observed: Option<Status>,
    handover_empty: bool,
    handover_launch_failed: bool,
    size: (u16, u16),
    cwd: PathBuf,
    reported_cwd: Option<PathBuf>,
    external_root: Option<PathBuf>,
    exited: bool,
    detected: Option<Agent>,
    saw_work: bool,
    seen_shell_prompt: u64,
}

#[derive(Default)]
struct TerminalUpdate {
    output: bool,
    exited: bool,
    agent_changed: bool,
    commands_changed: bool,
    title_changed: bool,
}

const WATCH_PREVIEW_THROTTLE: Duration = Duration::from_millis(250);

impl Session {
    pub fn working_dir(&self) -> &Path {
        &self.cwd
    }

    pub fn account(&self) -> Option<SessionAccount> {
        if matches!(self.agent, Some((agent, _)) if agent != Agent::Codex) {
            return None;
        }
        self.codex_home
            .as_deref()
            .map(SessionAccount::from_codex_home)
    }

    pub fn title(&self) -> Option<&str> {
        self.custom_name.as_deref().or(self.auto_name.as_deref())
    }

    fn name_from_prompt(&mut self, prompt: &str) -> bool {
        if self.auto_name.is_some()
            || prompt.trim_start().starts_with('/')
            || prompt.contains("<<<AWB_HANDOVER_BEGIN:")
        {
            return false;
        }
        self.auto_name = prompt_title(prompt);
        self.auto_name.is_some()
    }

    fn quota_account(&self) -> Option<QuotaAccount> {
        let (agent, _) = self.agent?;
        QuotaAccount::for_agent(agent, self.process.as_ref()?.codex_home())
    }

    fn handover_composer(&self, expected: Agent) -> Option<Status> {
        if self.pty_pending || self.detected != Some(expected) || self.process.is_none() {
            return None;
        }
        self.handover_observed
    }

    fn handover_can_submit(&self, expected: Agent) -> bool {
        matches!(
            self.agent,
            Some((agent, Status::Ready | Status::Done)) if agent == expected
        ) && self.handover_composer(expected) == Some(Status::Ready)
    }

    fn handover_blocked(&self, expected: Agent) -> bool {
        self.agent == Some((expected, Status::Blocked))
            || self.handover_composer(expected) == Some(Status::Blocked)
    }

    fn handover_can_stage(&self, expected: Agent) -> bool {
        self.handover_empty && self.handover_can_submit(expected)
    }

    fn write_handover(&mut self, expected: Agent, bytes: Vec<u8>) -> io::Result<()> {
        if !self.handover_can_submit(expected) {
            return Err(io::Error::other("Agent 输入框当前未就绪"));
        }
        self.write_composer_bytes(expected, bytes)
    }

    fn write_composer_bytes(&mut self, expected: Agent, bytes: Vec<u8>) -> io::Result<()> {
        let submitted = bytes == b"\r";
        let process = self
            .process
            .as_ref()
            .ok_or_else(|| io::Error::other("终端已关闭"))?;
        process.write(bytes)?;
        if expected == Agent::Codex && submitted {
            self.display.note_codex_submit();
        }
        Ok(())
    }

    fn handover_screen_summary(&mut self, nonce: &str, now: Instant) -> Option<String> {
        if self.pty_pending
            || self
                .last_output_at
                .is_none_or(|last| now.duration_since(last) < HANDOVER_SCREEN_QUIET)
        {
            return None;
        }
        extract_screen_summary(&self.display.logical_lines(200), nonce)
    }

    fn refresh_external_root(&mut self, project: &Project) {
        if self.exited || project.contains_path(&self.cwd) {
            self.external_root = None;
        } else {
            self.external_root = project_context::detect_project_root(&self.cwd)
                .filter(|root| !same_path(&project.path, root));
        }
    }

    /// Returns `(cwd_changed, project_working_dir_changed)`.
    /// Only subdirectories inside `project.path` update `project.working_dir`;
    /// navigating outside the project updates only the session's own `cwd` and
    /// caches a candidate external project root for explicit switching.
    fn update_working_dir(&mut self, project: &mut Project) -> (bool, bool) {
        let Some(raw_cwd) = self.display.cwd() else {
            return (false, false);
        };
        if self.reported_cwd.as_deref() == Some(raw_cwd) {
            return (false, false);
        }
        self.reported_cwd = Some(raw_cwd.to_path_buf());
        if same_path(raw_cwd, &self.cwd) {
            return (false, false);
        }
        let cwd = canonical_compatible_path(raw_cwd);
        if same_path(&cwd, &self.cwd) {
            return (false, false);
        }
        self.cwd = cwd;
        if project.contains_path(&self.cwd) {
            self.external_root = None;
            let next = (!same_path(&project.path, &self.cwd)).then(|| self.cwd.clone());
            if project.working_dir != next {
                project.working_dir = next;
                return (true, true);
            }
            return (true, false);
        }
        self.external_root = project_context::detect_project_root(&self.cwd)
            .filter(|root| !same_path(&project.path, root));
        (true, false)
    }

    fn observe_agent(&mut self) -> bool {
        let prompt_epoch = self.display.prompt_epoch();
        let new_shell_prompt = self.seen_shell_prompt != prompt_epoch;
        self.seen_shell_prompt = prompt_epoch;
        self.handover_observed = None;
        self.handover_empty = false;
        let next = self.detected.and_then(|agent| {
            let screen = self.display.live_screen();
            let previous = self.agent.filter(|(current, _)| *current == agent);
            let at_shell_prompt = agent_status::shell_is_at_prompt(&screen);
            if (new_shell_prompt || previous.is_none()) && at_shell_prompt {
                return None;
            }
            let observation = agent_status::observe(agent, &screen);
            if !at_shell_prompt {
                self.handover_observed = observation.status;
                self.handover_empty = observation.composer_empty;
            }
            let previous_status = previous.map_or(Status::Ready, |(_, status)| status);
            if previous_status == Status::Ready {
                self.saw_work = false;
            }
            let mut status = observation.next_status(previous_status);
            if previous.is_none()
                && status == Status::Ready
                && !self.handover_empty
                && !agent_status::screen_identifies(agent, &screen)
            {
                return None;
            }
            if status == Status::Done && previous_status == Status::Blocked && !self.saw_work {
                status = Status::Ready;
            }
            match status {
                Status::Working => self.saw_work = true,
                Status::Ready | Status::Done => self.saw_work = false,
                Status::Blocked => {}
            }
            Some((agent, status))
        });
        if next.is_none() {
            self.saw_work = false;
        }
        let changed = next != self.agent;
        self.agent = next;
        changed
    }

    fn drain_terminal(&mut self, remaining: &mut usize, deadline: Instant) -> TerminalUpdate {
        let Some(process) = &self.process else {
            return TerminalUpdate::default();
        };
        let mut update = TerminalUpdate::default();
        let mut processes_changed = false;
        self.pty_pending = true;
        for step in 0..PTY_EVENTS_PER_SESSION.min(*remaining) {
            if step > 0 && Instant::now() >= deadline {
                break;
            }
            let event = process.try_recv();
            if event.is_ok() {
                *remaining -= 1;
            }
            match event {
                Ok(TerminalEvent::Output(bytes)) => {
                    self.display.process(&bytes);
                    update.output = true;
                }
                Ok(TerminalEvent::Processes(processes)) => {
                    self.detected = agent_status::identify(&processes);
                    processes_changed = true;
                }
                Ok(TerminalEvent::Exited) | Err(TryRecvError::Disconnected) => {
                    self.process = None;
                    self.detected = None;
                    self.external_root = None;
                    self.exited = true;
                    self.pty_pending = false;
                    update.exited = true;
                    break;
                }
                Err(TryRecvError::Empty) => {
                    self.pty_pending = false;
                    break;
                }
            }
        }
        if update.output {
            self.last_output_at = Some(Instant::now());
        }
        if !update.exited && (processes_changed || (update.output && self.detected.is_some())) {
            update.agent_changed = self.observe_agent();
        }
        if update.output
            && let Some((agent, _)) = &self.submitted_title
        {
            let observed = self.handover_observed;
            if self.detected != Some(*agent) || self.auto_name.is_some() {
                self.submitted_title = None;
            } else if matches!(observed, Some(Status::Working)) || self.handover_empty {
                let (_, title) = self.submitted_title.take().unwrap();
                update.title_changed = self.name_from_prompt(&title);
            }
        }
        if update.output || update.exited || processes_changed {
            update.commands_changed = self
                .display
                .index_turns(matches!(self.agent, Some((Agent::Codex, _))));
        }
        if update.output || update.exited {
            self.watch_preview_dirty = true;
        }
        update
    }
}

struct LaunchResult {
    id: u64,
    size: (u16, u16),
    cwd: PathBuf,
    process: io::Result<TerminalSession>,
}

#[derive(Clone, PartialEq, Eq)]
struct ShellPreparation {
    project: PathBuf,
    cwd: PathBuf,
    size: (u16, u16),
}

struct PreparedShell {
    key: ShellPreparation,
    expires: Instant,
    cwd: PathBuf,
    process: io::Result<TerminalSession>,
}

#[derive(Default)]
struct LauncherDiscovery {
    agents: Vec<Agent>,
    accounts: Vec<(Agent, Vec<AgentAccount>)>,
    fork_accounts: Vec<(String, PathBuf)>,
}

impl LauncherDiscovery {
    fn scan() -> (Instant, Self) {
        let agents = detect_installed_agents();
        let accounts = agents
            .iter()
            .filter_map(|&agent| {
                let list = agent_accounts(agent);
                (!list.is_empty()).then_some((agent, list))
            })
            .collect();
        (
            Instant::now(),
            Self {
                agents,
                accounts,
                fork_accounts: codex_accounts(),
            },
        )
    }
}

enum LaunchTarget {
    Shell,
    Resume(ResumeSession, String),
    Agent {
        agent: Agent,
        codex_home: Option<PathBuf>,
    },
    Mobile {
        agent: Agent,
        codex_home: Option<PathBuf>,
        root: PathBuf,
        grant: Weak<remote::LaunchGrant>,
    },
}

impl LaunchTarget {
    fn spawn(
        self,
        cwd: &mut PathBuf,
        size: (u16, u16),
        prompt_port: Option<u16>,
    ) -> io::Result<TerminalSession> {
        let mut permission = None;
        let revoked = || io::Error::other("手机新建权限已变更");
        let (direct, launch) = match self {
            Self::Shell => (None, powershell(None)?),
            Self::Resume(session, _) => (session.direct_command(), powershell(Some(session))?),
            Self::Agent { agent, codex_home } => (
                agent_direct_command(agent),
                powershell_for_agent(agent, codex_home)?,
            ),
            Self::Mobile {
                agent,
                codex_home,
                root,
                grant,
            } => {
                // Filesystem checks belong on the launch worker. Resolve junctions
                // before trusting a saved working directory or a Codex profile.
                let actual = cwd.canonicalize()?;
                if !root.is_absolute()
                    || !actual.is_dir()
                    || !crate::projects::path_contains(&root.canonicalize()?, &actual)
                {
                    return Err(io::Error::other("项目工作目录已失效或越界"));
                }
                *cwd = awok_core::fs_util::process_compatible_path(actual);
                if let Some(home) = &codex_home
                    && !agent_accounts(agent)
                        .iter()
                        .any(|a| a.config_dir.as_ref() == Some(home))
                {
                    return Err(io::Error::other("Agent 账号已失效"));
                }
                let program = crate::launch::find_application_on_path(
                    std::env::var_os("PATH").as_deref(),
                    crate::launch::agent_command_candidates(agent),
                )
                .ok_or_else(|| io::Error::other("找不到选定的 Agent"))?;
                let full_access = grant.upgrade().ok_or_else(revoked)?.full_access;
                permission = Some(grant);
                let (launch, args) =
                    crate::launch::mobile_agent_launch(agent, &program, codex_home, full_access)?;
                (Some((program, args)), launch)
            }
        };
        let allowed = || permission.as_ref().is_none_or(|g| g.strong_count() > 0);
        if let Some((program, args)) = direct
            && let Ok(shell) = powershell(None)
            && allowed()
            && let Ok(process) = TerminalSession::spawn_agent(
                &program,
                &args,
                &shell,
                cwd,
                size,
                &launch.codex_home,
                prompt_port,
            )
        {
            return Ok(process);
        }
        if !allowed() {
            return Err(revoked());
        }
        TerminalSession::spawn(
            &launch.program,
            &launch.args,
            cwd,
            size.0,
            size.1,
            &launch.codex_home,
            prompt_port,
        )
    }
}

struct SessionHandoverMeta {
    from: u64,
    source_agent: Agent,
    generation: u32,
    workflow: SessionWorkflow,
    doc: PathBuf,
}

struct PendingLaunch {
    project: usize,
    mobile_grant: Option<Weak<remote::LaunchGrant>>,
    codex_home: Option<PathBuf>,
    handover: Option<SessionHandoverMeta>,
    auto_name: Option<String>,
}

enum HandoverProgress {
    Pending,
    Changed,
    Complete,
}

#[derive(Clone, Copy)]
pub enum CloseTarget {
    Terminal(u64),
    Project(usize),
}

enum ImportAction {
    SelectOnly,
    StartTerminal,
    MigrateSession(u64),
}

enum CatalogChange {
    Imported(Project, ImportAction),
    Pinned(usize, bool),
    Closed(usize),
}

fn after_removal(project: usize, removed: usize) -> Option<usize> {
    match project.cmp(&removed) {
        std::cmp::Ordering::Less => Some(project),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(project - 1),
    }
}

pub struct State {
    pub remote: remote::Remote,
    pub desk: desk::Desk,
    pub work: crate::work::Work,
    prompt_inbox: Option<Inbox>,
    pub catalog: Catalog,
    catalog_path: Option<PathBuf>,
    pub project_filter: TextEdit,
    pub sidebar_width: Option<f32>,
    pub sidebar_list_width: Option<f32>,
    pub sidebar_collapsed: bool,
    pub sidebar_active_only: bool,
    pub sidebar_sort: SidebarSort,
    pub sidebar_pinned_collapsed: bool,
    pub sidebar_other_collapsed: bool,
    pub window_width: f32,
    pub window_focused: bool,
    pub outline_open: Option<bool>,
    pub parallel_watch_open: bool,
    pub watch_popup: bool,
    pub compact_workspace: bool,
    pub pending_strip_hidden: bool,
    pub previous_session: Option<u64>,
    pub pending_queue_open: bool,
    pub history_agent_filter: Option<String>,
    pub history_search: HistorySearch,
    pub resume_dialog: Option<HistoryResume>,
    pub agent_icons: Option<AgentIcons>,
    pub catalog_busy: bool,
    pub project: Option<usize>,
    pub section: Section,
    pub sessions: Vec<Session>,
    quota: QuotaRefresh,
    exhausted_accounts: HashSet<QuotaAccount>,
    next_pty_poll: usize,
    pending_launches: HashMap<u64, PendingLaunch>,
    launch_sender: Sender<LaunchResult>,
    launch_receiver: Receiver<LaunchResult>,
    shell_request: Latest<PreparedShell>,
    shell_preparation: Option<ShellPreparation>,
    prepared_shell: Option<PreparedShell>,
    starting_prepared_shell: Option<u64>,
    launcher_discovery_request: Latest<(Instant, LauncherDiscovery)>,
    launcher_discovery: Option<(Instant, LauncherDiscovery)>,
    focus_on_launch: Option<u64>,
    selected_sessions: HashMap<usize, u64>,
    collapsed_projects: HashSet<usize>,
    pub pending_session_reveal: Option<u64>,
    terminal_size: Option<(u16, u16)>,
    ime_owner: Option<u64>,
    next_session: u64,
    pub closing: Option<CloseTarget>,
    pub settings_open: bool,
    pub quota_details: Option<QuotaLabel>,
    pub topbar_path_copied_until: Option<Instant>,
    pub quit_dialog: bool,
    pub terminal_launcher: Option<TerminalLauncher>,
    pub history: History,
    pub conversation: Option<usize>,
    pub history_page: usize,
    pub message_page: usize,
    pub message_detail: Option<(usize, usize)>,
    history_request: Latest<io::Result<HistorySnapshot>>,
    history_messages_request: Latest<(usize, io::Result<ConversationMessages>)>,
    pub history_message_error: Option<String>,
    pub history_deletion: Option<HistoryDeletion>,
    pub history_delete_busy: bool,
    history_delete_request: Latest<(PathBuf, io::Result<()>)>,
    history_fork_request: Latest<(HistoryResume, io::Result<PathBuf>)>,
    pub history_fork_busy: bool,
    recording_status: HashMap<PathBuf, RecordingStatus>,
    recording_queue: VecDeque<PathBuf>,
    recording_request: Latest<(PathBuf, Result<PathBuf, String>)>,
    recording_busy: bool,
    recording_cli: Option<Result<PathBuf, String>>,
    catalog_request: Latest<io::Result<CatalogChange>>,
    working_dirs_request: Latest<io::Result<()>>,
    working_dirs_busy: bool,
    pending_working_dirs: HashMap<PathBuf, Option<PathBuf>>,
    pub handover_dialog: Option<HandoverDialog>,
    pub terminal_rename: Option<TerminalRename>,
    pub handovers: Vec<HandoverJob>,
    pub handover_fallback: Option<HandoverFallback>,
    pub handover_doc_viewer: Option<HandoverDocViewer>,
    next_handover_job: u64,
    handover_worker_tx: Sender<HandoverWorkerResult>,
    handover_worker_rx: Receiver<HandoverWorkerResult>,
    handover_doc_request: Option<(u64, PathBuf)>,
    pub notice: Option<String>,
    waker: Option<Waker>,
}

impl State {
    pub fn open() -> Self {
        let prefs = std::env::var_os("LOCALAPPDATA")
            .filter(|path| !path.is_empty())
            .map(|dir| PathBuf::from(dir).join("AgentWorkbench/projects.json"));
        let (catalog, catalog_path, notice) = match prefs {
            Some(path) => match Catalog::load(&path) {
                Ok(catalog) => (catalog, Some(path), None),
                Err(error) => (
                    Catalog::default(),
                    None,
                    Some(format!("无法读取项目列表：{error}")),
                ),
            },
            None => (
                Catalog::default(),
                None,
                Some("找不到 Windows 用户数据目录".into()),
            ),
        };
        Self::from_catalog(catalog, catalog_path, notice)
    }

    #[cfg(test)]
    pub fn for_test() -> Self {
        Self::from_catalog(Catalog::default(), None, None)
    }

    fn from_catalog(
        catalog: Catalog,
        catalog_path: Option<PathBuf>,
        notice: Option<String>,
    ) -> Self {
        let (launch_sender, launch_receiver) = mpsc::channel();
        let (handover_worker_tx, handover_worker_rx) = mpsc::channel();
        Self {
            remote: Default::default(),
            desk: Default::default(),
            work: Default::default(),
            prompt_inbox: None,
            project: (!catalog.projects.is_empty()).then_some(0),
            catalog,
            catalog_path,
            project_filter: TextEdit::default(),
            sidebar_width: None,
            sidebar_list_width: None,
            sidebar_collapsed: false,
            sidebar_active_only: false,
            sidebar_sort: SidebarSort::PinnedFirst,
            sidebar_pinned_collapsed: false,
            sidebar_other_collapsed: false,
            window_width: 1240.0,
            window_focused: false,
            outline_open: None,
            parallel_watch_open: true,
            watch_popup: false,
            compact_workspace: false,
            pending_strip_hidden: false,
            previous_session: None,
            pending_queue_open: false,
            history_agent_filter: None,
            history_search: HistorySearch {
                query: TextEdit::default(),
                documents: None,
                request: Latest::default().debounce(Duration::from_millis(180)),
                active: None,
                hits: None,
            },
            resume_dialog: None,
            agent_icons: None,
            catalog_busy: false,
            section: Section::Terminal,
            sessions: Vec::new(),
            quota: QuotaRefresh::default(),
            exhausted_accounts: HashSet::new(),
            next_pty_poll: 0,
            pending_launches: HashMap::new(),
            launch_sender,
            launch_receiver,
            shell_request: Latest::default(),
            shell_preparation: None,
            prepared_shell: None,
            starting_prepared_shell: None,
            launcher_discovery_request: Latest::default(),
            launcher_discovery: None,
            focus_on_launch: None,
            selected_sessions: HashMap::new(),
            collapsed_projects: HashSet::new(),
            pending_session_reveal: None,
            terminal_size: None,
            ime_owner: None,
            next_session: 1,
            closing: None,
            settings_open: false,
            quota_details: None,
            topbar_path_copied_until: None,
            quit_dialog: false,
            terminal_launcher: None,
            history: History::Empty,
            conversation: None,
            history_page: 0,
            message_page: 0,
            message_detail: None,
            history_request: Latest::default(),
            history_messages_request: Latest::default(),
            history_message_error: None,
            history_deletion: None,
            history_delete_busy: false,
            history_delete_request: Latest::default(),
            history_fork_request: Latest::default(),
            history_fork_busy: false,
            recording_status: HashMap::new(),
            recording_queue: VecDeque::new(),
            recording_request: Latest::default(),
            recording_busy: false,
            recording_cli: None,
            catalog_request: Latest::default(),
            working_dirs_request: Latest::default(),
            working_dirs_busy: false,
            pending_working_dirs: HashMap::new(),
            handover_dialog: None,
            terminal_rename: None,
            handovers: Vec::new(),
            handover_fallback: None,
            handover_doc_viewer: None,
            next_handover_job: 1,
            handover_worker_tx,
            handover_worker_rx,
            handover_doc_request: None,
            notice,
            waker: None,
        }
    }

    pub fn topbar_path_copied(&self) -> bool {
        self.topbar_path_copied_until
            .is_some_and(|until| until > Instant::now())
    }

    pub fn mark_topbar_path_copied(&mut self, tx: &mut Tx) {
        let ttl = Duration::from_millis(1400);
        self.topbar_path_copied_until = Some(Instant::now() + ttl);
        tx.wake_after(ttl);
    }

    pub fn setup(&mut self, waker: Waker) {
        self.load_desk();
        self.remote.probe.set_waker(waker.clone());
        self.desk.risks.request.set_waker(waker.clone());
        let wake = waker.clone();
        self.prompt_inbox = Inbox::open(move || wake()).ok();
        self.work.preview.request.set_waker(waker.clone());
        self.history_request.set_waker(waker.clone());
        self.history_search.request.set_waker(waker.clone());
        self.history_messages_request.set_waker(waker.clone());
        self.history_delete_request.set_waker(waker.clone());
        self.history_fork_request.set_waker(waker.clone());
        self.recording_request.set_waker(waker.clone());
        self.catalog_request.set_waker(waker.clone());
        self.working_dirs_request.set_waker(waker.clone());
        self.shell_request.set_waker(waker.clone());
        self.launcher_discovery_request.set_waker(waker.clone());
        self.agent_icons = Some(AgentIcons::load(waker.clone()));
        #[cfg(windows)]
        crate::platform::register_window_waker(waker.clone());
        self.waker = Some(waker);
        self.refresh_launcher_discovery();
        self.prepare_shell(self.project);
        if self.catalog_path.is_some() {
            if let Some(selected) = self
                .project
                .and_then(|index| self.catalog.projects.get(index))
            {
                self.enqueue_recording(selected.path.clone(), false);
            }
            let paths: Vec<PathBuf> = self
                .catalog
                .projects
                .iter()
                .map(|project| project.path.clone())
                .collect();
            for path in paths {
                self.enqueue_recording(path, false);
            }
            self.pump_recording_queue();
        }
    }

    pub fn selected_recording_status(&self) -> Option<&RecordingStatus> {
        let project = self.catalog.projects.get(self.project?)?;
        self.recording_status.get(&project.path)
    }

    #[cfg(test)]
    pub fn set_recording_status_for_test(&mut self, path: PathBuf, status: RecordingStatus) {
        self.recording_status.insert(path, status);
    }

    #[cfg(test)]
    pub fn set_catalog_path_for_test(&mut self, path: Option<PathBuf>) {
        self.catalog_path = path;
    }

    fn enqueue_recording(&mut self, path: PathBuf, force: bool) {
        if !force
            && matches!(
                self.recording_status.get(&path),
                Some(RecordingStatus::Pending | RecordingStatus::Ready)
            )
        {
            return;
        }
        if !self.recording_queue.contains(&path) {
            self.recording_queue.push_back(path.clone());
        }
        self.recording_status.insert(path, RecordingStatus::Pending);
    }

    fn pump_recording_queue(&mut self) -> bool {
        let mut changed = false;
        while !self.recording_busy {
            let Some(path) = self.recording_queue.pop_front() else {
                break;
            };
            if self.recording_cli.is_none() {
                self.recording_cli = Some(project_context::resolve_cli_executable());
            }
            match self.recording_cli.as_ref().expect("resolved CLI state") {
                Ok(cli) => {
                    self.recording_busy = true;
                    self.recording_status
                        .insert(path.clone(), RecordingStatus::Pending);
                    self.recording_request
                        .request((path, cli.clone()), |(path, cli)| {
                            let result = project_context::auto_enable(&path, &cli);
                            (path, result)
                        });
                    changed = true;
                    break;
                }
                Err(error) => {
                    self.recording_status
                        .insert(path, RecordingStatus::Error(error.clone()));
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn choose_folder(&mut self, tx: &mut Tx) {
        if self.catalog_busy {
            return;
        }
        if self.catalog_path.is_none() {
            self.notice = Some(format!("请先修复项目列表存储，再重新打开 {APP_NAME}。"));
            return;
        }
        let options = FileDialogOptions {
            title: "选择项目文件夹".into(),
            directory: self
                .project
                .map(|i| self.catalog.projects[i].working_dir().to_owned()),
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, |state: &mut Self, result, _| match result {
            Ok(Some(path)) => state.import_folder(path, ImportAction::SelectOnly),
            Ok(None) => {}
            Err(error) => state.notice = Some(format!("无法打开文件夹选择器：{error}")),
        });
    }

    pub fn new_project(&mut self) {
        let dir = self
            .selected_session()
            .and_then(|session| session.display.cwd().map(ToOwned::to_owned))
            .or_else(|| {
                self.project
                    .map(|i| self.catalog.projects[i].working_dir().to_owned())
            })
            .map_or_else(std::env::current_dir, Ok);
        match dir {
            Ok(dir) => self.import_folder(dir, ImportAction::StartTerminal),
            Err(error) => self.notice = Some(format!("无法获取当前目录：{error}")),
        }
    }

    fn import_folder(&mut self, path: PathBuf, action: ImportAction) {
        self.change_catalog(move |catalog| {
            Catalog::import(&catalog, &path)
                .map(|project| CatalogChange::Imported(project, action))
                .map_err(|error| io::Error::other(format!("无法添加项目：{error}")))
        });
    }

    fn external_target_for_session(&self, session: &Session) -> Option<ExternalProjectTarget> {
        if session.exited {
            return None;
        }
        let current = self.catalog.projects.get(session.project)?;
        if current.contains_path(&session.cwd) {
            return None;
        }
        let existing_project = session
            .external_root
            .as_deref()
            .and_then(|detected_root| {
                self.catalog
                    .projects
                    .iter()
                    .enumerate()
                    .find(|(index, project)| {
                        *index != session.project && same_path(&project.path, detected_root)
                    })
                    .map(|(index, _)| index)
            })
            .or_else(|| {
                self.catalog
                    .projects
                    .iter()
                    .enumerate()
                    .filter(|(index, project)| {
                        *index != session.project && project.contains_path(&session.cwd)
                    })
                    .max_by_key(|(_, project)| normalized_path_len(&project.path))
                    .map(|(index, _)| index)
            });
        if let Some(index) = existing_project {
            return Some(ExternalProjectTarget {
                session_id: session.id,
                root: self.catalog.projects[index].path.clone(),
                existing_project: Some(index),
            });
        }
        let detected_root = session.external_root.as_ref()?;
        Some(ExternalProjectTarget {
            session_id: session.id,
            root: detected_root.clone(),
            existing_project: None,
        })
    }

    pub fn selected_session_external_target(&self) -> Option<ExternalProjectTarget> {
        let session = self.selected_session()?;
        self.external_target_for_session(session)
    }

    pub fn switch_session_to_external_project(&mut self, session_id: u64, tx: &mut Tx) {
        if self.catalog_busy {
            return;
        }
        let Some(target) = self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| self.external_target_for_session(session))
        else {
            return;
        };
        if let Some(target_index) = target.existing_project {
            self.migrate_session_to_project(session_id, target_index, tx);
        } else {
            self.import_folder(target.root, ImportAction::MigrateSession(session_id));
        }
    }

    fn migrate_session_to_project(&mut self, session_id: u64, target_project: usize, tx: &mut Tx) {
        let Some(session_index) = self
            .sessions
            .iter()
            .position(|session| session.id == session_id)
        else {
            return;
        };
        let old_project = self.sessions[session_index].project;
        if old_project != target_project {
            self.sessions[session_index].project = target_project;
            if self.selected_sessions.get(&old_project) == Some(&session_id) {
                if let Some(replacement) = self
                    .sessions
                    .iter()
                    .rev()
                    .find(|session| session.project == old_project)
                {
                    self.selected_sessions.insert(old_project, replacement.id);
                } else {
                    self.selected_sessions.remove(&old_project);
                }
            }
        }
        self.selected_sessions.insert(target_project, session_id);
        self.collapsed_projects.remove(&target_project);
        if let Some(project) = self.catalog.projects.get_mut(target_project) {
            let session = &mut self.sessions[session_index];
            session.refresh_external_root(project);
            if project.contains_path(&session.cwd) {
                let next = (!same_path(&project.path, &session.cwd)).then(|| session.cwd.clone());
                if project.working_dir != next {
                    project.working_dir = next;
                    if self.catalog_path.is_some() {
                        self.pending_working_dirs
                            .insert(project.path.clone(), project.working_dir.clone());
                    }
                }
            }
        }
        self.section = Section::Terminal;
        self.select_project(target_project, tx);
    }

    #[cfg(test)]
    pub fn add_session_for_test(
        &mut self,
        project: usize,
        cwd: PathBuf,
        external_root: Option<PathBuf>,
    ) -> u64 {
        let id = self.next_session;
        self.next_session += 1;
        self.sessions.push(Session {
            id,
            project,
            agent: None,
            custom_name: None,
            auto_name: None,
            submitted_title: None,
            display: TerminalDisplay::new(80, 24),
            process: None,
            handover_from: None,
            handover_generation: None,
            review_from: None,
            workflow_doc: None,
            codex_home: None,
            last_output_at: None,
            watch_preview_dirty: false,
            watch_preview_refreshed_at: None,
            pty_pending: false,
            manual_input: 0,
            handover_observed: None,
            handover_empty: false,
            handover_launch_failed: false,
            size: (80, 24),
            cwd,
            reported_cwd: None,
            external_root,
            exited: false,
            detected: None,
            saw_work: false,
            seen_shell_prompt: 0,
        });
        self.selected_sessions.insert(project, id);
        id
    }

    #[cfg(test)]
    pub fn select_project_session_for_test(&mut self, project: usize, id: u64) {
        self.project = Some(project);
        self.selected_sessions.insert(project, id);
    }

    #[cfg(test)]
    pub fn set_codex_home_for_test(&mut self, id: u64, codex_home: Option<PathBuf>) {
        if let Some(session) = self.session_mut(id) {
            session.codex_home = codex_home;
        }
    }

    #[cfg(test)]
    pub fn open_terminal_launcher_for_test(
        &mut self,
        project: usize,
        agents: Vec<Agent>,
        accounts: Vec<(Agent, Vec<AgentAccount>)>,
    ) {
        self.terminal_launcher = Some(TerminalLauncher {
            project,
            anchor_key: format!("new-terminal-{project}"),
            agents,
            accounts,
            selected_agent: None,
            hovered: None,
            pointer_entered: false,
        });
    }

    #[cfg(test)]
    pub fn set_handover_agent_for_test(&mut self, id: u64, agent: Agent, status: Status) {
        let session = self.session_mut(id).expect("test session");
        if session.process.is_none() {
            let launch = powershell(None).unwrap();
            let args = [
                "-NoProfile".into(),
                "-Command".into(),
                "Start-Sleep -Seconds 60".into(),
            ];
            session.process = Some(
                TerminalSession::spawn(
                    &launch.program,
                    &args,
                    &std::env::current_dir().unwrap(),
                    session.size.0,
                    session.size.1,
                    &crate::conpty::CodexHome::Inherit,
                    None,
                )
                .unwrap(),
            );
        }
        session.agent = Some((agent, status));
        session.detected = Some(agent);
        session.display = TerminalDisplay::new(session.size.0, session.size.1);
        session
            .display
            .process("OpenAI Codex\r\n› Ask anything\r\n".as_bytes());
        session.handover_observed = Some(match status {
            Status::Done => Status::Ready,
            observed => observed,
        });
        session.handover_empty = matches!(status, Status::Ready | Status::Done);
    }

    fn change_catalog(
        &mut self,
        change: impl FnOnce(PathBuf) -> io::Result<CatalogChange> + Send + 'static,
    ) {
        if self.catalog_busy {
            return;
        }
        let Some(catalog_path) = self.catalog_path.clone() else {
            self.notice = Some(format!("请先修复项目列表存储，再重新打开 {APP_NAME}。"));
            return;
        };
        self.catalog_busy = true;
        self.notice = None;
        self.catalog_request.request(catalog_path, change);
    }

    pub fn set_project_pinned(&mut self, index: usize, pinned: bool) {
        let path = self.catalog.projects[index].path.clone();
        self.change_catalog(move |catalog| {
            Catalog::set_pinned(&catalog, &path, pinned)
                .map(|()| CatalogChange::Pinned(index, pinned))
                .map_err(|error| io::Error::other(format!("无法修改项目置顶：{error}")))
        });
    }

    pub fn select_project(&mut self, project: usize, tx: &mut Tx) {
        if self.project != Some(project)
            && let Some(previous) = self.selected_session()
        {
            self.previous_session = Some(previous.id);
        }
        self.ensure_project_group_expanded(project);
        if self.sidebar_active_only
            && !self
                .sessions
                .iter()
                .any(|session| session.project == project)
        {
            self.sidebar_active_only = false;
        }
        self.watch_popup = false;
        self.cancel_history_fork();
        self.project = Some(project);
        self.focus_on_launch = None;
        self.notice = None;
        self.closing = None;
        self.clear_history();
        self.prepare_shell(self.project);
        if self.section == Section::History {
            self.refresh_history();
        } else {
            self.focus_terminal(tx);
        }
    }

    pub fn set_section(&mut self, section: Section, tx: &mut Tx) {
        self.watch_popup = false;
        self.cancel_history_fork();
        self.section = section;
        self.focus_on_launch = None;
        self.closing = None;
        if section == Section::History {
            self.refresh_history();
        } else {
            self.clear_history();
            self.focus_terminal(tx);
        }
    }

    pub fn active_session_count(&self) -> usize {
        self.sessions
            .iter()
            .filter(|session| session.process.is_some())
            .count()
    }

    pub fn request_quit(&mut self, tx: &mut Tx) {
        self.resume_dialog = None;
        self.watch_popup = false;
        self.settings_open = false;
        self.quota_details = None;
        self.pending_queue_open = false;
        self.work.open = false;
        self.quit_dialog = true;
        tx.instant();
    }

    pub fn minimize_to_tray(&mut self, tx: &mut Tx) {
        self.quit_dialog = false;
        #[cfg(windows)]
        let minimized = crate::platform::minimize_to_tray();
        #[cfg(not(windows))]
        let minimized = false;
        if !minimized {
            tx.minimize();
        }
        tx.instant();
    }

    pub fn outline_visible(&self) -> bool {
        self.outline_open.unwrap_or(self.window_width >= 1040.0)
    }

    fn clear_history(&mut self) {
        self.history_search.reset();
        self.history_search.query = TextEdit::default();
        self.resume_dialog = None;
        self.history_request.cancel();
        self.select_history_conversation(None);
        self.history_deletion = None;
        self.history = History::Empty;
        self.history_agent_filter = None;
    }

    pub fn refresh_history(&mut self) {
        let Some(project) = self.project else { return };
        self.history_search.reset();
        self.resume_dialog = None;
        self.refresh_launcher_discovery();
        let path = self.catalog.projects[project].path.clone();
        if matches!(
            self.recording_status.get(&path),
            Some(RecordingStatus::Error(_))
        ) {
            if matches!(self.recording_cli, Some(Err(_))) {
                self.recording_cli = None;
            }
            self.enqueue_recording(path.clone(), true);
            self.pump_recording_queue();
        }
        self.select_history_conversation(None);
        self.history = History::Loading;
        self.history_deletion = None;
        self.history_page = 0;
        let deletions = self.history_deletion_path();
        self.history_request
            .request(path, move |path| load_history(&path, deletions.as_deref()));
    }

    fn refresh_launcher_discovery(&self) {
        if self.waker.is_some()
            && !self.launcher_discovery_request.is_pending()
            && self
                .launcher_discovery
                .as_ref()
                .is_none_or(|(checked, _)| checked.elapsed() >= LAUNCHER_DISCOVERY_TTL)
        {
            self.launcher_discovery_request
                .request((), |()| LauncherDiscovery::scan());
        }
    }

    pub fn launcher_fork_accounts(&self) -> Vec<(String, PathBuf)> {
        self.refresh_launcher_discovery();
        self.launcher_discovery
            .as_ref()
            .map_or_else(Vec::new, |(_, discovery)| discovery.fork_accounts.clone())
    }

    fn shell_key(&self, project: usize) -> Option<ShellPreparation> {
        let entry = self.catalog.projects.get(project)?;
        Some(ShellPreparation {
            project: entry.path.clone(),
            cwd: entry.working_dir().to_owned(),
            size: self.terminal_size.unwrap_or((100, 30)),
        })
    }

    fn prepare_shell(&mut self, project: Option<usize>) {
        let key = project.and_then(|project| self.shell_key(project));
        if self.waker.is_none()
            || self.starting_prepared_shell.is_some()
            || self.shell_preparation == key
        {
            return;
        }
        self.shell_preparation = key.clone();
        self.prepared_shell = None;
        if let Some(key) = key {
            let prompt_port = self.prompt_inbox.as_ref().map(Inbox::port);
            self.shell_request.request(key, move |key| {
                let (cols, rows) = key.size;
                let process = powershell(None).and_then(|launch| {
                    TerminalSession::spawn(
                        &launch.program,
                        &launch.args,
                        &key.cwd,
                        cols,
                        rows,
                        &launch.codex_home,
                        prompt_port,
                    )
                });
                let cwd = canonical_compatible_path(&key.cwd);
                PreparedShell {
                    key,
                    cwd,
                    process,
                    expires: Instant::now() + SHELL_PREPARATION_TTL,
                }
            });
        } else {
            self.shell_request.cancel();
        }
    }

    pub fn matches_history(&self, index: usize, conv: &Conversation) -> bool {
        self.history_agent_filter
            .as_deref()
            .is_none_or(|agent| conv.agent == agent)
            && !self.history_search.pending()
            && self
                .history_search
                .hits
                .as_ref()
                .is_none_or(|hits| hits.indices.contains(&index))
    }

    pub fn select_history_page(&mut self, page: usize) {
        self.history_page = page;
        let index = match &self.history {
            History::Ready(snapshot) => snapshot
                .conversations
                .iter()
                .enumerate()
                .filter(|(i, c)| self.matches_history(*i, c))
                .nth(page * HISTORY_PAGE)
                .map(|(i, _)| i),
            _ => None,
        };
        self.select_history_conversation(index);
    }

    pub fn update_history_search(&mut self) {
        let search = &mut self.history_search;
        search.request.cancel();
        search.active = None;
        search.hits = None;
        let query = search.query.text.trim();
        if let History::Ready(snapshot) = &self.history
            && !query.is_empty()
        {
            let docs = search
                .documents
                .get_or_insert_with(|| snapshot.search_documents())
                .clone();
            let active = Arc::new(());
            let guard = Arc::downgrade(&active);
            search.active = Some(active);
            search.request.request_opt(query.to_owned(), move |query| {
                search_history(&docs, &query, || guard.strong_count() == 0)
            });
        }
        self.select_history_page(0);
    }

    pub fn select_history_conversation(&mut self, index: Option<usize>) {
        self.history_messages_request.cancel();
        self.history_message_error = None;
        self.message_page = 0;
        self.message_detail = None;
        let previous = std::mem::replace(&mut self.conversation, index);
        let History::Ready(snapshot) = &mut self.history else {
            return;
        };
        if previous != index
            && let Some(conversation) =
                previous.and_then(|index| snapshot.conversations.get_mut(index))
        {
            conversation.release_messages();
        }
        if let Some((index, conversation)) =
            index.and_then(|index| Some((index, snapshot.conversations.get(index)?)))
            && let Some(source) = conversation.message_source()
        {
            let agent = conversation.agent.clone();
            let session_id = conversation.session_id.clone();
            self.history_messages_request
                .request(source, move |source| {
                    (index, source.read(&agent, &session_id))
                });
        }
    }

    fn history_deletion_path(&self) -> Option<PathBuf> {
        Some(
            self.catalog_path
                .as_ref()?
                .with_file_name("deleted-conversations.json"),
        )
    }

    pub fn prepare_history_deletion(&self, index: usize) -> Option<HistoryDeletion> {
        if self.section != Section::History
            || self.history_delete_busy
            || self.history_fork_busy
            || self.catalog_path.is_none()
        {
            return None;
        }
        let project = self.catalog.projects.get(self.project?)?;
        let History::Ready(snapshot) = &self.history else {
            return None;
        };
        let conversation = snapshot.conversations.get(index)?;
        Some(HistoryDeletion {
            project_path: project.path.clone(),
            agent: conversation.agent.clone(),
            session_id: conversation.session_id.clone(),
            title: conversation.title(),
        })
    }

    pub fn ask_history_delete(&mut self, deletion: HistoryDeletion) {
        if !self.history_delete_busy
            && !self.history_fork_busy
            && self.history_project(&deletion.project_path).is_some()
            && let History::Ready(snapshot) = &self.history
            && snapshot.conversations.iter().any(|conversation| {
                conversation.agent == deletion.agent
                    && conversation.session_id == deletion.session_id
            })
        {
            self.history_deletion = Some(deletion);
        }
    }

    pub fn confirm_history_delete(&mut self, _: &mut Tx) {
        let Some(deletion) = self.history_deletion.take() else {
            return;
        };
        let Some(path) = self.history_deletion_path() else {
            return;
        };
        self.notice = None;
        self.history_delete_busy = true;
        self.history_delete_request
            .request(deletion, move |deletion| {
                let result = delete_conversation(
                    &path,
                    &deletion.project_path,
                    deletion.agent,
                    deletion.session_id,
                );
                (deletion.project_path, result)
            });
    }

    pub fn prepare_history_resume(
        &self,
        index: usize,
        agent: &str,
        session_id: &str,
    ) -> Option<HistoryResume> {
        if self.section != Section::History {
            return None;
        }
        let project = self.catalog.projects.get(self.project?)?;
        let History::Ready(snapshot) = &self.history else {
            return None;
        };
        let conversation = snapshot.conversations.get(index)?;
        if conversation.agent != agent
            || conversation.session_id != session_id
            || conversation.resume_cwd_pending()
        {
            return None;
        }
        let cwd = conversation
            .cwd
            .as_ref()
            .or_else(|| (!snapshot.limited).then_some(&project.path))?;
        if !cwd.is_absolute() || cwd.to_string_lossy().chars().any(char::is_control) {
            return None;
        }
        Some(HistoryResume {
            project_path: project.path.clone(),
            cwd: cwd.clone(),
            session: ResumeSession::from_history(&conversation.agent, &conversation.session_id)?,
            agent: conversation.agent.clone(),
            session_id: conversation.session_id.clone(),
            title: conversation.title(),
        })
    }

    pub fn resume_history(&mut self, resume: HistoryResume, tx: &mut Tx) {
        let Some(index) = self.history_project(&resume.project_path) else {
            return;
        };
        self.set_section(Section::Terminal, tx);
        self.collapsed_projects.remove(&index);
        self.start_terminal(
            index,
            resume.cwd,
            LaunchTarget::Resume(resume.session, resume.title),
            None,
        );
    }

    fn history_project(&self, path: &Path) -> Option<usize> {
        self.project.filter(|&index| {
            self.section == Section::History
                && self
                    .catalog
                    .projects
                    .get(index)
                    .is_some_and(|project| project.path == path)
        })
    }

    pub fn fork_history(&mut self, resume: HistoryResume, profile: PathBuf) {
        if self.history_fork_busy || self.history_project(&resume.project_path).is_none() {
            return;
        }
        let Some(session) = resume.session.into_fork(profile) else {
            self.notice = Some("所选 Codex 配置目录无效。".into());
            return;
        };
        self.history_fork_busy = true;
        self.notice = None;
        self.history_fork_request
            .request(HistoryResume { session, ..resume }, |resume| {
                let (profile, id) = resume
                    .session
                    .fork_target()
                    .expect("checked Codex fork request");
                let checked = codex_preflight::check_session(profile, &resume.cwd, id);
                (resume, checked)
            });
    }

    fn cancel_history_fork(&mut self) {
        if self.history_fork_busy {
            self.history_fork_request.cancel();
            self.history_fork_busy = false;
        }
    }

    pub fn selected_session(&self) -> Option<&Session> {
        let id = self.selected_sessions.get(&self.project?)?;
        self.sessions.iter().find(|session| session.id == *id)
    }

    pub fn quota_label(&self, session: &Session) -> Option<QuotaLabel> {
        self.quota.label(session.id, &session.quota_account()?)
    }
    #[cfg(test)]
    pub fn example_quota(&mut self, id: u64, short: Option<u8>) {
        let account = self
            .sessions
            .iter()
            .find(|s| s.id == id)
            .unwrap()
            .quota_account()
            .unwrap();
        self.quota.example(id, account, short);
    }

    pub fn project_expanded(&self, project: usize) -> bool {
        !self.collapsed_projects.contains(&project)
    }

    pub fn toggle_project(&mut self, project: usize) {
        if !self.collapsed_projects.remove(&project) {
            self.collapsed_projects.insert(project);
        }
    }

    pub fn open_project_terminal(&mut self, project: usize, tx: &mut Tx) {
        if project >= self.catalog.projects.len() {
            return;
        }
        if self.project != Some(project) || self.section != Section::Terminal {
            self.section = Section::Terminal;
            self.select_project(project, tx);
        }
        self.collapsed_projects.remove(&project);
        let cwd = self.catalog.projects[project].working_dir().to_owned();
        self.start_terminal(project, cwd, LaunchTarget::Shell, None);
    }

    pub fn open_terminal_launcher(&mut self, project: usize) {
        self.open_terminal_launcher_at(project, format!("new-terminal-{project}"));
    }

    pub fn open_terminal_launcher_at(&mut self, project: usize, anchor_key: impl Into<String>) {
        if self.catalog_busy || project >= self.catalog.projects.len() {
            return;
        }
        self.refresh_launcher_discovery();
        self.prepare_shell(Some(project));
        let (agents, accounts) = self.launcher_discovery.as_ref().map_or_else(
            || (Vec::new(), Vec::new()),
            |(_, discovery)| (discovery.agents.clone(), discovery.accounts.clone()),
        );
        self.terminal_launcher = Some(TerminalLauncher {
            project,
            anchor_key: anchor_key.into(),
            agents,
            accounts,
            selected_agent: None,
            hovered: None,
            pointer_entered: false,
        });
    }

    pub fn toggle_sidebar_collapsed(&mut self) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        self.terminal_launcher = None;
    }

    pub fn set_sidebar_active_only(&mut self, active_only: bool) {
        self.sidebar_active_only = active_only;
        self.terminal_launcher = None;
    }

    pub fn toggle_sidebar_sort(&mut self) {
        self.sidebar_sort = match self.sidebar_sort {
            SidebarSort::PinnedFirst => SidebarSort::RecentActive,
            SidebarSort::RecentActive => SidebarSort::PinnedFirst,
        };
        self.terminal_launcher = None;
    }

    pub fn toggle_sidebar_group_collapsed(&mut self, pinned: bool) {
        if pinned {
            self.sidebar_pinned_collapsed = !self.sidebar_pinned_collapsed;
        } else {
            self.sidebar_other_collapsed = !self.sidebar_other_collapsed;
        }
        self.terminal_launcher = None;
    }

    pub fn ensure_project_group_expanded(&mut self, project: usize) {
        if let Some(entry) = self.catalog.projects.get(project) {
            if entry.pinned {
                self.sidebar_pinned_collapsed = false;
            } else {
                self.sidebar_other_collapsed = false;
            }
        }
    }

    pub fn sidebar_ordered_projects(&self) -> Vec<(usize, &Project)> {
        let mut projects: Vec<(usize, &Project)> = self.catalog.ordered().collect();
        if self.sidebar_sort == SidebarSort::RecentActive {
            let mut activity: Vec<(bool, Option<Instant>, u64)> =
                vec![(false, None, 0); self.catalog.projects.len()];
            for session in &self.sessions {
                if let Some(slot) = activity.get_mut(session.project) {
                    slot.0 = true;
                    if session.last_output_at > slot.1 {
                        slot.1 = session.last_output_at;
                    }
                    if session.id > slot.2 {
                        slot.2 = session.id;
                    }
                }
            }
            // Stable sort preserves catalog order among projects with identical activity rank.
            projects.sort_by(|&(a, _), &(b, _)| activity[b].cmp(&activity[a]));
        }
        projects
    }

    pub fn toggle_parallel_watch(&mut self) {
        let open = if self.compact_workspace {
            &mut self.watch_popup
        } else {
            &mut self.parallel_watch_open
        };
        *open = !*open;
        if *open {
            self.pending_strip_hidden = false;
            self.refresh_watched_previews();
        }
    }

    fn refresh_watched_previews(&mut self) {
        let now = Instant::now();
        let active_id = self.selected_session().map(|session| session.id);
        for session in &mut self.sessions {
            if session.process.is_some() && Some(session.id) != active_id {
                session.display.refresh_watch_preview();
                session.watch_preview_dirty = false;
                session.watch_preview_refreshed_at = Some(now);
            }
        }
    }

    fn refresh_waiting(&mut self) {
        self.watch_popup = false;
        let now = Instant::now();
        for session in &mut self.sessions {
            if session.process.is_some() && matches!(session.agent, Some((_, Status::Blocked))) {
                session.display.refresh_watch_preview();
                session.watch_preview_dirty = false;
                session.watch_preview_refreshed_at = Some(now);
            }
        }
    }
    pub fn open_pending_queue(&mut self) {
        self.refresh_waiting();
        self.pending_queue_open = true;
    }

    pub fn close_pending_queue(&mut self, tx: &mut Tx) {
        self.pending_queue_open = false;
        if self.section == Section::Terminal
            && let Some(session) = self.selected_session()
        {
            tx.focus_when_shown(terminal_key(session.id), false);
        }
        tx.instant();
    }

    pub fn close_terminal_launcher(&mut self, _tx: &mut Tx) {
        self.terminal_launcher = None;
    }

    pub fn set_launcher_hover(&mut self, target: LauncherHover, inside: bool) {
        let Some(launcher) = self.terminal_launcher.as_mut() else {
            return;
        };
        if inside {
            launcher.hovered = Some(target);
        } else if launcher.hovered == Some(target) {
            launcher.hovered = None;
        }
    }

    pub fn set_launcher_pointer_inside(&mut self, inside: bool, tx: &mut Tx) {
        let Some(launcher) = self.terminal_launcher.as_mut() else {
            return;
        };
        if inside {
            launcher.pointer_entered = true;
        } else if launcher.pointer_entered {
            self.close_terminal_launcher(tx);
        }
    }

    pub fn back_to_launcher_agents(&mut self) {
        if let Some(launcher) = self.terminal_launcher.as_mut() {
            launcher.selected_agent = None;
            launcher.hovered = None;
        }
    }

    pub fn select_launcher_agent(&mut self, agent: Agent, tx: &mut Tx) {
        let Some(launcher) = self.terminal_launcher.as_mut() else {
            return;
        };
        if launcher.has_multiple_accounts(agent) {
            launcher.selected_agent = Some(agent);
            launcher.hovered = Some(LauncherHover::Agent(agent));
            return;
        }
        let project = launcher.project;
        self.terminal_launcher = None;
        self.launch_project_agent(project, agent, None, tx);
    }

    pub fn launch_launcher_shell(&mut self, tx: &mut Tx) {
        let Some(launcher) = self.terminal_launcher.take() else {
            return;
        };
        self.open_project_terminal(launcher.project, tx);
    }

    pub fn launch_launcher_account(
        &mut self,
        agent: Agent,
        config_dir: Option<PathBuf>,
        tx: &mut Tx,
    ) {
        let Some(launcher) = self.terminal_launcher.take() else {
            return;
        };
        self.launch_project_agent(launcher.project, agent, config_dir, tx);
    }

    fn launch_project_agent(
        &mut self,
        project: usize,
        agent: Agent,
        config_dir: Option<PathBuf>,
        tx: &mut Tx,
    ) {
        if project >= self.catalog.projects.len() {
            return;
        }
        if self.project != Some(project) || self.section != Section::Terminal {
            self.section = Section::Terminal;
            self.select_project(project, tx);
        }
        self.collapsed_projects.remove(&project);
        let cwd = self.catalog.projects[project].working_dir().to_owned();
        let codex_home = (agent == Agent::Codex).then_some(config_dir).flatten();
        self.start_terminal(
            project,
            cwd,
            LaunchTarget::Agent { agent, codex_home },
            None,
        );
    }

    pub fn launching(&self) -> usize {
        self.pending_launches.len()
    }

    fn start_terminal(
        &mut self,
        project: usize,
        mut cwd: PathBuf,
        target: LaunchTarget,
        handover: Option<SessionHandoverMeta>,
    ) -> Option<u64> {
        let id = self.next_session;
        self.next_session += 1;
        let size = self.terminal_size.unwrap_or((100, 30));
        let sender = self.launch_sender.clone();
        let wake = self.waker.clone();
        let prompt_port = self.prompt_inbox.as_ref().map(Inbox::port);
        let mobile_grant = match &target {
            LaunchTarget::Mobile { grant, .. } => Some(grant.clone()),
            _ => None,
        };
        let codex_home = match &target {
            LaunchTarget::Resume(session, _) => session.profile().map(Path::to_owned),
            LaunchTarget::Agent { codex_home, .. } | LaunchTarget::Mobile { codex_home, .. } => {
                codex_home.clone()
            }
            LaunchTarget::Shell => None,
        };
        let auto_name = match &target {
            LaunchTarget::Resume(_, title) => Some(title.clone()),
            _ => None,
        };
        if matches!(target, LaunchTarget::Shell)
            && self.starting_prepared_shell.is_none()
            && let Some(key) = &self.shell_preparation
            && key.cwd == cwd
            && self.shell_key(project).as_ref() == Some(key)
            && self.prepared_shell.as_ref().is_none_or(|prepared| {
                prepared.expires > Instant::now()
                    && prepared
                        .process
                        .as_ref()
                        .is_ok_and(TerminalSession::is_running)
            })
        {
            self.pending_launches.insert(
                id,
                PendingLaunch {
                    project,
                    mobile_grant,
                    codex_home,
                    handover,
                    auto_name,
                },
            );
            self.focus_on_launch = Some(id);
            self.notice = None;
            self.starting_prepared_shell = Some(id);
            if let Some(wake) = &self.waker {
                wake();
            }
            return Some(id);
        }
        let worker = std::thread::Builder::new()
            .name("workbench-pty-launch".into())
            .spawn(move || {
                let process = target.spawn(&mut cwd, size, prompt_port);
                let result = LaunchResult {
                    id,
                    size,
                    cwd: canonical_compatible_path(&cwd),
                    process,
                };
                if sender.send(result).is_ok()
                    && let Some(wake) = wake
                {
                    wake();
                }
            });
        match worker {
            Ok(_) => {
                let background = mobile_grant.is_some();
                self.pending_launches.insert(
                    id,
                    PendingLaunch {
                        project,
                        mobile_grant,
                        codex_home,
                        handover,
                        auto_name,
                    },
                );
                if !background {
                    self.focus_on_launch = Some(id);
                    self.notice = None;
                }
                Some(id)
            }
            Err(error) => {
                self.notice = Some(format!("无法启动 PowerShell：{error}"));
                None
            }
        }
    }

    fn finish_launch(&mut self, result: LaunchResult, tx: &mut Tx) {
        let restored = self.desk.launches.remove(&result.id);
        let LaunchResult {
            id,
            size,
            cwd,
            process,
        } = result;
        let Some(PendingLaunch {
            project,
            mobile_grant,
            codex_home,
            handover,
            auto_name,
        }) = self.pending_launches.remove(&id)
        else {
            return;
        };
        if mobile_grant
            .as_ref()
            .is_some_and(|grant| grant.strong_count() == 0)
        {
            return;
        }
        let background = mobile_grant.is_some();
        let requested_focus = self.focus_on_launch == Some(id);
        if requested_focus {
            self.focus_on_launch = None;
        }
        match process {
            Ok(mut process) => {
                if let Some(wake) = self.waker.clone() {
                    process.set_waker(move || wake());
                }
                process.watch_processes();
                let index = self.sessions.partition_point(|session| session.id < id);
                let mut session = Session {
                    id,
                    project,
                    agent: None,
                    custom_name: None,
                    auto_name,
                    submitted_title: None,
                    display: TerminalDisplay::new(size.0, size.1),
                    process: Some(process),
                    handover_from: None,
                    handover_generation: None,
                    review_from: None,
                    workflow_doc: None,
                    codex_home,
                    last_output_at: None,
                    watch_preview_dirty: false,
                    watch_preview_refreshed_at: None,
                    pty_pending: false,
                    manual_input: 0,
                    handover_observed: None,
                    handover_empty: false,
                    handover_launch_failed: false,
                    size,
                    cwd,
                    reported_cwd: None,
                    external_root: None,
                    exited: false,
                    detected: None,
                    saw_work: false,
                    seen_shell_prompt: 0,
                };
                if let Some(meta) = handover {
                    match meta.workflow {
                        SessionWorkflow::Handover => {
                            session.handover_from = Some(meta.from);
                            session.handover_generation = Some(meta.generation);
                        }
                        SessionWorkflow::Review => {
                            session.review_from = Some(meta.from);
                            self.work.track_review(id, meta.from, meta.source_agent);
                        }
                    }
                    session.workflow_doc = Some((meta.workflow, meta.doc));
                }
                if let Some(project_entry) = self.catalog.projects.get(project) {
                    session.refresh_external_root(project_entry);
                }
                self.sessions.insert(index, session);
                if let Some(old) = restored {
                    self.restored_session(old, id);
                }
                if requested_focus && let Some(old) = self.selected_session() {
                    self.previous_session = Some(old.id);
                }
                let selected = self.selected_sessions.entry(project).or_insert(id);
                if requested_focus {
                    *selected = id;
                }
                if !background
                    && *selected == id
                    && self.project == Some(project)
                    && self.section == Section::Terminal
                {
                    self.focus_terminal(tx);
                }
            }
            Err(error) => {
                let reason = if background {
                    format!("手机新建会话失败：{error}")
                } else {
                    format!("无法启动 PowerShell：{error}")
                };
                if let Some(index) = self
                    .handovers
                    .iter()
                    .position(|job| job.target_session_id == Some(id))
                {
                    let job = self.handovers.remove(index);
                    self.fail_handover(job, reason);
                } else {
                    self.notice = Some(reason);
                }
            }
        }
    }

    pub fn can_handover_session(&self, id: u64) -> bool {
        self.sessions
            .iter()
            .find(|session| session.id == id)
            .is_some_and(|session| {
                session
                    .agent
                    .is_some_and(|(agent, _)| session.handover_can_stage(agent))
                    && self.catalog.projects.get(session.project).is_some()
                    && !self
                        .handovers
                        .iter()
                        .any(|job| job.source_session_id == id || job.target_session_id == Some(id))
            })
    }

    pub fn open_handover_dialog(&mut self, id: u64) {
        self.open_handover_dialog_with_accounts(id, || agent_accounts(Agent::Codex));
    }

    pub(crate) fn open_handover_dialog_with_accounts(
        &mut self,
        id: u64,
        accounts: impl FnOnce() -> Vec<AgentAccount>,
    ) {
        self.open_session_workflow_dialog(
            id,
            SessionWorkflow::Handover,
            || Agent::ALL.to_vec(),
            accounts,
        );
    }

    pub fn open_review_dialog(&mut self, id: u64) {
        self.open_session_workflow_dialog(
            id,
            SessionWorkflow::Review,
            detect_installed_agents,
            || agent_accounts(Agent::Codex),
        );
    }

    pub(crate) fn open_session_workflow_dialog(
        &mut self,
        id: u64,
        workflow: SessionWorkflow,
        discover_targets: impl FnOnce() -> Vec<Agent>,
        accounts: impl FnOnce() -> Vec<AgentAccount>,
    ) {
        if self.can_handover_session(id)
            && let Some(session) = self.sessions.iter().find(|session| session.id == id)
            && let Some((source_agent, _)) = session.agent
        {
            let mut targets = discover_targets();
            let target_agent = match workflow {
                SessionWorkflow::Handover => source_agent,
                SessionWorkflow::Review => {
                    targets.retain(|&agent| agent != source_agent);
                    let Some(&agent) = targets.first() else {
                        self.notice = Some("发起审查需要安装另一种 Agent CLI。".into());
                        return;
                    };
                    agent
                }
            };
            let source_codex_home = (workflow == SessionWorkflow::Handover
                && source_agent == Agent::Codex)
                .then(|| session.codex_home.clone())
                .flatten();
            let mut codex_accounts = if targets.contains(&Agent::Codex) {
                accounts()
            } else {
                Vec::new()
            };
            if let Some(home) = &source_codex_home
                && codex_accounts.len() > 1
                && !codex_accounts
                    .iter()
                    .any(|account| same_codex_home(Some(home), account.config_dir.as_deref()))
            {
                let account = SessionAccount::from_codex_home(home);
                codex_accounts.insert(
                    1,
                    AgentAccount {
                        id: "source".into(),
                        label: account.label,
                        path_hint: home.display().to_string(),
                        tag: Some(account.tag),
                        badge: Some(account.badge),
                        config_dir: Some(home.clone()),
                    },
                );
            }
            self.handover_dialog = Some(HandoverDialog {
                workflow,
                source_session_id: id,
                source_agent,
                target_codex_home: source_codex_home.clone(),
                source_codex_home,
                target_agent,
                targets,
                codex_accounts,
                next_goal: TextEdit::default(),
            });
        }
    }

    pub fn set_handover_target(&mut self, agent: Agent) {
        if let Some(dialog) = self.handover_dialog.as_mut()
            && dialog.targets.contains(&agent)
        {
            dialog.target_agent = agent;
        }
    }

    pub fn set_handover_codex_home(&mut self, codex_home: Option<PathBuf>) {
        if let Some(dialog) = self.handover_dialog.as_mut() {
            dialog.target_codex_home = codex_home;
        }
    }

    pub fn confirm_handover(&mut self, tx: &mut Tx) {
        let Some(dialog) = self.handover_dialog.take() else {
            return;
        };
        let action = dialog.workflow.label();
        if dialog.workflow == SessionWorkflow::Review && dialog.source_agent == dialog.target_agent
        {
            self.handover_dialog = Some(dialog);
            self.notice = Some("请选择另一种 Agent 进行审查。".into());
            return;
        }
        if !self.can_handover_session(dialog.source_session_id) {
            self.notice = Some(format!("原会话当前无法{action}，请等 Agent 就绪后重试。"));
            return;
        }
        let Some(session) = self.sessions.iter().find(|session| {
            session.id == dialog.source_session_id
                && session
                    .agent
                    .is_some_and(|(agent, _)| agent == dialog.source_agent)
        }) else {
            self.notice = Some(format!("原会话中的 Agent 已切换，请重新发起{action}。"));
            return;
        };
        let id = self.next_handover_job;
        self.next_handover_job += 1;
        let job = HandoverJob {
            workflow: dialog.workflow,
            id,
            source_session_id: session.id,
            source_agent: dialog.source_agent,
            target_agent: dialog.target_agent,
            target_codex_home: (dialog.target_agent == Agent::Codex)
                .then_some(dialog.target_codex_home)
                .flatten(),
            next_goal: dialog.next_goal.text.clone(),
            project_root: self.catalog.projects[session.project].path.clone(),
            cwd: session.working_dir().to_owned(),
            nonce: generate_nonce(id),
            generation: session.handover_generation.unwrap_or(1).saturating_add(1),
            baseline_seq: None,
            stage: HandoverStage::PreparingSource,
            target_session_id: None,
            summary: None,
            document: None,
            submit_retried: false,
            deadline: Some(Instant::now() + SOURCE_START_TIMEOUT),
            next_probe_at: None,
            probe_in_flight: false,
            blocked_since: None,
            source_manual_input: session.manual_input,
            target_manual_input: 0,
            target_wait_deadline: None,
        };
        let task = HandoverTask::PrepareSource {
            id,
            project_root: job.project_root.clone(),
            cwd: job.cwd.clone(),
            agent: job.source_agent,
        };
        match self.run_handover_task(task) {
            Ok(()) => {
                self.select_session(job.source_session_id, tx);
                self.notice = None;
                self.handovers.push(job);
                tx.wake_after(Duration::from_millis(100));
            }
            Err(error) => self.fail_handover(job, error.to_string()),
        }
    }

    pub fn cancel_handover(&mut self, job_id: u64) {
        if let Some(index) = self.handovers.iter().position(|job| job.id == job_id) {
            let job = self.handovers.remove(index);
            let reason = format!("{}已取消。", job.workflow.label());
            self.fail_handover(job, reason);
        }
    }

    pub fn handover_target_pending(&self, id: u64) -> bool {
        self.handovers
            .iter()
            .any(|job| job.target_session_id == Some(id))
    }

    pub fn handover_banner(&self, job: &HandoverJob) -> (String, bool) {
        let blocked = |id, agent| {
            self.sessions
                .iter()
                .find(|session| session.id == id)
                .is_some_and(|session| session.handover_blocked(agent))
        };
        job.status_banner(
            blocked(job.source_session_id, job.source_agent),
            job.target_session_id
                .is_some_and(|id| blocked(id, job.target_agent)),
        )
    }

    pub fn open_workflow_doc(&mut self, id: u64) {
        let Some((workflow, path)) = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .and_then(|session| session.workflow_doc.clone())
        else {
            return;
        };
        match self.run_handover_task(HandoverTask::ReadDoc {
            workflow,
            path: path.clone(),
        }) {
            Ok(()) => self.handover_doc_request = Some((id, path)),
            Err(error) => {
                self.notice = Some(format!("无法打开{}：{error}", workflow.document_label()))
            }
        }
    }

    pub fn open_handover_fallback(&mut self) {
        if let Some(fallback) = &self.handover_fallback {
            self.handover_doc_request = None;
            self.handover_doc_viewer = Some(HandoverDocViewer {
                title: fallback.workflow.summary_label().into(),
                path: fallback
                    .document
                    .as_ref()
                    .map_or_else(PathBuf::new, |doc| doc.path.clone()),
                content: fallback.summary.clone(),
            });
        }
    }

    fn run_handover_task(&self, task: HandoverTask) -> io::Result<()> {
        let sender = self.handover_worker_tx.clone();
        let wake = self.waker.clone();
        std::thread::Builder::new()
            .name("workbench-handover".into())
            .spawn(move || {
                if sender.send(task.run()).is_ok()
                    && let Some(wake) = wake
                {
                    wake();
                }
            })
            .map(|_| ())
    }

    fn fail_handover(&mut self, job: HandoverJob, reason: String) {
        if let Some(id) = job.target_session_id {
            self.pending_launches.remove(&id);
            if self.focus_on_launch == Some(id) {
                self.focus_on_launch = None;
            }
            if let Some(session) = self.session_mut(id) {
                session.handover_from = None;
                session.handover_generation = None;
                session.review_from = None;
            }
        }
        self.notice = Some(reason.clone());
        if let Some(summary) = job.summary {
            self.handover_fallback = Some(HandoverFallback {
                workflow: job.workflow,
                source_session_id: job.source_session_id,
                project_root: job.project_root,
                reason,
                summary,
                document: job.document,
            });
        }
    }

    fn stop_handover_for_session(&mut self, id: u64) {
        if self
            .handover_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.source_session_id == id)
        {
            self.handover_dialog = None;
        }
        if self
            .handover_doc_request
            .as_ref()
            .is_some_and(|(session_id, _)| *session_id == id)
        {
            self.handover_doc_request = None;
        }
        while let Some(index) = self
            .handovers
            .iter()
            .position(|job| job.source_session_id == id || job.target_session_id == Some(id))
        {
            let job = self.handovers.remove(index);
            let reason = format!("{}终端已关闭或退出。", job.workflow.label());
            self.fail_handover(job, reason);
        }
    }

    fn stop_handovers_for_project(&mut self, project: usize) {
        let sessions = self
            .sessions
            .iter()
            .filter(|session| session.project == project)
            .map(|session| session.id)
            .collect::<Vec<_>>();
        for id in sessions {
            self.stop_handover_for_session(id);
        }
    }

    fn receive_handover_result(&mut self, result: HandoverWorkerResult) -> bool {
        let id = match &result {
            HandoverWorkerResult::SourcePrepared { id, .. }
            | HandoverWorkerResult::ProbeFinished { id, .. }
            | HandoverWorkerResult::DocBuilt { id, .. } => *id,
            HandoverWorkerResult::DocRead { path, .. } => {
                if self
                    .handover_doc_request
                    .as_ref()
                    .is_none_or(|(_, requested)| requested != path)
                {
                    return false;
                }
                self.handover_doc_request = None;
                if let HandoverWorkerResult::DocRead {
                    workflow, result, ..
                } = result
                {
                    match result {
                        Ok(doc) => self.handover_doc_viewer = Some(doc),
                        Err(error) => {
                            self.notice =
                                Some(format!("无法打开{}：{error}", workflow.document_label()))
                        }
                    }
                }
                return true;
            }
        };
        let Some(index) = self.handovers.iter().position(|job| job.id == id) else {
            return false;
        };
        let job = &mut self.handovers[index];
        let failure = match result {
            HandoverWorkerResult::SourcePrepared { baseline_seq, .. } => {
                job.baseline_seq = Some(baseline_seq);
                None
            }
            HandoverWorkerResult::ProbeFinished { outcome, .. } => {
                job.probe_in_flight = false;
                if job.summary.is_some() {
                    return false;
                }
                match outcome {
                    HandoverProbeOutcome::Ready(summary) => match validate_summary(&summary) {
                        Ok(summary) => {
                            job.summary = Some(summary);
                            None
                        }
                        Err(error) => Some(error.to_owned()),
                    },
                    HandoverProbeOutcome::Pending => return false,
                }
            }
            HandoverWorkerResult::DocBuilt { result, .. } => match result {
                Ok(doc) => {
                    job.document = Some(doc);
                    None
                }
                Err(error) => Some(format!(
                    "无法保存{}：{error}",
                    job.workflow.document_label()
                )),
            },
            HandoverWorkerResult::DocRead { .. } => unreachable!("document handled above"),
        };
        if let Some(reason) = failure {
            let job = self.handovers.remove(index);
            self.fail_handover(job, reason);
        }
        true
    }

    fn probe_handover_summary(&self, job: &mut HandoverJob, now: Instant) -> io::Result<()> {
        if !project_context::RECORDING_AGENTS.contains(&job.source_agent.history_key())
            || job.summary.is_some()
            || job.probe_in_flight
            || job.next_probe_at.is_some_and(|at| now < at)
        {
            return Ok(());
        }
        self.run_handover_task(HandoverTask::ProbeLedger {
            id: job.id,
            project_root: job.project_root.clone(),
            cwd: job.cwd.clone(),
            agent: job.source_agent,
            nonce: job.nonce.clone(),
            baseline_seq: job.baseline_seq.expect("source prompt already prepared"),
            include_native: matches!(job.stage, HandoverStage::ExtractingSummary { .. }),
        })?;
        job.probe_in_flight = true;
        job.next_probe_at = Some(now + HANDOVER_PROBE_INTERVAL);
        Ok(())
    }

    fn build_handover_document(&self, job: &mut HandoverJob) -> io::Result<()> {
        self.run_handover_task(HandoverTask::BuildDoc(SessionDocumentRequest {
            workflow: job.workflow,
            id: job.id,
            project_root: job.project_root.clone(),
            cwd: job.cwd.clone(),
            source_session_id: job.source_session_id,
            source_agent: job.source_agent,
            target_agent: job.target_agent,
            next_goal: job.next_goal.clone(),
            summary: job.summary.clone().expect("handover summary ready"),
        }))?;
        job.stage = HandoverStage::BuildingHandoverDoc;
        job.deadline = None;
        Ok(())
    }

    fn advance_handover(
        &mut self,
        job: &mut HandoverJob,
        now: Instant,
        tx: &mut Tx,
    ) -> Result<HandoverProgress, String> {
        let Some(source_index) = self
            .sessions
            .iter()
            .position(|session| session.id == job.source_session_id)
        else {
            return Err("原会话已关闭。".into());
        };
        let source = &self.sessions[source_index];
        let project = source.project;
        if source.process.is_none()
            || source.detected != Some(job.source_agent)
            || source
                .agent
                .is_none_or(|(agent, _)| agent != job.source_agent)
        {
            return Err("原会话中的 Agent 已退出或切换。".into());
        }
        if self
            .catalog
            .projects
            .get(project)
            .is_none_or(|entry| !same_path(&entry.path, &job.project_root))
            || !same_path(source.working_dir(), &job.cwd)
        {
            return Err("原会话的项目或工作目录已变更。".into());
        }
        let target_index = job
            .target_session_id
            .and_then(|id| self.sessions.iter().position(|session| session.id == id));
        let target = target_index.map(|index| &self.sessions[index]);
        if let Some(target) = target {
            if target.project != project || !same_path(target.working_dir(), &job.cwd) {
                return Err("新会话的项目或工作目录已变更。".into());
            }
            if target.process.is_none() {
                return Err("新会话终端已退出。".into());
            }
            if target.handover_launch_failed {
                return Err(format!(
                    "未找到 {}，请确认已安装并加入 PATH。",
                    job.target_agent.label()
                ));
            }
        }
        if matches!(job.stage, HandoverStage::LaunchingTarget) && target.is_some() {
            job.stage = HandoverStage::WaitingTargetReady { ready_since: None };
            job.deadline = Some(now + TARGET_READY_TIMEOUT);
            job.target_wait_deadline = Some(now + TARGET_BLOCKED_TIMEOUT);
            return Ok(HandoverProgress::Changed);
        }
        let target_blocked =
            target.is_some_and(|session| session.handover_blocked(job.target_agent));
        if source.handover_blocked(job.source_agent) || target_blocked {
            job.blocked_since.get_or_insert(now);
            if let Some(limit) = job.target_wait_deadline {
                if now >= limit {
                    return Err("新会话等待人工确认超时。".into());
                }
                job.deadline = Some(limit);
            }
            if let HandoverStage::WaitingTargetReady {
                ref mut ready_since,
            } = job.stage
            {
                *ready_since = None;
                if target_blocked {
                    job.target_manual_input = target.expect("blocked target session").manual_input;
                }
            }
            return Ok(HandoverProgress::Pending);
        }
        if let Some(blocked_since) = job.blocked_since.take() {
            if let Some(deadline) = job.deadline.as_mut() {
                *deadline = job
                    .target_wait_deadline
                    .unwrap_or(*deadline + now.duration_since(blocked_since));
            }
            if matches!(job.stage, HandoverStage::WaitingTargetReady { .. })
                && let Some(target) = target
            {
                job.target_manual_input = target.manual_input;
            }
            if matches!(job.stage, HandoverStage::PreparingSource) {
                job.source_manual_input = source.manual_input;
            }
        }
        let timed_out = job.deadline.is_some_and(|deadline| now >= deadline);
        let action = job.workflow.label();
        let input_error = |error| format!("无法向{action}终端写入：{error}");

        match job.stage {
            HandoverStage::PreparingSource => {
                if timed_out {
                    return Err(format!("原会话准备{action}超时。"));
                }
                if source.manual_input != job.source_manual_input {
                    return Err(format!("原会话在{action}开始前收到了其他输入。"));
                }
                if job.baseline_seq.is_some() && source.handover_can_stage(job.source_agent) {
                    self.sessions[source_index]
                        .write_handover(
                            job.source_agent,
                            build_handover_prompt(job.workflow, &job.nonce).into_bytes(),
                        )
                        .map_err(input_error)?;
                    job.stage = HandoverStage::SendingSourcePrompt {
                        send_enter_at: now + Duration::from_millis(120),
                    };
                    job.deadline = Some(now + SOURCE_START_TIMEOUT);
                    return Ok(HandoverProgress::Changed);
                }
            }
            HandoverStage::SendingSourcePrompt { send_enter_at } => {
                if timed_out {
                    return Err(format!("原会话输入框未就绪，{action}提示词未提交。"));
                }
                if now >= send_enter_at && source.handover_can_submit(job.source_agent) {
                    let source = &mut self.sessions[source_index];
                    if source.manual_input != job.source_manual_input {
                        return Err(format!("原会话输入已变更，{action}提示词未自动提交。"));
                    }
                    if !agent_status::handover_composer_has(
                        job.source_agent,
                        &source.display.live_screen(),
                        &job.nonce,
                    ) {
                        return Ok(HandoverProgress::Pending);
                    }
                    source
                        .write_handover(job.source_agent, b"\r".to_vec())
                        .map_err(input_error)?;
                    job.stage = HandoverStage::WaitingSourceStart;
                    job.deadline = Some(now + SOURCE_START_TIMEOUT);
                    return Ok(HandoverProgress::Changed);
                }
            }
            HandoverStage::WaitingSourceStart => {
                if let Some(progress) = self.try_build_handover_document(job)? {
                    return Ok(progress);
                }
                let source = &mut self.sessions[source_index];
                let can_retry = !job.submit_retried
                    && job
                        .deadline
                        .is_some_and(|deadline| now + Duration::from_secs(7) >= deadline);
                let draft_is_staged = (can_retry || timed_out)
                    && source.manual_input == job.source_manual_input
                    && source.handover_can_submit(job.source_agent)
                    && agent_status::handover_composer_has(
                        job.source_agent,
                        &source.display.live_screen(),
                        &job.nonce,
                    );
                // Some redraws clear the draft without showing a working
                // indicator. A missing indicator alone cannot time out submission.
                if source.agent == Some((job.source_agent, Status::Working))
                    || source.handover_can_stage(job.source_agent)
                    || (timed_out && !draft_is_staged)
                {
                    job.stage = HandoverStage::WaitingSourceFinish;
                    job.deadline = Some(now + SOURCE_FINISH_TIMEOUT);
                    return Ok(HandoverProgress::Changed);
                }
                if let Some(summary) = source.handover_screen_summary(&job.nonce, now) {
                    job.summary = Some(validate_summary(&summary).map_err(str::to_owned)?);
                    return self
                        .try_build_handover_document(job)
                        .map(|result| result.expect("screen summary supplied"));
                }
                if timed_out {
                    return Err(format!("{action}提示词仍停留在原会话输入框，未能提交。"));
                }
                if draft_is_staged {
                    source
                        .write_handover(job.source_agent, b"\r".to_vec())
                        .map_err(input_error)?;
                    job.submit_retried = true;
                }
                self.probe_handover_summary(job, now)
                    .map_err(|error| format!("无法读取{action}摘要：{error}"))?;
            }
            HandoverStage::WaitingSourceFinish | HandoverStage::ExtractingSummary { .. } => {
                if let Some(progress) = self.try_build_handover_document(job)? {
                    return Ok(progress);
                }
                if !timed_out
                    && matches!(job.stage, HandoverStage::ExtractingSummary { .. })
                    && source.agent == Some((job.source_agent, Status::Working))
                {
                    job.stage = HandoverStage::WaitingSourceFinish;
                    return Ok(HandoverProgress::Changed);
                }
                if !timed_out
                    && matches!(job.stage, HandoverStage::WaitingSourceFinish)
                    && source.handover_can_submit(job.source_agent)
                {
                    // A ready composer may precede the summary. Give the ledger
                    // priority without shortening the reply deadline.
                    let grace = if project_context::RECORDING_AGENTS
                        .contains(&job.source_agent.history_key())
                    {
                        LEDGER_GRACE
                    } else {
                        Duration::ZERO
                    };
                    job.stage = HandoverStage::ExtractingSummary {
                        screen_fallback_at: now + grace,
                    };
                    job.next_probe_at = None;
                    return Ok(HandoverProgress::Changed);
                }
                let screen_fallback = timed_out
                    || matches!(
                        job.stage,
                        HandoverStage::ExtractingSummary { screen_fallback_at }
                            if now >= screen_fallback_at
                    );
                let source = &mut self.sessions[source_index];
                if screen_fallback
                    && let Some(summary) = source.handover_screen_summary(&job.nonce, now)
                {
                    job.summary = Some(validate_summary(&summary).map_err(str::to_owned)?);
                    return self
                        .try_build_handover_document(job)
                        .map(|result| result.expect("screen summary supplied"));
                }
                if timed_out {
                    if job.deadline.is_some_and(|deadline| {
                        now.duration_since(deadline) < Duration::from_secs(3)
                    }) && (job.probe_in_flight
                        || source.pty_pending
                        || source
                            .last_output_at
                            .is_some_and(|last| now.duration_since(last) < HANDOVER_SCREEN_QUIET))
                    {
                        return Ok(HandoverProgress::Pending);
                    }
                    return Err(format!("等待原会话返回完整{action}摘要超时。"));
                }
                self.probe_handover_summary(job, now)
                    .map_err(|error| format!("无法读取{action}摘要：{error}"))?;
            }
            HandoverStage::BuildingHandoverDoc => {
                if let Some(doc) = &job.document {
                    let codex_home = (job.target_agent == Agent::Codex)
                        .then(|| job.target_codex_home.clone())
                        .flatten();
                    if self.project != Some(project) || self.section != Section::Terminal {
                        self.section = Section::Terminal;
                        self.select_project(project, tx);
                    }
                    self.collapsed_projects.remove(&project);
                    let id = self
                        .start_terminal(
                            project,
                            job.cwd.clone(),
                            LaunchTarget::Agent {
                                agent: job.target_agent,
                                codex_home,
                            },
                            Some(SessionHandoverMeta {
                                from: job.source_session_id,
                                source_agent: job.source_agent,
                                generation: job.generation,
                                workflow: job.workflow,
                                doc: doc.path.clone(),
                            }),
                        )
                        .ok_or_else(|| {
                            self.notice
                                .clone()
                                .unwrap_or_else(|| "无法启动新会话。".into())
                        })?;
                    job.target_session_id = Some(id);
                    job.stage = HandoverStage::LaunchingTarget;
                    job.deadline = Some(now + TARGET_LAUNCH_TIMEOUT);
                    return Ok(HandoverProgress::Changed);
                }
            }
            HandoverStage::LaunchingTarget => {
                if timed_out {
                    return Err("启动新会话超时。".into());
                }
            }
            HandoverStage::WaitingTargetReady {
                ref mut ready_since,
            } => {
                if timed_out {
                    return Err(format!(
                        "{} 启动后未进入就绪状态。",
                        job.target_agent.label()
                    ));
                }
                let Some(target) = target else {
                    return Err("新会话已关闭。".into());
                };
                if target.handover_can_stage(job.target_agent) {
                    let since = *ready_since.get_or_insert(now);
                    if now.duration_since(since) >= Duration::from_millis(500) {
                        if target.manual_input != job.target_manual_input {
                            return Err(format!("新会话已有其他输入，{action}引导未自动发送。"));
                        }
                        let line = build_target_delivery_line(
                            job.workflow,
                            &job.document.as_ref().expect("handover document ready").path,
                            &job.next_goal,
                        );
                        self.sessions[target_index.expect("target session ready")]
                            .write_handover(job.target_agent, line.into_bytes())
                            .map_err(input_error)?;
                        job.stage = HandoverStage::SubmittingTarget {
                            send_enter_at: now + Duration::from_millis(150),
                        };
                        return Ok(HandoverProgress::Changed);
                    }
                } else {
                    *ready_since = None;
                }
            }
            HandoverStage::SubmittingTarget { send_enter_at } => {
                if timed_out {
                    return Err(format!("新会话输入框未就绪，{action}引导未自动提交。"));
                }
                if now >= send_enter_at
                    && let Some(index) = target_index
                {
                    let target = &mut self.sessions[index];
                    if target.handover_can_submit(job.target_agent) {
                        if target.manual_input != job.target_manual_input {
                            return Err(format!("新会话输入已变更，{action}引导未自动提交。"));
                        }
                        let filename = job
                            .document
                            .as_ref()
                            .and_then(|doc| doc.path.file_name())
                            .and_then(|name| name.to_str())
                            .expect("handover document filename");
                        if !agent_status::handover_composer_has(
                            job.target_agent,
                            &target.display.live_screen(),
                            filename,
                        ) {
                            return Ok(HandoverProgress::Pending);
                        }
                        target
                            .write_handover(job.target_agent, b"\r".to_vec())
                            .map_err(input_error)?;
                        let title = prompt_title(&job.next_goal).map_or_else(
                            || format!("读取{}", job.workflow.document_label()),
                            |goal| format!("{} · {goal}", job.workflow.label()),
                        );
                        target.name_from_prompt(&title);
                        let id = target.id;
                        self.select_session(id, tx);
                        return Ok(HandoverProgress::Complete);
                    }
                }
            }
        }
        Ok(HandoverProgress::Pending)
    }

    fn try_build_handover_document(
        &self,
        job: &mut HandoverJob,
    ) -> Result<Option<HandoverProgress>, String> {
        if job.summary.is_none() {
            return Ok(None);
        }
        self.build_handover_document(job)
            .map_err(|error| format!("无法保存{}：{error}", job.workflow.document_label()))?;
        Ok(Some(HandoverProgress::Changed))
    }

    fn poll_handovers(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Ok(result) = self.handover_worker_rx.try_recv() {
            changed |= self.receive_handover_result(result);
        }
        let now = Instant::now();
        for mut job in std::mem::take(&mut self.handovers) {
            let was_blocked = job.blocked_since.is_some();
            match self.advance_handover(&mut job, now, tx) {
                Ok(HandoverProgress::Pending) => {
                    changed |= was_blocked != job.blocked_since.is_some();
                    self.handovers.push(job);
                }
                Ok(HandoverProgress::Changed) => {
                    changed = true;
                    self.handovers.push(job);
                }
                Ok(HandoverProgress::Complete) => changed = true,
                Err(reason) => {
                    self.fail_handover(job, reason);
                    changed = true;
                }
            }
        }
        if !self.handovers.is_empty() {
            let delay = self
                .handovers
                .iter()
                .fold(Duration::from_millis(100), |delay, job| {
                    let send_at = match job.stage {
                        HandoverStage::SendingSourcePrompt { send_enter_at }
                        | HandoverStage::SubmittingTarget { send_enter_at } => send_enter_at,
                        _ => return delay,
                    };
                    if send_at > now {
                        delay.min(send_at - now)
                    } else {
                        delay
                    }
                });
            tx.wake_after(delay);
        }
        changed
    }

    pub fn select_session(&mut self, id: u64, tx: &mut Tx) {
        if let Some(project) = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .map(|s| s.project)
        {
            if self.project == Some(project)
                && let Some(previous) = self.selected_session().filter(|s| s.id != id)
            {
                self.previous_session = Some(previous.id);
            }
            self.project_filter = TextEdit::default();
            self.collapsed_projects.remove(&project);
            self.ensure_project_group_expanded(project);
            self.watch_popup = false;
            self.pending_session_reveal = None;
            self.pending_queue_open = false;
            self.cancel_history_fork();
            if self.section == Section::History {
                self.clear_history();
            }
            self.section = Section::Terminal;
            self.selected_sessions.insert(project, id);
            if self.project != Some(project) {
                self.select_project(project, tx);
            } else {
                self.focus_on_launch = None;
                self.notice = None;
                self.closing = None;
                self.focus_terminal(tx);
            }
            if self.parallel_watch_open && !self.compact_workspace {
                self.refresh_watched_previews();
            }
        }
    }

    pub fn reveal_pending_session(&mut self, project: usize, id: u64, tx: &mut Tx) {
        if self.sidebar_collapsed {
            self.open_pending_queue();
            tx.instant();
            return;
        }
        self.pending_session_reveal = Some(id);
        self.collapsed_projects.remove(&project);
        self.ensure_project_group_expanded(project);
        if !self.project_filter.text.is_empty() {
            self.project_filter = TextEdit::default();
        }
        let key = format!("select-agent-{id}");
        tx.scroll_into_view(&key);
        tx.focus_when_shown(key, true);
    }

    fn focus_terminal(&mut self, tx: &mut Tx) {
        if let Some(id) = self.selected_session().map(|session| session.id)
            && let Some(session) = self.session_mut(id)
        {
            session.display.refresh();
            tx.focus_when_shown(terminal_key(id), false);
        }
    }

    pub fn open_terminal_rename(&mut self, id: u64, tx: &mut Tx) {
        if let Some(session) = self.session_mut(id)
            && (session.agent.is_some() || session.custom_name.is_some())
        {
            let mut name = TextEdit::new(session.custom_name.clone().unwrap_or_default());
            name.anchor = 0;
            name.focus = name.text.len();
            self.terminal_rename = Some(TerminalRename { id, name });
            tx.instant();
        }
    }

    pub fn dismiss_terminal_rename(&mut self, tx: &mut Tx) {
        if let Some(rename) = self.terminal_rename.take() {
            let key = if self.sidebar_collapsed {
                format!("rail-session-{}", rename.id)
            } else {
                format!("select-agent-{}", rename.id)
            };
            tx.focus_when_shown(key, false);
            tx.instant();
        }
    }

    pub fn confirm_terminal_rename(&mut self, tx: &mut Tx) {
        if let Some(rename) = &self.terminal_rename {
            let id = rename.id;
            let name = rename.name.text.trim();
            let custom_name = (!name.is_empty()).then(|| name.to_owned());
            if let Some(session) = self.session_mut(id) {
                session.custom_name = custom_name;
            }
            self.dismiss_terminal_rename(tx);
        }
    }

    pub fn ask_close(&mut self, id: u64) {
        if self.sessions.iter().any(|session| session.id == id) {
            self.closing = Some(CloseTarget::Terminal(id));
        }
    }

    pub fn ask_close_project(&mut self, project: usize) {
        self.closing = Some(CloseTarget::Project(project));
    }

    pub fn confirm_close(&mut self, tx: &mut Tx) {
        match self.closing {
            Some(CloseTarget::Terminal(id)) => self.close(id, tx),
            Some(CloseTarget::Project(index)) if !self.catalog_busy => {
                if self.project == Some(index) {
                    self.cancel_history_fork();
                }
                self.stop_handovers_for_project(index);
                self.closing = None;
                let path = self.catalog.projects[index].path.clone();
                self.change_catalog(move |catalog| {
                    Catalog::close(&catalog, &path)
                        .map(|()| CatalogChange::Closed(index))
                        .map_err(|error| io::Error::other(format!("无法关闭项目：{error}")))
                });
            }
            _ => {}
        }
    }

    fn close(&mut self, id: u64, tx: &mut Tx) {
        let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
            return;
        };
        self.desk.forget_session(id);
        let project = self.sessions.remove(index).project;
        self.work.keep_live(&self.sessions);
        if self
            .terminal_rename
            .as_ref()
            .is_some_and(|rename| rename.id == id)
        {
            self.terminal_rename = None;
        }
        self.stop_handover_for_session(id);
        if matches!(self.closing, Some(CloseTarget::Terminal(target)) if target == id) {
            self.closing = None;
        }
        if self.selected_sessions.get(&project) == Some(&id) {
            if let Some(replacement) = self
                .sessions
                .iter()
                .rev()
                .find(|session| session.project == project)
            {
                self.selected_sessions.insert(project, replacement.id);
            } else {
                self.selected_sessions.remove(&project);
            }
            if self.project == Some(project) && self.section == Section::Terminal {
                self.focus_terminal(tx);
            }
        }
    }

    fn prune_exited_terminals(&mut self, visible: Option<u64>, tx: &mut Tx) {
        let exited = self
            .sessions
            .iter()
            .filter(|session| session.process.is_none());
        let excess = exited.clone().count().saturating_sub(EXITED_TERMINAL_LIMIT);
        if excess == 0 {
            return;
        }
        let to_close = exited
            .map(|session| session.id)
            .filter(|&id| Some(id) != visible)
            .filter(
                |&id| !matches!(self.closing, Some(CloseTarget::Terminal(target)) if target == id),
            )
            .take(excess)
            .collect::<Vec<_>>();
        for id in to_close {
            self.close(id, tx);
        }
    }

    fn close_project(&mut self, removed: usize, tx: &mut Tx) {
        self.stop_handovers_for_project(removed);
        let removed_project = self.catalog.projects.remove(removed);
        self.recording_status.remove(&removed_project.path);
        self.recording_queue
            .retain(|path| path != &removed_project.path);
        self.pending_working_dirs
            .retain(|path, _| !same_path(path, &removed_project.path));
        self.sessions.retain_mut(|session| {
            let Some(index) = after_removal(session.project, removed) else {
                self.desk.forget_session(session.id);
                return false;
            };
            session.project = index;
            true
        });
        self.work.keep_live(&self.sessions);
        if self
            .terminal_rename
            .as_ref()
            .is_some_and(|rename| !self.sessions.iter().any(|session| session.id == rename.id))
        {
            self.terminal_rename = None;
        }
        self.pending_launches.retain(|_, launch| {
            let Some(index) = after_removal(launch.project, removed) else {
                return false;
            };
            launch.project = index;
            true
        });
        self.focus_on_launch = self
            .focus_on_launch
            .filter(|id| self.pending_launches.contains_key(id));
        self.selected_sessions = self
            .selected_sessions
            .drain()
            .filter_map(|(index, id)| after_removal(index, removed).map(|index| (index, id)))
            .collect();
        self.collapsed_projects = self
            .collapsed_projects
            .drain()
            .filter_map(|index| after_removal(index, removed))
            .collect();
        self.closing = None;
        if let Some(launcher) = self.terminal_launcher.as_mut() {
            if let Some(next) = after_removal(launcher.project, removed) {
                launcher.project = next;
            } else {
                self.terminal_launcher = None;
            }
        }
        if self.project == Some(removed) {
            if self.catalog.projects.is_empty() {
                self.project = None;
                self.clear_history();
            } else {
                self.select_project(removed.min(self.catalog.projects.len() - 1), tx);
            }
        } else {
            self.project = self.project.and_then(|index| after_removal(index, removed));
        }
    }

    fn session_mut(&mut self, id: u64) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    pub fn terminal_display_mut(&mut self, id: u64) -> Option<&mut TerminalDisplay> {
        self.session_mut(id).map(|session| &mut session.display)
    }

    pub fn open_terminal_link(&mut self, id: u64, link: LinkTarget, tx: &mut Tx) {
        let error = match link {
            LinkTarget::Web(url) => tx.open_url(&url).err().map(|error| error.to_string()),
            LinkTarget::Local(path) => {
                let Some(session) = self.sessions.iter().find(|session| session.id == id) else {
                    return;
                };
                let root = self
                    .catalog
                    .projects
                    .get(session.project)
                    .map(|project| project.path.as_path());
                resolve_local(&path, session.working_dir(), root)
                    .and_then(|path| crate::platform::open_local_path(&path))
                    .err()
                    .map(|error| format!("{}（{error}）", path.display()))
            }
        };
        if let Some(error) = error {
            self.notice = Some(format!("无法打开链接：{error}"));
        }
    }

    pub fn view_change(&mut self, change: crate::preview::Change, diff: bool) {
        let wake = self.waker.clone().unwrap_or_else(|| Arc::new(|| {}));
        self.work.preview.show(change, diff, wake);
    }

    pub fn open_preview_file(&mut self, file: crate::preview::Change) {
        let result = file
            .allowed_open_path()
            .map_err(str::to_owned)
            .and_then(|path| {
                crate::platform::open_local_path(&path)
                    .map_err(|error| format!("无法打开文件：{error}"))
            });
        if let Err(error) = result {
            self.work.preview.content = Some(crate::preview::Content::Error(error));
        }
    }

    pub fn open_followup_review(&mut self, target: u64, review: bool, tx: &mut Tx) {
        let previous = self
            .work
            .current()
            .filter(|_| review)
            .map(crate::work::Item::review_followup_goal);
        self.close_work(tx);
        self.select_session(target, tx);
        self.open_review_dialog(target);
        if let (Some(dialog), Some(goal)) = (&mut self.handover_dialog, previous) {
            dialog.next_goal.text = goal;
        }
    }
    pub fn open_work(&mut self) {
        self.desk.page = desk::Page::Inbox;
        self.refresh_waiting();
        self.work.show(false);
    }
    pub fn empty_quota_sessions(&self) -> Vec<&Session> {
        self.exhausted_accounts
            .iter()
            .filter_map(|account| {
                self.sessions
                    .iter()
                    .find(|s| s.quota_account().as_ref() == Some(account))
            })
            .collect()
    }
    pub fn attention_count(&self) -> usize {
        self.work.count()
            + self.desk.queue_issues().count()
            + self.empty_quota_sessions().len()
            + self
                .sessions
                .iter()
                .filter(|s| s.process.is_some() && matches!(s.agent, Some((_, Status::Blocked))))
                .count()
    }
    pub fn close_work(&mut self, tx: &mut Tx) {
        self.work.open = false;
        self.work.preview.reset();
        if self.section == Section::Terminal {
            self.focus_terminal(tx)
        }
        tx.instant();
    }
    pub fn stage_repair(&mut self, tx: &mut Tx) {
        let Some(item) = self.work.current() else {
            return;
        };
        let Some(id) = item.review_from else { return };
        let Some(line) = item.repair(&self.work.picked) else {
            self.work.error = Some("请勾选问题，草稿上限为 8,000 字节".into());
            return;
        };
        let ready = self.can_handover_session(id);
        let Some(s) = self
            .sessions
            .iter_mut()
            .find(|s| s.id == id && ready && self.work.target_matches(item, s))
        else {
            self.work.error = Some("原会话已变更或输入框忙，请复制后手动处理".into());
            return;
        };
        let Some((agent, _)) = s.agent else { return };
        if !agent_status::handover_composer_empty(agent, &s.display.live_screen())
            || s.write_handover(agent, line.into_bytes()).is_err()
        {
            self.work.error = Some("无法安全填入原会话，请检查输入框或复制问题".into());
            return;
        }
        s.handover_empty = false;
        s.manual_input = s.manual_input.wrapping_add(1);
        self.work.open = false;
        self.select_session(id, tx);
        self.notice = Some("修复草稿已填入，请核对后手动回车发送".into());
    }

    pub fn input(&mut self, id: u64, bytes: Vec<u8>) {
        let Some(session) = self.session_mut(id) else {
            return;
        };
        if session.display.showing_command_context() {
            return;
        }
        if session.process.is_none() {
            return;
        }
        session.display.clear_selection();
        let enter = matches!(bytes.as_slice(), b"\r" | b"\n");
        let agent = session
            .agent
            .filter(|(_, status)| matches!(status, Status::Ready | Status::Done))
            .map(|(agent, _)| agent);
        let submitted_title = if enter && session.auto_name.is_none() {
            agent.and_then(|agent| {
                agent_status::composer_title(agent, &session.display.live_screen())
                    .map(|title| (agent, title))
            })
        } else {
            None
        };
        let process = session.process.as_ref().expect("live terminal");
        if let Err(error) = process.write(bytes) {
            self.notice = Some(format!("终端输入失败：{error}"));
        } else {
            session.manual_input = session.manual_input.wrapping_add(1);
            session.handover_empty = false;
            session.submitted_title = submitted_title;
            if enter
                && matches!(session.agent, Some((Agent::Codex, status)) if status != Status::Blocked)
            {
                session.display.note_codex_submit();
            }
        }
    }

    pub fn resize(&mut self, id: u64, columns: u16, rows: u16) {
        self.terminal_size = Some((columns, rows));
        let Some(session) = self.session_mut(id) else {
            return;
        };
        if session.size == (columns, rows) {
            return;
        }
        if let Some(process) = session.process.as_ref()
            && let Err(error) = process.resize(columns, rows)
        {
            self.notice = Some(format!("无法调整终端大小：{error}"));
            return;
        }
        session.display.resize(columns, rows);
        session.size = (columns, rows);
    }

    pub fn scroll(&mut self, id: u64, lines: i32) {
        if let Some(session) = self.session_mut(id) {
            session.display.scroll(lines);
        }
    }

    pub fn ime(&mut self, event: &Ime, tx: &mut Tx) -> bool {
        let focused = self
            .selected_session()
            .filter(|session| !session.display.showing_command_context())
            .map(|session| session.id)
            .filter(|id| tx.focused() == Some(terminal_key(*id).as_str()));
        match event {
            Ime::Preedit(text, ..) if !text.is_empty() => self.ime_owner = focused,
            Ime::Commit(text) => {
                let owner = self.ime_owner.take().or(focused);
                if let Some(id) = focused
                    && owner == Some(id)
                    && !text.is_empty()
                {
                    self.scroll(id, 0);
                    self.input(id, text.as_bytes().to_vec());
                }
            }
            Ime::Disabled => self.ime_owner = None,
            _ => {}
        }
        focused.is_some()
    }

    pub fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        #[cfg(windows)]
        if crate::platform::take_tray_quit_requested() {
            self.flush_desk();
            self.quit_dialog = false;
            tx.quit();
            return true;
        }
        let mut changed = false;
        if let Some(result) = self.launcher_discovery_request.take() {
            self.launcher_discovery = Some(result);
        }
        if let Some((_, discovery)) = &self.launcher_discovery
            && let Some(launcher) = &mut self.terminal_launcher
            && launcher.selected_agent.is_none()
            && launcher.hovered.is_none()
            && (launcher.agents != discovery.agents || launcher.accounts != discovery.accounts)
        {
            // Adding entries moves the wheel slots. Keep the hovered button in place.
            launcher.agents.clone_from(&discovery.agents);
            launcher.accounts.clone_from(&discovery.accounts);
            changed = true;
        }
        if let Some(result) = self.shell_request.take() {
            self.prepared_shell = Some(result);
        }
        if let Some(id) = self.starting_prepared_shell
            && let Some(prepared) = self.prepared_shell.take()
        {
            self.starting_prepared_shell = None;
            self.shell_preparation = None;
            self.finish_launch(
                LaunchResult {
                    id,
                    size: prepared.key.size,
                    cwd: prepared.cwd,
                    process: prepared.process,
                },
                tx,
            );
            changed = true;
        }
        if let Some(until) = self.topbar_path_copied_until {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.topbar_path_copied_until = None;
                changed = true;
            } else {
                tx.wake_after(remaining);
            }
        }
        if let Some(prepared) = &self.prepared_shell {
            let remaining = prepared.expires.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.prepared_shell = None;
                self.shell_preparation = None;
            } else {
                tx.wake_after(remaining);
            }
        }
        #[cfg(windows)]
        if crate::platform::take_close_requested() {
            self.request_quit(tx);
            changed = true;
        }
        while let Ok(result) = self.launch_receiver.try_recv() {
            self.finish_launch(result, tx);
            changed = true;
        }
        if let Some(result) = self.catalog_request.take() {
            self.catalog_busy = false;
            match result {
                Ok(CatalogChange::Imported(project, action)) => {
                    let existing = self
                        .catalog
                        .projects
                        .iter()
                        .position(|existing| same_path(&existing.path, &project.path));
                    let index = if let Some(index) = existing {
                        self.catalog.projects[index].pinned = project.pinned;
                        index
                    } else {
                        let index = self.catalog.projects.len();
                        self.catalog.projects.push(project);
                        index
                    };
                    self.project_filter = TextEdit::default();
                    self.ensure_project_group_expanded(index);
                    let imported_path = self.catalog.projects[index].path.clone();
                    self.enqueue_recording(imported_path.clone(), false);
                    self.pump_recording_queue();
                    match action {
                        ImportAction::SelectOnly => {
                            self.sidebar_active_only = false;
                            self.select_project(index, tx);
                        }
                        ImportAction::StartTerminal => {
                            self.section = Section::Terminal;
                            self.collapsed_projects.remove(&index);
                            self.select_project(index, tx);
                            self.start_terminal(index, imported_path, LaunchTarget::Shell, None);
                        }
                        ImportAction::MigrateSession(session_id) => {
                            let still_matches = self
                                .sessions
                                .iter()
                                .find(|session| session.id == session_id)
                                .is_some_and(|session| {
                                    !session.exited
                                        && (self.catalog.projects[index]
                                            .contains_path(&session.cwd)
                                            || session.external_root.as_deref().is_some_and(
                                                |root| same_path(&imported_path, root),
                                            ))
                                });
                            if still_matches {
                                self.migrate_session_to_project(session_id, index, tx);
                            } else {
                                self.select_project(index, tx);
                            }
                        }
                    }
                }
                Ok(CatalogChange::Pinned(index, pinned)) => {
                    self.catalog.projects[index].pinned = pinned
                }
                Ok(CatalogChange::Closed(index)) => self.close_project(index, tx),
                Err(error) => self.notice = Some(error.to_string()),
            }
            changed = true;
        }
        if let Some(result) = self.working_dirs_request.take() {
            self.working_dirs_busy = false;
            if let Err(error) = result {
                self.notice = Some(error.to_string());
                changed = true;
            }
        }
        if let Some((path, result)) = self.history_delete_request.take() {
            self.history_delete_busy = false;
            match result {
                Ok(()) if self.history_project(&path).is_some() => self.refresh_history(),
                Ok(()) => {}
                Err(error) => self.notice = Some(format!("无法删除会话历史：{error}")),
            }
            changed = true;
        }
        if let Some(result) = self.history_request.take() {
            match result {
                Ok(snapshot) if snapshot.conversations.is_empty() && !snapshot.limited => {
                    self.history_agent_filter = None;
                    self.conversation = None;
                    self.history = History::Empty;
                }
                Ok(snapshot) => {
                    if let Some(filter) = self.history_agent_filter.as_deref()
                        && !snapshot
                            .conversations
                            .iter()
                            .any(|conv| conv.agent == filter)
                    {
                        self.history_agent_filter = None;
                    }
                    self.history = History::Ready(snapshot);
                    self.update_history_search();
                }
                Err(error) => self.history = History::Error(error.to_string()),
            }
            changed |= self.section == Section::History;
        }
        if let Some(hits) = self.history_search.request.take() {
            self.history_search.hits = Some(hits);
            self.history_search.active = None;
            self.select_history_page(0);
            changed = true;
        }
        if let Some((index, result)) = self.history_messages_request.take()
            && self.conversation == Some(index)
            && let History::Ready(snapshot) = &mut self.history
            && let Some(conversation) = snapshot.conversations.get_mut(index)
        {
            match result {
                Ok(messages) => conversation.load_messages(messages),
                Err(error) => self.history_message_error = Some(error.to_string()),
            }
            changed |= self.section == Section::History;
        }
        if let Some((path, result)) = self.recording_request.take() {
            self.recording_busy = false;
            if self
                .catalog
                .projects
                .iter()
                .any(|project| project.path == path)
            {
                let status = match result {
                    Ok(_) => RecordingStatus::Ready,
                    Err(error) => RecordingStatus::Error(error),
                };
                self.recording_status.insert(path, status);
                changed |= self.section == Section::History;
            }
            changed |= self.pump_recording_queue();
        }
        if let Some((mut resume, checked)) = self.history_fork_request.take() {
            self.history_fork_busy = false;
            if self.history_project(&resume.project_path).is_some() {
                match checked {
                    Ok(program) => {
                        resume.session.set_checked_program(program);
                        self.resume_history(resume, tx);
                    }
                    Err(error) => {
                        self.notice = Some(format!("无法使用所选 Codex 账号继续：{error}"))
                    }
                }
            }
            changed = true;
        }

        changed |= self.poll_prompt_trail(tx);
        changed |= self.poll_terminals(now, tx);
        if crate::platform::take_notification()
            && !self.quit_dialog
            && self.handover_dialog.is_none()
            && self.closing.is_none()
            && self.resume_dialog.is_none()
            && self.terminal_rename.is_none()
            && self.history_deletion.is_none()
            && self.handover_doc_viewer.is_none()
            && self.handover_fallback.is_none()
        {
            self.settings_open = false;
            self.quota_details = None;
            self.pending_queue_open = false;
            self.terminal_launcher = None;
            self.work.open = false;
            if let Some(id) = self
                .work
                .notification_target()
                .filter(|id| self.sessions.iter().any(|s| s.id == *id))
            {
                self.select_session(id, tx);
            } else {
                self.open_work()
            }
            changed = true;
        }
        let visible = self
            .selected_session()
            .filter(|_| self.section == Section::Terminal && !self.work.open)
            .map(|s| s.id);
        changed |= self.work.poll(visible, tx);
        if let Some(wake) = &self.waker {
            let selected = self
                .selected_session()
                .and_then(|session| Some((session.id, session.quota_account()?)));
            if self.quota.poll(selected, now, wake, tx) {
                changed = true;
                for (account, empty) in self.quota.exhausted() {
                    if !empty {
                        self.exhausted_accounts.remove(account);
                    } else if !self.exhausted_accounts.contains(account)
                        && let Some(session) = self
                            .sessions
                            .iter()
                            .find(|s| s.quota_account().as_ref() == Some(account))
                    {
                        self.exhausted_accounts.insert(account.clone());
                        self.work.quota_empty(session.id);
                        tx.wake_after(Duration::from_millis(1));
                    }
                }
            }
        }
        if !self.catalog_busy
            && !self.working_dirs_busy
            && !self.pending_working_dirs.is_empty()
            && let Some(path) = self.catalog_path.clone()
        {
            let updates = std::mem::take(&mut self.pending_working_dirs);
            self.working_dirs_busy = true;
            self.working_dirs_request.request(path, move |path| {
                Catalog::save_working_dirs(&path, updates)
                    .map_err(|error| io::Error::other(format!("无法保存项目工作目录：{error}")))
            });
        }
        let preparation_project = self
            .terminal_launcher
            .as_ref()
            .map(|launcher| launcher.project)
            .or(self.project);
        if self.shell_preparation.as_ref().is_some_and(|prepared| {
            preparation_project
                .and_then(|project| self.shell_key(project))
                .is_none_or(|current| {
                    current.project != prepared.project || current.cwd != prepared.cwd
                })
        }) {
            self.prepare_shell(preparation_project);
        }
        changed |= self.poll_handovers(tx);
        changed |= self.poll_tasks(tx);
        changed |= self.poll_remote(tx);
        changed |= self.desk.risks.poll(&mut self.sessions, &self.catalog, tx);
        changed | self.checkpoint(now, tx)
    }

    fn poll_prompt_trail(&mut self, tx: &mut Tx) -> bool {
        let Some(inbox) = &self.prompt_inbox else {
            return false;
        };
        let mut changed = false;
        for _ in 0..32 {
            let Some(event) = inbox.try_recv() else {
                return changed;
            };
            if let Some(session) = self.sessions.iter_mut().find(|session| {
                session
                    .process
                    .as_ref()
                    .and_then(TerminalSession::prompt_token)
                    == Some(event.terminal)
            }) {
                self.work.hook(session, &event);
                changed = true;
                self.desk.hook(session.id, &event);
                if event.reply {
                    continue;
                }
                session.name_from_prompt(&event.submission.text);
                if event.agent == Agent::Antigravity.history_key() {
                    session
                        .display
                        .record_antigravity_submission(event.submission);
                }
            }
        }
        tx.wake_after(Duration::from_millis(1));
        changed
    }

    fn poll_terminals(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        let visible = (self.section == Section::Terminal)
            .then(|| self.selected_session().map(|session| session.id))
            .flatten();
        let mut exited_sessions = Vec::new();
        let session_count = self.sessions.len();
        let mut remaining = PTY_EVENTS_PER_POLL;
        let poll_started = Instant::now();
        let deadline = poll_started + PTY_POLL_TIME;
        let mut next = None;
        let mut needs_poll = false;
        let mut watch_wake: Option<Duration> = None;
        // Keep session storage order for the sidebar. Rotate only the polling order.
        for step in 0..session_count {
            let index = (self.next_pty_poll + step) % session_count;
            let session = &mut self.sessions[index];
            if visible == Some(session.id) {
                let (scrolled, keep_polling) = session.display.poll_selection_scroll(now);
                if scrolled {
                    changed = true;
                }
                if keep_polling {
                    tx.wake_after(Duration::from_millis(16));
                }
            } else {
                session.display.stop_selection_drag();
            }
            if session.process.is_none() {
                continue;
            }
            if next.is_some()
                || (remaining < PTY_EVENTS_PER_POLL
                    && (remaining == 0 || Instant::now() >= deadline))
            {
                next.get_or_insert(index);
                // Handover must wait until this session's event queue has been checked.
                session.pty_pending = true;
                needs_poll = true;
                continue;
            }
            let before = session.agent;
            let update = session.drain_terminal(&mut remaining, deadline);
            if before.map(|a| a.0) != session.agent.map(|a| a.0) && before.is_some()
                || update.exited
            {
                self.desk.forget_session(session.id);
            }
            self.work.transition(session, before, update.exited);
            if !session.pty_pending && !update.exited {
                changed |= self.work.fallback(session, tx);
            }
            needs_poll |= session.pty_pending;
            changed |= update.title_changed
                || update.agent_changed
                || (update.commands_changed && visible == Some(session.id));
            let pending = matches!(session.agent, Some((_, Status::Blocked)));
            let watching = if self.compact_workspace {
                self.watch_popup || (pending && !self.pending_strip_hidden)
            } else {
                self.parallel_watch_open
            };
            let watch_visible = (watching
                && self.section == Section::Terminal
                && visible.is_some()
                && visible != Some(session.id))
                || ((self.pending_queue_open || self.work.open) && pending);
            if watch_visible && session.watch_preview_dirty {
                if let Some(last) = session.watch_preview_refreshed_at
                    && let Some(wait) = WATCH_PREVIEW_THROTTLE
                        .checked_sub(poll_started.saturating_duration_since(last))
                    && !wait.is_zero()
                {
                    watch_wake = Some(watch_wake.map_or(wait, |prev| prev.min(wait)));
                } else {
                    session.watch_preview_dirty = false;
                    session.watch_preview_refreshed_at = Some(poll_started);
                    changed |= session.display.refresh_watch_preview();
                }
            }
            if update.output {
                if (session.handover_from.is_some() || session.review_from.is_some())
                    && session.agent.is_none()
                {
                    session.handover_launch_failed |=
                        session.display.live_screen().contains(AGENT_LAUNCH_FAILED);
                }
                let project = &mut self.catalog.projects[session.project];
                let (cwd_changed, project_dir_changed) = session.update_working_dir(project);
                if cwd_changed {
                    changed = true;
                }
                if project_dir_changed && self.catalog_path.is_some() {
                    self.pending_working_dirs
                        .insert(project.path.clone(), project.working_dir.clone());
                }
            }
            if update.exited {
                exited_sessions.push(session.id);
                session.display.preserve_final_screen();
                changed = true;
            }
            if (update.output || update.exited) && visible == Some(session.id) {
                session.display.refresh();
                // Cursor and key modes can change independently of the cells.
                changed = true;
            }
        }
        if let Some(next) = next {
            self.next_pty_poll = next;
        }
        if needs_poll {
            tx.wake_after(Duration::from_millis(1));
        } else if let Some(wait) = watch_wake {
            tx.wake_after(wait);
        }
        if !exited_sessions.is_empty() {
            for id in exited_sessions {
                self.stop_handover_for_session(id);
            }
            self.prune_exited_terminals(visible, tx);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn automatic_name_is_set_even_when_a_manual_name_is_active() {
        let mut state = State::for_test();
        state.add_session_for_test(0, PathBuf::new(), None);
        let session = &mut state.sessions[0];
        session.custom_name = Some("手动命名".into());
        assert!(!session.name_from_prompt("/status"));
        assert!(session.name_from_prompt("  修复中文标题 🚀\n补充细节"));
        assert!(!session.name_from_prompt("后续请求"));
        assert_eq!(session.title(), Some("手动命名"));
        session.custom_name = None;
        assert_eq!(session.title(), Some("修复中文标题 🚀"));
    }

    #[test]
    fn terminal_poll_yields_under_load_and_reaches_every_session() {
        let mut state = State::for_test();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let mut senders = Vec::new();
        for _ in 0..16 {
            let id = state.add_session_for_test(0, cwd.clone(), None);
            let (sender, receiver) = mpsc::channel();
            for _ in 1..PTY_EVENTS_PER_SESSION {
                sender
                    .send(TerminalEvent::Output(b"row\r\n".to_vec()))
                    .unwrap();
            }
            sender
                .send(TerminalEvent::Output(b"finished".to_vec()))
                .unwrap();
            senders.push(sender);
            state.session_mut(id).unwrap().process =
                Some(TerminalSession::from_test_events(receiver));
        }
        let mut tx = Tx::default();
        state.poll_terminals(0.0, &mut tx);
        let completed = |session: &mut Session| session.display.live_screen().contains("finished");
        let first_batch = state
            .sessions
            .iter_mut()
            .map(completed)
            .filter(|done| *done)
            .count();
        assert!(first_batch <= PTY_EVENTS_PER_POLL / PTY_EVENTS_PER_SESSION);
        assert!(state.next_pty_poll > 0);
        for _ in 0..(16 * PTY_EVENTS_PER_SESSION + 16) {
            if state.sessions.iter().all(|session| !session.pty_pending) {
                break;
            }
            state.poll_terminals(0.0, &mut tx);
        }
        assert!(
            state
                .sessions
                .iter_mut()
                .all(|session| completed(session) && !session.pty_pending)
        );
        drop(senders);
    }

    #[test]
    fn terminal_keeps_the_last_output_when_exit_spills_into_the_next_poll() {
        let mut state = State::for_test();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        let id = state.add_session_for_test(0, cwd, None);
        let (sender, receiver) = mpsc::channel();
        sender
            .send(TerminalEvent::Output(b"final output".to_vec()))
            .unwrap();
        sender.send(TerminalEvent::Exited).unwrap();
        let session = state.session_mut(id).unwrap();
        session.process = Some(TerminalSession::from_test_events(receiver));
        let update = session.drain_terminal(&mut 1, Instant::now() + PTY_POLL_TIME);
        assert!(update.output && !update.exited && session.pty_pending);

        state.poll_terminals(0.0, &mut Tx::default());
        let session = state.session_mut(id).unwrap();
        assert!(session.exited && session.process.is_none() && !session.pty_pending);
        assert!(session.display.live_screen().contains("final output"));
    }

    fn handover_fixture() -> (State, HandoverJob) {
        let mut state = State::for_test();
        state.catalog.projects = vec![Project {
            path: std::env::current_dir().unwrap(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.catalog_path = None;
        let source = state.add_session_for_test(0, state.catalog.projects[0].path.clone(), None);
        state.set_handover_agent_for_test(source, Agent::Codex, Status::Done);
        state.open_handover_dialog(source);
        state.confirm_handover(&mut Tx::default());
        let mut job = state.handovers.pop().expect("test handover");
        job.baseline_seq = Some(0);
        (state, job)
    }

    #[test]
    fn review_draft_respects_busy_source_and_never_submits() {
        let mut state = State::for_test();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let source = state.add_session_for_test(0, cwd.clone(), None);
        let reviewer = state.add_session_for_test(0, cwd, None);
        let (_sender, receiver) = mpsc::channel();
        let (proc, read) = TerminalSession::from_test_events_with_input(receiver);
        state.sessions[0].process = Some(proc);
        state.set_handover_agent_for_test(source, Agent::Codex, Status::Working);
        state.sessions[1].review_from = Some(source);
        state.work.track_review(reviewer, source, Agent::Codex);
        let event = awok::prompt_trail::Event {
            agent: "claude".into(),
            reply: true,
            terminal: [0; 16],
            submission: awok::prompt_trail::Submission {
                conversation: "r".into(),
                turn: "a".into(),
                truncated: false,
                text: "[P1] fix selected\u{1b} issue\n[P2] do not send".into(),
            },
        };
        state.work.hook(&state.sessions[1], &event);
        state.open_work();
        state.work.picked.push(0);
        let mut tx = Tx::default();
        state.stage_repair(&mut tx);
        assert!(state.work.open && state.work.error.is_some());
        state.set_handover_agent_for_test(source, Agent::Codex, Status::Done);
        state.sessions[0].handover_empty = false;
        state.stage_repair(&mut tx);
        assert!(state.work.open);
        state.sessions[0].handover_empty = true;
        // The generic test screen says "Ask anything", which is not a Codex placeholder.
        state.stage_repair(&mut tx);
        assert!(state.work.open);
        state.sessions[0]
            .display
            .process("\x1b[2J\x1b[H› Ask Codex to do anything\r\n? for shortcuts".as_bytes());
        state.stage_repair(&mut tx);
        assert!(!state.work.open);
        let draft = String::from_utf8(read()).unwrap();
        assert!(
            draft.contains("fix selected")
                && !draft.contains("do not send")
                && !draft.chars().any(char::is_control)
        );
        assert_eq!(state.selected_session().unwrap().id, source);
        state.close(reviewer, &mut tx);
        assert_eq!(state.work.count(), 1);
    }

    #[test]
    fn review_launch_requires_a_different_agent_and_tracks_the_source() {
        let (mut state, previous_job) = handover_fixture();
        let id = previous_job.source_session_id;
        let cwd = std::env::current_exe().unwrap();
        state.session_mut(id).unwrap().cwd = cwd.clone();
        state.open_session_workflow_dialog(
            id,
            SessionWorkflow::Review,
            || vec![Agent::Codex],
            Vec::new,
        );
        assert!(state.handover_dialog.is_none());
        assert_eq!(
            state.notice.as_deref(),
            Some("发起审查需要安装另一种 Agent CLI。")
        );

        state.open_session_workflow_dialog(
            id,
            SessionWorkflow::Review,
            || vec![Agent::Codex, Agent::Claude],
            Vec::new,
        );
        state.set_handover_target(Agent::Codex);
        let dialog = state.handover_dialog.as_ref().unwrap();
        assert_eq!(dialog.targets, [Agent::Claude]);
        assert_eq!(dialog.target_agent, Agent::Claude);
        let mut tx = Tx::default();
        state.confirm_handover(&mut tx);
        let mut job = state.handovers.pop().unwrap();
        assert_eq!(job.workflow, SessionWorkflow::Review);
        assert_eq!(job.cwd, cwd);
        assert_eq!(job.source_session_id, id);
        assert_eq!(job.target_agent, Agent::Claude);

        let path = job.project_root.join(".agents-go/reviews/test.md");
        job.document = Some(HandoverDocViewer {
            title: "会话审查材料".into(),
            path: path.clone(),
            content: "摘要正文".into(),
        });
        job.stage = HandoverStage::BuildingHandoverDoc;
        assert!(matches!(
            state.advance_handover(&mut job, Instant::now(), &mut tx),
            Ok(HandoverProgress::Changed)
        ));
        let target = job.target_session_id.unwrap();
        let (_sender, receiver) = mpsc::channel();
        let (process, read_input) = TerminalSession::from_test_events_with_input(receiver);
        state.finish_launch(
            LaunchResult {
                id: target,
                size: (80, 24),
                cwd,
                process: Ok(process),
            },
            &mut tx,
        );
        let session = state.session_mut(target).unwrap();
        assert_eq!(session.review_from, Some(id));
        assert_eq!(session.handover_from, None);
        assert_eq!(session.handover_generation, None);
        assert_eq!(
            session.workflow_doc.as_ref(),
            Some(&(SessionWorkflow::Review, path.clone()))
        );

        state.set_handover_agent_for_test(target, Agent::Claude, Status::Ready);
        let now = Instant::now();
        assert!(matches!(
            state.advance_handover(&mut job, now, &mut tx),
            Ok(HandoverProgress::Changed)
        ));
        assert!(matches!(
            state.advance_handover(&mut job, now, &mut tx),
            Ok(HandoverProgress::Pending)
        ));
        let ready = now + Duration::from_millis(500);
        assert!(matches!(
            state.advance_handover(&mut job, ready, &mut tx),
            Ok(HandoverProgress::Changed)
        ));
        let HandoverStage::SubmittingTarget { send_enter_at } = job.stage else {
            panic!("expected to stage the review prompt in the target composer");
        };
        let prompt = String::from_utf8(read_input()).unwrap();
        assert!(prompt.contains("独立审查"));
        assert!(prompt.contains(path.to_str().unwrap()));
        state
            .session_mut(target)
            .unwrap()
            .display
            .process(format!("\x1b[2J\x1b[H❯ {prompt}\r\n? for shortcuts").as_bytes());
        assert!(matches!(
            state.advance_handover(&mut job, send_enter_at, &mut tx),
            Ok(HandoverProgress::Complete)
        ));
        assert_eq!(read_input(), b"\r");
        assert_eq!(state.selected_session().unwrap().id, target);
    }

    #[test]
    fn handover_launch_uses_the_confirmed_codex_account() {
        let account_a = PathBuf::from(r"C:\profiles\.codex-account-a");
        let account_b = PathBuf::from(r"C:\profiles\.codex-account-b");
        // A file as the working directory lets us inspect the pending launch without starting a CLI.
        let cwd = std::env::current_exe().unwrap();
        let mut state = State::for_test();
        state.catalog_path = None;
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let source = state.add_session_for_test(0, cwd.clone(), None);
        let (_sender, receiver) = mpsc::channel();
        state.session_mut(source).unwrap().process =
            Some(TerminalSession::from_test_events(receiver));
        let mut tx = Tx::default();

        for (source_agent, target_agent, selected, expected) in [
            (
                Agent::Codex,
                Agent::Codex,
                Some(&account_a),
                Some(&account_a),
            ),
            (Agent::Codex, Agent::Codex, None, None),
            (
                Agent::Antigravity,
                Agent::Codex,
                Some(&account_b),
                Some(&account_b),
            ),
            (Agent::Codex, Agent::Claude, Some(&account_b), None),
        ] {
            state.set_handover_agent_for_test(source, source_agent, Status::Done);
            state.set_codex_home_for_test(source, Some(account_b.clone()));
            state.open_handover_dialog_with_accounts(source, Vec::new);
            let dialog = state.handover_dialog.as_ref().unwrap();
            assert_eq!(
                dialog.target_codex_home.as_ref(),
                (source_agent == Agent::Codex).then_some(&account_b)
            );
            state.set_handover_codex_home(selected.cloned());
            state.set_handover_target(Agent::Antigravity);
            state.set_handover_target(Agent::Codex);
            assert_eq!(
                state
                    .handover_dialog
                    .as_ref()
                    .unwrap()
                    .target_codex_home
                    .as_ref(),
                selected
            );
            state.set_handover_target(target_agent);
            state.confirm_handover(&mut tx);
            let mut job = state.handovers.pop().unwrap();
            assert_eq!(job.target_codex_home.as_ref(), expected);

            job.stage = HandoverStage::BuildingHandoverDoc;
            job.document = Some(HandoverDocViewer {
                title: "交接文档".into(),
                path: cwd.join("handover.md"),
                content: "摘要正文".into(),
            });
            assert!(matches!(
                state.advance_handover(&mut job, Instant::now(), &mut tx),
                Ok(HandoverProgress::Changed)
            ));
            let target = job.target_session_id.unwrap();
            assert_eq!(
                state.pending_launches[&target].codex_home.as_ref(),
                expected
            );
            let result = state
                .launch_receiver
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            assert_eq!(result.id, target);
            assert!(result.process.is_err());
            state.pending_launches.remove(&target);
        }
    }

    #[test]
    fn handover_stages_in_a_tall_target_after_startup_activity() {
        for source_agent in [Agent::Codex, Agent::Antigravity] {
            let (mut state, mut job) = handover_fixture();
            job.source_agent = source_agent;
            state.set_handover_agent_for_test(job.source_session_id, source_agent, Status::Done);
            let target = state.add_session_for_test(0, job.cwd.clone(), None);
            job.target_agent = Agent::Antigravity;
            job.target_session_id = Some(target);
            state.set_handover_agent_for_test(target, job.target_agent, Status::Working);
            let session = state.session_mut(target).unwrap();
            session.display = TerminalDisplay::new(100, 55);
            session.display.process(
                "Antigravity CLI\x1b[8;1H────────────────\r\n>\r\n────────────────\r\n? for shortcuts".as_bytes(),
            );
            session.observe_agent();
            assert!(session.handover_can_stage(job.target_agent));
            let now = Instant::now();
            job.stage = HandoverStage::WaitingTargetReady {
                ready_since: Some(now - Duration::from_secs(1)),
            };
            job.document = Some(HandoverDocViewer {
                title: String::new(),
                path: job.cwd.join("handover-test.md"),
                content: String::new(),
            });
            state
                .advance_handover(&mut job, now, &mut Tx::default())
                .unwrap();
            assert!(matches!(job.stage, HandoverStage::SubmittingTarget { .. }));
        }
    }

    #[test]
    fn observing_a_shell_prompt_clears_handover_evidence_before_the_next_epoch() {
        let mut state = State::for_test();
        let id = state.add_session_for_test(0, PathBuf::new(), None);
        let session = state.session_mut(id).unwrap();
        session.detected = Some(Agent::Codex);
        session.display.process("›\r\n? for shortcuts".as_bytes());
        assert!(session.observe_agent());
        assert!(session.handover_empty);

        session.agent = Some((Agent::Codex, Status::Working));
        session.display.process(b"\r\nPS F:\\workspace> ");
        assert!(session.observe_agent());
        assert_eq!(session.agent, Some((Agent::Codex, Status::Done)));
        assert_eq!(session.handover_observed, None);
        assert!(!session.handover_empty);

        session.display.process(b"\x1b]9;9;F:\\workspace\x07");
        assert!(session.observe_agent());
        assert_eq!(session.agent, None);
        assert!(!session.observe_agent());
        assert_eq!(session.agent, None);
    }

    #[test]
    fn handover_recognizes_a_resumed_agent_after_its_banner_scrolls_off() {
        let mut state = State::for_test();
        let path = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: path.clone(),
            pinned: false,
            working_dir: None,
        }];
        let id = state.add_session_for_test(0, path, None);
        let session = state.session_mut(id).unwrap();
        session.detected = Some(Agent::Antigravity);
        session.display.process(
            "既有长对话\r\n────────────────\r\n>\r\n────────────────\r\n? for shortcuts\r\n"
                .as_bytes(),
        );

        assert!(session.observe_agent());
        assert_eq!(session.agent, Some((Agent::Antigravity, Status::Ready)));
    }

    #[test]
    fn handover_waits_for_this_turn_and_pauses_while_source_is_blocked() {
        let (mut state, mut job) = handover_fixture();
        let now = Instant::now();
        let mut tx = Tx::default();
        job.stage = HandoverStage::WaitingSourceStart;
        job.deadline = Some(now + SOURCE_START_TIMEOUT);
        job.next_probe_at = job.deadline;
        state
            .session_mut(job.source_session_id)
            .unwrap()
            .handover_empty = false;
        assert!(matches!(
            state.advance_handover(&mut job, now, &mut tx),
            Ok(HandoverProgress::Pending)
        ));
        assert!(matches!(job.stage, HandoverStage::WaitingSourceStart));

        state.set_handover_agent_for_test(job.source_session_id, Agent::Codex, Status::Working);
        assert!(matches!(
            state.advance_handover(&mut job, now, &mut tx),
            Ok(HandoverProgress::Changed)
        ));
        assert!(matches!(job.stage, HandoverStage::WaitingSourceFinish));

        state.set_handover_agent_for_test(job.source_session_id, Agent::Codex, Status::Blocked);
        assert!(matches!(
            state.advance_handover(&mut job, now, &mut tx),
            Ok(HandoverProgress::Pending)
        ));
        let later = now + SOURCE_FINISH_TIMEOUT + Duration::from_secs(5);
        assert!(matches!(
            state.advance_handover(&mut job, later, &mut tx),
            Ok(HandoverProgress::Pending)
        ));
        assert!(state.handover_banner(&job).1);

        state.set_handover_agent_for_test(job.source_session_id, Agent::Codex, Status::Done);
        assert!(matches!(
            state.advance_handover(&mut job, later, &mut tx),
            Ok(HandoverProgress::Changed)
        ));
        assert!(matches!(
            job.stage,
            HandoverStage::ExtractingSummary { screen_fallback_at }
                if screen_fallback_at == later + LEDGER_GRACE
        ));
        assert_eq!(job.deadline, Some(later + SOURCE_FINISH_TIMEOUT));
    }

    #[test]
    fn handover_waits_for_a_reply_after_the_submitted_draft_disappears() {
        let (mut state, mut job) = handover_fixture();
        let now = Instant::now();
        job.stage = HandoverStage::WaitingSourceStart;
        job.deadline = Some(now + SOURCE_START_TIMEOUT);
        job.next_probe_at = job.deadline;
        let source = state.session_mut(job.source_session_id).unwrap();
        source
            .display
            .process("\x1b[2J\x1b[H›\r\n? for shortcuts".as_bytes());
        source.observe_agent();
        assert!(source.handover_can_stage(job.source_agent));

        let mut tx = Tx::default();
        state.advance_handover(&mut job, now, &mut tx).unwrap();
        let result = state.advance_handover(
            &mut job,
            now + SOURCE_START_TIMEOUT + Duration::from_secs(1),
            &mut tx,
        );
        assert!(result.is_ok(), "{:?}", result.err());
        assert!(matches!(job.stage, HandoverStage::ExtractingSummary { .. }));
    }

    #[test]
    fn handover_keeps_waiting_if_the_composer_returns_before_the_summary() {
        let (mut state, mut job) = handover_fixture();
        let now = Instant::now();
        job.stage = HandoverStage::WaitingSourceFinish;
        job.deadline = Some(now + SOURCE_FINISH_TIMEOUT);
        let mut tx = Tx::default();
        let source = state.session_mut(job.source_session_id).unwrap();
        source.last_output_at = Some(now);

        assert!(state.advance_handover(&mut job, now, &mut tx).is_ok());
        let result = state.advance_handover(
            &mut job,
            now + LEDGER_GRACE + Duration::from_secs(1),
            &mut tx,
        );
        assert!(result.is_ok(), "{:?}", result.err());
        assert!(matches!(job.stage, HandoverStage::ExtractingSummary { .. }));
        assert_eq!(job.deadline, Some(now + SOURCE_FINISH_TIMEOUT));
    }

    #[test]
    fn handover_keeps_the_assigned_project_and_current_working_directory() {
        let (mut state, job) = handover_fixture();
        let catalog_root = job.project_root.join("assigned-project");
        state.catalog.projects[0].path = catalog_root.clone();
        assert!(!state.catalog.projects[0].contains_path(&job.cwd));

        state.open_handover_dialog(job.source_session_id);
        state.confirm_handover(&mut Tx::default());
        let pending = state
            .handovers
            .pop()
            .expect("handover from an external directory");
        assert_eq!(pending.project_root, catalog_root);
        assert_eq!(pending.cwd, job.cwd);
    }

    #[test]
    fn handover_rejects_a_changed_target_draft_after_an_approval_gate() {
        let (mut state, mut job) = handover_fixture();
        let target = state.add_session_for_test(0, job.cwd.clone(), None);
        let mut tx = Tx::default();
        let now = Instant::now();
        job.target_session_id = Some(target);
        job.document = Some(HandoverDocViewer {
            title: "交接文档".into(),
            path: job.cwd.join("handover-0-1.md"),
            content: "摘要正文".into(),
        });
        job.stage = HandoverStage::SubmittingTarget { send_enter_at: now };
        job.deadline = Some(now + TARGET_READY_TIMEOUT);
        job.target_wait_deadline = Some(now + TARGET_BLOCKED_TIMEOUT);

        state.set_handover_agent_for_test(target, Agent::Codex, Status::Blocked);
        assert!(matches!(
            state.advance_handover(&mut job, now, &mut tx),
            Ok(HandoverProgress::Pending)
        ));
        assert!(state.handover_banner(&job).1);
        assert_eq!(job.deadline, job.target_wait_deadline);

        state.set_handover_agent_for_test(target, Agent::Codex, Status::Ready);
        let session = state.session_mut(target).unwrap();
        session.manual_input = 1;
        session.display.process(
            "\x1b[2J\x1b[H› 请先读取交接文档 \"handover-0-1.md\" changed\r\n? for shortcuts"
                .as_bytes(),
        );
        let reason = state
            .advance_handover(&mut job, now, &mut tx)
            .err()
            .unwrap();
        assert!(reason.contains("输入已变更"));
        assert!(!state.handover_banner(&job).1);
    }

    #[test]
    fn handover_cancellation_retains_summary_and_ignores_late_launch() {
        let (mut state, mut job) = handover_fixture();
        let target = state.next_session;
        job.target_session_id = Some(target);
        job.summary = Some("当前阶段已完成，下一阶段补齐自动化验证。".into());
        state.pending_launches.insert(
            target,
            PendingLaunch {
                project: 0,
                mobile_grant: None,
                codex_home: None,
                handover: None,
                auto_name: None,
            },
        );
        state.focus_on_launch = Some(target);
        let id = job.id;
        let cwd = job.cwd.clone();
        state.handovers.push(job);
        state.cancel_handover(id);
        assert!(state.handovers.is_empty());
        assert!(!state.pending_launches.contains_key(&target));
        assert_eq!(state.focus_on_launch, None);

        state.finish_launch(
            LaunchResult {
                id: target,
                size: (80, 24),
                cwd,
                process: Err(io::Error::other("late result")),
            },
            &mut Tx::default(),
        );
        assert_eq!(state.notice.as_deref(), Some("交接已取消。"));
        state.open_handover_fallback();
        assert!(
            state
                .handover_doc_viewer
                .unwrap()
                .content
                .contains("下一阶段")
        );
    }

    #[test]
    fn launcher_discovery_preserves_the_hovered_button_until_the_pointer_leaves() {
        let mut state = State::for_test();
        state.catalog.projects = vec![Project {
            path: std::env::temp_dir(),
            pinned: false,
            working_dir: None,
        }];
        state.open_terminal_launcher_for_test(0, vec![], vec![]);
        state.set_launcher_hover(LauncherHover::Shell, true);
        state.launcher_discovery = Some((
            Instant::now(),
            LauncherDiscovery {
                agents: vec![Agent::Codex],
                ..LauncherDiscovery::default()
            },
        ));
        let mut tx = Tx::default();
        state.poll(0.0, &mut tx);
        assert!(state.terminal_launcher.as_ref().unwrap().agents.is_empty());
        state.set_launcher_hover(LauncherHover::Shell, false);
        state.poll(0.0, &mut tx);
        assert_eq!(
            state.terminal_launcher.as_ref().unwrap().agents,
            [Agent::Codex]
        );
    }

    #[test]
    fn opening_a_project_terminal_claims_its_in_flight_preparation() {
        let cwd = std::env::temp_dir();
        let mut state = State::for_test();
        state.catalog_path = None;
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.waker = Some(std::sync::Arc::new(|| {}));
        let mut tx = Tx::default();

        state.open_terminal_launcher(0);
        state.launch_launcher_shell(&mut tx);
        assert_eq!(state.starting_prepared_shell, state.focus_on_launch);
        assert_eq!(state.launching(), 1);

        let timeout = Instant::now() + Duration::from_secs(8);
        loop {
            state.poll(0.0, &mut tx);
            if let Some(session) = state.sessions.first()
                && session.display.prompt_epoch() > 0
            {
                assert!(same_path(
                    session.working_dir(),
                    &canonical_compatible_path(&cwd),
                ));
                break;
            }
            assert!(
                Instant::now() < timeout,
                "prepared PowerShell prompt did not arrive"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(state.sessions.len(), 1);
        assert!(state.starting_prepared_shell.is_none());
    }

    #[test]
    fn masked_shell_input_stays_out_of_the_conversation_list() {
        fn wait_for(state: &mut State, mut ready: impl FnMut(&mut TerminalDisplay) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut tx = Tx::default();
            loop {
                state.poll(0.0, &mut tx);
                if let Some(session) = state.sessions.first_mut()
                    && ready(&mut session.display)
                {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "PowerShell prompt did not arrive"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        let cwd = std::env::temp_dir();
        let mut state = State::for_test();
        state.catalog_path = None;
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.start_terminal(0, cwd, LaunchTarget::Shell, None);
        wait_for(&mut state, |display| display.prompt_epoch() > 0);
        state.input(
            1,
            b"$null = Read-Host -AsSecureString 'AuditPrompt'\r".to_vec(),
        );
        wait_for(&mut state, |display| {
            display.live_screen().contains("AuditPrompt:")
        });
        let epoch = state.sessions[0].display.prompt_epoch();
        state.input(1, b"masked-test-value\r".to_vec());
        wait_for(&mut state, |display| display.prompt_epoch() > epoch);
        assert!(
            !state.sessions[0]
                .display
                .live_screen()
                .contains("masked-test-value")
        );

        let mut runtime = rune::Runtime::new(
            state,
            crate::ui::view,
            (1240.0, 780.0),
            rune::Env::new(true, 1.0),
        );
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(runtime.state.sessions[0].display.prompt_count(), 0);
        assert!(runtime.presented("terminal-command-rows-1").is_none());
        assert!(runtime.presented("terminal-command-1-1").is_none());
    }

    #[test]
    fn exited_terminal_limit_keeps_the_visible_terminal_and_close_target() {
        let mut state = State::for_test();
        let cwd = PathBuf::from("project");
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.selected_sessions.insert(0, 1);
        state.closing = Some(CloseTarget::Terminal(2));
        state.sessions = (1..=EXITED_TERMINAL_LIMIT as u64 + 2)
            .map(|id| Session {
                id,
                project: 0,
                agent: None,
                custom_name: None,
                auto_name: None,
                submitted_title: None,
                display: TerminalDisplay::new(80, 24),
                process: None,
                handover_from: None,
                handover_generation: None,
                review_from: None,
                workflow_doc: None,
                codex_home: None,
                last_output_at: None,
                watch_preview_dirty: false,
                watch_preview_refreshed_at: None,
                pty_pending: false,
                manual_input: 0,
                handover_observed: None,
                handover_empty: false,
                handover_launch_failed: false,
                size: (80, 24),
                cwd: cwd.clone(),
                reported_cwd: None,
                external_root: None,
                exited: true,
                detected: None,
                saw_work: false,
                seen_shell_prompt: 0,
            })
            .collect();
        state.prune_exited_terminals(Some(1), &mut Tx::default());
        assert_eq!(state.sessions.len(), EXITED_TERMINAL_LIMIT);
        assert_eq!(state.selected_session().unwrap().id, 1);
        assert!(matches!(state.closing, Some(CloseTarget::Terminal(2))));
        assert_eq!(state.sessions[2].id, 5);
    }

    #[test]
    fn sidebar_terminal_close_confirms_the_clicked_session() {
        fn click(runtime: &mut rune::Runtime<State>, key: &str) {
            let ([x, y, w, h], _) = runtime.presented(key).expect(key);
            let (x, y) = (x + w / 2.0, y + h / 2.0);
            runtime.pointer_move(x, y);
            runtime.frame(1.0 / 60.0);
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(1.0 / 60.0);
        }

        let path = PathBuf::from("project");
        let mut state = State::for_test();
        state.catalog.projects = vec![Project {
            path: path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.selected_sessions.insert(0, 1);
        state.sessions = (1..=2)
            .map(|id| Session {
                id,
                project: 0,
                agent: None,
                custom_name: None,
                auto_name: None,
                submitted_title: None,
                display: TerminalDisplay::new(80, 24),
                process: None,
                handover_from: None,
                handover_generation: None,
                review_from: None,
                workflow_doc: None,
                codex_home: None,
                last_output_at: None,
                watch_preview_dirty: false,
                watch_preview_refreshed_at: None,
                pty_pending: false,
                manual_input: 0,
                handover_observed: None,
                handover_empty: false,
                handover_launch_failed: false,
                size: (80, 24),
                cwd: path.clone(),
                reported_cwd: None,
                external_root: None,
                exited: false,
                detected: None,
                saw_work: false,
                seen_shell_prompt: 0,
            })
            .collect();
        let mut runtime = rune::Runtime::new(
            state,
            crate::ui::view,
            (900.0, 560.0),
            rune::Env::new(true, 1.0),
        );
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }

        click(&mut runtime, "close-terminal-2");
        let ([x, y, w, h], _) = runtime.presented("close-terminal-2").unwrap();
        let ([px, py, pw, ph], _) = runtime.presented("terminal-close-popover").unwrap();
        let ([_, ty, _, th], _) = runtime.presented("terminal-close-tail").unwrap();
        assert!(px >= x + w && px + pw <= 900.0 && py >= 0.0 && py + ph <= 560.0);
        assert!((y + h / 2.0 - ty - th / 2.0).abs() <= 1.0);
        assert!(matches!(
            runtime.state.closing,
            Some(CloseTarget::Terminal(2))
        ));
        assert_eq!(runtime.state.selected_session().unwrap().id, 1);
        assert_eq!(runtime.state.sessions.len(), 2);
        click(&mut runtime, "select-agent-2");
        assert_eq!(runtime.state.selected_session().unwrap().id, 1);
        assert!(runtime.state.closing.is_none());
        assert_eq!(runtime.state.sessions.len(), 2);

        let ([x, y, w, h], _) = runtime.presented("agent-node-2").unwrap();
        runtime.secondary_down(x + w / 2.0, y + h / 2.0);
        runtime.secondary_up(x + w / 2.0, y + h / 2.0);
        runtime.frame(1.0 / 60.0);
        runtime.resolve_popup(Some("close-agent")).unwrap();
        runtime.frame(1.0 / 60.0);
        assert!(runtime.presented("terminal-close-popover").is_some());
        assert!(matches!(
            runtime.state.closing,
            Some(CloseTarget::Terminal(2))
        ));

        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.closing.is_none());
        assert_eq!(runtime.state.sessions.len(), 2);

        click(&mut runtime, "close-terminal-1");
        click(&mut runtime, "terminal-close-cancel");
        assert_eq!(runtime.state.sessions.len(), 2);
        click(&mut runtime, "close-terminal-2");
        click(&mut runtime, "terminal-close-confirm");
        assert_eq!(runtime.state.selected_session().unwrap().id, 1);
        assert_eq!(runtime.state.sessions.len(), 1);
        assert!(runtime.state.closing.is_none());
    }

    #[test]
    fn history_resume_uses_the_recorded_directory_or_the_original_project() {
        let original = PathBuf::from(r"F:\Original");
        let recorded = PathBuf::from(r"F:\记录的目录");
        let mut state = State::for_test();
        state.catalog.projects = vec![Project {
            path: original.clone(),
            pinned: false,
            working_dir: Some(PathBuf::from(r"F:\Newer")),
        }];
        state.project = Some(0);
        state.section = Section::History;
        state.history = History::Ready(HistorySnapshot {
            conversations: [
                None,
                Some(recorded.clone()),
                Some(PathBuf::from("relative")),
            ]
            .into_iter()
            .map(|cwd| crate::projects::Conversation {
                agent: "codex".into(),
                session_id: "01944141-a9e8-7b89-92fe-011231231234".into(),
                cwd,
                messages: Vec::new(),
                body: None,
            })
            .collect(),
            limited: false,
        });
        let id = "01944141-a9e8-7b89-92fe-011231231234";
        assert_eq!(
            state.prepare_history_resume(0, "codex", id).unwrap().cwd,
            original
        );
        assert_eq!(
            state.prepare_history_resume(1, "codex", id).unwrap().cwd,
            recorded
        );
        assert!(state.prepare_history_resume(2, "codex", id).is_none());
        assert!(state.prepare_history_resume(0, "claude", id).is_none());
        if let History::Ready(snapshot) = &mut state.history {
            snapshot.limited = true;
        }
        assert!(state.prepare_history_resume(0, "codex", id).is_none());
        assert_eq!(
            state.prepare_history_resume(1, "codex", id).unwrap().cwd,
            recorded
        );
    }

    #[test]
    fn only_in_project_directory_changes_update_project_working_dir() {
        let temp = std::env::temp_dir().join(format!(
            "awb-app-cwd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = temp.join("Project");
        let subdir = root.join("中文;子目录");
        let other = temp.join("Other");
        let other_sub = other.join("nested");
        std::fs::create_dir_all(&subdir).unwrap();
        std::fs::create_dir_all(other.join(".git")).unwrap();
        std::fs::create_dir_all(&other_sub).unwrap();

        let root = canonical_compatible_path(&temp.join("Project"));
        let subdir = canonical_compatible_path(&subdir);
        let other = canonical_compatible_path(&other);
        let other_sub = canonical_compatible_path(&other_sub);

        let mut project = Project {
            path: root.clone(),
            pinned: true,
            working_dir: Some(other.clone()),
        };
        let mut session = Session {
            id: 1,
            project: 0,
            agent: None,
            custom_name: None,
            auto_name: None,
            submitted_title: None,
            display: TerminalDisplay::new(80, 24),
            process: None,
            handover_from: None,
            handover_generation: None,
            review_from: None,
            workflow_doc: None,
            codex_home: None,
            last_output_at: None,
            watch_preview_dirty: false,
            watch_preview_refreshed_at: None,
            pty_pending: false,
            manual_input: 0,
            handover_observed: None,
            handover_empty: false,
            handover_launch_failed: false,
            size: (80, 24),
            cwd: root.clone(),
            reported_cwd: None,
            external_root: None,
            exited: false,
            detected: None,
            saw_work: false,
            seen_shell_prompt: 0,
        };

        // Initial same-root OSC 9;9 prompt is a no-op; legacy outside working_dir falls back to root.
        let root_prompt = format!("\x1b]9;9;{}\x1b\\", root.display());
        session.display.process(root_prompt.as_bytes());
        assert_eq!(session.update_working_dir(&mut project), (false, false));
        assert_eq!(project.working_dir(), root);
        assert_eq!(project.name(), "Project");

        // Navigating into a subdirectory inside the project updates working_dir, keeping name locked.
        let sub_prompt = format!("\x1b]9;9;{}\x1b\\", subdir.display());
        session.display.process(sub_prompt.as_bytes());
        assert_eq!(session.update_working_dir(&mut project), (true, true));
        assert_eq!(project.working_dir(), subdir);
        assert_eq!(project.name(), "Project");
        assert!(session.external_root.is_none());
        assert_eq!(session.update_working_dir(&mut project), (false, false));

        // Navigating to an outside Git repo updates session.cwd & external_root without hijacking project.
        let other_prompt = format!("\x1b]9;9;{}\x1b\\", other_sub.display());
        session.display.process(other_prompt.as_bytes());
        assert_eq!(session.update_working_dir(&mut project), (true, false));
        assert_eq!(session.working_dir(), other_sub);
        assert_eq!(project.working_dir(), subdir);
        assert_eq!(project.name(), "Project");
        assert_eq!(
            session.external_root.as_deref(),
            Some(other.canonicalize().unwrap().as_path())
                .map(|p| awok::project_context::detect_project_root(p).unwrap())
                .as_deref()
        );

        // Returning to project root clears external_root and resets project.working_dir to None.
        session.display.process(root_prompt.as_bytes());
        assert_eq!(session.update_working_dir(&mut project), (true, true));
        assert_eq!(project.working_dir(), root);
        assert!(project.working_dir.is_none());
        assert!(session.external_root.is_none());
        assert_eq!(project.name(), "Project");
        assert!(project.pinned);

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn switching_external_session_migrates_to_existing_or_imports_new_project() {
        let temp = std::env::temp_dir().join(format!(
            "awb-app-migrate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let proj_a = temp.join("Alpha");
        let proj_b = temp.join("Beta");
        let proj_c = temp.join("Gamma");
        let proj_c_sub = proj_c.join("src");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();
        std::fs::create_dir_all(proj_c.join(".git")).unwrap();
        std::fs::create_dir_all(&proj_c_sub).unwrap();
        let catalog_path = temp.join("projects.json");
        let a_entry = Catalog::import(&catalog_path, &proj_a).unwrap();
        let b_entry = Catalog::import(&catalog_path, &proj_b).unwrap();

        let mut state = State::for_test();
        state.catalog_path = Some(catalog_path.clone());
        state.catalog.projects = vec![a_entry.clone(), b_entry.clone()];
        state.project = Some(0);
        state.recording_cli = Some(Err("skip cli in test".into()));

        // Two terminals under Alpha: session 1 stays in Alpha, session 2 cd'd into existing Beta.
        let s1 = state.add_session_for_test(0, a_entry.path.clone(), None);
        let s2 = state.add_session_for_test(0, b_entry.path.clone(), Some(b_entry.path.clone()));
        let target = state
            .selected_session_external_target()
            .expect("external target for existing project");
        assert_eq!(target.session_id, s2);
        assert_eq!(target.existing_project, Some(1));
        assert_eq!(target.name(), "Beta");

        // Migrating session 2 moves only session 2 to Beta; Alpha keeps session 1.
        let mut tx = Tx::default();
        state.switch_session_to_external_project(s2, &mut tx);
        assert_eq!(state.project, Some(1));
        assert_eq!(state.selected_sessions.get(&0), Some(&s1));
        assert_eq!(state.selected_sessions.get(&1), Some(&s2));
        assert!(state.selected_session_external_target().is_none());

        // Now session 2 cd's into a brand-new Git repo Gamma/src -> detects root Gamma, imports & migrates.
        let gamma_root =
            awok::project_context::detect_project_root(&proj_c_sub).expect("gamma root");
        {
            let project = &mut state.catalog.projects[1];
            let session = state
                .sessions
                .iter_mut()
                .find(|session| session.id == s2)
                .unwrap();
            let prompt = format!("\x1b]9;9;{}\x1b\\", proj_c_sub.display());
            session.display.process(prompt.as_bytes());
            let (cwd_changed, dir_changed) = session.update_working_dir(project);
            assert!(cwd_changed);
            assert!(!dir_changed);
        }
        let target = state
            .selected_session_external_target()
            .expect("external target for new project");
        assert_eq!(target.existing_project, None);
        assert_eq!(target.root, gamma_root);
        assert_eq!(target.name(), "Gamma");

        state.switch_session_to_external_project(s2, &mut tx);
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.catalog_busy {
            state.poll(0.0, &mut tx);
            assert!(Instant::now() < deadline, "catalog import timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(state.catalog.projects.len(), 3);
        assert_eq!(state.project, Some(2));
        assert_eq!(state.catalog.projects[2].name(), "Gamma");
        assert_eq!(
            state.catalog.projects[2].working_dir(),
            canonical_compatible_path(&proj_c_sub)
        );
        assert_eq!(state.selected_sessions.get(&2), Some(&s2));
        assert!(state.selected_session_external_target().is_none());

        // Guard: catalog_busy prevents migrating into an existing project (e.g., while closing).
        let s3 = state.add_session_for_test(0, b_entry.path.clone(), None);
        state.project = Some(0);
        // Existing project matches even when external_root is None.
        let existing_only = state
            .selected_session_external_target()
            .expect("matches existing catalog project even without detected root");
        assert_eq!(existing_only.existing_project, Some(1));
        state.catalog_busy = true;
        state.switch_session_to_external_project(s3, &mut tx);
        assert_eq!(state.project, Some(0));
        assert_eq!(state.session_mut(s3).unwrap().project, 0);
        state.catalog_busy = false;

        // Guard: if a session exits while async import is in flight, it is not migrated and stays exited.
        let proj_d = temp.join("Delta");
        std::fs::create_dir_all(&proj_d).unwrap();
        let delta_root = awok::project_context::detect_project_root(&proj_d).expect("delta root");
        let s4 = state.add_session_for_test(0, delta_root.clone(), Some(delta_root));
        state.switch_session_to_external_project(s4, &mut tx);
        assert!(state.catalog_busy);
        {
            let exited_session = state.session_mut(s4).unwrap();
            exited_session.exited = true;
            exited_session.external_root = None;
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.catalog_busy {
            state.poll(0.0, &mut tx);
            assert!(Instant::now() < deadline, "catalog import timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(state.project, Some(3));
        assert_eq!(state.session_mut(s4).unwrap().project, 0);
        assert!(state.selected_session_external_target().is_none());

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn closing_a_project_keeps_other_project_indices_and_cancels_late_launches() {
        let mut state = State::for_test();
        state.catalog.projects = ["A", "B", "C"]
            .map(|name| Project {
                path: PathBuf::from(name),
                pinned: false,
                working_dir: None,
            })
            .into();
        state.project = Some(2);
        state.selected_sessions = HashMap::from([(0, 5), (1, 6), (2, 7)]);
        state.collapsed_projects = HashSet::from([0, 1, 2]);
        state.pending_launches = [(8, 1), (9, 2)]
            .into_iter()
            .map(|(id, project)| {
                (
                    id,
                    PendingLaunch {
                        project,
                        mobile_grant: None,
                        codex_home: None,
                        handover: None,
                        auto_name: None,
                    },
                )
            })
            .collect();
        state.focus_on_launch = Some(8);
        let mut runtime = rune::Runtime::new(
            state,
            crate::ui::view,
            (1240.0, 780.0),
            rune::Env::new(true, 1.0),
        );
        runtime.update(|state, tx| {
            state.close_project(1, tx);
            state.finish_launch(
                LaunchResult {
                    id: 8,
                    size: (80, 24),
                    cwd: PathBuf::from("B"),
                    process: Err(io::Error::other("late result")),
                },
                tx,
            );
            assert_eq!(state.catalog.projects[1].name(), "C");
            assert_eq!(state.project, Some(1));
            assert_eq!(state.selected_sessions, HashMap::from([(0, 5), (1, 7)]));
            assert_eq!(state.collapsed_projects, HashSet::from([0, 1]));
            assert_eq!(state.pending_launches.len(), 1);
            assert_eq!(state.pending_launches[&9].project, 1);
            assert_eq!(state.focus_on_launch, None);
            assert!(
                !state
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("late result"))
            );
        });
    }

    #[test]
    fn recording_queue_auto_enables_recovers_after_fix_and_reports_missing_cli() {
        let temp = std::env::temp_dir().join(format!(
            "awb-app-rec-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let project = temp.join("proj");
        std::fs::create_dir_all(project.join(".codex")).unwrap();
        let cli = temp.join("AWok-cli.exe");
        std::fs::write(&cli, b"exe").unwrap();

        // Missing CLI reports error without touching project files.
        let mut missing_state = State::for_test();
        missing_state.catalog.projects = vec![Project {
            path: project.clone(),
            pinned: false,
            working_dir: None,
        }];
        missing_state.project = Some(0);
        missing_state.recording_cli = Some(Err("缺少配套 CLI".into()));
        missing_state.enqueue_recording(project.clone(), false);
        missing_state.pump_recording_queue();
        assert_eq!(
            missing_state.selected_recording_status(),
            Some(&RecordingStatus::Error("缺少配套 CLI".into()))
        );
        assert!(!project.join(".agents-go").exists());

        // Corrupt JSON fails cleanly, then refresh_history retries after fix.
        std::fs::write(project.join(".codex/hooks.json"), b"{broken").unwrap();
        let mut state = State::for_test();
        state.catalog.projects = vec![Project {
            path: project.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.section = Section::History;
        state.recording_cli = Some(Ok(cli));
        state.enqueue_recording(project.clone(), false);
        state.pump_recording_queue();

        let wait_recording = |state: &mut State| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut tx = Tx::default();
            loop {
                state.poll(0.0, &mut tx);
                if !matches!(
                    state.selected_recording_status(),
                    Some(RecordingStatus::Pending)
                ) {
                    break;
                }
                assert!(Instant::now() < deadline, "recording task timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_recording(&mut state);
        assert!(matches!(
            state.selected_recording_status(),
            Some(RecordingStatus::Error(msg)) if msg.contains("invalid JSON")
        ));

        std::fs::write(project.join(".codex/hooks.json"), b"{}").unwrap();
        state.refresh_history();
        wait_recording(&mut state);
        assert_eq!(
            state.selected_recording_status(),
            Some(&RecordingStatus::Ready)
        );
        assert!(project.join(".agents/hooks.json").is_file());
        assert!(project.join(".claude/settings.local.json").is_file());
        assert!(project.join(".agents-go/project.json").is_file());

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn launcher_branches_into_account_picker_only_when_multiple_accounts_exist() {
        let cwd = std::env::temp_dir();
        let mut state = State::for_test();
        state.catalog_path = None;
        state.catalog.projects = vec![Project {
            path: cwd,
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let account_b = PathBuf::from(r"C:\Users\demo\.codex-account-b");
        state.open_terminal_launcher_for_test(
            0,
            vec![Agent::Antigravity, Agent::Codex],
            vec![(
                Agent::Codex,
                vec![
                    AgentAccount {
                        id: "default".into(),
                        label: "默认账号".into(),
                        path_hint: "~/.codex".into(),
                        tag: None,
                        badge: None,
                        config_dir: None,
                    },
                    AgentAccount {
                        id: "account-b".into(),
                        label: "账号 B".into(),
                        path_hint: "~/.codex-account-b".into(),
                        tag: Some("account-b".into()),
                        badge: Some("B".into()),
                        config_dir: Some(account_b.clone()),
                    },
                ],
            )],
        );

        let mut tx = Tx::default();
        // Selecting Codex opens the multi-account step instead of launching immediately.
        state.select_launcher_agent(Agent::Codex, &mut tx);
        assert_eq!(
            state
                .terminal_launcher
                .as_ref()
                .and_then(|launcher| launcher.selected_agent),
            Some(Agent::Codex)
        );
        assert_eq!(state.launching(), 0);

        // Backing out returns to the top-level wheel.
        state.back_to_launcher_agents();
        assert_eq!(
            state
                .terminal_launcher
                .as_ref()
                .and_then(|launcher| launcher.selected_agent),
            None
        );

        // Selecting an account launches Codex with that codex_home and closes the launcher.
        state.select_launcher_agent(Agent::Codex, &mut tx);
        state.launch_launcher_account(Agent::Codex, Some(account_b.clone()), &mut tx);
        assert!(state.terminal_launcher.is_none());
        assert_eq!(state.launching(), 1);
        let pending = state.pending_launches.values().next().unwrap();
        assert_eq!(pending.codex_home.as_deref(), Some(account_b.as_path()));
    }

    #[test]
    fn launcher_handles_single_account_direct_launch_shell_project_removal_and_agent_switch() {
        let cwd = std::env::temp_dir();
        let mut state = State::for_test();
        state.catalog_path = None;
        state.catalog.projects = vec![
            Project {
                path: cwd.join("proj-a"),
                pinned: false,
                working_dir: None,
            },
            Project {
                path: cwd.clone(),
                pinned: false,
                working_dir: None,
            },
        ];
        state.project = Some(1);
        let mut tx = Tx::default();

        // Single-account agent launches immediately and closes the launcher.
        state.open_terminal_launcher_for_test(1, vec![Agent::Claude], vec![]);
        state.select_launcher_agent(Agent::Claude, &mut tx);
        assert!(state.terminal_launcher.is_none());
        assert_eq!(state.launching(), 1);

        // Shell launch closes launcher and queues a PowerShell session.
        state.open_terminal_launcher_for_test(1, vec![], vec![]);
        state.launch_launcher_shell(&mut tx);
        assert!(state.terminal_launcher.is_none());
        assert_eq!(state.launching(), 2);

        // Removing an earlier project shifts launcher.project; removing the target clears it.
        state.open_terminal_launcher_for_test(1, vec![Agent::Codex], vec![]);
        state.close_project(0, &mut tx);
        assert_eq!(state.terminal_launcher.as_ref().map(|l| l.project), Some(0));
        state.close_project(0, &mut tx);
        assert!(state.terminal_launcher.is_none());

        // Session::account() shows Codex account when idle or running Codex,
        // and hides it if the user starts a non-Codex agent in the same shell.
        state.catalog.projects.push(Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        });
        let sid = state.add_session_for_test(0, cwd, None);
        state.set_codex_home_for_test(sid, Some(PathBuf::from(r"C:\Users\demo\.codex-account-b")));
        assert_eq!(
            state.sessions[0].account().map(|a| a.tag),
            Some("account-b".into())
        );
        state.sessions[0].agent = Some((Agent::Codex, Status::Ready));
        assert_eq!(
            state.sessions[0].account().map(|a| a.badge),
            Some("B".into())
        );
        state.sessions[0].agent = Some((Agent::Claude, Status::Ready));
        assert!(state.sessions[0].account().is_none());
    }

    #[test]
    fn review_target_launch_failure_fails_fast_without_waiting_for_timeout() {
        let (mut state, mut job) = handover_fixture();
        let source = job.source_session_id;
        let target = state.add_session_for_test(0, job.cwd.clone(), None);
        let (sender, receiver) = mpsc::channel();
        sender
            .send(TerminalEvent::Output(
                format!("{AGENT_LAUNCH_FAILED}\r\n").into_bytes(),
            ))
            .unwrap();
        {
            let session = state.session_mut(target).unwrap();
            session.review_from = Some(source);
            session.handover_from = None;
            session.agent = None;
            session.process = Some(TerminalSession::from_test_events(receiver));
        }

        let mut tx = Tx::default();
        state.poll_terminals(0.0, &mut tx);
        assert!(state.session_mut(target).unwrap().handover_launch_failed);

        let now = Instant::now();
        job.workflow = SessionWorkflow::Review;
        job.target_agent = Agent::Claude;
        job.target_session_id = Some(target);
        job.stage = HandoverStage::WaitingTargetReady { ready_since: None };
        job.deadline = Some(now + TARGET_READY_TIMEOUT);
        let reason = state
            .advance_handover(&mut job, now, &mut tx)
            .err()
            .expect("review launch failure should fail immediately");
        assert!(reason.contains("未找到 Claude"), "{reason}");
        drop(sender);
    }

    #[test]
    fn background_working_dir_save_does_not_block_launcher_or_catalog_actions() {
        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let temp = TempDir(std::env::temp_dir().join(format!(
            "awb-app-wdir-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        let proj = temp.0.join("Repo");
        let sub = proj.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let catalog_path = temp.0.join("projects.json");
        let entry = Catalog::import(&catalog_path, &proj).unwrap();
        let sub_canon = canonical_compatible_path(&sub);

        let mut state = State::for_test();
        state.catalog_path = Some(catalog_path.clone());
        state.catalog.projects = vec![entry.clone()];
        state.project = Some(0);
        state
            .pending_working_dirs
            .insert(entry.path.clone(), Some(sub_canon.clone()));

        let mut tx = Tx::default();
        state.poll(0.0, &mut tx);
        assert!(state.working_dirs_busy);
        assert!(!state.catalog_busy);

        state.open_terminal_launcher_at(0, "new-terminal-0");
        assert!(state.terminal_launcher.is_some());

        state.set_project_pinned(0, true);
        assert!(state.catalog_busy);

        let deadline = Instant::now() + Duration::from_secs(5);
        while state.working_dirs_busy || state.catalog_busy {
            state.poll(0.0, &mut tx);
            assert!(Instant::now() < deadline, "catalog persistence timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(state.notice.is_none(), "{:?}", state.notice);
        assert!(state.catalog.projects[0].pinned);

        let reloaded = Catalog::load(&catalog_path).unwrap();
        assert_eq!(reloaded.projects.len(), 1);
        assert!(reloaded.projects[0].pinned);
        assert!(same_path(reloaded.projects[0].working_dir(), &sub_canon));
    }

    #[test]
    fn open_preview_file_sets_error_for_disallowed_type() {
        let mut state = State::for_test();
        state.open_preview_file(crate::preview::Change {
            root: std::env::current_dir().unwrap(),
            path: r"..\README.md".into(),
            status: "??".into(),
        });
        assert!(matches!(
            state.work.preview.content,
            Some(crate::preview::Content::Error(ref msg))
                if msg == "仅支持打开项目内受支持的文档、源码或图片"
        ));
    }
}
