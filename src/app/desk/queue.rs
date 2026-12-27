use super::*;
use awok::prompt_trail::Event;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Queue {
    pub seat: Seat,
    pub tasks: Vec<String>,
    pub uncertain: bool,
    #[serde(default)]
    pub problem: Option<String>,
}
type Identity = (String, String);

enum Step {
    Waiting(Identity),
    Ready(Identity, Instant),
    Echo(Instant),
    Receipt(Instant),
}
pub(super) struct Run {
    input: u64,
    step: Step,
    automatic: bool,
}

impl Desk {
    pub fn queue_issues(&self) -> impl Iterator<Item = (u64, &str)> {
        self.queues.iter().filter_map(|(&id, q)| {
            if self.running(id) {
                return None;
            }
            let reason = if q.uncertain {
                "提交状态不明，请核对终端"
            } else {
                q.problem.as_deref()?
            };
            Some((id, reason))
        })
    }
    pub fn stop_manually(&mut self, id: u64) {
        self.runs.remove(&id);
        self.message = Some(format!("#{id} · 已暂停"));
    }
    pub fn running(&self, id: u64) -> bool {
        self.runs.contains_key(&id)
    }
    pub fn automatic(&self, id: u64) -> bool {
        self.runs.get(&id).is_some_and(|r| r.automatic)
    }
    pub fn count(&self) -> usize {
        self.queues.values().map(|q| q.tasks.len()).sum()
    }
    pub fn pause(&mut self, id: u64, reason: &str) {
        if self.runs.remove(&id).is_some()
            && let Some(q) = self.queues.get_mut(&id)
        {
            q.problem = Some(reason.into());
        }
        self.message = Some(format!("#{id} · {reason}"));
    }
    pub(in crate::app) fn forget_session(&mut self, id: u64) {
        self.conversations.remove(&id);
        if self.running(id) {
            self.pause(id, "会话已退出，队列已暂停")
        }
    }
    pub fn select(&mut self, id: u64) {
        if self.target != Some(id) && (!self.draft.text.is_empty() || self.editing.is_some()) {
            self.message = Some("请先保存或取消当前编辑".into());
            return;
        }
        self.target = Some(id);
        self.message = None;
    }
    pub fn cancel_edit(&mut self) {
        self.editing = None;
        self.draft = TextEdit::default();
        self.message = None;
    }
    pub fn edit(&mut self, id: u64, index: usize) {
        if self.running(id) || !self.draft.text.is_empty() {
            return;
        }
        if let Some(q) = self.queues.get(&id)
            && !q.uncertain
            && let Some(text) = q.tasks.get(index)
        {
            self.editing = Some(index);
            self.draft.text = text.clone();
        }
    }
    pub fn change(&mut self, id: u64, index: usize, to: Option<usize>) {
        if self.running(id) || self.editing.is_some() {
            return;
        }
        let Some(q) = self.queues.get_mut(&id) else {
            return;
        };
        if index >= q.tasks.len() || q.uncertain {
            return;
        }
        let task = q.tasks.remove(index);
        if let Some(to) = to {
            q.tasks.insert(to.min(q.tasks.len()), task)
        }
        if q.tasks.is_empty() {
            self.queues.remove(&id);
        }
    }
    pub fn resolve(&mut self, id: u64, done: bool) {
        if !self.running(id)
            && let Some(q) = self.queues.get_mut(&id)
            && q.uncertain
        {
            q.uncertain = false;
            q.problem = None;
            if done {
                self.change(id, 0, None)
            }
            self.message = None;
        }
    }
    pub(in crate::app) fn hook(&mut self, id: u64, event: &Event) {
        let sub = &event.submission;
        let identity = (sub.conversation.clone(), sub.turn.clone());
        let agent = Agent::ALL
            .into_iter()
            .find(|a| a.history_key() == event.agent);
        if (!event.reply || !self.conversations.contains_key(&id))
            && let Some(agent) = agent
        {
            self.conversations
                .insert(id, (agent, sub.conversation.clone()));
        }
        let Some(q) = self.queues.get_mut(&id) else {
            return;
        };
        if q.seat.conversation.is_none()
            && !event.reply
            && agent == q.seat.agent
            && !sub.conversation.is_empty()
        {
            q.seat.conversation = Some(sub.conversation.clone());
        }
        if !event.reply
            && !q.uncertain
            && q.seat.agent == agent
            && q.seat.conversation.as_ref() == Some(&sub.conversation)
        {
            q.problem = None;
            if self.runs.contains_key(&id) {
                self.stop_manually(id);
                return;
            }
        }
        let Some(run) = self.runs.get_mut(&id) else {
            return;
        };
        if agent.is_none()
            || q.seat.agent != agent
            || q.seat
                .conversation
                .as_ref()
                .is_some_and(|c| c != &sub.conversation)
        {
            self.pause(id, "会话已变更，自动推进已暂停");
            return;
        }
        match &run.step {
            Step::Receipt(_)
                if !event.reply && !sub.truncated && q.tasks.first() == Some(&sub.text) =>
            {
                q.tasks.remove(0);
                q.uncertain = false;
                if q.tasks.is_empty() {
                    self.queues.remove(&id);
                    self.runs.remove(&id);
                } else if run.automatic && !sub.turn.is_empty() && !sub.conversation.is_empty() {
                    run.step = Step::Waiting(identity);
                } else {
                    self.runs.remove(&id);
                }
            }
            Step::Waiting(expected)
                if event.reply && expected == &identity && !sub.text.trim().is_empty() =>
            {
                run.step = Step::Ready(identity, Instant::now());
            }
            Step::Ready(expected, _) if event.reply && expected == &identity => {}
            _ => self.pause(id, "未匹配到预期任务或回复，已暂停"),
        }
    }
}

