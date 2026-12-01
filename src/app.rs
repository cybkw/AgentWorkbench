use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

use agent_workbench::project_context;
use rune::{FileDialogOptions, Ime, Latest, TextEdit, Tx, Waker};

use crate::agent_icons::AgentIcons;
use crate::agent_status::{self, Agent, Status};
use crate::codex_preflight;
use crate::conpty::{TerminalEvent, TerminalSession};
use crate::launch::{ResumeSession, powershell};
use crate::projects::{
    Catalog, HistorySnapshot, Project, canonical_compatible_path, load_history,
    normalized_path_len, same_path,
};
use crate::terminal_view::{TerminalDisplay, terminal_key};

const EXITED_TERMINAL_LIMIT: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Terminal,
    History,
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

pub struct HistoryResume {
    project_path: PathBuf,
    cwd: PathBuf,
    session: ResumeSession,
}

pub struct Session {
    pub id: u64,
    pub project: usize,
    pub agent: Option<(Agent, Status)>,
    pub display: TerminalDisplay,
    pub process: Option<TerminalSession>,
    size: (u16, u16),
    cwd: PathBuf,
    reported_cwd: Option<PathBuf>,
    external_root: Option<PathBuf>,
    exited: bool,
    detected: Option<Agent>,
    saw_work: bool,
    seen_shell_prompt: u64,
}

