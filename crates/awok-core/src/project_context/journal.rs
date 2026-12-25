use std::collections::VecDeque;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;

use super::sha256;

const CONTEXT_DIR: &str = ".agents-go";
const HISTORY_FILE: &str = "history.jsonl";
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Record<Text = String> {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub agent: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub role: String,
    pub text: Text,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    pub reply_to: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    event_key: Option<String>,
}

// Appending needs the record identity but still validates the entire record.
struct CheckText;

impl<'de> Deserialize<'de> for CheckText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(Self)
    }
}

impl<'de> de::Visitor<'de> for CheckText {
    type Value = Self;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(self)
    }
}

/// Append complete hook messages only. Enabling a project belongs to the caller;
/// receiving a hook must never create a context directory by itself.
pub(crate) fn capture(root: &Path, agent: &str, payload: &Value) -> Result<Option<Record>, String> {
    capture_with_timeout(root, agent, payload, LOCK_TIMEOUT)
}

fn capture_with_timeout(
    root: &Path,
    agent: &str,
    payload: &Value,
    lock_timeout: Duration,
) -> Result<Option<Record>, String> {
    if !super::RECORDING_AGENTS.contains(&agent) {
        return Err("Unsupported project context agent.".to_owned());
    }
    if payload
        .get("agent_id")
        .is_some_and(|id| !id.is_null() && id.as_str() != Some(""))
    {
        return Ok(None);
    }
    let (event, role, text_field) = match payload.get("hook_event_name").and_then(Value::as_str) {
        Some("UserPromptSubmit") => ("UserPromptSubmit", "user", "prompt"),
        Some("Stop") => ("Stop", "assistant", "last_assistant_message"),
        _ => return Ok(None),
    };
    let session_id = required_string(payload, "session_id")?;
    let cwd = required_string(payload, "cwd")?;
    let text = match payload.get(text_field) {
        None | Some(Value::Null) if role == "assistant" => return Ok(None),
        Some(Value::String(text)) if role == "assistant" && text.trim().is_empty() => {
            return Ok(None);
        }
        Some(Value::String(text)) => text,
        _ => return Err(format!("Hook field {text_field} must be a string.")),
    };
    // Claude's common hook input uses prompt_id for the current user prompt;
    // Codex provides turn_id. Store both agents' turn identity in one field.
    let turn_id = if agent == "claude" {
        optional_string(payload, "prompt_id")?
    } else {
        optional_string(payload, "turn_id")?
    };
    let message_id = optional_string(payload, "message_id")?;
    // Hooks without a stable identity can repeat real user messages.
    // Text alone is never sufficient to decide that two hooks are duplicates.
    let event_key = message_id
        .map(|id| ("message", id))
        .or_else(|| turn_id.map(|id| ("turn", id)))
        .map(|(kind, id)| {
            let identity = serde_json::to_vec(&(agent, session_id, kind, id, event, text))
                .expect("serializing hook identity strings cannot fail");
            sha256::hex_digest(&identity)
        });

    let context_dir = root.join(CONTEXT_DIR);
    if !context_dir.is_dir() {
        return Err("Project context is not enabled.".to_owned());
    }
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(context_dir.join(HISTORY_FILE))
        .map_err(|err| format!("Could not open project history: {err}"))?;
    // Separate hook processes share this lock. Read the authoritative sequence
    // under the same lock that protects the complete append and durable flush.
    lock_history(&file, false, lock_timeout)?;
    let mut duplicate = false;
    let mut last_user = None;
    let mut matching_turn = None;
    let last_seq = scan_records(&mut file, |record: Record<CheckText>| {
        duplicate |= event_key.is_some() && record.event_key == event_key;
        if role == "assistant"
            && record.role == "user"
            && record.agent == agent
            && record.session_id == session_id
        {
            let has_turn = record.turn_id.is_some();
            last_user = Some((record.seq, has_turn));
            if has_turn && record.turn_id.as_deref() == turn_id {
                matching_turn = Some(record.seq);
            }
        }
    })?;
    if duplicate {
        return Ok(None);
    }
    let seq = last_seq
        .checked_add(1)
        .ok_or_else(|| "Project history sequence is exhausted.".to_owned())?;
    // Older hooks may omit a turn ID. Use the most recent prompt as a
    // fallback only if it had no turn ID or the reply also has no turn ID.
    let reply_to = matching_turn.or_else(|| {
        last_user
            .filter(|&(_, has_turn)| !has_turn || turn_id.is_none())
            .map(|(seq, _)| seq)
    });
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "System clock precedes the Unix epoch.".to_owned())?
        .as_millis()
        .try_into()
        .map_err(|_| "Project history timestamp is out of range.".to_owned())?;
    let record = Record {
        seq,
        timestamp_ms,
        agent: agent.to_owned(),
        session_id: session_id.to_owned(),
        turn_id: turn_id.map(str::to_owned),
        role: role.to_owned(),
        text: text.to_owned(),
        cwd: cwd.to_owned(),
        transcript_path: (agent == "codex")
            .then(|| payload.get("transcript_path").and_then(Value::as_str))
            .flatten()
            .filter(|path| Path::new(path).is_absolute() && !path.chars().any(char::is_control))
            .map(str::to_owned),
        reply_to,
        event_key,
    };
    let mut encoded = serde_json::to_vec(&record)
        .map_err(|_| "Could not encode project history record.".to_owned())?;
    encoded.push(b'\n');
    file.seek(SeekFrom::End(0))
        .and_then(|_| file.write_all(&encoded))
        .and_then(|_| file.sync_data())
        .map_err(|err| format!("Could not save project history: {err}"))?;
    Ok(Some(record))
}

