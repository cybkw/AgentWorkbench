use super::*;
use awok::prompt_trail::{Event, Submission};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{SystemTime, UNIX_EPOCH};

struct TestDir(PathBuf);

impl TestDir {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "awok-{prefix}-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (State, impl Fn() -> Vec<u8>) {
    let mut state = State::for_test();
    let root = std::env::current_dir().unwrap();
    state.catalog.projects = vec![Project {
        path: root.clone(),
        working_dir: None,
        pinned: false,
    }];
    let id = state.add_session_for_test(0, root, None);
    state.select_project_session_for_test(0, id);
    let (p, read) = TerminalSession::from_test_events_with_input(mpsc::channel().1);
    state.sessions[0].process = Some(p);
    state.set_handover_agent_for_test(id, Agent::Codex, Status::Done);
    screen(&mut state, "Ask Codex to do anything");
    state.show_desk(Page::Tasks);
    for task in ["核对终端", "运行测试"] {
        state.desk.draft.text = task.into();
        state.add_task();
    }
    (state, read)
}
fn screen(state: &mut State, text: &str) {
    state.sessions[0]
        .display
        .process(format!("\x1b[2J\x1b[H› {text}\r\n? for shortcuts").as_bytes())
}
fn event(s: &mut State, turn: &str, reply: bool, text: &str) {
    let e = Event {
        terminal: [0; 16],
        agent: "codex".into(),
        reply,
        submission: Submission {
            conversation: "11111111-1111-1111-1111-111111111111".into(),
            turn: turn.into(),
            text: text.into(),
            truncated: false,
        },
    };
    s.work.hook(&s.sessions[0], &e);
    s.desk.hook(1, &e);
}
#[test]
fn queue_drag_edit_and_inbox_actions_work_in_narrow_window() {
    let (state, _) = fixture();
    let mut rt = rune::Runtime::new(
        state,
        crate::ui::view,
        (900., 560.),
        rune::Env::new(true, 1.),
    );
    for _ in 0..35 {
        rt.frame(1. / 60.);
    }
    let [x, y, w, h] = rt.presented("drag-1-0").unwrap().0;
    let (x, y) = (x + w / 2., y + h / 2.);
    rt.pointer_down(x, y);
    rt.pointer_move(x, y + 53.);
    rt.pointer_up(x, y + 53.);
    rt.frame(1. / 60.);
    assert_eq!(rt.state.desk.queues[&1].tasks, ["运行测试", "核对终端"]);
    let click = |rt: &mut rune::Runtime<State>, key: &str| {
        let [x, y, w, h] = rt.presented(key).expect(key).0;
        assert!(x >= 0. && x + w <= 900. && y >= 0. && y + h <= 560.);
        rt.pointer_down(x + w / 2., y + h / 2.);
        rt.pointer_up(x + w / 2., y + h / 2.);
        for _ in 0..5 {
            rt.frame(1. / 60.);
        }
    };
    click(&mut rt, "edit-task-0");
    assert_eq!(rt.state.desk.draft.text, "运行测试");
    click(&mut rt, "task-clear");
    click(&mut rt, "cancel-task-1");
    assert_eq!(rt.state.desk.count(), 1);
    rt.update(|s, _| event(s, "1", true, "交付"));
    click(&mut rt, "work-new");
    assert_eq!(rt.state.work.count(), 0);
    assert!(rt.find("work-archive").is_none());
    assert!(rt.find("work-file-ordinary").is_none());
    click(&mut rt, "work-old");
    assert!(rt.state.work.current().is_none());
    rt.update(|s, _| {
        s.desk.queues.get_mut(&1).unwrap().uncertain = true;
        s.exhausted_accounts
            .insert(s.sessions[0].quota_account().unwrap());
    });
    click(&mut rt, "work-new");
    assert_eq!(rt.state.attention_count(), 2);
    assert!(rt.presented("quota-alert-1").is_some());
    click(&mut rt, "queue-alert-1");
    click(&mut rt, "task-retry");
    assert_eq!(rt.state.attention_count(), 1);
    rt.update(|s, _| s.exhausted_accounts.clear());
    assert_eq!(rt.state.attention_count(), 0);
}
#[test]
fn real_shell_reopens_only_after_selection_with_a_fresh_id() {
    let root = TestDir::new("desk");
    let (mut s, _) = fixture();
    s.catalog.projects[0].path = root.path().to_path_buf();
    s.sessions[0].cwd = root.path().to_path_buf();
    s.sessions[0].agent = None;
    s.desk.saved.push(s.seat(1).unwrap());
    s.sessions.clear();
    s.desk.queues.clear();
    s.show_desk(Page::Restore);
    let mut tx = Tx::default();
    s.reopen(1, &mut tx);
    let result = s
        .launch_receiver
        .recv_timeout(Duration::from_secs(10))
        .unwrap();
    s.finish_launch(result, &mut tx);
    assert!(s.desk.saved.is_empty());
    assert_eq!(s.selected_session().unwrap().id, 2);
    assert!(s.sessions[0].process.as_ref().unwrap().is_running());
}
#[test]
fn different_receipt_never_consumes_a_task_or_retries() {
    let (mut s, read) = fixture();
    let mut tx = Tx::default();
    s.start_tasks(1, false);
    s.poll_tasks(&mut tx);
    assert_eq!(read(), "核对终端".as_bytes());
    screen(&mut s, "核对终端");
    std::thread::sleep(Duration::from_millis(160));
    s.poll_tasks(&mut tx);
    assert_eq!(read(), b"\r");
    event(&mut s, "a", false, "不同内容");
    assert_eq!(s.desk.count(), 2);
    assert!(s.desk.queues[&1].uncertain && !s.desk.running(1));
    s.start_tasks(1, false);
    assert!(!s.desk.running(1));
}
#[test]
fn encrypted_restart_restores_layout_review_and_queue_without_running_anything() {
    let store_dir = TestDir::new("desk");
    let other_dir = TestDir::new("desk");
    let (mut state, _) = fixture();
    let path = store_dir.path().join("projects.json");
    state.catalog_path = Some(path.clone());
    state.load_desk();
    state.sessions[0].review_from = Some(42);
    event(&mut state, "a", false, "问题");
    event(&mut state, "a", true, "[P1] check results");
    state.work.show(false);
    state.work.archive_current();
    state.sidebar_width = Some(307.);
    state.collapsed_projects.insert(0);
    state.work.focus = true;
    state.sessions[0].agent = Some((Agent::Codex, Status::Working));
    event(&mut state, "b", false, "提交");
    state.start_tasks(1, true);
    assert!(state.desk.automatic(1));
    state.checkpoint(0., &mut Tx::default());
    state.flush_desk();
    let mut restored = State::for_test();
    restored.catalog.projects = state.catalog.projects.clone();
    restored.catalog.projects.insert(
        0,
        Project {
            path: other_dir.path().to_path_buf(),
            working_dir: None,
            pinned: false,
        },
    );
    drop(state);
    let data = std::fs::read(path.with_file_name("workspace-v1.dat")).unwrap();
    assert!(!String::from_utf8_lossy(&data).contains("check results"));
    restored.catalog_path = Some(path);
    restored.load_desk();
    assert!(restored.desk.store.is_some(), "{:?}", restored.notice);
    assert!(restored.sessions.is_empty() && restored.pending_launches.is_empty());
    assert!(restored.work.items[0].archived && restored.work.focus);
    assert_eq!(restored.work.items[0].findings().len(), 1);
    assert_eq!(restored.project, Some(1));
    assert_eq!(restored.sidebar_width, Some(307.));
    assert!(restored.collapsed_projects.contains(&1));
    assert_eq!(restored.next_session, 2);
    assert!(restored.desk.saved[0].can_resume() && restored.desk.saved[0].interrupted);
    assert!(!restored.desk.running(1));
    assert_eq!(restored.desk.count(), 2);
    restored.restored_session(1, 2);
    assert!(restored.desk.queues.contains_key(&2));
}
#[test]
fn corrupt_snapshot_is_preserved() {
    let root = TestDir::new("desk");
    let mut s = State::for_test();
    let file = root.path().join("workspace-v1.dat");
    std::fs::write(&file, b"invalid").unwrap();
    s.catalog_path = Some(root.path().join("projects.json"));
    s.load_desk();
    assert!(s.desk.store.is_none() && s.notice.is_some());
    s.flush_desk();
    assert_eq!(std::fs::read(file).unwrap(), b"invalid");
}
#[test]
fn normal_completion_needs_no_inbox_action_before_the_next_task() {
    for next in ["继续", "继续下一步", "检查终端布局"] {
        let (mut s, read) = fixture();
        event(&mut s, "a", false, "前一项工作");
        event(&mut s, "a", true, "完成");
        assert_eq!(s.work.count(), 0);
        assert!(s.work.items.is_empty());
        s.desk.queues.get_mut(&1).unwrap().tasks[0] = next.into();
        s.start_tasks(1, false);
        s.poll_tasks(&mut Tx::default());
        assert_eq!(read(), next.as_bytes());
    }
}
#[test]
fn queue_requires_echo_and_matching_receipt() {
    let (mut s, read) = fixture();
    s.start_tasks(1, false);
    s.poll_tasks(&mut Tx::default());
    assert_eq!(read(), "核对终端".as_bytes());
    screen(&mut s, "核对终端");
    std::thread::sleep(Duration::from_millis(165));
    s.poll_tasks(&mut Tx::default());
    assert_eq!(read(), b"\r");
    assert!(s.desk.queues[&1].uncertain);
    event(&mut s, "first", false, "核对终端");
    assert!(!s.desk.running(1));
    assert_eq!(s.desk.count(), 1);
    assert!(!s.desk.queues[&1].uncertain);
}
#[test]
fn task_controls_reject_commands_changed_directory_busy_or_manual_input() {
    let (mut s, read) = fixture();
    for x in ["!cmd", "/clear", "a\rb", "a\x1b", "a\nb"] {
        s.desk.draft.text = x.into();
        s.add_task();
    }
    assert_eq!(s.desk.count(), 2);
    s.desk.cancel_edit();
    s.desk.change(1, 0, Some(1));
    s.desk.edit(1, 0);
    s.desk.draft.text = "再看".into();
    s.add_task();
    s.desk.change(1, 1, None);
    assert_eq!(s.desk.queues[&1].tasks, ["再看"]);
    let other = TestDir::new("desk");
    let cwd = s.sessions[0].cwd.clone();
    s.sessions[0].cwd = other.path().to_path_buf();
    s.start_tasks(1, false);
    assert!(!s.desk.running(1));
    s.sessions[0].cwd = cwd;
    s.sessions[0].agent = Some((Agent::Codex, Status::Blocked));
    s.start_tasks(1, false);
    assert!(!s.desk.running(1));
    s.sessions[0].agent = Some((Agent::Codex, Status::Done));
    s.start_tasks(1, false);
    s.poll_tasks(&mut Tx::default());
    assert_eq!(read(), "再看".as_bytes());
    s.input(1, b"x".to_vec());
    s.poll_tasks(&mut Tx::default());
    assert!(!s.desk.running(1) && s.desk.queues[&1].uncertain);
    s.desk.resolve(1, false);
    assert!(!s.desk.queues[&1].uncertain);
}
#[test]
fn typing_the_next_instruction_silently_stops_auto_before_any_write() {
    let (mut s, read) = fixture();
    s.sessions[0].agent = Some((Agent::Codex, Status::Working));
    event(&mut s, "a", false, "第一项");
    s.start_tasks(1, true);
    assert!(s.desk.automatic(1));
    s.input(1, "继续".as_bytes().to_vec());
    s.poll_tasks(&mut Tx::default());
    assert_eq!(read(), "继续".as_bytes());
    assert!(!s.desk.running(1));
    assert_eq!(s.attention_count(), 0);
    event(&mut s, "b", false, "继续");
    assert_eq!(s.desk.count(), 2);
}
#[test]
fn auto_only_advances_on_matching_reply_and_idle_composer() {
    for turn in ["", "other", "a"] {
        let (mut s, read) = fixture();
        s.sessions[0].agent = Some((Agent::Codex, Status::Working));
        event(&mut s, "a", false, "开始任务");
        s.start_tasks(1, true);
        assert!(s.desk.automatic(1));
        event(&mut s, turn, true, "完成任务");
        s.poll_tasks(&mut Tx::default());
        assert_eq!(s.desk.running(1), turn == "a");
        assert_eq!(s.attention_count(), usize::from(turn != "a"));
        if turn == "a" {
            s.sessions[0].agent = Some((Agent::Codex, Status::Done));
            s.poll_tasks(&mut Tx::default());
            assert_eq!(read(), "核对终端".as_bytes());
        }
    }
}
#[test]
fn concurrent_git_changes_distinguish_mentions_and_unknown_sources() {
    let root = TestDir::new("desk");
    assert!(
        std::process::Command::new("git")
            .current_dir(root.path())
            .args(["init", "-q"])
            .output()
            .unwrap()
            .status
            .success()
    );
    std::fs::write(root.path().join("existing.rs"), "before").unwrap();
    let (mut s, _) = fixture();
    s.catalog.projects[0].path = root.path().to_path_buf();
    s.sessions[0].cwd = root.path().to_path_buf();
    s.sessions[0].agent = Some((Agent::Codex, Status::Working));
    let id = s.add_session_for_test(0, root.path().to_path_buf(), None);
    s.sessions[1].process = Some(TerminalSession::from_test_events(mpsc::channel().1));
    s.set_handover_agent_for_test(id, Agent::Claude, Status::Working);
    for session in &mut s.sessions {
        session.display.process(b"\r\nedit existing.rs\r\n");
    }
    let poll = |s: &mut State| {
        s.desk
            .risks
            .poll(&mut s.sessions, &s.catalog, &mut Tx::default())
    };
    poll(&mut s);
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(25));
        poll(&mut s);
        if !s.desk.risks.files.is_empty() {
            break;
        }
    }
    assert!(s.desk.risks.files[0].shared);
    assert_eq!(s.desk.risks.files[0].ids, [1, 2]);
    let file = s.desk.risks.files[0].file.clone();
    let unmatched = HashMap::from([(1, "existing.rs".into()), (2, "existing.rs.bak".into())]);
    assert!(
        risks::assess(
            file.clone(),
            &[1, 2],
            &unmatched,
            SystemTime::now() + Duration::from_secs(1)
        )
        .is_none()
    );
    let unknown = risks::assess(file, &[1, 2], &unmatched, UNIX_EPOCH).unwrap();
    assert!(!unknown.shared);
    s.sessions[1].agent = Some((Agent::Claude, Status::Done));
    poll(&mut s);
    assert!(s.desk.risks.files.is_empty());
}