impl State {
    pub(in crate::app) fn valid_task(raw: &str) -> bool {
        !raw.trim().is_empty()
            && raw.len() <= 4096
            && !raw.chars().any(char::is_control)
            && !raw.trim().starts_with(['/', '!', '>'])
    }

    pub fn add_task(&mut self) {
        let Some(id) = self.desk.target else { return };
        let raw = &self.desk.draft.text;
        if !Self::valid_task(raw) {
            self.desk.message =
                Some("请输入单行任务，最多 4096 字节，不能以 /、! 或 > 开头".into());
            return;
        }
        let text = raw.trim().to_string();
        let seat = self.seat(id);
        if let std::collections::btree_map::Entry::Vacant(entry) = self.desk.queues.entry(id) {
            let Some(seat) = seat.filter(|s| s.agent.is_some()) else {
                return;
            };
            entry.insert(Queue {
                seat,
                tasks: vec![],
                uncertain: false,
                problem: None,
            });
        }
        let q = self.desk.queues.get_mut(&id).unwrap();
        if let Some(i) = self.desk.editing {
            if let Some(t) = q.tasks.get_mut(i) {
                *t = text
            } else {
                return;
            }
        } else if q.tasks.len() < 100 {
            q.tasks.push(text)
        } else {
            self.desk.message = Some("一个会话最多排队 100 项".into());
            return;
        }
        self.desk.cancel_edit();
    }

    fn queue_matches(&self, id: u64) -> bool {
        let Some(q) = self.desk.queues.get(&id) else {
            return false;
        };
        let Some(s) = self.seat(id) else { return false };
        s.agent.is_some()
            && s.agent == q.seat.agent
            && same_path(&s.root, &q.seat.root)
            && same_path(&s.cwd, &q.seat.cwd)
            && same_codex_home(s.home.as_deref(), q.seat.home.as_deref())
            && q.seat
                .conversation
                .as_ref()
                .is_none_or(|c| s.conversation.as_ref() == Some(c))
            && !self
                .handovers
                .iter()
                .any(|j| j.source_session_id == id || j.target_session_id == Some(id))
            && self.sessions.iter().any(|s| {
                s.id == id && s.process.is_some() && !matches!(s.agent, Some((_, Status::Blocked)))
            })
    }
    pub fn start_tasks(&mut self, id: u64, automatic: bool) {
        if self.desk.running(id) || self.desk.editing.is_some() {
            return;
        }
        if !self.queue_matches(id) || self.desk.queues[&id].uncertain {
            self.desk.pause(id, "请核对原会话、账号、目录和待确认状态");
            return;
        }
        let s = self.sessions.iter().find(|s| s.id == id).unwrap();
        let input = s.manual_input;
        let step = if automatic {
            let Some(turn) = self
                .work
                .active_turn(id)
                .filter(|_| matches!(s.agent, Some((_, Status::Working))))
            else {
                self.desk
                    .pause(id, "请在有完整 Hook 轮次的任务执行期间开启自动推进");
                return;
            };
            Step::Waiting(turn.clone())
        } else {
            if !s.handover_can_stage(s.agent.unwrap().0) {
                self.desk.pause(id, "请等待会话空闲并检查输入框");
                return;
            }
            Step::Ready(
                self.work.identity(id).cloned().unwrap_or_default(),
                Instant::now(),
            )
        };
        if let Some((_, c)) = self.desk.conversations.get(&id) {
            self.desk.queues.get_mut(&id).unwrap().seat.conversation = Some(c.clone());
        }
        self.desk.message = None;
        self.desk.queues.get_mut(&id).unwrap().problem = None;
        self.desk.runs.insert(
            id,
            Run {
                input,
                step,
                automatic,
            },
        );
    }

