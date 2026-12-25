#[cfg(not(target_arch = "wasm32"))]
mod decode;
#[cfg(not(target_arch = "wasm32"))]
mod desktop;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub mod groove;
#[cfg(not(target_arch = "wasm32"))]
mod mix;
#[cfg(not(target_arch = "wasm32"))]
mod output;
#[cfg(all(unix, not(target_vendor = "apple")))]
pub mod pulse;
#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "AVAudioSession is an Objective-C interface without safe bindings"
)]
pub mod session;
#[cfg(not(target_arch = "wasm32"))]
mod state;
#[cfg(not(target_arch = "wasm32"))]
mod stream;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::Player;
#[cfg(target_arch = "wasm32")]
pub use web::Player;

use std::path::PathBuf;
use std::time::Duration;

fn play_offset(position: Duration, duration: Option<Duration>) -> Duration {
    if duration.is_some_and(|end| position >= end) {
        Duration::ZERO
    } else {
        position
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub track: Option<PathBuf>,
    pub state: PlaybackState,
    pub position: Duration,
    pub duration: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Idle,
    Loading,
    Playing,
    Paused,
    Ended,
    Failed(String),
}

#[cfg(test)]
#[path = "../tests/lib.rs"]
mod tests;
