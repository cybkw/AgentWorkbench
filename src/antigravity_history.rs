use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Deserialize;

use crate::projects::{Message, prompt_title};

const SUMMARY_LIMIT: u64 = 16 * 1024 * 1024;
const INDEX_HISTORY_LIMIT: u64 = 16 * 1024 * 1024;
const TRANSCRIPT_LIMIT: u64 = 32 * 1024 * 1024;
const MESSAGE_LIMIT: usize = 20_000;

pub struct NativeConversationSource {
    pub session_id: String,
    pub cwd: PathBuf,
    pub transcript: PathBuf,
    pub title: Option<String>,
    pub last_timestamp_ms: Option<u64>,
}

#[derive(Debug)]
struct Candidate {
    session_id: String,
    workspace: PathBuf,
    last_timestamp_ms: Option<u64>,
    first_prompt: Option<(u64, String)>,
}

pub fn default_root() -> Option<PathBuf> {
    let home = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())?;
    let root = home.join(".gemini").join("antigravity-cli");
    root.is_dir().then_some(root)
}

/// Discover top-level conversations without opening transcript bodies.
pub fn list_conversations(
    project: &Path,
    agy_root: Option<&Path>,
    include: impl Fn(&str) -> bool,
) -> Vec<NativeConversationSource> {
    let Some(agy_root) = agy_root else {
        return Vec::new();
    };
    if !agy_root.is_dir() {
        return Vec::new();
    }
    let targets = normalized_targets(project);
    if targets.is_empty() {
        return Vec::new();
    }

    let mut candidates = HashMap::<String, Candidate>::new();
    let mut subagent_ids = HashSet::<String>::new();

    if let Ok(bytes) = read_capped(&agy_root.join("jetbox_summaries_proto.pb"), SUMMARY_LIMIT) {
        collect_from_summary_proto(&bytes, &targets, &mut candidates, &mut subagent_ids);
    }

    if let Ok(bytes) = read_capped(&agy_root.join("history.jsonl"), INDEX_HISTORY_LIMIT) {
        collect_from_history_index(&bytes, &targets, &subagent_ids, &mut candidates);
    }

    let brain = agy_root.join("brain");
    let mut conversations = Vec::new();
    for candidate in candidates.into_values() {
        if !is_safe_session_id(&candidate.session_id) || !include(&candidate.session_id) {
            continue;
        }
        let logs = brain
            .join(&candidate.session_id)
            .join(".system_generated")
            .join("logs");
        let full = logs.join("transcript_full.jsonl");
        let compact = logs.join("transcript.jsonl");
        let transcript_path = if full.is_file() {
            full
        } else if compact.is_file() {
            compact
        } else {
            continue;
        };
        let Ok(metadata) = transcript_path.metadata() else {
            continue;
        };
        if metadata.len() == 0 {
            continue;
        }
        let file_mtime_ms = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|duration| u64::try_from(duration.as_millis()).ok());
        conversations.push(NativeConversationSource {
            session_id: candidate.session_id,
            cwd: candidate.workspace,
            transcript: transcript_path,
            title: candidate.first_prompt.map(|(_, title)| title),
            last_timestamp_ms: candidate.last_timestamp_ms.or(file_mtime_ms),
        });
    }
    conversations
}

fn read_capped(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    if file.metadata()?.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds size limit",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds size limit",
        ));
    }
    Ok(bytes)
}

