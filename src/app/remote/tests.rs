use super::*;

const RID: &str = "00000000-0000-4000-8000-000000000001";

#[test]
fn launch_options_include_inactive_projects_and_only_advertised_accounts() {
    let mut s = State::for_test();
    s.catalog.projects = [("east", false), ("west", true)]
        .map(|(group, pinned)| Project {
            path: PathBuf::from(r"C:\private").join(group).join("demo"),
            working_dir: None,
            pinned,
        })
        .into();
    s.launcher_discovery = Some((
        Instant::now(),
        LauncherDiscovery {
            agents: vec![Agent::Codex, Agent::Claude],
            accounts: vec![(
                Agent::Codex,
                vec![AgentAccount {
                    id: "account-c".into(),
                    label: "账号 C".into(),
                    path_hint: "secret".into(),
                    tag: None,
                    badge: None,
                    config_dir: Some(PathBuf::from(r"C:\secret\.codex-account-c")),
                }],
            )],
            ..Default::default()
        },
    ));
    assert_eq!(s.remote_launch_options()["ok"], false);
    s.remote.set_can_create(true);
    let options = s.remote_launch_options();
    assert_eq!(options["ok"], true);
    let projects = &options["projects"];
    assert_eq!(projects[0]["name"], "demo");
    assert_eq!(projects[0]["pinned"], true);
    assert_ne!(projects[0]["hint"], projects[1]["hint"]);
    assert_ne!(projects[0]["id"], projects[1]["id"]);
    assert_eq!(options["agents"][0]["accounts"][0]["label"], "账号 C");
    assert_eq!(options["agents"][1]["accounts"], json!([]));
    assert!(!options.to_string().contains("secret"));
    assert!(!options.to_string().contains("private"));
    s.catalog.projects[1].pinned = false;
    assert_eq!(
        s.remote_launch_options()["projects"][1]["id"],
        projects[0]["id"]
    );
    for p in &mut s.catalog.projects {
        p.path = p.path.parent().unwrap().join("code").join("demo");
    }
    let nested = s.remote_launch_options();
    assert_ne!(nested["projects"][0]["hint"], nested["projects"][1]["hint"]);
    assert!(!nested.to_string().contains("private"));
}

fn new_session_fixture(full_access: bool) -> (State, Value) {
    let mut s = State::for_test();
    // Invalid Windows path keeps the real worker from ever invoking a real CLI.
    let path = PathBuf::from(r"C:\<unavailable>\project");
    s.catalog.projects.push(Project {
        path,
        working_dir: None,
        pinned: true,
    });
    s.launcher_discovery = Some((
        Instant::now(),
        LauncherDiscovery {
            agents: vec![Agent::Codex],
            ..Default::default()
        },
    ));
    s.remote.set_can_create(true);
    s.remote.set_full_access(full_access);
    let options = s.remote_launch_options();
    let body = json!({"type":"createSession", "requestId":RID, "projectId":options["projects"][0]["id"],
                      "agentId":"codex","accountId":"","fullAccess":full_access});
    (s, body)
}

#[test]
fn creation_is_bound_to_the_pc_choices_and_one_session_across_reconnects() {
    let (mut s, body) = new_session_fixture(false);
    let path = s.catalog.projects[0].path.clone();
    for (field, value) in [
        ("projectId", json!("0")),
        ("agentId", json!("shell")),
        ("accountId", json!("other")),
        ("fullAccess", json!(true)),
        ("cwd", json!(r"C:\other")),
        ("command", json!("exit")),
        ("requestId", json!("short")),
    ] {
        let mut invalid = body.clone();
        invalid[field] = value;
        assert_eq!(s.remote_creation(&invalid)["ok"], false, "{field}");
    }
    s.catalog.projects[0].working_dir = Some(path.join("sub"));
    assert_eq!(s.remote_creation(&body)["ok"], false);
    s.catalog.projects[0].working_dir = None;
    s.remote.set_can_create(false);
    assert_eq!(s.remote_creation(&body)["ok"], false);
    assert_eq!(s.launching(), 0);
    s.remote.set_can_create(true);
    s.focus_on_launch = Some(999);
    let result = s.remote_creation(&body);
    assert_eq!(result["status"], "starting");
    let id = result["id"].as_u64().unwrap();
    assert_eq!(s.focus_on_launch, Some(999));
    let check = json!({"type":"createStatus","requestId":RID});
    assert_eq!(s.remote_creation(&check), result);
    assert_eq!(s.remote_creation(&body), result);
    let mut conflict = body.clone();
    conflict["fullAccess"] = json!(true);
    assert_eq!(s.remote_creation(&conflict)["ok"], false);
    assert_eq!(s.launching(), 1);
    let failed = s
        .launch_receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert_eq!(failed.id, id);
    assert!(failed.process.is_err());
    s.finish_launch(failed, &mut Tx::default());
    assert_eq!(s.remote_creation(&check)["status"], "failed");
    assert_eq!(s.remote_creation(&body)["status"], "failed");
    assert_eq!(s.launching(), 0);
}

