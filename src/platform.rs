use std::{
    cell::RefCell,
    ffi::c_void,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr::{null, null_mut},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
    },
};

use awok_core::APP_NAME;
use awok_core::fs_util::canonical_compatible_path;
use rune::{Waker, WindowHandle, raw_window_handle::RawWindowHandle};
use windows_sys::Win32::Foundation::{
    FILETIME, HWND, LPARAM, LRESULT, LocalFree, POINT, SYSTEMTIME, WPARAM,
};
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, RemoveWindowSubclass, SE_ERR_NOASSOC,
    SetWindowSubclass, Shell_NotifyIconW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GWLP_HINSTANCE, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE,
    LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterWindowMessageW,
    SC_MINIMIZE, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SetForegroundWindow,
    ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    WM_APP, WM_CLOSE, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NCDESTROY, WM_NULL, WM_RBUTTONUP,
    WM_SYSCOMMAND,
};

const WORKBENCH_SUBCLASS: usize = 0x4157_4d43;
const TRAY_ICON_ID: u32 = 1;
const WM_AWB_MINIMIZE_TO_TRAY: u32 = WM_APP + 0x40;
const WM_AWB_TRAY_EVENT: u32 = WM_APP + 0x41;
const MENU_SHOW_WINDOW: usize = 1001;
const MENU_QUIT_APP: usize = 1002;

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_ICON_ACTIVE: AtomicBool = AtomicBool::new(false);
static TRAY_ICON_HANDLE: AtomicIsize = AtomicIsize::new(0);
static CLOSE_REQUESTED: AtomicBool = AtomicBool::new(false);
static TRAY_QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
static WINDOW_WAKER: Mutex<Option<Waker>> = Mutex::new(None);

thread_local! {
    static MAIN_WINDOW: RefCell<Option<WindowHandle>> = const { RefCell::new(None) };
}

const WINDOWS_EPOCH_SECS: u64 = 11_644_473_600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LocalDateTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

pub(crate) fn utc_iso_to_epoch(value: &str) -> Option<u64> {
    let utc = value.strip_suffix('Z')?;
    let (raw, fraction) = match utc.split_once('.') {
        Some((raw, fraction)) => {
            if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (raw, fraction)
        }
        None => (utc, ""),
    };
    let _ = fraction;
    if raw.len() != 19
        || !raw.bytes().zip(b"0000-00-00T00:00:00").all(|(c, mask)| {
            if *mask == b'0' {
                c.is_ascii_digit()
            } else {
                c == *mask
            }
        })
    {
        return None;
    }
    let input = SYSTEMTIME {
        wYear: raw[..4].parse().ok()?,
        wMonth: raw[5..7].parse().ok()?,
        wDay: raw[8..10].parse().ok()?,
        wHour: raw[11..13].parse().ok()?,
        wMinute: raw[14..16].parse().ok()?,
        wSecond: raw[17..19].parse().ok()?,
        ..Default::default()
    };
    let mut ft = FILETIME::default();
    // SAFETY: Both buffers have the Win32 layout and remain valid for the call.
    if unsafe { SystemTimeToFileTime(&input, &mut ft) } == 0 {
        return None;
    }
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    (ticks / 10_000_000).checked_sub(WINDOWS_EPOCH_SECS)
}

pub(crate) fn epoch_to_local_datetime(epoch: u64) -> Option<LocalDateTime> {
    let ticks = epoch
        .checked_add(WINDOWS_EPOCH_SECS)?
        .checked_mul(10_000_000)?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: Null selects the current Windows time zone; all pointers refer to live buffers.
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local) == 0
        {
            return None;
        }
    }
    Some(LocalDateTime {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        hour: local.wHour,
        minute: local.wMinute,
        second: local.wSecond,
    })
}

pub(crate) fn local_timestamp() -> String {
    let unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if let Some(time) = epoch_to_local_datetime(unix_secs) {
        return format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            time.year, time.month, time.day, time.hour, time.minute, time.second
        );
    }
    let ticks = unix_secs
        .saturating_add(WINDOWS_EPOCH_SECS)
        .saturating_mul(10_000_000);
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: Both buffers are validly initialized for the duration of the call.
    unsafe {
        FileTimeToSystemTime(&file, &mut utc);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        utc.wYear, utc.wMonth, utc.wDay, utc.wHour, utc.wMinute, utc.wSecond
    )
}

struct LocalAllocGuard(*mut c_void);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Pointer was allocated by Win32 DPAPI via LocalAlloc.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

