use std::env;
use std::ffi::OsString;
use std::fmt::Write;
use std::io;
use std::path::{Path, PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD};

use crate::agent_status::Agent;

pub const AGENT_LAUNCH_FAILED: &str = "[AWB_AGENT_LAUNCH_FAILED]";

const PROMPT_SETUP: &str = r#"
$global:AgentWorkbenchOriginalPrompt = $function:prompt
function global:prompt {
    $location = $ExecutionContext.SessionState.Path.CurrentLocation
    if ($location.Provider.Name -eq 'FileSystem') {
        $escape = [string][char]27
        $cwd = $escape + ']9;9;' + $location.ProviderPath + $escape + '\'
        $cwd + (& $global:AgentWorkbenchOriginalPrompt)
    } else {
        & $global:AgentWorkbenchOriginalPrompt
    }
}
"#;

pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub codex_home: Option<PathBuf>,
}

#[derive(Debug)]
pub struct ResumeSession {
    executable: &'static str,
    option: &'static str,
    id: String,
    codex_home: Option<PathBuf>,
    resolved_program: Option<PathBuf>,
}

impl ResumeSession {
    pub fn from_history(agent: &str, id: &str) -> Option<Self> {
        let (executable, option) = match agent {
            "codex" => ("codex", "resume"),
            "claude" => ("claude", "--resume"),
            "agy" => ("agy", "--conversation"),
            _ => return None,
        };
        // Hook records carry UUIDs. Names can select a different session or open a picker.
        let valid = id.len() == 36
            && id.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            });
        valid.then(|| Self {
            executable,
            option,
            id: id.to_owned(),
            codex_home: None,
            resolved_program: None,
        })
    }

    pub fn into_fork(mut self, codex_home: PathBuf) -> Option<Self> {
        if self.executable != "codex"
            || !codex_home.is_absolute()
            || codex_home.to_string_lossy().chars().any(char::is_control)
        {
            return None;
        }
        self.option = "fork";
        self.codex_home = Some(codex_home);
        Some(self)
    }

    pub fn fork_target(&self) -> Option<(&Path, &str)> {
        Some((self.codex_home.as_deref()?, &self.id))
    }

    pub fn set_checked_program(&mut self, program: PathBuf) {
        self.resolved_program = Some(program);
    }
}

pub fn codex_accounts() -> Vec<(String, PathBuf)> {
    let Some(user_home) = env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
    else {
        return Vec::new();
    };
    let mut accounts = std::fs::read_dir(user_home)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let suffix = name.strip_prefix(".codex-account-")?;
            let path = entry.path();
            (!suffix.is_empty() && path.is_dir())
                .then(|| (format!("账号 {}（{name}）", suffix.to_uppercase()), path))
        })
        .collect::<Vec<_>>();
    accounts.sort_by(|left, right| left.0.cmp(&right.0));
    accounts
}

pub fn powershell(resume: Option<ResumeSession>) -> io::Result<Launch> {
    let mut script = PROMPT_SETUP.to_owned();
    let mut selected_home = None;
    if let Some(ResumeSession {
        executable,
        option,
        id,
        codex_home,
        resolved_program,
    }) = resume
    {
        selected_home = codex_home;
        if let Some(program) = resolved_program {
            // Fork with the same installation that verified this profile and thread.
            let literal = program
                .to_str()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Codex 程序路径无效"))?
                .replace('\'', "''");
            writeln!(script, "\n& '{literal}' '{option}' '{id}'")
                .expect("write to PowerShell script string");
        } else {
            // Prefer native and npm .cmd entry points when PowerShell script execution is restricted.
            // Both the command/options and the UUID have been restricted above.
            writeln!(script, "\n$workbenchCli = Get-Command '{executable}' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1\n& $(if ($workbenchCli) {{ $workbenchCli.Source }} else {{ '{executable}' }}) '{option}' '{id}'")
                .expect("write to PowerShell script string");
        }
    }
    powershell_launch(&script, selected_home)
}

pub fn powershell_for_agent(agent: Agent, codex_home: Option<PathBuf>) -> io::Result<Launch> {
    let candidates: &[&str] = match agent {
        Agent::Codex => &["codex"],
        Agent::Claude => &["claude", "claude-code"],
        Agent::Antigravity => &["agy", "antigravity-cli"],
        Agent::OpenCode => &["opencode"],
        Agent::Kimi => &["kimi", "kimi-code"],
    };
    let mut script = PROMPT_SETUP.to_owned();
    for candidate in candidates {
        writeln!(
            script,
            "if (-not $workbenchCli) {{ $workbenchCli = Get-Command '{candidate}' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1 }}"
        )
        .expect("write to PowerShell script string");
    }
    writeln!(
        script,
        "if ($workbenchCli) {{\n    & $workbenchCli.Source\n}} else {{\n    Write-Host '{AGENT_LAUNCH_FAILED}'\n    Write-Host '未找到 {} 命令，请先确认已安装并加入 PATH。'\n}}",
        agent.label(),
    )
    .expect("write to PowerShell script string");
    powershell_launch(&script, codex_home.filter(|_| agent == Agent::Codex))
}

