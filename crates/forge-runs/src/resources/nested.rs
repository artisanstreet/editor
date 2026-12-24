use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};

const MAX_FOLDERS: usize = 20_000;
const SKIPPED_FOLDERS: [&str; 5] = [".git", ".worktrees", "worktrees", "node_modules", "target"];

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Nested {
    Only(PathBuf),
    Nowhere,
    Several,
    TooManyFolders,
}

fn plain_names(written: &Path) -> Option<PathBuf> {
    let mut names = PathBuf::new();
    for component in written.components() {
        match component {
            Component::Normal(name) => names.push(name),
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => return None,
        }
    }
    (!names.as_os_str().is_empty()).then_some(names)
}

fn subfolders(folder: &Path) -> Vec<PathBuf> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::debug!(folder = %folder.display(), %error, "a folder was not searched for a reply's file");
            return Vec::new();
        }
    };
    let mut found = Vec::new();
    for entry in entries {
        match entry.and_then(|entry| Ok((entry.file_type()?, entry))) {
            Ok((kind, entry)) => {
                let name = entry.file_name();
                if kind.is_dir() && !SKIPPED_FOLDERS.iter().any(|skipped| name == *skipped) {
                    found.push(entry.path());
                }
            }
            Err(error) => {
                tracing::debug!(folder = %folder.display(), %error, "a folder entry was not searched for a reply's file");
            }
        }
    }
    found
}

pub(crate) fn find(root: &Path, written: &Path) -> Nested {
    let Some(names) = plain_names(written) else {
        return Nested::Nowhere;
    };
    let mut waiting = VecDeque::from(subfolders(root));
    let mut only = None;
    let mut searched = 0;
    while let Some(folder) = waiting.pop_front() {
        if searched == MAX_FOLDERS {
            return Nested::TooManyFolders;
        }
        searched += 1;
        let candidate = folder.join(&names);
        if candidate.is_file() && only.replace(candidate).is_some() {
            return Nested::Several;
        }
        waiting.extend(subfolders(&folder));
    }
    only.map_or(Nested::Nowhere, Nested::Only)
}