#[test]
fn revoked_mobile_launch_cannot_complete_under_a_later_grant() {
    let (mut s, body) = new_session_fixture(true);
    let path = s.catalog.projects[0].path.clone();
    let id = s.remote_creation(&body)["id"].as_u64().unwrap();
    s.remote.set_full_access(false);
    s.remote.set_full_access(true);
    s.finish_launch(
        LaunchResult {
            id,
            size: (80, 24),
            cwd: path,
            process: Ok(TerminalSession::from_test_events(mpsc::channel().1)),
        },
        &mut Tx::default(),
    );
    assert!(s.sessions.is_empty());
    assert_eq!(s.remote_creation(&body)["status"], "failed");
    assert_eq!(s.launching(), 0);
}

#[test]
fn new_session_waits_for_an_input_or_approval_and_preserves_local_selection() {
    let (mut s, body) = new_session_fixture(false);
    let path = s.catalog.projects[0].path.clone();
    let old = s.add_session_for_test(0, path.clone(), None);
    s.select_project_session_for_test(0, old);
    let id = s.remote_creation(&body)["id"].as_u64().unwrap();
    let check = json!({"type":"createStatus","requestId":RID});
    s.finish_launch(
        LaunchResult {
            id,
            size: (80, 24),
            cwd: path,
            process: Ok(TerminalSession::from_test_events(mpsc::channel().1)),
        },
        &mut Tx::default(),
    );
    assert_eq!(s.remote_creation(&check)["status"], "starting");
    let created = s.session_mut(id).unwrap();
    created.display.process(b"OpenAI Codex\r\n");
    created.detected = Some(Agent::Codex);
    created.observe_agent();
    assert_eq!(s.remote_creation(&check)["status"], "starting");
    s.set_handover_agent_for_test(id, Agent::Codex, Status::Blocked);
    assert_eq!(s.remote_creation(&check)["status"], "attention");
    s.set_handover_agent_for_test(id, Agent::Codex, Status::Ready);
    assert_eq!(s.remote_creation(&check)["status"], "ready");
    assert_eq!(s.remote_state(Some(id))["id"], id);
    assert_eq!(s.selected_session().unwrap().id, old);
    s.remote.set_can_create(false);
    assert_eq!(s.remote_creation(&check)["status"], "ready");
}

#[test]
fn mobile_launch_rights_are_opt_in_and_scoped_to_one_pairing() {
    let mut s = State::for_test();
    let state = s.remote_state(None);
    assert_eq!(state["canCreate"], false);
    assert_eq!(state["fullAccess"], false);
    s.remote.set_full_access(true);
    s.remote.set_can_create(true);
    assert_eq!(s.remote_state(None)["fullAccess"], false);
    s.remote.set_full_access(true);
    assert_eq!(s.remote_state(None)["canCreate"], true);
    assert_eq!(s.remote_state(None)["fullAccess"], true);
    s.remote.set_can_create(false);
    s.remote.set_can_create(true);
    assert_eq!(s.remote_state(None)["fullAccess"], false);
    s.remote.stop();
    assert_eq!(s.remote_state(None)["canCreate"], false);
}

fn tail_adapter(ip: Ipv4Addr, link: Link) -> Address {
    Address {
        ip,
        name: "Tailscale".into(),
        link,
    }
}