    pub(in crate::app) fn poll_tasks(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        let now = Instant::now();
        for id in self.desk.runs.keys().copied().collect::<Vec<_>>() {
            // Taking over an idle queue is normal. Preserve unresolved sends for manual checks.
            if !self.desk.queues[&id].uncertain
                && self
                    .sessions
                    .iter()
                    .any(|s| s.id == id && s.manual_input != self.desk.runs[&id].input)
            {
                self.desk.stop_manually(id);
                changed = true;
                continue;
            }
            let result = self.advance_task(id, now, tx);
            match result {
                Ok(progress) => changed |= progress,
                Err(e) => {
                    self.desk.pause(id, e);
                    self.notice = Some(format!("队列 #{id} 已暂停 · {e}"));
                    changed = true;
                }
            }
        }
        let issues: HashSet<_> = self.desk.queue_issues().map(|(id, _)| id).collect();
        if issues != self.desk.alerted {
            self.work.queue_alerts(&issues, &self.desk.alerted);
            self.desk.alerted = issues;
            tx.wake_after(Duration::from_millis(1));
            changed = true;
        }
        changed
    }
    fn advance_task(&mut self, id: u64, now: Instant, tx: &mut Tx) -> Result<bool, &'static str> {
        if !self.queue_matches(id) || self.quit_dialog || self.closing.is_some() {
            return Err("会话已变化、等待确认或即将关闭");
        }
        let s = self.sessions.iter_mut().find(|s| s.id == id).unwrap();
        let agent = s.agent.unwrap().0;
        let run = self.desk.runs.get_mut(&id).unwrap();
        let q = self.desk.queues.get_mut(&id).unwrap();
        if s.manual_input != run.input || s.handover_blocked(agent) {
            return Err("检测到人工输入或审批");
        }
        let text = q.tasks.first().ok_or("队列为空")?;
        match &run.step {
            Step::Waiting(expected) => {
                if self.work.active_turn(id) != Some(expected) {
                    return Err("本轮缺少可靠的最终回复");
                }
                return Ok(false);
            }
            Step::Ready(expected, since) => {
                if run.automatic && self.work.identity(id) != Some(expected) {
                    return Err("对话轮次变化");
                }
                if !s.handover_can_stage(agent) {
                    if run.automatic && now.duration_since(*since) < Duration::from_secs(5) {
                        tx.wake_after(Duration::from_millis(120));
                        return Ok(false);
                    }
                    return Err("输入框忙或已有草稿");
                }
                if !agent_status::handover_composer_empty(agent, &s.display.live_screen()) {
                    return Err("输入框不是空白状态");
                }
                s.write_handover(agent, text.as_bytes().to_vec())
                    .map_err(|_| "填入任务失败")?;
                s.handover_empty = false;
                q.uncertain = true;
                run.step = Step::Echo(now);
            }
            Step::Echo(since) => {
                let elapsed = now.duration_since(*since);
                if elapsed >= Duration::from_secs(3) {
                    return Err("无法核对完整回显，请检查终端草稿");
                }
                if elapsed < Duration::from_millis(140)
                    || !s.handover_can_submit(agent)
                    || !agent_status::exact_draft(agent, &s.display.live_screen(), text)
                {
                    tx.wake_after(Duration::from_millis(80));
                    return Ok(false);
                }
                s.write_handover(agent, b"\r".to_vec())
                    .map_err(|_| "回车失败，请核对终端")?;
                run.step = Step::Receipt(now);
            }
            Step::Receipt(since) => {
                if now.duration_since(*since) > Duration::from_secs(6) {
                    return Err("未收到采集回执，请检查任务是否提交");
                }
                tx.wake_after(Duration::from_millis(350));
                return Ok(false);
            }
        }
        tx.wake_after(Duration::from_millis(160));
        Ok(true)
    }
}
