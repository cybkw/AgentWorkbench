//! Read-only, on-demand preview of the current Git worktree, never inferred authorship.
use crate::handover::git_output;
use rune::{Image, ImageCache, Latest};
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Change {
    pub root: PathBuf,
    pub path: String,
    pub status: String,
}
impl Change {
    pub fn safe_path(&self) -> Option<PathBuf> {
        let p = Path::new(&self.path);
        if self.path.contains(':')
            || self.path.contains('\u{fffd}')
            || !p.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return None;
        }
        let full = self.root.join(p).canonicalize().ok()?;
        (full.starts_with(self.root.canonicalize().ok()?) && full.is_file()).then_some(full)
    }

    pub fn allowed_open_path(&self) -> Result<PathBuf, &'static str> {
        self.safe_path()
            .filter(|path| {
                matches!(
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .as_str(),
                    "md" | "txt"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "webp"
                        | "rs"
                        | "toml"
                        | "json"
                        | "css"
                        | "log"
                        | "csv"
                        | "yaml"
                        | "yml"
                )
            })
            .ok_or("仅支持打开项目内受支持的文档、源码或图片")
    }
}
pub enum Content {
    List(Vec<Change>),
    Text(String),
    Difference(String),
    Picture(Image),
    Error(String),
}
#[derive(Default)]
pub struct Preview {
    pub request: Latest<Content>,
    pub visible: bool,
    pub file: Option<Change>,
    pub content: Option<Content>,
}
impl Preview {
    pub fn reset(&mut self) {
        self.request.cancel();
        self.visible = false;
        self.file = None;
        self.content = None
    }
    pub fn list(&mut self, cwd: PathBuf) {
        self.reset();
        self.visible = true;
        self.request.request(cwd, |dir| {
            list(&dir).unwrap_or_else(|| {
                Content::Error("无法读取 Git 工作区，目录可能不是仓库或查询已超时".into())
            })
        });
    }
    pub fn show(&mut self, file: Change, diff: bool, wake: rune::Waker) {
        self.content = None;
        self.file = Some(file.clone());
        self.request.request(file, move |f| {
            if diff && f.status != "??" {
                difference(&f)
            } else {
                read_file(&f, wake)
            }
            .unwrap_or_else(|| Content::Error("文件不可用、路径越界或读取超时".into()))
        });
    }
    pub fn poll(&mut self) -> bool {
        if let Some(result) = self.request.take() {
            self.content = Some(result);
            true
        } else {
            false
        }
    }
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}
pub(crate) fn git_root(cwd: &Path) -> Option<PathBuf> {
    let root = PathBuf::from(
        git_output(cwd, &["rev-parse", "--show-toplevel"], deadline())?
            .trim_end_matches(['\r', '\n']),
    );
    root.is_absolute().then_some(root)
}
fn list(cwd: &Path) -> Option<Content> {
    changes(git_root(cwd)?)
}
pub(crate) fn changes(root: PathBuf) -> Option<Content> {
    let data = git_output(
        &root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
        deadline(),
    )?;
    if !data.is_empty() && !data.ends_with('\0') {
        return Some(Content::Error(
            "变更清单过大，请在终端查看 git status".into(),
        ));
    }
    Some(Content::List(
        data.split_terminator('\0')
            .filter_map(|row| {
                let path = row.get(3..)?;
                if path.is_empty() {
                    return None;
                }
                Some(Change {
                    root: root.clone(),
                    path: path.into(),
                    status: row.get(..2)?.into(),
                })
            })
            .collect(),
    ))
}
fn difference(f: &Change) -> Option<Content> {
    let mut out = String::new();
    let time = deadline();
    for staged in [true, false] {
        let mut args = vec![
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
        ];
        if staged {
            args.push("--cached")
        }
        args.extend(["--", &f.path]);
        let part = git_output(&f.root, &args, time)?;
        if !part.is_empty() {
            out.push_str(if staged { "已暂存\n" } else { "未暂存\n" });
            out.push_str(&part);
            out.push('\n');
        }
    }
    if out.is_empty() {
        out.push_str("当前无文本差异，请刷新工作区。")
    }
    Some(Content::Difference(limited(out)))
}
fn limited(mut text: String) -> String {
    if text.len() > 24576 {
        text.truncate(text.floor_char_boundary(24576));
        text.push_str("\n… 已截断，打开文件或在终端查看全文")
    }
    text
}
fn read_file(f: &Change, wake: rune::Waker) -> Option<Content> {
    let path = f.safe_path()?;
    let mut bytes = Vec::new();
    let mut file = std::fs::File::open(&path).ok()?;
    let image = matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_lowercase()
            .as_str(),
        "png" | "jpg" | "jpeg" | "webp"
    );
    let max = if image { 8 * 1024 * 1024 } else { 24576 };
    file.by_ref().take(max + 1).read_to_end(&mut bytes).ok()?;
    if image {
        if bytes.len() as u64 > max {
            return Some(Content::Error("图片超过 8 MiB 预览上限".into()));
        }
        let img = ImageCache::new(wake).load(&bytes[..]);
        img.wait().ok()?;
        return Some(Content::Picture(img));
    }
    if bytes.contains(&0) {
        return Some(Content::Error("二进制文件不支持文本预览".into()));
    }
    Some(Content::Text(limited(
        String::from_utf8_lossy(&bytes).into_owned(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(prefix: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "awok-{prefix}-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn preview_reads_local_markdown_and_png_and_rejects_escaping_paths() {
        let mut file = Change {
            root: std::env::current_dir().unwrap(),
            path: "README.md".into(),
            status: "??".into(),
        };
        let wake: rune::Waker = std::sync::Arc::new(|| {});
        assert!(
            matches!(read_file(&file,wake.clone()),Some(Content::Text(t)) if t.starts_with("# AWok"))
        );
        file.path = "assets/agents/codex.png".into();
        assert!(matches!(read_file(&file, wake), Some(Content::Picture(_))));
        for path in [r"..\README.md", r"C:\Windows\win.ini", "README.md:stream"] {
            file.path = path.into();
            assert!(file.safe_path().is_none());
        }
    }

    #[test]
    fn allowed_open_path_permits_safe_types_and_rejects_scripts_traversal_and_ads() {
        let dir = TestDir::new("preview-open");
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(dir.path().join("README.md"), "outside").unwrap();
        for name in [
            "README.md",
            "lib.rs",
            "SHOT.PNG",
            "tool.exe",
            "run.ps1",
            "script.bat",
            "shell.cmd",
        ] {
            std::fs::write(root.join(name), "sample").unwrap();
        }
        let change = |path: &str| Change {
            root: root.clone(),
            path: path.into(),
            status: "??".into(),
        };
        for allowed in ["README.md", "lib.rs", "SHOT.PNG"] {
            let path = change(allowed)
                .allowed_open_path()
                .expect("supported file type should be allowed");
            assert_eq!(path, root.join(allowed).canonicalize().unwrap());
        }
        for rejected in [
            "tool.exe",
            "run.ps1",
            "script.bat",
            "shell.cmd",
            r"..\README.md",
            "README.md:stream",
        ] {
            assert_eq!(
                change(rejected).allowed_open_path(),
                Err("仅支持打开项目内受支持的文档、源码或图片"),
                "{rejected} should be rejected"
            );
        }
    }

    #[test]
    fn git_preview_covers_staged_unstaged_and_untracked_files() {
        let dir = TestDir::new("preview");
        let root = dir.path();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .current_dir(root)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            )
        };
        git(&["init", "-q"]);
        let name = "带 空格[1].md";
        std::fs::write(root.join(name), "original\n").unwrap();
        git(&["--literal-pathspecs", "add", "--", name]);
        std::fs::OpenOptions::new()
            .append(true)
            .open(root.join(name))
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"added\n"))
            .unwrap();
        std::fs::write(root.join("other.md"), "other").unwrap();
        let Some(Content::List(files)) = list(root) else {
            panic!("worktree expected")
        };
        assert!(
            files
                .iter()
                .any(|f| f.status == "??" && f.path == "other.md")
        );
        let file = files.iter().find(|f| f.path == name).unwrap();
        let Some(Content::Difference(text)) = difference(file) else {
            panic!("diff expected")
        };
        assert!(
            text.contains("+original")
                && text.contains("+added")
                && text.contains("已暂存")
                && text.contains("未暂存")
        );
    }
}
