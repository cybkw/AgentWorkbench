//! Reopening a seat is explicit. Live process IDs and permission to send never survive a restart.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
mod queue;
mod risks;
mod store;
#[cfg(test)]
mod tests;
pub use queue::Queue;
#[cfg(test)]
pub use risks::Risk;

#[derive(Default, PartialEq, Clone, Copy)]
pub enum Page {
    #[default]
    Inbox,
    Tasks,
    Restore,
    Risks,
    Changes,
}

#[derive(Default)]
pub struct Desk {
    pub page: Page,
    pub saved: Vec<Seat>,
    pub launches: HashMap<u64, u64>,
    pub queues: BTreeMap<u64, Queue>,
    runs: BTreeMap<u64, queue::Run>,
    alerted: HashSet<u64>,
    pub target: Option<u64>,
    pub draft: TextEdit,
    pub editing: Option<usize>,
    pub message: Option<String>,
    pub risks: risks::Risks,
    store: Option<store::Store>,
    conversations: HashMap<u64, (Agent, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Seat {
    pub id: u64,
    pub root: PathBuf,
    pub cwd: PathBuf,
    pub title: String,
    pub agent: Option<Agent>,
    pub home: Option<PathBuf>,
    pub conversation: Option<String>,
    pub interrupted: bool,
    pub selected: bool,
}

impl Seat {
    pub fn can_resume(&self) -> bool {
        self.agent
            .zip(self.conversation.as_deref())
            .is_some_and(|(a, c)| ResumeSession::from_history(a.history_key(), c).is_some())
    }
}

impl State {
    pub fn seat(&self, id: u64) -> Option<Seat> {
        let s = self.sessions.iter().find(|s| s.id == id)?;
        let agent = s.agent.map(|a| a.0);
        let conversation = self
            .desk
            .conversations
            .get(&id)
            .filter(|(a, _)| Some(*a) == agent)
            .map(|(_, c)| c.clone());
        Some(Seat {
            id,
            root: self.catalog.projects.get(s.project)?.path.clone(),
            cwd: s.working_dir().to_owned(),
            title: s
                .title()
                .unwrap_or_else(|| agent.map_or("PowerShell", Agent::label))
                .to_owned(),
            home: if agent == Some(Agent::Codex) {
                s.codex_home
                    .clone()
                    .or_else(|| match s.process.as_ref()?.codex_home() {
                        crate::conpty::CodexHome::Custom(path) => Some(path.clone()),
                        _ => None,
                    })
            } else {
                None
            },
            agent,
            conversation,
            interrupted: matches!(s.agent, Some((_, Status::Working | Status::Blocked))),
            selected: self.selected_session().is_some_and(|s| s.id == id),
        })
    }

    pub fn show_desk(&mut self, page: Page) {
        self.open_work();
        self.desk.page = page;
        self.desk.message = None;
        if page == Page::Changes {
            if let Some(dir) = self
                .selected_session()
                .map(|s| s.working_dir().to_owned())
                .or_else(|| {
                    self.project
                        .and_then(|p| self.catalog.projects.get(p))
                        .map(|p| p.working_dir().to_owned())
                })
            {
                self.work.preview.list(dir);
            }
            return;
        }
        if page == Page::Tasks && self.desk.draft.text.is_empty() && self.desk.editing.is_none() {
            self.desk.target = self
                .selected_session()
                .filter(|s| s.agent.is_some())
                .map(|s| s.id)
                .or_else(|| self.desk.queues.keys().next().copied())
                .or_else(|| {
                    self.sessions
                        .iter()
                        .find(|s| s.agent.is_some())
                        .map(|s| s.id)
                });
        }
    }

    pub fn reopen(&mut self, id: u64, tx: &mut Tx) {
        let Some(seat) = self.desk.saved.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        if self.desk.launches.values().any(|old| *old == id) {
            return;
        }
        let Some(project) = self.catalog.projects.iter().position(|p| {
            same_path(&p.path, &seat.root) && p.contains_path(&seat.cwd) && seat.cwd.is_dir()
        }) else {
            self.desk.message = Some("项目或目录不可用，请检查项目列表和工作目录".into());
            return;
        };
        let target = if let Some(agent) = seat.agent {
            if let Some(mut session) = seat
                .conversation
                .as_deref()
                .and_then(|c| ResumeSession::from_history(agent.history_key(), c))
            {
                if !session.restore_profile(seat.home.as_deref()) {
                    self.desk.message = Some("原账号配置不可用，请从对话记录手动续接".into());
                    return;
                }
                LaunchTarget::Resume(session, seat.title.clone())
            } else {
                if seat.home.as_ref().is_some_and(|home| !home.is_dir()) {
                    self.desk.message = Some("原账号目录不可用".into());
                    return;
                }
                LaunchTarget::Agent {
                    agent,
                    codex_home: seat.home.clone(),
                }
            }
        } else {
            LaunchTarget::Shell
        };
        self.close_work(tx);
        self.set_section(Section::Terminal, tx);
        self.select_project(project, tx);
        self.collapsed_projects.remove(&project);
        if let Some(new) = self.start_terminal(project, seat.cwd, target, None) {
            self.desk.launches.insert(new, id);
        }
    }

    pub(super) fn restored_session(&mut self, old: u64, new: u64) {
        let Some(index) = self.desk.saved.iter().position(|s| s.id == old) else {
            return;
        };
        let seat = self.desk.saved.remove(index);
        if let Some(s) = self.session_mut(new) {
            s.auto_name = Some(seat.title)
        }
        if let (Some(a), Some(c)) = (seat.agent, seat.conversation) {
            self.desk.conversations.insert(new, (a, c));
        }
        if let Some(mut q) = self.desk.queues.remove(&old) {
            q.seat.id = new;
            self.desk.queues.insert(new, q);
            if self.desk.target == Some(old) {
                self.desk.target = Some(new)
            }
        }
    }
}
