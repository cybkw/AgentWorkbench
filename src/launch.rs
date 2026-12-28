use std::env;
use std::ffi::{OsStr, OsString};
use std::fmt::Write;
use std::io;
use std::path::{Path, PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD};

use crate::agent_status::Agent;
use crate::conpty::CodexHome;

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
    pub codex_home: CodexHome,
}

#[derive(Debug)]
pub struct ResumeSession {
    agent: Agent,
    option: &'static str,
    id: String,
    codex_home: Option<PathBuf>,
    default_profile: bool,
    resolved_program: Option<PathBuf>,
}

impl ResumeSession {
    pub fn from_history(agent: &str, id: &str) -> Option<Self> {
        let (agent, option) = match agent {
            "codex" => (Agent::Codex, "resume"),
            "claude" => (Agent::Claude, "--resume"),
            "agy" => (Agent::Antigravity, "--conversation"),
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
            agent,
            option,
            id: id.to_owned(),
            codex_home: None,
            default_profile: false,
            resolved_program: None,
        })
    }

    pub fn into_fork(mut self, codex_home: PathBuf) -> Option<Self> {
        if self.agent != Agent::Codex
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
        (self.option == "fork").then_some((self.codex_home.as_deref()?, &self.id))
    }

    pub fn restore_profile(&mut self, home: Option<&Path>) -> bool {
        let Some(home) = home else {
            self.default_profile = self.agent == Agent::Codex;
            return true;
        };
        if self.agent != Agent::Codex
            || !agent_accounts(Agent::Codex).iter().any(|a| {
                a.config_dir
                    .as_deref()
                    .is_some_and(|p| crate::projects::same_path(p, home))
            })
        {
            return false;
        }
        self.codex_home = Some(home.to_owned());
        true
    }

    pub fn profile(&self) -> Option<&Path> {
        self.codex_home.as_deref()
    }

    pub fn set_checked_program(&mut self, program: PathBuf) {
        self.resolved_program = Some(program);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAccount {
    pub id: String,
    pub label: String,
    pub path_hint: String,
    pub tag: Option<String>,
    pub badge: Option<String>,
    pub config_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionAccount {
    pub label: String,
    pub tag: String,
    pub badge: String,
}

fn strip_codex_account_prefix(name: &str) -> Option<&str> {
    const PREFIX: &str = ".codex-account-";
    if name.len() > PREFIX.len()
        && name.is_char_boundary(PREFIX.len())
        && name[..PREFIX.len()].eq_ignore_ascii_case(PREFIX)
    {
        Some(&name[PREFIX.len()..])
    } else {
        None
    }
}

impl SessionAccount {
    pub fn from_codex_home(codex_home: &Path) -> Self {
        let dir_name = codex_home
            .file_name()
            .and_then(OsStr::to_str)
            .filter(|name| !name.is_empty());
        if let Some(suffix) = dir_name.and_then(strip_codex_account_prefix) {
            return Self {
                label: format!("账号 {}", suffix.to_uppercase()),
                tag: format!("account-{suffix}"),
                badge: account_badge(suffix),
            };
        }
        let fallback = dir_name
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| codex_home.display().to_string());
        Self {
            badge: account_badge(&fallback),
            label: fallback.clone(),
            tag: fallback,
        }
    }
}

fn account_badge(raw: &str) -> String {
    raw.chars()
        .find(|ch| ch.is_alphanumeric())
        .or_else(|| raw.chars().next())
        .map(|ch| ch.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".into())
}

pub fn agent_command_candidates(agent: Agent) -> &'static [&'static str] {
    match agent {
        Agent::Codex => &["codex"],
        Agent::Claude => &["claude", "claude-code"],
        Agent::Antigravity => &["agy", "antigravity-cli"],
        Agent::OpenCode => &["opencode"],
        Agent::Kimi => &["kimi", "kimi-code"],
    }
}

fn full_access_flag(agent: Agent) -> &'static str {
    match agent {
        Agent::Codex => "--dangerously-bypass-approvals-and-sandbox",
        Agent::Claude | Agent::Antigravity => "--dangerously-skip-permissions",
        Agent::OpenCode | Agent::Kimi => "--auto",
    }
}

pub fn detect_installed_agents() -> Vec<Agent> {
    detect_installed_agents_in_path(env::var_os("PATH").as_deref())
}

fn detect_installed_agents_in_path(path: Option<&OsStr>) -> Vec<Agent> {
    Agent::ALL
        .into_iter()
        .filter(|&agent| find_application_on_path(path, agent_command_candidates(agent)).is_some())
        .collect()
}

