use super::attachment::PendingUpload;
use super::draft_body::DraftBody;
use super::draft_session::{DraftHome, KeptDraft, Shelving};
use super::image_marks::Position;
use super::shelf::{KeepImageError, Shelf};
use artisan_api::{ProjectId, ThreadId, Timestamp, WriteDraft};
use editor_core::{
    ForgeClient, HostData, HostId, HostInstance, client::CallError, runtime::runtime,
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

pub(crate) struct Arrival {
    pub(crate) kept: KeptDraft,
    pub(crate) client: ForgeClient,
    pub(crate) scope: String,
    pub(crate) revision: u64,
}

#[derive(Debug, thiserror::Error)]
enum ImportDraftError {
    #[error("load the draft")]
    Load(#[source] CallError),
    #[error("read the draft")]
    Decode(#[source] serde_json::Error),
    #[error("load an image of the draft")]
    Image(#[source] CallError),
    #[error("keep an image of the draft on this device")]
    Keep(#[source] KeepImageError),
    #[error("the task keeping an image of the draft stopped")]
    Task(#[source] editor_core::runtime::JoinError),
}

pub(crate) struct Imports {
    asked: HashSet<(HostInstance, String)>,
    arrived: Arc<Mutex<Vec<Arrival>>>,
    wake: aqua::mailbox::Sender<()>,
}

fn home_of(host: &HostId, scope: &str) -> Option<(DraftHome, Option<ProjectId>)> {
    let (kind, id) = scope.split_once(':')?;
    match (kind, id) {
        ("thread", thread) => Some((
            DraftHome::Thread {
                host: host.clone(),
                thread: ThreadId::from(thread.to_owned()),
            },
            None,
        )),
        ("new", "") => Some((DraftHome::NewThread, None)),
        ("new", project) => Some((
            DraftHome::NewThread,
            Some(ProjectId::from(project.to_owned())),
        )),
        _ => None,
    }
}

fn scopes(host: &HostData, home: &DraftHome) -> Vec<String> {
    match home {
        DraftHome::Thread { thread, .. } => vec![format!("thread:{thread}")],
        DraftHome::NewThread => std::iter::once("new:".to_owned())
            .chain(host.projects.keys().map(|project| format!("new:{project}")))
            .collect(),
    }
}

impl Imports {
    pub(crate) fn new(wake: aqua::mailbox::Sender<()>) -> Self {
        Self {
            asked: HashSet::new(),
            arrived: Arc::default(),
            wake,
        }
    }

    pub(crate) fn arrived(&self) -> Vec<Arrival> {
        std::mem::take(&mut *self.arrived.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(crate) fn begin(&mut self, host: &HostData, home: &DraftHome, keep: &Shelf) {
        if !host.is_live() {
            return;
        }
        for scope in scopes(host, home) {
            if !self.asked.insert((host.instance(), scope.clone())) {
                continue;
            }
            let (client, keep) = (host.client.clone(), keep.clone());
            let (arrived, wake) = (Arc::clone(&self.arrived), self.wake.clone());
            let host = host.id.clone();
            runtime().spawn(async move {
                match fetch(&host, client, scope.clone(), keep).await {
                    Ok(None) => {}
                    Ok(Some(arrival)) => {
                        arrived
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(arrival);
                        match wake.send(()) {
                            Ok(())
                            | Err(
                                aqua::mailbox::SendError::Full(())
                                | aqua::mailbox::SendError::Closed(()),
                            ) => {}
                        }
                    }
                    Err(error) => tracing::warn!(
                        %host,
                        %scope,
                        error = %diagnostics::chain(&error),
                        "couldn't move a draft an older Editor saved in Forge to this device; it stays there"
                    ),
                }
            });
        }
    }
}

async fn fetch(
    host: &HostId,
    client: ForgeClient,
    scope: String,
    shelf: Shelf,
) -> Result<Option<Arrival>, ImportDraftError> {
    let snapshot = client.draft(&scope).await.map_err(ImportDraftError::Load)?;
    let body: Option<DraftBody> =
        serde_json::from_value(snapshot.body).map_err(ImportDraftError::Decode)?;
    let Some(mut body) = body.filter(DraftBody::has_content) else {
        return Ok(None);
    };
    let Some((home, project)) = home_of(host, &scope) else {
        unreachable!("invariant: draft scope {scope} was built from a home");
    };
    let images: Vec<_> = body.image_hashes().cloned().collect();
    for image in images {
        let webp = client
            .blob(&image, artisan_api::ImageSize::Original)
            .await
            .map_err(ImportDraftError::Image)?;
        let shelf = shelf.clone();
        editor_core::runtime::spawn_blocking(move || shelf.keep_image(&webp))
            .await
            .map_err(ImportDraftError::Task)?
            .map_err(ImportDraftError::Keep)?;
    }
    body.belongs_to(host);
    body.project = body.project.or(project);
    Ok(Some(Arrival {
        kept: KeptDraft {
            home,
            shelving: Shelving::InComposer,
            edited_at: artisan_api::now(),
            body,
            post: None,
            lost: Vec::new(),
        },
        client,
        scope,
        revision: snapshot.revision,
    }))
}

pub(crate) async fn clear_remote(client: &ForgeClient, scope: &str, expected_revision: u64) {
    let cleared = client
        .set_draft(
            scope,
            &WriteDraft {
                expected_revision,
                body: serde_json::Value::Null,
            },
        )
        .await;
    match cleared {
        Ok(result) if result.saved => {}
        Ok(_) => tracing::info!(
            %scope,
            "a draft changed in Forge while it moved to this device; the newer one stays there"
        ),
        Err(error) => tracing::warn!(
            %scope,
            error = %diagnostics::chain(&error),
            "moved a draft to this device but couldn't clear it from Forge"
        ),
    }
}

#[derive(Deserialize)]
struct SpooledPost {
    submission: super::draft_session::Submission,
    sent: DraftBody,
    #[serde(default)]
    released: bool,
}

#[derive(Deserialize)]
struct SpooledBody {
    body: DraftBody,
    #[serde(default)]
    post: Option<SpooledPost>,
    #[serde(default)]
    positions: Vec<Vec<Position>>,
    #[serde(default)]
    lost: Vec<super::draft_session::KeptLostImage>,
    #[serde(default)]
    set_aside: Vec<super::draft_session::Submission>,
}

pub(crate) struct Spooled {
    pub(crate) kept: KeptDraft,
    pub(crate) images: Vec<PendingUpload>,
    pub(crate) origin: PathBuf,
}

impl SpooledBody {
    fn into_drafts(
        self,
        host: &HostId,
        scope: &str,
        edited_at: Timestamp,
        images: Vec<Vec<u8>>,
        origin: &Path,
    ) -> Vec<Spooled> {
        let Some((home, project)) = home_of(host, scope) else {
            tracing::warn!(%host, %scope, "a draft kept by an older Editor belongs nowhere this Editor knows");
            return Vec::new();
        };
        let mut body = self.body;
        body.belongs_to(host);
        body.project = body.project.or(project);
        let mut positions = self.positions.into_iter();
        let images = images
            .into_iter()
            .map(|bytes| {
                let mut upload = PendingUpload::kept(bytes);
                upload.positions = positions.next().unwrap_or_default();
                upload
            })
            .collect();
        let first = Spooled {
            kept: KeptDraft {
                home: home.clone(),
                shelving: Shelving::InComposer,
                edited_at,
                body,
                post: self.post.map(|post| super::draft_session::UnsentPost {
                    host: host.clone(),
                    submission: post.submission,
                    sent: post.sent,
                    released: post.released,
                }),
                lost: self.lost,
            },
            images,
            origin: origin.to_owned(),
        };
        std::iter::once(first)
            .chain(self.set_aside.into_iter().map(|unsent| Spooled {
                kept: KeptDraft {
                    home: home.clone(),
                    shelving: Shelving::Stashed,
                    edited_at,
                    body: DraftBody {
                        text: unsent.message.text,
                        images: unsent.message.images,
                        config: unsent.message.config,
                        ..DraftBody::default()
                    },
                    post: None,
                    lost: Vec::new(),
                },
                images: Vec::new(),
                origin: origin.to_owned(),
            }))
            .collect()
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod spool {
    use super::{Spooled, SpooledBody};
    use editor_core::HostId;
    use serde::Deserialize;
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
    };

    #[derive(Deserialize)]
    struct Record {
        host: HostId,
        scope: String,
        #[serde(flatten)]
        draft: SpooledBody,
        #[serde(default)]
        images: Vec<String>,
    }

    #[derive(Debug, thiserror::Error)]
    enum ReadSpoolError {
        #[error("read {path}")]
        Read {
            path: PathBuf,
            #[source]
            source: std::io::Error,
        },
        #[error("decode {path}")]
        Decode {
            path: PathBuf,
            #[source]
            source: serde_json::Error,
        },
    }

    fn folders(parent: &Path) -> Result<Vec<PathBuf>, ReadSpoolError> {
        let failed = |source| ReadSpoolError::Read {
            path: parent.to_owned(),
            source,
        };
        match std::fs::read_dir(parent) {
            Ok(entries) => entries
                .map(|entry| entry.map(|entry| entry.path()).map_err(failed))
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(source) => Err(failed(source)),
        }
    }

    fn newest_units(folder: &Path) -> Result<Vec<PathBuf>, ReadSpoolError> {
        let mut newest: BTreeMap<String, (u64, PathBuf)> = BTreeMap::new();
        for unit in folders(folder)? {
            let Some((slot, generation)) = unit
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.split_once('.'))
                .and_then(|(slot, generation)| {
                    Some((slot.to_owned(), generation.parse::<u64>().ok()?))
                })
            else {
                continue;
            };
            if newest
                .get(&slot)
                .is_none_or(|(known, _)| *known < generation)
            {
                newest.insert(slot, (generation, unit));
            }
        }
        Ok(newest.into_values().map(|(_, unit)| unit).rev().collect())
    }

    fn read_unit(unit: &Path) -> Result<Vec<Spooled>, ReadSpoolError> {
        let path = unit.join("record.json");
        let read = |path: PathBuf| {
            std::fs::read(&path).map_err(|source| ReadSpoolError::Read { path, source })
        };
        let record: Record = serde_json::from_slice(&read(path.clone())?)
            .map_err(|source| ReadSpoolError::Decode { path, source })?;
        let images = record
            .images
            .iter()
            .map(|digest| read(unit.join(format!("{digest}.image"))))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(record.draft.into_drafts(
            &record.host,
            &record.scope,
            artisan_api::now(),
            images,
            unit,
        ))
    }

    fn logged<T>(read: Result<Vec<T>, ReadSpoolError>) -> Vec<T> {
        read.unwrap_or_else(|error| {
            tracing::error!(
                error = %diagnostics::chain(&error),
                "couldn't read a draft an older Editor kept on this device; it stays there"
            );
            Vec::new()
        })
    }

    pub(super) fn spooled(editor_dir: &Path) -> Vec<Spooled> {
        logged(folders(&editor_dir.join("drafts")))
            .into_iter()
            .filter(|path| path.is_dir())
            .flat_map(|folder| logged(newest_units(&folder)))
            .flat_map(|unit| logged(read_unit(&unit)))
            .collect()
    }

    pub(super) fn discard(origin: &Path) {
        if let Err(error) = std::fs::remove_dir_all(origin)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                folder = %origin.display(),
                %error,
                "moved a draft an older Editor kept on this device but couldn't remove the old copy"
            );
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod spool {
    use super::{Spooled, SpooledBody};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use editor_core::{HostId, config_file};
    use serde::Deserialize;
    use std::{collections::BTreeMap, path::Path};

    #[derive(Default, Deserialize)]
    struct Record {
        primary: Option<Stored>,
        #[serde(default)]
        beside: BTreeMap<u64, Stored>,
    }

    #[derive(Deserialize)]
    struct Stored {
        draft: SpooledBody,
        images: Vec<String>,
    }

    fn readable(text: &str) -> Option<String> {
        let mut bytes = Vec::new();
        let mut rest = text.as_bytes();
        while let [first, tail @ ..] = rest {
            if *first == b'_' {
                let digits = std::str::from_utf8(tail.get(..2)?).ok()?;
                bytes.push(u8::from_str_radix(digits, 16).ok()?);
                rest = &tail[2..];
            } else {
                bytes.push(*first);
                rest = tail;
            }
        }
        String::from_utf8(bytes).ok()
    }

    pub(super) fn spooled(editor_dir: &Path) -> Vec<Spooled> {
        let paths = match config_file::stored_under(&editor_dir.join("drafts")) {
            Ok(paths) => paths,
            Err(error) => {
                tracing::error!(
                    error = %diagnostics::chain(&error),
                    "couldn't list the drafts an older Editor kept in this browser"
                );
                return Vec::new();
            }
        };
        let mut spooled = Vec::new();
        for path in paths {
            let Some((host, scope)) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.split_once('-'))
                .and_then(|(host, scope)| Some((HostId(readable(host)?), readable(scope)?)))
            else {
                continue;
            };
            match config_file::read::<Record>(&path) {
                Ok(record) => {
                    for stored in record
                        .primary
                        .into_iter()
                        .chain(record.beside.into_values())
                    {
                        let images = stored
                            .images
                            .iter()
                            .filter_map(|encoded| match STANDARD.decode(encoded) {
                                Ok(bytes) => Some(bytes),
                                Err(error) => {
                                    tracing::error!(%error, "an image an older Editor kept in this browser is unreadable");
                                    None
                                }
                            })
                            .collect();
                        spooled.extend(stored.draft.into_drafts(
                            &host,
                            &scope,
                            artisan_api::now(),
                            images,
                            &path,
                        ));
                    }
                }
                Err(error) => tracing::error!(
                    error = %diagnostics::chain(&error),
                    "couldn't read a draft an older Editor kept in this browser"
                ),
            }
        }
        spooled
    }

    pub(super) fn discard(origin: &Path) {
        if let Err(error) = config_file::discard(origin) {
            tracing::warn!(
                error = %diagnostics::chain(&error),
                "moved a draft an older Editor kept in this browser but couldn't remove the old copy"
            );
        }
    }
}

pub(crate) fn spooled(editor_dir: &Path) -> Vec<Spooled> {
    spool::spooled(editor_dir)
}

pub(crate) fn discard_spool(origins: &[PathBuf]) {
    for origin in origins {
        spool::discard(origin);
    }
}