impl Session {
    pub fn working_dir(&self) -> &Path {
        &self.cwd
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
        let next = self.detected.and_then(|agent| {
            let screen = self.display.live_screen();
            let previous = self.agent.filter(|(current, _)| *current == agent);
            if (new_shell_prompt || previous.is_none()) && agent_status::shell_is_at_prompt(&screen)
            {
                return None;
            }
            let previous_status = previous.map_or(Status::Ready, |(_, status)| status);
            if previous_status == Status::Ready {
                self.saw_work = false;
            }
            let mut status = agent_status::status(agent, previous_status, &screen);
            if previous.is_none()
                && status == Status::Ready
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
}

struct LaunchResult {
    id: u64,
    size: (u16, u16),
    cwd: PathBuf,
    process: io::Result<TerminalSession>,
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
    WorkingDirsSaved,
}

fn after_removal(project: usize, removed: usize) -> Option<usize> {
    match project.cmp(&removed) {
        std::cmp::Ordering::Less => Some(project),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(project - 1),
    }
}

pub struct State {
    pub catalog: Catalog,
    catalog_path: Option<PathBuf>,
    pub project_filter: TextEdit,
    pub sidebar_width: Option<f32>,
    pub sidebar_list_width: Option<f32>,
    pub window_width: f32,
    pub agent_icons: Option<AgentIcons>,
    pub catalog_busy: bool,
    pub project: Option<usize>,
    pub section: Section,
    pub sessions: Vec<Session>,
    pending_launches: HashMap<u64, usize>,
    launch_sender: Sender<LaunchResult>,
    launch_receiver: Receiver<LaunchResult>,
    focus_on_launch: Option<u64>,
    selected_sessions: HashMap<usize, u64>,
    collapsed_projects: HashSet<usize>,
    terminal_size: Option<(u16, u16)>,
    ime_owner: Option<u64>,
    next_session: u64,
    pub closing: Option<CloseTarget>,
    pub history: History,
    pub conversation: Option<usize>,
    pub history_page: usize,
    pub message_page: usize,
    pub message_detail: Option<(usize, usize)>,
    history_request: Latest<io::Result<HistorySnapshot>>,
    history_fork_request: Latest<(HistoryResume, io::Result<PathBuf>)>,
    pub history_fork_busy: bool,
    recording_status: HashMap<PathBuf, RecordingStatus>,
    recording_queue: VecDeque<PathBuf>,
    recording_request: Latest<(PathBuf, Result<PathBuf, String>)>,
    recording_busy: bool,
    recording_cli: Option<Result<PathBuf, String>>,
    catalog_request: Latest<io::Result<CatalogChange>>,
    pending_working_dirs: HashMap<PathBuf, Option<PathBuf>>,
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
        let (launch_sender, launch_receiver) = mpsc::channel();
        Self {
            project: (!catalog.projects.is_empty()).then_some(0),
            catalog,
            catalog_path,
            project_filter: TextEdit::default(),
            sidebar_width: None,
            sidebar_list_width: None,
            window_width: 1240.0,
            agent_icons: None,
            catalog_busy: false,
            section: Section::Terminal,
            sessions: Vec::new(),
            pending_launches: HashMap::new(),
            launch_sender,
            launch_receiver,
            focus_on_launch: None,
            selected_sessions: HashMap::new(),
            collapsed_projects: HashSet::new(),
            terminal_size: None,
            ime_owner: None,
            next_session: 1,
            closing: None,
            history: History::Empty,
            conversation: None,
            history_page: 0,
            message_page: 0,
            message_detail: None,
            history_request: Latest::default(),
            history_fork_request: Latest::default(),
            history_fork_busy: false,
            recording_status: HashMap::new(),
            recording_queue: VecDeque::new(),
            recording_request: Latest::default(),
            recording_busy: false,
            recording_cli: None,
            catalog_request: Latest::default(),
            pending_working_dirs: HashMap::new(),
            notice,
            waker: None,
        }
    }

    pub fn setup(&mut self, waker: Waker) {
        self.history_request.set_waker(waker.clone());
        self.history_fork_request.set_waker(waker.clone());
        self.recording_request.set_waker(waker.clone());
        self.catalog_request.set_waker(waker.clone());
        self.agent_icons = Some(AgentIcons::load(waker.clone()));
        self.waker = Some(waker);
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
            self.notice = Some("请先修复项目列表存储，再重新打开工作台。".into());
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
            display: TerminalDisplay::new(80, 24),
            process: None,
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

    fn change_catalog(
        &mut self,
        change: impl FnOnce(PathBuf) -> io::Result<CatalogChange> + Send + 'static,
    ) {
        if self.catalog_busy {
            return;
        }
        let Some(catalog_path) = self.catalog_path.clone() else {
            self.notice = Some("请先修复项目列表存储，再重新打开工作台。".into());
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
        self.cancel_history_fork();
        self.project = Some(project);
        self.focus_on_launch = None;
        self.notice = None;
        self.closing = None;
        self.clear_history();
        if self.section == Section::History {
            self.refresh_history();
        } else {
            self.focus_terminal(tx);
        }
    }

    pub fn set_section(&mut self, section: Section, tx: &mut Tx) {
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

    fn clear_history(&mut self) {
        self.history_request.cancel();
        self.history = History::Empty;
        self.conversation = None;
        self.message_detail = None;
    }

    pub fn refresh_history(&mut self) {
        let Some(project) = self.project else { return };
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
        self.history = History::Loading;
        self.conversation = None;
        self.history_page = 0;
        self.message_page = 0;
        self.message_detail = None;
        self.history_request
            .request(path, |path| load_history(&path));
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
        if conversation.agent != agent || conversation.session_id != session_id {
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
        })
    }

    pub fn resume_history(&mut self, resume: HistoryResume, tx: &mut Tx) {
        let Some(index) = self.history_project(&resume) else {
            return;
        };
        self.set_section(Section::Terminal, tx);
        self.collapsed_projects.remove(&index);
        self.start_terminal(index, resume.cwd, Some(resume.session));
    }

    fn history_project(&self, resume: &HistoryResume) -> Option<usize> {
        self.project.filter(|&index| {
            self.section == Section::History
                && self
                    .catalog
                    .projects
                    .get(index)
                    .is_some_and(|project| project.path == resume.project_path)
        })
    }

    pub fn fork_history(&mut self, resume: HistoryResume, profile: PathBuf) {
        if self.history_fork_busy || self.history_project(&resume).is_none() {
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

    pub fn project_expanded(&self, project: usize) -> bool {
        !self.collapsed_projects.contains(&project)
    }

    pub fn toggle_project(&mut self, project: usize) {
        if !self.collapsed_projects.remove(&project) {
            self.collapsed_projects.insert(project);
        }
    }

    pub fn open_project_terminal(&mut self, project: usize, tx: &mut Tx) {
        if self.project != Some(project) || self.section != Section::Terminal {
            self.section = Section::Terminal;
            self.select_project(project, tx);
        }
        let cwd = self.catalog.projects[project].working_dir().to_owned();
        self.start_terminal(project, cwd, None);
    }

    pub fn launching(&self) -> usize {
        self.pending_launches.len()
    }

    fn start_terminal(&mut self, project: usize, cwd: PathBuf, resume: Option<ResumeSession>) {
        let id = self.next_session;
        self.next_session += 1;
        let size = self.terminal_size.unwrap_or((100, 30));
        let sender = self.launch_sender.clone();
        let wake = self.waker.clone();
        let worker = std::thread::Builder::new()
            .name("workbench-pty-launch".into())
            .spawn(move || {
                let process = powershell(resume).and_then(|launch| {
                    TerminalSession::spawn(
                        &launch.program,
                        &launch.args,
                        &cwd,
                        size.0,
                        size.1,
                        launch.codex_home.as_deref(),
                    )
                });
                let result = LaunchResult {
                    id,
                    size,
                    cwd,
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
                self.pending_launches.insert(id, project);
                self.focus_on_launch = Some(id);
                self.notice = None;
            }
            Err(error) => self.notice = Some(format!("无法启动 PowerShell：{error}")),
        }
    }

    fn finish_launch(&mut self, result: LaunchResult, tx: &mut Tx) {
        let LaunchResult {
            id,
            size,
            cwd,
            process,
        } = result;
        let Some(project) = self.pending_launches.remove(&id) else {
            return;
        };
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
                    display: TerminalDisplay::new(size.0, size.1),
                    process: Some(process),
                    size,
                    cwd: canonical_compatible_path(&cwd),
                    reported_cwd: None,
                    external_root: None,
                    exited: false,
                    detected: None,
                    saw_work: false,
                    seen_shell_prompt: 0,
                };
                if let Some(project_entry) = self.catalog.projects.get(project) {
                    session.refresh_external_root(project_entry);
                }
                self.sessions.insert(index, session);
                let selected = self.selected_sessions.entry(project).or_insert(id);
                if requested_focus {
                    *selected = id;
                }
                if *selected == id
                    && self.project == Some(project)
                    && self.section == Section::Terminal
                {
                    self.focus_terminal(tx);
                }
            }
            Err(error) => self.notice = Some(format!("无法启动 PowerShell：{error}")),
        }
    }

    pub fn select_session(&mut self, id: u64, tx: &mut Tx) {
        if let Some(project) = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .map(|s| s.project)
        {
            self.cancel_history_fork();
            if self.section == Section::History {
                self.clear_history();
            }
            self.section = Section::Terminal;
            self.selected_sessions.insert(project, id);
            if self.project != Some(project) {
                self.select_project(project, tx);
                return;
            }
            self.focus_on_launch = None;
            self.notice = None;
            self.closing = None;
            self.focus_terminal(tx);
        }
    }

    fn focus_terminal(&mut self, tx: &mut Tx) {
        if let Some(id) = self.selected_session().map(|session| session.id)
            && let Some(session) = self.session_mut(id)
        {
            session.display.refresh();
            tx.focus_when_shown(terminal_key(id), false);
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
        let project = self.sessions.remove(index).project;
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
        let removed_project = self.catalog.projects.remove(removed);
        self.recording_status.remove(&removed_project.path);
        self.recording_queue
            .retain(|path| path != &removed_project.path);
        self.sessions.retain_mut(|session| {
            let Some(index) = after_removal(session.project, removed) else {
                return false;
            };
            session.project = index;
            true
        });
        self.pending_launches.retain(|_, project| {
            let Some(index) = after_removal(*project, removed) else {
                return false;
            };
            *project = index;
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

    pub fn input(&mut self, id: u64, bytes: Vec<u8>) {
        let Some(session) = self.session_mut(id) else {
            return;
        };
        if session.display.showing_command_context() {
            return;
        }
        let Some(process) = session.process.as_ref() else {
            return;
        };
        session.display.clear_selection();
        let submitted = matches!(session.agent, Some((Agent::Codex, _)))
            && matches!(bytes.as_slice(), b"\r" | b"\n");
        if let Err(error) = process.write(bytes) {
            self.notice = Some(format!("终端输入失败：{error}"));
        } else if submitted {
            session.display.note_codex_submit();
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

    pub fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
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
                    let imported_path = self.catalog.projects[index].path.clone();
                    self.enqueue_recording(imported_path.clone(), false);
                    self.pump_recording_queue();
                    match action {
                        ImportAction::SelectOnly => {
                            self.select_project(index, tx);
                        }
                        ImportAction::StartTerminal => {
                            self.section = Section::Terminal;
                            self.collapsed_projects.remove(&index);
                            self.select_project(index, tx);
                            self.start_terminal(index, imported_path, None);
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
                Ok(CatalogChange::WorkingDirsSaved) => {}
                Err(error) => self.notice = Some(error.to_string()),
            }
            changed = true;
        }
        if let Some(result) = self.history_request.take() {
            match result {
                Ok(snapshot) if snapshot.conversations.is_empty() && !snapshot.limited => {
                    self.history = History::Empty;
                }
                Ok(snapshot) => {
                    self.conversation = (!snapshot.conversations.is_empty()).then_some(0);
                    self.history = History::Ready(snapshot);
                }
                Err(error) => self.history = History::Error(error.to_string()),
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
            if self.history_project(&resume).is_some() {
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

        let visible = (self.section == Section::Terminal)
            .then(|| self.selected_session().map(|session| session.id))
            .flatten();
        let mut terminal_exited = false;
        for session in &mut self.sessions {
            let Some(process) = &session.process else {
                continue;
            };
            let mut output = false;
            let mut processes_changed = false;
            let mut drained = false;
            let mut exited = false;
            let was_codex = matches!(session.agent, Some((Agent::Codex, _)));
            // Limit work per session and yield back to Rune when output is bursty.
            for _ in 0..24 {
                match process.try_recv() {
                    Ok(TerminalEvent::Output(bytes)) => {
                        session.display.process(&bytes);
                        output = true;
                    }
                    Ok(TerminalEvent::Processes(processes)) => {
                        session.detected = agent_status::identify(&processes);
                        processes_changed = true;
                    }
                    Ok(TerminalEvent::Exited) | Err(TryRecvError::Disconnected) => {
                        session.process = None;
                        session.detected = None;
                        session.external_root = None;
                        session.exited = true;
                        processes_changed = true;
                        exited = true;
                        terminal_exited = true;
                        drained = true;
                        changed = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => {
                        drained = true;
                        break;
                    }
                }
            }
            if !drained {
                tx.wake_after(Duration::from_millis(1));
            }
            if processes_changed || (output && session.detected.is_some()) {
                changed |= session.observe_agent();
            }
            if output || processes_changed {
                let commands_changed = session.display.index_turns(
                    was_codex && exited || matches!(session.agent, Some((Agent::Codex, _))),
                );
                changed |= commands_changed && visible == Some(session.id);
            }
            if output {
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
            if exited {
                session.display.preserve_final_screen();
            }
            if (output || exited) && visible == Some(session.id) {
                session.display.refresh();
                // Cursor and key modes can change independently of the cells.
                changed = true;
            }
        }
        if terminal_exited {
            self.prune_exited_terminals(visible, tx);
        }
        if !self.catalog_busy
            && !self.pending_working_dirs.is_empty()
            && let Some(path) = self.catalog_path.clone()
        {
            let updates = std::mem::take(&mut self.pending_working_dirs);
            self.catalog_busy = true;
            self.catalog_request.request(path, move |path| {
                Catalog::save_working_dirs(&path, updates)
                    .map(|()| CatalogChange::WorkingDirsSaved)
                    .map_err(|error| io::Error::other(format!("无法保存项目工作目录：{error}")))
            });
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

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
        let mut state = State::open();
        state.catalog_path = None;
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.start_terminal(0, cwd, None);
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
        assert!(runtime.presented("terminal-command-rows-1").is_some());
        assert!(runtime.presented("terminal-command-1-1").is_none());
    }

    #[test]
    fn exited_terminal_limit_keeps_the_visible_terminal_and_close_target() {
        let mut state = State::open();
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
                display: TerminalDisplay::new(80, 24),
                process: None,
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
    fn terminal_tab_close_confirms_the_clicked_session() {
        fn click(runtime: &mut rune::Runtime<State>, key: &str) {
            let ([x, y, w, h], _) = runtime.presented(key).expect(key);
            let (x, y) = (x + w / 2.0, y + h / 2.0);
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(1.0 / 60.0);
        }

        let path = PathBuf::from("project");
        let mut state = State::open();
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
                display: TerminalDisplay::new(80, 24),
                process: None,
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
            (1240.0, 780.0),
            rune::Env::new(true, 1.0),
        );
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }

        click(&mut runtime, "close-terminal-2");
        assert!(runtime.presented("terminal-close-dialog").is_some());
        assert!(matches!(
            runtime.state.closing,
            Some(CloseTarget::Terminal(2))
        ));
        assert_eq!(runtime.state.selected_session().unwrap().id, 1);
        assert_eq!(runtime.state.sessions.len(), 2);
        click(&mut runtime, "terminal-tab-2");
        assert_eq!(runtime.state.selected_session().unwrap().id, 1);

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
        let mut state = State::open();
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
            display: TerminalDisplay::new(80, 24),
            process: None,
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
                .map(|p| agent_workbench::project_context::detect_project_root(p).unwrap())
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

        let mut state = State::open();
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
            agent_workbench::project_context::detect_project_root(&proj_c_sub).expect("gamma root");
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
        let delta_root =
            agent_workbench::project_context::detect_project_root(&proj_d).expect("delta root");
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
        let mut state = State::open();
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
        state.pending_launches = HashMap::from([(8, 1), (9, 2)]);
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
            assert_eq!(state.pending_launches, HashMap::from([(9, 1)]));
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
        let cli = temp.join("agent-workbench-cli.exe");
        std::fs::write(&cli, b"exe").unwrap();

        // Missing CLI reports error without touching project files.
        let mut missing_state = State::open();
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
        let mut state = State::open();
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
}
