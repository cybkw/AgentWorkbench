//! Shared path normalization, file locking, atomic writes, and bounded readers.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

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

pub fn normalize_path_key(path: &Path) -> Option<String> {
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
            if matches!(server, "." | "..") || matches!(share, "." | "..") {
                return None;
            }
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

pub fn canonical_compatible_path(path: &Path) -> PathBuf {
    path.canonicalize()
        .map(process_compatible_path)
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(windows)]
pub fn process_compatible_path(path: PathBuf) -> PathBuf {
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
pub fn process_compatible_path(path: PathBuf) -> PathBuf {
    path
}

#[cfg(windows)]
pub fn extended_length_path(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    let path = std::path::absolute(path)?;
    let wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    let mut extended = if wide.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16])
        || wide.starts_with(&[b'\\' as u16, b'\\' as u16, b'.' as u16, b'\\' as u16])
    {
        wide
    } else if wide.starts_with(&[b'\\' as u16, b'\\' as u16]) {
        "\\\\?\\UNC\\"
            .encode_utf16()
            .chain(wide.into_iter().skip(2))
            .collect()
    } else {
        "\\\\?\\".encode_utf16().chain(wide).collect()
    };
    extended.push(0);
    Ok(extended)
}

pub fn lock_file(file: &File, path: &Path, shared: bool, timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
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

pub fn lock_for_edit(path: &Path) -> io::Result<File> {
    ensure_parent_dir(path)?;
    let lock_path = path.with_extension("lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    lock_file(&lock, &lock_path, false, Duration::from_secs(1))?;
    Ok(lock)
}

pub fn write_atomic(path: &Path, bytes: &[u8], limit: u64) -> io::Result<()> {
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

pub fn read_optional(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    read_file_capped(file, path, limit).map(Some)
}

pub fn read_capped(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    read_file_capped(file, path, limit)
}

fn read_file_capped(file: File, path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    if file.metadata()?.len() > limit {
        return Err(limit_error(path, limit));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(limit_error(path, limit));
    }
    Ok(bytes)
}

/// Read up to `max_bytes` from the end of `path`, discarding any partial first line
/// when the window starts mid-line.
pub fn read_tail_complete_lines(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let offset = size.saturating_sub(max_bytes);
    let mut boundary = *b"\n";
    if offset != 0 {
        file.seek(SeekFrom::Start(offset - 1))?;
        file.read_exact(&mut boundary)?;
    }
    let mut bytes = vec![0; (size - offset) as usize];
    file.read_exact(&mut bytes)?;
    if boundary[0] == b'\n' {
        return Ok(bytes);
    }
    match bytes.iter().position(|byte| *byte == b'\n') {
        Some(end) => Ok(bytes[end + 1..].to_vec()),
        None => Ok(Vec::new()),
    }
}

fn limit_error(path: &Path, limit: u64) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}：文件超过 {limit} 字节", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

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
                .join(format!("awok-fs-util-{}-{millis}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(windows)]
    #[test]
    fn normalizes_windows_drive_unc_verbatim_and_dot_segments() {
        assert_eq!(
            normalize_path_key(Path::new(r"\\?\UNC\Server\Share\Sub\..\中文 目录\")),
            Some(r"\\server\share\中文 目录".into())
        );
        assert_eq!(
            normalize_path_key(Path::new(r"\\?\unc\SERVER\share\中文 目录")),
            Some(r"\\server\share\中文 目录".into())
        );
        assert_eq!(
            normalize_path_key(Path::new(r"f:/Repo/./sub/../")),
            Some(r"f:\repo".into())
        );
        assert_eq!(
            normalize_path_key(Path::new(r"\\?\C:\")),
            Some(r"c:\".into())
        );
        assert_eq!(normalize_path_key(Path::new(r"C:\..\escape")), None);
        assert_eq!(normalize_path_key(Path::new(r"\\server\..\share")), None);
        assert_eq!(normalize_path_key(Path::new(r"\\.\share\dir")), None);
        assert_eq!(normalize_path_key(Path::new("relative/path")), None);
        assert!(same_path(
            Path::new(r"\\?\D:\AgentWorkbench\src\.."),
            Path::new(r"d:/agentworkbench/")
        ));
    }

    #[test]
    fn atomic_write_capped_read_and_tail_lines_respect_limits() {
        let dir = TestDir::new();
        let file = dir.0.join("sample.jsonl");
        assert!(read_optional(&file, 64).unwrap().is_none());

        write_atomic(&file, b"first\nsecond\nthird\n", 64).unwrap();
        assert_eq!(
            read_optional(&file, 64).unwrap().as_deref(),
            Some(&b"first\nsecond\nthird\n"[..])
        );
        assert!(read_capped(&file, 4).is_err());
        assert_eq!(read_tail_complete_lines(&file, 10).unwrap(), b"third\n");
        assert_eq!(
            read_tail_complete_lines(&file, 13).unwrap(),
            b"second\nthird\n"
        );
        assert_eq!(
            read_tail_complete_lines(&file, 19).unwrap(),
            b"first\nsecond\nthird\n"
        );
        assert!(read_tail_complete_lines(&file, 0).unwrap().is_empty());
        assert!(read_tail_complete_lines(&file, 3).unwrap().is_empty());

        let empty = dir.0.join("empty.jsonl");
        write_atomic(&empty, b"", 64).unwrap();
        assert!(read_tail_complete_lines(&empty, 16).unwrap().is_empty());
    }
}