#[test]
fn tailnet_requires_both_online_status_and_the_matching_adapter() {
    let mut r = Remote {
        panel: true,
        ..Default::default()
    };
    let ip = [100, 83, 42, 1].into();
    let lan = [192, 168, 1, 6].into();
    for status in [
        TailStatus::Missing,
        TailStatus::NeedsLogin,
        TailStatus::NeedsApproval,
        TailStatus::Offline,
        TailStatus::Stopped,
        TailStatus::Unavailable,
        TailStatus::Starting,
    ] {
        r.opening = Some(ip);
        assert!(!r.accept_probe(
            status,
            vec![
                tail_adapter(ip, Link::Tailscale),
                tail_adapter(lan, Link::RoutedLan)
            ]
        ));
        assert!(r.addresses.is_empty() && r.opening.is_none());
    }
    r.opening = Some(ip);
    assert!(!r.accept_probe(
        TailStatus::Ready(ip),
        vec![tail_adapter(ip, Link::Other), tail_adapter(lan, Link::Lan)]
    ));
    assert!(r.addresses.is_empty());
    assert!(!r.accept_probe(
        TailStatus::Ready(ip),
        vec![
            tail_adapter(lan, Link::Lan),
            tail_adapter(ip, Link::Tailscale)
        ]
    ));
    assert_eq!(r.addresses.len(), 1);
    assert_eq!(r.addresses[0].ip, ip);
    r.opening = Some(ip);
    assert!(r.accept_probe(
        TailStatus::Ready(ip),
        vec![tail_adapter(ip, Link::Tailscale)]
    ));
}

#[test]
fn tailnet_address_change_or_canceled_dialog_never_opens_a_port() {
    let ip = [100, 85, 3, 2].into();
    let mut r = Remote {
        panel: true,
        opening: Some([100, 85, 3, 1].into()),
        ..Default::default()
    };
    assert!(!r.accept_probe(
        TailStatus::Ready(ip),
        vec![tail_adapter(ip, Link::Tailscale)]
    ));
    assert!(r.error.is_some());
    r.opening = Some(ip);
    r.close_panel();
    assert!(!r.accept_probe(
        TailStatus::Ready(ip),
        vec![tail_adapter(ip, Link::Tailscale)]
    ));
    assert!(r.opening.is_none());
    assert!(r.server.is_none());
}

