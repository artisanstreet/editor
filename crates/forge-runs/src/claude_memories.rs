use crate::Hub;
use artisan_api::{EngineId, Project};
use forge_store::memories::{InvalidMemory, MemoryKind, MemoryScope, NewMemory, RememberError};
use forge_store::{ReadProjectsError, ReadSettingError, SetSettingError};
use serde::Deserialize;
use std::path::{Path, PathBuf};

const IMPORTED_KEY: &str = "claude_memories_imported";
const INDEX_FILE: &str = "MEMORY.md";

#[derive(Debug, thiserror::Error)]
pub(crate) enum ParseMemoryError {
    #[error("the file has no front matter")]
    NoFrontMatter,
    #[error("the front matter isn't valid YAML")]
    Yaml(#[source] serde_yaml_ng::Error),
    #[error("the front matter names no memory type")]
    NoKind,
    #[error("{kind:?} is not a memory type")]
    UnknownKind { kind: String },
    #[error(transparent)]
    Invalid(#[from] InvalidMemory),
}

#[derive(Debug, thiserror::Error)]
pub enum ImportClaudeMemoriesError {
    #[error("read whether Claude's memories were imported")]
    Marker(#[source] ReadSettingError),
    #[error("read the projects")]
    Projects(#[source] ReadProjectsError),
    #[error("read Claude's memory files under {}", path.display())]
    Files {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("run the task that reads Claude's memory files")]
    Task(#[source] tokio::task::JoinError),
    #[error("save the memory from {}", path.display())]
    Save {
        path: PathBuf,
        #[source]
        source: RememberError,
    },
    #[error("record that Claude's memories were imported")]
    Mark(#[source] SetSettingError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Imported {
    AlreadyDone,
    Done {
        saved: usize,
        known: usize,
        unreadable: usize,
    },
}

#[derive(Debug)]
struct MemoryFile {
    folder: String,
    stem: String,
    text: String,
    path: PathBuf,
}

#[derive(Deserialize)]
struct FrontMatter {
    name: Option<String>,
    description: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    metadata: Option<Metadata>,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(rename = "type")]
    kind: Option<String>,
}

fn split_front_matter(text: &str) -> Option<(&str, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let (yaml, after) = rest.split_once("\n---")?;
    let body = after.split_once('\n').map_or("", |(_, body)| body);
    Some((yaml, body))
}

fn parse(scope: MemoryScope, stem: &str, text: &str) -> Result<NewMemory, ParseMemoryError> {
    let (yaml, body) = split_front_matter(text).ok_or(ParseMemoryError::NoFrontMatter)?;
    let front: FrontMatter = serde_yaml_ng::from_str(yaml).map_err(ParseMemoryError::Yaml)?;
    let kind = front
        .metadata
        .and_then(|metadata| metadata.kind)
        .or(front.kind)
        .ok_or(ParseMemoryError::NoKind)?;
    let kind = MemoryKind::parse(kind.trim())
        .ok_or_else(|| ParseMemoryError::UnknownKind { kind: kind.clone() })?;
    let name = front.name.unwrap_or_else(|| stem.to_owned());
    let description = front.description.unwrap_or_default();
    Ok(NewMemory::new(scope, &name, kind, &description, body)?)
}

fn claude_folder(path: &str) -> String {
    path.chars()
        .map(|char| {
            if char.is_ascii_alphanumeric() {
                char
            } else {
                '-'
            }
        })
        .collect()
}

fn scope_for(folder: &str, projects: &[Project]) -> MemoryScope {
    projects
        .iter()
        .filter(|project| !project.removed && !project.id.is_scratch())
        .find(|project| claude_folder(&project.path) == folder)
        .map_or(MemoryScope::Global, |project| {
            MemoryScope::Project(project.id.clone())
        })
}

fn memory_files(root: &Path) -> std::io::Result<Vec<MemoryFile>> {
    let folders = match std::fs::read_dir(root) {
        Ok(folders) => folders,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for folder in folders {
        let folder = folder?;
        let memory = folder.path().join("memory");
        let entries = match std::fs::read_dir(&memory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let path = entry?.path();
            let is_memory = path.extension().is_some_and(|extension| extension == "md")
                && path.file_name().is_some_and(|name| name != INDEX_FILE)
                && path.is_file();
            if !is_memory {
                continue;
            }
            files.push(MemoryFile {
                folder: folder.file_name().to_string_lossy().into_owned(),
                stem: path
                    .file_stem()
                    .expect("invariant: a .md file has a stem")
                    .to_string_lossy()
                    .into_owned(),
                text: std::fs::read_to_string(&path)?,
                path,
            });
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

impl Hub {
    pub async fn import_claude_memories(&self) -> Result<Imported, ImportClaudeMemoriesError> {
        let store = self.store();
        let done = store
            .setting(IMPORTED_KEY)
            .await
            .map_err(ImportClaudeMemoriesError::Marker)?;
        if done.as_ref().and_then(serde_json::Value::as_bool) == Some(true) {
            return Ok(Imported::AlreadyDone);
        }
        let root = self
            .engines()
            .home(EngineId::Claude)
            .join(".claude")
            .join("projects");
        let reading = root.clone();
        let files = tokio::task::spawn_blocking(move || memory_files(&reading))
            .await
            .map_err(ImportClaudeMemoriesError::Task)?
            .map_err(|source| ImportClaudeMemoriesError::Files { path: root, source })?;
        let projects = if files.is_empty() {
            Vec::new()
        } else {
            store
                .projects()
                .await
                .map_err(ImportClaudeMemoriesError::Projects)?
        };
        let (mut saved, mut known, mut unreadable) = (0, 0, 0);
        for file in files {
            match parse(scope_for(&file.folder, &projects), &file.stem, &file.text) {
                Ok(memory) => {
                    let new = store
                        .remember_unless_known(memory)
                        .await
                        .map_err(|source| ImportClaudeMemoriesError::Save {
                            path: file.path.clone(),
                            source,
                        })?;
                    if new {
                        saved += 1;
                    } else {
                        known += 1;
                    }
                }
                Err(error) => {
                    tracing::warn!(path = %file.path.display(), error = %diagnostics::chain(&error), "left out a Claude memory file Artisan can't read");
                    unreadable += 1;
                }
            }
        }
        store
            .set_setting(IMPORTED_KEY.to_owned(), serde_json::Value::Bool(true))
            .await
            .map_err(ImportClaudeMemoriesError::Mark)?;
        Ok(Imported::Done {
            saved,
            known,
            unreadable,
        })
    }
}

#[cfg(test)]
#[path = "../tests/claude_memories/unit.rs"]
mod tests;