// DPAPI keeps replies and queued prompts out of plaintext files, including staged files.
pub(crate) fn dpapi_protect(bytes: &[u8], seal: bool) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(io::Error::other)?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI reads `input` only for this call and populates `out.pbData` via LocalAlloc.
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
        let _guard = LocalAllocGuard(out.pbData.cast());
        if out.cbData == 0 {
            return Ok(Vec::new());
        }
        if out.pbData.is_null() {
            return Err(io::Error::other("DPAPI 返回空缓冲区"));
        }
        Ok(std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec())
    }
}

pub(crate) fn create_kill_on_close_job() -> io::Result<OwnedHandle> {
    // SAFETY: An unnamed job with default security needs no input pointers.
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a fresh handle owned by this job.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The buffer is initialized, correctly sized, and alive for the call.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

pub(crate) fn assign_process_to_job(job: &OwnedHandle, child: &Child) -> io::Result<()> {
    // SAFETY: Both handles are owned and live for the duration of the call.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn register_window_waker(waker: Waker) {
    if let Ok(mut guard) = WINDOW_WAKER.lock() {
        *guard = Some(waker);
    }
}

fn wake_app() {
    if let Ok(guard) = WINDOW_WAKER.lock()
        && let Some(waker) = guard.as_ref()
    {
        waker();
    }
}

static NOTIFICATION_CLICK: AtomicBool = AtomicBool::new(false);

pub(crate) fn take_notification() -> bool {
    NOTIFICATION_CLICK.swap(false, Ordering::AcqRel)
}

pub(crate) fn foreground() -> bool {
    let hwnd = MAIN_HWND.load(Ordering::Acquire) as HWND;
    !hwnd.is_null() && unsafe { GetForegroundWindow() == hwnd }
}

pub(crate) fn notify(message: &str) {
    let hwnd = MAIN_HWND.load(Ordering::Acquire) as HWND;
    if hwnd.is_null() {
        return;
    }
    // Called on the UI thread. Only send status and local terminal number to the shell.
    unsafe {
        if !TRAY_ICON_ACTIVE.load(Ordering::Acquire) && !add_tray_icon(hwnd) {
            return;
        }
        let mut data = build_notify_data(hwnd, false);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_INFO;
        for (dst, c) in data
            .szInfoTitle
            .iter_mut()
            .take(63)
            .zip(APP_NAME.encode_utf16())
        {
            *dst = c
        }
        for (dst, c) in data.szInfo.iter_mut().take(255).zip(message.encode_utf16()) {
            *dst = c
        }
        Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

pub(crate) fn take_close_requested() -> bool {
    CLOSE_REQUESTED.swap(false, Ordering::AcqRel)
}

pub(crate) fn take_tray_quit_requested() -> bool {
    TRAY_QUIT_REQUESTED.swap(false, Ordering::AcqRel)
}

pub(crate) fn minimize_to_tray() -> bool {
    let hwnd = MAIN_HWND.load(Ordering::Acquire) as HWND;
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: `MAIN_HWND` is cleared on `WM_NCDESTROY`; posting a custom message runs tray setup
    // and window hiding on the window's owning UI thread.
    unsafe { PostMessageW(hwnd, WM_AWB_MINIMIZE_TO_TRAY, 0, 0) != 0 }
}

fn should_open_as_text(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    const SCRIPT_EXTENSIONS: &[&str] = &[
        "ahk", "bat", "cmd", "hta", "inf", "ins", "isp", "js", "jse", "pl", "ps1", "psm1", "py",
        "pyw", "rb", "reg", "sct", "sh", "vb", "vbe", "vbs", "ws", "wsc", "wsf", "wsh",
    ];
    SCRIPT_EXTENSIONS
        .iter()
        .any(|ext| extension.eq_ignore_ascii_case(ext))
}

pub(crate) fn open_local_path(path: &Path) -> io::Result<()> {
    let path = canonical_compatible_path(path);
    if path.metadata()?.is_file() && should_open_as_text(&path) {
        return open_as_text(&path);
    }

    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: Both strings are NUL-terminated, and Windows gets a literal path and no arguments.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::w!("open"),
            name.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as usize;
    if result > 32 {
        return Ok(());
    }
    if result == SE_ERR_NOASSOC as usize
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ["log", "markdown", "md", "txt"]
                    .iter()
                    .any(|plain| ext.eq_ignore_ascii_case(plain))
            })
    {
        return open_as_text(&path);
    }
    Err(io::Error::other(format!(
        "Windows 无法打开路径（错误 {result}）"
    )))
}

fn open_as_text(path: &Path) -> io::Result<()> {
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "无法定位 Windows 系统目录"))?;
    Command::new(system_root.join("System32").join("notepad.exe"))
        .arg(path)
        .spawn()
        .map(|_| ())
}

