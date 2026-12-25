//! Read-only Git subprocess helper isolated inside a kill-on-close Win32 Job Object.

use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::platform::{assign_process_to_job, create_kill_on_close_job};

const GIT_OUTPUT_LIMIT: u64 = 256 * 1024;
const GIT_ROOT_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn git_root(cwd: &Path) -> Option<PathBuf> {
    let root = PathBuf::from(
        git_output(
            cwd,
            &["rev-parse", "--show-toplevel"],
            Instant::now() + GIT_ROOT_TIMEOUT,
        )?
        .trim_end_matches(['\r', '\n']),
    );
    root.is_absolute().then_some(root)
}

pub(crate) fn git_output(cwd: &Path, args: &[&str], deadline: Instant) -> Option<String> {
    if Instant::now() >= deadline {
        return None;
    }
    let job = create_kill_on_close_job().ok()?;
    let mut child = Command::new("git.exe")
        .current_dir(cwd)
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotepath=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let mut early_success = false;
    let assigned_to_job = match assign_process_to_job(&job, &child) {
        Ok(()) => true,
        Err(_) => {
            // Short-lived `git.exe` can exit before job assignment; keep reading only if it succeeded.
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    early_success = true;
                    false
                }
                Ok(Some(_)) => return None,
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    };
    let mut stdout = child.stdout.take().expect("Git stdout is piped");
    let (sender, reader) = mpsc::channel();
    let reader_handle = thread::Builder::new()
        .name("workbench-git-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let result = (&mut stdout)
                .take(GIT_OUTPUT_LIMIT)
                .read_to_end(&mut bytes)
                .and_then(|_| io::copy(&mut stdout, &mut io::sink()))
                .map(|_| bytes);
            let _ = sender.send(result);
        });
    let Ok(reader_handle) = reader_handle else {
        drop(job);
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };

    let succeeded = early_success
        || loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                _ => break false,
            }
        };
    if !succeeded || Instant::now() >= deadline {
        // Dropping the job kills git.exe and descendants inside the job. Wait only briefly
        // before joining so a stray non-job descendant holding stdout can never wedge the caller.
        drop(job);
        let _ = child.kill();
        let _ = child.wait();
        if assigned_to_job && reader.recv_timeout(Duration::from_millis(100)).is_ok() {
            let _ = reader_handle.join();
        }
        return None;
    }
    let bytes = match reader.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(bytes)) => bytes,
        _ => {
            drop(job);
            if assigned_to_job && reader.recv_timeout(Duration::from_millis(100)).is_ok() {
                let _ = reader_handle.join();
            }
            return None;
        }
    };
    drop(job);
    let _ = reader_handle.join();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_output_reads_version_discovers_repo_root_and_honors_expired_deadline() {
        let cwd = std::env::current_dir().unwrap();
        let version = git_output(
            &cwd,
            &["--version"],
            Instant::now() + Duration::from_secs(5),
        )
        .expect("git --version should succeed");
        assert!(version.to_ascii_lowercase().contains("git version"));

        let root = git_root(&cwd).expect("workspace should be inside a git repository");
        assert!(root.is_dir());

        let expired = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        assert!(git_output(&cwd, &["--version"], expired).is_none());

        assert!(
            git_output(
                &cwd,
                &["rev-parse", "--verify", "refs/heads/__nonexistent_awok__"],
                Instant::now() + Duration::from_secs(5),
            )
            .is_none()
        );
    }
}
