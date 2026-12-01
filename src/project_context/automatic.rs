use std::path::{Path, PathBuf};

/// Install project-local capture for all supported agents without ever treating
/// a home directory or volume root as a project.
pub fn auto_enable(cwd: &Path, executable: &Path) -> Result<PathBuf, String> {
    let cwd = cwd
        .canonicalize()
        .map_err(|error| format!("无法解析项目目录：{error}"))?;
    validate_directory(&cwd)?;
    let root = super::resolve_root(&cwd, true)?;
    validate_directory(&root)?;
    let agents: Vec<String> = super::RECORDING_AGENTS
        .iter()
        .map(|agent| (*agent).to_owned())
        .collect();
    super::enable(&root, executable, &agents)?;
    Ok(root)
}

/// Resolve the eligible project root for `cwd` without modifying any files.
/// Returns `None` for non-existent paths, volume roots, or user home directories.
pub fn detect_project_root(cwd: &Path) -> Option<PathBuf> {
    let cwd = cwd.canonicalize().ok()?;
    validate_directory(&cwd).ok()?;
    let root = super::resolve_root(&cwd, true).ok()?;
    validate_directory(&root).ok()?;
    Some(super::process_compatible_path(root))
}

pub fn resolve_cli_executable() -> Result<PathBuf, String> {
    let current =
        std::env::current_exe().map_err(|error| format!("无法定位当前工作台程序：{error}"))?;
    let dir = current
        .parent()
        .ok_or_else(|| "无法定位当前工作台程序目录".to_owned())?;
    let cli_name = if cfg!(windows) {
        "agent-workbench-cli.exe"
    } else {
        "agent-workbench-cli"
    };
    let candidate = dir.join(cli_name);
    if candidate.is_file() {
        Ok(candidate)
    } else {
        Err(format!(
            "未在工作台同目录找到配套 CLI（{}），请将两个程序放在同一目录后重试。",
            candidate.display()
        ))
    }
}

pub(super) fn validate_directory(directory: &Path) -> Result<(), String> {
    if directory.parent().is_none() {
        return Err("磁盘根目录不自动启用对话记录，请打开具体项目。".into());
    }
    let homes = ["HOME", "USERPROFILE"].into_iter().filter_map(|key| {
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    });
    if homes
        .filter(|home| home.is_absolute())
        .filter_map(|home| home.canonicalize().ok())
        .any(|home| home == directory)
    {
        return Err("用户目录不自动启用对话记录，避免修改全局 Agent 配置。请打开具体项目。".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis();
            let path =
                std::env::temp_dir().join(format!("awb-auto-{}-{millis}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn auto_enable_installs_codex_claude_and_agy_hooks() {
        let dir = TestDir::new();
        let project = dir.0.join("proj");
        fs::create_dir_all(&project).unwrap();
        let exe = dir.0.join("agent-workbench-cli.exe");
        fs::write(&exe, b"exe").unwrap();

        let root = auto_enable(&project, &exe).unwrap();
        assert_eq!(root, project.canonicalize().unwrap());
        assert!(project.join(".codex/hooks.json").is_file());
        assert!(project.join(".claude/settings.local.json").is_file());
        assert!(project.join(".agents/hooks.json").is_file());
        assert!(
            project
                .join(".agents/skills/project-resume/SKILL.md")
                .is_file()
        );
        assert!(
            project
                .join(".claude/skills/project-resume/SKILL.md")
                .is_file()
        );
        assert!(project.join(".agents-go/project.json").is_file());
    }

    #[test]
    fn auto_enable_refuses_volume_root_and_user_home() {
        let dir = TestDir::new();
        let exe = dir.0.join("agent-workbench-cli.exe");
        fs::write(&exe, b"exe").unwrap();

        let volume = dir.0.ancestors().last().unwrap();
        assert!(auto_enable(volume, &exe).unwrap_err().contains("根目录"));

        if let Some(home) = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
        {
            assert!(auto_enable(&home, &exe).unwrap_err().contains("用户目录"));
        }
    }

    #[test]
    fn detect_project_root_resolves_git_and_refuses_volume_home_or_missing_without_writes() {
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        let nested = repo.join("packages/ui");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(&nested).unwrap();
        let plain = dir.0.join("plain");
        fs::create_dir_all(&plain).unwrap();

        let expected_repo = super::super::process_compatible_path(repo.canonicalize().unwrap());
        let expected_plain = super::super::process_compatible_path(plain.canonicalize().unwrap());
        assert_eq!(detect_project_root(&nested), Some(expected_repo));
        assert_eq!(detect_project_root(&plain), Some(expected_plain));
        assert!(!repo.join(".agents-go").exists());
        assert!(!plain.join(".agents-go").exists());

        assert!(detect_project_root(&dir.0.join("does-not-exist")).is_none());
        let volume = dir.0.ancestors().last().unwrap();
        assert!(detect_project_root(volume).is_none());
        if let Some(home) = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
        {
            assert!(detect_project_root(&home).is_none());
        }
    }
}
