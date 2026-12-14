mod view;
mod vinyl;
pub(crate) use view::AudioState;

use crate::ui::media::source::{MediaSource, Parsed};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(try_from = "Spec")]
pub(crate) struct AudioBlock {
    tracks: Vec<Track>,
}
impl AudioBlock {
    pub(crate) fn linked(tracks: impl Iterator<Item = (MediaSource, String)>) -> Self {
        Self {
            tracks: tracks
                .map(|(src, name)| Track {
                    src,
                    name: Some(name),
                    transcript: None,
                })
                .collect(),
        }
    }

    pub(crate) fn resident_bytes(&self) -> usize {
        use crate::ui::rich::kit::{retained_optional, retained_vec};
        size_of::<Self>()
            + retained_vec(&self.tracks)
            + self
                .tracks
                .iter()
                .map(|track| {
                    track.src.resident_bytes()
                        + retained_optional(track.name.as_ref())
                        + retained_optional(track.transcript.as_ref())
                })
                .sum::<usize>()
    }
}

#[derive(Debug, Deserialize)]
struct Spec {
    #[serde(default)]
    src: Option<MediaSource>,
    #[serde(default, alias = "label")]
    name: Option<String>,
    #[serde(default)]
    transcript: Option<String>,
    #[serde(default)]
    tracks: Vec<Track>,
}

#[derive(Clone, Debug, Deserialize)]
struct Track {
    src: MediaSource,
    #[serde(default, alias = "label")]
    name: Option<String>,
    #[serde(default)]
    transcript: Option<String>,
}

impl Track {
    fn shown_name(&self) -> String {
        let named = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let file = || match self.src.parsed() {
            Parsed::File { path, .. } => path
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next(),
            Parsed::Url(url) => url.split(['?', '#']).next()?.rsplit('/').next(),
            Parsed::Data(_) | Parsed::Invalid => None,
        };
        named
            .or_else(file)
            .filter(|name| !name.is_empty())
            .unwrap_or("Audio")
            .to_owned()
    }
}

impl TryFrom<Spec> for AudioBlock {
    type Error = String;

    fn try_from(spec: Spec) -> Result<Self, String> {
        let mut tracks = spec.tracks;
        if let Some(src) = spec.src {
            tracks.insert(
                0,
                Track {
                    src,
                    name: spec.name,
                    transcript: spec.transcript,
                },
            );
        }
        tracks.retain(|track| !track.src.trim().is_empty());
        for track in &mut tracks {
            track.transcript = track
                .transcript
                .take()
                .map(|transcript| transcript.trim().to_owned())
                .filter(|transcript| !transcript.is_empty());
        }
        if tracks.len() > 16 {
            return Err("audio preview supports at most 16 tracks".into());
        }
        if tracks.is_empty() {
            return Err("audio needs a `src` or `tracks`".to_owned());
        }
        Ok(Self { tracks })
    }
}
