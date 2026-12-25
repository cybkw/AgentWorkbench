//! Git establishes which files changed. A terminal mention is not authorship.
use super::*;
use crate::preview::{self, Change, Content};
use std::time::SystemTime;

pub struct Risk {
    pub file: Change,
    pub ids: Vec<u64>,
    pub shared: bool,
}

type Group = Vec<(u64, PathBuf)>;
#[derive(Default)]
pub struct Risks {
    pub request: Latest<Vec<Risk>>,
    pub files: Vec<Risk>,
    groups: Vec<Group>,
    since: Option<SystemTime>,
    due: Option<Instant>,
    pending: bool,
}
impl Risks {
    pub fn poll(&mut self, sessions: &mut [Session], catalog: &Catalog, tx: &mut Tx) -> bool {
        let mut projects = BTreeMap::<usize, Group>::new();
        for s in sessions
            .iter()
            .filter(|s| s.process.is_some() && matches!(s.agent, Some((_, Status::Working))))
        {
            if catalog.projects.get(s.project).is_some() {
                projects
                    .entry(s.project)
                    .or_default()
                    .push((s.id, s.working_dir().to_owned()));
            }
        }
        let groups: Vec<_> = projects.into_values().filter(|g| g.len() > 1).collect();
        let mut changed = false;
        if groups != self.groups {
            self.request.cancel();
            self.files.clear();
            self.groups = groups;
            self.pending = false;
            self.due = None;
            self.since = Some(SystemTime::now());
            changed = true;
        }
        if self.groups.is_empty() {
            return changed;
        }
        if let Some(files) = self.request.take() {
            self.files = files;
            self.pending = false;
            self.due = Some(Instant::now() + Duration::from_secs(4));
            changed = true;
        }
        if self.pending {
            return changed;
        }
        if let Some(remaining) = self
            .due
            .and_then(|due| due.checked_duration_since(Instant::now()))
        {
            tx.wake_after(remaining);
            return changed;
        }
        let groups = self.groups.clone();
        let since = self.since.unwrap_or_else(SystemTime::now);
        let screens = sessions
            .iter_mut()
            .filter(|s| groups.iter().flatten().any(|(id, _)| *id == s.id))
            .map(|s| {
                (
                    s.id,
                    s.display.live_screen().replace('\\', "/").to_lowercase(),
                )
            })
            .collect::<HashMap<_, _>>();
        self.pending = true;
        self.request.request(groups, move |groups| {
            let mut files = Vec::new();
            for group in groups {
                // Directory containment alone would conflate nested Git worktrees.
                let mut dirs = HashMap::new();
                let mut roots = BTreeMap::<PathBuf, Vec<u64>>::new();
                for (id, dir) in group {
                    if let Some(root) = dirs
                        .entry(dir.clone())
                        .or_insert_with(|| crate::git_cli::git_root(&dir))
                    {
                        roots.entry(root.clone()).or_default().push(id);
                    }
                }
                for (root, ids) in roots.into_iter().filter(|(_, ids)| ids.len() > 1) {
                    let Some(Content::List(list)) = preview::changes(root) else {
                        continue;
                    };
                    for file in list.into_iter().take(200) {
                        if let Some(risk) = assess(file, &ids, &screens, since) {
                            files.push(risk)
                        }
                    }
                }
            }
            files.sort_by_key(|r| !r.shared);
            files.truncate(100);
            files
        });
        changed
    }
}

pub(super) fn assess(
    file: Change,
    ids: &[u64],
    screens: &HashMap<u64, String>,
    since: SystemTime,
) -> Option<Risk> {
    let path = file.path.to_lowercase();
    let mut mentions = Vec::new();
    for id in ids {
        if screens.get(id).is_some_and(|screen| {
            screen.match_indices(&path).any(|(at, _)| {
                let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
                !screen[..at].ends_with(part) && !screen[at + path.len()..].starts_with(part)
            })
        }) {
            mentions.push(*id)
        }
    }
    if mentions.len() >= 2 {
        return Some(Risk {
            file,
            ids: mentions,
            shared: true,
        });
    }
    if ids.len() < 2 {
        return None;
    }
    let modified = file.safe_path()?.metadata().ok()?.modified().ok()?;
    (modified >= since).then_some(Risk {
        file,
        ids: ids.to_vec(),
        shared: false,
    })
}
