#![expect(
    unsafe_code,
    reason = "only Windows knows which process owns a window, and asking it is a foreign call"
)]

use std::ptr::without_provenance_mut;
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::GetWindowThreadProcessId};

pub fn owner(window: u32) -> Option<i64> {
    let window = HWND(without_provenance_mut(window as usize));
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
    (thread != 0).then(|| i64::from(process))
}