#[test]
#[ignore = "requires a logged-in Tailscale adapter and opens a temporary test listener without user sessions"]
fn local_tailscale_pairing_matches_the_cli() {
    let mut state = State::for_test();
    state.settings_open = true;
    state.remote.open_panel();
    let mut tx = Tx::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    while state.remote.tail_status.is_none() && Instant::now() < deadline {
        state.poll_remote(&mut tx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let Some(TailStatus::Ready(ip)) = state.remote.tail_status else {
        panic!("requires a logged-in Tailscale connection");
    };
    state.start_remote();
    while state.remote.opening.is_some() && Instant::now() < deadline {
        state.poll_remote(&mut tx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let Phase::Scan(uri) = &state.remote.phase else {
        panic!("expected a pairing offer");
    };
    assert!(uri.starts_with(&format!("awok://pair?host={ip}&port=")));
    let port = uri
        .split("&port=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let socket =
        std::net::TcpStream::connect_timeout(&(ip, port).into(), Duration::from_secs(2)).unwrap();
    assert_eq!(socket.peer_addr().unwrap().ip(), ip);
    state.remote.close_panel();
    state.remote.stop();
}

#[test]
#[ignore = "requires AWOK_TEST_LAN_IP and briefly starts a private listener without user sessions"]
fn pairing_reaches_the_expected_adapter() {
    let expected: Ipv4Addr = std::env::var("AWOK_TEST_LAN_IP").unwrap().parse().unwrap();
    let mut state = State::for_test();
    state.remote.mode = Network::Lan;
    state.remote.open_panel();
    state.start_remote();
    let Phase::Scan(uri) = &state.remote.phase else {
        panic!("pairing did not start: {:?}", state.remote.error)
    };
    let mut fields = uri.strip_prefix("awok://pair?host=").unwrap().split('&');
    let host: Ipv4Addr = fields.next().unwrap().parse().unwrap();
    let port = fields
        .next()
        .unwrap()
        .strip_prefix("port=")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        host, expected,
        "QR host does not match the intended LAN adapter"
    );
    for _ in 0..2 {
        let socket =
            std::net::TcpStream::connect_timeout(&(expected, port).into(), Duration::from_secs(2))
                .expect("LAN listener is unreachable");
        assert_eq!(socket.peer_addr().unwrap().ip(), expected);
    }
    state.remote.stop();
}

fn fixture() -> (State, impl Fn() -> Vec<u8>) {
    let mut state = State::for_test();
    let path = PathBuf::from(r"C:\tests\demo");
    state.catalog.projects.push(Project {
        path: path.clone(),
        working_dir: None,
        pinned: false,
    });
    let id = state.add_session_for_test(0, path.clone(), None);
    let (pty, read) = TerminalSession::from_test_events_with_input(mpsc::channel().1);
    state.sessions[0].process = Some(pty);
    state.set_handover_agent_for_test(id, Agent::Codex, Status::Ready);
    state.set_codex_home_for_test(id, Some(PathBuf::from(r"C:\tests\.codex-account-c")));
    frame(&mut state, "Ask Codex to do anything");
    let shell = state.add_session_for_test(0, path, None);
    state.sessions[1].process = Some(TerminalSession::from_test_events(mpsc::channel().1));
    state.select_project_session_for_test(0, shell);
    (state, read)
}

fn frame(s: &mut State, text: &str) {
    s.sessions[0]
        .display
        .process(format!("\x1b[2J\x1b[H› {text}\r\n? for shortcuts").as_bytes());
}

fn command(s: &mut State) -> Value {
    let state = s.remote_state(Some(1));
    json!({"type":"send","id":1,"revision":state["sessions"][0]["revision"],"text":"继续执行任务"})
}

#[test]
fn snapshot_excludes_shell_and_exited_processes() {
    let (mut s, _) = fixture();
    assert!(matches!(s.remote.phase, Phase::Off));
    assert!(s.remote_state(Some(2))["id"].is_null());
    for agent in Agent::ALL {
        s.sessions[0].detected = Some(agent);
        s.sessions[0].agent = Some((agent, Status::Working));
        let snapshot = s.remote_state(Some(1));
        assert_eq!(snapshot["sessions"].as_array().unwrap().len(), 1);
        let row = &snapshot["sessions"][0];
        assert_eq!(row["agent"], agent.label());
        assert_eq!(row["project"], "demo");
        assert_eq!(row["status"], "working");
        if agent == Agent::Codex {
            assert_eq!(row["account"], "账号 C");
        }
        assert!(snapshot["screen"].as_str().unwrap().contains("Ask Codex"));
    }
    s.sessions[0].process = None;
    let snapshot = s.remote_state(Some(1));
    assert!(snapshot["id"].is_null());
    assert_eq!(snapshot["screen"], "");
    assert_eq!(snapshot["sessions"], json!([]));
}

#[test]
fn submission_checks_echo_and_preserves_desktop_focus() {
    let (mut s, read) = fixture();
    let msg = command(&mut s);
    let mut draft = s.remote_action(&msg, RID).unwrap().unwrap();
    assert_eq!(read(), "继续执行任务".as_bytes());
    assert_eq!(s.selected_session().unwrap().id, 2);
    draft.since -= Duration::from_millis(200);
    frame(&mut s, "继续执行");
    assert!(s.finish_remote_draft(&mut draft).is_none());
    frame(&mut s, "继续执行任务");
    assert!(s.finish_remote_draft(&mut draft).unwrap().is_ok());
    assert_eq!(read(), b"\r");
    frame(&mut s, "Ask Codex to do anything");
    s.sessions[0].handover_empty = true;
    let repeat = command(&mut s);
    assert!(s.remote_action(&repeat, RID).is_err());
    assert_eq!(s.selected_session().unwrap().id, 2);
}

#[test]
fn local_input_or_changed_target_prevents_submission() {
    for change in 0..5 {
        let (mut s, read) = fixture();
        let msg = command(&mut s);
        let mut draft = s.remote_action(&msg, RID).unwrap().unwrap();
        assert_eq!(read(), "继续执行任务".as_bytes());
        draft.since -= Duration::from_millis(220);
        frame(&mut s, "继续执行任务");
        match change {
            0 => s.input(1, b"x".to_vec()),
            1 => s.sessions[0].cwd.push("other"),
            2 => s.sessions[0].codex_home = None,
            3 => s.sessions[0].agent = Some((Agent::Codex, Status::Blocked)),
            _ => draft.since -= Duration::from_secs(4),
        }
        assert!(s.finish_remote_draft(&mut draft).unwrap().is_err());
    }
}

#[test]
fn invalid_actions_and_stale_revisions_are_rejected() {
    let (mut s, _) = fixture();
    let mut msg = command(&mut s);
    for raw in [
        "",
        "  > ls",
        "/quit",
        "!dir",
        "a\nb",
        "a\u{1b}",
        "a\u{2028}",
        &"z".repeat(4097),
    ] {
        msg["text"] = json!(raw);
        assert!(s.remote_action(&msg, RID).is_err());
    }
    let msg = command(&mut s);
    frame(&mut s, "本地已有输入");
    assert!(s.remote_action(&msg, RID).is_err());
    s.sessions[0].pty_pending = true;
    assert_eq!(s.remote_state(Some(1))["sessions"][0]["status"], "busy");
    assert!(s.remote_action(&msg, RID).is_err());
}

#[test]
fn only_current_approval_can_receive_a_confirmation() {
    let (mut s, read) = fixture();
    s.sessions[0].agent = Some((Agent::Codex, Status::Blocked));
    s.sessions[0].handover_observed = Some(Status::Blocked);
    let mut msg = command(&mut s);
    msg["type"] = json!("key");
    msg["key"] = json!("interrupt");
    assert!(s.remote_action(&msg, RID).is_err());
    msg["key"] = json!("enter");
    s.sessions[0].display.process(b"\x1b[1;1H\x1b[7m");
    assert!(s.remote_action(&msg, RID).is_err());
    msg["revision"] = command(&mut s)["revision"].clone();
    frame(&mut s, "another approval");
    assert!(s.remote_action(&msg, RID).is_err());
    msg["revision"] = command(&mut s)["revision"].clone();
    assert!(s.remote_action(&msg, RID).unwrap().is_none());
    assert_eq!(read(), b"\r");
    assert!(
        s.remote_action(&msg, "00000000-0000-4000-8000-000000000002")
            .is_err()
    );
}

#[test]
fn interrupt_uses_the_live_agent_shortcut_and_rejects_unknown_status() {
    let (mut s, read) = fixture();
    s.sessions[0].agent = Some((Agent::Codex, Status::Working));
    s.sessions[0].handover_observed = None;
    let mut msg = command(&mut s);
    msg["type"] = json!("key");
    msg["key"] = json!("interrupt");
    assert!(s.remote_action(&msg, RID).is_err());
    s.sessions[0].handover_observed = Some(Status::Working);
    assert!(s.remote_action(&msg, RID).unwrap().is_none());
    assert_eq!(read(), b"\x1b");
}

#[test]
fn all_five_composers_accept_one_verified_task() {
    for (agent, template, placeholder) in [
        (
            Agent::Codex,
            "› {}\r\n? for shortcuts",
            "Ask Codex to do anything",
        ),
        (Agent::Claude, "❯ {}\r\n? for shortcuts", ""),
        (
            Agent::Antigravity,
            "────────\r\n> {}\r\n────────\r\n? for shortcuts   auto · Gemini 4 Neon · high",
            "",
        ),
        (
            Agent::OpenCode,
            "┃ {}\r\n┃\r\n┃ Build · Codex\r\n╹▀▀\r\ntab agents ctrl+p commands",
            "Ask anything...",
        ),
        (Agent::Kimi, "✨ {}\r\nctrl+x to switch mode", ""),
    ] {
        let (mut s, read) = fixture();
        let update = |s: &mut State, text: &str| {
            let session = &mut s.sessions[0];
            session.detected = Some(agent);
            session
                .display
                .process(format!("\x1b[2J\x1b[H{}", template.replace("{}", text)).as_bytes());
            session.observe_agent();
        };
        update(&mut s, placeholder);
        assert_eq!(s.remote_status(&s.sessions[0]), "ready", "{agent:?}");
        let msg = command(&mut s);
        let mut draft = s.remote_action(&msg, RID).unwrap().unwrap();
        assert_eq!(read(), "继续执行任务".as_bytes());
        update(&mut s, "继续执行任务");
        draft.since -= Duration::from_millis(200);
        assert!(
            s.finish_remote_draft(&mut draft)
                .is_some_and(|outcome| outcome.is_ok()),
            "{agent:?}"
        );
        assert_eq!(read(), b"\r");
    }
}

// Use real terminal rows and put the caret in the live composer, not in history.
fn working_input(state: &mut State, agent: Agent, text: &str) {
    let (before, marker, after) = match agent {
        Agent::Codex => (
            "• Working (2s • esc to interrupt)",
            "\x1b[1m›\x1b[0m ",
            if text.is_empty() {
                "? for shortcuts"
            } else {
                "tab to queue message"
            },
        ),
        Agent::Claude => (
            "✻ Testing… (10s)\r\n───────",
            "❯ ",
            "───────\r\n? for shortcuts",
        ),
        Agent::Antigravity => (
            "⣾ Generating...\r\n────────",
            "> ",
            "────────\r\nesc to cancel   auto · Gemini · high",
        ),
        Agent::OpenCode => (
            "OpenCode",
            "┃ ",
            "┃\r\n┃ Build · Codex\r\n╹▀▀\r\nesc to interrupt  tab agents ctrl+p commands",
        ),
        Agent::Kimi => (
            "⠋ Thinking...\r\n╭────────────────────╮",
            "│ > ",
            "╰────────────────────╯\r\ncontext: 0%",
        ),
    };
    let right = if agent == Agent::Kimi { " │" } else { "" };
    let s = &mut state.sessions[0];
    s.detected = Some(agent);
    s.display.process(
        format!("\x1b[2J\x1b[H{before}\r\n{marker}{text}{right}\x1b7\r\n{after}\x1b8").as_bytes(),
    );
    s.observe_agent();
}

fn followup(s: &mut State, text: &str) -> Value {
    let snapshot = s.remote_state(Some(1));
    let row = &snapshot["sessions"][0];
    assert_eq!(row["status"], "working", "{}", row["agent"]);
    assert_eq!(row["canFollowUp"], true, "{}", row["agent"]);
    json!({"type":"followup","id":1,"revision":row["revision"],"text":text})
}

#[test]
fn native_followups_recheck_every_echo_and_never_create_a_desktop_queue() {
    for agent in Agent::ALL {
        let (mut s, read) = fixture();
        for (request, text) in [(RID, "只改标题"), ("1111111111111111", "先别提交")] {
            working_input(&mut s, agent, "");
            let msg = followup(&mut s, text);
            let mut draft = s.remote_action(&msg, request).unwrap().unwrap();
            assert_eq!(read(), text.as_bytes());
            draft.since -= Duration::from_millis(200);
            working_input(&mut s, agent, "没有完整回显");
            assert!(s.finish_remote_draft(&mut draft).is_none());
            working_input(&mut s, agent, text);
            assert!(s.finish_remote_draft(&mut draft).is_none(), "{agent:?}");
            let echo = draft
                .echo_since
                .as_mut()
                .expect("verified working composer");
            *echo -= Duration::from_millis(170);
            assert!(
                s.finish_remote_draft(&mut draft).unwrap().is_ok(),
                "{agent:?}"
            );
            assert_eq!(read(), b"\r");
            assert!(s.remote_action(&msg, request).is_err());
            assert_eq!(s.desk.count(), 0);
            assert_eq!(s.selected_session().unwrap().id, 2);
        }
    }
}

#[test]
fn native_followup_stops_if_approval_turn_input_or_composer_changes() {
    for change in 0..8 {
        let (mut s, read) = fixture();
        working_input(&mut s, Agent::Codex, "");
        let msg = followup(&mut s, "继续");
        let mut draft = s.remote_action(&msg, RID).unwrap().unwrap();
        assert_eq!(read(), "继续".as_bytes());
        working_input(&mut s, Agent::Codex, "继续");
        draft.since -= Duration::from_millis(220);
        assert!(s.finish_remote_draft(&mut draft).is_none());
        *draft.echo_since.as_mut().unwrap() -= Duration::from_millis(170);
        match change {
            0 => s.sessions[0].agent = Some((Agent::Codex, Status::Blocked)),
            1 => s.sessions[0].manual_input += 1,
            2 => s.sessions[0].cwd.push("elsewhere"),
            3 => s.ime_owner = Some(1),
            4 => {
                frame(&mut s, "继续");
                s.sessions[0].observe_agent();
            }
            5 => s.sessions[0].display.process(b"\x1b[1;3H"),
            6 => {
                // A new turn in the same terminal invalidates the staged follow-up.
                let event = awok::prompt_trail::Event {
                    terminal: [0; 16],
                    agent: "codex".into(),
                    reply: false,
                    submission: awok::prompt_trail::Submission {
                        conversation: "conversation".into(),
                        turn: "new-turn".into(),
                        text: "其他输入".into(),
                        truncated: false,
                    },
                };
                s.work.hook(&s.sessions[0], &event);
            }
            _ => s.sessions[0]
                .display
                .process(b"\x1b[5;1HPress enter to confirm or esc to cancel"),
        }
        assert!(!matches!(s.finish_remote_draft(&mut draft), Some(Ok(_))));
        s.sessions[0]
            .process
            .as_ref()
            .unwrap()
            .write(b"sentinel".to_vec())
            .unwrap();
        assert_eq!(read(), b"sentinel");
    }
}

#[test]
fn native_followup_blocks_disabled_history_and_preserves_a_literal_draft() {
    let (mut s, _) = fixture();
    for editor in [
        "\x1b[2m›\x1b[0m ",
        "\x1b[1m›\x1b[0m │",
        "\x1b[1m›\x1b[0m 1. Yes",
    ] {
        let session = &mut s.sessions[0];
        session.display.process(format!(
            "\x1b[2J\x1b[H• Working (2s • esc to interrupt)\r\n{editor}\x1b7\r\n? for shortcuts\x1b8"
        ).as_bytes());
        session.observe_agent();
        assert_eq!(s.remote_state(Some(1))["sessions"][0]["canFollowUp"], false);
    }
}

#[test]
fn native_followup_requires_fresh_empty_input_and_correct_operation() {
    let (mut s, read) = fixture();
    working_input(&mut s, Agent::Codex, "");
    let msg = followup(&mut s, "补充");
    for text in ["!dir", "> raw", "/stop", "a\nb", "", "\u{2028}"] {
        let mut invalid = msg.clone();
        invalid["text"] = json!(text);
        assert!(s.remote_action(&invalid, RID).is_err());
    }
    let mut direct = msg.clone();
    direct["type"] = json!("send");
    assert!(s.remote_action(&direct, RID).is_err());
    working_input(&mut s, Agent::Codex, "电脑上的草稿");
    assert!(s.remote_action(&msg, RID).is_err());
    assert_eq!(s.remote_state(Some(1))["sessions"][0]["canFollowUp"], false);
    working_input(&mut s, Agent::Codex, "");
    assert!(s.remote_action(&msg, RID).is_err());
    frame(&mut s, "Ask Codex to do anything");
    s.sessions[0].observe_agent();
    let mut fresh = command(&mut s);
    fresh["type"] = json!("followup");
    assert!(s.remote_action(&fresh, RID).is_err());
    s.sessions[0]
        .process
        .as_ref()
        .unwrap()
        .write(b"sentinel".to_vec())
        .unwrap();
    assert_eq!(read(), b"sentinel");
}

// A local ReadLine fixture presents a Codex-style TUI. No Agent or account is launched.
fn conpty_fixture(script: &str) -> State {
    let (mut s, _) = fixture();
    let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    let args = ["-NoProfile", "-NoLogo", "-Command", script].map(std::ffi::OsString::from);
    let pty = TerminalSession::spawn(
        &root.join("System32/WindowsPowerShell/v1.0/powershell.exe"),
        &args,
        &std::env::current_dir().unwrap(),
        80,
        24,
        &crate::conpty::CodexHome::Inherit,
        None,
    )
    .unwrap();
    s.sessions[0].process = Some(pty);
    s.sessions[0].display = TerminalDisplay::new(80, 24);
    s
}

#[test]
fn native_followups_round_trip_through_conpty_in_order() {
    let mut s = conpty_fixture(
        r#"
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        [Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
        $esc = [char]27
        $lines = foreach ($n in 1..2) {
            [Console]::Write($esc + '[2J' + $esc + '[H')
            [Console]::WriteLine('OpenAI Codex')
            [Console]::WriteLine('• Working (' + $n + 's • esc to interrupt)')
            [Console]::WriteLine($esc + '[1m›' + $esc + '[0m ')
            [Console]::Write('? for shortcuts' + $esc + '[1A' + $esc + '[3G')
            [Console]::ReadLine()
        }
        [Console]::WriteLine('RECEIVED=' + ($lines -join ','))
    "#,
    );
    let until = Instant::now() + Duration::from_secs(12);
    let mut draft = None;
    let mut submitted = 0;
    loop {
        s.sessions[0].drain_terminal(&mut 32, until);
        let screen = s.sessions[0].display.live_screen();
        if submitted == 2 && screen.contains("RECEIVED=补充一,补充二") {
            break;
        }
        assert!(
            Instant::now() < until && s.sessions[0].process.is_some(),
            "Unexpected test view: {screen}"
        );
        if draft.is_none()
            && submitted < 2
            && !s.sessions[0].pty_pending
            && screen.contains(&format!("Working ({}s", submitted + 1))
            && screen.contains("? for shortcuts")
            && s.remote_state(Some(1))["sessions"][0]["canFollowUp"] == true
        {
            let message = followup(&mut s, ["补充一", "补充二"][submitted]);
            draft = s
                .remote_action(&message, [RID, "1111111111111111"][submitted])
                .unwrap();
        }
        if let Some(input) = &mut draft
            && let Some(outcome) = s.finish_remote_draft(input)
        {
            outcome.unwrap();
            submitted += 1;
            draft = None;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(s.selected_session().unwrap().id, 2);
}

#[test]
fn remote_chinese_message_round_trips_through_conpty() {
    let mut s = conpty_fixture(
        r#"
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        [Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
        $esc = [char]27
        [Console]::WriteLine('OpenAI Codex')
        [Console]::WriteLine('› ')
        [Console]::Write('? for shortcuts' + $esc + '[1A' + $esc + '[3G')
        $answer = [Console]::ReadLine()
        [Console]::WriteLine('MOBILE_RECEIVED=' + $answer)
    "#,
    );
    let until = Instant::now() + Duration::from_secs(10);
    let mut draft = None;
    let mut submitted = false;
    loop {
        let mut remaining = 32;
        s.sessions[0].drain_terminal(&mut remaining, until);
        let screen = s.sessions[0].display.live_screen();
        if submitted && screen.contains("MOBILE_RECEIVED=继续执行任务") {
            break;
        }
        assert!(
            Instant::now() < until && s.sessions[0].process.is_some(),
            "Unexpected test screen: {screen}"
        );
        if !submitted
            && draft.is_none()
            && screen.contains("? for shortcuts")
            && !s.sessions[0].pty_pending
        {
            let msg = command(&mut s);
            assert_eq!(
                s.remote_status(&s.sessions[0]),
                "ready",
                "test view {screen:?}, observed {:?}, empty {}",
                s.sessions[0].handover_observed,
                s.sessions[0].handover_empty
            );
            draft = s.remote_action(&msg, RID).unwrap();
        }
        if let Some(input) = &mut draft
            && !submitted
            && let Some(outcome) = s.finish_remote_draft(input)
        {
            outcome.unwrap();
            submitted = true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(s.selected_session().unwrap().id, 2);
}
