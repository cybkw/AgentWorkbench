use super::*;
use crate::{
    projects::{lock_for_edit, read_optional, write_atomic},
    work::{Item, Outcome},
};
use std::{
    fs::File,
    thread::{self, JoinHandle},
};

const LIMIT: u64 = 32 * 1024 * 1024;

// DPAPI keeps replies and queued prompts out of plaintext files, including staged files.
fn protect(bytes: &[u8], seal: bool) -> io::Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(io::Error::other)?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI reads input for this call only and returns a LocalAlloc buffer.
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if out.pbData.is_null() {
            return Err(io::Error::other("空工作现场"));
        }
        let data = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(data)
    }
}

#[derive(Serialize, Deserialize, PartialEq, Clone)]
struct Layout {
    version: u8,
    next: u64,
    project: Option<PathBuf>,
    collapsed: Vec<PathBuf>,
    width: Option<f32>,
    sidebar: bool,
    watch: bool,
    outline: Option<bool>,
    focus: bool,
    seats: Vec<Seat>,
    queues: BTreeMap<u64, Queue>,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    layout: Layout,
    items: VecDeque<Item>,
}

#[derive(PartialEq)]
struct Stamp(Layout, Vec<(u64, Outcome, bool)>);

const MAX_SAVE_RETRIES: u8 = 2;

