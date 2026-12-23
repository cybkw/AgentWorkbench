use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::antigravity_history;

const CATALOG_LIMIT: u64 = 1024 * 1024;
const HISTORY_LIMIT: u64 = 32 * 1024 * 1024;
const HISTORY_RECORD_LIMIT: usize = 100_000;
const HANDOVER_HISTORY_TAIL: u64 = 256 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Project {
    pub path: PathBuf,
    #[serde(default)]
    pub pinned: bool,
    /// Latest shell directory. `path` identifies the project and locates its history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<PathBuf>,
}

impl Project {
    pub fn working_dir(&self) -> &Path {
        self.working_dir
            .as_deref()
            .filter(|directory| self.contains_path(directory))
            .unwrap_or(&self.path)
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    pub fn contains_path(&self, candidate: &Path) -> bool {
        path_contains(&self.path, candidate)
    }
}

pub fn same_path(left: &Path, right: &Path) -> bool {
    match (normalize_path_key(left), normalize_path_key(right)) {
        (Some(a), Some(b)) => a == b,
        _ => left == right,
    }
}

pub fn path_contains(root: &Path, candidate: &Path) -> bool {
    let (Some(root), Some(candidate)) = (normalize_path_key(root), normalize_path_key(candidate))
    else {
        return false;
    };
    if root == candidate {
        return true;
    }
    let Some(rest) = candidate.strip_prefix(&root) else {
        return false;
    };
    let sep = if cfg!(windows) { '\\' } else { '/' };
    root.ends_with(sep) || rest.starts_with(sep)
}

pub fn normalized_path_len(path: &Path) -> usize {
    normalize_path_key(path).map_or(0, |key| key.len())
}

fn normalize_path_key(path: &Path) -> Option<String> {
    let text = path.to_str()?.trim();
    if text.is_empty() {
        return None;
    }
    #[cfg(windows)]
    {
        let mut normalized = text.replace('/', "\\").to_lowercase();
        if let Some(rest) = normalized.strip_prefix(r"\\?\unc\") {
            normalized = format!(r"\\{rest}");
        } else if let Some(rest) = normalized.strip_prefix(r"\\?\") {
            normalized = rest.to_owned();
        }
        if let Some(unc) = normalized.strip_prefix(r"\\") {
            let mut parts = unc.split('\\').filter(|part| !part.is_empty());
            let server = parts.next()?;
            let share = parts.next()?;
            let prefix = format!(r"\\{server}\{share}");
            let rest = parts.collect::<Vec<_>>();
            return fold_normalized_segments(&prefix, false, rest, '\\');
        }
        let bytes = normalized.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            let prefix = format!("{}:\\", char::from(bytes[0]));
            let rest = normalized[3..]
                .split('\\')
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>();
            return fold_normalized_segments(&prefix, true, rest, '\\');
        }
        None
    }
    #[cfg(not(windows))]
    {
        if !text.starts_with('/') {
            return None;
        }
        let rest = text[1..]
            .split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        fold_normalized_segments("/", true, rest, '/')
    }
}

fn fold_normalized_segments(
    prefix: &str,
    prefix_has_sep: bool,
    segments: Vec<&str>,
    sep: char,
) -> Option<String> {
    let mut stack: Vec<&str> = Vec::with_capacity(segments.len());
    for segment in segments {
        match segment {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }
    let mut out = prefix.to_owned();
    if !stack.is_empty() {
        if !prefix_has_sep {
            out.push(sep);
        }
        out.push_str(&stack.join(&sep.to_string()));
    }
    Some(out)
}

#[derive(Default, Debug, Deserialize, Serialize)]
pub struct Catalog {
    pub projects: Vec<Project>,
}

impl Catalog {
    pub fn ordered(&self) -> impl Iterator<Item = (usize, &Project)> {
        let projects = self.projects.iter().enumerate();
        projects
            .clone()
            .filter(|(_, project)| project.pinned)
            .chain(projects.filter(|(_, project)| !project.pinned))
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let Some(bytes) = read_optional(path, CATALOG_LIMIT)? else {
            return Ok(Self::default());
        };
        serde_json::from_slice(&bytes).map_err(|error| invalid(path, error))
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| invalid(path, error))?;
        write_atomic(path, &bytes, CATALOG_LIMIT)
    }

    pub fn import(path: &Path, directory: &Path) -> io::Result<Project> {
        Self::edit(path, |catalog| {
            let count = catalog.projects.len();
            let index = catalog.add(directory)?;
            Ok((catalog.projects[index].clone(), index == count))
        })
    }

    pub fn set_pinned(path: &Path, directory: &Path, pinned: bool) -> io::Result<()> {
        Self::edit(path, |catalog| {
            let project = catalog
                .projects
                .iter_mut()
                .find(|project| project.path == directory)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "项目已关闭"))?;
            let changed = project.pinned != pinned;
            project.pinned = pinned;
            Ok(((), changed))
        })
    }

    pub fn close(path: &Path, directory: &Path) -> io::Result<()> {
        Self::edit(path, |catalog| {
            let count = catalog.projects.len();
            catalog.projects.retain(|project| project.path != directory);
            Ok(((), catalog.projects.len() != count))
        })
    }

    pub fn save_working_dirs(
        path: &Path,
        mut updates: HashMap<PathBuf, Option<PathBuf>>,
    ) -> io::Result<()> {
        Self::edit(path, |catalog| {
            let mut changed = false;
            for project in &mut catalog.projects {
                if let Some(directory) = updates.remove(&project.path) {
                    let directory = directory
                        .filter(|dir| project.contains_path(dir) && !same_path(&project.path, dir));
                    if project.working_dir != directory {
                        project.working_dir = directory;
                        changed = true;
                    }
                }
            }
            Ok(((), changed))
        })
    }

    fn edit<T>(
        path: &Path,
        change: impl FnOnce(&mut Self) -> io::Result<(T, bool)>,
    ) -> io::Result<T> {
        let _lock = lock_for_edit(path)?;
        let mut saved = Self::load(path)?;
        let (result, changed) = change(&mut saved)?;
        if changed {
            saved.save(path)?;
        }
        Ok(result)
    }

    pub fn add(&mut self, path: &Path) -> io::Result<usize> {
        let path = path.canonicalize()?;
        if !path.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} 不是项目文件夹", path.display()),
            ));
        }
        let path = process_compatible_path(path);
        if let Some(index) = self
            .projects
            .iter()
            .position(|project| same_path(&project.path, &path))
        {
            return Ok(index);
        }
        let index = self.projects.len();
        self.projects.push(Project {
            path,
            pinned: false,
            working_dir: None,
        });
        Ok(index)
    }
}

pub fn canonical_compatible_path(path: &Path) -> PathBuf {
    path.canonicalize()
        .map(process_compatible_path)
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(windows)]
fn process_compatible_path(path: PathBuf) -> PathBuf {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path;
    };
    let mut candidate = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            let mut candidate = PathBuf::from(r"\\");
            candidate.push(server);
            candidate.push(share);
            candidate
        }
        _ => return path,
    };
    candidate.push(components.as_path());
    // Standard paths work with more CLI tools. Preserve the verbatim form when
    // it is needed to address the original directory.
    if candidate.as_os_str().encode_wide().count() < 260
        && candidate
            .canonicalize()
            .is_ok_and(|reopened| reopened == path)
    {
        candidate
    } else {
        path
    }
}

