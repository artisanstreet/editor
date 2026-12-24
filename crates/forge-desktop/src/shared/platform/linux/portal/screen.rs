use crate::shared::platform::{
    Image, Shape,
    linux::compositor::{
        layout::Turn,
        pixels::{Coding, Raster, RasterError, straight},
        wire::capture::portray,
    },
};
use artisan_api::desktop::shared::{CaptureFailure, Extent};
use std::{
    ffi::c_void,
    io,
    os::fd::{IntoRawFd as _, OwnedFd},
    ptr::{self, NonNull},
    slice,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, time::timeout};

const FRAME_ARRIVED: i32 = 1;
const CURSOR_CHANGED: i32 = 2;
const IDLE_STEP: i32 = 1000;
const FIRST_WAIT: Duration = Duration::from_secs(5);
const CHANGE_WAIT: Duration = Duration::from_millis(500);

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScreenError {
    #[error("open the shared screen {node}")]
    Open {
        node: u32,
        #[source]
        source: io::Error,
    },
    #[error("receive the shared screen {node}")]
    Receive {
        node: u32,
        #[source]
        source: io::Error,
    },
    #[error("read a picture of the shared screen {node}")]
    Read {
        node: u32,
        #[source]
        source: RasterError,
    },
}

#[repr(C)]
struct RawCursor {
    pixels: *const u8,
    x: i32,
    y: i32,
    hot_x: i32,
    hot_y: i32,
    width: u32,
    height: u32,
    serial: u32,
    visible: bool,
    rgb: bool,
}

#[repr(C)]
struct RawPicture {
    pixels: *const u8,
    bytes: u64,
    stride: u32,
    width: u32,
    height: u32,
    transform: u32,
    rgb: bool,
}

unsafe extern "C" {
    fn desktop_screen_open(fd: i32, node: u32, screen: *mut *mut c_void) -> i32;
    fn desktop_screen_close(screen: *mut c_void);
    fn desktop_screen_step(screen: *mut c_void, milliseconds: i32) -> i32;
    fn desktop_screen_wake(screen: *mut c_void);
    fn desktop_screen_run(screen: *mut c_void, active: bool) -> i32;
    fn desktop_screen_cursor(screen: *const c_void, cursor: *mut RawCursor);
    fn desktop_screen_picture(screen: *mut c_void, picture: *mut RawPicture) -> i32;
    fn desktop_screen_damaged(screen: *const c_void) -> bool;
    fn desktop_screen_release(screen: *mut c_void);
}

#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub node: u32,
    pub place: Option<(i32, i32)>,
    pub shape: Option<Arc<Shape>>,
}

impl Seen {
    pub(crate) fn follow(&mut self, seen: Self) -> bool {
        let shown_elsewhere = self.place.is_some() && self.node != seen.node;
        if shown_elsewhere && seen.place.is_none() {
            return false;
        }
        *self = seen;
        true
    }
}

#[derive(Clone, Debug, Default)]
enum Shot {
    #[default]
    Awaited,
    Taken(Image),
    Ended,
}

#[derive(Debug)]
struct Handle(NonNull<c_void>);

unsafe impl Send for Handle {}

#[derive(Debug, Default)]
struct Shared {
    handle: Mutex<Option<Handle>>,
    wanted: AtomicBool,
    newer: AtomicBool,
    active: AtomicBool,
    finished: AtomicBool,
}

impl Shared {
    fn wake(&self) {
        let handle = self.handle.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(Handle(screen)) = &*handle {
            unsafe { desktop_screen_wake(screen.as_ptr()) };
        }
    }
}

struct Stream {
    raw: NonNull<c_void>,
    node: u32,
    shared: Arc<Shared>,
    active: bool,
    serial: u32,
    shape: Option<Arc<Shape>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        *self
            .shared
            .handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        unsafe { desktop_screen_close(self.raw.as_ptr()) };
    }
}

