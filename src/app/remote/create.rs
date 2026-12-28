//! A phone can choose an existing desktop project and launcher configuration only.
use super::*;
use std::hash::BuildHasher;

#[derive(serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Choice {
    #[serde(rename = "type")]
    kind: String,
    request_id: String,
    project_id: String,
    agent_id: String,
    account_id: String,
    full_access: bool,
}

pub(super) struct Creation {
    choice: Choice,
    id: u64,
    agent: Agent,
    started: Instant,
}

impl Remote {
    fn project_key(&self, project: &Project) -> String {
        // Bind the choice to the effective working directory as well as the root.
        // Sorting or removing another project must never redirect a launch.
        let key = self
            .option_keys
            .hash_one((&project.path, project.working_dir()));
        format!("{key:016x}")
    }

    fn account_key(&self, account: &AgentAccount) -> String {
        let key = self
            .option_keys
            .hash_one((&account.id, &account.config_dir));
        format!("{key:016x}")
    }
}

impl LauncherDiscovery {
    fn accounts_for(&self, agent: Agent) -> &[AgentAccount] {
        self.accounts
            .iter()
            .find(|(a, _)| *a == agent)
            .map_or(&[], |(_, accounts)| accounts.as_slice())
    }
}

fn project_hint(project: &Project, parents: &[&Path]) -> String {
    let mut hints = Vec::new();
    if parents.len() > 1
        && let Some(parent) = project.path.parent()
    {
        // Disclose only enough of the parent path to distinguish identical names.
        let unique = parent
            .ancestors()
            .skip(1)
            .filter_map(|base| parent.strip_prefix(base).ok())
            .find(|suffix| {
                parents
                    .iter()
                    .filter(|p| p.ends_with(suffix))
                    .nth(1)
                    .is_none()
            })
            .unwrap_or(parent);
        hints.push(unique.display().to_string());
    }
    if let Ok(subdir) = project.working_dir().strip_prefix(&project.path)
        && !subdir.as_os_str().is_empty()
    {
        hints.push(format!("./{}", subdir.display()));
    }
    hints.join(" · ")
}

impl State {
    pub(super) fn remote_creation(&mut self, body: &Value) -> Value {
        let request = body["requestId"].as_str().unwrap_or_default();
        if body["type"] == "createSession" {
            let choice = serde_json::from_value(body.clone()).map_err(|_| "无效的会话选项");
            if let Err(message) = choice.and_then(|choice| self.start_mobile_session(choice)) {
                return json!({"type":"createStatus","requestId":request,"ok":false,
                              "status":"failed","message":message});
            }
        }
        let Some(job) = self.remote.creations.get(request) else {
            return json!({"type":"createStatus","requestId":request,"ok":false,
                          "message":"未查到创建记录，请核对电脑上的会话"});
        };
        let (status, message) = self.mobile_session_status(job);
        json!({"type":"createStatus","requestId":request,"ok":true,"id":job.id,
               "status":status,"message":message})
    }

