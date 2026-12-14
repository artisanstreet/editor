use crate::{
    Folder, FolderId,
    transport::{Client, ExchangeError},
};
use objc2_foundation::NSString;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Debug, thiserror::Error)]
pub enum LookupError {
    #[error("no such child under {0:?}")]
    Missing(FolderId),
    #[error("invalid name or duplicate identity in {0:?}")]
    Invalid(FolderId),
    #[error(transparent)]
    Exchange(#[from] ExchangeError),
}

pub(super) struct Catalog {
    client: Client,
    root: Folder,
    listings: HashMap<FolderId, Arc<[Folder]>>,
    ids: HashSet<FolderId>,
}

fn normalize(name: &str) -> String {
    if name.is_ascii() {
        return name.to_owned();
    }
    NSString::from_str(name)
        .precomposedStringWithCanonicalMapping()
        .to_string()
}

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
        let name = normalize(&child.name).replace(|c: char| c.is_control() || c == ':', "_");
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
    pub(super) fn new(client: Client, name: String) -> Self {
        Self {
            client,
            root: Folder {
                id: FolderId::ROOT,
                name,
                modified: 0,
            },
            listings: HashMap::new(),
            ids: HashSet::from([FolderId::ROOT]),
        }
    }

    pub(super) fn list(&mut self, id: FolderId) -> Result<Arc<[Folder]>, LookupError> {
        if let Some(known) = self.listings.get(&id) {
            return Ok(Arc::clone(known));
        }
        let mut folders = self.client.list(id)?;
        project(&mut folders, id, &self.ids)?;
        self.ids.extend(folders.iter().map(|entry| entry.id));
        let listing: Arc<[Folder]> = folders.into();
        self.listings.insert(id, Arc::clone(&listing));
        Ok(listing)
    }

    pub(super) fn find(&mut self, components: &[String]) -> Result<Folder, LookupError> {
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

    pub(super) fn resolve(&mut self, components: &[String]) -> Result<String, LookupError> {
        let folder = self.find(components)?;
        Ok(self.client.resolve(folder.id)?)
    }
}

#[cfg(test)]
#[path = "../../tests/finder/catalog.rs"]
mod tests;
