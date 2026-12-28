//! Android never owns a PTY. Only the desktop event loop can observe or mutate sessions.
use super::*;
pub use awok_remote::tailscale::Status as TailStatus;
use awok_remote::{Request, Server};
use serde_json::{Value, json};
use std::net::Ipv4Addr;
mod create;
mod network;
pub use network::{Address, Link};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct Remote {
    pub panel: bool,
    pub mode: Network,
    pub tail_status: Option<TailStatus>,
    pub(super) probe: Latest<TailStatus>,
    opening: Option<Ipv4Addr>,
    pub addresses: Vec<Address>,
    pub selected: usize,
    pub error: Option<String>,
    server: Option<Server>,
    pub phase: Phase,
    pub qr: Option<qrcodegen::QrCode>,
    selection: Option<Selection>,
    serial: u64,
    accepted: HashSet<String>,
    pending: Option<(Request, Draft)>,
    grant: Option<Arc<LaunchGrant>>,
    option_keys: std::hash::RandomState,
    awaiting_options: Option<Request>,
    creations: HashMap<String, create::Creation>,
}

// Only Remote owns a strong reference. Revoking a pairing or changing its
// permissions invalidates even a slow, still-pending launch on another thread.
#[derive(Default)]
pub(super) struct LaunchGrant {
    pub(super) full_access: bool,
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
pub enum Network {
    #[default]
    Tailscale,
    Lan,
}

#[derive(Default, PartialEq)]
pub enum Phase {
    #[default]
    Off,
    Scan(String),
    Verify(String),
    Online,
    Offline,
    Expired,
}

impl Remote {
    pub fn can_create(&self) -> bool {
        self.grant.is_some()
    }

    pub fn full_access(&self) -> bool {
        self.grant.as_ref().is_some_and(|g| g.full_access)
    }

    pub fn set_can_create(&mut self, allow: bool) {
        if self.can_create() != allow {
            self.grant = allow.then(Arc::default);
        }
    }

    pub fn set_full_access(&mut self, allow: bool) {
        if self.can_create() && self.full_access() != allow {
            self.grant = Some(Arc::new(LaunchGrant { full_access: allow }));
        }
    }

    pub fn open_panel(&mut self) {
        self.panel = true;
        self.choose(self.mode);
    }

    pub fn choose(&mut self, mode: Network) {
        if self.server.is_some() {
            return;
        }
        self.probe.cancel();
        self.opening = None;
        self.mode = mode;
        self.tail_status = None;
        self.error = None;
        self.selected = 0;
        self.addresses.clear();
        if mode == Network::Tailscale {
            self.probe
                .request((), |_| awok_remote::tailscale::inspect());
        } else {
            self.addresses = network::addresses()
                .into_iter()
                .filter(|a| a.link != Link::Tailscale)
                .collect();
        }
    }

    pub fn close_panel(&mut self) {
        self.panel = false;
        self.opening = None;
        self.probe.cancel();
    }

    // A stale scan, disconnected adapter, or account switch must never redirect
    // the user's consent to another IP or fall back to the local network.
    fn accept_probe(&mut self, status: TailStatus, adapters: Vec<Address>) -> bool {
        let expected = self.opening.take();
        if !self.panel || self.mode != Network::Tailscale || self.server.is_some() {
            return false;
        }
        self.addresses.clear();
        self.selected = 0;
        self.tail_status = Some(status);
        let TailStatus::Ready(ip) = status else {
            return false;
        };
        let Some(address) = adapters
            .into_iter()
            .find(|a| a.ip == ip && a.link == Link::Tailscale)
        else {
            self.tail_status = Some(TailStatus::Offline);
            return false;
        };
        self.addresses.push(address);
        if expected.is_some_and(|old| old != ip) {
            self.error = Some("Tailscale 地址已变化，请核对后重新开启。".into());
        }
        expected == Some(ip)
    }

    pub fn stop(&mut self) {
        let panel = self.panel;
        self.probe.cancel();
        *self = Self {
            mode: self.mode,
            probe: std::mem::take(&mut self.probe),
            ..Self::default()
        };
        if panel {
            self.open_panel();
        }
    }

