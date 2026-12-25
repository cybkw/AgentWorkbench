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

fn build_event(
    endpoint: Endpoint,
    agent: &str,
    conversation: &str,
    turn: &str,
    text: &str,
    reply: bool,
) -> Event {
    let text = text.trim();
    let limit = if reply { 24 * 1024 } else { TEXT_LIMIT };
    let end = text.floor_char_boundary(text.len().min(limit));
    Event {
        reply,
        terminal: endpoint.token,
        agent: agent.to_owned(),
        submission: Submission {
            conversation: conversation.to_owned(),
            turn: turn.to_owned(),
            text: text[..end].to_owned(),
            truncated: end != text.len(),
        },
    }
}

pub(crate) fn publish(agent: &str, conversation: &str, turn: &str, text: &str, reply: bool) {
    let Some(endpoint) = std::env::var(ENDPOINT_ENV)
        .ok()
        .as_deref()
        .and_then(Endpoint::from_environment)
    else {
        return;
    };
    let event = build_event(endpoint, agent, conversation, turn, text, reply);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn endpoint_round_trips_through_environment_value() {
        let endpoint = Endpoint::new(43210).unwrap();
        let encoded = endpoint.environment_value();
        let parsed = Endpoint::from_environment(&encoded).unwrap();
        assert_eq!(parsed.port, 43210);
        assert_eq!(parsed.token(), endpoint.token());
    }

    #[test]
    fn endpoint_rejects_malformed_environment_values() {
        let valid = Endpoint {
            port: 8080,
            token: [
                0x00, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x20, 0x30, 0x40, 0x50,
                0x60, 0x70,
            ],
        };
        let encoded = valid.environment_value();
        assert_eq!(encoded, "8080:000123456789abcdef10203040506070");
        let parsed = Endpoint::from_environment(&encoded).unwrap();
        assert_eq!(parsed.port, valid.port);
        assert_eq!(parsed.token(), valid.token());

        for malformed in [
            "",
            "8080",
            "abc:000123456789abcdef10203040506070",
            "70000:000123456789abcdef10203040506070",
            "8080:000123456789abcdef",
            "8080:000123456789abcdef102030405060700",
            "8080:zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            ":000123456789abcdef10203040506070",
        ] {
            assert!(
                Endpoint::from_environment(malformed).is_none(),
                "{malformed}"
            );
        }
    }

    #[test]
    fn inbox_receives_valid_event_and_triggers_wake() {
        let (wake_tx, wake_rx) = mpsc::channel();
        let inbox = Inbox::open(move || {
            let _ = wake_tx.send(());
        })
        .unwrap();
        let endpoint = Endpoint {
            port: inbox.port(),
            token: [0x5a; 16],
        };
        let event = build_event(
            endpoint,
            "codex",
            "conv-1",
            "turn-1",
            "  hello trail  ",
            false,
        );
        let payload = serde_json::to_vec(&event).unwrap();

        let mut stream = TcpStream::connect(loopback(inbox.port())).unwrap();
        stream.write_all(&payload).unwrap();
        drop(stream);

        wake_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("wake callback should fire for valid event");
        let received = inbox.try_recv().expect("inbox should deliver valid event");
        assert!(!received.reply);
        assert_eq!(received.terminal, endpoint.token());
        assert_eq!(received.agent, "codex");
        assert_eq!(received.submission.conversation, "conv-1");
        assert_eq!(received.submission.turn, "turn-1");
        assert_eq!(received.submission.text, "hello trail");
        assert!(!received.submission.truncated);
        assert!(inbox.try_recv().is_none());
    }

    #[test]
    fn inbox_rejects_oversized_payload_without_wedging_subsequent_events() {
        let (wake_tx, wake_rx) = mpsc::channel();
        let inbox = Inbox::open(move || {
            let _ = wake_tx.send(());
        })
        .unwrap();

        let oversized = vec![b'x'; WIRE_LIMIT as usize + 1024];
        let mut bad_stream = TcpStream::connect(loopback(inbox.port())).unwrap();
        let _ = bad_stream.write_all(&oversized);
        drop(bad_stream);

        let endpoint = Endpoint {
            port: inbox.port(),
            token: [0x2b; 16],
        };
        let valid = build_event(endpoint, "claude", "conv-2", "turn-after", "ok", true);
        let payload = serde_json::to_vec(&valid).unwrap();
        let mut good_stream = TcpStream::connect(loopback(inbox.port())).unwrap();
        good_stream.write_all(&payload).unwrap();
        drop(good_stream);

        wake_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("valid event after oversized payload should wake inbox");
        let received = inbox
            .try_recv()
            .expect("valid event after oversized payload should be received");
        assert!(received.reply);
        assert_eq!(received.submission.turn, "turn-after");
        assert_eq!(received.submission.text, "ok");
        assert!(inbox.try_recv().is_none());
    }

    #[test]
    fn build_event_truncates_on_utf8_char_boundary_for_prompts_and_replies() {
        let endpoint = Endpoint {
            port: 9000,
            token: [0xab; 16],
        };

        let exact_prompt = "a".repeat(TEXT_LIMIT);
        let event = build_event(endpoint, "codex", "c", "t1", &exact_prompt, false);
        assert!(!event.submission.truncated);
        assert_eq!(event.submission.text.len(), TEXT_LIMIT);

        // '中' is 3 bytes in UTF-8 and straddles TEXT_LIMIT when preceded by TEXT_LIMIT - 1 ASCII bytes.
        let long_prompt = format!("  {}中tail  ", "a".repeat(TEXT_LIMIT - 1));
        let event = build_event(endpoint, "codex", "c", "t2", &long_prompt, false);
        assert!(!event.reply);
        assert!(event.submission.truncated);
        assert_eq!(event.submission.text.len(), TEXT_LIMIT - 1);
        assert_eq!(event.submission.text, "a".repeat(TEXT_LIMIT - 1));

        let medium_reply = "b".repeat(TEXT_LIMIT + 512);
        let event = build_event(endpoint, "codex", "c", "t3", &medium_reply, true);
        assert!(event.reply);
        assert!(!event.submission.truncated);
        assert_eq!(event.submission.text.len(), TEXT_LIMIT + 512);

        let reply_limit = 24 * 1024;
        let long_reply = format!("{}汉end", "b".repeat(reply_limit - 2));
        let event = build_event(endpoint, "codex", "c", "t4", &long_reply, true);
        assert!(event.reply);
        assert!(event.submission.truncated);
        assert_eq!(event.submission.text.len(), reply_limit - 2);
        assert_eq!(event.submission.text, "b".repeat(reply_limit - 2));
    }
}
