use super::image_marks;
use artisan_api::{BlobHash, EngineConfig, ProjectId};
use editor_core::HostId;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DraftBody {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<BlobHash>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SavedFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<EngineConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_ups: Vec<Self>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) host: Option<HostId>,
    pub(crate) path: DraftPath,
    #[serde(default)]
    pub(crate) folder: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DraftPath(String);

#[derive(Debug, thiserror::Error)]
#[error("{} is not a Unicode path, so it cannot be linked in a message", .path.display())]
pub struct NonUnicodePath {
    path: PathBuf,
}

impl DraftPath {
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn name(&self) -> &str {
        let path = self.0.as_str();
        let windows = path.starts_with(r"\\")
            || matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic());
        let trimmed = path.trim_end_matches(|separator| is_separator(separator, windows));
        trimmed
            .rsplit(|separator| is_separator(separator, windows))
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(path)
    }
}

const fn is_separator(character: char, windows: bool) -> bool {
    character == '/' || (windows && character == '\\')
}

impl From<artisan_api::UploadedFile> for DraftPath {
    fn from(file: artisan_api::UploadedFile) -> Self {
        Self(file.path)
    }
}

impl TryFrom<PathBuf> for DraftPath {
    type Error = NonUnicodePath;

    fn try_from(path: PathBuf) -> Result<Self, Self::Error> {
        match path.into_os_string().into_string() {
            Ok(path) => Ok(Self(path)),
            Err(path) => Err(NonUnicodePath { path: path.into() }),
        }
    }
}

struct Edit<'a> {
    start: usize,
    end: usize,
    replacement: &'a str,
}

fn changed_span<'a>(base: &str, edited: &'a str) -> Edit<'a> {
    let start = base
        .chars()
        .zip(edited.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let base_rest = base
        .get(start..)
        .expect("invariant: the common prefix ends on a char boundary of the base");
    let edited_rest = edited
        .get(start..)
        .expect("invariant: the common prefix ends on a char boundary of the edit");
    let suffix = base_rest
        .chars()
        .rev()
        .zip(edited_rest.chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    Edit {
        start,
        end: base.len() - suffix,
        replacement: edited
            .get(start..edited.len() - suffix)
            .expect("invariant: the changed span starts and ends on char boundaries"),
    }
}

pub(super) fn move_positions<'a>(
    base: &str,
    next: &str,
    positions: impl Iterator<Item = &'a mut Vec<image_marks::Position>>,
) {
    if base == next {
        return;
    }
    let edit = changed_span(base, next);
    for sites in positions {
        sites.retain_mut(|site| {
            if site.byte <= edit.start {
                return true;
            }
            if site.byte < edit.end {
                return false;
            }
            site.byte = site.byte - edit.end + edit.start + edit.replacement.len();
            true
        });
    }
}

impl DraftBody {
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
            && self.images.is_empty()
            && self.files.is_empty()
            && self.config.is_none()
            && self.project.is_none()
            && self.follow_ups.is_empty()
    }

    #[must_use]
    pub fn has_content(&self) -> bool {
        !self.text.trim().is_empty()
            || !self.images.is_empty()
            || !self.files.is_empty()
            || !self.follow_ups.is_empty()
    }

    pub(crate) fn image_hashes(&self) -> Box<dyn Iterator<Item = &BlobHash> + '_> {
        Box::new(
            self.images
                .iter()
                .chain(self.follow_ups.iter().flat_map(Self::image_hashes)),
        )
    }

    pub(crate) fn belongs_to(&mut self, host: &HostId) {
        for file in &mut self.files {
            file.host.get_or_insert_with(|| host.clone());
        }
        for waiting in &mut self.follow_ups {
            waiting.belongs_to(host);
        }
    }

    #[must_use]
    pub(crate) fn summarized(&self) -> &Self {
        match self.follow_ups.first() {
            Some(waiting)
                if self.text.trim().is_empty()
                    && self.images.is_empty()
                    && self.files.is_empty() =>
            {
                waiting.summarized()
            }
            Some(_) | None => self,
        }
    }

    #[must_use]
    pub fn summary(&self) -> String {
        let shown = self.summarized();
        if let Some(line) = shown
            .text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
        {
            return line.to_owned();
        }
        match (shown.images.len(), shown.files.as_slice()) {
            (_, [file, ..]) => file.path.name().to_owned(),
            (1, []) => "Image".to_owned(),
            (0, []) => "Draft".to_owned(),
            (count, []) => format!("{count} images"),
        }
    }

    pub(crate) fn add_image(&mut self, hash: BlobHash) -> usize {
        if let Some(index) = self.images.iter().position(|existing| *existing == hash) {
            return index;
        }
        self.images.push(hash);
        self.images.len() - 1
    }
}
