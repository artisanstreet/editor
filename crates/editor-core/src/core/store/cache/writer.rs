use super::Recent;
use super::seal::{self, SaveError, Slot};
use crate::core::host::ThreadSnapshot;
use crate::core::runtime::runtime;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub(super) enum Save {
    Sidebar(Slot, Arc<ThreadSnapshot>),
    Conversation(Slot, Arc<Recent>),
    Erase(PathBuf),
}

impl Save {
    fn path(&self) -> &PathBuf {
        match self {
            Self::Sidebar(slot, _) | Self::Conversation(slot, _) => &slot.path,
            Self::Erase(path) => path,
        }
    }

    fn write(self) -> Result<(), SaveError> {
        match self {
            Self::Sidebar(slot, value) => slot.write(&*value),
            Self::Conversation(slot, value) => slot.write(&*value),
            Self::Erase(path) => seal::erase(&path),
        }
    }
}

#[derive(Default)]
struct Pending(Mutex<BTreeMap<PathBuf, Save>>);

impl Pending {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PathBuf, Save>> {
        self.0
            .lock()
            .expect("invariant: queueing a workspace snapshot never panics")
    }

    fn flush(&self) {
        let writes = std::mem::take(&mut *self.lock());
        for (path, save) in writes {
            if let Err(error) = save.write() {
                tracing::warn!(path = %path.display(), error = %diagnostics::chain(&error), "could not persist the workspace");
            }
        }
    }
}

pub(super) struct Writer {
    pending: Arc<Pending>,
    sender: mpsc::Sender<()>,
}

impl Writer {
    pub(super) fn new() -> Self {
        let pending = Arc::new(Pending::default());
        let queue = Arc::clone(&pending);
        let (sender, mut receiver) = mpsc::channel(1);
        drop(runtime().spawn(async move {
            while receiver.recv().await.is_some() {
                let writes = Arc::clone(&queue);
                if let Err(error) = runtime().spawn_blocking(move || writes.flush()).await {
                    tracing::warn!(%error, "the workspace writer stopped before saving");
                }
            }
        }));
        Self { pending, sender }
    }

    pub(super) fn queue(&self, write: Save) {
        self.pending.lock().insert(write.path().clone(), write);
        match self.sender.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(())) => {}
            Err(mpsc::error::TrySendError::Closed(())) => {
                tracing::warn!("the workspace writer stopped before saving");
            }
        }
    }
}
