use std::io::Read;
use std::path::PathBuf;

use super::{RECORDING_AGENTS, journal};

const DEFAULT_LIMIT: usize = 20;
const DEFAULT_MAX_CHARS: usize = 12_000;

enum ParseOutcome<T> {
    Ready(T),
    Help(String),
    Version(String),
}

enum ContextCmd {
    Enable {
        project: Option<PathBuf>,
        agents: Vec<String>,
    },
    Capture {
        agent: String,
        project: Option<PathBuf>,
        if_enabled: bool,
    },
    History {
        project: Option<PathBuf>,
        from: Option<u64>,
        through: Option<u64>,
        limit: usize,
        json: bool,
    },
    Resume {
        project: Option<PathBuf>,
        from: Option<u64>,
        through: Option<u64>,
        limit: usize,
        max_chars: usize,
    },
}

pub fn run_from_env() -> i32 {
    let mut args = Vec::new();
    for raw in std::env::args_os().skip(1) {
        let Some(text) = raw.to_str() else {
            eprintln!("error: command-line arguments must be valid UTF-8");
            return 2;
        };
        args.push(text.to_owned());
    }
    run_args(&args)
}

pub fn run_args(args: &[String]) -> i32 {
    match parse_top_level(args) {
        Ok(ParseOutcome::Help(text)) | Ok(ParseOutcome::Version(text)) => {
            print!("{text}");
            0
        }
        Err(usage_error) => {
            eprintln!("error: {usage_error}");
            2
        }
        Ok(ParseOutcome::Ready(cmd)) => match execute(cmd) {
            Ok(Some(output)) => {
                println!("{output}");
                0
            }
            Ok(None) => 0,
            Err(error) => {
                eprintln!("project context: {error}");
                // Exit 1 reports a hook failure without the blocking meaning of exit 2.
                1
            }
        },
    }
}

fn execute(cmd: ContextCmd) -> Result<Option<String>, String> {
    match cmd {
        ContextCmd::Enable { project, agents } => {
            let directory = resolve_directory(project)?;
            let root = directory
                .canonicalize()
                .map_err(|err| format!("cannot resolve project directory: {err}"))?;
            if !root.is_dir() {
                return Err("project path must be a directory".into());
            }
            let agents = if agents.is_empty() {
                RECORDING_AGENTS
                    .iter()
                    .map(|agent| (*agent).to_owned())
                    .collect()
            } else {
                agents
            };
            let executable = std::env::current_exe()
                .map_err(|err| format!("cannot resolve recorder executable: {err}"))?;
            let paths = super::enable(&root, &executable, &agents)?;
            let display_root = super::process_compatible_path(root);
            let mut output = format!(
                "项目对话记录已启用：{}\n自动保存用户发言和每轮最终回复；上下文只在手动恢复时读取。\n",
                display_root.display()
            );
            for path in paths {
                let display_path = super::process_compatible_path(path);
                output.push_str(&format!("\n{}", display_path.display()));
            }
            if agents.iter().any(|agent| agent == "codex") {
                output.push_str(
                    "\n\nCodex：重新打开项目会话，并通过 /hooks 查看、信任新配置；用 $project-resume 手动恢复。",
                );
            }
            if agents.iter().any(|agent| agent == "claude") {
                output.push_str(
                    "\nClaude Code：重新打开项目会话并确认项目配置；用 /project-resume 手动恢复。",
                );
            }
            if agents.iter().any(|agent| agent == "agy") {
                output
                    .push_str("\n\nAntigravity CLI：重新启动 agy，并用 /hooks 查看项目采集配置。");
            }
            Ok(Some(output))
        }
        ContextCmd::Capture {
            agent,
            project,
            if_enabled,
        } => {
            let mut input = String::new();
            std::io::stdin()
                .read_to_string(&mut input)
                .map_err(|err| format!("cannot read hook input: {err}"))?;
            let input = input.strip_prefix('\u{feff}').unwrap_or(&input);
            let payload: serde_json::Value = serde_json::from_str(input)
                .map_err(|_| "hook input must be valid JSON".to_owned())?;
            if if_enabled {
                super::capture_if_enabled(&agent, &payload)?;
            } else {
                super::capture(project.as_deref(), &agent, &payload)?;
            }
            // Antigravity expects a JSON object response on stdout.
            Ok((agent == "agy").then(|| "{}".to_owned()))
        }
        ContextCmd::History {
            project,
            from,
            through,
            limit,
            json,
        } => {
            let directory = resolve_directory(project)?;
            let root = super::project_root(&directory)?;
            let records = journal::read(&root, from, through, limit)?;
            if json {
                let display_root = super::process_compatible_path(root);
                serde_json::to_string_pretty(&serde_json::json!({
                    "project": display_root,
                    "records": records,
                }))
                .map(Some)
                .map_err(|err| format!("cannot encode project history: {err}"))
            } else if records.is_empty() {
                Ok(Some("该项目暂无匹配的对话记录。".into()))
            } else {
                Ok(Some(journal::render_markdown(&records)))
            }
        }
        ContextCmd::Resume {
            project,
            from,
            through,
            limit,
            max_chars,
        } => {
            let directory = resolve_directory(project)?;
            let root = super::project_root(&directory)?;
            let records = journal::read(&root, from, through, limit)?;
            let cli_name = std::env::current_exe()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "agent-workbench-cli".to_owned());
            Ok(Some(super::resume_text(
                &root, &records, max_chars, &cli_name,
            )))
        }
    }
}

