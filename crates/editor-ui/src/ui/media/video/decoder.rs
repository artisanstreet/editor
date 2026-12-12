use super::{MediaFetcher, MediaProvider, MediaSource, Update, load_image_bytes};
use crate::ui::media::source::MediaLoadError;
use editor_core::delivery::DeliverySender;
use serde::Deserialize;
use std::{io::Write, process::Stdio, sync::Arc, time::Duration};
use tempfile::NamedTempFile;
use tokio::{io::AsyncReadExt, process::Command};

const FPS: u32 = 24;
const INPUT: [&str; 8] = [
    "-loglevel",
    "error",
    "-protocol_whitelist",
    "fd,pipe",
    "-format_whitelist",
    "mov,matroska,avi,ogg",
    "-threads",
    "2",
];

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("load the video")]
    Load(#[from] MediaLoadError),
    #[error("prepare the video input")]
    Input(#[source] std::io::Error),
    #[error("prepare the video input task")]
    Task(#[from] tokio::task::JoinError),
    #[error("start FFmpeg")]
    Start(#[source] std::io::Error),
    #[error("probe the video")]
    Probe(#[source] std::io::Error),
    #[error("read video metadata")]
    Metadata(#[source] serde_json::Error),
    #[error("parse video duration")]
    Seconds(#[source] std::num::ParseFloatError),
    #[error("invalid video duration")]
    Duration(#[source] std::time::TryFromFloatSecsError),
    #[error("no usable video stream")]
    Invalid,
    #[error("read video frames")]
    Read(#[source] std::io::Error),
    #[error("wait for FFmpeg")]
    Wait(#[source] std::io::Error),
    #[error("video decoder returned {0}")]
    Decode(std::process::ExitStatus),
}

#[derive(Deserialize)]
struct Probe {
    streams: Vec<Stream>,
    format: Format,
}
#[derive(Deserialize)]
struct Format {
    duration: Option<String>,
}
#[derive(Deserialize)]
struct Stream {
    width: u16,
    height: u16,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}
#[derive(Deserialize)]
struct SideData {
    rotation: Option<i32>,
}

pub(super) struct Clip {
    pub file: NamedTempFile,
    pub width: u16,
    pub height: u16,
    pub duration: Option<Duration>,
}

impl Clip {
    pub(super) fn aspect(&self) -> f32 {
        f32::from(self.width) / f32::from(self.height)
    }
}

fn command(name: &str, file: &NamedTempFile) -> Result<Command, Error> {
    let mut cmd = Command::new(name);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd.args(INPUT)
        .stdin(Stdio::from(file.reopen().map_err(Error::Input)?))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    Ok(cmd)
}

fn metadata(data: &[u8], file: NamedTempFile) -> Result<Clip, Error> {
    let probe: Probe = serde_json::from_slice(data).map_err(Error::Metadata)?;
    let stream = probe.streams.first().ok_or(Error::Invalid)?;
    let (mut width, mut height) = (stream.width, stream.height);
    if width == 0 || height == 0 {
        return Err(Error::Invalid);
    }
    if stream
        .side_data_list
        .iter()
        .any(|side| side.rotation.is_some_and(|r| r.rem_euclid(180) == 90))
    {
        std::mem::swap(&mut width, &mut height);
    }
    let longest = u32::from(width.max(height)).max(1280);
    let scale = |n| {
        u16::try_from((u32::from(n) * 1280 / longest).max(1))
            .expect("invariant: scaled video fits 1280 pixels")
    };
    let duration = probe
        .format
        .duration
        .map(|s| {
            let seconds = s.parse::<f64>().map_err(Error::Seconds)?;
            Duration::try_from_secs_f64(seconds).map_err(Error::Duration)
        })
        .transpose()?
        .filter(|d| !d.is_zero());
    Ok(Clip {
        file,
        width: scale(width),
        height: scale(height),
        duration,
    })
}

pub(super) async fn prepare(
    source: MediaSource,
    provider: MediaProvider,
    frames: DeliverySender<Update>,
) -> Result<(), Error> {
    let fetcher = MediaFetcher::new(provider.scope().to_owned(), move |request| {
        provider.fetch(request)
    });
    let video = load_image_bytes(
        &source,
        Some(&fetcher),
        &editor_core::media_http::client(),
        artisan_api::ImageSize::Original,
    )
    .await?;
    let bytes = video.bytes;
    let file = tokio::task::spawn_blocking(move || {
        let mut file = NamedTempFile::new()?;
        file.write_all(&bytes)?;
        Ok(file)
    })
    .await?
    .map_err(Error::Input)?;
    let output = command("ffprobe", &file)?
        .args([
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height:stream_side_data=rotation:format=duration",
            "-of",
            "json",
            "fd:",
        ])
        .output()
        .await
        .map_err(Error::Probe)?;
    if !output.status.success() {
        return Err(Error::Decode(output.status));
    }
    let clip = Arc::new(metadata(&output.stdout, file)?);
    decode(clip, Duration::ZERO, Mode::Poster, frames).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Poster,
    Seek,
    Play,
}

pub(super) async fn decode(
    clip: Arc<Clip>,
    start: Duration,
    mode: Mode,
    frames: DeliverySender<Update>,
) -> Result<(), Error> {
    let mut cmd = command("ffmpeg", &clip.file)?;
    if !start.is_zero() {
        cmd.arg("-ss").arg(start.as_secs_f64().to_string());
    }
    let scale = format!("scale={}:{}", clip.width, clip.height);
    cmd.args(["-nostdin", "-i", "fd:", "-map", "0:v:0", "-an"]);
    if mode == Mode::Play {
        cmd.arg("-vf").arg(format!("fps={FPS}:round=up,{scale}"));
    } else {
        cmd.args(["-frames:v", "1", "-vf", &scale]);
    }
    let mut child = cmd
        .args([
            "-threads", "1", "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1",
        ])
        .spawn()
        .map_err(Error::Start)?;
    let mut output = child
        .stdout
        .take()
        .expect("invariant: video decoder has piped output");
    let mut count = 0u32;
    let mut clock = None;
    let period = Duration::from_secs(1) / FPS;
    loop {
        let mut data = vec![0; usize::from(clip.width) * usize::from(clip.height) * 4];
        if output.read(&mut data[..1]).await.map_err(Error::Read)? == 0 {
            break;
        }
        output
            .read_exact(&mut data[1..])
            .await
            .map_err(Error::Read)?;
        let origin = *clock.get_or_insert_with(tokio::time::Instant::now);
        let offset = Duration::from_secs(u64::from(count)) / FPS;
        let position = start + offset;
        count += 1;
        if origin.elapsed() > offset + period && !count.is_multiple_of(6) {
            continue;
        }
        tokio::time::sleep_until(origin + offset).await;
        if frames
            .send(Update::Frame {
                clip: Arc::clone(&clip),
                data,
                position,
                mode,
            })
            .await
            .is_err()
        {
            return Ok(());
        }
    }
    let status = child.wait().await.map_err(Error::Wait)?;
    if !status.success() {
        return Err(Error::Decode(status));
    }
    if count == 0 {
        return Err(Error::Invalid);
    }
    if mode == Mode::Play {
        frames.offer(Update::Ended).await;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../../tests/ui/media/video/decoder.rs"]
mod tests;