    pub fn confirm(&mut self, digits: &str, allow: bool) {
        if !allow {
            self.set_can_create(false);
        }
        if let Some(server) = &self.server {
            server.confirm(digits, allow);
        }
    }

    fn refresh(&mut self) -> bool {
        let Some(server) = &self.server else {
            return false;
        };
        let phase = if server.connected() {
            Phase::Online
        } else if server.paired() {
            Phase::Offline
        } else if let Some(digits) = server.pending() {
            Phase::Verify(digits)
        } else if let Some(uri) = server.pair_uri() {
            Phase::Scan(uri)
        } else {
            Phase::Expired
        };
        if phase != self.phase {
            // confirm() consumes the one-shot sender before the network thread
            // publishes Online. A brief Expired between those events is normal.
            if matches!(phase, Phase::Scan(_) | Phase::Verify(_)) {
                self.set_can_create(false);
            }
            self.qr = match &phase {
                Phase::Scan(uri) => {
                    qrcodegen::QrCode::encode_text(uri, qrcodegen::QrCodeEcc::Medium).ok()
                }
                _ => None,
            };
            self.phase = phase;
            self.selection = None;
            return true;
        }
        false
    }
}

// Only a recently viewed screen authorizes an action. The desktop's selection is independent.
#[derive(PartialEq)]
struct Target {
    seat: desk::Seat,
    turn: Option<(String, String)>,
    manual_input: u64,
}

#[derive(PartialEq)]
struct Selection {
    target: Target,
    status: &'static str,
    can_follow_up: bool,
    // Bind an approval to the exact prompt, even when the session number stays the same.
    screen: Option<String>,
}

struct Draft {
    target: Target,
    follow_up: bool,
    echo_since: Option<Instant>,
    request_id: String,
    text: String,
    since: Instant,
}

type Outcome = Result<&'static str, &'static str>;

impl Session {
    fn accepts_native_input(&mut self, agent: Agent, screen: &str, draft: Option<&str>) -> bool {
        self.agent == Some((agent, Status::Working))
            && self.handover_composer(agent) == Some(Status::Working)
            && !self.display.showing_command_context()
            && self
                .display
                .live_input_row(agent == Agent::Codex)
                .is_some_and(|row| agent_status::native_composer_matches(agent, screen, row, draft))
    }
}

fn result(id: &str, outcome: Outcome) -> Value {
    json!({"type":"result", "requestId":id, "ok":outcome.is_ok(),
           "message":outcome.unwrap_or_else(|msg|msg)})
}

impl State {
    pub fn start_remote(&mut self) {
        let Some(address) = self.remote.addresses.get(self.remote.selected) else {
            return;
        };
        if self.remote.server.is_some() {
            return;
        }
        if self.remote.mode == Network::Tailscale {
            if self.remote.tail_status == Some(TailStatus::Ready(address.ip))
                && address.link == Link::Tailscale
            {
                self.remote.opening = Some(address.ip);
                self.remote.tail_status = None;
                self.remote.error = None;
                self.remote
                    .probe
                    .request((), |_| awok_remote::tailscale::inspect());
            }
            return;
        }
        if address.link != Link::Tailscale {
            self.bind_remote(Server::start(address.ip));
        }
    }

    fn bind_remote(&mut self, result: Result<Server, String>) {
        match result {
            Ok(server) => {
                if let Some(wake) = &self.waker {
                    server.set_waker(wake.clone());
                }
                self.remote.error = None;
                self.remote.server = Some(server);
                self.remote.refresh();
            }
            Err(error) => self.remote.error = Some(error),
        }
    }

    fn remote_target(&self, id: u64) -> Option<Target> {
        let mut seat = self.seat(id)?;
        seat.selected = false;
        let s = self.sessions.iter().find(|s| s.id == id)?;
        if s.detected != seat.agent || seat.agent.is_none() || s.process.is_none() {
            return None;
        }
        Some(Target {
            seat,
            turn: self.work.identity(id).cloned(),
            manual_input: s.manual_input,
        })
    }