impl Stream {
    fn open(fd: OwnedFd, node: u32, shared: Arc<Shared>) -> Result<Self, ScreenError> {
        let mut raw = ptr::null_mut();
        let status = unsafe { desktop_screen_open(fd.into_raw_fd(), node, &raw mut raw) };
        if status < 0 {
            return Err(ScreenError::Open {
                node,
                source: io::Error::from_raw_os_error(-status),
            });
        }
        let raw = NonNull::new(raw).expect("invariant: an opened screen has a handle");
        *shared.handle.lock().unwrap_or_else(PoisonError::into_inner) = Some(Handle(raw));
        Ok(Self {
            raw,
            node,
            shared,
            active: true,
            serial: 0,
            shape: None,
        })
    }

    fn check(&self, status: i32) -> Result<i32, ScreenError> {
        if status < 0 {
            return Err(ScreenError::Receive {
                node: self.node,
                source: io::Error::from_raw_os_error(-status),
            });
        }
        Ok(status)
    }

    fn cursor(&mut self) -> Seen {
        let mut cursor = RawCursor {
            pixels: ptr::null(),
            x: 0,
            y: 0,
            hot_x: 0,
            hot_y: 0,
            width: 0,
            height: 0,
            serial: 0,
            visible: false,
            rgb: false,
        };
        unsafe { desktop_screen_cursor(self.raw.as_ptr(), &raw mut cursor) };
        if cursor.serial != self.serial {
            self.serial = cursor.serial;
            let bytes = cursor.width as usize * cursor.height as usize * 4;
            self.shape = if bytes == 0 {
                None
            } else {
                let pixels = unsafe { slice::from_raw_parts(cursor.pixels, bytes) };
                let rgba: Vec<u8> = pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|&[first, green, third, alpha]| {
                        let (red, blue) = if cursor.rgb {
                            (first, third)
                        } else {
                            (third, first)
                        };
                        straight([red, green, blue, alpha])
                    })
                    .collect();
                let extent = Extent {
                    width: cursor.width,
                    height: cursor.height,
                };
                portray(extent, (cursor.hot_x, cursor.hot_y), &rgba).map(Arc::new)
            };
        }
        Seen {
            node: self.node,
            place: cursor.visible.then_some((cursor.x, cursor.y)),
            shape: self.shape.clone(),
        }
    }

    fn picture(&mut self) -> Result<Option<Image>, ScreenError> {
        let mut picture = RawPicture {
            pixels: ptr::null(),
            bytes: 0,
            stride: 0,
            width: 0,
            height: 0,
            transform: 0,
            rgb: false,
        };
        let status = unsafe { desktop_screen_picture(self.raw.as_ptr(), &raw mut picture) };
        if self.check(status)? == 0 {
            return Ok(None);
        }
        let bytes = usize::try_from(picture.bytes)
            .expect("invariant: a mapped picture fits the address space");
        let raw = unsafe { slice::from_raw_parts(picture.pixels, bytes) };
        let raster = Raster {
            extent: Extent {
                width: picture.width,
                height: picture.height,
            },
            stride: picture.stride,
            coding: if picture.rgb {
                Coding::Rgbx
            } else {
                Coding::Bgrx
            },
            bottom_up: false,
        };
        let turn = Turn::from_wire(picture.transform).unwrap_or_default();
        let surface = raster
            .upright(raw, turn)
            .map_err(|source| ScreenError::Read {
                node: self.node,
                source,
            });
        unsafe { desktop_screen_release(self.raw.as_ptr()) };
        Ok(Some(Image(Arc::new(surface?))))
    }

    fn follow(
        &mut self,
        shots: &watch::Sender<Shot>,
        pointer: &watch::Sender<Seen>,
    ) -> Result<(), ScreenError> {
        let mut holding = false;
        while !self.shared.finished.load(Ordering::Acquire) {
            let active = self.shared.active.load(Ordering::Acquire);
            if active != self.active {
                let status = unsafe { desktop_screen_run(self.raw.as_ptr(), active) };
                self.check(status)?;
                self.active = active;
            }
            let status = unsafe { desktop_screen_step(self.raw.as_ptr(), IDLE_STEP) };
            let arrived = self.check(status)?;
            if arrived & CURSOR_CHANGED != 0 {
                let seen = self.cursor();
                pointer.send_if_modified(|last| last.follow(seen));
            }
            let first = matches!(*shots.borrow(), Shot::Awaited);
            if arrived & FRAME_ARRIVED != 0 {
                if first || unsafe { desktop_screen_damaged(self.raw.as_ptr()) } {
                    holding = true;
                    self.shared.newer.store(true, Ordering::Release);
                } else if !holding {
                    unsafe { desktop_screen_release(self.raw.as_ptr()) };
                }
            }
            if holding && (first || self.shared.wanted.swap(false, Ordering::AcqRel)) {
                self.shared.newer.store(false, Ordering::Release);
                if let Some(image) = self.picture()? {
                    shots.send_replace(Shot::Taken(image));
                }
                holding = false;
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Screen {
    node: u32,
    shared: Arc<Shared>,
    shots: watch::Receiver<Shot>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.shared.finished.store(true, Ordering::Release);
        self.shared.wake();
    }
}

impl Screen {
    pub fn open(fd: OwnedFd, node: u32, pointer: watch::Sender<Seen>) -> Self {
        let (sender, shots) = watch::channel(Shot::Awaited);
        let shared = Arc::new(Shared {
            active: AtomicBool::new(true),
            ..Shared::default()
        });
        let own = Arc::clone(&shared);
        tokio::task::spawn_blocking(move || {
            let result =
                Stream::open(fd, node, own).and_then(|mut stream| stream.follow(&sender, &pointer));
            if let Err(error) = result {
                tracing::warn!(error = %diagnostics::chain(&error), "a shared screen ended");
            }
            sender.send_replace(Shot::Ended);
        });
        Self {
            node,
            shared,
            shots,
        }
    }

    pub const fn node(&self) -> u32 {
        self.node
    }

    pub fn ended(&self) -> bool {
        matches!(*self.shots.borrow(), Shot::Ended)
    }

    pub async fn end(&self) {
        let mut shots = self.shots.clone();
        let result = shots.wait_for(|shot| matches!(shot, Shot::Ended)).await;
        if let Err(error) = result {
            tracing::debug!(node = self.node, %error, "a shared screen closed");
        }
    }

    pub fn run(&self, active: bool) {
        if self.shared.active.swap(active, Ordering::AcqRel) != active {
            if active {
                self.shared.newer.store(true, Ordering::Release);
            }
            self.shared.wake();
        }
    }

    pub async fn grab(&self) -> Result<Image, CaptureFailure> {
        let mut shots = self.shots.clone();
        let latest = shots.borrow_and_update().clone();
        let wait = match latest {
            Shot::Ended => return Err(CaptureFailure::Failed),
            Shot::Taken(image) if !self.shared.newer.load(Ordering::Acquire) => return Ok(image),
            Shot::Taken(_) => CHANGE_WAIT,
            Shot::Awaited => FIRST_WAIT,
        };
        self.shared.wanted.store(true, Ordering::Release);
        self.shared.wake();
        match timeout(wait, shots.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::debug!(node = self.node, %error, "a shared screen closed");
                return Err(CaptureFailure::Failed);
            }
            Err(error) => {
                tracing::debug!(node = self.node, %error, "no newer picture of a shared screen");
                self.shared.newer.store(false, Ordering::Release);
            }
        }
        match &*shots.borrow() {
            Shot::Taken(image) => Ok(image.clone()),
            Shot::Awaited | Shot::Ended => Err(CaptureFailure::Failed),
        }
    }
}