pub(crate) fn find_application_on_path(
    path: Option<&OsStr>,
    candidates: &[&str],
) -> Option<PathBuf> {
    let path = path?;
    let dirs = env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .collect::<Vec<_>>();
    candidates.iter().find_map(|command| {
        dirs.iter().find_map(|dir| {
            [".exe", ".cmd", ".bat", ".com"]
                .into_iter()
                .map(|ext| dir.join(format!("{command}{ext}")))
                .find(|program| program.is_file())
        })
    })
}

fn resolve_agent_program(candidates: &[&str]) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let extensions = env::var("PATHEXT").ok()?;
    let extensions = extensions
        .split(';')
        .filter(|ext| !ext.is_empty())
        .collect::<Vec<_>>();
    if extensions.iter().any(|ext| {
        !ext.strip_prefix('.').is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
        })
    }) {
        return None;
    }
    let dirs = env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect::<Vec<_>>();
    // Relative PATH entries are interpreted by the child PowerShell in its own directory.
    if dirs.iter().any(|dir| !dir.is_absolute()) {
        return None;
    }
    for name in candidates {
        for dir in &dirs {
            for ext in &extensions {
                let path = dir.join(format!("{name}{ext}"));
                if path.is_file() {
                    return Some(path);
                }
            }
            if dir.join(name).is_file() {
                return None;
            }
        }
    }
    None
}

pub fn agent_direct_command(agent: Agent) -> Option<(PathBuf, Vec<OsString>)> {
    let program = resolve_agent_program(agent_command_candidates(agent))?;
    Some((program, vec![full_access_flag(agent).into()]))
}

impl ResumeSession {
    pub fn direct_command(&self) -> Option<(PathBuf, Vec<OsString>)> {
        // Fork uses the installation already verified against the other account.
        if self.fork_target().is_some() {
            return None;
        }
        let program = resolve_agent_program(&agent_command_candidates(self.agent)[..1])?;
        Some((
            program,
            vec![
                self.option.into(),
                self.id.clone().into(),
                full_access_flag(self.agent).into(),
            ],
        ))
    }
}

pub fn agent_accounts(agent: Agent) -> Vec<AgentAccount> {
    let user_home = env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute());
    agent_accounts_in_home(agent, user_home.as_deref())
}

fn agent_accounts_in_home(agent: Agent, user_home: Option<&Path>) -> Vec<AgentAccount> {
    match agent {
        Agent::Codex => {
            let Some(user_home) = user_home else {
                return Vec::new();
            };
            let named = codex_named_accounts_in_home(user_home);
            if named.is_empty() {
                return Vec::new();
            }
            let mut accounts = Vec::with_capacity(named.len() + 1);
            accounts.push(AgentAccount {
                id: "default".into(),
                label: "默认账号".into(),
                path_hint: "~/.codex".into(),
                tag: None,
                badge: None,
                config_dir: None,
            });
            for (suffix, path) in named {
                let meta = SessionAccount::from_codex_home(&path);
                let dir_name = path
                    .file_name()
                    .and_then(OsStr::to_str)
                    .map(|name| format!("~/{name}"))
                    .unwrap_or_else(|| path.display().to_string());
                accounts.push(AgentAccount {
                    id: format!("account-{suffix}"),
                    label: meta.label,
                    path_hint: dir_name,
                    tag: Some(meta.tag),
                    badge: Some(meta.badge),
                    config_dir: Some(path),
                });
            }
            accounts
        }
        Agent::Claude | Agent::Antigravity | Agent::OpenCode | Agent::Kimi => Vec::new(),
    }
}

fn codex_named_accounts_in_home(user_home: &Path) -> Vec<(String, PathBuf)> {
    let mut accounts = std::fs::read_dir(user_home)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let suffix = strip_codex_account_prefix(name)?;
            let path = entry.path();
            path.is_dir().then(|| (suffix.to_owned(), path))
        })
        .collect::<Vec<_>>();
    accounts.sort_by(|left, right| {
        left.0
            .to_ascii_lowercase()
            .cmp(&right.0.to_ascii_lowercase())
            .then_with(|| left.0.cmp(&right.0))
    });
    accounts
}

pub fn codex_accounts() -> Vec<(String, PathBuf)> {
    let Some(user_home) = env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
    else {
        return Vec::new();
    };
    codex_named_accounts_in_home(&user_home)
        .into_iter()
        .map(|(suffix, path)| {
            let name = path
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or_default()
                .to_owned();
            (format!("账号 {}（{name}）", suffix.to_uppercase()), path)
        })
        .collect()
}

