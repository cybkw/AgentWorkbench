//! Pure-filesystem Git worktree discovery (no external git process required).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitWorktreeInfo {
    pub git_dir: PathBuf,
    pub git_common_dir: PathBuf,
    pub is_bare: bool,
    pub is_linked_worktree: bool,
}

pub(crate) fn git_worktree_info(cwd: &Path) -> Option<GitWorktreeInfo> {
    let repo_root = git_repo_root(cwd)?;
    let git_dir = canonicalize_best_effort(&git_dir_for_repo_root(&repo_root)?);
    let git_common_dir = canonicalize_best_effort(&git_common_dir_for_git_dir(&git_dir));
    let is_linked_worktree = git_dir != git_common_dir;
    let is_bare = git_dir_is_bare(&git_dir);

    Some(GitWorktreeInfo {
        git_dir,
        git_common_dir,
        is_bare,
        is_linked_worktree,
    })
}

fn git_repo_root(cwd: &Path) -> Option<PathBuf> {
    let start = if cwd.is_file() { cwd.parent()? } else { cwd };
    for candidate in start.ancestors() {
        if candidate.join(".git").exists()
            || (path_is_git_dir_layout(candidate) && git_dir_is_bare(candidate))
        {
            return Some(candidate.to_path_buf());
        }
    }
    None
}

fn git_dir_for_repo_root(repo_root: &Path) -> Option<PathBuf> {
    let git_path = repo_root.join(".git");
    if git_path.is_dir() {
        return Some(git_path);
    }
    if let Ok(gitdir) = std::fs::read_to_string(&git_path)
        && let Some(relative) = gitdir.trim().strip_prefix("gitdir:").map(str::trim)
    {
        let resolved = Path::new(relative);
        return Some(if resolved.is_absolute() {
            resolved.to_path_buf()
        } else {
            repo_root.join(resolved)
        });
    }
    if path_is_git_dir_layout(repo_root) && git_dir_is_bare(repo_root) {
        return Some(repo_root.to_path_buf());
    }
    None
}

fn git_common_dir_for_git_dir(git_dir: &Path) -> PathBuf {
    let commondir = git_dir.join("commondir");
    let Ok(contents) = std::fs::read_to_string(commondir) else {
        return git_dir.to_path_buf();
    };
    let path = Path::new(contents.trim());
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        git_dir.join(path)
    }
}

fn path_is_git_dir_layout(path: &Path) -> bool {
    path.join("HEAD").is_file() && path.join("objects").is_dir() && path.join("refs").is_dir()
}

