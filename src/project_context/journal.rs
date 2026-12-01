use std::fs::{File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::sha256;

const CONTEXT_DIR: &str = ".agents-go";
const HISTORY_FILE: &str = "history.jsonl";
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Record {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub agent: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub role: String,
    pub text: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    pub reply_to: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    event_key: Option<String>,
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
    let records = load_records(&mut file)?;
    if event_key.as_ref().is_some_and(|key| {
        records
            .iter()
            .any(|record| record.event_key.as_ref() == Some(key))
    }) {
        return Ok(None);
    }
    let seq = records
        .last()
        .map_or(Some(1), |record| record.seq.checked_add(1))
        .ok_or_else(|| "Project history sequence is exhausted.".to_owned())?;
    let reply_to = if role == "assistant" {
        previous_user(&records, agent, session_id, turn_id)
    } else {
        None
    };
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
    let mut records = load_records(&mut file)?;
    records.retain(|record| {
        from.is_none_or(|start| record.seq >= start) && through.is_none_or(|end| record.seq <= end)
    });
    if records.len() > limit {
        records.drain(..records.len() - limit);
    }
    Ok(records)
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

fn previous_user(
    records: &[Record],
    agent: &str,
    session_id: &str,
    turn_id: Option<&str>,
) -> Option<u64> {
    let same_session = || {
        records.iter().rev().filter(|record| {
            record.agent == agent && record.session_id == session_id && record.role == "user"
        })
    };
    if let Some(turn_id) = turn_id {
        if let Some(record) =
            same_session().find(|record| record.turn_id.as_deref() == Some(turn_id))
        {
            return Some(record.seq);
        }
        // Older hooks may omit a turn ID. Do not override an explicitly
        // different turn just because its prompt arrived more recently.
        return same_session()
            .next()
            .filter(|record| record.turn_id.is_none())
            .map(|record| record.seq);
    }
    same_session().next().map(|record| record.seq)
}

fn load_records(file: &mut File) -> Result<Vec<Record>, String> {
    file.seek(SeekFrom::Start(0))
        .map_err(|err| format!("Could not rewind project history: {err}"))?;
    let mut reader = BufReader::new(file);
    let mut records: Vec<Record> = Vec::new();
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
                records.len() + 1
            ));
        }
        let record: Record = serde_json::from_slice(&line).map_err(|err| {
            format!(
                "Project history is corrupted at line {}: {err}",
                records.len() + 1
            )
        })?;
        let expected_seq = records
            .last()
            .map_or(Some(1), |prev| prev.seq.checked_add(1));
        if Some(record.seq) != expected_seq
            || record.agent.trim().is_empty()
            || record.session_id.trim().is_empty()
            || record.role.trim().is_empty()
        {
            return Err(format!(
                "Project history has invalid record metadata at line {}.",
                records.len() + 1
            ));
        }
        records.push(record);
    }
    Ok(records)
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
}
