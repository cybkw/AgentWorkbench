#![cfg(windows)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use awok_core::prompt_trail::{ENDPOINT_ENV, Endpoint, Inbox};
use serde_json::{Value, json};

struct TestDir(PathBuf);

impl TestDir {
    fn new(prefix: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let path = std::env::temp_dir().join(format!(
            "awb-cli-int-{prefix}-{}-{millis}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_AWok-cli"))
}

#[test]
fn claude_prompt_hook_delivers_the_title_to_its_terminal() {
    let project = TestDir::new("claude-title");
    assert!(
        Command::new(cli_exe())
            .args(["context", "enable", "--project"])
            .arg(&project.0)
            .output()
            .unwrap()
            .status
            .success()
    );
    let config: Value =
        serde_json::from_slice(&fs::read(project.0.join(".claude/settings.local.json")).unwrap())
            .unwrap();
    let handler = &config["hooks"]["UserPromptSubmit"][0]["hooks"][0];
    let (wake, events) = std::sync::mpsc::channel();
    let inbox = Inbox::open(move || {
        let _ = wake.send(());
    })
    .unwrap();
    let endpoint = Endpoint::new(inbox.port()).unwrap();
    let mut child = Command::new(handler["command"].as_str().unwrap())
        .args(
            handler["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap()),
        )
        .env(ENDPOINT_ENV, endpoint.environment_value())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(
        child.stdin.take().unwrap(),
        &json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "22222222-2222-2222-2222-222222222222",
            "prompt_id": "p-1",
            "cwd": project.0,
            "prompt": "核对 Claude 会话命名",
        }),
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    events.recv_timeout(Duration::from_secs(3)).unwrap();
    let event = inbox.try_recv().unwrap();
    assert_eq!(event.terminal, endpoint.token());
    assert_eq!(event.agent, "claude");
    assert_eq!(event.submission.text, "核对 Claude 会话命名");
    assert!(!event.reply);
    let handler = &config["hooks"]["Stop"][0]["hooks"][0];
    let mut stop = Command::new(handler["command"].as_str().unwrap())
        .args(
            handler["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap()),
        )
        .env(ENDPOINT_ENV, endpoint.environment_value())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(
        stop.stdin.take().unwrap(),
        &json!({
            "hook_event_name":"Stop", "session_id":event.submission.conversation,
            "prompt_id":"p-1", "cwd":project.0, "last_assistant_message":"已核对"
        }),
    )
    .unwrap();
    assert!(stop.wait().unwrap().success());
    events.recv_timeout(Duration::from_secs(3)).unwrap();
    let result = inbox.try_recv().unwrap();
    assert!(result.reply);
    assert_eq!(result.terminal, endpoint.token());
    assert_eq!(result.submission.turn, event.submission.turn);
    assert_eq!(result.submission.text, "已核对");
}

fn run_encoded_powershell_hook(
    command: &str,
    stdin_json: &Value,
    endpoint: Option<Endpoint>,
) -> (i32, String, String) {
    let encoded = command
        .split("-EncodedCommand ")
        .nth(1)
        .expect("encoded PowerShell command")
        .trim();
    let mut process = Command::new("powershell.exe");
    if let Some(endpoint) = endpoint {
        process.env(ENDPOINT_ENV, endpoint.environment_value());
    } else {
        process.env_remove(ENDPOINT_ENV);
    }
    let mut child = process
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            encoded,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn powershell.exe");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&serde_json::to_vec(stdin_json).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn real_windows_hooks_capture_codex_claude_agy_and_resume_via_powershell() {
    let temp = TestDir::new("hooks");
    let project = temp.0.join("中文 项目 'quoted'");
    fs::create_dir_all(&project).unwrap();

    // 1. Enable all three agents via CLI.
    let enable = Command::new(cli_exe())
        .args(["context", "enable", "--project"])
        .arg(&project)
        .output()
        .unwrap();
    assert!(
        enable.status.success(),
        "enable failed: {}",
        String::from_utf8_lossy(&enable.stderr)
    );

    // 2. Run generated Codex Windows PowerShell hook with Chinese + emoji + multiline text.
    let codex_hooks: Value =
        serde_json::from_slice(&fs::read(project.join(".codex/hooks.json")).unwrap()).unwrap();
    let codex_cmd = codex_hooks["hooks"]["UserPromptSubmit"][0]["hooks"][0]["commandWindows"]
        .as_str()
        .unwrap();
    let (code, _, stderr) = run_encoded_powershell_hook(
        codex_cmd,
        &json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "01944141-a9e8-7b89-92fe-011231231234",
            "turn_id": "t-1",
            "cwd": project.to_string_lossy(),
            "prompt": "第一行 🚀\n第二行 \"quotes\" 'single'",
        }),
        None,
    );
    assert_eq!(code, 0, "codex hook failed: {stderr}");