fn git_dir_is_bare(git_dir: &Path) -> bool {
    read_git_config_value(&git_dir.join("config"), "core", "bare")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

fn read_git_config_value(path: &Path, section: &str, key: &str) -> Option<String> {
    let contents = std::fs::read_to_string(path).ok()?;
    let mut in_section = false;
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let name = header.split_whitespace().next().unwrap_or("");
            in_section = name.eq_ignore_ascii_case(section);
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            let value = v
                .split(['#', ';'])
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"');
            return Some(value.to_owned());
        }
    }
    None
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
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
                std::env::temp_dir().join(format!("awb-git-{}-{millis}-{id}", std::process::id()));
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
    fn discovers_standard_repo_and_enclosing_repo_from_file_path() {
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        let git_dir = repo.join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        fs::write(git_dir.join("config"), "[core]\n\tbare = false\n").unwrap();
        let nested_dir = repo.join("src/nested");
        fs::create_dir_all(&nested_dir).unwrap();
        let nested_file = nested_dir.join("lib.rs");
        fs::write(&nested_file, "pub fn ok() {}\n").unwrap();

        let info = git_worktree_info(&repo).unwrap();
        let expected_git_dir = fs::canonicalize(&git_dir).unwrap();
        assert!(!info.is_bare);
        assert!(!info.is_linked_worktree);
        assert_eq!(info.git_dir, expected_git_dir);
        assert_eq!(info.git_common_dir, info.git_dir);

        assert_eq!(git_worktree_info(&nested_dir), Some(info.clone()));
        assert_eq!(git_worktree_info(&nested_file), Some(info));
    }

    #[test]
    fn discovers_linked_worktree_with_relative_and_absolute_paths() {
        let dir = TestDir::new();
        let main = dir.0.join("main");
        let main_git = main.join(".git");
        let wt_abs_git = main_git.join("worktrees/wt-abs");
        let wt_rel_git = main_git.join("worktrees/wt-rel");
        fs::create_dir_all(&wt_abs_git).unwrap();
        fs::create_dir_all(&wt_rel_git).unwrap();
        fs::write(main_git.join("config"), "[core]\n\tbare = false\n").unwrap();

        let wt_abs = dir.0.join("wt-abs");
        fs::create_dir_all(&wt_abs).unwrap();
        fs::write(
            wt_abs.join(".git"),
            format!("gitdir: {}\n", wt_abs_git.display()),
        )
        .unwrap();
        fs::write(
            wt_abs_git.join("commondir"),
            format!("{}\n", main_git.display()),
        )
        .unwrap();

        let abs_info = git_worktree_info(&wt_abs).unwrap();
        assert!(!abs_info.is_bare);
        assert!(abs_info.is_linked_worktree);
        assert_eq!(abs_info.git_dir, fs::canonicalize(&wt_abs_git).unwrap());
        assert_eq!(
            abs_info.git_common_dir,
            fs::canonicalize(&main_git).unwrap()
        );
        assert_ne!(abs_info.git_dir, abs_info.git_common_dir);

        let wt_rel = dir.0.join("wt-rel");
        fs::create_dir_all(&wt_rel).unwrap();
        fs::write(
            wt_rel.join(".git"),
            "gitdir: ../main/.git/worktrees/wt-rel\n",
        )
        .unwrap();
        fs::write(wt_rel_git.join("commondir"), "../..\n").unwrap();

        let rel_info = git_worktree_info(&wt_rel).unwrap();
        assert!(!rel_info.is_bare);
        assert!(rel_info.is_linked_worktree);
        assert_eq!(rel_info.git_dir, fs::canonicalize(&wt_rel_git).unwrap());
        assert_eq!(
            rel_info.git_common_dir,
            fs::canonicalize(&main_git).unwrap()
        );
        assert_ne!(rel_info.git_dir, rel_info.git_common_dir);
    }

    #[test]
    fn discovers_bare_repos_with_comments_and_quotes_in_config() {
        let dir = TestDir::new();

        for (name, config) in [
            (
                "bare-hash-comment.git",
                "# leading comment\n; semicolon comment\n[core]\n  bare = true # inline comment\n",
            ),
            (
                "bare-quoted-semicolon.git",
                "[user]\n  bare = false\n[CORE]\n  bare = \"true\" ; inline semicolon comment\n",
            ),
        ] {
            let bare = dir.0.join(name);
            fs::create_dir_all(bare.join("objects")).unwrap();
            fs::create_dir_all(bare.join("refs")).unwrap();
            fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            fs::write(bare.join("config"), config).unwrap();

            let info = git_worktree_info(&bare).unwrap();
            let expected = fs::canonicalize(&bare).unwrap();
            assert!(info.is_bare, "{name}");
            assert!(!info.is_linked_worktree, "{name}");
            assert_eq!(info.git_dir, expected, "{name}");
            assert_eq!(info.git_common_dir, expected, "{name}");
            assert_eq!(git_worktree_info(&bare.join("HEAD")), Some(info), "{name}");
        }

        let not_bare = dir.0.join("not-bare.git");
        fs::create_dir_all(not_bare.join("objects")).unwrap();
        fs::create_dir_all(not_bare.join("refs")).unwrap();
        fs::write(not_bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(not_bare.join("config"), "[core]\n  bare = false\n").unwrap();
        assert_eq!(git_worktree_info(&not_bare), None);
    }

    #[test]
    fn returns_none_for_non_git_directory() {
        let dir = TestDir::new();
        let plain = dir.0.join("plain");
        fs::create_dir_all(&plain).unwrap();
        let file = plain.join("notes.txt");
        fs::write(&file, "not a repo\n").unwrap();

        assert_eq!(git_worktree_info(&plain), None);
        assert_eq!(git_worktree_info(&file), None);
    }
}
