use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

use rune::{FileDialogOptions, Ime, Latest, TextEdit, Tx, Waker};

use crate::agent_icons::AgentIcons;
use crate::agent_status::{self, Agent, Status};
use crate::conpty::{TerminalEvent, TerminalSession};
use crate::launch::powershell;
use crate::projects::{Catalog, Conversation, Project, load_history};
use crate::terminal_view::{TerminalDisplay, terminal_key};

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
    Ready(Vec<Conversation>),
    Error(String),
}

pub struct Session {
    pub id: u64,
    pub project: usize,
    pub agent: Option<(Agent, Status)>,
    pub display: TerminalDisplay,
    pub process: Option<TerminalSession>,
    size: (u16, u16),
    detected: Option<Agent>,
    saw_work: bool,
    seen_shell_prompt: u64,
}

impl Session {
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
    process: io::Result<TerminalSession>,
}

#[derive(Clone, Copy)]
pub enum CloseTarget {
    Terminal(u64),
    Project(usize),
}

enum CatalogChange {
    Imported(Project, bool),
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
    pub catalog: Catalog,
    catalog_path: Option<PathBuf>,
    pub project_filter: TextEdit,
    pub sidebar_width: f32,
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
    history_request: Latest<io::Result<Vec<Conversation>>>,
    catalog_request: Latest<io::Result<CatalogChange>>,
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
            sidebar_width: 280.0,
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
            history_request: Latest::default(),
            catalog_request: Latest::default(),
            notice,
            waker: None,
        }
    }

    pub fn setup(&mut self, waker: Waker) {
        self.history_request.set_waker(waker.clone());
        self.catalog_request.set_waker(waker.clone());
        self.agent_icons = Some(AgentIcons::load(waker.clone()));
        self.waker = Some(waker);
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
            directory: self.project.map(|i| self.catalog.projects[i].path.clone()),
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, |state: &mut Self, result, _| match result {
            Ok(Some(path)) => state.import_folder(path, false),
            Ok(None) => {}
            Err(error) => state.notice = Some(format!("无法打开文件夹选择器：{error}")),
        });
    }

    pub fn new_project(&mut self) {
        let from_project = self.project.map(|i| self.catalog.projects[i].path.clone());
        let dir = self
            .selected_session()
            .and_then(|session| session.display.cwd().map(ToOwned::to_owned))
            .or(from_project)
            .map_or_else(std::env::current_dir, Ok);
        match dir {
            Ok(dir) => self.import_folder(dir, true),
            Err(error) => self.notice = Some(format!("无法获取当前目录：{error}")),
        }
    }

    fn import_folder(&mut self, path: PathBuf, start_terminal: bool) {
        self.change_catalog(move |catalog| {
            Catalog::import(&catalog, &path)
                .map(|project| CatalogChange::Imported(project, start_terminal))
                .map_err(|error| io::Error::other(format!("无法添加项目：{error}")))
        });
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
        self.project = Some(project);
        self.focus_on_launch = None;
        self.notice = None;
        self.closing = None;
        self.history = History::Empty;
        self.conversation = None;
        self.history_request.cancel();
        if self.section == Section::History {
            self.refresh_history();
        } else {
            self.focus_terminal(tx);
        }
    }

    pub fn set_section(&mut self, section: Section, tx: &mut Tx) {
        self.section = section;
        self.focus_on_launch = None;
        self.closing = None;
        if section == Section::History {
            self.refresh_history();
        } else {
            self.focus_terminal(tx);
        }
    }

    pub fn refresh_history(&mut self) {
        let Some(project) = self.project else { return };
        self.history = History::Loading;
        self.conversation = None;
        self.history_page = 0;
        self.message_page = 0;
        self.history_request
            .request(self.catalog.projects[project].path.clone(), |path| {
                load_history(&path)
            });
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
        self.start_terminal(project);
    }

    pub fn launching(&self) -> usize {
        self.pending_launches.len()
    }

    fn start_terminal(&mut self, project: usize) {
        let id = self.next_session;
        self.next_session += 1;
        let size = self.terminal_size.unwrap_or((100, 30));
        let cwd = self.catalog.projects[project].path.clone();
        let sender = self.launch_sender.clone();
        let wake = self.waker.clone();
        let worker = std::thread::Builder::new()
            .name("workbench-pty-launch".into())
            .spawn(move || {
                let process = powershell().and_then(|launch| {
                    TerminalSession::spawn(&launch.program, &launch.args, &cwd, size.0, size.1)
                });
                let result = LaunchResult { id, size, process };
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
        let LaunchResult { id, size, process } = result;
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
                self.sessions.insert(
                    index,
                    Session {
                        id,
                        project,
                        agent: None,
                        display: TerminalDisplay::new(size.0, size.1),
                        process: Some(process),
                        size,
                        detected: None,
                        saw_work: false,
                        seen_shell_prompt: 0,
                    },
                );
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

    pub fn ask_close(&mut self, id: u64, tx: &mut Tx) {
        if self
            .sessions
            .iter()
            .any(|session| session.id == id && session.process.is_some())
        {
            self.closing = Some(CloseTarget::Terminal(id));
        } else {
            self.close(id, tx);
        }
    }

    pub fn ask_close_project(&mut self, project: usize) {
        self.closing = Some(CloseTarget::Project(project));
    }

    pub fn confirm_close(&mut self, tx: &mut Tx) {
        match self.closing {
            Some(CloseTarget::Terminal(id)) => self.close(id, tx),
            Some(CloseTarget::Project(index)) if !self.catalog_busy => {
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
        self.closing = None;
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
        }
        if self.project == Some(project) && self.section == Section::Terminal {
            self.focus_terminal(tx);
        }
    }

    fn close_project(&mut self, removed: usize, tx: &mut Tx) {
        self.catalog.projects.remove(removed);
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
                self.history_request.cancel();
                self.history = History::Empty;
                self.conversation = None;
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

    pub fn input(&mut self, id: u64, bytes: Vec<u8>) {
        let Some(session) = self.session_mut(id) else {
            return;
        };
        let Some(process) = session.process.as_ref() else {
            return;
        };
        if let Err(error) = process.write(bytes) {
            self.notice = Some(format!("终端输入失败：{error}"));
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
                Ok(CatalogChange::Imported(project, start_terminal)) => {
                    let existing = self
                        .catalog
                        .projects
                        .iter()
                        .position(|existing| existing.path == project.path);
                    let index = if let Some(index) = existing {
                        self.catalog.projects[index] = project;
                        index
                    } else {
                        let index = self.catalog.projects.len();
                        self.catalog.projects.push(project);
                        index
                    };
                    self.project_filter = TextEdit::default();
                    if start_terminal {
                        self.section = Section::Terminal;
                        self.collapsed_projects.remove(&index);
                    }
                    self.select_project(index, tx);
                    if start_terminal {
                        self.start_terminal(index);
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
        if let Some(result) = self.history_request.take() {
            match result {
                Ok(conversations) if conversations.is_empty() => self.history = History::Empty,
                Ok(conversations) => {
                    self.history = History::Ready(conversations);
                    self.conversation = Some(0);
                }
                Err(error) => self.history = History::Error(error.to_string()),
            }
            changed |= self.section == Section::History;
        }

        let visible = (self.section == Section::Terminal)
            .then(|| self.selected_session().map(|session| session.id))
            .flatten();
        for session in &mut self.sessions {
            let Some(process) = &session.process else {
                continue;
            };
            let mut output = false;
            let mut processes_changed = false;
            let mut drained = false;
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
                        processes_changed = true;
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
            if output && visible == Some(session.id) {
                session.display.refresh();
                // Cursor and key modes can change independently of the cells.
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_a_project_keeps_other_project_indices_and_cancels_late_launches() {
        let mut state = State::open();
        state.catalog.projects = ["A", "B", "C"]
            .map(|name| Project {
                path: PathBuf::from(name),
                pinned: false,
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
}
