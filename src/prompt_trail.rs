//! Local delivery of validated user submissions from hooks to their terminal.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const ENDPOINT_ENV: &str = "AGENT_WORKBENCH_PROMPT_TRAIL";
const WIRE_LIMIT: u64 = 64 * 1024;
const TEXT_LIMIT: usize = 4096;
const IO_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub struct Endpoint {
    port: u16,
    token: [u8; 16],
}

impl Endpoint {
    #[cfg(windows)]
    pub fn new(port: u16) -> Option<Self> {
        use windows_sys::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };

        let mut token = [0u8; 16];
        // SAFETY: The system RNG fills the given writable 16-byte buffer.
        let result = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                token.as_mut_ptr(),
                token.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        (result == 0).then_some(Self { port, token })
    }

    pub fn token(&self) -> [u8; 16] {
        self.token
    }

    pub fn environment_value(&self) -> String {
        format!("{}:{:032x}", self.port, u128::from_be_bytes(self.token))
    }

    fn from_environment(value: &str) -> Option<Self> {
        let (port, token) = value.split_once(':')?;
        if token.len() != 32 {
            return None;
        }
        Some(Self {
            port: port.parse().ok()?,
            token: u128::from_str_radix(token, 16).ok()?.to_be_bytes(),
        })
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Submission {
    pub conversation: String,
    pub turn: String,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Event {
    #[serde(default)]
    pub reply: bool,
    pub terminal: [u8; 16],
    pub agent: String,
    pub submission: Submission,
}

pub struct Inbox {
    port: u16,
    closed: Arc<AtomicBool>,
    events: Receiver<Event>,
}

impl Inbox {
    pub fn open(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let listener = TcpListener::bind(loopback(0))?;
        let port = listener.local_addr()?.port();
        let (sender, events) = mpsc::sync_channel(128);
        let closed = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&closed);
        std::thread::Builder::new()
            .name("workbench-prompt-trail".into())
            .spawn(move || {
                while let Ok((stream, _)) = listener.accept() {
                    if cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(event) = receive(stream)
                        && sender.try_send(event).is_ok()
                    {
                        wake();
                    }
                }
            })?;
        Ok(Self {
            port,
            closed,
            events,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        // Wake the listener if it is blocked in accept.
        let _ = TcpStream::connect_timeout(&loopback(self.port), IO_TIMEOUT);
    }
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into()
}

fn receive(stream: TcpStream) -> io::Result<Event> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    let mut bytes = Vec::new();
    stream.take(WIRE_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > WIRE_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "prompt event is too large",
        ));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) fn publish(agent: &str, conversation: &str, turn: &str, text: &str, reply: bool) {
    let Some(endpoint) = std::env::var(ENDPOINT_ENV)
        .ok()
        .as_deref()
        .and_then(Endpoint::from_environment)
    else {
        return;
    };
    let text = text.trim();
    let limit = if reply { 24 * 1024 } else { TEXT_LIMIT };
    let end = text.floor_char_boundary(text.len().min(limit));
    let event = Event {
        reply,
        terminal: endpoint.token,
        agent: agent.to_owned(),
        submission: Submission {
            conversation: conversation.to_owned(),
            turn: turn.to_owned(),
            text: text[..end].to_owned(),
            truncated: end != text.len(),
        },
    };
    // UI delivery is best-effort when the workbench is shutting down. The hook
    // still writes the durable project journal and returns its usual response.
    if let Ok(bytes) = serde_json::to_vec(&event)
        && bytes.len() as u64 <= WIRE_LIMIT
        && let Ok(mut stream) = TcpStream::connect_timeout(&loopback(endpoint.port), IO_TIMEOUT)
        && stream.set_write_timeout(Some(IO_TIMEOUT)).is_ok()
    {
        let _ = stream.write_all(&bytes);
    }
}
