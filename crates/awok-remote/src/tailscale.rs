//! Read-only local Tailscale status. Keep the CLI response private: it can
//! contain login URLs, user identities and information about other devices.

use std::{
    ffi::OsString,
    io::{self, Read},
    net::Ipv4Addr,
    os::windows::{ffi::OsStringExt, io::AsRawHandle, process::CommandExt},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;
use windows_sys::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, MAX_PATH},
    System::{Pipes::PeekNamedPipe, Threading::CREATE_NO_WINDOW},
    UI::Shell::{CSIDL_PROGRAM_FILES, SHGFP_TYPE_CURRENT, SHGetFolderPathW},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Missing,
    Unavailable,
    NeedsLogin,
    Stopped,
    Starting,
    NeedsApproval,
    Offline,
    Ready(Ipv4Addr),
}

const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_OUTPUT: usize = 8 * 1024 * 1024;

fn installed_cli() -> Option<PathBuf> {
    let mut buf = [0; MAX_PATH as usize];
    // SAFETY: SHGetFolderPathW writes at most MAX_PATH UTF-16 code units.
    let hr = unsafe {
        SHGetFolderPathW(
            null_mut(),
            CSIDL_PROGRAM_FILES as i32,
            null_mut(),
            SHGFP_TYPE_CURRENT as u32,
            buf.as_mut_ptr(),
        )
    };
    if hr != 0 {
        return None;
    }
    let end = buf.iter().position(|ch| *ch == 0)?;
    let root = PathBuf::from(OsString::from_wide(&buf[..end]));
    root.is_absolute()
        .then(|| root.join(r"Tailscale\tailscale.exe"))
}

/// Call on a worker thread. The installer verifies the publisher. Do not
/// search PATH, the desktop project's working directory or a user profile.
pub fn inspect() -> Status {
    let Some(cli) = installed_cli() else {
        return Status::Unavailable;
    };
    let Some(dir) = cli.parent() else {
        return Status::Unavailable;
    };
    for path in [dir, cli.as_path()] {
        match path.symlink_metadata() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Status::Missing,
            Ok(info) if !info.is_symlink() => {}
            _ => return Status::Unavailable,
        }
    }
    let mut child = match Command::new(&cli)
        .current_dir(dir)
        .args(["status", "--json"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Status::Missing,
        Err(_) => return Status::Unavailable,
    };
    let output = capture(&mut child);
    if output.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    output.map_or(Status::Unavailable, |bytes| parse(&bytes))
}

fn available(pipe: &ChildStdout) -> io::Result<usize> {
    let mut bytes = 0;
    // SAFETY: this child owns the pipe for the call. No data buffer is
    // supplied and only the available byte count is requested.
    let ok = unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut bytes,
            null_mut(),
        )
    };
    if ok == 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_BROKEN_PIPE as i32) {
            return Err(err);
        }
    }
    Ok(bytes as usize)
}

// Drain while the CLI is running. Waiting for exit first can deadlock when
// the list of peers is larger than the pipe buffer.
fn capture(child: &mut Child) -> io::Result<Vec<u8>> {
    let start = Instant::now();
    let mut output = Vec::new();
    let mut buf = [0; 16 * 1024];
    let mut pipe = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    while start.elapsed() < TIMEOUT {
        let status = child.try_wait()?;
        let n = available(&pipe)?.min(buf.len());
        if n > 0 {
            if output.len() + n > MAX_OUTPUT {
                return Err(io::ErrorKind::InvalidData.into());
            }
            pipe.read_exact(&mut buf[..n])?;
            output.extend_from_slice(&buf[..n]);
        } else if let Some(status) = status {
            return status
                .success()
                .then_some(output)
                .ok_or(io::ErrorKind::Other.into());
        } else {
            thread::sleep(Duration::from_millis(10));
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

// Tailscale ipn.State and ipnstate.PeerStatus. Do not infer readiness from
// a tailnet-looking IP alone or use a peer/exit node's address.
fn parse(bytes: &[u8]) -> Status {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return Status::Unavailable;
    };
    match value["BackendState"].as_str() {
        Some("NeedsLogin") => Status::NeedsLogin,
        Some("NeedsMachineAuth") => Status::NeedsApproval,
        Some("Stopped") => Status::Stopped,
        Some("NoState" | "Starting") => Status::Starting,
        Some("Running") => {
            let node = &value["Self"];
            if node["Expired"] == true {
                return Status::NeedsLogin;
            }
            match node["Online"].as_bool() {
                Some(false) => Status::Offline,
                None => Status::Unavailable,
                Some(true) => node["TailscaleIPs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str()?.parse::<Ipv4Addr>().ok())
                    .find(|ip| matches!(ip.octets(), [100, 64..=127, _, _]))
                    .map_or(Status::Unavailable, Status::Ready),
            }
        }
        _ => Status::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recognizes_backend_states_even_if_an_old_address_remains() {
        for (state, expected) in [
            ("NeedsLogin", Status::NeedsLogin),
            ("NeedsMachineAuth", Status::NeedsApproval),
            ("Stopped", Status::Stopped),
            ("Starting", Status::Starting),
            ("NoState", Status::Starting),
            ("InUseOtherUser", Status::Unavailable),
            ("FutureState", Status::Unavailable),
        ] {
            let fixture =
                json!({"BackendState":state,"Self":{"Online":true,"TailscaleIPs":["100.64.1.2"]}});
            assert_eq!(parse(fixture.to_string().as_bytes()), expected);
        }
    }

    #[test]
    fn requires_online_self_and_a_usable_tailnet_ipv4() {
        for (node, expected) in [
            (
                json!({"Online":true,"TailscaleIPs":["fd7a:115c:a1e0::5","100.64.0.1"]}),
                Status::Ready(Ipv4Addr::new(100, 64, 0, 1)),
            ),
            (
                json!({"Online":true,"TailscaleIPs":["100.127.255.254"]}),
                Status::Ready(Ipv4Addr::new(100, 127, 255, 254)),
            ),
            (
                json!({"Online":false,"TailscaleIPs":["100.64.1.2"]}),
                Status::Offline,
            ),
            (
                json!({"Online":true,"Expired":true,"TailscaleIPs":["100.64.1.2"]}),
                Status::NeedsLogin,
            ),
            (
                json!({"Online":true,"TailscaleIPs":["100.63.255.255","100.128.0.1","192.168.1.2","::1"]}),
                Status::Unavailable,
            ),
            (json!({"TailscaleIPs":["100.64.1.2"]}), Status::Unavailable),
            (json!({"Online":true}), Status::Unavailable),
            (Value::Null, Status::Unavailable),
        ] {
            let fixture = json!({"BackendState":"Running","Self":node,"Peer":{"example":{"Online":true,"TailscaleIPs":["100.90.1.2"]}}});
            assert_eq!(parse(fixture.to_string().as_bytes()), expected);
        }
        assert_eq!(parse(b"{"), Status::Unavailable);
        assert_eq!(parse(b"{}"), Status::Unavailable);
    }

    #[test]
    fn missing_default_install_never_searches_the_project_or_path() {
        let cli = installed_cli().expect("Windows Program Files");
        assert!(cli.is_absolute() && cli.ends_with(r"Tailscale\tailscale.exe"));
        // Avoid querying a real account on developer machines with Tailscale.
        if !cli.try_exists().unwrap() {
            assert_eq!(inspect(), Status::Missing);
        }
    }
}