pub(super) struct Store {
    _lock: File,
    path: PathBuf,
    last: Option<Stamp>,
    due: f64,
    retries: u8,
    writer: Option<JoinHandle<io::Result<()>>>,
}
impl Store {
    fn finish(&mut self) -> io::Result<()> {
        if let Some(w) = self.writer.take() {
            w.join().map_err(|_| io::Error::other("保存线程中断"))??
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn has_writer(&self) -> bool {
        self.writer.is_some()
    }

    #[cfg(test)]
    pub(super) fn writer_finished(&self) -> bool {
        self.writer.as_ref().is_none_or(JoinHandle::is_finished)
    }

    #[cfg(test)]
    pub(super) fn set_writer_for_test(&mut self, writer: JoinHandle<io::Result<()>>) {
        let _ = self.finish();
        self.writer = Some(writer);
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
fn save(path: &Path, data: &Snapshot) -> io::Result<()> {
    let raw = serde_json::to_vec(data)?;
    if raw.len() as u64 > LIMIT {
        return Err(io::Error::other("现场超过保存上限"));
    }
    write_atomic(path, &protect(&raw, true)?, LIMIT)
}

impl State {
    fn stamp(&self) -> Stamp {
        let mut seats = self.desk.saved.clone();
        seats.extend(
            self.sessions
                .iter()
                .filter(|s| s.process.is_some())
                .filter_map(|s| self.seat(s.id)),
        );
        for q in self.desk.queues.values() {
            if !q.tasks.is_empty() && !seats.iter().any(|s| s.id == q.seat.id) {
                seats.push(q.seat.clone());
            }
        }
        seats.sort_by_key(|s| (!s.selected, std::cmp::Reverse(s.id)));
        Stamp(
            Layout {
                version: 1,
                next: self.next_session,
                project: self
                    .project
                    .and_then(|i| self.catalog.projects.get(i))
                    .map(|p| p.path.clone()),
                collapsed: self
                    .catalog
                    .projects
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.collapsed_projects.contains(i))
                    .map(|(_, p)| p.path.clone())
                    .collect(),
                width: self.sidebar_width,
                sidebar: self.sidebar_collapsed,
                watch: self.parallel_watch_open,
                outline: self.outline_open,
                focus: self.work.focus,
                seats,
                queues: self
                    .desk
                    .queues
                    .iter()
                    .filter(|(_, q)| !q.tasks.is_empty())
                    .map(|(k, q)| (*k, q.clone()))
                    .collect(),
            },
            self.work
                .items
                .iter()
                .map(|i| (i.key, i.outcome, i.archived))
                .collect(),
        )
    }
    pub(in crate::app) fn load_desk(&mut self) {
        let Some(path) = self
            .catalog_path
            .as_ref()
            .map(|p| p.with_file_name("workspace-v1.dat"))
        else {
            return;
        };
        if let Err(e) = self.read_desk(path) {
            self.notice = Some(format!("现场不可用，本次不覆盖原存档：{e}"));
        }
    }
    fn read_desk(&mut self, path: PathBuf) -> io::Result<()> {
        let lock = lock_for_edit(&path)?;
        if let Some(blob) = read_optional(&path, LIMIT)? {
            let Snapshot { layout: l, items } = serde_json::from_slice(&protect(&blob, false)?)?;
            if l.version != 1
                || l.next == 0
                || l.next > u64::MAX / 2
                || items.len() > 256
                || items
                    .iter()
                    .any(|i| i.session >= l.next || i.key > u64::MAX / 2)
                || l.seats.iter().any(|s| s.id >= l.next)
                || l.queues
                    .iter()
                    .any(|(id, q)| *id != q.seat.id || *id >= l.next)
            {
                return Err(io::Error::other("不支持的现场版本或记录"));
            }
            if let Some(p) = l.project.and_then(|p| {
                self.catalog
                    .projects
                    .iter()
                    .position(|other| same_path(&other.path, &p))
            }) {
                self.project = Some(p);
            }
            self.collapsed_projects = self
                .catalog
                .projects
                .iter()
                .enumerate()
                .filter(|(_, p)| l.collapsed.iter().any(|c| same_path(c, &p.path)))
                .map(|(i, _)| i)
                .collect();
            self.sidebar_width = l.width;
            self.sidebar_collapsed = l.sidebar;
            self.parallel_watch_open = l.watch;
            self.outline_open = l.outline;
            self.work.focus = l.focus;
            self.work.restore(items);
            self.next_session = l.next;
            self.desk.saved = l.seats;
            self.desk.queues = l.queues;
            self.desk.alerted = self.desk.queue_issues().map(|(id, _)| id).collect();
            if !self.desk.saved.is_empty() {
                self.show_desk(Page::Restore)
            }
        }
        self.desk.store = Some(Store {
            _lock: lock,
            path,
            last: None,
            due: 0.,
            retries: 0,
            writer: None,
        });
        Ok(())
    }
    pub(in crate::app) fn checkpoint(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(store) = &self.desk.store else {
            return false;
        };
        if now < store.due {
            tx.wake_at(store.due);
            return false;
        }
        if store.writer.as_ref().is_some_and(|w| !w.is_finished()) {
            tx.wake_after(Duration::from_secs(3));
            return false;
        }
        let stamp = self.stamp();
        let store = self.desk.store.as_mut().unwrap();
        store.due = now + 2.9;
        if let Err(e) = store.finish() {
            self.notice = Some(format!("保存现场失败：{e}"));
            store.last = None;
            if store.retries < MAX_SAVE_RETRIES {
                store.retries += 1;
                tx.wake_after(Duration::from_secs(3));
            }
            return true;
        }
        store.retries = 0;
        if store.last.as_ref() == Some(&stamp) {
            return false;
        }
        let path = store.path.clone();
        let data = Snapshot {
            layout: stamp.0.clone(),
            items: self.work.items.clone(),
        };
        match thread::Builder::new()
            .name("workspace-save".into())
            .spawn(move || save(&path, &data))
        {
            Ok(w) => {
                store.writer = Some(w);
                store.last = Some(stamp);
                tx.wake_after(Duration::from_secs(3));
                false
            }
            Err(e) => {
                self.notice = Some(format!("无法保存现场：{e}"));
                true
            }
        }
    }
    pub fn flush_desk(&mut self) {
        let Some(mut store) = self.desk.store.take() else {
            return;
        };
        let _ = store.finish();
        if let Err(e) = save(
            &store.path,
            &Snapshot {
                layout: self.stamp().0,
                items: self.work.items.clone(),
            },
        ) {
            self.notice = Some(format!("退出时保存失败：{e}"));
        }
        self.desk.store = Some(store);
    }
}