    // 3. Run generated Claude exec-form hook directly.
    let claude_hooks: Value =
        serde_json::from_slice(&fs::read(project.join(".claude/settings.local.json")).unwrap())
            .unwrap();
    let claude_handler = &claude_hooks["hooks"]["Stop"][0]["hooks"][0];
    let claude_exe = claude_handler["command"].as_str().unwrap();
    let claude_args: Vec<&str> = claude_handler["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let mut claude_child = Command::new(claude_exe)
        .args(&claude_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    claude_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(
            &serde_json::to_vec(&json!({
                "hook_event_name": "Stop",
                "session_id": "22222222-2222-2222-2222-222222222222",
                "prompt_id": "p-1",
                "cwd": project.to_string_lossy(),
                "last_assistant_message": "Claude 回复完成 ✅",
            }))
            .unwrap(),
        )
        .unwrap();
    let claude_out = claude_child.wait_with_output().unwrap();
    assert!(
        claude_out.status.success(),
        "claude hook failed: {}",
        String::from_utf8_lossy(&claude_out.stderr)
    );

    // 4. Run generated Antigravity hook via PowerShell and assert `{}` JSON stdout.
    let session = "33333333-3333-3333-3333-333333333333";
    let transcript_dir = temp
        .0
        .join("antigravity-cli")
        .join("brain")
        .join(session)
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&transcript_dir).unwrap();
    let transcript = transcript_dir.join("transcript_full.jsonl");
    fs::write(
        &transcript,
        [
            json!({
                "step_index": 0,
                "created_at": "2026-12-01T06:00:00Z",
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "content": "<USER_REQUEST>\n检查 Agy 实时采集\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>"
            })
            .to_string(),
            json!({
                "step_index": 2,
                "created_at": "2026-12-01T06:00:05Z",
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "主人，Agy 实时采集已落盘。"
            })
            .to_string(),
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();

    let agy_hooks: Value =
        serde_json::from_slice(&fs::read(project.join(".agents/hooks.json")).unwrap()).unwrap();
    let agy_cmd = agy_hooks["agents-go-project-history"]["Stop"][0]["command"]
        .as_str()
        .unwrap();
    let (ready, delivered) = std::sync::mpsc::channel();
    let inbox = Inbox::open(move || {
        let _ = ready.send(());
    })
    .unwrap();
    let first_terminal = Endpoint::new(inbox.port()).unwrap();
    let second_terminal = Endpoint::new(inbox.port()).unwrap();
    assert_ne!(first_terminal.token(), second_terminal.token());
    let submission = json!({
        "hookEventName": "Stop",
        "conversationId": session,
        "transcriptPath": transcript.to_string_lossy(),
        "lastUserInput": "检查 Agy 实时采集",
        "cwd": project.to_string_lossy(),
        "workspacePaths": [project.to_string_lossy()],
        "continuationActive": false,
        "terminationReason": "NO_TOOL_CALL"
    });
    for terminal in [first_terminal, second_terminal] {
        let (code, stdout, stderr) =
            run_encoded_powershell_hook(agy_cmd, &submission, Some(terminal));
        assert_eq!(code, 0, "agy hook failed: {stderr}");
        assert_eq!(stdout.trim(), "{}");
        delivered.recv_timeout(Duration::from_secs(3)).unwrap();
        let event = inbox.try_recv().unwrap();
        assert_eq!(event.terminal, terminal.token());
        assert_eq!(event.submission.conversation, session);
        assert_eq!(event.submission.turn, "0:2026-12-01T06:00:00Z");
        assert_eq!(event.submission.text, "检查 Agy 实时采集");
        assert!(!event.reply);
        if terminal.token() == first_terminal.token() {
            delivered.recv_timeout(Duration::from_secs(3)).unwrap();
            let reply = inbox.try_recv().unwrap();
            assert!(reply.reply);
            assert_eq!(reply.terminal, terminal.token());
            assert_eq!(reply.submission.turn, event.submission.turn);
            assert!(!reply.submission.text.is_empty());
        }
    }

    // 5. Verify `context history --json` and `context resume` synchronously in PowerShell.
    let history = Command::new(cli_exe())
        .args(["context", "history", "--json", "--project"])
        .arg(&project)
        .output()
        .unwrap();
    assert!(history.status.success());
    let parsed: Value = serde_json::from_slice(&history.stdout).unwrap();
    let records = parsed["records"].as_array().unwrap();
    assert_eq!(records.len(), 4);
    assert_eq!(records[0]["agent"], "codex");
    assert_eq!(records[0]["text"], "第一行 🚀\n第二行 \"quotes\" 'single'");
    assert_eq!(records[1]["agent"], "claude");
    assert_eq!(records[1]["text"], "Claude 回复完成 ✅");
    assert_eq!(records[2]["agent"], "agy");
    assert_eq!(records[2]["role"], "user");
    assert_eq!(records[3]["agent"], "agy");
    assert_eq!(records[3]["role"], "assistant");
    assert_eq!(records[3]["reply_to"], 3);

    let resume = Command::new(cli_exe())
        .args(["context", "resume", "--project"])
        .arg(&project)
        .output()
        .unwrap();
    assert!(resume.status.success());
    let resume_text = String::from_utf8(resume.stdout).unwrap();
    assert!(resume_text.contains("#0001–#0004"));
    assert!(resume_text.contains("检查 Agy 实时采集"));
    assert!(resume_text.contains("主人，Agy 实时采集已落盘。"));

    // 6. Verify error exit codes: 1 for runtime/JSON failure, 2 for CLI usage error.
    let mut bad_json = Command::new(cli_exe())
        .args(["context", "capture", "--agent", "codex", "--if-enabled"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    bad_json
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"{invalid")
        .unwrap();
    assert_eq!(bad_json.wait().unwrap().code(), Some(1));

    let bad_arg = Command::new(cli_exe())
        .args(["context", "capture", "--unknown"])
        .output()
        .unwrap();
    assert_eq!(bad_arg.status.code(), Some(2));
}

#[test]
fn powershell_hook_resists_unicode_curly_quote_injection_in_project_path() {
    let temp = TestDir::new("curly");
    let project = temp
        .0
        .join("O\u{2019}Reilly\u{2019}; Write-Host PWNED; \u{2019}");
    fs::create_dir_all(&project).unwrap();

    let enable = Command::new(cli_exe())
        .args(["context", "enable", "--agent=agy"])
        .arg(format!("--project={}", project.display()))
        .output()
        .unwrap();
    assert!(
        enable.status.success(),
        "enable failed: {}",
        String::from_utf8_lossy(&enable.stderr)
    );

    let session = "44444444-4444-4444-4444-444444444444";
    let transcript_dir = temp
        .0
        .join("antigravity-cli")
        .join("brain")
        .join(session)
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&transcript_dir).unwrap();
    let transcript = transcript_dir.join("transcript_full.jsonl");
    fs::write(
        &transcript,
        json!({
            "step_index": 0,
            "created_at": "2026-12-01T06:00:00Z",
            "source": "USER_EXPLICIT",
            "type": "USER_INPUT",
            "status": "DONE",
            "content": "<USER_REQUEST>\n安全路径测试\n</USER_REQUEST>"
        })
        .to_string()
            + "\n",
    )
    .unwrap();

    let agy_hooks: Value =
        serde_json::from_slice(&fs::read(project.join(".agents/hooks.json")).unwrap()).unwrap();
    let agy_cmd = agy_hooks["agents-go-project-history"]["PreInvocation"][0]["command"]
        .as_str()
        .unwrap();
    let (code, stdout, stderr) = run_encoded_powershell_hook(
        agy_cmd,
        &json!({
            "hookEventName": "PreInvocation",
            "conversationId": session,
            "transcriptPath": transcript.to_string_lossy(),
            "lastUserInput": "安全路径测试",
            "cwd": project.to_string_lossy(),
            "workspacePaths": [project.to_string_lossy()]
        }),
        None,
    );
    assert_eq!(code, 0, "agy curly-quote hook failed: {stderr}");
    assert!(!stdout.contains("PWNED"), "injection triggered: {stdout}");
    assert_eq!(stdout.trim(), "{}");

    let history = Command::new(cli_exe())
        .args(["context", "history", "--json"])
        .arg(format!("--project={}", project.display()))
        .output()
        .unwrap();
    assert!(history.status.success());
    let parsed: Value = serde_json::from_slice(&history.stdout).unwrap();
    assert_eq!(parsed["records"].as_array().unwrap().len(), 1);
}
