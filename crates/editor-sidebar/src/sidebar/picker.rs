mod browse;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod native;

use super::controller::PickerIdentity;
use artisan_api::{CreateProject, DirListing, Project, ProjectId};
use artisan_folders::{Failure, Folder, Opened, Root, Selection};
use editor_core::{
    Problem,
    client::{CallError, ForgeClient},
};
use editor_ui::text::{Editor, Mode as TextMode};
use std::{cell::RefCell, rc::Rc, sync::Arc};

pub(super) use browse::{Mode, Request};

#[derive(Clone, Copy, Debug)]
pub enum Destination {
    Home,
    Parent,
    Ancestor(usize),
    Child(usize),
    Restart,
}

#[derive(Debug)]
pub(super) struct Session {
    opened: Opened,
    _interest: tokio::sync::watch::Receiver<()>,
}

#[derive(Clone, Debug)]
pub(crate) struct Location {
    trail: Vec<Folder>,
    session: Arc<Session>,
}

impl Location {
    fn home(session: Arc<Session>) -> Self {
        Self {
            trail: session.opened.home.clone(),
            session,
        }
    }

    fn selection(&self) -> Selection {
        Selection {
            session: self.session.opened.session,
            folder: self
                .trail
                .last()
                .map_or(artisan_folders::FolderId::ROOT, |folder| folder.id),
        }
    }
}

#[derive(Debug)]
pub(super) enum Directory {
    Forge {
        location: Location,
        folders: Vec<Folder>,
    },
    Legacy(DirListing),
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    Local(String),
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    Selected {
        session: Arc<Session>,
        folder: artisan_folders::FolderId,
    },
}

impl Directory {
    pub(super) fn selected(&self) -> bool {
        match self {
            Self::Forge { .. } | Self::Legacy(_) => false,
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Self::Local(_) | Self::Selected { .. } => true,
        }
    }

    pub(super) fn selectable(&self) -> bool {
        match self {
            Self::Forge { location, .. } => {
                !location.trail.is_empty() || location.session.opened.root == Root::Directory
            }
            Self::Legacy(_) => true,
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Self::Local(_) => true,
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Self::Selected { session, folder } => {
                *folder != artisan_folders::FolderId::ROOT || session.opened.root == Root::Directory
            }
        }
    }

    pub(super) fn crumbs(&self) -> Vec<&str> {
        match self {
            Self::Forge { location, .. } => location
                .trail
                .iter()
                .map(|folder| folder.name.as_str())
                .collect(),
            Self::Legacy(listing) => vec![&listing.path],
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Self::Local(path) => vec![path],
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Self::Selected { .. } => Vec::new(),
        }
    }