    fn remote_status(&self, s: &Session) -> &'static str {
        let Some((agent, status)) = s.agent else {
            return "busy";
        };
        if self.quit_dialog
            || self.closing.is_some()
            || s.pty_pending
            || self.ime_owner == Some(s.id)
            || s.display.showing_command_context()
            || self
                .handovers
                .iter()
                .any(|j| j.source_session_id == s.id || j.target_session_id == Some(s.id))
        {
            return "busy";
        }
        match status {
            Status::Blocked if s.handover_observed == Some(Status::Blocked) => "blocked",
            Status::Working => "working",
            Status::Ready | Status::Done
                if s.handover_can_stage(agent)
                    && !self.desk.running(s.id)
                    && !self.desk.queues.get(&s.id).is_some_and(|q| q.uncertain) =>
            {
                "ready"
            }
            _ => "busy",
        }
    }

    fn remote_view(&mut self, id: u64) -> Option<(Selection, String)> {
        let target = self.remote_target(id)?;
        let s = self.sessions.iter().find(|s| s.id == id)?;
        let status = self.remote_status(s);
        let free =
            !self.desk.running(id) && !self.desk.queues.get(&id).is_some_and(|q| q.uncertain);
        let session = self.session_mut(id)?;
        let screen = session.display.live_screen();
        if agent_status::shell_is_at_prompt(&screen) {
            return None;
        }
        let view = Selection {
            can_follow_up: status == "working"
                && free
                && session.accepts_native_input(target.seat.agent?, &screen, None),
            target,
            status,
            // Progress text changes while an agent works. Interrupt follows its turn.
            screen: match status {
                "blocked" => Some(session.display.live_formatted_screen()),
                "ready" => Some(screen.clone()),
                _ => None,
            },
        };
        Some((view, screen))
    }

    fn remote_state(&mut self, selected: Option<u64>) -> Value {
        let (view, screen) = match selected.and_then(|id| self.remote_view(id)) {
            Some((view, screen)) => (Some(view), screen),
            None => (None, String::new()),
        };
        if self.remote.selection != view {
            self.remote.serial = self.remote.serial.wrapping_add(1);
            self.remote.selection = view;
        }
        let id = self.remote.selection.as_ref().map(|v| v.target.seat.id);
        let follow_up = self
            .remote
            .selection
            .as_ref()
            .is_some_and(|v| v.can_follow_up);
        let sessions = self.sessions.iter().filter_map(|s| {
            let (agent, _) = s.agent?;
            if s.process.is_none() || s.detected != Some(agent) {
                return None;
            }
            let project = self.catalog.projects.get(s.project)?;
            Some(json!({
                "id": s.id, "project": project.name(), "agent": agent.label(),
                "name": s.title().unwrap_or(agent.label()),
                "account": s.account().map(|a| a.label).unwrap_or_default(),
                "status": self.remote_status(s),
                "canFollowUp": id == Some(s.id) && follow_up,
                "revision": if id == Some(s.id) { self.remote.serial.to_string() } else { String::new() }
            }))
        }).collect::<Vec<_>>();
        json!({"type":"state","sessions":sessions,"id":id,"screen":screen.trim_end(),
               "canCreate": self.remote.can_create(), "fullAccess": self.remote.full_access()})
    }