fn resolve_directory(project: Option<PathBuf>) -> Result<PathBuf, String> {
    match project {
        Some(path) => Ok(path),
        None => {
            std::env::current_dir().map_err(|err| format!("cannot read current directory: {err}"))
        }
    }
}

fn parse_top_level(args: &[String]) -> Result<ParseOutcome<ContextCmd>, String> {
    let Some(first) = args.first().map(String::as_str) else {
        return Ok(ParseOutcome::Help(top_help()));
    };
    match first {
        "-h" | "--help" | "help" => Ok(ParseOutcome::Help(top_help())),
        "-V" | "--version" => Ok(ParseOutcome::Version(format!(
            "agent-workbench-cli {}\n",
            env!("CARGO_PKG_VERSION")
        ))),
        "context" => parse_context(&args[1..]),
        other => Err(format!("unknown subcommand '{other}' (expected 'context')")),
    }
}

fn parse_context(args: &[String]) -> Result<ParseOutcome<ContextCmd>, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Ok(ParseOutcome::Help(context_help()));
    };
    match sub {
        "-h" | "--help" | "help" => Ok(ParseOutcome::Help(context_help())),
        "enable" => parse_enable(&args[1..]),
        "capture" => parse_capture(&args[1..]),
        "history" => parse_history_or_resume(&args[1..], false),
        "resume" => parse_history_or_resume(&args[1..], true),
        other => Err(format!(
            "unknown context subcommand '{other}' (expected: enable, capture, history, resume)"
        )),
    }
}

fn split_option(arg: &str) -> (&str, Option<&str>) {
    if arg.starts_with("--")
        && let Some((flag, value)) = arg.split_once('=')
    {
        return (flag, Some(value));
    }
    (arg, None)
}

fn take_value(
    args: &[String],
    index: &mut usize,
    flag: &str,
    inline: Option<&str>,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value.to_owned());
    }
    let next = *index + 1;
    let Some(value) = args.get(next) else {
        return Err(format!("{flag} requires a value"));
    };
    *index = next;
    Ok(value.clone())
}

fn parse_enable(args: &[String]) -> Result<ParseOutcome<ContextCmd>, String> {
    let mut project = None;
    let mut agents = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_option(&args[i]);
        match flag {
            "-h" | "--help" if inline.is_none() => return Ok(ParseOutcome::Help(enable_help())),
            "--project" => {
                let value = take_value(args, &mut i, "--project", inline)?;
                project = Some(PathBuf::from(value));
            }
            "--agent" => {
                let value = take_value(args, &mut i, "--agent", inline)?;
                if !RECORDING_AGENTS.contains(&value.as_str()) {
                    return Err(format!(
                        "invalid value '{value}' for --agent (expected: codex, claude, agy)"
                    ));
                }
                if !agents.contains(&value) {
                    agents.push(value);
                }
            }
            _ => {
                return Err(format!(
                    "unexpected argument '{}' for 'context enable'",
                    args[i]
                ));
            }
        }
        i += 1;
    }
    Ok(ParseOutcome::Ready(ContextCmd::Enable { project, agents }))
}