/// Select an inclusive sequence range, then retain its most recent `limit`
/// entries. Opening a missing history for reading never creates any files.
pub(crate) fn read(
    root: &Path,
    from: Option<u64>,
    through: Option<u64>,
    limit: usize,
) -> Result<Vec<Record>, String> {
    read_with_timeout(root, from, through, limit, LOCK_TIMEOUT)
}

fn read_with_timeout(
    root: &Path,
    from: Option<u64>,
    through: Option<u64>,
    limit: usize,
    lock_timeout: Duration,
) -> Result<Vec<Record>, String> {
    if limit == 0 {
        return Err("Project history limit must be greater than zero.".to_owned());
    }
    if matches!((from, through), (Some(start), Some(end)) if start > end) {
        return Err("Project history range starts after its end.".to_owned());
    }
    let mut file = match File::open(root.join(CONTEXT_DIR).join(HISTORY_FILE)) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("Could not open project history: {err}")),
    };
    lock_history(&file, true, lock_timeout)?;
    let mut records = VecDeque::new();
    scan_records(&mut file, |record| {
        if from.is_none_or(|start| record.seq >= start)
            && through.is_none_or(|end| record.seq <= end)
        {
            if records.len() == limit {
                records.pop_front();
            }
            records.push_back(record);
        }
    })?;
    Ok(records.into())
}

fn lock_history(file: &File, shared: bool, timeout: Duration) -> Result<(), String> {
    let started = Instant::now();
    loop {
        let result = if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match result {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(err)) => {
                return Err(format!("Could not lock project history: {err}"));
            }
            Err(TryLockError::WouldBlock) => {
                let remaining = timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err("Project history is busy; try again shortly.".to_owned());
                }
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
        }
    }
}