    fn check_new_request(&self, request_id: &str) -> Result<(), &'static str> {
        if !(16..=64).contains(&request_id.len())
            || !request_id
                .bytes()
                .all(|c| c.is_ascii_hexdigit() || c == b'-')
        {
            return Err("无效请求编号");
        }
        if self.remote.accepted.contains(request_id) {
            return Err("请求已处理，请核对终端，勿重复发送");
        }
        // Fail closed instead of evicting IDs that could subsequently be replayed.
        if self.remote.accepted.len() >= 16384 {
            return Err("本次操作次数已达上限，请重新配对");
        }
        Ok(())
    }

    fn remote_action(
        &mut self,
        body: &Value,
        request_id: &str,
    ) -> Result<Option<Draft>, &'static str> {
        self.check_new_request(request_id)?;
        let id = body["id"].as_u64().ok_or("无效会话")?;
        let (view, screen) = self.remote_view(id).ok_or("会话已离线")?;
        if body["revision"]
            .as_str()
            .and_then(|r| r.parse::<u64>().ok())
            != Some(self.remote.serial)
            || self.remote.selection.as_ref() != Some(&view)
        {
            return Err("会话或画面已变化，请核对后再操作");
        }
        let agent = view.target.seat.agent.ok_or("无法确认 Agent")?;
        let s = self.session_mut(id).ok_or("找不到原会话")?;
        let draft = match body["type"].as_str() {
            Some("send") if view.status == "ready" => {
                Self::remote_draft(s, agent, view.target, &screen, body, request_id, false)?
            }
            Some("followup") if view.can_follow_up => {
                Self::remote_draft(s, agent, view.target, &screen, body, request_id, true)?
            }
            Some("key") => {
                let bytes: &[u8] = match (view.status, body["key"].as_str()) {
                    ("blocked", Some("up")) => b"\x1b[A",
                    ("blocked", Some("down")) => b"\x1b[B",
                    ("blocked", Some("enter")) => b"\r",
                    ("blocked", Some("esc")) => b"\x1b",
                    ("working", Some("interrupt"))
                        if s.handover_observed == Some(Status::Working) =>
                    {
                        let ctrl_c =
                            screen.lines().rev().take(12).any(|line| {
                                line.to_ascii_lowercase().contains("ctrl+c to interrupt")
                            });
                        if ctrl_c || agent == Agent::Kimi {
                            b"\x03"
                        } else {
                            b"\x1b"
                        }
                    }
                    _ => return Err("当前状态不允许此操作"),
                };
                s.process
                    .as_ref()
                    .ok_or("终端已退出")?
                    .write(bytes.to_vec())
                    .map_err(|_| "终端写入失败")?;
                None
            }
            _ => return Err("请等待会话空闲并确认输入框为空"),
        };
        s.manual_input = s.manual_input.wrapping_add(1);
        self.remote.selection = None;
        self.remote.accepted.insert(request_id.into());
        Ok(draft)
    }

    fn remote_draft(
        s: &mut Session,
        agent: Agent,
        mut target: Target,
        screen: &str,
        body: &Value,
        request_id: &str,
        follow_up: bool,
    ) -> Result<Option<Draft>, &'static str> {
        let raw = body["text"].as_str().ok_or("缺少任务内容")?;
        if !Self::valid_task(raw) || raw.contains(['\u{2028}', '\u{2029}']) {
            return Err("仅支持 4096 字节以内的单行任务，不能以 /、! 或 > 开头");
        }
        let text = raw.trim().to_owned();
        let bytes = text.as_bytes().to_vec();
        if follow_up {
            // remote_view just checked this exact working frame and its cursor.
            s.write_composer_bytes(agent, bytes)
        } else {
            if !agent_status::handover_composer_empty(agent, screen) {
                return Err("输入框已有草稿");
            }
            s.write_handover(agent, bytes)
        }
        .map_err(|_| "填入失败")?;
        s.handover_empty = false;
        target.manual_input = target.manual_input.wrapping_add(1);
        Ok(Some(Draft {
            target,
            follow_up,
            echo_since: None,
            text,
            request_id: request_id.into(),
            since: Instant::now(),
        }))
    }

    fn finish_remote_draft(&mut self, draft: &mut Draft) -> Option<Outcome> {
        let id = draft.target.seat.id;
        if self.remote_target(id).as_ref() != Some(&draft.target)
            || self.quit_dialog
            || self.closing.is_some()
            || self.ime_owner == Some(id)
            || self.desk.running(id)
            || self.desk.queues.get(&id).is_some_and(|q| q.uncertain)
            || self
                .handovers
                .iter()
                .any(|j| j.source_session_id == id || j.target_session_id == Some(id))
        {
            return Some(Err("会话已变化，未按回车，请检查终端草稿"));
        }
        let elapsed = draft.since.elapsed();
        if elapsed >= Duration::from_secs(3) {
            return Some(Err("未能核对完整回显，未按回车，请检查终端草稿"));
        }
        let s = self.session_mut(id)?;
        let agent = draft.target.seat.agent?;
        if s.handover_blocked(agent) || s.display.showing_command_context() {
            return Some(Err("终端状态已变化，未按回车"));
        }
        if draft.follow_up {
            if s.agent != Some((agent, Status::Working)) {
                return Some(Err("原任务状态已变化，未按回车，请检查终端草稿"));
            }
            let screen = s.display.live_screen();
            if !s.accepts_native_input(agent, &screen, Some(&draft.text)) {
                draft.echo_since = None;
                return None;
            }
            // A delayed PTY write can still be in the CLI's paste burst window.
            // Wait from the verified echo, not from the initial write.
            if draft.echo_since.get_or_insert_with(Instant::now).elapsed()
                < Duration::from_millis(140)
            {
                return None;
            }
            return Some(
                s.write_composer_bytes(agent, b"\r".to_vec())
                    .map(|()| "追问已提交到原终端，请查看 Agent 响应")
                    .map_err(|_| "回车失败，请检查终端草稿"),
            );
        }
        if elapsed < Duration::from_millis(140)
            || !s.handover_can_submit(agent)
            || !agent_status::exact_draft(agent, &s.display.live_screen(), &draft.text)
        {
            return None;
        }
        if s.write_handover(agent, b"\r".to_vec()).is_err() {
            return Some(Err("回车失败，请检查终端草稿"));
        }
        s.submitted_title = Some((agent, draft.text.clone()));
        Some(Ok("已向原终端发送回车，请查看执行进度"))
    }

    pub(super) fn poll_remote(&mut self, tx: &mut Tx) -> bool {
        if let Some(status) = self.remote.probe.take() {
            if !self.settings_open {
                self.remote.close_panel();
                return false;
            }
            if self.remote.accept_probe(status, network::addresses())
                && let TailStatus::Ready(ip) = status
            {
                self.bind_remote(Server::start_tailscale(ip));
            }
            return true;
        }
        if self.remote.server.is_none() {
            return false;
        }
        let changed = self.remote.refresh();
        if let Some(req) = self.remote.awaiting_options.take()
            && req.active()
            && self.remote.phase == Phase::Online
        {
            self.reply_launch_options(req);
            return changed;
        }
        if let Some((request, mut draft)) = self.remote.pending.take()
            && request.active()
            && self.remote.phase == Phase::Online
        {
            if let Some(outcome) = self.finish_remote_draft(&mut draft) {
                request.reply(result(&draft.request_id, outcome));
            } else {
                self.remote.pending = Some((request, draft));
                tx.wake_after(Duration::from_millis(60));
            }
            return changed;
        }
        // A reconnect may have queued a fresh snapshot while the old draft expired.
        let Some(req) = self.remote.server.as_ref().and_then(Server::try_recv) else {
            return changed;
        };
        if !req.active() || self.remote.phase != Phase::Online {
            return changed;
        }
        if req.body["type"] == "state" {
            let response = self.remote_state(req.body["id"].as_u64());
            req.reply(response);
        } else if req.body["type"] == "launchOptions" {
            if self.remote.can_create() {
                self.refresh_launcher_discovery();
            }
            self.reply_launch_options(req);
        } else if matches!(
            req.body["type"].as_str(),
            Some("createSession" | "createStatus")
        ) {
            let before = self.launching();
            let response = self.remote_creation(&req.body);
            req.reply(response);
            return changed || before != self.launching();
        } else {
            let id = req.body["requestId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            match self.remote_action(&req.body, &id) {
                Ok(Some(draft)) => {
                    self.remote.pending = Some((req, draft));
                    tx.wake_after(Duration::from_millis(150));
                }
                Ok(None) => req.reply(result(&id, Ok("按键已发送，请核对终端"))),
                Err(reason) => req.reply(result(&id, Err(reason))),
            }
        }
        changed
    }
}
