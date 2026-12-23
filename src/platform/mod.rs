mod windows;

pub(crate) use windows::{
    confirm_rune_close, foreground, install_window_controls, local_timestamp, minimize_to_tray,
    notify, open_local_path, register_window_waker, take_close_requested, take_notification,
    take_tray_quit_requested,
};
