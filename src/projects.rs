use std::collections::HashMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const CATALOG_LIMIT: u64 = 1024 * 1024;
const HISTORY_LIMIT: u64 = 32 * 1024 * 1024;
const HISTORY_RECORD_LIMIT: usize = 100_000;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Project {
    pub path: PathBuf,
    #[serde(default)]
    pub pinned: bool,
}

impl Project {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_else(|| self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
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
        let Some(bytes) = read_optional(path, CATALOG_LIMIT, false)? else {
            return Ok(Self::default());
        };
        serde_json::from_slice(&bytes).map_err(|error| invalid(path, error))
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| invalid(path, error))?;
        if bytes.len() as u64 > CATALOG_LIMIT {
            return Err(limit_error(path, CATALOG_LIMIT));
        }
        let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        if let Some(parent) = parent {
            fs::create_dir_all(parent)?;
        }

        // The temporary file must be a sibling so rename can replace the catalog atomically.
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
        let result = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = result.and_then(|()| fs::rename(&staged, path));
        if result.is_err() {
            let _ = fs::remove_file(staged);
        }
        result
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

    fn edit<T>(
        path: &Path,
        change: impl FnOnce(&mut Self) -> io::Result<(T, bool)>,
    ) -> io::Result<T> {
        if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let lock_path = path.with_extension("lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        lock_file(&lock, &lock_path, false)?;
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
            .position(|project| project.path == path)
        {
            return Ok(index);
        }
        let index = self.projects.len();
        self.projects.push(Project {
            path,
            pinned: false,
        });
        Ok(index)
    }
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
    pub messages: Vec<Message>,
}

impl Conversation {
    pub fn title(&self) -> String {
        let first_prompt_line = self
            .messages
            .iter()
            .filter(|message| message.role == "user")
            .flat_map(|message| message.text.lines())
            .map(str::trim)
            .find(|line| !line.is_empty());
        let mut chars = first_prompt_line.unwrap_or(&self.session_id).chars();
        let mut title: String = chars.by_ref().take(72).collect();
        if chars.next().is_some() {
            title.push('…');
        }
        title
    }
}

#[derive(Deserialize)]
struct HistoryRecord {
    agent: String,
    session_id: String,
    #[serde(flatten)]
    message: Message,
}

/// Read the selected project's existing Agents Go ledger without changing it.
pub fn load_history(project: &Path) -> io::Result<Vec<Conversation>> {
    let path = project.join(".agents-go").join("history.jsonl");
    let Some(bytes) = read_optional(&path, HISTORY_LIMIT, true)? else {
        return Ok(Vec::new());
    };
    let mut grouped: HashMap<(String, String), Vec<Message>> = HashMap::new();
    let mut last_seq = 0;
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        if index >= HISTORY_RECORD_LIMIT {
            return Err(invalid(
                &path,
                format!("记录超过 {HISTORY_RECORD_LIMIT} 条"),
            ));
        }
        let line_number = index + 1;
        let record: HistoryRecord = match serde_json::from_slice(line) {
            Ok(record) => record,
            // Agents Go appends a newline after each record. Parsing EOF without
            // that newline can mean the next append was still in flight.
            Err(error) if !line.ends_with(b"\n") && error.is_eof() => break,
            Err(error) => {
                return Err(invalid(
                    &path,
                    format!("第 {line_number} 行无法读取：{error}"),
                ));
            }
        };
        if record.message.seq <= last_seq
            || record.agent.trim().is_empty()
            || record.session_id.trim().is_empty()
            || record.message.role.trim().is_empty()
        {
            return Err(invalid(&path, format!("第 {line_number} 行的会话字段无效")));
        }
        last_seq = record.message.seq;
        grouped
            .entry((record.agent, record.session_id))
            .or_default()
            .push(record.message);
    }
    let mut conversations: Vec<_> = grouped
        .into_iter()
        .map(|((agent, session_id), messages)| Conversation {
            agent,
            session_id,
            messages,
        })
        .collect();
    conversations.sort_unstable_by_key(|conversation| {
        std::cmp::Reverse(conversation.messages.last().map(|message| message.seq))
    });
    Ok(conversations)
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

fn read_optional(path: &Path, limit: u64, shared_lock: bool) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if shared_lock {
        lock_file(&file, path, true)?;
    }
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
                load_history(project).unwrap()
            });
            waiting.recv().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            writer.unlock().unwrap();
            assert_eq!(read.join().unwrap()[0].title(), "完成");
        });
    }

    #[test]
    fn history_is_project_local_and_grouped_newest_first() {
        let temp = TestDirectory::new();
        let first = temp.project("first");
        let second = temp.project("second");
        let ledger = [
            record(1, "codex", "same", "user", "\n开始\n第二行"),
            record(2, "claude", "same", "user", "另一个 CLI"),
            record(3, "codex", "same", "assistant", "第一行\n第二行"),
            String::new(),
        ]
        .join("\n");
        let source = write_history(&first, &ledger);
        assert!(load_history(&second).unwrap().is_empty());
        assert!(!second.join(".agents-go").exists());
        write_history(
            &second,
            format!("{}\n", record(1, "codex", "same", "user", "独立")),
        );

        let first_history = load_history(&first).unwrap();
        let second_history = load_history(&second).unwrap();
        assert_eq!(first_history.len(), 2);
        assert_eq!(first_history[0].agent, "codex");
        assert_eq!(first_history[0].title(), "开始");
        assert_eq!(first_history[0].messages[1].seq, 3);
        assert_eq!(first_history[0].messages[1].role, "assistant");
        assert_eq!(first_history[0].messages[1].text, "第一行\n第二行");
        assert_eq!(first_history[1].agent, "claude");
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
        assert_eq!(load_history(&temp.0).unwrap()[0].messages.len(), 1);

        bytes.push(b'\n');
        write_history(&temp.0, &bytes);
        let error = load_history(&temp.0).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("第 2 行"));

        write_history(&temp.0, format!("{first}\n{{}}"));
        assert!(load_history(&temp.0).is_err());
        write_history(&temp.0, &first);
        assert_eq!(load_history(&temp.0).unwrap()[0].messages.len(), 1);
    }
}
