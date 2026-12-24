pub mod broker;
pub mod ipc;
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "refusing every link on the way to a file needs the native Windows call"
)]
pub mod local_file;
pub mod platform;
pub mod startup;
