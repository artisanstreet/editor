use std::{path::Path, process::Stdio, time::Duration};
use tempfile::NamedTempFile;
use tokio::sync::OnceCell;

#[derive(Debug, thiserror::Error)]
enum ExtractAudioError {
    #[error("open the video for audio extraction")]
    Input(#[source] super::Error),
    #[error("create the temporary audio track")]
    Output(#[source] std::io::Error),
    #[error("run FFmpeg to copy the audio track")]
    Run(#[source] std::io::Error),
    #[error("copying the audio track returned {0}")]
    Copy(std::process::ExitStatus),
}

async fn extract(video: &super::Input) -> Result<NamedTempFile, ExtractAudioError> {
    let audio = NamedTempFile::new().map_err(ExtractAudioError::Output)?;
    let status = super::command(super::Tool::Ffmpeg, video)
        .map_err(ExtractAudioError::Input)?
        .args([
            "-nostdin", "-i", "fd:", "-map", "0:a:0", "-c:a", "copy", "-f", "matroska", "-fd", "1",
            "fd:",
        ])
        .stdout(Stdio::from(
            audio.reopen().map_err(ExtractAudioError::Output)?,
        ))
        .status()
        .await
        .map_err(ExtractAudioError::Run)?;
    if !status.success() {
        return Err(ExtractAudioError::Copy(status));
    }
    Ok(audio)
}

pub(in crate::ui::media::video) struct AudioTrack {
    duration: Option<Duration>,
    file: OnceCell<Option<NamedTempFile>>,
}

impl AudioTrack {
    pub(super) fn new(duration: Option<Duration>) -> Self {
        Self {
            duration,
            file: OnceCell::new(),
        }
    }

    pub(super) async fn prepare(&self, video: &super::Input) {
        self.file
            .get_or_init(|| async {
                match extract(video).await {
                    Ok(file) => Some(file),
                    Err(error) => {
                        tracing::warn!(file = ?video.file.path(), error = %diagnostics::chain(&error), "play video without sound");
                        None
                    }
                }
            })
            .await;
    }

    pub(in crate::ui::media::video) fn path_at(&self, position: Duration) -> Option<&Path> {
        if self.duration.is_some_and(|end| position >= end) {
            return None;
        }
        self.file.get()?.as_ref().map(NamedTempFile::path)
    }
}
