//! Recovery-backed, ACL-preserving configuration file writes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub(crate) fn check_config_target(target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::check_recovery(target)
    }
    #[cfg(not(windows))]
    {
        let _ = target;
        Ok(())
    }
}

pub(crate) fn write_config(target: &Path, contents: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        if windows::write_existing(target, contents)? {
            return Ok(());
        }
        windows::write_new(target, contents)
    }
    #[cfg(not(windows))]
    {
        let parent = target.parent().filter(|dir| !dir.as_os_str().is_empty());
        if let Some(parent) = parent {
            fs::create_dir_all(parent)?;
        }
        let temp = unique_temp_path(target);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        let result = file
            .write_all(contents)
            .and_then(|()| file.sync_all())
            .and_then(|()| {
                drop(file);
                fs::rename(&temp, target)
            });
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }
}

#[cfg(windows)]
pub(super) fn extended_length_path(path: &Path) -> io::Result<Vec<u16>> {
    windows::extended_length_path(path)
}

fn unique_temp_path(target: &Path) -> PathBuf {
    let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let mut name = target.as_os_str().to_os_string();
    name.push(format!(".awb-{}-{id}.tmp", std::process::id()));
    PathBuf::from(name)
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::ffi::c_void;
    use std::io::{Read, Seek};
    use std::mem::size_of;
    use std::os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_ENCRYPTED,
        FILE_ATTRIBUTE_NORMAL, GetFileInformationByHandle, MoveFileExW,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn backup_paths(target: &Path) -> [(PathBuf, &'static str); 4] {
        let mut awb = target.as_os_str().to_os_string();
        awb.push(".awb-backup");
        let awb_complete = PathBuf::from(&awb);
        awb.push(".pending");
        let awb_pending = PathBuf::from(awb);

        let mut legacy = target.as_os_str().to_os_string();
        legacy.push(".herdr-backup");
        let legacy_complete = PathBuf::from(&legacy);
        legacy.push(".pending");
        let legacy_pending = PathBuf::from(legacy);

        [
            (awb_complete, "recovery copy"),
            (awb_pending, "unfinished backup"),
            (legacy_complete, "legacy recovery copy"),
            (legacy_pending, "legacy unfinished backup"),
        ]
    }

    fn owned_backup_paths(target: &Path) -> (PathBuf, PathBuf) {
        let mut name = target.as_os_str().to_os_string();
        name.push(".awb-backup");
        let complete = PathBuf::from(&name);
        name.push(".pending");
        (complete, PathBuf::from(name))
    }

    pub(super) fn check_recovery(target: &Path) -> io::Result<()> {
        for (path, description) in backup_paths(target) {
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    return Err(io::Error::other(format!(
                        "cannot update {}: {description} exists at {}; inspect the config and resolve this backup before retrying",
                        target.display(),
                        path.display()
                    )));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    struct PendingBackup(Option<PathBuf>);
    impl Drop for PendingBackup {
        fn drop(&mut self) {
            if let Some(path) = self.0.as_ref() {
                let _ = fs::remove_file(path);
            }
        }
    }

    struct LocalAllocGuard(*mut c_void);
    impl Drop for LocalAllocGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Pointer was returned by Win32 LocalAlloc-backed API.
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    fn check_source(file: &File, target: &Path) -> io::Result<()> {
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_ENCRYPTED != 0 {
            return Err(io::Error::other(format!(
                "cannot update {}: encrypted configs are not supported by recovery-backed writes; the original was not changed",
                target.display()
            )));
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: Handle is owned and live; `info` is validly initialized.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.nNumberOfLinks > 1 {
            return Err(io::Error::other(format!(
                "cannot update {}: config has multiple hard links; use a separate file before retrying",
                target.display()
            )));
        }
        Ok(())
    }

    pub(super) fn write_existing(target: &Path, contents: &[u8]) -> io::Result<bool> {
        check_recovery(target)?;
        // Keep one handle for backup reading and the destructive write so the path
        // is never reopened between snapshot and truncation.
        let mut source = match OpenOptions::new().read(true).write(true).open(target) {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        check_source(&source, target)?;
        let (complete, pending_path) = owned_backup_paths(target);
        let mut backup = create_private_file(&pending_path)?;
        let mut pending = PendingBackup(Some(pending_path.clone()));
        let preparation = (|| {
            let mut remaining = source.metadata()?.len();
            let mut buffer = [0_u8; 8192];
            while remaining != 0 {
                let requested = remaining.min(buffer.len() as u64) as usize;
                let count = source.read(&mut buffer[..requested])?;
                if count == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "config shortened during backup",
                    ));
                }
                backup.write_all(&buffer[..count])?;
                remaining -= count as u64;
            }
            backup.sync_all()?;
            drop(backup);
            let from = extended_length_path(&pending_path)?;
            let to = extended_length_path(&complete)?;
            // No REPLACE_EXISTING: never overwrite a previous recovery copy.
            // SAFETY: Both paths are NUL-terminated UTF-16 buffers.
            if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // Pending file has been atomically moved to `complete`; disarm cleanup.
            pending.0 = None;
            Ok::<_, io::Error>(())
        })();
        preparation.map_err(|error| {
            io::Error::other(format!(
                "cannot back up {}; original not changed (unfinished backup: {}): {error}",
                target.display(),
                pending_path.display()
            ))
        })?;

        let update = (|| {
            check_source(&source, target)?;
            source.rewind()?;
            source.set_len(0)?;
            source.write_all(contents)?;
            source.sync_all()?;
            Ok::<_, io::Error>(())
        })();
        update.map_err(|error| {
            io::Error::other(format!(
                "could not update {}; config may be incomplete; original contents retained at {}: {error}",
                target.display(),
                complete.display()
            ))
        })?;
        fs::remove_file(&complete).map_err(|error| {
            io::Error::other(format!(
                "updated {}, but recovery copy remains at {}; verify the config and remove that copy before retrying: {error}",
                target.display(),
                complete.display()
            ))
        })?;
        Ok(true)
    }

    pub(super) fn write_new(target: &Path, contents: &[u8]) -> io::Result<()> {
        let temp = loop {
            let candidate = unique_temp_path(target);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(mut file) => {
                    let write_res = file.write_all(contents).and_then(|()| file.sync_all());
                    drop(file);
                    if let Err(error) = write_res {
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                    break candidate;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let move_res = (|| -> io::Result<()> {
            let from = extended_length_path(&temp)?;
            let to = extended_length_path(target)?;
            // No REPLACE_EXISTING: if target appeared concurrently, fail without replacing ACLs.
            // SAFETY: Both paths are NUL-terminated UTF-16 buffers.
            if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })();
        if let Err(error) = move_res {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        Ok(())
    }

    fn create_private_file(path: &Path) -> io::Result<File> {
        let sd = current_user_security_descriptor()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let wide = extended_length_path(path)?;
        // SAFETY: `wide` is NUL-terminated UTF-16 and `sd` stays alive during CreateFileW.
        // Share mode 0 prevents concurrent writes/deletes while populating the backup.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                0,
                &attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `CreateFileW` returned an owned valid handle.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    fn current_user_security_descriptor() -> io::Result<LocalAllocGuard> {
        let mut token = null_mut();
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle; `token` receives an owned handle.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `token` is a valid owned handle from `OpenProcessToken`.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut needed = 0u32;
        // SAFETY: Querying required buffer length with null buffer is standard Win32 usage.
        unsafe {
            GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut needed);
        }
        if needed == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        // SAFETY: `buffer` is aligned to `usize` (>= pointer alignment) and holds `needed` bytes.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if (needed as usize) < size_of::<TOKEN_USER>() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "token user buffer smaller than TOKEN_USER",
            ));
        }
        // SAFETY: `GetTokenInformation` populated at least `size_of::<TOKEN_USER>()` bytes
        // into `usize`-aligned `buffer` with its trailing SID.
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        let mut sid_ptr = null_mut();
        // SAFETY: `user.User.Sid` points into `buffer` which is alive.
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_ptr) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _sid_guard = LocalAllocGuard(sid_ptr.cast());
        let sid_text = utf16_ptr_to_string(sid_ptr)?;

        let sddl = format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid_text})\0");
        let sddl_wide: Vec<u16> = sddl.encode_utf16().collect();
        let mut sd_ptr = null_mut();
        // SAFETY: `sddl_wide` is NUL-terminated UTF-16; `sd_ptr` receives LocalAlloc buffer.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_wide.as_ptr(),
                SDDL_REVISION_1,
                &mut sd_ptr,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(LocalAllocGuard(sd_ptr))
    }

    fn utf16_ptr_to_string(ptr: *const u16) -> io::Result<String> {
        if ptr.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "null UTF-16 SID string",
            ));
        }
        let mut len = 0usize;
        // SAFETY: `ConvertSidToStringSidW` returns a NUL-terminated UTF-16 string.
        unsafe {
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            String::from_utf16(slice).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
        }
    }

    pub(super) fn extended_length_path(path: &Path) -> io::Result<Vec<u16>> {
        let path = std::path::absolute(path)?;
        let wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
        let mut extended =
            if wide.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16])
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
            let path =
                std::env::temp_dir().join(format!("awb-cfg-{}-{millis}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn creates_and_updates_config_and_cleans_up_backups() {
        let dir = TestDir::new();
        let target = dir.0.join("hooks.json");
        write_config(&target, b"{\"v\":1}\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"{\"v\":1}\n");

        write_config(&target, b"{\"v\":2}\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"{\"v\":2}\n");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn blocks_on_existing_recovery_backups_and_multiple_hard_links() {
        let dir = TestDir::new();
        let target = dir.0.join("hooks.json");
        fs::write(&target, b"original").unwrap();

        for suffix in [
            ".awb-backup",
            ".awb-backup.pending",
            ".herdr-backup",
            ".herdr-backup.pending",
        ] {
            let mut backup = target.as_os_str().to_os_string();
            backup.push(suffix);
            let backup = PathBuf::from(backup);
            fs::write(&backup, b"saved").unwrap();
            assert!(check_config_target(&target).is_err());
            assert!(write_config(&target, b"updated").is_err());
            assert_eq!(fs::read(&target).unwrap(), b"original");
            fs::remove_file(&backup).unwrap();
        }

        let hardlink = dir.0.join("hooks-hardlink.json");
        fs::hard_link(&target, &hardlink).unwrap();
        let err = write_config(&target, b"updated").unwrap_err();
        assert!(err.to_string().contains("hard links"));
        assert_eq!(fs::read(&target).unwrap(), b"original");
    }
}