    pub(super) fn can_go_up(&self) -> bool {
        match self {
            Self::Forge { location, .. } => !location.trail.is_empty(),
            Self::Legacy(listing) => listing.parent.is_some(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Self::Local(_) | Self::Selected { .. } => false,
        }
    }

    pub(super) fn rows(&self) -> Vec<&str> {
        match self {
            Self::Forge { folders, .. } => {
                folders.iter().map(|folder| folder.name.as_str()).collect()
            }
            Self::Legacy(listing) => listing
                .entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Self::Local(_) | Self::Selected { .. } => Vec::new(),
        }
    }

    fn navigate(&self, destination: Destination) -> Option<Request> {
        match self {
            Self::Forge { location, folders } => {
                let mut next = location.clone();
                match destination {
                    Destination::Home => next = Location::home(Arc::clone(&location.session)),
                    Destination::Parent => {
                        next.trail.pop()?;
                    }
                    Destination::Ancestor(depth) if depth < next.trail.len() => {
                        next.trail.truncate(depth);
                    }
                    Destination::Child(index) => next.trail.push(folders.get(index)?.clone()),
                    Destination::Ancestor(_) | Destination::Restart => return None,
                }
                Some(Request::List(next))
            }
            Self::Legacy(listing) => Some(Request::Legacy(match destination {
                Destination::Home => None,
                Destination::Parent => Some(listing.parent.clone()?),
                Destination::Child(index) => Some(listing.entries.get(index)?.path.clone()),
                Destination::Restart | Destination::Ancestor(_) => return None,
            })),
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Self::Local(_) | Self::Selected { .. } => None,
        }
    }
}

#[derive(Debug)]
pub(super) struct Page {
    directory: Directory,
    id: ProjectId,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum OperationError {
    #[error(transparent)]
    Call(#[from] CallError),
    #[error(transparent)]
    Folder(#[from] Failure),
}

impl OperationError {
    fn problem(&self, action: &str) -> Problem {
        match self {
            Self::Call(error) => Problem::calling_forge(action, error),
            Self::Folder(error) => Problem::new(error.to_string()),
        }
    }

    fn expired(&self) -> bool {
        matches!(self, Self::Folder(Failure::Expired))
    }
}

impl Page {
    pub(super) async fn create(&self, client: &ForgeClient) -> Result<Project, OperationError> {
        let selection = match &self.directory {
            Directory::Forge { location, .. } => location.selection(),
            Directory::Legacy(listing) => return self.create_path(client, &listing.path).await,
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Directory::Local(path) => return self.create_path(client, path).await,
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            Directory::Selected { session, folder } => Selection {
                session: session.opened.session,
                folder: *folder,
            },
        };
        Ok(client.create_from_folder(&self.id, selection).await??)
    }

    async fn create_path(
        &self,
        client: &ForgeClient,
        path: &str,
    ) -> Result<Project, OperationError> {
        Ok(client
            .create_project(&CreateProject {
                id: self.id.clone(),
                path: path.to_owned(),
                name: None,
            })
            .await?)
    }
}

#[derive(Debug)]
enum Stage {
    Native,
    Loading(Option<Arc<Page>>),
    Ready(Arc<Page>),
    Creating(Arc<Page>),
    Failed {
        page: Option<Arc<Page>>,
        problem: Problem,
    },
}

pub struct FolderPicker {
    pub(super) identity: PickerIdentity,
    pub(super) machine: String,
    stage: Stage,
    revision: u64,
    pub(super) filter: Rc<RefCell<Editor>>,
}

impl std::fmt::Debug for FolderPicker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FolderPicker")
            .field("identity", &self.identity)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

impl FolderPicker {
    pub(super) fn new(identity: PickerIdentity, machine: String, mode: &Mode) -> Self {
        Self {
            identity,
            machine,
            stage: if mode.native() {
                Stage::Native
            } else {
                Stage::Loading(None)
            },
            revision: 0,
            filter: Rc::new(RefCell::new(Editor::new("", TextMode::SingleLine))),
        }
    }

    pub(super) fn visible(&self) -> bool {
        !(matches!(self.stage, Stage::Native)
            || self.creating() && self.directory().is_some_and(Directory::selected))
    }

    pub(super) fn filter_changed(&mut self, clear: bool) {
        if clear {
            self.filter.borrow_mut().set_text("");
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) const fn ready(&self) -> bool {
        matches!(self.stage, Stage::Ready(_))
    }

    pub const fn creating(&self) -> bool {
        matches!(self.stage, Stage::Creating(_))
    }

    pub(super) const fn loading(&self) -> bool {
        matches!(self.stage, Stage::Loading(_))
    }

    fn page(&self) -> Option<&Arc<Page>> {
        match &self.stage {
            Stage::Native => None,
            Stage::Loading(page) | Stage::Failed { page, .. } => page.as_ref(),
            Stage::Ready(page) | Stage::Creating(page) => Some(page),
        }
    }

    pub(super) fn directory(&self) -> Option<&Directory> {
        self.page().map(|page| &page.directory)
    }

    pub fn current(&self) -> Option<&str> {
        self.directory()?.crumbs().last().copied()
    }

    pub(super) fn problem(&self) -> Option<&Problem> {
        match &self.stage {
            Stage::Failed { problem, .. } => Some(problem),
            Stage::Native | Stage::Loading(_) | Stage::Ready(_) | Stage::Creating(_) => None,
        }
    }

    fn transition(&mut self, stage: Stage) {
        self.revision = self.revision.wrapping_add(1);
        self.stage = stage;
    }

    pub(super) fn navigate(&mut self, target: Destination) -> Option<Request> {
        if self.creating() || self.loading() {
            return None;
        }
        let request = match target {
            Destination::Restart => Request::Open(Mode::Browser),
            Destination::Home
            | Destination::Parent
            | Destination::Child(_)
            | Destination::Ancestor(_) => self.directory()?.navigate(target)?,
        };
        self.transition(Stage::Loading(self.page().cloned()));
        Some(request)
    }

    pub(super) fn loaded(&mut self, result: Result<Directory, OperationError>) -> bool {
        match result {
            Ok(directory) => {
                self.filter.borrow_mut().set_text("");
                let selected = directory.selected();
                self.transition(Stage::Ready(Arc::new(Page {
                    directory,
                    id: ProjectId::new(),
                })));
                selected
            }
            Err(error) => {
                self.failed("Couldn't open this folder.", &error);
                false
            }
        }
    }

    pub(super) fn begin_create(&mut self) -> Option<Arc<Page>> {
        if self.creating() || self.loading() {
            return None;
        }
        let page = Arc::clone(self.page()?);
        if !page.directory.selectable() {
            return None;
        }
        self.transition(Stage::Creating(Arc::clone(&page)));
        Some(page)
    }

    pub(super) fn failed(&mut self, action: &str, error: &OperationError) {
        let page = if error.expired() {
            None
        } else {
            self.page().cloned()
        };
        self.transition(Stage::Failed {
            page,
            problem: error.problem(action),
        });
    }
}
