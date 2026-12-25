use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::agent_status::Agent;
use crate::conpty::CodexHome;
use crate::launch::{agent_command_candidates, find_application_on_path};
use crate::platform::{assign_process_to_job, create_kill_on_close_job};

const TIMEOUT: Duration = Duration::from_secs(12);
const OUTPUT_LIMIT: u64 = 2 * 1024 * 1024;
const READY: &str = "__agent_workbench_codex_probe_ready__";
const PROBE_PROGRAM: &str = "AGENT_WORKBENCH_CODEX_PROBE_EXE";
// Wait for a line before launching a descendant so the wrapper and its children all
// belong to the job. The command line has no profile path, session ID, or message text.
const BOOTSTRAP: &str = concat!(
    "set /p AGENT_WORKBENCH_PROBE_GATE= && echo __agent_workbench_codex_probe_ready__ ",
    "&& \"%AGENT_WORKBENCH_CODEX_PROBE_EXE%\" app-server --stdio"
);
// The headless slash command also works before agy usage was added in 1.5.22.
const USAGE_BOOTSTRAP: &str = concat!(
    "set /p AGENT_WORKBENCH_PROBE_GATE= && echo __agent_workbench_codex_probe_ready__ ",
    "&& \"%AGENT_WORKBENCH_CODEX_PROBE_EXE%\" --print /usage --output-format json"
);

/// Verify that this configuration can resolve the exact stored thread without starting a turn.
pub fn check_session(profile: &Path, cwd: &Path, id: &str) -> io::Result<PathBuf> {
    if !profile.is_absolute() || !profile.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "所选 Codex 配置目录不存在或无效",
        ));
    }
    if !cwd.is_absolute() || !cwd.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "历史会话的工作目录不存在或无效",
        ));
    }
    if id.len() != 36 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "历史会话 ID 无效",
        ));
    }

    let codex = find_application_on_path(
        env::var_os("PATH").as_deref(),
        agent_command_candidates(Agent::Codex),
    )
    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "在 PATH 中找不到 Codex CLI"))?;
    run_cli(
        "Codex 会话检查",
        &codex,
        BOOTSTRAP,
        &CodexHome::Custom(profile.to_owned()),
        cwd,
        |input, lines, deadline| {
            let response = request(
                "Codex 会话检查",
                input,
                lines,
                deadline,
                json!({
                    "id": 2,
                    "method": "thread/read",
                    "params": {"threadId": id, "includeTurns": false}
                }),
            )?;
            verify_thread(&response, id)
        },
    )?;
    Ok(codex)
}

pub fn read_rate_limits(home: &CodexHome, cwd: &Path) -> io::Result<Value> {
    let program = resolve_program(Agent::Codex)?;
    run_cli(
        "Codex 额度查询",
        &program,
        BOOTSTRAP,
        home,
        cwd,
        |input, lines, deadline| {
            request(
                "Codex 额度查询",
                input,
                lines,
                deadline,
                json!({"id": 2, "method": "account/rateLimits/read"}),
            )
        },
    )
}

pub fn read_antigravity_usage(cwd: &Path) -> io::Result<Value> {
    let program = resolve_program(Agent::Antigravity)?;
    run_cli(
        "Antigravity 额度查询",
        &program,
        USAGE_BOOTSTRAP,
        &CodexHome::Inherit,
        cwd,
        |_input, lines, deadline| {
            loop {
                let line = receive("Antigravity 额度查询", lines, deadline)?;
                if let Ok(response) = serde_json::from_slice::<Value>(&line)
                    && response.pointer("/command/name").and_then(Value::as_str) == Some("usage")
                {
                    return Ok(response);
                }
            }
        },
    )
}

fn run_cli<T>(
    probe: &'static str,
    program: &Path,
    bootstrap: &'static str,
    home: &CodexHome,
    cwd: &Path,
    request: impl FnOnce(std::process::ChildStdin, &Receiver<Vec<u8>>, Instant) -> io::Result<T>,
) -> io::Result<T> {
    let cmd = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .map(|root| root.join("System32").join("cmd.exe"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到 Windows 命令解释器"))?;
    let job =
        create_kill_on_close_job().map_err(|_| io::Error::other(format!("无法创建{probe}作业")))?;
    let mut command = Command::new(cmd);
    command
        .args(["/D", "/Q", "/V:OFF", "/C"])
        .raw_arg(bootstrap)
        .env(PROBE_PROGRAM, program)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    if !matches!(home, CodexHome::Inherit) {
        command
            .env_remove("CODEX_HOME")
            .env_remove("CODEX_SQLITE_HOME");
        if let CodexHome::Custom(home) = home {
            command.env("CODEX_HOME", home);
        }
    }
    let mut child = command
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("无法启动{probe}")))?;
    if assign_process_to_job(&job, &child).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other(format!("无法隔离{probe}进程")));
    }

    let result = run_child(probe, &mut child, request);
    // Closing the job ends the wrapper, target CLI, and any descendants. This also
    // unblocks the pipe reader on timeout without waiting on a child process.
    drop(job);
    let _ = child.wait();
    result
}

fn resolve_program(agent: Agent) -> io::Result<PathBuf> {
    find_application_on_path(
        env::var_os("PATH").as_deref(),
        agent_command_candidates(agent),
    )
    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到 Agent CLI"))
}

fn run_child<T>(
    probe: &'static str,
    child: &mut Child,
    query: impl FnOnce(std::process::ChildStdin, &Receiver<Vec<u8>>, Instant) -> io::Result<T>,
) -> io::Result<T> {
    let deadline = Instant::now() + TIMEOUT;
    let mut input = child.stdin.take().ok_or_else(|| probe_pipe_error(probe))?;
    let output = child.stdout.take().ok_or_else(|| probe_pipe_error(probe))?;
    let lines = output_lines(probe, output)?;
    start(probe, &mut input, &lines, deadline)?;
    query(input, &lines, deadline)
}

