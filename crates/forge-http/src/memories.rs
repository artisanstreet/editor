use crate::routes::{App, Result};
use artisan_api::{
    ExtensionFailure, Failure, Memory, MemoryKind, MemorySummary, ProjectId, ReviseMemory,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use forge_store::memories::{
    self as store, InvalidMemory, MemoryName, MemoryRevision, MemoryScope,
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum MemoryRouteError {
    #[error("there is no memory {name}")]
    Unknown { name: String },
    #[error("memory {name} can't be saved")]
    Invalid {
        name: String,
        #[source]
        source: InvalidMemory,
    },
}

impl MemoryRouteError {
    pub(crate) fn wire(&self) -> Failure {
        Failure::Extension(match self {
            Self::Unknown { name } => ExtensionFailure::UnknownMemory { name: name.clone() },
            Self::Invalid { name, source } => ExtensionFailure::InvalidMemory {
                name: name.clone(),
                detail: source.to_string(),
            },
        })
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/memories", get(list))
        .route(
            "/memories/global/{name}",
            get(read_global).put(revise_global).delete(forget_global),
        )
        .route(
            "/memories/projects/{project}/{name}",
            get(read_project).put(revise_project).delete(forget_project),
        )
}

const fn kind(kind: store::MemoryKind) -> MemoryKind {
    match kind {
        store::MemoryKind::User => MemoryKind::User,
        store::MemoryKind::Feedback => MemoryKind::Feedback,
        store::MemoryKind::Project => MemoryKind::Project,
        store::MemoryKind::Reference => MemoryKind::Reference,
    }
}

fn scope(scope: MemoryScope) -> artisan_api::MemoryScope {
    match scope {
        MemoryScope::Global => artisan_api::MemoryScope::Global,
        MemoryScope::Project(project) => artisan_api::MemoryScope::Project { project },
    }
}

fn summary(entry: store::MemoryEntry, updated_at: artisan_api::Timestamp) -> MemorySummary {
    MemorySummary {
        scope: scope(entry.scope),
        name: entry.name.as_str().to_owned(),
        kind: kind(entry.kind),
        description: entry.description,
        updated_at,
    }
}

fn wire(memory: store::Memory) -> Memory {
    Memory {
        summary: summary(memory.entry, memory.updated_at),
        body: memory.body,
    }
}

fn name(text: &str) -> std::result::Result<MemoryName, MemoryRouteError> {
    MemoryName::parse(text).map_err(|_unparsable| MemoryRouteError::Unknown {
        name: text.to_owned(),
    })
}

async fn list(State(app): State<App>) -> Result<Json<Vec<MemorySummary>>> {
    let summaries = app.hub.store().memory_summaries().await?;
    Ok(Json(
        summaries
            .into_iter()
            .map(|memory| summary(memory.entry, memory.updated_at))
            .collect(),
    ))
}

async fn read(app: &App, reach: MemoryScope, asked: &str) -> Result<Json<Memory>> {
    let name = name(asked)?;
    match app.hub.store().memory(&reach, &name).await? {
        Some(memory) => Ok(Json(wire(memory))),
        None => Err(MemoryRouteError::Unknown {
            name: asked.to_owned(),
        }
        .into()),
    }
}

async fn revise(
    app: &App,
    reach: MemoryScope,
    asked: &str,
    revision: ReviseMemory,
) -> Result<Json<Memory>> {
    let name = name(asked)?;
    let revision =
        MemoryRevision::new(&revision.description, &revision.body).map_err(|source| {
            MemoryRouteError::Invalid {
                name: asked.to_owned(),
                source,
            }
        })?;
    match app
        .hub
        .store()
        .revise_memory(&reach, &name, revision)
        .await?
    {
        Some(memory) => Ok(Json(wire(memory))),
        None => Err(MemoryRouteError::Unknown {
            name: asked.to_owned(),
        }
        .into()),
    }
}

async fn forget(app: &App, reach: MemoryScope, asked: &str) -> Result<StatusCode> {
    let name = name(asked)?;
    if app.hub.store().forget(&reach, &name).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(MemoryRouteError::Unknown {
            name: asked.to_owned(),
        }
        .into())
    }
}

async fn read_global(State(app): State<App>, Path(name): Path<String>) -> Result<Json<Memory>> {
    read(&app, MemoryScope::Global, &name).await
}

async fn revise_global(
    State(app): State<App>,
    Path(name): Path<String>,
    Json(revision): Json<ReviseMemory>,
) -> Result<Json<Memory>> {
    revise(&app, MemoryScope::Global, &name, revision).await
}

async fn forget_global(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    forget(&app, MemoryScope::Global, &name).await
}

async fn read_project(
    State(app): State<App>,
    Path((project, name)): Path<(ProjectId, String)>,
) -> Result<Json<Memory>> {
    read(&app, MemoryScope::Project(project), &name).await
}

async fn revise_project(
    State(app): State<App>,
    Path((project, name)): Path<(ProjectId, String)>,
    Json(revision): Json<ReviseMemory>,
) -> Result<Json<Memory>> {
    revise(&app, MemoryScope::Project(project), &name, revision).await
}

async fn forget_project(
    State(app): State<App>,
    Path((project, name)): Path<(ProjectId, String)>,
) -> Result<StatusCode> {
    forget(&app, MemoryScope::Project(project), &name).await
}

#[cfg(test)]
#[path = "../tests/memories.rs"]
mod tests;