fn is_safe_session_id(id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let mut components = Path::new(id).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn normalized_targets(project: &Path) -> HashSet<String> {
    let mut targets = HashSet::new();
    if let Some(key) = normalize_path_key(project) {
        targets.insert(key);
    }
    if let Ok(canonical) = fs::canonicalize(project)
        && let Some(key) = normalize_path_key(&canonical)
    {
        targets.insert(key);
    }
    targets
}

fn matches_project(candidate: &Path, targets: &HashSet<String>) -> bool {
    if let Some(key) = normalize_path_key(candidate)
        && targets.contains(&key)
    {
        return true;
    }
    if let Ok(canonical) = fs::canonicalize(candidate)
        && let Some(key) = normalize_path_key(&canonical)
    {
        return targets.contains(&key);
    }
    false
}

fn normalize_path_key(path: &Path) -> Option<String> {
    let text = path.to_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let mut normalized = text.replace('/', "\\");
    if let Some(rest) = normalized.strip_prefix(r"\\?\UNC\") {
        normalized = format!(r"\\{rest}");
    } else if let Some(rest) = normalized.strip_prefix(r"\\?\") {
        normalized = rest.to_owned();
    }
    while normalized.ends_with('\\') && !is_drive_root(&normalized) && normalized != r"\\" {
        normalized.pop();
    }
    if cfg!(windows) {
        normalized = normalized.to_lowercase();
    }
    Some(normalized)
}

fn is_drive_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let raw = if let Some(local) = rest.strip_prefix('/') {
        local.to_owned()
    } else if let Some(local) = rest.strip_prefix("localhost/") {
        local.to_owned()
    } else {
        // UNC URI: file://server/share/path
        format!("//{rest}")
    };
    let decoded = percent_decode(&raw)?;
    let path_text = if cfg!(windows) {
        decoded.replace('/', "\\")
    } else {
        decoded
    };
    if path_text.is_empty() {
        return None;
    }
    Some(PathBuf::from(path_text))
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

enum ProtoValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

struct ProtoIter<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ProtoIter<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = *self.buf.get(self.pos)?;
            self.pos += 1;
            if shift >= 64 {
                return None;
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
            shift += 7;
        }
    }
}

impl<'a> Iterator for ProtoIter<'a> {
    type Item = (u32, ProtoValue<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        while self.pos < self.buf.len() {
            let tag = self.read_varint()?;
            let field = u32::try_from(tag >> 3).ok()?;
            let wire_type = tag & 0x07;
            match wire_type {
                0 => {
                    let value = self.read_varint()?;
                    return Some((field, ProtoValue::Varint(value)));
                }
                1 => {
                    let end = self.pos.checked_add(8)?;
                    if end > self.buf.len() {
                        return None;
                    }
                    self.pos = end;
                }
                2 => {
                    let len = usize::try_from(self.read_varint()?).ok()?;
                    let end = self.pos.checked_add(len)?;
                    let slice = self.buf.get(self.pos..end)?;
                    self.pos = end;
                    return Some((field, ProtoValue::Bytes(slice)));
                }
                5 => {
                    let end = self.pos.checked_add(4)?;
                    if end > self.buf.len() {
                        return None;
                    }
                    self.pos = end;
                }
                _ => return None,
            }
        }
        None
    }
}

fn parse_timestamp_ms(bytes: &[u8]) -> Option<u64> {
    let mut seconds = None;
    let mut nanos = 0u64;
    for (field, value) in ProtoIter::new(bytes) {
        if let ProtoValue::Varint(num) = value {
            match field {
                1 => seconds = Some(num),
                2 => nanos = num,
                _ => {}
            }
        }
    }
    let seconds = seconds.filter(|&secs| secs > 0)?;
    seconds
        .checked_mul(1_000)
        .and_then(|ms| ms.checked_add(nanos / 1_000_000))
}