pub(crate) fn install_window_controls(window: &WindowHandle) {
    MAIN_WINDOW.set(Some(window.clone()));
    let installed = window.with_raw_handle(|handle| {
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err("expected a Win32 window handle");
        };
        let hwnd = handle.hwnd.get() as HWND;
        // SAFETY: Rune calls this on the window's owning UI thread. The subclass owns no data.
        let installed = unsafe { SetWindowSubclass(hwnd, Some(subclass), WORKBENCH_SUBCLASS, 0) };
        if installed == 0 {
            return Err("SetWindowSubclass failed");
        }
        MAIN_HWND.store(hwnd as isize, Ordering::Release);
        // SAFETY: Passing a static NUL-terminated UTF-16 string to RegisterWindowMessageW.
        let msg = unsafe { RegisterWindowMessageW(windows_sys::w!("TaskbarCreated")) };
        TASKBAR_CREATED_MSG.store(msg, Ordering::Release);
        Ok(())
    });
    if let Err(error) = installed.and_then(|result| result.map_err(str::to_owned)) {
        eprintln!("Could not install workbench window controls: {error}");
    }
}

pub(crate) fn show_main_window() -> bool {
    let Some(window) = MAIN_WINDOW.with_borrow(Clone::clone) else {
        return false;
    };
    window.open();
    true
}

unsafe fn tray_icon_handle(hwnd: HWND) -> HICON {
    let existing = TRAY_ICON_HANDLE.load(Ordering::Acquire) as HICON;
    if !existing.is_null() {
        return existing;
    }
    // SAFETY: Valid live window handle on UI thread.
    let instance = unsafe { GetWindowLongPtrW(hwnd, GWLP_HINSTANCE) } as *mut core::ffi::c_void;
    let loaded = unsafe {
        LoadImageW(
            instance,
            std::ptr::without_provenance::<u16>(1),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE,
        ) as HICON
    };
    if !loaded.is_null() {
        TRAY_ICON_HANDLE.store(loaded as isize, Ordering::Release);
        return loaded;
    }
    unsafe { LoadIconW(null_mut(), IDI_APPLICATION) }
}

unsafe fn build_notify_data(hwnd: HWND, with_icon_and_tip: bool) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    if with_icon_and_tip {
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_AWB_TRAY_EVENT;
        nid.hIcon = unsafe { tray_icon_handle(hwnd) };
        let tip: Vec<u16> = APP_NAME.encode_utf16().collect();
        let len = tip.len().min(nid.szTip.len().saturating_sub(1));
        nid.szTip[..len].copy_from_slice(&tip[..len]);
    }
    nid
}

unsafe fn add_tray_icon(hwnd: HWND) -> bool {
    let nid = unsafe { build_notify_data(hwnd, true) };
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 };
    if ok {
        TRAY_ICON_ACTIVE.store(true, Ordering::Release);
    }
    ok
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    if TRAY_ICON_ACTIVE.swap(false, Ordering::AcqRel) {
        let nid = unsafe { build_notify_data(hwnd, false) };
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }
}

