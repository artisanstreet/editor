mod audio;
mod tool;

use self::audio::AudioTrack;
use self::tool::Tool;
use super::{DecodedFrame, Frames, MediaFetcher, MediaProvider, MediaSource, load_image_bytes};
use crate::ui::media::source::{Download, MediaFailure, MediaLoadError, media_permit, received};
use serde::Deserialize;
use std::{process::Stdio, sync::Arc, time::Duration};
use tempfile::NamedTempFile;
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::Command,
    time::{Instant, sleep_until},
};

const INPUT: [&str; 8] = [
    "-loglevel",
    "quiet",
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
    #[error("prepare the video decoder")]
    Tools(#[from] tool::PrepareError),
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
    #[error("parse video frame timestamp")]
    Timestamp(#[source] std::num::ParseIntError),
    #[error("video frames and timestamps do not match")]
    Unpaired,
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

impl Format {
    fn duration(&self) -> Result<Option<Duration>, Error> {
        self.duration
            .as_deref()
            .map(|s| {
                let seconds = s.parse::<f64>().map_err(Error::Seconds)?;
                Duration::try_from_secs_f64(seconds).map_err(Error::Duration)
            })
            .transpose()
    }
}

#[derive(Deserialize)]
#[serde(tag = "codec_type", rename_all = "lowercase")]
enum Stream {
    Video(Picture),
    Audio(Format),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Picture {
    width: u16,
    height: u16,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}
#[derive(Deserialize)]
struct SideData {
    rotation: Option<i32>,
}

pub(super) struct Input {
    file: NamedTempFile,
    programs: Arc<tool::Programs>,
}

impl Input {
    pub(super) fn new(file: NamedTempFile) -> Result<Self, Error> {
        Ok(Self {
            file,
            programs: tool::Programs::shared()?,
        })
    }
}

pub(super) struct Clip {
    pub input: Input,
    pub audio: Option<AudioTrack>,
    pub width: u16,
    pub height: u16,
    pub duration: Option<Duration>,
}

impl Clip {
    pub(super) fn aspect(&self) -> f32 {
        f32::from(self.width) / f32::from(self.height)
    }
}

fn command(tool: Tool, input: &Input) -> Result<Command, Error> {
    let mut cmd = Command::new(input.programs.program(tool));
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd.args(INPUT)
        .stdin(Stdio::from(input.file.reopen().map_err(Error::Input)?))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    Ok(cmd)
}

fn metadata(data: &[u8], file: Input) -> Result<Clip, Error> {
    let probe: Probe = serde_json::from_slice(data).map_err(Error::Metadata)?;
    let mut picture = None;
    let mut audio = None;
    for stream in probe.streams {
        match stream {
            Stream::Video(video) => {
                picture.get_or_insert(video);
            }
            Stream::Audio(track) => {
                audio.get_or_insert(track);
            }
            Stream::Other => {}
        }
    }
    let stream = picture.ok_or(Error::Invalid)?;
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
    let duration = probe.format.duration()?.filter(|d| !d.is_zero());
    Ok(Clip {
        input: file,
        audio: audio
            .map(|track| track.duration().map(AudioTrack::new))
            .transpose()?,
        width: scale(width),
        height: scale(height),
        duration,
    })
}

async fn input_file(source: &MediaSource, provider: MediaProvider) -> Result<Input, Error> {
    use tokio::io::AsyncWriteExt as _;
    let (file, output) = tokio::task::spawn_blocking(|| {
        let file = NamedTempFile::new().map_err(Error::Input)?;
        let output = file.reopen().map_err(Error::Input)?;
        Ok::<_, Error>((Input::new(file)?, output))
    })
    .await??;
    let mut destination = tokio::fs::File::from_std(output);
    match provider.download(source) {
        Download::Url(url) => {
            let _permit = media_permit().await;
            let status = editor_core::media_http::client()
                .download(url, destination)
                .await
                .map_err(|source| {
                    MediaLoadError::Fetch(MediaFailure::ServerUnreachable(Arc::new(source)))
                })?;
            received(status.as_u16())?;
        }
        Download::File {
            client,
            thread,
            path,
            from_home,
            item,
        } => {
            let _permit = media_permit().await;
            client
                .resource_into(thread, path, from_home, item, &mut destination)
                .await
                .map_err(MediaLoadError::from)?;
            destination.flush().await.map_err(Error::Input)?;
        }
        Download::Buffered => {
            let fetcher = MediaFetcher::new(provider.scope().to_owned(), move |request| {
                provider.fetch(request)
            });
            let video = load_image_bytes(
                source,
                Some(&fetcher),
                &editor_core::media_http::client(),
                artisan_api::ImageSize::Original,
            )
            .await?;
            destination
                .write_all(&video.bytes)
                .await
                .map_err(Error::Input)?;
            destination.flush().await.map_err(Error::Input)?;
        }
    }
    Ok(file)
}

pub(super) async fn prepare(
    source: MediaSource,
    provider: MediaProvider,
    position: Duration,
    frames: Arc<Frames>,
) -> Result<(), Error> {
    let file = input_file(&source, provider).await?;
    let output = command(Tool::Ffprobe, &file)?
        .args([
            "-show_entries",
            "stream=codec_type,width,height,duration:stream_side_data=rotation:format=duration",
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
    decode(clip, position, Mode::Poster, frames).await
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
    frames: Arc<Frames>,
) -> Result<(), Error> {
    if mode == Mode::Play
        && let Some(audio) = &clip.audio
    {
        audio.prepare(&clip.input).await;
    }
    let mut origin = read_frames(&clip, start, mode, &frames).await?;
    if mode == Mode::Play && !start.is_zero() && origin.is_none() {
        origin = read_frames(&clip, start, Mode::Seek, &frames).await?;
    }
    let origin = origin.ok_or(Error::Invalid)?;
    if mode == Mode::Play {
        if let Some(duration) = clip.duration {
            wait_until(origin, duration.saturating_sub(start)).await?;
        }
        frames.finish();
    }
    Ok(())
}

async fn read_frames(
    clip: &Arc<Clip>,
    start: Duration,
    mode: Mode,
    frames: &Frames,
) -> Result<Option<Instant>, Error> {
    let mut cmd = command(Tool::Ffmpeg, &clip.input)?;
    if !start.is_zero() {
        cmd.arg("-ss").arg(start.as_secs_f64().to_string());
    }
    let scale = format!("scale={}:{}", clip.width, clip.height);
    let filter = if mode == Mode::Seek && !start.is_zero() {
        cmd.arg("-noaccurate_seek");
        let tail = start.as_secs_f64() + 1.0;
        format!("tpad=stop_mode=clone:stop_duration={tail},trim=start=0,{scale}")
    } else {
        scale
    };
    cmd.args([
        "-nostdin", "-i", "fd:", "-map", "0:v:0", "-an", "-vf", &filter,
    ]);
    if mode != Mode::Play {
        cmd.args(["-frames:v", "1"]);
    }
    let mut child = cmd
        .args([
            "-fps_mode",
            "passthrough",
            "-enc_time_base",
            "1:1000000",
            "-stats_mux_pre",
            "pipe:2",
            "-stats_mux_pre_fmt",
            "{pts}",
            "-threads",
            "1",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::Start)?;
    let output = child
        .stdout
        .take()
        .expect("invariant: video decoder has piped output");
    let timestamps = child
        .stderr
        .take()
        .expect("invariant: video decoder has piped timestamps");
    let origin = present(
        clip,
        start,
        mode,
        output,
        BufReader::new(timestamps),
        |frame| {
            frames.show(frame);
        },
    )
    .await?;
    let status = child.wait().await.map_err(Error::Wait)?;
    if !status.success() {
        return Err(Error::Decode(status));
    }
    Ok(origin)
}

async fn wait_until(origin: Instant, offset: Duration) -> Result<(), Error> {
    let due = origin.checked_add(offset).ok_or(Error::Invalid)?;
    if due > Instant::now() {
        sleep_until(due).await;
    }
    Ok(())
}

async fn read_pixels(
    output: &mut (impl AsyncRead + Unpin),
    size: usize,
) -> std::io::Result<Option<Arc<[u8]>>> {
    let mut data: Arc<[u8]> = std::iter::repeat_n(0u8, size).collect();
    let buffer = Arc::get_mut(&mut data).expect("invariant: a freshly collected Arc is unique");
    let received = output.read(buffer).await?;
    if received == 0 {
        return Ok(None);
    }
    output.read_exact(&mut buffer[received..]).await?;
    Ok(Some(data))
}

async fn present(
    clip: &Arc<Clip>,
    start: Duration,
    mode: Mode,
    mut output: impl AsyncRead + Unpin,
    timestamps: impl AsyncBufRead + Unpin,
    mut show: impl FnMut(DecodedFrame),
) -> Result<Option<Instant>, Error> {
    let mut timestamps = timestamps.lines();
    let size = usize::from(clip.width) * usize::from(clip.height) * 4;
    let mut clock = None;
    let mut offset = Duration::ZERO;
    loop {
        let (pixels, timestamp) =
            tokio::try_join!(read_pixels(&mut output, size), timestamps.next_line())
                .map_err(Error::Read)?;
        let (data, timestamp) = match (pixels, timestamp) {
            (None, None) => return Ok(clock),
            (None, Some(_)) | (Some(_), None) => return Err(Error::Unpaired),
            (Some(data), Some(timestamp)) => {
                (data, timestamp.parse::<i64>().map_err(Error::Timestamp)?)
            }
        };
        let origin = *clock.get_or_insert_with(Instant::now);
        if mode == Mode::Play {
            offset = offset.max(Duration::from_micros(timestamp.max(0).unsigned_abs()));
            wait_until(origin, offset).await?;
        }
        show(DecodedFrame {
            clip: Arc::clone(clip),
            data,
            position: start.checked_add(offset).ok_or(Error::Invalid)?,
            mode,
        });
    }
}

#[cfg(test)]
#[path = "../../../../tests/ui/media/video/decoder.rs"]
mod tests;
