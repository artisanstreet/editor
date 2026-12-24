use std::{ffi::OsStr, os::windows::ffi::OsStrExt as _};
use windows::core::PWSTR;

pub(super) fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

pub(super) fn read(text: PWSTR) -> String {
    String::from_utf16_lossy(unsafe { text.as_wide() })
}
