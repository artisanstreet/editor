use crate::{Folder, FolderId};
use std::collections::HashSet;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("folder id {0:?} appeared twice in a directory or references its root")]
    Duplicate(FolderId),
    #[error("folder {0:?} has no name")]
    Empty(FolderId),
}

fn reserved(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .expect("invariant: split has a first field")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].into_iter().any(|prefix| {
        matches!(
            stem.strip_prefix(prefix),
            Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        )
    })
}

pub(crate) fn windows_name(name: &str) -> String {
    let mut result = name.replace(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c), "_");
    result.truncate(result.trim_end_matches([' ', '.']).len());
    if result.is_empty() || reserved(&result) {
        result.insert(0, '_');
    }
    result
}

fn disambiguate(name: &str, suffix: &str) -> String {
    let mut left = 255 - suffix.len();
    let stem: String = name
        .chars()
        .take_while(|c| {
            if let Some(remaining) = left.checked_sub(c.len_utf16()) {
                left = remaining;
                true
            } else {
                false
            }
        })
        .collect();
    stem + suffix
}

pub fn windows(folders: Vec<Folder>) -> Result<Vec<Folder>, ProjectError> {
    let mut names = HashSet::new();
    let mut ids = HashSet::from([FolderId::ROOT]);
    folders
        .into_iter()
        .map(|mut folder| {
            if !ids.insert(folder.id) {
                return Err(ProjectError::Duplicate(folder.id));
            }
            if folder.name.is_empty() {
                return Err(ProjectError::Empty(folder.id));
            }
            let name = windows_name(&folder.name);
            if name.encode_utf16().count() <= 255 && names.insert(name.to_uppercase()) {
                folder.name = name;
            } else {
                let mut suffix = format!(" [{}]", folder.id.0);
                let mut candidate = disambiguate(&name, &suffix);
                let mut counter = 1u32;
                while !names.insert(candidate.to_uppercase()) {
                    suffix = format!(" [{}-{counter}]", folder.id.0);
                    counter += 1;
                    candidate = disambiguate(&name, &suffix);
                }
                folder.name = candidate;
            }
            Ok(folder)
        })
        .collect()
}
