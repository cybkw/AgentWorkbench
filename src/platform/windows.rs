use rune::{WindowHandle, raw_window_handle::RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SC_MINIMIZE, SW_MINIMIZE, ShowWindow, WM_CLOSE, WM_NCDESTROY, WM_SYSCOMMAND,
};

const MINIMIZE_SUBCLASS: usize = 0x4157_4d43;

pub(crate) fn minimize_on_close(window: &WindowHandle) {
    let installed = window.with_raw_handle(|handle| {
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err("expected a Win32 window handle");
        };
        // SAFETY: Rune calls this on the window's owning UI thread. The subclass owns no data.
        let installed = unsafe {
            SetWindowSubclass(
                handle.hwnd.get() as HWND,
                Some(subclass),
                MINIMIZE_SUBCLASS,
                0,
            )
        };
        if installed == 0 {
            return Err("SetWindowSubclass failed");
        }
        Ok(())
    });
    if let Err(error) = installed.and_then(|result| result.map_err(str::to_owned)) {
        eprintln!("Could not enable minimize on close: {error}");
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
    if message == WM_CLOSE && !rune::quitting() {
        // SAFETY: this callback receives a live window on its owner thread. The normal minimize
        // command updates winit's window state, and posting it avoids reentering the close handler.
        unsafe {
            if PostMessageW(hwnd, WM_SYSCOMMAND, SC_MINIMIZE as WPARAM, 0) == 0 {
                ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
        return 0;
    }
    // SAFETY: remove only our subclass when the window is destroyed. Preserve the rest of the
    // window's message chain, including Windows shutdown and Rune's own explicit quit.
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(subclass), id);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}
