pub mod crash;
#[cfg(not(target_arch = "wasm32"))]
pub mod crash_record;
pub mod frames;
pub mod log_file;
pub mod recent;
mod recurring;
#[cfg(not(target_arch = "wasm32"))]
pub mod run_marker;
pub mod spans;
pub mod subscriber;

pub use crash::CrashReporter;
#[cfg(not(target_arch = "wasm32"))]
pub use crash_record::CrashRecord;
pub use log_file::{Destination, Limit, OpenLogError};
pub use recent::RecentLines;
pub use recurring::RecurringError;
#[cfg(not(target_arch = "wasm32"))]
pub use run_marker::{EndedRun, RunMarker};
pub use spans::Spans;
pub use subscriber::{ExtraLayer, SubscribeError, subscribe, subscribe_with};

pub fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}
