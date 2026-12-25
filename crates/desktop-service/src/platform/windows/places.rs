use std::path::PathBuf;
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
};

pub(super) const SERVICE_PROGRAM: &str = "artisan-desktop-service.exe";
pub(super) const HELPER_PROGRAM: &str = "artisan-desktop-helper.exe";
pub(super) const COMPUTER_PROGRAM: &str = "artisan-computer.exe";
pub(super) const FORGE_PROGRAM: &str = "forge.exe";
pub(super) const VERSION: &str = "version.txt";
pub(super) const RECORD: &str = "programs.json";

pub(super) fn folder() -> PathBuf {
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }
        .expect("invariant: Windows has a Program Files folder");
    let programs = PathBuf::from(super::text::read(path));
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    programs.join("Artisan Remote Desktop")
}

pub(super) fn programs() -> PathBuf {
    folder().join("programs")
}

pub(super) fn service() -> PathBuf {
    programs().join(SERVICE_PROGRAM)
}

pub(super) fn helper() -> PathBuf {
    programs().join(HELPER_PROGRAM)
}

pub(super) fn computer() -> PathBuf {
    programs().join(COMPUTER_PROGRAM)
}

pub(super) fn settings() -> PathBuf {
    folder().join("settings.json")
}

pub(super) fn version() -> PathBuf {
    programs().join(VERSION)
}

pub(super) fn record() -> PathBuf {
    programs().join(RECORD)
}

pub(super) fn log() -> PathBuf {
    folder().join("service.log")
}

pub(super) fn helper_log() -> PathBuf {
    folder().join("helper.log")
}

pub(super) fn attention_policy() -> PathBuf {
    folder().join("attention-policy.json")
}