pub fn powershell(resume: Option<ResumeSession>) -> io::Result<Launch> {
    let mut script = PROMPT_SETUP.to_owned();
    let mut selected_home = CodexHome::Inherit;
    if let Some(ResumeSession {
        agent,
        option,
        id,
        codex_home,
        default_profile,
        resolved_program,
    }) = resume
    {
        selected_home = codex_home.map_or(
            if default_profile {
                CodexHome::Default
            } else {
                CodexHome::Inherit
            },
            CodexHome::Custom,
        );
        let permission_flag = full_access_flag(agent);
        if let Some(program) = resolved_program {
            // Fork with the same installation that verified this profile and thread.
            let program = program
                .to_str()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Codex 程序路径无效"))?;
            let literal = awok_core::win_quote::powershell_single_quote_escape(program);
            writeln!(
                script,
                "\n& '{literal}' '{option}' '{id}' {permission_flag}"
            )
            .expect("write to PowerShell script string");
        } else {
            // Prefer native and npm .cmd entry points when PowerShell script execution is restricted.
            // Both the command/options and the UUID have been restricted above.
            let executable = agent_command_candidates(agent)[0];
            writeln!(script, "\n$workbenchCli = Get-Command '{executable}' -CommandType Application -TotalCount 1 -ErrorAction SilentlyContinue\n& $(if ($workbenchCli) {{ $workbenchCli.Source }} else {{ '{executable}' }}) '{option}' '{id}' {permission_flag}")
                .expect("write to PowerShell script string");
        }
    }
    powershell_launch(&script, selected_home)
}

fn agent_environment(agent: Agent, home: Option<PathBuf>) -> CodexHome {
    if agent == Agent::Codex {
        home.map_or(CodexHome::Default, CodexHome::Custom)
    } else {
        CodexHome::Inherit
    }
}

/// Use the same absolute executable and privilege level for direct ConPTY
/// and the PowerShell fallback (e.g. a .cmd under Program Files (x86)).
pub fn mobile_agent_launch(
    agent: Agent,
    program: &Path,
    home: Option<PathBuf>,
    full_access: bool,
) -> io::Result<(Launch, Vec<OsString>)> {
    let program = program
        .to_str()
        .ok_or_else(|| io::Error::other("Agent 路径无效"))?;
    let literal = awok_core::win_quote::powershell_single_quote_escape(program);
    let mut script = format!("{PROMPT_SETUP}\n& '{literal}'");
    let mut args = Vec::new();
    if full_access {
        let flag = full_access_flag(agent);
        script.push(' ');
        script.push_str(flag);
        args.push(flag.into());
    }
    let launch = powershell_launch(&script, agent_environment(agent, home))?;
    Ok((launch, args))
}

pub fn powershell_for_agent(agent: Agent, codex_home: Option<PathBuf>) -> io::Result<Launch> {
    let candidates = agent_command_candidates(agent);
    let permission_flag = full_access_flag(agent);
    let mut script = PROMPT_SETUP.to_owned();
    for candidate in candidates {
        writeln!(
            script,
            "if (-not $workbenchCli) {{ $workbenchCli = Get-Command '{candidate}' -CommandType Application -TotalCount 1 -ErrorAction SilentlyContinue }}"
        )
        .expect("write to PowerShell script string");
    }
    writeln!(
        script,
        "if ($workbenchCli) {{\n    & $workbenchCli.Source {permission_flag}\n}} else {{\n    Write-Host '{AGENT_LAUNCH_FAILED}'\n    Write-Host '未找到 {} 命令，请先确认已安装并加入 PATH。'\n}}",
        agent.label(),
    )
    .expect("write to PowerShell script string");
    powershell_launch(&script, agent_environment(agent, codex_home))
}

