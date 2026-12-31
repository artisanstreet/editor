use super::image_marks;
use artisan_api::{BlobHash, EngineConfig, ProjectId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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

#[derive(Debug)]
pub(crate) enum RemoteBody {
    Readable(Box<DraftBody>),
    Unreadable(serde_json::Error),
}

pub(crate) static EMPTY_BODY: DraftBody = DraftBody {
    text: String::new(),
    images: Vec::new(),
    files: Vec::new(),
    config: None,
    project: None,
    follow_ups: Vec::new(),
};

fn reconcile<'a, T: PartialEq + ?Sized>(base: &T, local: &'a T, remote: &'a T) -> Option<&'a T> {
    if local == base {
        Some(remote)
    } else if remote == base || local == remote {
        Some(local)
    } else {
        None
    }
}

fn merge_attachments<T: Clone + Eq>(base: &[T], local: &[T], remote: &[T]) -> Option<Vec<T>> {
    if let Some(items) = reconcile(base, local, remote) {
        return Some(items.to_vec());
    }
    let additions = local.strip_prefix(base)?;
    remote.strip_prefix(base)?;
    let mut merged = remote.to_vec();
    for item in additions {
        if !merged.contains(item) {
            merged.push(item.clone());
        }
    }
    Some(merged)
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

fn merge_text(base: &str, local: &str, remote: &str) -> Option<String> {
    if let Some(text) = reconcile(base, local, remote) {
        return Some(text.to_owned());
    }
    let mut edits = [changed_span(base, local), changed_span(base, remote)];
    edits.sort_unstable_by_key(|edit| edit.start);
    let [first, second] = edits;
    let gap = base.get(first.end..second.start)?;
    if !gap.contains(char::is_whitespace) {
        return None;
    }
    Some(
        [
            base.get(..first.start)
                .expect("invariant: an edit starts on a char boundary of the base"),
            first.replacement,
            gap,
            second.replacement,
            base.get(second.end..)
                .expect("invariant: an edit ends on a char boundary of the base"),
        ]
        .concat(),
    )
}

struct NamedImages<'a>(Vec<&'a BlobHash>);

impl<'a> NamedImages<'a> {
    fn of(bodies: [&'a DraftBody; 3]) -> Self {
        let mut names = Vec::new();
        for hash in bodies.into_iter().flat_map(|body| &body.images) {
            if !names.contains(&hash) {
                names.push(hash);
            }
        }
        Self(names)
    }

    fn marks(&self, images: &[BlobHash]) -> Vec<char> {
        images
            .iter()
            .map(|image| {
                let name = self
                    .0
                    .iter()
                    .position(|hash| *hash == image)
                    .expect("invariant: a merged draft only holds images of the merged bodies");
                image_marks::mark(name as u64)
            })
            .collect()
    }

    fn draw(&self, body: &DraftBody) -> String {
        let marks: Vec<_> = self.marks(&body.images).into_iter().map(Some).collect();
        image_marks::drawn(&body.text, &marks)
    }
}

impl DraftBody {
    pub(crate) fn merge(&self, local: &Self, remote: &Self) -> Option<Self> {
        if local.project != remote.project {
            return None;
        }
        let images = merge_attachments(&self.images, &local.images, &remote.images)?;
        if images.len() > artisan_api::MAX_MESSAGE_IMAGES {
            return None;
        }
        let named = NamedImages::of([self, local, remote]);
        let text = merge_text(&named.draw(self), &named.draw(local), &named.draw(remote))?;
        Some(Self {
            text: image_marks::written(&text, &named.marks(&images)),
            images,
            files: merge_attachments(&self.files, &local.files, &remote.files)?,
            config: reconcile(&self.config, &local.config, &remote.config)?.clone(),
            project: local.project.clone(),
            follow_ups: reconcile(&self.follow_ups, &local.follow_ups, &remote.follow_ups)?.clone(),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
            && self.images.is_empty()
            && self.files.is_empty()
            && self.config.is_none()
            && self.project.is_none()
            && self.follow_ups.is_empty()
    }

    pub(crate) fn to_wire(&self) -> Value {
        if self.is_empty() {
            Value::Null
        } else {
            serde_json::to_value(self).expect("invariant: a draft body serializes to JSON")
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

impl RemoteBody {
    pub(crate) fn from_wire(body: Value) -> Self {
        match body {
            Value::Null => Self::Readable(Box::default()),
            body @ (Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_)) => match serde_json::from_value(body) {
                Ok(body) => Self::Readable(Box::new(body)),
                Err(error) => Self::Unreadable(error),
            },
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Readable(body) => body.is_empty(),
            Self::Unreadable(_) => false,
        }
    }

    pub(crate) fn matches(&self, local: &DraftBody) -> bool {
        match self {
            Self::Readable(body) => **body == *local,
            Self::Unreadable(_) => false,
        }
    }

    pub(crate) const fn unreadable(&self) -> Option<&serde_json::Error> {
        match self {
            Self::Readable(_) => None,
            Self::Unreadable(error) => Some(error),
        }
    }

    pub(crate) fn shown(&self) -> DraftBody {
        match self {
            Self::Readable(body) => (**body).clone(),
            Self::Unreadable(_) => DraftBody::default(),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/composer/draft_body.rs"]
mod tests;
