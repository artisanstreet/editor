use super::{
    attachment::Source,
    controller::{Composer, ComposerTarget, SendRefusal},
    draft_body::DraftPath,
};
use editor_core::{
    ForgeClient, HostData, Problem,
    client::{CallError, ForgeFault},
    delivery::Delivery,
    runtime::{AbortHandle, runtime},
};
use std::num::NonZeroUsize;

pub const MAX_FILE_BYTES: usize = artisan_api::TUNNEL_BODY_MAX_BYTES;

#[derive(Debug)]
pub enum PickedFile {
    Image {
        name: String,
        image: aqua_ui::input::PasteImage,
    },
    File {
        name: String,
        contents: Vec<u8>,
    },
    Refused {
        name: String,
        reason: PickRefusal,
    },
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intake {
    Picture,
    OversizedPicture,
    File,
    TooLarge,
}

#[cfg(any(target_arch = "wasm32", test))]
impl Intake {
    #[must_use]
    pub(crate) fn of(mime: &str, bytes: u64) -> Self {
        match (is_picture(mime), bytes > MAX_FILE_BYTES as u64) {
            (true, false) => Self::Picture,
            (true, true) => Self::OversizedPicture,
            (false, false) => Self::File,
            (false, true) => Self::TooLarge,
        }
    }

    #[must_use]
    pub(crate) const fn undecoded(self) -> Self {
        match self {
            Self::Picture | Self::File => Self::File,
            Self::OversizedPicture | Self::TooLarge => Self::TooLarge,
        }
    }
}

#[must_use]
pub fn is_picture(mime: &str) -> bool {
    mime.starts_with("image/")
}

#[derive(Debug, thiserror::Error)]
pub enum PickRefusal {
    #[error("the file is {bytes} bytes; the limit is {MAX_FILE_BYTES}")]
    TooLarge { bytes: u64 },
    #[error("the browser couldn't read the file: {reason}")]
    Unreadable { reason: String },
}

#[derive(Debug)]
enum State {
    Uploading(AbortHandle),
    Uploaded(DraftPath),
    Failed(Problem),
}

#[derive(Debug)]
pub(crate) struct FileUpload {
    pub(crate) key: u64,
    pub(crate) name: String,
    target: ComposerTarget,
    state: State,
}

impl FileUpload {
    pub(crate) const fn problem(&self) -> Option<&Problem> {
        match &self.state {
            State::Failed(problem) => Some(problem),
            State::Uploading(_) | State::Uploaded(_) => None,
        }
    }
}

impl Drop for FileUpload {
    fn drop(&mut self) {
        if let State::Uploading(task) = &self.state {
            task.abort();
        }
    }
}

type Completion = (u64, Result<DraftPath, CallError>);

#[derive(Debug)]
pub struct FileUploads {
    items: Vec<FileUpload>,
    next: u64,
    delivery: Delivery<Completion>,
}

impl Default for FileUploads {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next: 0,
            delivery: Delivery::new(
                NonZeroUsize::new(32)
                    .expect("invariant: the file upload delivery capacity is non-zero"),
            ),
        }
    }
}

