use platform_macos::{
    apps::frontmost_pid, ax::bindings::focused_window_id_of_pid, windows::window_info_by_id,
};

pub fn focused() -> Option<u32> {
    frontmost_pid()
        .and_then(focused_window_id_of_pid)
        .map(|window| window.root)
}

pub fn owner(window: u32) -> Option<i64> {
    window_info_by_id(window).map(|window| i64::from(window.pid))
}