    fn start_mobile_session(&mut self, choice: Choice) -> Result<(), &'static str> {
        if let Some(previous) = self.remote.creations.get(&choice.request_id) {
            return if previous.choice == choice {
                Ok(())
            } else {
                Err("同一请求编号不能更改会话选项")
            };
        }
        self.check_new_request(&choice.request_id)?;
        let Some(grant) = self
            .remote
            .grant
            .as_ref()
            .filter(|g| g.full_access == choice.full_access)
        else {
            return Err("电脑授权已变化，请刷新后重选");
        };
        if self.catalog_busy || self.closing.is_some() || self.quit_dialog {
            return Err("电脑正在更改项目或关闭会话，请稍后重试");
        }
        let (project, entry) = self
            .catalog
            .projects
            .iter()
            .enumerate()
            .find(|(_, p)| self.remote.project_key(p) == choice.project_id)
            .ok_or("项目或工作目录已变化，请刷新后重选")?;
        let (_, discovery) = self.launcher_discovery.as_ref().ok_or("请先获取启动选项")?;
        let agent = discovery
            .agents
            .iter()
            .copied()
            .find(|agent| agent.history_key() == choice.agent_id)
            .ok_or("Agent 不可用，请刷新后重选")?;
        let accounts = discovery.accounts_for(agent);
        let codex_home = if accounts.is_empty() && choice.account_id.is_empty() {
            None
        } else {
            accounts
                .iter()
                .find(|a| self.remote.account_key(a) == choice.account_id)
                .ok_or("账号已变化，请刷新后重选")?
                .config_dir
                .clone()
        };
        let target = LaunchTarget::Mobile {
            agent,
            codex_home,
            root: entry.path.clone(),
            grant: Arc::downgrade(grant),
        };
        let id = self
            .start_terminal(project, entry.working_dir().to_owned(), target, None)
            .ok_or("电脑无法启动会话")?;
        self.remote.accepted.insert(choice.request_id.clone());
        self.remote.creations.insert(
            choice.request_id.clone(),
            Creation {
                choice,
                id,
                agent,
                started: Instant::now(),
            },
        );
        Ok(())
    }

    fn mobile_session_status(&self, job: &Creation) -> (&'static str, &'static str) {
        let waiting = if job.started.elapsed() < TARGET_READY_TIMEOUT {
            ("starting", "正在启动 Agent")
        } else {
            ("attention", "Agent 尚未就绪，请检查登录或信任提示")
        };
        if self.pending_launches.contains_key(&job.id) {
            return waiting;
        }
        let Some(session) = self.sessions.iter().find(|s| s.id == job.id) else {
            return (
                "failed",
                "启动失败或会话已关闭，请在电脑检查项目、账号和 Agent",
            );
        };
        if session.process.is_none() || session.exited {
            return ("failed", "新终端已退出");
        }
        if session.detected == Some(job.agent)
            && let Some((agent, status)) = session.agent
            && agent == job.agent
        {
            return match status {
                Status::Blocked => ("attention", "Agent 正在等待确认，请打开会话核对"),
                _ if matches!(self.remote_status(session), "ready" | "working") => {
                    ("ready", "会话已创建")
                }
                _ => waiting,
            };
        }
        if session.detected.is_none() && session.display.prompt_epoch() > 0 {
            return ("failed", "Agent 未启动或已退出，请在电脑检查终端");
        }
        waiting
    }

    pub(super) fn reply_launch_options(&mut self, req: Request) {
        // Reuse the desktop launcher's background PATH/profile scan.
        if self.remote.can_create() && self.launcher_discovery_request.is_pending() {
            self.remote.awaiting_options = Some(req);
        } else {
            req.reply(self.remote_launch_options());
        }
    }

    pub(super) fn remote_launch_options(&self) -> Value {
        let error = |message: &str| json!({"type":"launchOptions","ok":false,"message":message});
        if !self.remote.can_create() {
            return error("请在电脑的手机连接面板允许新建会话");
        }
        let Some((_, discovery)) = &self.launcher_discovery else {
            return error("电脑正在检测 Agent，请稍后刷新");
        };
        let mut parents = HashMap::<String, Vec<&Path>>::new();
        for p in &self.catalog.projects {
            parents
                .entry(p.name().to_lowercase())
                .or_default()
                .push(p.path.parent().unwrap_or(&p.path));
        }
        let projects = self.sidebar_ordered_projects().into_iter().map(|(_, p)| {
            let name = p.name();
            let hint = project_hint(p, &parents[&name.to_lowercase()]);
            json!({"id": self.remote.project_key(p), "name": name, "hint": hint, "pinned": p.pinned})
        }).collect::<Vec<_>>();
        let agents = discovery
            .agents
            .iter()
            .map(|&agent| {
                let accounts = discovery
                    .accounts_for(agent)
                    .iter()
                    .map(|a| json!({"id": self.remote.account_key(a), "label": a.label}))
                    .collect::<Vec<_>>();
                json!({"id": agent.history_key(), "label": agent.label(), "accounts": accounts})
            })
            .collect::<Vec<_>>();
        json!({"type":"launchOptions","ok":true,"fullAccess":self.remote.full_access(),
               "projects":projects,"agents":agents})
    }
}
