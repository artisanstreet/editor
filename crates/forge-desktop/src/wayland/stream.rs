use crate::frame::{CaptureError, Size, Surface};
use artisan_api::desktop::Failure;
use std::{
    ffi::c_void,
    io,
    os::fd::{IntoRawFd, OwnedFd},
    ptr::{self, NonNull},
    slice,
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("open the selected PipeWire node {node}")]
    Open {
        node: u32,
        #[source]
        source: io::Error,
    },
    #[error("read the selected PipeWire node {node}")]
    Read {
        node: u32,
        #[source]
        source: io::Error,
    },
    #[error(
        "invalid PipeWire video layout for {width} × {height}, stride {stride}, buffer size {bytes}"
    )]
    Layout {
        width: u32,
        height: u32,
        stride: u32,
        bytes: u32,
    },
    #[error("copy a PipeWire video frame")]
    Frame(#[from] CaptureError),
    #[error("wait for the first frame on PipeWire node {node}")]
    Timeout {
        node: u32,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("PipeWire node {node} closed")]
    Closed {
        node: u32,
        #[source]
        source: watch::error::RecvError,
    },
}

impl Error {
    pub(super) const fn failure(&self) -> Failure {
        match self {
            Self::Open { .. } => Failure::PortalUnavailable,
            Self::Read { .. }
            | Self::Layout { .. }
            | Self::Frame(_)
            | Self::Timeout { .. }
            | Self::Closed { .. } => Failure::Capture,
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct Buffer {
    pixels: *const u8,
    bytes: u32,
    stride: u32,
    width: u32,
    height: u32,
    rgb: bool,
}

unsafe extern "C" {
    fn desktop_stream_open(fd: i32, node: u32, dest: *mut *mut c_void) -> i32;
    fn desktop_stream_read(stream: *mut c_void, buffer: *mut Buffer) -> i32;
    fn desktop_stream_close(stream: *mut c_void);
}

struct Stream {
    raw: NonNull<c_void>,
    node: u32,
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe { desktop_stream_close(self.raw.as_ptr()) };
    }
}

impl Stream {
    fn new(fd: OwnedFd, node: u32) -> Result<Self, Error> {
        let mut handle = ptr::null_mut();
        let result = unsafe { desktop_stream_open(fd.into_raw_fd(), node, &raw mut handle) };
        if result < 0 {
            return Err(Error::Open {
                node,
                source: io::Error::from_raw_os_error(-result),
            });
        }
        Ok(Self {
            raw: NonNull::new(handle)
                .expect("invariant: a successful stream open returns its handle"),
            node,
        })
    }

    fn next(&mut self) -> Result<Option<Surface>, Error> {
        let mut buffer = Buffer::default();
        let result = unsafe { desktop_stream_read(self.raw.as_ptr(), &raw mut buffer) };
        match result {
            0 => Ok(None),
            1 => {
                let size = Size::new(buffer.width, buffer.height)?;
                let row = buffer.width * 4;
                let needed =
                    u64::from(buffer.height - 1) * u64::from(buffer.stride) + u64::from(row);
                if buffer.pixels.is_null()
                    || buffer.stride < row
                    || needed > u64::from(buffer.bytes)
                {
                    return Err(Error::Layout {
                        width: buffer.width,
                        height: buffer.height,
                        stride: buffer.stride,
                        bytes: buffer.bytes,
                    });
                }
                let data = unsafe {
                    slice::from_raw_parts(
                        buffer.pixels,
                        usize::try_from(needed)
                            .expect("invariant: the frame fits its 32-bit PipeWire buffer"),
                    )
                };
                let pixels = packed(data, size, buffer.stride as usize, buffer.rgb);
                Ok(Some(Surface::new(size, pixels)?))
            }
            status => Err(Error::Read {
                node: self.node,
                source: io::Error::from_raw_os_error(-status),
            }),
        }
    }
}

fn packed(input: &[u8], size: Size, stride: usize, rgb: bool) -> Vec<u8> {
    let row = size.dimensions().0 as usize * 4;
    let mut pixels = Vec::with_capacity(size.bytes());
    for line in input.chunks(stride) {
        pixels.extend_from_slice(&line[..row]);
    }
    if rgb {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    pixels
}

enum Feed {
    Starting,
    Pixels(Arc<Surface>),
    Closed(Arc<Error>),
}

pub(super) struct Capture {
    node: u32,
    feed: watch::Receiver<Feed>,
}

fn read(fd: OwnedFd, node: u32, sender: &watch::Sender<Feed>) -> Result<(), Error> {
    let mut stream = Stream::new(fd, node)?;
    while !sender.is_closed() {
        if let Some(surface) = stream.next()? {
            sender.send_replace(Feed::Pixels(Arc::new(surface)));
        }
    }
    Ok(())
}

impl Capture {
    pub(super) async fn open(fd: OwnedFd, node: u32) -> Result<Self, Error> {
        let (sender, mut feed) = watch::channel(Feed::Starting);
        tokio::task::spawn_blocking(move || {
            if let Err(error) = read(fd, node, &sender) {
                sender.send_replace(Feed::Closed(Arc::new(error)));
            }
        });
        tokio::time::timeout(Duration::from_secs(8), feed.changed())
            .await
            .map_err(|source| Error::Timeout { node, source })?
            .map_err(|source| Error::Closed { node, source })?;
        Ok(Self { node, feed })
    }

    pub(super) fn latest(&self) -> Result<Arc<Surface>, Arc<Error>> {
        match &*self.feed.borrow() {
            Feed::Starting => {
                unreachable!("invariant: a capture is returned only after the first stream event")
            }
            Feed::Pixels(surface) => {
                self.feed.has_changed().map_err(|source| Error::Closed {
                    node: self.node,
                    source,
                })?;
                Ok(Arc::clone(surface))
            }
            Feed::Closed(error) => Err(Arc::clone(error)),
        }
    }
}
#[cfg(test)]
#[path = "../../tests/wayland/stream.rs"]
mod tests;