#[cfg(not(windows))]
fn process_compatible_path(path: PathBuf) -> PathBuf {
    path
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
pub struct Message {
    pub role: String,
    pub text: String,
    pub seq: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Conversation {
    pub agent: String,
    pub session_id: String,
    pub cwd: Option<PathBuf>,
    pub messages: Vec<Message>,
    pub(crate) body: Option<ConversationBody>,
}

impl Conversation {
    pub fn title(&self) -> String {
        match &self.body {
            Some(body) => body.title.clone(),
            None => message_title(&self.messages),
        }
        .unwrap_or_else(|| truncate_title(&self.session_id))
    }

    pub fn message_count(&self) -> Option<usize> {
        self.body
            .as_ref()
            .map_or(Some(self.messages.len()), |body| body.message_count)
    }

    pub fn message_source(&self) -> Option<ConversationSource> {
        let body = self.body.as_ref()?;
        (!body.loaded).then(|| body.source.clone())
    }

    pub fn messages_loaded(&self) -> bool {
        self.body.as_ref().is_none_or(|body| body.loaded)
    }

    pub fn resume_cwd_pending(&self) -> bool {
        self.body
            .as_ref()
            .is_some_and(|body| body.resume_cwd_pending)
    }

    pub fn load_messages(&mut self, contents: ConversationMessages) {
        if let Some(body) = &mut self.body {
            body.loaded = true;
            body.resume_cwd_pending = false;
            body.title = message_title(&contents.messages);
            body.message_count = Some(contents.messages.len());
        }
        self.cwd = contents.cwd;
        self.messages = contents.messages;
    }

    pub fn release_messages(&mut self) {
        if let Some(body) = &mut self.body {
            body.loaded = false;
            self.messages = Vec::new();
        }
    }
}

pub(crate) fn prompt_title(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(truncate_title)
}

fn message_title(messages: &[Message]) -> Option<String> {
    messages
        .iter()
        .filter(|message| message.role == "user")
        .find_map(|message| prompt_title(&message.text))
}

fn truncate_title(text: &str) -> String {
    let mut chars = text.chars();
    let mut title: String = chars.by_ref().take(72).collect();
    if chars.next().is_some() {
        title.push('…');
    }
    title
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationSource {
    ledger: Option<LedgerSource>,
    native: Option<NativeSource>,
}

pub struct ConversationMessages {
    messages: Vec<Message>,
    cwd: Option<PathBuf>,
}

impl ConversationSource {
    pub fn read(self, agent: &str, session_id: &str) -> io::Result<ConversationMessages> {
        if let Some(native) = self.native {
            match antigravity_history::read_transcript(&native.path) {
                Ok(messages) if !messages.is_empty() || self.ledger.is_none() => {
                    return Ok(ConversationMessages {
                        messages,
                        cwd: Some(native.cwd),
                    });
                }
                Err(error) if self.ledger.is_none() => return Err(error),
                _ => {}
            }
        }
        let ledger = self.ledger.expect("indexed conversation has a source");
        let messages = ledger.read(agent, session_id)?;
        Ok(ConversationMessages {
            messages,
            cwd: ledger.cwd,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ConversationBody {
    source: ConversationSource,
    title: Option<String>,
    message_count: Option<usize>,
    loaded: bool,
    resume_cwd_pending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LedgerSource {
    path: Arc<Path>,
    messages: Arc<[LedgerMessage]>,
    cwd: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NativeSource {
    path: PathBuf,
    cwd: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
struct LedgerMessage {
    offset: u64,
    len: usize,
    seq: u64,
}

impl LedgerSource {
    fn read(&self, agent: &str, session_id: &str) -> io::Result<Vec<Message>> {
        let file = File::open(&self.path)?;
        lock_file(&file, &self.path, true)?;
        let mut file = BufReader::with_capacity(64 * 1024, file);
        let mut offset = 0;
        let mut line = Vec::new();
        self.messages
            .iter()
            .map(|location| {
                if offset == 0 {
                    file.seek(SeekFrom::Start(location.offset))?;
                } else if location.offset != offset {
                    file.seek_relative((location.offset - offset) as i64)?;
                }
                line.resize(location.len, 0);
                file.read_exact(&mut line)?;
                offset = location.offset + location.len as u64;
                let record: HistoryRecord =
                    serde_json::from_slice(&line).map_err(|error| invalid(&self.path, error))?;
                if record.agent != agent
                    || record.session_id != session_id
                    || record.message.seq != location.seq
                {
                    return Err(invalid(&self.path, "对话记录已变更，请刷新后再试"));
                }
                Ok(record.message)
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct HistoryRecord {
    agent: String,
    session_id: String,
    cwd: Option<serde_json::Value>,
    #[serde(default)]
    timestamp_ms: Option<u64>,
    #[serde(flatten)]
    message: Message,
}

#[derive(Debug, Default)]
pub struct HistorySnapshot {
    pub conversations: Vec<Conversation>,
    pub limited: bool,
}

/// Use the same offsets and native fallback as the detail view. The worker
/// keeps only the matching indices, never an additional cache of transcripts.
pub struct SearchDocument {
    agent: String,
    session_id: String,
    title: String,
    source: Option<ConversationSource>,
    inline: Vec<String>,
}

#[derive(Default)]
pub struct HistoryMatches {
    pub indices: HashSet<usize>,
    pub unreadable: usize,
}

impl HistorySnapshot {
    pub fn search_documents(&self) -> Arc<[SearchDocument]> {
        self.conversations
            .iter()
            .map(|conv| SearchDocument {
                agent: conv.agent.clone(),
                session_id: conv.session_id.clone(),
                title: conv.title(),
                source: conv.body.as_ref().map(|body| body.source.clone()),
                inline: if conv.body.is_none() {
                    conv.messages
                        .iter()
                        .map(|message| message.text.clone())
                        .collect()
                } else {
                    Vec::new()
                },
            })
            .collect()
    }
}

pub fn search_history(
    documents: &[SearchDocument],
    query: &str,
    cancelled: impl Fn() -> bool,
) -> Option<HistoryMatches> {
    let mut hits = HistoryMatches::default();
    let needle = query.to_lowercase();
    let matches = |s: &str| s.contains(&needle) || s.to_lowercase().contains(&needle);
    for (index, doc) in documents.iter().enumerate() {
        if cancelled() {
            return None;
        }
        if matches(&doc.title) || matches(&doc.session_id) || doc.inline.iter().any(|s| matches(s))
        {
            hits.indices.insert(index);
        } else if let Some(source) = &doc.source {
            match source.clone().read(&doc.agent, &doc.session_id) {
                Ok(contents) if contents.messages.iter().any(|m| matches(&m.text)) => {
                    hits.indices.insert(index);
                }
                Err(_) => hits.unreadable += 1,
                _ => {}
            }
        }
    }
    Some(hits)
}

#[derive(Default)]
struct GroupedConversation {
    messages: Vec<LedgerMessage>,
    title: Option<String>,
    cwd: Option<PathBuf>,
    last_timestamp_ms: Option<u64>,
    native: Option<NativeSource>,
}

type GroupedConversations = HashMap<(String, String), GroupedConversation>;

type DeletedConversations = BTreeMap<PathBuf, BTreeSet<(String, String)>>;

fn deletion_project_key(project: &Path) -> PathBuf {
    normalize_path_key(project).map_or_else(|| project.to_path_buf(), PathBuf::from)
}

fn read_deleted_conversations(path: &Path) -> io::Result<DeletedConversations> {
    let Some(bytes) = read_optional(path, HISTORY_LIMIT)? else {
        return Ok(BTreeMap::new());
    };
    serde_json::from_slice(&bytes).map_err(|error| invalid(path, error))
}

pub fn delete_conversation(
    path: &Path,
    project: &Path,
    agent: String,
    session_id: String,
) -> io::Result<()> {
    let _lock = lock_for_edit(path)?;
    let mut deleted = read_deleted_conversations(path)?;
    if deleted
        .entry(deletion_project_key(project))
        .or_default()
        .insert((agent, session_id))
    {
        let bytes = serde_json::to_vec(&deleted).map_err(|error| invalid(path, error))?;
        write_atomic(path, &bytes, HISTORY_LIMIT)?;
    }
    Ok(())
}

/// Discover sessions and index ledger offsets. Read the chosen body separately.
pub fn load_history(project: &Path, deletions: Option<&Path>) -> io::Result<HistorySnapshot> {
    let agy_root = antigravity_history::default_root();
    load_history_with_agy_root(project, agy_root.as_deref(), deletions)
}

pub fn latest_history_seq(project_path: &Path) -> u64 {
    #[derive(Deserialize)]
    struct Sequence {
        seq: u64,
    }

    let tail = read_handover_history_tail(project_path).unwrap_or_default();
    tail.split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<Sequence>(line).ok())
        .map(|record| record.seq)
        .max()
        .unwrap_or(0)
}

pub fn find_handover_reply_in_ledger(
    project_path: &Path,
    agent_key: &str,
    nonce: &str,
    baseline_seq: u64,
) -> Option<String> {
    #[derive(Deserialize)]
    struct HandoverRecord<'a> {
        seq: u64,
        agent: &'a str,
        session_id: &'a str,
        role: &'a str,
        #[serde(borrow)]
        text: std::borrow::Cow<'a, str>,
        reply_to: Option<u64>,
        turn_id: Option<&'a str>,
    }

    if nonce.is_empty() {
        return None;
    }
    let tail = read_handover_history_tail(project_path).ok()?;
    let records: Vec<_> = tail
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<HandoverRecord<'_>>(line).ok())
        .filter(|record| record.seq > baseline_seq && record.agent == agent_key)
        .collect();
    let user = records
        .iter()
        .filter(|record| record.role == "user" && record.text.contains(nonce))
        .max_by_key(|record| record.seq)?;
    records
        .iter()
        .filter(|record| {
            record.role == "assistant"
                && record.seq > user.seq
                && record.session_id == user.session_id
                && !record.text.trim().is_empty()
                && (record.reply_to == Some(user.seq)
                    || (user.turn_id.is_some() && record.turn_id == user.turn_id))
        })
        .max_by_key(|record| record.seq)
        .map(|record| record.text.to_string())
}

fn read_handover_history_tail(project_path: &Path) -> io::Result<Vec<u8>> {
    let path = project_path.join(".agents-go").join("history.jsonl");
    let mut file = File::open(&path)?;
    lock_file(&file, &path, true)?;
    let size = file.metadata()?.len();
    // Reserve one byte of the window to check whether the first line is complete.
    let offset = size.saturating_sub(HANDOVER_HISTORY_TAIL - 1);
    let has_boundary = size > HANDOVER_HISTORY_TAIL;
    let mut boundary = *b"\n";
    if has_boundary {
        file.seek(SeekFrom::Start(offset - 1))?;
        file.read_exact(&mut boundary)?;
    }
    let mut tail = Vec::new();
    file.take(if has_boundary {
        HANDOVER_HISTORY_TAIL - 1
    } else {
        HANDOVER_HISTORY_TAIL
    })
    .read_to_end(&mut tail)?;
    if boundary[0] != b'\n' {
        let end = tail
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(tail.len(), |index| index + 1);
        tail.drain(..end);
    }
    Ok(tail)
}

fn load_history_with_agy_root(
    project: &Path,
    agy_root: Option<&Path>,
    deletions: Option<&Path>,
) -> io::Result<HistorySnapshot> {
    let ledger_root =
        awok::project_context::project_root(project).unwrap_or_else(|_| project.to_path_buf());
    let path = ledger_root.join(".agents-go").join("history.jsonl");
    let deleted = match deletions {
        Some(path) => read_deleted_conversations(path)?
            .remove(&deletion_project_key(project))
            .unwrap_or_default(),
        None => BTreeSet::new(),
    };
    let (mut grouped, limited) =
        index_ledger(&path, HISTORY_LIMIT, HISTORY_RECORD_LIMIT, &deleted)?;
    let deleted_native: HashSet<&str> = deleted
        .iter()
        .filter_map(|(agent, session_id)| (agent == "agy").then_some(session_id.as_str()))
        .collect();
    for native in antigravity_history::list_conversations(project, agy_root, |session_id| {
        !deleted_native.contains(session_id)
    }) {
        let entry = grouped
            .entry(("agy".to_owned(), native.session_id))
            .or_default();
        entry.native = Some(NativeSource {
            path: native.transcript,
            cwd: native.cwd,
        });
        entry.title = native.title.or(entry.title.take());
        entry.last_timestamp_ms = entry.last_timestamp_ms.max(native.last_timestamp_ms);
    }
    Ok(finalize_snapshot(grouped, limited, &path))
}

#[cfg(test)]
fn read_history(path: &Path, byte_limit: u64, record_limit: usize) -> io::Result<HistorySnapshot> {
    let (grouped, limited) = index_ledger(path, byte_limit, record_limit, &BTreeSet::new())?;
    materialize_history(finalize_snapshot(grouped, limited, path))
}

fn index_ledger(
    path: &Path,
    byte_limit: u64,
    record_limit: usize,
    deleted: &BTreeSet<(String, String)>,
) -> io::Result<(GroupedConversations, bool)> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((HashMap::new(), false));
        }
        Err(error) => return Err(error),
    };
    lock_file(&file, path, true)?;
    let size = file.metadata()?.len();
    let offset = size.saturating_sub(byte_limit);
    let mut boundary = *b"\n";
    if offset != 0 {
        // Inspect the preceding byte to keep the first record when the window starts on a line.
        file.seek(SeekFrom::Start(offset - 1))?;
        file.read_exact(&mut boundary)?;
    }
    let mut bytes = vec![0; (size - offset) as usize];
    file.read_exact(&mut bytes)?;
    drop(file);
    let bytes = if boundary[0] == b'\n' {
        &bytes[..]
    } else {
        // A single record larger than the window can occupy the entire tail.
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(&[][..], |end| &bytes[end + 1..])
    };

    let mut lines = bytes.split_inclusive(|byte| *byte == b'\n');
    // Only a trailing JSON fragment that ends at EOF can be an in-flight append.
    let trailing = if bytes.ends_with(b"\n") {
        None
    } else {
        lines
            .next_back()
            .map(|line| (line, serde_json::from_slice::<HistoryRecord>(line)))
            .filter(|(_, record)| !matches!(record, Err(error) if error.is_eof()))
    };
    let complete_count = lines.clone().count();
    let skipped = (complete_count + usize::from(trailing.is_some())).saturating_sub(record_limit);
    let records = lines
        .scan(size - bytes.len() as u64, |offset, line| {
            let start = *offset;
            *offset += line.len() as u64;
            Some((start, line))
        })
        .enumerate()
        .skip(skipped)
        .map(|(index, (offset, line))| (index, offset, line.len(), serde_json::from_slice(line)))
        .chain(
            trailing.into_iter().map(|(line, record)| {
                (complete_count, size - line.len() as u64, line.len(), record)
            }),
        );
    let mut grouped = HashMap::<(String, String), GroupedConversation>::new();
    let mut last_seq = 0;
    let scope = if offset == 0 { "" } else { "最近记录" };
    for (index, offset, len, record) in records {
        let line_number = index + 1;
        let record = record.map_err(|error| {
            invalid(path, format!("{scope}第 {line_number} 行无法读取：{error}"))
        })?;
        if record.message.seq <= last_seq
            || record.agent.trim().is_empty()
            || record.session_id.trim().is_empty()
            || record.message.role.trim().is_empty()
        {
            return Err(invalid(
                path,
                format!("{scope}第 {line_number} 行的会话字段无效"),
            ));
        }
        last_seq = record.message.seq;
        let key = (record.agent, record.session_id);
        if deleted.contains(&key) {
            continue;
        }
        let entry = grouped.entry(key).or_default();
        if entry.title.is_none() && record.message.role == "user" {
            entry.title = prompt_title(&record.message.text);
        }
        entry.messages.push(LedgerMessage {
            offset,
            len,
            seq: last_seq,
        });
        if let Some(ts) = record.timestamp_ms {
            entry.last_timestamp_ms = Some(entry.last_timestamp_ms.map_or(ts, |old| old.max(ts)));
        }
        if let Some(directory) = record.cwd {
            // An invalid optional directory shouldn't hide otherwise readable history.
            // An empty path marks the record as unavailable for resume.
            entry.cwd = Some(match directory {
                serde_json::Value::String(directory) => PathBuf::from(directory),
                _ => PathBuf::new(),
            });
        }
    }
    Ok((grouped, offset != 0 || skipped != 0))
}

fn finalize_snapshot(grouped: GroupedConversations, limited: bool, path: &Path) -> HistorySnapshot {
    let path: Arc<Path> = Arc::from(path);
    let mut items: Vec<_> = grouped
        .into_iter()
        .map(|((agent, session_id), entry)| {
            let last_seq = entry.messages.last().map_or(0, |message| message.seq);
            let message_count = entry.native.is_none().then_some(entry.messages.len());
            let cwd = entry
                .native
                .as_ref()
                .map(|native| native.cwd.clone())
                .or_else(|| entry.cwd.clone());
            let ledger = (!entry.messages.is_empty()).then(|| LedgerSource {
                path: path.clone(),
                messages: entry.messages.into(),
                cwd: entry.cwd,
            });
            // A missing or unreadable native transcript can fall back to the ledger.
            // Only wait for that decision when it can change the resume directory.
            let resume_cwd_pending =
                entry
                    .native
                    .as_ref()
                    .zip(ledger.as_ref())
                    .is_some_and(|(native, ledger)| {
                        !ledger.cwd.as_deref().is_some_and(|ledger_cwd| {
                            [native.cwd.as_path(), ledger_cwd].into_iter().all(|path| {
                                path.is_absolute()
                                    && !path.to_string_lossy().chars().any(char::is_control)
                            }) && same_path(&native.cwd, ledger_cwd)
                        })
                    });
            (
                entry.last_timestamp_ms.unwrap_or(0),
                last_seq,
                Conversation {
                    agent,
                    session_id,
                    cwd,
                    messages: Vec::new(),
                    body: Some(ConversationBody {
                        source: ConversationSource {
                            ledger,
                            native: entry.native,
                        },
                        title: entry.title,
                        message_count,
                        loaded: false,
                        resume_cwd_pending,
                    }),
                },
            )
        })
        .collect();
    items.sort_unstable_by(|left, right| {
        (right.0, right.1)
            .cmp(&(left.0, left.1))
            .then_with(|| left.2.session_id.cmp(&right.2.session_id))
    });
    HistorySnapshot {
        conversations: items.into_iter().map(|(_, _, conv)| conv).collect(),
        limited,
    }
}

#[cfg(test)]
fn materialize_history(mut snapshot: HistorySnapshot) -> io::Result<HistorySnapshot> {
    for conversation in &mut snapshot.conversations {
        if let Some(source) = conversation.message_source() {
            conversation.load_messages(source.read(&conversation.agent, &conversation.session_id)?);
        }
    }
    Ok(snapshot)
}

fn lock_file(file: &File, path: &Path, shared: bool) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let result = if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match result {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("文件正在使用，请稍后刷新：{}", path.display()),
                ));
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn ensure_parent_dir(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

pub(crate) fn lock_for_edit(path: &Path) -> io::Result<File> {
    ensure_parent_dir(path)?;
    let lock_path = path.with_extension("lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    lock_file(&lock, &lock_path, false)?;
    Ok(lock)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8], limit: u64) -> io::Result<()> {
    if bytes.len() as u64 > limit {
        return Err(limit_error(path, limit));
    }
    ensure_parent_dir(path)?;
    // The temporary file must be a sibling so rename can replace the file atomically.
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let (staged, mut file) = loop {
        let suffix = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let staged = path.with_extension(format!("{}.{}.tmp", std::process::id(), suffix));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
        {
            Ok(file) => break (staged, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&staged, path));
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

pub(crate) fn read_optional(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() > limit {
        return Err(limit_error(path, limit));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(limit_error(path, limit));
    }
    Ok(Some(bytes))
}

fn limit_error(path: &Path, limit: u64) -> io::Error {
    invalid(path, format!("文件超过 {limit} 字节"))
}

fn invalid(path: &Path, error: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}：{error}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            use std::time::{SystemTime, UNIX_EPOCH};

            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis();
            let path = std::env::temp_dir().join(format!(
                "agents-workbench-projects-{}-{millis}-{id}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn project(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir(&path).unwrap();
            path
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn record(seq: u64, agent: &str, session_id: &str, role: &str, text: &str) -> String {
        serde_json::json!({
            "seq": seq,
            "agent": agent,
            "session_id": session_id,
            "role": role,
            "text": text,
            "timestamp_ms": 1_700_000_000_000u64 + seq,
            "cwd": "F:/项目",
            "reply_to": null,
        })
        .to_string()
    }

    fn write_history(project: &Path, bytes: impl AsRef<[u8]>) -> PathBuf {
        let directory = project.join(".agents-go");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("history.jsonl");
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn handover_ledger_matches_only_new_replies_to_the_marked_request() {
        let temp = TestDirectory::new();
        let nonce = "1b2c3d4e";
        let event = |seq, session, role, text, reply_to: Option<u64>, turn_id: Option<&str>| {
            serde_json::json!({
                "seq": seq,
                "agent": "codex",
                "session_id": session,
                "role": role,
                "text": text,
                "reply_to": reply_to,
                "turn_id": turn_id,
            })
            .to_string()
        };
        let history = [
            event(1, "previous", "user", nonce, None, Some("previous/1")),
            event(2, "previous", "assistant", "过期摘要", Some(1), None),
            event(3, "source", "user", nonce, None, Some("same-turn")),
            event(4, "other", "user", "普通任务", None, Some("same-turn")),
            event(
                5,
                "other",
                "assistant",
                "另一个会话的摘要",
                Some(3),
                Some("same-turn"),
            ),
            event(
                6,
                "source",
                "assistant",
                "正确摘要\n包含换行",
                Some(3),
                None,
            ),
            event(
                7,
                "source",
                "assistant",
                "之前任务的旧回复",
                Some(1),
                Some("older"),
            ),
        ];
        let mut contents = "x".repeat(HANDOVER_HISTORY_TAIL as usize);
        contents.push('\n');
        contents.push_str(&history.join("\n"));
        contents.push_str("\n{\"seq\":999,\"agent\":\"codex\"");
        assert_eq!(latest_history_seq(&temp.0), 0);
        write_history(&temp.0, contents);
        assert_eq!(latest_history_seq(&temp.0), 7);
        assert_eq!(
            find_handover_reply_in_ledger(&temp.0, "codex", nonce, 2).as_deref(),
            Some("正确摘要\n包含换行")
        );
        assert_eq!(
            find_handover_reply_in_ledger(&temp.0, "codex", nonce, 3),
            None
        );
        assert_eq!(
            find_handover_reply_in_ledger(&temp.0, "claude", nonce, 2),
            None
        );

        let by_turn = [
            history[2].clone(),
            history[4].clone(),
            event(
                8,
                "source",
                "assistant",
                "通过同一轮标识关联",
                None,
                Some("same-turn"),
            ),
        ];
        write_history(&temp.0, by_turn.join("\n"));
        assert_eq!(
            find_handover_reply_in_ledger(&temp.0, "codex", nonce, 2).as_deref(),
            Some("通过同一轮标识关联")
        );
    }

    #[test]
    fn catalog_persists_canonical_projects_and_replaces_existing_file() {
        let temp = TestDirectory::new();
        let path = temp.0.join("state/catalog.json");
        let project = temp.project("中文 项目");
        let mut catalog = Catalog::load(&path).unwrap();
        assert_eq!(catalog.add(&project).unwrap(), 0);
        assert_eq!(catalog.add(&project.join(".")).unwrap(), 0);
        assert!(!project.join(".agents-go").exists());
        catalog.save(&path).unwrap();
        let mut catalog = Catalog::load(&path).unwrap();
        assert_eq!(catalog.projects[0].name(), "中文 项目");
        assert_eq!(catalog.add(&temp.project("Other")).unwrap(), 1);
        catalog.save(&path).unwrap();
        assert_eq!(Catalog::load(&path).unwrap().projects, catalog.projects);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn catalog_preserves_invalid_state_for_diagnosis() {
        let temp = TestDirectory::new();
        let path = temp.0.join("catalog.json");
        fs::write(&path, b"invalid json").unwrap();
        assert_eq!(
            Catalog::load(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), b"invalid json");
    }

    #[test]
    fn saved_working_directory_stays_within_project_and_keeps_project_name_locked() {
        let temp = TestDirectory::new();
        let storage = temp.0.join("catalog.json");
        let root = Catalog::import(&storage, &temp.project("Project"))
            .unwrap()
            .path;
        let subdir = root.join("src");
        fs::create_dir_all(&subdir).unwrap();
        let other = Catalog::import(&storage, &temp.project("Other"))
            .unwrap()
            .path;
        Catalog::set_pinned(&storage, &root, true).unwrap();
        assert_eq!(
            Catalog::load(&storage).unwrap().projects[0].working_dir(),
            root
        );

        // An in-project subdirectory is saved, while the project's name remains locked to its root.
        let updates = HashMap::from([(root.clone(), Some(subdir.clone()))]);
        Catalog::save_working_dirs(&storage, updates).unwrap();
        let saved = Catalog::load(&storage).unwrap();
        assert_eq!(saved.projects[0].path, root);
        assert_eq!(saved.projects[0].working_dir(), subdir);
        assert_eq!(saved.projects[0].name(), "Project");
        assert!(saved.projects[0].pinned);
        assert_eq!(saved.projects[1].working_dir(), other);
        assert!(saved.projects[1].working_dir.is_none());

        // Attempting to persist an outside directory is ignored (clears to None / project root).
        let outside_updates = HashMap::from([(root.clone(), Some(other.clone()))]);
        Catalog::save_working_dirs(&storage, outside_updates.clone()).unwrap();
        let saved = Catalog::load(&storage).unwrap();
        assert_eq!(saved.projects[0].working_dir(), root);
        assert!(saved.projects[0].working_dir.is_none());
        assert_eq!(saved.projects[0].name(), "Project");

        // Legacy catalogs containing an outside working_dir fall back to the project root safely.
        let legacy = Project {
            path: root.clone(),
            pinned: false,
            working_dir: Some(other.clone()),
        };
        assert_eq!(legacy.name(), "Project");
        assert_eq!(legacy.working_dir(), root);
        assert!(!legacy.contains_path(&temp.0.join("Project2")));

        Catalog::close(&storage, &root).unwrap();
        Catalog::save_working_dirs(&storage, outside_updates).unwrap();
        let saved = Catalog::load(&storage).unwrap();
        assert_eq!(saved.projects.len(), 1);
        assert_eq!(saved.projects[0].path, other);
    }

    #[test]
    fn path_normalization_handles_windows_variants_and_rejects_parent_escape() {
        assert!(same_path(
            Path::new(r"F:\Project\src"),
            Path::new(r"f:/project//src/.\")
        ));
        assert!(same_path(
            Path::new(r"\\?\F:\Project\src"),
            Path::new(r"F:\Project\sub\..\src")
        ));
        assert!(same_path(
            Path::new(r"\\?\unc\Server\Share\Repo\"),
            Path::new(r"\\server\share\repo")
        ));
        assert!(path_contains(
            Path::new(r"F:\Project"),
            Path::new(r"f:/project/src")
        ));
        assert!(path_contains(Path::new(r"F:\"), Path::new(r"F:\Project")));
        assert!(!path_contains(
            Path::new(r"F:\Project"),
            Path::new(r"F:\Project\..\Other")
        ));
        assert!(!path_contains(
            Path::new(r"F:\Project"),
            Path::new(r"F:\Project2")
        ));
        assert!(!path_contains(
            Path::new(r"F:\Project"),
            Path::new(r"F:\..\Project")
        ));
    }

    #[test]
    fn project_pins_survive_reload_and_close_preserves_history() {
        let temp = TestDirectory::new();
        let storage = temp.0.join("catalog.json");
        let first = temp.project("Alpha");
        let beta = temp.project("Beta");
        let gamma = temp.project("Gamma");
        let history = write_history(&beta, b"local history");
        fs::write(
            &storage,
            serde_json::json!({
                "projects": [{"path": first}, {"path": beta}, {"path": gamma}]
            })
            .to_string(),
        )
        .unwrap();
        let catalog = Catalog::load(&storage).unwrap();
        assert!(catalog.projects.iter().all(|project| !project.pinned));
        let order = |catalog: Catalog| {
            catalog
                .ordered()
                .map(|(_, project)| project.name())
                .collect::<Vec<_>>()
        };
        Catalog::set_pinned(&storage, &gamma, true).unwrap();
        Catalog::set_pinned(&storage, &beta, true).unwrap();
        assert_eq!(
            order(Catalog::load(&storage).unwrap()),
            ["Beta", "Gamma", "Alpha"]
        );
        Catalog::set_pinned(&storage, &beta, false).unwrap();
        assert_eq!(
            order(Catalog::load(&storage).unwrap()),
            ["Gamma", "Alpha", "Beta"]
        );
        Catalog::close(&storage, &beta).unwrap();
        assert_eq!(order(Catalog::load(&storage).unwrap()), ["Gamma", "Alpha"]);
        assert_eq!(fs::read(history).unwrap(), b"local history");
        assert!(!Catalog::import(&storage, &beta).unwrap().pinned);
        assert_eq!(
            order(Catalog::load(&storage).unwrap()),
            ["Gamma", "Alpha", "Beta"]
        );
    }

    #[test]
    fn catalog_imports_from_concurrent_windows_without_losing_projects() {
        let temp = TestDirectory::new();
        let storage = temp.0.join("catalog.json");
        let first = temp.project("One");
        let second = temp.project("Two");
        std::thread::scope(|scope| {
            let a = scope.spawn(|| Catalog::import(&storage, &first).unwrap());
            let b = scope.spawn(|| Catalog::import(&storage, &second).unwrap());
            a.join().unwrap();
            b.join().unwrap();
        });
        Catalog::import(&storage, &first.join(".")).unwrap();
        let mut names = Catalog::load(&storage)
            .unwrap()
            .projects
            .iter()
            .map(Project::name)
            .collect::<Vec<_>>();
        names.sort_unstable();
        assert_eq!(names, ["One", "Two"]);
    }

    #[test]
    fn history_retries_while_a_writer_has_the_ledger_locked() {
        let temp = TestDirectory::new();
        let row = record(1, "codex", "id", "user", "完成");
        let path = write_history(&temp.0, format!("{row}\n"));
        let writer = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        writer.lock().unwrap();
        let project = &temp.0;
        std::thread::scope(|scope| {
            let (started, waiting) = std::sync::mpsc::sync_channel(0);
            let read = scope.spawn(move || {
                started.send(()).unwrap();
                load_history(project, None).unwrap()
            });
            waiting.recv().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            writer.unlock().unwrap();
            assert_eq!(read.join().unwrap().conversations[0].title(), "完成");
        });
    }

    #[test]
    fn history_search_reads_lazy_bodies_without_materializing_the_snapshot() {
        let temp = TestDirectory::new();
        let project = temp.project("search");
        let records = [
            record(1, "codex", "c1", "user", "第一个标题"),
            record(2, "codex", "c1", "assistant", "具体结果 Delta"),
            record(3, "claude", "c2", "user", "第二个标题"),
        ]
        .join("\n");
        write_history(&project, records);
        let snapshot = load_history_with_agy_root(&project, None, None).unwrap();
        let docs = snapshot.search_documents();
        for (term, idx) in [("DELTA", 1), ("标题", 0), ("c2", 0), ("具体结果", 1)] {
            let hits = search_history(&docs, term, || false).unwrap();
            assert_eq!(hits.unreadable, 0);
            assert!(hits.indices.contains(&idx));
            assert_eq!(hits.indices.len(), if term == "标题" { 2 } else { 1 });
        }
        assert!(
            search_history(&docs, "no-match", || false)
                .unwrap()
                .indices
                .is_empty()
        );
        assert!(search_history(&docs, "标题", || true).is_none());
        assert!(snapshot.conversations.iter().all(|c| !c.messages_loaded()));
    }

    #[test]
    fn history_is_project_local_and_grouped_newest_first() {
        let temp = TestDirectory::new();
        let first = temp.project("first");
        let second = temp.project("second");
        let mut changed_directory: serde_json::Value =
            serde_json::from_str(&record(3, "codex", "same", "assistant", "第一行\n第二行"))
                .unwrap();
        changed_directory["cwd"] = serde_json::json!(r"F:\新目录");
        let ledger = [
            record(1, "codex", "same", "user", "\n开始\n第二行"),
            record(2, "claude", "same", "user", "另一个 CLI"),
            changed_directory.to_string(),
            String::new(),
        ]
        .join("\n");
        let source = write_history(&first, &ledger);
        assert!(
            load_history(&second, None)
                .unwrap()
                .conversations
                .is_empty()
        );
        assert!(!second.join(".agents-go").exists());
        write_history(
            &second,
            format!("{}\n", record(1, "codex", "same", "user", "独立")),
        );

        let HistorySnapshot {
            conversations: mut first_history,
            limited,
        } = load_history(&first, None).unwrap();
        assert!(!limited);
        let second_history = load_history(&second, None).unwrap().conversations;
        assert_eq!(first_history.len(), 2);
        assert_eq!(first_history[0].agent, "codex");
        assert_eq!(first_history[0].title(), "开始");
        assert_eq!(first_history[0].message_count(), Some(2));
        assert!(
            first_history
                .iter()
                .all(|conversation| !conversation.messages_loaded())
        );
        assert_eq!(
            first_history[0].cwd.as_deref(),
            Some(Path::new(r"F:\新目录"))
        );
        let messages = first_history[0]
            .message_source()
            .unwrap()
            .read("codex", "same")
            .unwrap();
        first_history[0].load_messages(messages);
        assert_eq!(first_history[0].messages[1].seq, 3);
        assert_eq!(first_history[0].messages[1].role, "assistant");
        assert_eq!(first_history[0].messages[1].text, "第一行\n第二行");
        first_history[0].release_messages();
        assert!(first_history[0].messages.is_empty());
        assert_eq!(first_history[0].title(), "开始");
        assert_eq!(first_history[1].agent, "claude");
        assert_eq!(first_history[1].cwd.as_deref(), Some(Path::new("F:/项目")));
        assert_eq!(second_history.len(), 1);
        assert_eq!(second_history[0].title(), "独立");
        assert_eq!(fs::read_to_string(source).unwrap(), ledger);
    }

    #[test]
    fn history_ignores_only_an_unfinished_last_record() {
        let temp = TestDirectory::new();
        let first = record(1, "agy", "id", "user", "ready");
        let mut bytes = format!("{first}\n{{\"seq\":2,\"text\":\"").into_bytes();
        bytes.extend_from_slice(&"中".as_bytes()[..2]);
        write_history(&temp.0, &bytes);
        assert_eq!(
            load_history(&temp.0, None).unwrap().conversations[0].message_count(),
            Some(1)
        );

        bytes.push(b'\n');
        write_history(&temp.0, &bytes);
        let error = load_history(&temp.0, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("第 2 行"));

        write_history(&temp.0, format!("{first}\n{{}}"));
        assert!(load_history(&temp.0, None).is_err());
        write_history(&temp.0, &first);
        assert_eq!(
            load_history(&temp.0, None).unwrap().conversations[0].message_count(),
            Some(1)
        );
    }

    #[test]
    fn history_reads_complete_records_in_the_byte_window() {
        let temp = TestDirectory::new();
        let old = record(1, "codex", "old", "user", &"旧".repeat(64));
        let recent = record(2, "codex", "recent", "user", "最近的消息");
        let tail = format!("{recent}\n{{\"seq\":3,\"text\":\"");
        let ledger = format!("{old}\n{tail}");
        let path = write_history(&temp.0, &ledger);

        // Both an exact boundary and a byte in the middle of an older entry retain the new entry.
        for limit in [tail.len(), tail.len() + 17] {
            let snapshot = read_history(&path, limit as u64, 100).unwrap();
            assert!(snapshot.limited);
            assert_eq!(snapshot.conversations.len(), 1);
            assert_eq!(snapshot.conversations[0].title(), "最近的消息");
        }
        assert_eq!(fs::read_to_string(path).unwrap(), ledger);
    }

    #[test]
    fn history_record_limit_counts_only_complete_entries() {
        let temp = TestDirectory::new();
        let older = record(1, "codex", "old", "user", "older");
        let first = record(2, "codex", "recent", "user", "first");
        let second = record(3, "codex", "recent", "assistant", "second");
        let keep = [2, 3];
        for tail in ["", "\n{\"seq\":4,\"text\":\"unfinished"] {
            let path = write_history(&temp.0, format!("{older}\n{first}\n{second}{tail}"));
            let snapshot = read_history(&path, HISTORY_LIMIT, keep.len()).unwrap();
            assert!(snapshot.limited);
            assert_eq!(snapshot.conversations.len(), 1);
            let sequences: Vec<_> = snapshot.conversations[0]
                .messages
                .iter()
                .map(|message| message.seq)
                .collect();
            assert_eq!(sequences, keep);
        }
    }

    #[test]
    fn history_reports_a_limited_window_when_the_last_entry_is_too_large() {
        let temp = TestDirectory::new();
        let older = record(1, "codex", "id", "user", "older");
        let latest = record(2, "codex", "id", "assistant", &"x".repeat(512));
        for ending in ["", "\n"] {
            let path = write_history(&temp.0, format!("{older}\n{latest}{ending}"));
            let snapshot = read_history(&path, 256, 100).unwrap();
            assert!(snapshot.limited);
            assert!(snapshot.conversations.is_empty());
        }
    }

    #[test]
    fn history_merges_native_agy_sessions_deduplicates_and_sorts_by_timestamp() {
        let temp = TestDirectory::new();
        let project = temp.project("wx-writer-project");
        let agy_root = temp.project("antigravity-cli");
        let ledger_cwd = project.join("ledger-cwd");

        let codex_row = serde_json::json!({
            "seq": 1,
            "agent": "codex",
            "session_id": "codex-1",
            "role": "user",
            "text": "Codex 任务",
            "timestamp_ms": 1_796_095_000_000u64,
            "cwd": project.to_string_lossy(),
        })
        .to_string();
        let partial_agy_row = serde_json::json!({
            "seq": 2,
            "agent": "agy",
            "session_id": "agy-overlap",
            "role": "user",
            "text": "账本里的部分消息",
            "timestamp_ms": 1_796_094_000_000u64,
            "cwd": ledger_cwd.to_string_lossy(),
        })
        .to_string();
        write_history(&project, format!("{codex_row}\n{partial_agy_row}\n"));

        fs::write(
            agy_root.join("history.jsonl"),
            [
                serde_json::json!({
                    "conversationId": "agy-newest",
                    "workspace": project.to_string_lossy(),
                    "timestamp": 1_796_097_000_000u64,
                })
                .to_string(),
                serde_json::json!({
                    "conversationId": "agy-overlap",
                    "workspace": project.to_string_lossy(),
                    "timestamp": 1_796_094_500_000u64,
                })
                .to_string(),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();

        for (cid, prompt, reply) in [
            ("agy-newest", "最新的 Agy 对话", "已完成最新任务"),
            ("agy-overlap", "原生完整的 Agy 消息", "原生完整回复"),
        ] {
            let logs = agy_root
                .join("brain")
                .join(cid)
                .join(".system_generated")
                .join("logs");
            fs::create_dir_all(&logs).unwrap();
            fs::write(
                logs.join("transcript_full.jsonl"),
                [
                    serde_json::json!({
                        "step_index": 0,
                        "source": "USER_EXPLICIT",
                        "type": "USER_INPUT",
                        "status": "DONE",
                        "content": format!("<USER_REQUEST>\n{prompt}\n</USER_REQUEST>")
                    })
                    .to_string(),
                    serde_json::json!({
                        "step_index": 2,
                        "source": "MODEL",
                        "type": "PLANNER_RESPONSE",
                        "status": "DONE",
                        "content": reply
                    })
                    .to_string(),
                ]
                .join("\n")
                    + "\n",
            )
            .unwrap();
        }

        let listed = load_history_with_agy_root(&project, Some(&agy_root), None).unwrap();
        assert!(listed.conversations.iter().all(|c| c.messages.is_empty()));
        assert_eq!(listed.conversations[0].message_count(), None);
        assert!(
            listed.conversations[2].resume_cwd_pending(),
            "resume must wait when the native and ledger directories differ"
        );
        let snapshot = materialize_history(listed).unwrap();
        assert_eq!(snapshot.conversations.len(), 3);
        assert_eq!(snapshot.conversations[0].agent, "agy");
        assert_eq!(snapshot.conversations[0].session_id, "agy-newest");
        assert_eq!(snapshot.conversations[0].title(), "最新的 Agy 对话");
        assert_eq!(snapshot.conversations[1].agent, "codex");
        assert_eq!(snapshot.conversations[1].session_id, "codex-1");
        assert_eq!(snapshot.conversations[2].agent, "agy");
        assert_eq!(snapshot.conversations[2].session_id, "agy-overlap");
        assert_eq!(snapshot.conversations[2].messages.len(), 2);
        assert_eq!(
            snapshot.conversations[2].messages[0].text,
            "原生完整的 Agy 消息"
        );

        let deletions = temp.0.join("local").join("deleted-conversations.json");
        std::thread::scope(|scope| {
            for id in ["agy-newest", "agy-overlap"] {
                let deletions = &deletions;
                let project = &project;
                scope.spawn(move || {
                    delete_conversation(deletions, project, "agy".into(), id.into()).unwrap();
                });
            }
        });
        delete_conversation(&deletions, &project, "agy".into(), "codex-1".into()).unwrap();
        let visible =
            load_history_with_agy_root(&project, Some(&agy_root), Some(&deletions)).unwrap();
        assert_eq!(visible.conversations.len(), 1);
        assert_eq!(visible.conversations[0].session_id, "codex-1");
        assert_eq!(
            load_history_with_agy_root(&project, Some(&agy_root), None)
                .and_then(materialize_history)
                .unwrap()
                .conversations,
            snapshot.conversations
        );

        fs::write(
            agy_root.join("brain/agy-overlap/.system_generated/logs/transcript_full.jsonl"),
            "{invalid transcript}\n",
        )
        .unwrap();
        let fallback = load_history_with_agy_root(&project, Some(&agy_root), None)
            .and_then(materialize_history)
            .unwrap();
        let conversation = fallback
            .conversations
            .iter()
            .find(|conversation| conversation.session_id == "agy-overlap")
            .unwrap();
        assert_eq!(conversation.cwd.as_deref(), Some(ledger_cwd.as_path()));
        assert_eq!(conversation.messages[0].text, "账本里的部分消息");

        let other = temp.project("other");
        write_history(
            &other,
            format!("{}\n", record(1, "agy", "agy-overlap", "user", "其他项目")),
        );
        assert_eq!(
            load_history_with_agy_root(&other, None, Some(&deletions))
                .unwrap()
                .conversations
                .len(),
            1
        );
    }

    #[test]
    fn history_resume_uses_agreed_directory_before_reading_transcript() {
        let temp = TestDirectory::new();
        let project = temp.project("resume-project");
        let ledger = write_history(&project, []);
        let native_cwd = project.join("workspace");
        // The ledger and native index can spell the same directory differently.
        let equivalent_cwd = native_cwd.join(".");
        let invalid_cwd = native_cwd.join("invalid\n");

        for (ledger_cwd, expected_pending) in [
            (Some(equivalent_cwd), false),
            (Some(project.join("different")), true),
            (Some(PathBuf::from("relative")), true),
            (Some(invalid_cwd), true),
            (None, true),
        ] {
            let grouped = HashMap::from([(
                ("agy".into(), "session".into()),
                GroupedConversation {
                    cwd: ledger_cwd,
                    native: Some(NativeSource {
                        path: project.join("unread-transcript.jsonl"),
                        cwd: native_cwd.clone(),
                    }),
                    messages: vec![LedgerMessage {
                        offset: 0,
                        len: 1,
                        seq: 1,
                    }],
                    ..GroupedConversation::default()
                },
            )]);
            let snapshot = finalize_snapshot(grouped, true, &ledger);
            let conversation = &snapshot.conversations[0];
            assert!(snapshot.limited);
            assert_eq!(conversation.cwd.as_deref(), Some(native_cwd.as_path()));
            assert!(!conversation.messages_loaded());
            assert_eq!(conversation.resume_cwd_pending(), expected_pending);
        }
    }

    #[test]
    fn large_native_history_only_materializes_the_selected_transcript() {
        let temp = TestDirectory::new();
        let project = temp.project("large-native-history");
        let agy_root = temp.project("antigravity-cli");
        let transcript = serde_json::json!({
            "step_index": 0,
            "source": "USER_EXPLICIT",
            "type": "USER_INPUT",
            "status": "DONE",
            "content": "x".repeat(64 * 1024),
        });
        let mut index = String::new();
        for n in 0..100 {
            let id = format!("agy-{n:03}");
            let logs = agy_root
                .join("brain")
                .join(&id)
                .join(".system_generated/logs");
            fs::create_dir_all(&logs).unwrap();
            fs::write(logs.join("transcript_full.jsonl"), transcript.to_string()).unwrap();
            index.push_str(
                &serde_json::json!({
                    "conversationId": id,
                    "workspace": project.to_string_lossy(),
                    "timestamp": 1_796_097_000_000u64 + n,
                })
                .to_string(),
            );
            index.push('\n');
        }
        fs::write(agy_root.join("history.jsonl"), index).unwrap();
        let mut snapshot = load_history_with_agy_root(&project, Some(&agy_root), None).unwrap();
        assert_eq!(snapshot.conversations.len(), 100);
        assert!(
            snapshot
                .conversations
                .iter()
                .all(|conversation| conversation.messages.is_empty())
        );
        let selected = &mut snapshot.conversations[0];
        let body = selected
            .message_source()
            .unwrap()
            .read(&selected.agent, &selected.session_id)
            .unwrap();
        selected.load_messages(body);
        assert_eq!(selected.messages[0].text.len(), 64 * 1024);
        selected.release_messages();
        assert!(
            snapshot
                .conversations
                .iter()
                .all(|conversation| conversation.messages.is_empty())
        );
    }

    #[test]
    fn history_loads_native_agy_sessions_without_agents_go_ledger() {
        let temp = TestDirectory::new();
        let project = temp.project("agy-only");
        let agy_root = temp.project("antigravity-cli");

        fs::write(
            agy_root.join("history.jsonl"),
            serde_json::json!({
                "conversationId": "agy-solo",
                "workspace": project.to_string_lossy(),
                "timestamp": 1_796_097_000_000u64,
            })
            .to_string()
                + "\n",
        )
        .unwrap();
        let logs = agy_root
            .join("brain")
            .join("agy-solo")
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("transcript_full.jsonl"),
            serde_json::json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "content": "<USER_REQUEST>\n无账本项目中的 Agy 对话\n</USER_REQUEST>"
            })
            .to_string()
                + "\n",
        )
        .unwrap();

        assert!(!project.join(".agents-go").exists());
        let snapshot = load_history_with_agy_root(&project, Some(&agy_root), None)
            .and_then(materialize_history)
            .unwrap();
        assert_eq!(snapshot.conversations.len(), 1);
        assert_eq!(snapshot.conversations[0].agent, "agy");
        assert_eq!(snapshot.conversations[0].title(), "无账本项目中的 Agy 对话");
        assert!(!project.join(".agents-go").exists());
    }

    #[test]
    fn history_falls_back_to_ledger_agy_records_when_native_store_is_absent() {
        let temp = TestDirectory::new();
        let project = temp.project("portable-pc");
        write_history(
            &project,
            format!(
                "{}\n{}\n",
                record(1, "agy", "portable-agy", "user", "换新电脑仍可读账本"),
                record(2, "agy", "portable-agy", "assistant", "账本记录完整保留"),
            ),
        );
        let snapshot = load_history_with_agy_root(&project, None, None).unwrap();
        assert_eq!(snapshot.conversations.len(), 1);
        assert_eq!(snapshot.conversations[0].agent, "agy");
        assert_eq!(snapshot.conversations[0].session_id, "portable-agy");
        assert_eq!(snapshot.conversations[0].message_count(), Some(2));
        assert_eq!(snapshot.conversations[0].title(), "换新电脑仍可读账本");
    }

    #[test]
    fn history_reads_git_repo_root_ledger_when_project_is_a_subdirectory() {
        let temp = TestDirectory::new();
        let repo = temp.project("monorepo");
        fs::create_dir(repo.join(".git")).unwrap();
        let subdir = repo.join("packages").join("web");
        fs::create_dir_all(&subdir).unwrap();
        fs::create_dir_all(repo.join(".agents-go")).unwrap();
        fs::write(repo.join(".agents-go/project.json"), "{\"version\":1}\n").unwrap();
        write_history(
            &repo,
            format!("{}\n", record(1, "codex", "mono-1", "user", "子目录会话")),
        );

        let snapshot = load_history_with_agy_root(&subdir, None, None).unwrap();
        assert_eq!(snapshot.conversations.len(), 1);
        assert_eq!(snapshot.conversations[0].session_id, "mono-1");
        assert_eq!(snapshot.conversations[0].title(), "子目录会话");
    }
}
