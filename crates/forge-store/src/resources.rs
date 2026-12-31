use crate::Store;
use crate::error::AtStep as _;
use crate::error::{StorageError, operation_error};
use crate::read::JsonBody;
use artisan_api::{ItemId, Project, ProjectId, Thread, ThreadId};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

type Result<T, E = ResourceFailure> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum ResourceFailure {
    #[error("{step} {}", path.display())]
    Io {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Storage(#[from] StorageError),
}

fn io(step: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> ResourceFailure {
    let path = path.to_path_buf();
    move |source| ResourceFailure::Io { step, path, source }
}

operation_error!(
    CollectSnapshotsError(ResourceFailure),
    "collect resource snapshots"
);
operation_error!(
    KeptAtViewError(StorageError),
    "read the first-view policy and project {project} folder for item {item} of thread {thread}",
    project: ProjectId,
    thread: ThreadId,
    item: ItemId,
);

fn file_safe(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn snapshot_path(
    dir: &Path,
    thread: &ThreadId,
    item: &ItemId,
    written: &str,
    from_home: bool,
) -> Option<PathBuf> {
    (file_safe(thread.as_str()) && file_safe(item.as_str())).then(|| {
        let mut hasher = Sha256::new();
        hasher.update([u8::from(from_home)]);
        hasher.update(written.as_bytes());
        dir.join(thread.as_str())
            .join(item.as_str())
            .join(hex::encode(&hasher.finalize()[..16]))
    })
}

#[derive(Debug)]
pub struct PendingSnapshot<'a> {
    target: &'a Path,
    temporary: tempfile::NamedTempFile,
    bytes: u64,
}

impl<'a> PendingSnapshot<'a> {
    pub fn copy(target: &'a Path, mut source: impl Read) -> Result<Self> {
        let folder = target
            .parent()
            .expect("invariant: a snapshot target sits in its item folder");
        fs::create_dir_all(folder).map_err(io("create", folder))?;
        let mut temporary = tempfile::NamedTempFile::new_in(folder)
            .map_err(io("create a snapshot file in", folder))?;
        let bytes = std::io::copy(&mut source, temporary.as_file_mut())
            .map_err(io("copy resource into", target))?;
        Ok(Self {
            target,
            temporary,
            bytes,
        })
    }

    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn commit(self) -> Result<bool> {
        match self.temporary.persist_noclobber(self.target) {
            Ok(_) => Ok(true),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(io("publish resource snapshot", self.target)(error.error)),
        }
    }
}

pub fn keep(target: &Path, bytes: &[u8]) -> Result<bool> {
    PendingSnapshot::copy(target, bytes)?.commit()
}

fn gc(dir: &Path, load_threads: impl FnOnce() -> Result<HashSet<String>>) -> Result<usize> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(io("list", dir)(error)),
    };
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io("list", dir))?;
        if entry
            .file_type()
            .map_err(io("read the type of", &entry.path()))?
            .is_dir()
        {
            candidates.push(entry.path());
        }
    }
    let threads = load_threads()?;
    let mut removed = 0;
    for path in candidates {
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| threads.contains(name))
        {
            fs::remove_dir_all(&path).map_err(io("remove", &path))?;
            removed += 1;
        }
    }
    Ok(removed)
}

impl Store {
    #[must_use]
    pub fn resource_snapshot_target(
        &self,
        thread: &ThreadId,
        item: &ItemId,
        written: &str,
        from_home: bool,
    ) -> Option<PathBuf> {
        snapshot_path(&self.inner.resource_dir, thread, item, written, from_home)
    }

    pub async fn resource_view(
        &self,
        thread: &Thread,
        item: &ItemId,
    ) -> Result<(bool, Option<PathBuf>), KeptAtViewError> {
        let (thread_id, item_id) = (thread.id.clone(), item.clone());
        let project = (!thread.project_id.is_scratch()).then(|| thread.project_id.clone());
        self.read(move |conn| {
            let Some(project) = project else {
                let step = "resources/kept_at_view.sql";
                return conn
                    .prepare_cached(include_str!("sql/resources/kept_at_view.sql"))
                    .at(step)?
                    .query_row([item_id.as_str(), thread_id.as_str()], |row| {
                        Ok((row.get(0)?, None))
                    })
                    .at(step);
            };
            let step = "resources/view_project.sql";
            let (keep, body) = conn
                .prepare_cached(concat!(
                    include_str!("sql/resources/kept_at_view.sql"),
                    include_str!("sql/resources/view_project.sql")
                ))
                .at(step)?
                .query_row(
                    [item_id.as_str(), thread_id.as_str(), project.as_str()],
                    |row| Ok((row.get(0)?, row.get::<_, Option<JsonBody<Project>>>(1)?)),
                )
                .at(step)?;
            let folder = body
                .map(JsonBody::decode)
                .transpose()?
                .map(|project| PathBuf::from(project.path));
            Ok((keep, folder))
        })
        .await
        .map_err(|cause| KeptAtViewError {
            project: thread.project_id.clone(),
            thread: thread.id.clone(),
            item: item.clone(),
            cause: Box::new(cause),
        })
    }

    pub async fn gc_resource_snapshots(&self) -> Result<usize, CollectSnapshotsError> {
        let dir = self.inner.resource_dir.clone();
        self.scan(move |conn| {
            gc(&dir, || {
                Ok(conn
                    .prepare_cached(include_str!("sql/state/thread_ids.sql"))
                    .at("state/thread_ids.sql")?
                    .query_map([], |row| row.get::<_, String>(0))
                    .at("state/thread_ids.sql")?
                    .collect::<rusqlite::Result<HashSet<_>>>()
                    .at("state/thread_ids.sql")?)
            })
        })
        .await
        .map_err(|cause| CollectSnapshotsError {
            cause: Box::new(cause),
        })
    }
}

#[cfg(test)]
#[path = "../tests/resources/collection.rs"]
mod collection;
