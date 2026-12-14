use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::{Snapshot, decode, state::Shared, stream};

#[derive(Debug, thiserror::Error)]
enum StartDecoderError {
    #[error("Couldn't start the audio decoder")]
    Spawn {
        track: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Clone)]
pub struct Player {
    owner: Arc<Owner>,
}

impl fmt::Debug for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Player")
            .field("snapshot", &self.snapshot())
            .finish()
    }
}

struct Owner {
    shared: Arc<Shared>,
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.shared.lock().stop();
    }
}

impl Player {
    #[must_use]
    pub fn new() -> Self {
        Self {
            owner: Arc::new(Owner {
                shared: Arc::new(Shared::default()),
            }),
        }
    }

    pub fn play(&self, path: &Path) {
        let path = path.to_path_buf();
        self.start(path.clone(), Duration::ZERO, move || {
            decode::StreamDecoder::open(&path)
        });
    }

    pub fn play_bytes(&self, track: &Path, bytes: Arc<[u8]>) {
        self.play_bytes_at(track, bytes, Duration::ZERO);
    }

    pub fn play_bytes_at(&self, track: &Path, bytes: Arc<[u8]>, position: Duration) {
        self.start(track.to_path_buf(), position, move || {
            decode::StreamDecoder::bytes(bytes)
        });
    }

    fn start(
        &self,
        track: PathBuf,
        position: Duration,
        decode: impl FnOnce() -> Result<decode::StreamDecoder, decode::OpenAudioError> + Send + 'static,
    ) {
        let shared = Arc::clone(&self.owner.shared);
        let generation = shared.lock().begin(track.clone());
        let decoder_shared = Arc::clone(&shared);
        let spawned = thread::Builder::new()
            .name("artisan-audio-decode".to_owned())
            .spawn(move || match decode() {
                Ok(decoder) => stream::play(&decoder_shared, generation, decoder, position),
                Err(error) => decoder_shared.lock().fail(generation, &error),
            });
        if let Err(source) = spawned {
            shared
                .lock()
                .fail(generation, &StartDecoderError::Spawn { track, source });
        }
    }

    pub fn set_volume(&self, percent: u8) {
        self.owner.shared.lock().set_volume(percent);
    }

    pub fn pause(&self) {
        self.owner.shared.lock().pause();
    }

    pub fn resume(&self) {
        self.owner.shared.lock().resume();
    }

    pub fn seek(&self, position: Duration) {
        self.owner.shared.lock().seek(position);
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.owner.shared.lock().snapshot()
    }
}

impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}