#[test]
fn checkpoint_stops_waking_while_idle_and_resumes_on_change() {
    fn empty_view(_: &State, _: &mut rune::Cx<State>) -> rune::El {
        rune::el()
    }

    let dir = TestDir::new("desk-idle");
    let (mut state, _) = fixture();
    let path = dir.path().join("projects.json");
    state.catalog_path = Some(path.clone());
    state.load_desk();

    let mut rt = rune::Runtime::new(state, empty_view, (100., 100.), rune::Env::new(true, 1.));
    rt.frame(0.);
    assert!(rt.wake_deadline().is_none());

    let wait_writer = |rt: &rune::Runtime<State>| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !rt.state.desk.store.as_ref().unwrap().writer_finished() {
            assert!(Instant::now() < deadline, "workspace-save timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    // Initial save spawns a writer and schedules a reap wakeup.
    rt.update(|s, tx| {
        assert!(!s.checkpoint(0., tx));
    });
    rt.frame(0.);
    assert!(rt.state.desk.store.as_ref().unwrap().has_writer());
    assert!(rt.wake_deadline().is_some());
    wait_writer(&rt);

    // Once reaped with unchanged state, checkpoint schedules no further wakeups.
    rt.frame(3.0);
    rt.update(|s, tx| {
        assert!(!s.checkpoint(3.0, tx));
    });
    rt.frame(0.);
    assert!(!rt.state.desk.store.as_ref().unwrap().has_writer());
    assert!(rt.wake_deadline().is_none());

    // A change arriving before `due` coalesces via `wake_at(due)` without spawning yet.
    rt.frame(1.0);
    rt.state.sidebar_width = Some(333.);
    rt.update(|s, tx| {
        assert!(!s.checkpoint(4.0, tx));
    });
    rt.frame(0.);
    assert!(!rt.state.desk.store.as_ref().unwrap().has_writer());
    let due = rt
        .wake_deadline()
        .expect("coalesced change should schedule wake_at(due)");
    assert!((due - 5.9).abs() < 0.05, "unexpected due wake: {due}");

    // Past `due`, the changed state triggers a second save, then returns to idle with no wakes.
    rt.frame(2.0);
    rt.update(|s, tx| {
        assert!(!s.checkpoint(6.0, tx));
    });
    rt.frame(0.);
    assert!(rt.state.desk.store.as_ref().unwrap().has_writer());
    assert!(rt.wake_deadline().is_some());
    wait_writer(&rt);

    rt.frame(3.0);
    rt.update(|s, tx| {
        assert!(!s.checkpoint(9.0, tx));
    });
    rt.frame(0.);
    assert!(!rt.state.desk.store.as_ref().unwrap().has_writer());
    assert!(rt.wake_deadline().is_none());

    drop(rt);
    let mut restored = State::for_test();
    restored.catalog_path = Some(path);
    restored.load_desk();
    assert_eq!(restored.sidebar_width, Some(333.));
}

#[test]
fn dropping_state_joins_background_save_before_releasing_lock() {
    let dir = TestDir::new("desk-drop");
    let path = dir.path().join("projects.json");
    {
        let (mut state, _) = fixture();
        state.catalog_path = Some(path.clone());
        state.load_desk();
        state.sidebar_width = Some(321.);
        state.checkpoint(0., &mut Tx::default());
        assert!(state.desk.store.as_ref().unwrap().has_writer());
    }
    {
        let mut restored = State::for_test();
        restored.catalog_path = Some(path.clone());
        restored.load_desk();
        assert!(restored.desk.store.is_some(), "{:?}", restored.notice);
        assert_eq!(restored.sidebar_width, Some(321.));
    }

    let lock_path = path.with_file_name("workspace-v1.lock");
    let completed = Arc::new(AtomicBool::new(false));
    let lock_held = Arc::new(AtomicBool::new(false));
    {
        let mut state = State::for_test();
        state.catalog_path = Some(path);
        state.load_desk();
        let done = Arc::clone(&completed);
        let held = Arc::clone(&lock_held);
        let probe_path = lock_path.clone();
        state
            .desk
            .store
            .as_mut()
            .unwrap()
            .set_writer_for_test(std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(60));
                let probe = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&probe_path)?;
                held.store(
                    matches!(probe.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
                    Ordering::Release,
                );
                done.store(true, Ordering::Release);
                Ok(())
            }));
    }
    assert!(completed.load(Ordering::Acquire));
    assert!(lock_held.load(Ordering::Acquire));
    let probe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    assert!(probe.try_lock().is_ok());
}