fn powershell_launch(script: &str, codex_home: Option<PathBuf>) -> io::Result<Launch> {
    let program = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| root.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .filter(|program| program.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到 Windows PowerShell"))?;
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    Ok(Launch {
        program,
        args: vec![
            "-NoLogo".into(),
            "-NoProfile".into(),
            "-NoExit".into(),
            "-EncodedCommand".into(),
            encoded.into(),
        ],
        codex_home,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "01944141-a9e8-7b89-92fe-011231231234";

    fn startup_script(launch: &Launch) -> String {
        let script = STANDARD
            .decode(launch.args.last().unwrap().to_str().unwrap())
            .unwrap();
        let (chunks, remainder) = script.as_chunks::<2>();
        assert!(remainder.is_empty());
        let wide = chunks
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>();
        String::from_utf16(&wide).unwrap()
    }

    #[test]
    fn resolves_windows_powershell_with_interactive_prompt_tracking() {
        let launch = powershell(None).unwrap();
        assert!(launch.program.is_absolute());
        assert_eq!(launch.program.file_name().unwrap(), "powershell.exe");
        assert!(launch.args.contains(&OsString::from("-NoExit")));
    }

    #[test]
    fn historical_resume_launches_the_exact_supported_session() {
        for (agent, option) in [
            ("codex", "resume"),
            ("claude", "--resume"),
            ("agy", "--conversation"),
        ] {
            let launch = powershell(ResumeSession::from_history(agent, ID)).unwrap();
            let script = startup_script(&launch);
            assert!(script.starts_with(PROMPT_SETUP));
            assert!(script.contains(&format!("Get-Command '{agent}' -CommandType Application")));
            assert!(script.ends_with(&format!(" '{option}' '{ID}'\n")));
            assert!(launch.codex_home.is_none());
        }
        for id in [
            "--last",
            "old-title",
            "abc'; exit",
            "01944141-a9e8-7b89-92fe-01123123123x",
        ] {
            assert!(ResumeSession::from_history("codex", id).is_none());
            assert!(ResumeSession::from_history("claude", id).is_none());
            assert!(ResumeSession::from_history("agy", id).is_none());
        }
        assert!(ResumeSession::from_history("unknown", ID).is_none());
    }

    #[test]
    fn historical_fork_uses_the_selected_codex_home_and_original_id() {
        let home = PathBuf::from(r"F:\Codex 账号 B");
        let mut fork = ResumeSession::from_history("codex", ID)
            .unwrap()
            .into_fork(home.clone())
            .unwrap();
        assert_eq!(fork.fork_target(), Some((home.as_path(), ID)));
        fork.set_checked_program(PathBuf::from(r"F:\Agent's CLI\codex.cmd"));
        let launch = powershell(Some(fork)).unwrap();
        assert!(
            startup_script(&launch)
                .ends_with(&format!("& 'F:\\Agent''s CLI\\codex.cmd' 'fork' '{ID}'\n"))
        );
        assert_eq!(launch.codex_home, Some(home.clone()));
        assert!(
            ResumeSession::from_history("claude", ID)
                .unwrap()
                .into_fork(home)
                .is_none()
        );
        assert!(
            ResumeSession::from_history("codex", ID)
                .unwrap()
                .into_fork("relative".into())
                .is_none()
        );
    }

    #[test]
    fn starts_all_agents_with_ordered_application_candidates_and_an_open_shell() {
        let home = PathBuf::from(r"F:\Codex 账号 B");
        for (agent, commands) in [
            (Agent::Antigravity, &["agy", "antigravity-cli"][..]),
            (Agent::Codex, &["codex"][..]),
            (Agent::Claude, &["claude", "claude-code"][..]),
            (Agent::OpenCode, &["opencode"][..]),
            (Agent::Kimi, &["kimi", "kimi-code"][..]),
        ] {
            let launch = powershell_for_agent(agent, Some(home.clone())).unwrap();
            let script = startup_script(&launch);
            assert!(launch.args.contains(&OsString::from("-NoExit")));
            assert!(script.starts_with(PROMPT_SETUP));
            let actual = script
                .lines()
                .filter_map(|line| line.split_once("Get-Command '"))
                .map(|(_, command)| {
                    command
                        .strip_suffix("' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1 }")
                        .unwrap()
                })
                .collect::<Vec<_>>();
            assert_eq!(actual, commands);
            assert!(script.contains("& $workbenchCli.Source"));
            assert!(script.contains(AGENT_LAUNCH_FAILED));
            assert!(script.contains(&format!("未找到 {} 命令", agent.label())));
            assert_eq!(
                launch.codex_home.as_ref(),
                (agent == Agent::Codex).then_some(&home)
            );
        }
    }
}
