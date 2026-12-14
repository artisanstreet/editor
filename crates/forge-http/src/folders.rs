use crate::routes::App;
use artisan_api::{CreateProject, DeviceId, Project, ProjectId};
use artisan_folders::{
    Failure, Folder, FolderId, Opened, Selection, SessionId,
    forge::{BrowseError, Folders},
};
use axum::{
    Json, Router,
    extract::{Extension, Path, State},
    http::StatusCode,
    routing::post,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::Semaphore, time::Instant};

const LIFETIME: Duration = Duration::from_mins(20);
const MAX_SESSIONS: usize = 16;
const MAX_PER_DEVICE: usize = 4;
static READS: Semaphore = Semaphore::const_new(4);

struct Session {
    owner: DeviceId,
    used: Instant,
    tree: Arc<Mutex<Folders>>,
}

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<SessionId, Session>>);

impl Sessions {
    pub(crate) async fn expire(self: Arc<Self>, shutdown: tokio_util::sync::CancellationToken) {
        loop {
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = tokio::time::sleep(LIFETIME) => self.with(|_, _| ()),
            }
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut HashMap<SessionId, Session>, Instant) -> T) -> T {
        let mut sessions = self
            .0
            .lock()
            .expect("invariant: folder sessions are intact");
        let now = Instant::now();
        sessions.retain(|_, session| now.duration_since(session.used) < LIFETIME);
        f(&mut sessions, now)
    }

    fn insert(&self, owner: DeviceId, id: SessionId, tree: Folders) -> Result<(), Failure> {
        self.with(|sessions, now| {
            let device_sessions = sessions
                .iter()
                .filter(|(_, session)| session.owner == owner);
            if device_sessions.clone().count() >= MAX_PER_DEVICE {
                let oldest = device_sessions
                    .min_by_key(|(_, session)| session.used)
                    .map(|(key, _)| *key)
                    .expect("invariant: a device at the picker limit has a session");
                sessions.remove(&oldest);
            } else if sessions.len() >= MAX_SESSIONS {
                return Err(Failure::Busy);
            }
            sessions.insert(
                id,
                Session {
                    owner,
                    used: now,
                    tree: Arc::new(Mutex::new(tree)),
                },
            );
            Ok(())
        })
    }

    fn get(&self, owner: &DeviceId, session: SessionId) -> Result<Arc<Mutex<Folders>>, Failure> {
        self.with(|sessions, now| {
            let session = sessions
                .get_mut(&session)
                .filter(|current| &current.owner == owner)
                .ok_or(Failure::Expired)?;
            session.used = now;
            Ok(Arc::clone(&session.tree))
        })
    }

    fn close(&self, owner: &DeviceId, id: SessionId) {
        self.with(|sessions, _| {
            if sessions
                .get(&id)
                .is_some_and(|session| &session.owner == owner)
            {
                sessions.remove(&id);
            }
        });
    }

    async fn visit<T: Send + 'static>(
        &self,
        owner: &DeviceId,
        selection: Selection,
        operation: impl FnOnce(&mut Folders, FolderId) -> Result<T, BrowseError> + Send + 'static,
    ) -> Result<T, Failure> {
        let tree = self.get(owner, selection.session)?;
        read(owner, move || {
            let mut tree = tree.lock().expect("invariant: folder registry is intact");
            operation(&mut tree, selection.folder)
        })
        .await
    }
}

async fn read<T: Send + 'static>(
    owner: &DeviceId,
    operation: impl FnOnce() -> Result<T, BrowseError> + Send + 'static,
) -> Result<T, Failure> {
    let permit = READS.try_acquire().map_err(|error| {
        tracing::debug!(device = %owner, %error, "Folder requests at capacity");
        Failure::Busy
    })?;
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await
    .map_err(|error| {
        tracing::error!(device = %owner, %error, "Folder reader failed");
        Failure::Unavailable
    })?;
    result.map_err(|error| {
        tracing::warn!(device = %owner, error = %diagnostics::chain(&error), "Cannot browse project folder");
        error.failure()
    })
}

async fn start(sessions: &Sessions, owner: DeviceId, home: PathBuf) -> Result<Opened, Failure> {
    let (tree, opened) = read(&owner, move || Folders::computer(&home)).await?;
    sessions.insert(owner, opened.session, tree)?;
    Ok(opened)
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/fs/folders/open", post(open))
        .route("/fs/folders/list", post(list))
        .route("/fs/folders/close", post(close))
        .route("/projects/{id}/folder", post(create))
}

async fn open(
    State(app): State<App>,
    Extension(owner): Extension<DeviceId>,
) -> Json<Result<Opened, Failure>> {
    Json(match dirs::home_dir() {
        Some(home) => start(&app.folders, owner, home).await,
        None => Err(Failure::Unavailable),
    })
}

async fn list(
    State(app): State<App>,
    Extension(owner): Extension<DeviceId>,
    Json(selection): Json<Selection>,
) -> Json<Result<Vec<Folder>, Failure>> {
    Json(app.folders.visit(&owner, selection, Folders::list).await)
}

async fn close(
    State(app): State<App>,
    Extension(owner): Extension<DeviceId>,
    Json(session): Json<SessionId>,
) -> StatusCode {
    app.folders.close(&owner, session);
    StatusCode::NO_CONTENT
}

async fn create(
    State(app): State<App>,
    Extension(owner): Extension<DeviceId>,
    Path(id): Path<String>,
    Json(selection): Json<Selection>,
) -> crate::routes::Result<Json<Result<Project, Failure>>> {
    let path = match app
        .folders
        .visit(&owner, selection, |tree, folder| tree.resolve(folder))
        .await
    {
        Ok(path) => path,
        Err(error) => return Ok(Json(Err(error))),
    };
    let request = CreateProject {
        id: ProjectId(id),
        path,
        name: None,
    };
    let project = app.hub.store().create_project(request).await?;
    Ok(Json(Ok(project)))
}

#[cfg(test)]
#[path = "../tests/folders.rs"]
mod tests;