pub(crate) fn render_markdown(records: &[Record]) -> String {
    let mut rendered = String::from("# Project conversation history\n\n");
    for record in records {
        rendered.push_str(&format!(
            "## #{:04} {} · {}\n\n- timestamp_ms: {}\n- session_id: {}\n- cwd: {}\n",
            record.seq,
            record.role,
            record.agent,
            record.timestamp_ms,
            quoted(&record.session_id),
            quoted(&record.cwd),
        ));
        if let Some(turn_id) = &record.turn_id {
            rendered.push_str(&format!("- turn_id: {}\n", quoted(turn_id)));
        }
        if let Some(reply_to) = record.reply_to {
            rendered.push_str(&format!("- reply_to: #{reply_to:04}\n"));
        }
        // Messages can contain their own Markdown fences. A longer outer fence
        // preserves the complete original body and keeps record headings apart.
        let mut longest = 0;
        let mut run = 0;
        for byte in record.text.bytes() {
            run = if byte == b'`' { run + 1 } else { 0 };
            longest = longest.max(run);
        }
        let fence = "`".repeat((longest + 1).max(3));
        rendered.push_str(&format!("\n{fence}text\n"));
        rendered.push_str(&record.text);
        if !record.text.ends_with('\n') {
            rendered.push('\n');
        }
        rendered.push_str(&format!("{fence}\n\n"));
    }
    rendered
}

fn required_string<'a>(payload: &'a Value, field: &str) -> Result<&'a str, String> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| format!("Hook field {field} must be a nonempty string."))
}

fn optional_string<'a>(payload: &'a Value, field: &str) -> Result<Option<&'a str>, String> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok((!text.is_empty()).then_some(text.as_str())),
        _ => Err(format!("Hook field {field} must be a string.")),
    }
}

fn scan_records<T: de::DeserializeOwned>(
    file: &mut File,
    mut visit: impl FnMut(Record<T>),
) -> Result<u64, String> {
    file.seek(SeekFrom::Start(0))
        .map_err(|err| format!("Could not rewind project history: {err}"))?;
    let mut reader = BufReader::new(file);
    let mut last_seq = 0_u64;
    let mut line = Vec::new();
    loop {
        line.clear();
        let bytes = reader
            .read_until(b'\n', &mut line)
            .map_err(|err| format!("Could not read project history: {err}"))?;
        if bytes == 0 {
            break;
        }
        if !line.ends_with(b"\n") {
            return Err(format!(
                "Project history ends with an incomplete record at line {}.",
                last_seq.saturating_add(1)
            ));
        }
        let record: Record<T> = serde_json::from_slice(&line).map_err(|err| {
            format!(
                "Project history is corrupted at line {}: {err}",
                last_seq.saturating_add(1)
            )
        })?;
        if Some(record.seq) != last_seq.checked_add(1)
            || record.agent.trim().is_empty()
            || record.session_id.trim().is_empty()
            || record.role.trim().is_empty()
        {
            return Err(format!(
                "Project history has invalid record metadata at line {}.",
                last_seq.saturating_add(1)
            ));
        }
        last_seq = record.seq;
        visit(record);
    }
    Ok(last_seq)
}