impl FileUploads {
    pub fn wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.delivery.wake_mailbox()
    }

    pub(crate) fn shown(&self, target: &ComposerTarget) -> impl Iterator<Item = &FileUpload> {
        self.items.iter().filter(move |item| item.target == *target)
    }

    pub(crate) fn blocking(&self, target: &ComposerTarget) -> Option<SendRefusal> {
        self.shown(target)
            .map(|item| match &item.state {
                State::Uploading(_) | State::Uploaded(_) => SendRefusal::FileUploading,
                State::Failed(_) => SendRefusal::FileFailed,
            })
            .max_by_key(|refusal| *refusal == SendRefusal::FileFailed)
    }

    fn insert(&mut self, target: ComposerTarget, name: String, state: State) {
        let key = self.next;
        self.next += 1;
        self.items.push(FileUpload {
            key,
            name,
            target,
            state,
        });
    }

    fn start(
        &mut self,
        target: ComposerTarget,
        client: ForgeClient,
        name: String,
        contents: Vec<u8>,
    ) {
        let key = self.next;
        let sender = self.delivery.sender();
        let sent = name.clone();
        let task = runtime().spawn(async move {
            let result = client
                .put_upload(&sent, contents)
                .await
                .map(DraftPath::from);
            sender.offer((key, result)).await;
        });
        self.insert(target, name, State::Uploading(task.abort_handle()));
    }

    fn remove(&mut self, key: u64) {
        self.items.retain(|item| item.key != key);
    }

    fn drain(&mut self) -> Vec<(ComposerTarget, Problem)> {
        let mut failed = Vec::new();
        for (key, result) in self.delivery.drain() {
            let Some(item) = self.items.iter_mut().find(|item| item.key == key) else {
                continue;
            };
            item.state = match result {
                Ok(path) => State::Uploaded(path),
                Err(error) => {
                    tracing::warn!(key, error = %diagnostics::chain(&error), "couldn't upload a file");
                    let problem = upload_problem(&item.name, &error);
                    failed.push((item.target.clone(), problem.clone()));
                    State::Failed(problem)
                }
            };
        }
        failed
    }

    fn take_uploaded(&mut self, target: &ComposerTarget) -> Vec<DraftPath> {
        self.items
            .extract_if(.., |item| {
                item.target == *target && matches!(item.state, State::Uploaded(_))
            })
            .filter_map(|item| match &item.state {
                State::Uploaded(path) => Some(path.clone()),
                State::Uploading(_) | State::Failed(_) => None,
            })
            .collect()
    }
}

fn upload_problem(name: &str, error: &CallError) -> Problem {
    if error.fault() == ForgeFault::Unrecognised {
        Problem::caused_by(
            format!(
                "Couldn't attach {name}. This Forge is too old to receive files. Update it, then try again."
            ),
            error,
        )
    } else {
        Problem::calling_forge(&format!("Couldn't attach {name}."), error)
    }
}

fn refusal_problem(name: &str, reason: &PickRefusal) -> Problem {
    match reason {
        PickRefusal::TooLarge { .. } => Problem::caused_by(
            format!(
                "Couldn't attach {name}. A file can be at most {} MB.",
                MAX_FILE_BYTES / (1024 * 1024)
            ),
            reason,
        ),
        PickRefusal::Unreadable { .. } => {
            Problem::caused_by(format!("Couldn't read {name}. Try again."), reason)
        }
    }
}

impl Composer {
    pub fn attach(&mut self, host: Option<&HostData>, picked: PickedFile) {
        match (picked, host) {
            (PickedFile::Image { name, image }, _) => {
                self.add_image(Source::Clipboard(image), name);
            }
            (PickedFile::File { name, contents }, Some(host)) => {
                self.uploads
                    .start(self.target.clone(), host.client.clone(), name, contents);
            }
            (PickedFile::File { name, .. }, None) => {
                self.notice = Some(Problem::new(format!(
                    "Couldn't attach {name}. This Forge reconnected. Try again in a moment."
                )));
            }
            (PickedFile::Refused { name, reason }, _) => {
                self.notice = Some(refusal_problem(&name, &reason));
            }
        }
    }

    pub(crate) fn remove_upload(&mut self, key: u64) {
        self.uploads.remove(key);
    }

    pub(crate) fn drain_uploads(&mut self) {
        for (target, problem) in self.uploads.drain() {
            if target == self.target {
                self.notice = Some(problem);
            }
        }
        if !self.draft_editable() {
            return;
        }
        for path in self.uploads.take_uploaded(&self.target) {
            if self.link_path(path, false) {
                self.save_edit();
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/composer/file_upload.rs"]
mod tests;
