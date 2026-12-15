use crate::{Folder, FolderId, SourceError, desktop::Source};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, thiserror::Error)]
pub enum LookupError {
    #[error("no such child under {0:?}")]
    Missing(FolderId),
    #[error("invalid name or duplicate identity in {0:?}")]
    Invalid(FolderId),
    #[error("selection {} is outside the projected folders", path.display())]
    Outside {
        path: PathBuf,
        #[source]
        source: std::path::StripPrefixError,
    },
    #[error("invalid component in the selected folder {}", .0.display())]
    Component(PathBuf),
    #[error("list folder {folder:?}")]
    Exchange {
        folder: FolderId,
        #[source]
        source: SourceError,
    },
    #[cfg(windows)]
    #[error("project Windows folder names under {folder:?}")]
    Names {
        folder: FolderId,
        #[source]
        source: crate::names::ProjectError,
    },
}

pub(crate) struct Catalog {
    source: Source,
    root: Folder,
    listings: HashMap<FolderId, Arc<[Folder]>>,
    ids: HashSet<FolderId>,
}

#[cfg(target_os = "macos")]
fn normalize(name: &str) -> String {
    objc2_foundation::NSString::from_str(name)
        .precomposedStringWithCanonicalMapping()
        .to_string()
}

#[cfg(not(target_os = "macos"))]
fn normalize(name: &str) -> String {
    name.to_owned()
}

#[cfg(unix)]
fn project(
    folders: &mut [Folder],
    parent: FolderId,
    known: &HashSet<FolderId>,
) -> Result<(), LookupError> {
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    for child in folders {
        if known.contains(&child.id)
            || !ids.insert(child.id)
            || matches!(child.name.as_str(), "" | "." | "..")
            || child.name.contains(['/', '\0'])
        {
            return Err(LookupError::Invalid(parent));
        }
        let name = normalize(&child.name).replace(
            |c: char| c.is_control() || (cfg!(target_os = "macos") && c == ':'),
            "_",
        );
        if name.len() <= 255 && names.insert(name.clone()) {
            child.name = name;
            continue;
        }
        for n in 1..=names.len() + 1 {
            let suffix = format!(" [{}-{n}]", child.id.0);
            let length = name.floor_char_boundary(255 - suffix.len());
            let mut alias = name.clone();
            alias.truncate(length);
            alias.push_str(&suffix);
            if names.insert(alias.clone()) {
                child.name = alias;
                break;
            }
        }
    }
    Ok(())
}

impl Catalog {
    pub(crate) fn new(source: Source, name: String) -> Self {
        Self {
            source,
            root: Folder {
                id: FolderId::ROOT,
                name,
                modified: 0,
            },
            listings: HashMap::new(),
            ids: HashSet::from([FolderId::ROOT]),
        }
    }

    pub(crate) fn list(&mut self, id: FolderId) -> Result<Arc<[Folder]>, LookupError> {
        if !self.ids.contains(&id) {
            return Err(LookupError::Missing(id));
        }
        if let Some(known) = self.listings.get(&id) {
            return Ok(Arc::clone(known));
        }
        let folders =
            (self.source)(id).map_err(|source| LookupError::Exchange { folder: id, source })?;
        self.insert(id, folders)
    }

    #[cfg(windows)]
    pub(super) fn loaded(&self, id: FolderId) -> bool {
        self.listings.contains_key(&id)
    }

    pub(super) fn insert(
        &mut self,
        id: FolderId,
        folders: Vec<Folder>,
    ) -> Result<Arc<[Folder]>, LookupError> {
        #[cfg(unix)]
        let folders = {
            let mut children = folders;
            project(&mut children, id, &self.ids)?;
            children
        };
        #[cfg(windows)]
        let folders = {
            if folders.iter().any(|entry| self.ids.contains(&entry.id)) {
                return Err(LookupError::Invalid(id));
            }
            crate::names::windows(folders)
                .map_err(|source| LookupError::Names { folder: id, source })?
        };
        self.ids.extend(folders.iter().map(|entry| entry.id));
        let listing: Arc<[Folder]> = folders.into();
        self.listings.insert(id, Arc::clone(&listing));
        Ok(listing)
    }

    pub(crate) fn find(&mut self, components: &[String]) -> Result<Folder, LookupError> {
        let mut current = self.root.clone();
        for name in components {
            let canonical = normalize(name);
            let children = self.list(current.id)?;
            current = children
                .iter()
                .find(|folder| folder.name == canonical)
                .ok_or(LookupError::Missing(current.id))?
                .clone();
        }
        Ok(current)
    }

    pub(crate) fn select(&mut self, root: &Path, path: &Path) -> Result<FolderId, LookupError> {
        let invalid = || LookupError::Component(path.to_owned());
        let relative = path
            .strip_prefix(root)
            .map_err(|source| LookupError::Outside {
                path: path.to_owned(),
                source,
            })?;
        let components = relative
            .components()
            .map(|part| match part {
                Component::Normal(name) => name.to_str().map(str::to_owned).ok_or_else(invalid),
                Component::Prefix(_)
                | Component::RootDir
                | Component::CurDir
                | Component::ParentDir => Err(invalid()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.find(&components)?.id)
    }

    pub(crate) fn initial(&mut self, root: &Path, home: &[Folder]) -> Result<PathBuf, LookupError> {
        let mut path = root.to_owned();
        let mut id = FolderId::ROOT;
        for next in home {
            let folders = self.list(id)?;
            let child = folders
                .iter()
                .find(|folder| folder.id == next.id)
                .ok_or(LookupError::Missing(id))?;
            path.push(&child.name);
            id = child.id;
        }
        self.list(id)?;
        Ok(path)
    }
}

#[cfg(test)]
#[path = "../tests/catalog.rs"]
mod tests;