fn quoted(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis();
            let path = std::env::temp_dir()
                .join(format!("awb-journal-{}-{millis}-{id}", std::process::id()));
            fs::create_dir_all(path.join(CONTEXT_DIR)).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn concurrent_captures_produce_strictly_sequential_records() {
        let dir = TestDir::new();
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let root = &dir.0;
                scope.spawn(move || {
                    for turn in 0..5 {
                        capture(
                            root,
                            "codex",
                            &json!({
                                "hook_event_name": "UserPromptSubmit",
                                "session_id": format!("sess-{worker}"),
                                "turn_id": format!("turn-{worker}-{turn}"),
                                "cwd": root.to_string_lossy(),
                                "prompt": format!("msg {worker}-{turn}"),
                            }),
                        )
                        .unwrap();
                    }
                });
            }
        });
        let records = read(&dir.0, None, None, 100).unwrap();
        assert_eq!(records.len(), 40);
        for (index, record) in records.iter().enumerate() {
            assert_eq!(record.seq, (index + 1) as u64);
        }
    }

    #[test]
    fn deduplicates_identical_events_and_links_replies_to_matching_turn() {
        let dir = TestDir::new();
        let prompt = json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "s1",
            "prompt_id": "p1",
            "cwd": dir.0.to_string_lossy(),
            "prompt": "你好",
        });
        let first = capture(&dir.0, "claude", &prompt).unwrap().unwrap();
        assert_eq!(first.seq, 1);
        assert!(capture(&dir.0, "claude", &prompt).unwrap().is_none());

        let stop = json!({
            "hook_event_name": "Stop",
            "session_id": "s1",
            "prompt_id": "p1",
            "cwd": dir.0.to_string_lossy(),
            "last_assistant_message": "收到```code```",
        });
        let reply = capture(&dir.0, "claude", &stop).unwrap().unwrap();
        assert_eq!(reply.seq, 2);
        assert_eq!(reply.reply_to, Some(1));
        assert!(capture(&dir.0, "claude", &stop).unwrap().is_none());

        let md = render_markdown(&[first, reply]);
        assert!(md.contains("````text\n收到```code```\n````"));
    }

    #[test]
    fn matches_an_older_turn_and_respects_legacy_reply_fallbacks() {
        let dir = TestDir::new();
        let save = |event, session, turn: Option<&str>| {
            capture(
                &dir.0,
                "codex",
                &json!({
                    "hook_event_name": event,
                    "session_id": session,
                    "turn_id": turn,
                    "cwd": dir.0.to_string_lossy(),
                    "prompt": "question",
                    "last_assistant_message": "answer",
                }),
            )
            .unwrap()
            .unwrap()
        };

        let first = save("UserPromptSubmit", "s1", Some("first"));
        let second = save("UserPromptSubmit", "s1", Some("second"));
        save("UserPromptSubmit", "s2", Some("first"));
        let reply = save("Stop", "s1", Some("first"));
        assert_eq!(reply.reply_to, Some(first.seq));
        assert_eq!(save("Stop", "s1", Some("unknown")).reply_to, None);
        assert_eq!(save("Stop", "s1", None).reply_to, Some(second.seq));

        let legacy = save("UserPromptSubmit", "s1", None);
        assert_eq!(
            save("Stop", "s1", Some("legacy")).reply_to,
            Some(legacy.seq)
        );
        assert_eq!(save("Stop", "s2", Some("first")).reply_to, Some(3));

        let range = read(&dir.0, Some(1), Some(reply.seq), 2).unwrap();
        assert_eq!(
            range.iter().map(|record| record.seq).collect::<Vec<_>>(),
            [3, reply.seq]
        );
    }

    #[test]
    fn refuses_capture_when_tail_is_corrupted_without_modifying_history() {
        let dir = TestDir::new();
        let history = dir.0.join(CONTEXT_DIR).join(HISTORY_FILE);
        fs::write(&history, b"{\"seq\":1,\"broken").unwrap();
        let err = capture(
            &dir.0,
            "codex",
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "s1",
                "cwd": dir.0.to_string_lossy(),
                "prompt": "hello",
            }),
        )
        .unwrap_err();
        assert!(err.contains("incomplete record"));
        assert_eq!(fs::read(&history).unwrap(), b"{\"seq\":1,\"broken");
    }

    #[test]
    fn validates_records_beyond_the_requested_range() {
        let dir = TestDir::new();
        capture(
            &dir.0,
            "codex",
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "s1",
                "cwd": dir.0.to_string_lossy(),
                "prompt": "first",
            }),
        )
        .unwrap();
        let mut file = OpenOptions::new()
            .append(true)
            .open(dir.0.join(CONTEXT_DIR).join(HISTORY_FILE))
            .unwrap();
        file.write_all(b"{\"seq\":2").unwrap();
        drop(file);
        assert!(
            read(&dir.0, Some(1), Some(1), 1)
                .unwrap_err()
                .contains("incomplete record at line 2")
        );
    }
}