fn parse_capture(args: &[String]) -> Result<ParseOutcome<ContextCmd>, String> {
    let mut agent = None;
    let mut project = None;
    let mut if_enabled = false;
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_option(&args[i]);
        match flag {
            "-h" | "--help" if inline.is_none() => return Ok(ParseOutcome::Help(capture_help())),
            "--agent" => {
                let value = take_value(args, &mut i, "--agent", inline)?;
                if !RECORDING_AGENTS.contains(&value.as_str()) {
                    return Err(format!(
                        "invalid value '{value}' for --agent (expected: codex, claude, agy)"
                    ));
                }
                agent = Some(value);
            }
            "--project" => {
                let value = take_value(args, &mut i, "--project", inline)?;
                project = Some(PathBuf::from(value));
            }
            "--if-enabled" if inline.is_none() => {
                if_enabled = true;
            }
            _ => {
                return Err(format!(
                    "unexpected argument '{}' for 'context capture'",
                    args[i]
                ));
            }
        }
        i += 1;
    }
    if if_enabled && project.is_some() {
        return Err("--if-enabled cannot be used with --project".into());
    }
    let Some(agent) = agent else {
        return Err("missing required argument --agent <codex|claude|agy>".into());
    };
    Ok(ParseOutcome::Ready(ContextCmd::Capture {
        agent,
        project,
        if_enabled,
    }))
}

fn parse_history_or_resume(
    args: &[String],
    is_resume: bool,
) -> Result<ParseOutcome<ContextCmd>, String> {
    let mut project = None;
    let mut from = None;
    let mut through = None;
    let mut limit = DEFAULT_LIMIT;
    let mut json = false;
    let mut max_chars = DEFAULT_MAX_CHARS;
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_option(&args[i]);
        match flag {
            "-h" | "--help" if inline.is_none() => {
                return Ok(ParseOutcome::Help(if is_resume {
                    resume_help()
                } else {
                    history_help()
                }));
            }
            "--project" => {
                let value = take_value(args, &mut i, "--project", inline)?;
                project = Some(PathBuf::from(value));
            }
            "--from" => {
                let value = take_value(args, &mut i, "--from", inline)?;
                from = Some(parse_positive_u64(&value, "--from")?);
            }
            "--through" => {
                let value = take_value(args, &mut i, "--through", inline)?;
                through = Some(parse_positive_u64(&value, "--through")?);
            }
            "--limit" => {
                let value = take_value(args, &mut i, "--limit", inline)?;
                limit = parse_positive_usize(&value, "--limit")?;
            }
            "--json" if !is_resume && inline.is_none() => {
                json = true;
            }
            "--max-chars" if is_resume => {
                let value = take_value(args, &mut i, "--max-chars", inline)?;
                max_chars = parse_positive_usize(&value, "--max-chars")?;
            }
            _ => {
                let name = if is_resume { "resume" } else { "history" };
                return Err(format!(
                    "unexpected argument '{}' for 'context {name}'",
                    args[i]
                ));
            }
        }
        i += 1;
    }
    if matches!((from, through), (Some(start), Some(end)) if start > end) {
        return Err("--from must not exceed --through".into());
    }
    if is_resume {
        Ok(ParseOutcome::Ready(ContextCmd::Resume {
            project,
            from,
            through,
            limit,
            max_chars,
        }))
    } else {
        Ok(ParseOutcome::Ready(ContextCmd::History {
            project,
            from,
            through,
            limit,
            json,
        }))
    }
}

fn parse_positive_u64(value: &str, flag: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("{flag} must be a positive integer"))
}

fn parse_positive_usize(value: &str, flag: &str) -> Result<usize, String> {
    let num = parse_positive_u64(value, flag)?;
    usize::try_from(num).map_err(|_| format!("{flag} is too large"))
}