fn collect_from_summary_proto(
    bytes: &[u8],
    targets: &HashSet<String>,
    candidates: &mut HashMap<String, Candidate>,
    subagent_ids: &mut HashSet<String>,
) {
    // jetbox_summaries_proto.pb encodes repeated map<string, TrajectorySummary> entries at field 1.
    for (field, value) in ProtoIter::new(bytes) {
        let (1, ProtoValue::Bytes(entry_bytes)) = (field, value) else {
            continue;
        };
        let mut session_id: Option<&str> = None;
        let mut summary_bytes: Option<&[u8]> = None;
        for (entry_field, entry_value) in ProtoIter::new(entry_bytes) {
            if let ProtoValue::Bytes(slice) = entry_value {
                match entry_field {
                    1 => session_id = std::str::from_utf8(slice).ok(),
                    2 => summary_bytes = Some(slice),
                    _ => {}
                }
            }
        }
        let (Some(session_id), Some(summary_bytes)) = (session_id, summary_bytes) else {
            continue;
        };
        let mut step_count = 0u64;
        let mut last_modified_ms = None;
        let mut last_user_input_ms = None;
        let mut workspaces = Vec::new();
        let mut is_subagent = false;

        for (summary_field, summary_value) in ProtoIter::new(summary_bytes) {
            match (summary_field, summary_value) {
                (2, ProtoValue::Varint(steps)) => step_count = steps,
                (3, ProtoValue::Bytes(ts)) => last_modified_ms = parse_timestamp_ms(ts),
                (10, ProtoValue::Bytes(ts)) => last_user_input_ms = parse_timestamp_ms(ts),
                (9, ProtoValue::Bytes(ws_msg)) => {
                    for (ws_field, ws_val) in ProtoIter::new(ws_msg) {
                        if let (1, ProtoValue::Bytes(uri)) = (ws_field, ws_val)
                            && let Ok(uri) = std::str::from_utf8(uri)
                        {
                            workspaces.push(uri.to_owned());
                        }
                    }
                }
                (17, ProtoValue::Bytes(meta_msg)) => {
                    for (meta_field, meta_val) in ProtoIter::new(meta_msg) {
                        let ProtoValue::Bytes(slice) = meta_val else {
                            continue;
                        };
                        match meta_field {
                            // Subagent descriptor (f4) or parent_conversation_id (f5).
                            4 | 5 if !slice.is_empty() => is_subagent = true,
                            // Root conversation ID (f6) differs from self for spawned workers.
                            6 if !slice.is_empty()
                                && std::str::from_utf8(slice).ok() != Some(session_id) =>
                            {
                                is_subagent = true;
                            }
                            7 => {
                                if let Ok(uri) = std::str::from_utf8(slice)
                                    && !uri.is_empty()
                                {
                                    workspaces.push(uri.to_owned());
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }

        if is_subagent {
            subagent_ids.insert(session_id.to_owned());
            continue;
        }
        if step_count == 0 {
            continue;
        }
        let matched_workspace = workspaces
            .iter()
            .filter_map(|uri| file_uri_to_path(uri))
            .find(|path| matches_project(path, targets));
        let Some(workspace) = matched_workspace else {
            continue;
        };
        let last_timestamp_ms = match (last_modified_ms, last_user_input_ms) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        candidates.insert(
            session_id.to_owned(),
            Candidate {
                session_id: session_id.to_owned(),
                workspace,
                last_timestamp_ms,
                first_prompt: None,
            },
        );
    }
}

#[derive(Deserialize)]
struct HistoryIndexEntry {
    #[serde(rename = "conversationId")]
    conversation_id: Option<String>,
    workspace: Option<String>,
    timestamp: Option<u64>,
    display: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

fn collect_from_history_index(
    bytes: &[u8],
    targets: &HashSet<String>,
    subagent_ids: &HashSet<String>,
    candidates: &mut HashMap<String, Candidate>,
) {
    for line in bytes.split(|byte| *byte == b'\n') {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<HistoryIndexEntry>(line) else {
            continue;
        };
        let (Some(session_id), Some(workspace_text)) = (entry.conversation_id, entry.workspace)
        else {
            continue;
        };
        if session_id.trim().is_empty() || subagent_ids.contains(&session_id) {
            continue;
        }
        let workspace = PathBuf::from(&workspace_text);
        if !matches_project(&workspace, targets) {
            continue;
        }
        let candidate = candidates.entry(session_id.clone()).or_insert(Candidate {
            session_id,
            workspace,
            last_timestamp_ms: None,
            first_prompt: None,
        });
        if let Some(ts) = entry.timestamp {
            candidate.last_timestamp_ms =
                Some(candidate.last_timestamp_ms.map_or(ts, |old| old.max(ts)));
        }
        let timestamp = entry.timestamp.unwrap_or(u64::MAX);
        if entry.kind.is_none()
            && candidate
                .first_prompt
                .as_ref()
                .is_none_or(|(old, _)| timestamp < *old)
            && let Some(title) = entry.display.as_deref().and_then(prompt_title)
        {
            candidate.first_prompt = Some((timestamp, title));
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum TranscriptRow {
    #[serde(rename = "USER_INPUT")]
    User(TranscriptStep),
    #[serde(rename = "PLANNER_RESPONSE")]
    Planner(TranscriptStep),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct TranscriptStep {
    step_index: u64,
    source: String,
    status: String,
    content: Option<String>,
    #[serde(default)]
    truncated_fields: Vec<String>,
    tool_calls: Option<Vec<serde::de::IgnoredAny>>,
}

impl TranscriptStep {
    fn content_is_truncated(&self) -> bool {
        self.truncated_fields.iter().any(|field| field == "content")
    }
}

pub fn read_transcript(path: &Path) -> io::Result<Vec<Message>> {
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    let size = metadata.len();
    let offset = size.saturating_sub(TRANSCRIPT_LIMIT);
    let mut boundary = *b"\n";
    if offset != 0 {
        file.seek(SeekFrom::Start(offset - 1))?;
        file.read_exact(&mut boundary)?;
    }
    let mut bytes = vec![0; (size - offset) as usize];
    file.read_exact(&mut bytes)?;
    drop(file);

    let slice = if boundary[0] == b'\n' {
        &bytes[..]
    } else {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(&[][..], |end| &bytes[end + 1..])
    };

    let mut messages = Vec::new();
    let mut last_seq = 0u64;
    for line in slice.split(|byte| *byte == b'\n') {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<TranscriptRow>(line) else {
            continue;
        };
        let (role, text, index) = match row {
            TranscriptRow::User(step)
                if step.source == "USER_EXPLICIT" && step.status == "DONE" =>
            {
                let Some(content) = step.content.as_deref() else {
                    continue;
                };
                let mut text = extract_user_request(content);
                if text.trim().is_empty() {
                    continue;
                }
                if step.content_is_truncated() {
                    text.push_str("\n\n[Antigravity 日志已截断此消息]");
                }
                ("user", text, step.step_index)
            }
            TranscriptRow::Planner(step)
                if step.source == "MODEL"
                    && step.status == "DONE"
                    && step.tool_calls.as_ref().is_none_or(Vec::is_empty) =>
            {
                let Some(content) = step.content.as_deref().filter(|s| !s.trim().is_empty()) else {
                    continue;
                };
                let text = if step.content_is_truncated() {
                    format!("{content}\n\n[Antigravity 日志已截断此回复]")
                } else {
                    content.to_owned()
                };
                ("assistant", text, step.step_index)
            }
            _ => continue,
        };
        let Some(next_seq) = last_seq.checked_add(1) else {
            break;
        };
        // Leave room to number every remaining row even if an index is corrupt.
        let seq = index
            .checked_add(1)
            .filter(|&seq| seq <= u64::MAX - TRANSCRIPT_LIMIT)
            .map_or(next_seq, |seq| seq.max(next_seq));
        last_seq = seq;
        messages.push(Message {
            role: role.to_owned(),
            text,
            seq,
        });
    }
    if messages.len() > MESSAGE_LIMIT {
        messages.drain(..messages.len() - MESSAGE_LIMIT);
    }
    Ok(messages)
}

fn extract_user_request(content: &str) -> String {
    let mut blocks = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("<USER_REQUEST>") {
        let mut after = &rest[start + "<USER_REQUEST>".len()..];
        if let Some(stripped) = after.strip_prefix("\r\n") {
            after = stripped;
        } else if let Some(stripped) = after.strip_prefix('\n') {
            after = stripped;
        }
        let Some(end) = after.find("</USER_REQUEST>") else {
            let trimmed = after.trim();
            if !trimmed.is_empty() {
                blocks.push(trimmed);
            }
            break;
        };
        let mut block = &after[..end];
        if let Some(stripped) = block.strip_suffix("\r\n") {
            block = stripped;
        } else if let Some(stripped) = block.strip_suffix('\n') {
            block = stripped;
        }
        if !block.trim().is_empty() {
            blocks.push(block);
        }
        rest = &after[end + "</USER_REQUEST>".len()..];
    }
    if blocks.is_empty() {
        content.to_owned()
    } else {
        blocks.join("\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::SystemTime;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis();
            let path = std::env::temp_dir().join(format!(
                "agents-workbench-agy-{}-{millis}-{id}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn encode_field_varint(field: u32, value: u64, out: &mut Vec<u8>) {
        encode_varint(u64::from(field) << 3, out);
        encode_varint(value, out);
    }

    fn encode_field_bytes(field: u32, bytes: &[u8], out: &mut Vec<u8>) {
        encode_varint((u64::from(field) << 3) | 2, out);
        encode_varint(bytes.len() as u64, out);
        out.extend_from_slice(bytes);
    }

    fn encode_summary_entry(
        session_id: &str,
        workspace_uri: &str,
        step_count: u64,
        last_modified_secs: u64,
        parent_id: Option<&str>,
    ) -> Vec<u8> {
        let mut ts = Vec::new();
        encode_field_varint(1, last_modified_secs, &mut ts);
        encode_field_varint(2, 500_000_000, &mut ts);

        let mut ws = Vec::new();
        encode_field_bytes(1, workspace_uri.as_bytes(), &mut ws);

        let mut meta = Vec::new();
        if let Some(parent) = parent_id {
            encode_field_bytes(4, b"\n\x08research", &mut meta);
            encode_field_bytes(5, parent.as_bytes(), &mut meta);
            encode_field_bytes(6, parent.as_bytes(), &mut meta);
        } else {
            encode_field_bytes(6, session_id.as_bytes(), &mut meta);
        }
        encode_field_bytes(7, workspace_uri.as_bytes(), &mut meta);

        let mut summary = Vec::new();
        encode_field_varint(2, step_count, &mut summary);
        encode_field_bytes(3, &ts, &mut summary);
        encode_field_bytes(9, &ws, &mut summary);
        encode_field_bytes(17, &meta, &mut summary);

        let mut entry = Vec::new();
        encode_field_bytes(1, session_id.as_bytes(), &mut entry);
        encode_field_bytes(2, &summary, &mut entry);

        let mut outer = Vec::new();
        encode_field_bytes(1, &entry, &mut outer);
        outer
    }

    fn write_transcript(agy_root: &Path, session_id: &str, filename: &str, lines: &[String]) {
        let dir = agy_root
            .join("brain")
            .join(session_id)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(filename), lines.join("\n") + "\n").unwrap();
    }

    #[test]
    fn extracts_single_and_multi_block_user_requests() {
        let wrapped = "<USER_REQUEST>\n第一行\n第二行\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime\n</ADDITIONAL_METADATA>";
        assert_eq!(extract_user_request(wrapped), "第一行\n第二行");

        let multi = "<USER_REQUEST>\n问题一\n</USER_REQUEST>\n<ADDITIONAL_METADATA>a</ADDITIONAL_METADATA><USER_REQUEST>\n补充截图\n</USER_REQUEST>";
        assert_eq!(extract_user_request(multi), "问题一\n\n补充截图");

        assert_eq!(extract_user_request("plain text"), "plain text");
    }

    #[test]
    fn transcript_step_overflow_does_not_hide_following_messages() {
        let temp = TestDir::new();
        let transcript = temp.0.join("transcript.jsonl");
        let records: String = [u64::MAX, u64::MAX - 1, 2]
            .into_iter()
            .map(|index| {
                format!(
                    "{}\n",
                    serde_json::json!({
                        "type": "USER_INPUT",
                        "source": "USER_EXPLICIT",
                        "status": "DONE",
                        "step_index": index,
                        "content": "message"
                    })
                )
            })
            .collect();
        fs::write(&transcript, records).unwrap();
        let messages = read_transcript(&transcript).unwrap();
        assert_eq!(
            messages.iter().map(|item| item.seq).collect::<Vec<_>>(),
            [1, 2, 3]
        );
    }

    #[test]
    fn converts_percent_encoded_file_uris_and_matches_windows_paths() {
        let uri = "file:///F:/wx-writer-project/%E4%B8%AD%E6%96%87%20%E7%9B%AE%E5%BD%95";
        let path = file_uri_to_path(uri).unwrap();
        let targets = normalized_targets(Path::new(r"f:\WX-WRITER-PROJECT\中文 目录\"));
        assert!(matches_project(&path, &targets));
    }

    #[test]
    fn loads_top_level_project_conversations_and_skips_subagents_and_other_projects() {
        let temp = TestDir::new();
        let project = temp.0.join("wx-writer-project");
        let other = temp.0.join("other-project");
        let agy_root = temp.0.join("antigravity-cli");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::create_dir_all(&agy_root).unwrap();

        let project_uri = format!("file:///{}", project.to_string_lossy().replace('\\', "/"));
        let other_uri = format!("file:///{}", other.to_string_lossy().replace('\\', "/"));

        let mut pb = Vec::new();
        pb.extend(encode_summary_entry(
            "11111111-1111-1111-1111-111111111111",
            &project_uri,
            12,
            1_796_097_163,
            None,
        ));
        pb.extend(encode_summary_entry(
            "22222222-2222-2222-2222-222222222222",
            &project_uri,
            4,
            1_796_097_200,
            Some("11111111-1111-1111-1111-111111111111"),
        ));
        pb.extend(encode_summary_entry(
            "33333333-3333-3333-3333-333333333333",
            &other_uri,
            8,
            1_796_097_300,
            None,
        ));
        fs::write(agy_root.join("jetbox_summaries_proto.pb"), pb).unwrap();

        // Also test history.jsonl fallback for a conversation not yet in jetbox_summaries_proto.pb.
        fs::write(
            agy_root.join("history.jsonl"),
            serde_json::json!({
                "conversationId": "44444444-4444-4444-4444-444444444444",
                "workspace": project.to_string_lossy(),
                "timestamp": 1_796_098_000_000u64,
            })
            .to_string()
                + "\n",
        )
        .unwrap();

        write_transcript(
            &agy_root,
            "11111111-1111-1111-1111-111111111111",
            "transcript_full.jsonl",
            &[
                serde_json::json!({
                    "step_index": 0,
                    "source": "USER_EXPLICIT",
                    "type": "USER_INPUT",
                    "status": "DONE",
                    "content": "<USER_REQUEST>\n最近一次任务是什么？\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>"
                })
                .to_string(),
                serde_json::json!({
                    "step_index": 1,
                    "source": "MODEL",
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "content": "正在调用工具...",
                    "tool_calls": [{"id": "t1"}]
                })
                .to_string(),
                serde_json::json!({
                    "step_index": 3,
                    "source": "MODEL",
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "content": "主人，最近一次任务已完成。"
                })
                .to_string(),
                "{\"step_index\":4,\"type\":\"PLANNER_RESPONSE\",\"content\":\"unfinished".to_owned(),
            ],
        );
        write_transcript(
            &agy_root,
            "22222222-2222-2222-2222-222222222222",
            "transcript_full.jsonl",
            &[serde_json::json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "content": "subagent prompt"
            })
            .to_string()],
        );
        write_transcript(
            &agy_root,
            "33333333-3333-3333-3333-333333333333",
            "transcript_full.jsonl",
            &[serde_json::json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "content": "other project prompt"
            })
            .to_string()],
        );
        write_transcript(
            &agy_root,
            "44444444-4444-4444-4444-444444444444",
            "transcript.jsonl",
            &[serde_json::json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "content": "<USER_REQUEST>\n索引回退会话\n</USER_REQUEST>",
                "truncated_fields": ["content"]
            })
            .to_string()],
        );

        let mut loaded = list_conversations(&project, Some(&agy_root), |_| true);
        loaded.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        assert_eq!(loaded.len(), 2);

        assert_eq!(loaded[0].session_id, "11111111-1111-1111-1111-111111111111");
        assert_eq!(loaded[0].last_timestamp_ms, Some(1_796_097_163_500));
        let first = read_transcript(&loaded[0].transcript).unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].role, "user");
        assert_eq!(first[0].text, "最近一次任务是什么？");
        assert_eq!(first[0].seq, 1);
        assert_eq!(first[1].role, "assistant");
        assert_eq!(first[1].text, "主人，最近一次任务已完成。");
        assert_eq!(first[1].seq, 4);

        assert_eq!(loaded[1].session_id, "44444444-4444-4444-4444-444444444444");
        assert_eq!(loaded[1].last_timestamp_ms, Some(1_796_098_000_000));
        assert_eq!(
            read_transcript(&loaded[1].transcript).unwrap()[0].text,
            "索引回退会话\n\n[Antigravity 日志已截断此消息]"
        );
    }
}