fn output_lines(
    probe: &'static str,
    output: impl Read + Send + 'static,
) -> io::Result<Receiver<Vec<u8>>> {
    let (sender, lines) = mpsc::sync_channel(8);
    thread::Builder::new()
        .name("workbench-cli-probe-output".into())
        .spawn(move || {
            let mut reader = BufReader::new(output.take(OUTPUT_LIMIT));
            loop {
                let mut line = Vec::new();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if sender.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .map_err(|_| io::Error::other(format!("无法读取{probe}结果")))?;
    Ok(lines)
}

fn start(
    probe: &'static str,
    input: &mut impl Write,
    lines: &Receiver<Vec<u8>>,
    deadline: Instant,
) -> io::Result<()> {
    input
        .write_all(b"start\r\n")
        .and_then(|()| input.flush())
        .map_err(|_| probe_pipe_error(probe))?;
    loop {
        let line = receive(probe, lines, deadline)?;
        if std::str::from_utf8(&line).is_ok_and(|line| line.trim() == READY) {
            return Ok(());
        }
    }
}

fn request(
    probe: &'static str,
    mut input: impl Write,
    lines: &Receiver<Vec<u8>>,
    deadline: Instant,
    query: Value,
) -> io::Result<Value> {
    send(
        probe,
        &mut input,
        &json!({
            "id": 1,
            "method": "initialize",
            "params": {"clientInfo": {"name": awok_core::APP_NAME, "version": env!("CARGO_PKG_VERSION")}}
        }),
    )?;
    if reply(probe, lines, deadline, 1)?.get("result").is_none() {
        return Err(io::Error::other(format!("无法初始化{probe}")));
    }
    send(probe, &mut input, &json!({"method": "initialized"}))?;
    send(probe, &mut input, &query)?;
    reply(probe, lines, deadline, 2)
}

fn send(probe: &'static str, input: &mut impl Write, request: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *input, request).map_err(|_| probe_pipe_error(probe))?;
    input
        .write_all(b"\n")
        .and_then(|()| input.flush())
        .map_err(|_| probe_pipe_error(probe))
}

fn receive(
    probe: &'static str,
    lines: &Receiver<Vec<u8>>,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    let time_left = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| timeout_error(probe))?;
    lines.recv_timeout(time_left).map_err(|error| match error {
        RecvTimeoutError::Timeout => timeout_error(probe),
        RecvTimeoutError::Disconnected => io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("{probe}未返回有效结果"),
        ),
    })
}

fn reply(
    probe: &'static str,
    lines: &Receiver<Vec<u8>>,
    deadline: Instant,
    id: u64,
) -> io::Result<Value> {
    loop {
        let line = receive(probe, lines, deadline)?;
        if let Ok(response) = serde_json::from_slice::<Value>(&line)
            && response.get("id").and_then(Value::as_u64) == Some(id)
        {
            return Ok(response);
        }
    }
}

fn verify_thread(response: &Value, id: &str) -> io::Result<()> {
    if response
        .pointer("/result/thread/id")
        .and_then(Value::as_str)
        .is_some_and(|found| found.eq_ignore_ascii_case(id))
    {
        return Ok(());
    }
    if response.pointer("/error/code").and_then(Value::as_i64) == Some(-32601) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "此版本的 Codex CLI 不支持会话检查，请更新 Codex CLI",
        ));
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "目标 Codex 配置未能读取原会话，请检查登录状态和会话目录",
    ))
}

fn timeout_error(probe: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, format!("等待{probe}超时"))
}

fn probe_pipe_error(probe: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, format!("无法与{probe}进程通信"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01944141-a9e8-7b89-92fe-011231231234";

    #[test]
    fn probe_requests_metadata_for_the_exact_session() {
        let (sender, lines) = mpsc::channel();
        sender.send(format!("{READY}\r\n").into_bytes()).unwrap();
        sender.send(br#"{"id":1,"result":{}}"#.to_vec()).unwrap();
        sender.send(br#"{"method":"noise"}"#.to_vec()).unwrap();
        sender
            .send(serde_json::to_vec(&json!({"id":2,"result":{"thread":{"id":ID}}})).unwrap())
            .unwrap();
        let mut input = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(1);
        start("Codex 会话检查", &mut input, &lines, deadline).unwrap();
        let response = request(
            "Codex 会话检查",
            &mut input,
            &lines,
            deadline,
            json!({
                "id": 2,
                "method": "thread/read",
                "params": {"threadId": ID, "includeTurns": false}
            }),
        )
        .unwrap();
        verify_thread(&response, ID).unwrap();
        assert!(input.starts_with(b"start\r\n"));
        let requests = BufReader::new(&input[b"start\r\n".len()..])
            .lines()
            .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(requests[0]["method"], "initialize");
        assert_eq!(requests[1], json!({"method":"initialized"}));
        assert_eq!(
            requests[2],
            json!({"id":2,"method":"thread/read","params":{"threadId":ID,"includeTurns":false}})
        );
    }

    #[test]
    fn wrong_or_missing_threads_report_no_match_without_echoing_server_errors() {
        let wrong = json!({"result":{"thread":{"id":"other"}}});
        let missing = json!({"error":{"code":-32600,"message":"server detail"}});
        for response in [wrong, missing] {
            let error = verify_thread(&response, ID).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert!(!error.to_string().contains("server detail"));
        }
    }
}