fn top_help() -> String {
    "Agent Workbench CLI — project conversation capture and manual resume\n\n\
     Usage:\n  agent-workbench-cli context <enable|capture|history|resume> [OPTIONS]\n\n\
     Options:\n  -h, --help       Print help\n  -V, --version    Print version\n"
        .to_owned()
}

fn context_help() -> String {
    "Manage project-local conversation history and hooks\n\n\
     Usage:\n  agent-workbench-cli context <COMMAND>\n\n\
     Commands:\n  enable   Install project-local hooks and recovery skills\n  \
     capture  Record a single hook event from stdin\n  \
     history  Print numbered conversation history\n  \
     resume   Print bounded context for manual resume\n"
        .to_owned()
}

fn enable_help() -> String {
    "Enable project-local conversation recording\n\n\
     Usage:\n  agent-workbench-cli context enable [OPTIONS]\n\n\
     Options:\n  --project <PATH>  Project root (default: cwd)\n  \
     --agent <AGENT>   Agent to configure: codex, claude, agy (repeatable; default: all)\n"
        .to_owned()
}

fn capture_help() -> String {
    "Capture one hook payload from stdin\n\n\
     Usage:\n  agent-workbench-cli context capture --agent <AGENT> [--project <PATH> | --if-enabled]\n"
        .to_owned()
}

fn history_help() -> String {
    "Read project conversation history\n\n\
     Usage:\n  agent-workbench-cli context history [--project <PATH>] [--from N] [--through N] [--limit N] [--json]\n"
        .to_owned()
}

fn resume_help() -> String {
    "Render bounded recent project context for manual resume\n\n\
     Usage:\n  agent-workbench-cli context resume [--project <PATH>] [--from N] [--through N] [--limit N] [--max-chars N]\n"
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_s(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn rejects_invalid_flags_ranges_and_mutually_exclusive_capture_options() {
        assert!(parse_top_level(&vec_s(&["context", "history", "--from", "0"])).is_err());
        assert!(
            parse_top_level(&vec_s(&[
                "context",
                "history",
                "--from",
                "5",
                "--through",
                "3"
            ]))
            .is_err()
        );
        assert!(parse_top_level(&vec_s(&["context", "resume", "--max-chars", "bad"])).is_err());
        assert!(
            parse_top_level(&vec_s(&[
                "context",
                "capture",
                "--agent",
                "codex",
                "--if-enabled",
                "--project",
                "C:\\proj"
            ]))
            .is_err()
        );
        assert!(parse_top_level(&vec_s(&["context", "capture"])).is_err());
        assert!(parse_top_level(&vec_s(&["context", "enable", "--agent", "unknown"])).is_err());
    }

    #[test]
    fn parses_valid_commands_and_help() {
        assert!(matches!(
            parse_top_level(&vec_s(&["--help"])).unwrap(),
            ParseOutcome::Help(_)
        ));
        assert!(matches!(
            parse_top_level(&vec_s(&["context", "enable", "--agent", "agy"])).unwrap(),
            ParseOutcome::Ready(ContextCmd::Enable { agents, .. }) if agents == ["agy"]
        ));
        assert!(matches!(
            parse_top_level(&vec_s(&[
                "context",
                "history",
                "--from=2",
                "--through=5",
                "--limit=10",
                "--json"
            ]))
            .unwrap(),
            ParseOutcome::Ready(ContextCmd::History {
                from: Some(2),
                through: Some(5),
                limit: 10,
                json: true,
                ..
            })
        ));
        assert!(parse_top_level(&vec_s(&["context", "history", "--json=true"])).is_err());
        assert!(
            parse_top_level(&vec_s(&[
                "context",
                "capture",
                "--agent=codex",
                "--if-enabled=1"
            ]))
            .is_err()
        );
    }

    #[test]
    fn run_args_returns_exit_code_2_for_usage_errors() {
        assert_eq!(run_args(&vec_s(&["bogus"])), 2);
        assert_eq!(run_args(&vec_s(&["--version"])), 0);
    }
}