unsafe fn restore_from_tray(hwnd: HWND) {
    unsafe {
        remove_tray_icon(hwnd);
        if !show_main_window() {
            ShowWindow(hwnd, SW_SHOW);
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
}

unsafe fn show_tray_context_menu(hwnd: HWND) {
    // SAFETY: Executed on the window's owning UI thread in response to WM_RBUTTONUP.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let show_label: Vec<u16> = format!("显示 {APP_NAME}")
            .encode_utf16()
            .chain([0])
            .collect();
        AppendMenuW(menu, MF_STRING, MENU_SHOW_WINDOW, show_label.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, MENU_QUIT_APP, windows_sys::w!("完全退出"));

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // Per Win32 TrackPopupMenu docs, set foreground before tracking and post WM_NULL after.
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        ) as usize;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd {
            MENU_SHOW_WINDOW => restore_from_tray(hwnd),
            MENU_QUIT_APP => {
                remove_tray_icon(hwnd);
                TRAY_QUIT_REQUESTED.store(true, Ordering::Release);
                wake_app();
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_AWB_MINIMIZE_TO_TRAY {
        unsafe {
            if TRAY_ICON_ACTIVE.load(Ordering::Acquire) || add_tray_icon(hwnd) {
                // Hiding only the HWND leaves Rune presenting every terminal update.
                if let Some(window) = MAIN_WINDOW.with_borrow(Clone::clone) {
                    window.hide();
                } else {
                    ShowWindow(hwnd, SW_HIDE);
                }
            } else if PostMessageW(hwnd, WM_SYSCOMMAND, SC_MINIMIZE as WPARAM, 0) == 0 {
                ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
        return 0;
    }
    if message == WM_AWB_TRAY_EVENT {
        let event = (lparam as u32) & 0xffff;
        unsafe {
            match event {
                NIN_BALLOONUSERCLICK => {
                    restore_from_tray(hwnd);
                    NOTIFICATION_CLICK.store(true, Ordering::Release);
                    wake_app();
                }
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => restore_from_tray(hwnd),
                WM_RBUTTONUP => show_tray_context_menu(hwnd),
                _ => {}
            }
        }
        return 0;
    }
    let taskbar_msg = TASKBAR_CREATED_MSG.load(Ordering::Acquire);
    if taskbar_msg != 0 && message == taskbar_msg && TRAY_ICON_ACTIVE.load(Ordering::Acquire) {
        unsafe {
            add_tray_icon(hwnd);
        }
    }
    if message == WM_CLOSE && !rune::quitting() {
        CLOSE_REQUESTED.store(true, Ordering::Release);
        wake_app();
        return 0;
    }
    // SAFETY: remove only our subclass when the window is destroyed. Preserve the rest of the
    // window's message chain, including Windows shutdown and Rune's own explicit quit.
    unsafe {
        if message == WM_NCDESTROY {
            remove_tray_icon(hwnd);
            let icon = TRAY_ICON_HANDLE.swap(0, Ordering::AcqRel) as HICON;
            if !icon.is_null() {
                DestroyIcon(icon);
            }
            MAIN_HWND.store(0, Ordering::Release);
            RemoveWindowSubclass(hwnd, Some(subclass), id);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_extensions_open_as_text_case_insensitively() {
        for ext in [
            "ahk", "bat", "cmd", "hta", "inf", "ins", "isp", "js", "jse", "pl", "ps1", "psm1",
            "py", "pyw", "rb", "reg", "sct", "sh", "vb", "vbe", "vbs", "ws", "wsc", "wsf", "wsh",
        ] {
            let lower = PathBuf::from(format!("script.{ext}"));
            let upper = PathBuf::from(format!("SCRIPT.{}", ext.to_ascii_uppercase()));
            assert!(should_open_as_text(&lower), "{ext}");
            assert!(should_open_as_text(&upper), "{ext}");
        }
        assert!(should_open_as_text(Path::new(r"C:\Work\deploy.Ps1")));

        for safe in [
            "README.md",
            "src/main.rs",
            "screenshot.png",
            "screenshot.PNG",
            "Makefile",
            r"C:\dir.bat\notes.txt",
        ] {
            assert!(!should_open_as_text(Path::new(safe)), "{safe}");
        }
    }

    #[test]
    fn local_timestamp_uses_expected_format() {
        let timestamp = local_timestamp();
        let bytes = timestamp.as_bytes();
        assert_eq!(bytes.len(), 19, "{timestamp}");
        assert_eq!(bytes[4], b'-');
        assert_eq!(bytes[7], b'-');
        assert_eq!(bytes[10], b' ');
        assert_eq!(bytes[13], b':');
        assert_eq!(bytes[16], b':');

        let year: u16 = timestamp[0..4].parse().unwrap();
        let month: u8 = timestamp[5..7].parse().unwrap();
        let day: u8 = timestamp[8..10].parse().unwrap();
        let hour: u8 = timestamp[11..13].parse().unwrap();
        let minute: u8 = timestamp[14..16].parse().unwrap();
        let second: u8 = timestamp[17..19].parse().unwrap();
        assert!(year >= 2000);
        assert!((1..=12).contains(&month));
        assert!((1..=31).contains(&day));
        assert!(hour <= 23);
        assert!(minute <= 59);
        assert!(second <= 59);
    }

    #[test]
    fn dpapi_round_trips_and_time_and_job_primitives_work() {
        let plain = b"awok-dpapi-roundtrip-\xe6\xb5\x8b\xe8\xaf\x95";
        let sealed = dpapi_protect(plain, true).unwrap();
        assert_ne!(sealed, plain);
        assert_eq!(dpapi_protect(&sealed, false).unwrap(), plain);

        let epoch = utc_iso_to_epoch("2026-12-24T12:34:56.789Z").unwrap();
        let local = epoch_to_local_datetime(epoch).unwrap();
        assert!(local.year >= 2026);
        assert!(utc_iso_to_epoch("2026-12-24T12:34:56.Z").is_none());
        assert!(utc_iso_to_epoch("not-a-timestamp").is_none());

        let _job = create_kill_on_close_job().unwrap();
    }

    #[test]
    #[ignore = "invokes real ShellExecuteW"]
    fn opens_executable_path_from_terminal() {
        let system_root = std::env::var("SystemRoot").unwrap();
        // where.exe exits immediately when launched without arguments.
        let path = PathBuf::from(system_root)
            .join("System32")
            .join("where.exe");
        open_local_path(&path).unwrap();
    }
}