fn powershell_launch(script: &str, codex_home: CodexHome) -> io::Result<Launch> {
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
        assert_eq!(startup_script(&launch), PROMPT_SETUP);
    }

    #[test]
    fn historical_resume_launches_the_exact_supported_session() {
        for (agent, option, permission_flag) in [
            (
                "codex",
                "resume",
                "--dangerously-bypass-approvals-and-sandbox",
            ),
            ("claude", "--resume", "--dangerously-skip-permissions"),
            ("agy", "--conversation", "--dangerously-skip-permissions"),
        ] {
            let launch = powershell(ResumeSession::from_history(agent, ID)).unwrap();
            let script = startup_script(&launch);
            assert!(script.starts_with(PROMPT_SETUP));
            assert!(script.contains(&format!("Get-Command '{agent}' -CommandType Application")));
            assert!(script.ends_with(&format!(" '{option}' '{ID}' {permission_flag}\n")));
            assert_eq!(launch.codex_home, CodexHome::Inherit);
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
            startup_script(&launch).ends_with(&format!(
                "& 'F:\\Agent''s CLI\\codex.cmd' 'fork' '{ID}' --dangerously-bypass-approvals-and-sandbox\n"
            ))
        );
        assert_eq!(launch.codex_home, CodexHome::Custom(home.clone()));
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
    fn historical_fork_escapes_unicode_curly_single_quotes_in_program_path() {
        let home = PathBuf::from(r"F:\Codex 账号 B");
        let mut fork = ResumeSession::from_history("codex", ID)
            .unwrap()
            .into_fork(home)
            .unwrap();
        fork.set_checked_program(PathBuf::from("F:\\Agent\u{2019}s CLI\\codex.cmd"));
        let launch = powershell(Some(fork)).unwrap();
        assert!(startup_script(&launch).ends_with(&format!(
            "& 'F:\\Agent\u{2019}\u{2019}s CLI\\codex.cmd' 'fork' '{ID}' --dangerously-bypass-approvals-and-sandbox\n"
        )));
        assert_eq!(
            awok_core::win_quote::powershell_single_quote_escape(
                "a'b\u{2018}c\u{2019}d\u{201A}e\u{201B}f",
            ),
            "a''b\u{2018}\u{2018}c\u{2019}\u{2019}d\u{201A}\u{201A}e\u{201B}\u{201B}f"
        );
    }

    #[test]
    fn mobile_agent_uses_only_the_checked_program_and_desktop_approved_flags() {
        let program = PathBuf::from(r"C:\Agent's CLI\codex.cmd");
        for agent in Agent::ALL {
            for full_access in [false, true] {
                let (shell, args) =
                    mobile_agent_launch(agent, &program, None, full_access).unwrap();
                let script = startup_script(&shell);
                assert!(script.contains(r"& 'C:\Agent''s CLI\codex.cmd'"));
                assert!(!script.contains("Get-Command"));
                assert_eq!(script.contains("--"), full_access);
                if full_access {
                    assert_eq!(args, [OsString::from(full_access_flag(agent))]);
                    assert!(script.contains(full_access_flag(agent)));
                } else {
                    assert!(args.is_empty());
                }
            }
        }
    }

    #[test]
    fn starts_all_agents_with_ordered_application_candidates_and_an_open_shell() {
        let home = PathBuf::from(r"F:\Codex 账号 B");
        for (agent, commands, permission_flag) in [
            (
                Agent::Antigravity,
                &["agy", "antigravity-cli"][..],
                "--dangerously-skip-permissions",
            ),
            (
                Agent::Codex,
                &["codex"][..],
                "--dangerously-bypass-approvals-and-sandbox",
            ),
            (
                Agent::Claude,
                &["claude", "claude-code"][..],
                "--dangerously-skip-permissions",
            ),
            (Agent::OpenCode, &["opencode"][..], "--auto"),
            (Agent::Kimi, &["kimi", "kimi-code"][..], "--auto"),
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
                        .strip_suffix("' -CommandType Application -TotalCount 1 -ErrorAction SilentlyContinue }")
                        .unwrap()
                })
                .collect::<Vec<_>>();
            assert_eq!(actual, commands);
            assert!(script.lines().any(|line| {
                line.trim() == format!("& $workbenchCli.Source {permission_flag}")
            }));
            assert!(script.contains(AGENT_LAUNCH_FAILED));
            assert!(script.contains(&format!("未找到 {} 命令", agent.label())));
            assert_eq!(
                launch.codex_home,
                if agent == Agent::Codex {
                    CodexHome::Custom(home.clone())
                } else {
                    CodexHome::Inherit
                }
            );
        }
        let default_codex = powershell_for_agent(Agent::Codex, None).unwrap();
        assert_eq!(default_codex.codex_home, CodexHome::Default);
    }

    #[test]
    fn detects_only_installed_agents_in_canonical_order() {
        let root =
            env::temp_dir().join(format!("agent-workbench-detect-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir_a = root.join("bin-a");
        let dir_b = root.join("bin-b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::write(dir_a.join("codex.cmd"), "").unwrap();
        std::fs::write(dir_b.join("agy.exe"), "").unwrap();
        std::fs::write(dir_b.join("kimi-code.bat"), "").unwrap();
        // .ps1 alone is not matched by Get-Command -CommandType Application
        std::fs::write(dir_a.join("opencode.ps1"), "").unwrap();

        assert!(detect_installed_agents_in_path(None).is_empty());
        assert!(detect_installed_agents_in_path(Some(OsStr::new(""))).is_empty());
        assert!(detect_installed_agents_in_path(Some(OsStr::new("."))).is_empty());

        let joined = env::join_paths([Path::new("."), dir_a.as_path(), dir_b.as_path()]).unwrap();
        let found = detect_installed_agents_in_path(Some(joined.as_os_str()));
        assert_eq!(found, vec![Agent::Antigravity, Agent::Codex, Agent::Kimi]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discovers_codex_accounts_with_default_first_and_extracts_session_account() {
        let root = env::temp_dir().join(format!(
            "agent-workbench-detect-accounts-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        // Without any .codex-account-* directory, no multi-account menu is required.
        assert!(agent_accounts_in_home(Agent::Codex, Some(&root)).is_empty());

        let acc_b = root.join(".Codex-Account-b");
        let acc_a = root.join(".codex-account-a");
        let acc_cjk = root.join(".codex-account-工作");
        std::fs::create_dir_all(&acc_b).unwrap();
        std::fs::create_dir_all(&acc_a).unwrap();
        std::fs::create_dir_all(&acc_cjk).unwrap();
        // Non-directory files are ignored.
        std::fs::write(root.join(".codex-account-file"), "").unwrap();

        let accounts = agent_accounts_in_home(Agent::Codex, Some(&root));
        assert_eq!(accounts.len(), 4);
        assert_eq!(accounts[0].id, "default");
        assert_eq!(accounts[0].label, "默认账号");
        assert_eq!(accounts[0].path_hint, "~/.codex");
        assert_eq!(accounts[0].tag, None);
        assert_eq!(accounts[0].badge, None);
        assert_eq!(accounts[0].config_dir, None);

        assert_eq!(accounts[1].id, "account-a");
        assert_eq!(accounts[1].label, "账号 A");
        assert_eq!(accounts[1].path_hint, "~/.codex-account-a");
        assert_eq!(accounts[1].tag.as_deref(), Some("account-a"));
        assert_eq!(accounts[1].badge.as_deref(), Some("A"));
        assert_eq!(accounts[1].config_dir.as_deref(), Some(acc_a.as_path()));

        assert_eq!(accounts[2].id, "account-b");
        assert_eq!(accounts[2].label, "账号 B");
        assert_eq!(accounts[2].tag.as_deref(), Some("account-b"));
        assert_eq!(accounts[2].badge.as_deref(), Some("B"));
        assert_eq!(accounts[2].config_dir.as_deref(), Some(acc_b.as_path()));

        assert_eq!(accounts[3].id, "account-工作");
        assert_eq!(accounts[3].badge.as_deref(), Some("工"));
        assert_eq!(accounts[3].tag.as_deref(), Some("account-工作"));

        // Other agents currently return empty without failing.
        assert!(agent_accounts_in_home(Agent::Claude, Some(&root)).is_empty());

        let custom = SessionAccount::from_codex_home(Path::new(r"F:\Codex-Work"));
        assert_eq!(custom.tag, "Codex-Work");
        assert_eq!(custom.badge, "C");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn find_application_on_path_prefers_cmd_over_bat_and_preserves_dotted_names() {
        let root = std::env::temp_dir().join(format!(
            "awok-find-app-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let dir_b = root.join("b");
        std::fs::create_dir_all(&dir_b).unwrap();
        let bat = root.join("codex.bat");
        let cmd = root.join("codex.cmd");
        let exe_later_dir = dir_b.join("codex.exe");
        let secondary = root.join("antigravity-cli.exe");
        let primary_later_dir = dir_b.join("agy.cmd");
        let dotted = root.join("my.tool.cmd");
        std::fs::write(&bat, "").unwrap();
        std::fs::write(&cmd, "").unwrap();
        std::fs::write(&exe_later_dir, "").unwrap();
        std::fs::write(&secondary, "").unwrap();
        std::fs::write(&primary_later_dir, "").unwrap();
        std::fs::write(&dotted, "").unwrap();

        let path = env::join_paths([Path::new("relative-ignored"), &root, &dir_b]).unwrap();
        // Earlier PATH directory wins over later directory even if later has .exe; within a dir .cmd beats .bat.
        assert_eq!(find_application_on_path(Some(&path), &["codex"]), Some(cmd));
        // Primary candidate beats secondary candidate across PATH directories.
        assert_eq!(
            find_application_on_path(Some(&path), &["agy", "antigravity-cli"]),
            Some(primary_later_dir)
        );
        assert_eq!(
            find_application_on_path(Some(&path), &["my.tool"]),
            Some(dotted)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
