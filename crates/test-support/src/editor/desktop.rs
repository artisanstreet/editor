use artisan_api::{
    DeviceId,
    desktop::shared::{
        Access, Capability, CaptureFailure, ClipboardFailure, Content, Control, Cursor,
        CursorShape, Display, DisplayId, Displays, EntryFailure, Envelope, Extent, Host,
        HostPlatform, Hotspot, InputFailure, ParticipantId, Picture, PictureId, Position, Rotation,
        SESSION_PATH, Scale, Scene, Setup, ShapeId, Stage, Tile, TileCodec, Upkeep, VideoCodec,
        Watch,
    },
};
use axum::{
    Json, Router, body::Bytes, http::StatusCode, response::IntoResponse as _, routing::post,
};
use desktop_service::ipc::Account;
use forge_desktop::shared::{
    Action, Admission, Agent, Backend, Clip, ClipboardItem, Facts, Hub, Legacy, Session, View,
    Viewed, Viewer,
};
use image::{ImageEncoder as _, RgbaImage, codecs::png::PngEncoder};
use std::{
    collections::{BTreeMap, HashMap},
    future::ready,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

const TILE: u32 = 256;
const VIEW_WAIT: Duration = Duration::from_millis(500);
const VIEW_STEP: Duration = Duration::from_millis(4);

enum Screen {
    Drawn { version: u64, image: Arc<RgbaImage> },
    Filmed { version: u64, frames: Vec<Vec<u8>> },
}

impl Screen {
    const fn version(&self) -> u64 {
        match self {
            Self::Drawn { version, .. } | Self::Filmed { version, .. } => *version,
        }
    }
}

#[derive(Clone)]
struct Pointer {
    id: u64,
    image: Arc<RgbaImage>,
    hotspot: (u32, u32),
}

struct Seen {
    picture: PictureId,
    display: DisplayId,
    version: u64,
    image: Option<Arc<RgbaImage>>,
}

#[derive(Default)]
struct State {
    screens: BTreeMap<DisplayId, Screen>,
    seen: HashMap<ParticipantId, Seen>,
    actions: Vec<Action>,
    watched: Vec<Watch>,
    secure_attention: u32,
    clipboard: Option<ClipboardItem>,
    pointer: Option<Pointer>,
    versions: u64,
}

struct Machine {
    facts: watch::Sender<Facts>,
    state: Arc<Mutex<State>>,
    admission: watch::Receiver<Option<Admission>>,
}

pub struct RemoteComputer {
    hub: Arc<Hub<Machine>>,
    facts: watch::Sender<Facts>,
    state: Arc<Mutex<State>>,
    admission: watch::Sender<Option<Admission>>,
    lost_answers: Arc<AtomicU32>,
}

impl std::fmt::Debug for RemoteComputer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteComputer").finish_non_exhaustive()
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .expect("the remote computer's state is healthy")
}

fn png(image: &RgbaImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("a picture encodes");
    bytes
}

fn tiles(image: &RgbaImage, before: Option<&RgbaImage>) -> Vec<(u32, u32, Vec<u8>)> {
    let before = before.filter(|before| before.dimensions() == image.dimensions());
    (0..image.height())
        .step_by(TILE as usize)
        .flat_map(|y| {
            (0..image.width())
                .step_by(TILE as usize)
                .map(move |x| (x, y))
        })
        .filter_map(|(x, y)| {
            let cut = |image: &RgbaImage| {
                image::imageops::crop_imm(
                    image,
                    x,
                    y,
                    TILE.min(image.width() - x),
                    TILE.min(image.height() - y),
                )
                .to_image()
            };
            let tile = cut(image);
            before
                .is_none_or(|before| cut(before) != tile)
                .then(|| (x, y, png(&tile)))
        })
        .collect()
}

impl Machine {
    fn look(&self, view: &View) -> Option<Envelope<Viewed>> {
        let Watch::Display {
            display,
            codecs,
            shown,
            ..
        } = &view.watch
        else {
            return Some(Envelope::new(Viewed::default()));
        };
        let mut state = lock(&self.state);
        let State {
            screens,
            seen,
            pointer,
            versions,
            ..
        } = &mut *state;
        let screen = screens.get(display)?;
        let last = seen
            .get(&view.viewer)
            .filter(|last| Some(last.picture) == *shown && last.display == *display);
        let shape = pointer
            .as_ref()
            .filter(|pointer| view.shape != Some(ShapeId::new(pointer.id)));
        let fresh = last.is_none_or(|last| last.version != screen.version());
        if !fresh && shape.is_none() {
            return None;
        }
        let mut viewed = Envelope::new(());
        let shape = shape.map(|pointer| CursorShape {
            id: ShapeId::new(pointer.id),
            extent: Extent {
                width: pointer.image.width(),
                height: pointer.image.height(),
            },
            hotspot: Hotspot {
                x: pointer.hotspot.0,
                y: pointer.hotspot.1,
            },
            png: viewed.attach(png(&pointer.image)),
        });
        let picture = if fresh {
            *versions += 1;
            let id = PictureId::new(*versions);
            let (extent, content, image) = match screen {
                Screen::Drawn { image, .. } => {
                    let changed = tiles(image, last.and_then(|last| last.image.as_deref()));
                    let tiles = changed
                        .into_iter()
                        .map(|(x, y, bytes)| Tile {
                            x,
                            y,
                            codec: TileCodec::Png,
                            bytes: viewed.attach(bytes),
                        })
                        .collect();
                    (
                        image.dimensions(),
                        Content::Tiles {
                            copies: Vec::new(),
                            tiles,
                        },
                        Some(Arc::clone(image)),
                    )
                }
                Screen::Filmed { frames, .. } if codecs.first_of(&[VideoCodec::H264]).is_some() => {
                    let extent = self.extent(*display);
                    let content = match last.filter(|last| last.image.is_none()) {
                        Some(last) => Content::DeltaFrame {
                            codec: VideoCodec::H264,
                            after: last.picture,
                            bytes: viewed
                                .attach(frames.last().cloned().expect("a film has a frame")),
                        },
                        None => Content::KeyFrame {
                            codec: VideoCodec::H264,
                            bytes: viewed
                                .attach(frames.first().cloned().expect("a film has a frame")),
                        },
                    };
                    (extent, content, None)
                }
                Screen::Filmed { .. } => {
                    let (width, height) = self.extent(*display);
                    let image = RgbaImage::from_pixel(width, height, image::Rgba([9, 9, 9, 255]));
                    let tiles = tiles(&image, None)
                        .into_iter()
                        .map(|(x, y, bytes)| Tile {
                            x,
                            y,
                            codec: TileCodec::Png,
                            bytes: viewed.attach(bytes),
                        })
                        .collect();
                    (
                        (width, height),
                        Content::Tiles {
                            copies: Vec::new(),
                            tiles,
                        },
                        None,
                    )
                }
            };
            seen.insert(
                view.viewer,
                Seen {
                    picture: id,
                    display: *display,
                    version: screen.version(),
                    image,
                },
            );
            Some(Picture {
                id,
                display: *display,
                extent: Extent {
                    width: extent.0,
                    height: extent.1,
                },
                content,
            })
        } else {
            None
        };
        Some(viewed.map(|()| Viewed {
            picture,
            shape,
            notices: Vec::new(),
        }))
    }

    fn extent(&self, display: DisplayId) -> (u32, u32) {
        let facts = self.facts.borrow();
        let pixels = facts
            .displays
            .as_ref()
            .and_then(|displays| displays.find(display))
            .expect("a filmed display is listed")
            .pixels;
        (pixels.width, pixels.height)
    }
}

impl Backend for Machine {
    fn facts(&self) -> watch::Receiver<Facts> {
        self.facts.subscribe()
    }

    fn act(&self, actions: Vec<Action>) -> impl Future<Output = Result<(), InputFailure>> {
        for action in &actions {
            if let Action::Move { at } | Action::Button { at, .. } = action {
                self.facts
                    .send_if_modified(|facts| match &mut facts.cursor {
                        Cursor::Shown { at: shown, .. } => {
                            *shown = *at;
                            true
                        }
                        Cursor::Hidden => false,
                    });
            }
        }
        lock(&self.state).actions.extend(actions);
        ready(Ok(()))
    }

    fn secure_attention(&self) -> impl Future<Output = Result<(), InputFailure>> {
        lock(&self.state).secure_attention += 1;
        ready(Ok(()))
    }

    fn clip(
        &self,
        clip: Clip,
    ) -> impl Future<Output = Result<Option<ClipboardItem>, ClipboardFailure>> {
        let mut state = lock(&self.state);
        ready(match clip {
            Clip::Read => state
                .clipboard
                .clone()
                .map(Some)
                .ok_or(ClipboardFailure::Empty),
            Clip::Write(item) => {
                state.clipboard = Some(item);
                Ok(None)
            }
        })
    }

    async fn view(&self, view: Envelope<View>) -> Result<Envelope<Viewed>, CaptureFailure> {
        lock(&self.state).watched.push(view.message.watch.clone());
        let until = Instant::now() + VIEW_WAIT;
        loop {
            if let Some(viewed) = self.look(&view.message) {
                return Ok(viewed);
            }
            if Instant::now() >= until {
                return Ok(Envelope::new(Viewed::default()));
            }
            tokio::time::sleep(VIEW_STEP).await;
        }
    }

    async fn ask(&self, _name: String) -> Result<Admission, EntryFailure> {
        let mut admission = self.admission.clone();
        let admission = admission
            .wait_for(Option::is_some)
            .await
            .map_err(|_closed| EntryFailure::HelperFailed)?;
        Ok(admission.expect("the awaited admission is present"))
    }

    fn forget(&self, viewer: ParticipantId) -> impl Future<Output = ()> {
        lock(&self.state).seen.remove(&viewer);
        ready(())
    }
}

#[must_use]
pub fn display(name: &str, position: (i32, i32), pixels: (u32, u32), scale: u16) -> Display {
    Display {
        id: DisplayId::stable(name),
        name: name.to_owned(),
        position: Position {
            x: position.0,
            y: position.1,
        },
        pixels: Extent {
            width: pixels.0,
            height: pixels.1,
        },
        scale: Scale::try_from(scale).expect("a test display has a valid scale"),
        rotation: Rotation::Upright,
    }
}

impl RemoteComputer {
    #[must_use]
    pub fn start(platform: HostPlatform, access: Access, displays: Vec<Display>) -> Self {
        let first = displays.first().expect("a computer has a display").id;
        let facts = watch::Sender::new(Facts {
            host: Host {
                platform,
                setup: Setup::Ready { access },
                upkeep: Upkeep::Current,
                capabilities: vec![
                    Capability::LockScreen,
                    Capability::SignInScreen,
                    Capability::ProtectedPrompts,
                    Capability::SecureAttention,
                    Capability::Touch,
                    Capability::Pen,
                    Capability::ClipboardText,
                    Capability::ClipboardImages,
                ],
            },
            session: Session::Account(Account::new("someone")),
            stage: Stage::Showing {
                scene: Scene::Desktop,
                control: Control::Possible,
            },
            displays: Some(Displays::new(first, displays).expect("the test displays are valid")),
            cursor: Cursor::Hidden,
            touched: None,
            stops: 0,
        });
        let state = Arc::<Mutex<State>>::default();
        let (admission, answered) = watch::channel(None);
        let hub = Hub::start(Machine {
            facts: facts.clone(),
            state: Arc::clone(&state),
            admission: answered,
        });
        Self {
            hub,
            facts,
            state,
            admission,
            lost_answers: Arc::default(),
        }
    }

    #[must_use]
    pub fn router(&self) -> Router {
        let hub = Arc::clone(&self.hub);
        let lost = Arc::clone(&self.lost_answers);
        self.older_router().route(
            SESSION_PATH,
            post(move |body: Bytes| {
                let (hub, lost) = (Arc::clone(&hub), Arc::clone(&lost));
                async move {
                    let viewer = Viewer {
                        device: DeviceId::from("viewer"),
                    };
                    let answer = hub
                        .serve(viewer, body.into())
                        .await
                        .expect("the desktop answer encodes");
                    let lose = lost
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                            left.checked_sub(1)
                        })
                        .is_ok();
                    if lose {
                        StatusCode::BAD_GATEWAY.into_response()
                    } else {
                        answer.into_response()
                    }
                }
            }),
        )
    }

    #[must_use]
    pub fn older_router(&self) -> Router {
        let legacy = Arc::new(Legacy::new(Arc::clone(&self.hub)));
        Router::new().route(
            "/desktop",
            post(move |Json(request): Json<artisan_api::desktop::Request>| {
                let legacy = Arc::clone(&legacy);
                async move { Json(legacy.serve(&DeviceId::from("viewer"), request).await) }
            }),
        )
    }

    pub fn lose_answers(&self, count: u32) {
        self.lost_answers.store(count, Ordering::SeqCst);
    }

    fn next(&self, screen: impl FnOnce(u64, Option<Screen>) -> Screen, display: DisplayId) {
        let mut state = lock(&self.state);
        state.versions += 1;
        let version = state.versions;
        let before = state.screens.remove(&display);
        state.screens.insert(display, screen(version, before));
    }

    pub fn draw(&self, display: DisplayId, image: RgbaImage) {
        self.next(
            |version, _| Screen::Drawn {
                version,
                image: Arc::new(image),
            },
            display,
        );
    }

    pub fn film(&self, display: DisplayId, frame: Vec<u8>) {
        self.next(
            |version, before| {
                let mut frames = match before {
                    Some(Screen::Filmed { frames, .. }) => frames,
                    Some(Screen::Drawn { .. }) | None => Vec::new(),
                };
                frames.push(frame);
                Screen::Filmed { version, frames }
            },
            display,
        );
    }

    pub fn point(&self, id: u64, image: RgbaImage, hotspot: (u32, u32), cursor: Cursor) {
        lock(&self.state).pointer = Some(Pointer {
            id,
            image: Arc::new(image),
            hotspot,
        });
        self.change(|facts| facts.cursor = cursor);
    }

    #[must_use]
    pub fn host(&self) -> Host {
        self.facts.borrow().host.clone()
    }

    pub fn change(&self, change: impl FnOnce(&mut Facts)) {
        self.facts.send_modify(change);
    }

    pub fn answer(&self, admission: Admission) {
        self.admission.send_replace(Some(admission));
    }

    #[must_use]
    pub fn actions(&self) -> Vec<Action> {
        lock(&self.state).actions.clone()
    }

    #[must_use]
    pub fn watched(&self) -> Vec<Watch> {
        lock(&self.state).watched.clone()
    }

    #[must_use]
    pub fn secure_attentions(&self) -> u32 {
        lock(&self.state).secure_attention
    }

    #[must_use]
    pub fn clipboard(&self) -> Option<ClipboardItem> {
        lock(&self.state).clipboard.clone()
    }

    pub fn copy(&self, item: ClipboardItem) {
        lock(&self.state).clipboard = Some(item);
    }

    pub async fn admit_agent(
        &self,
        name: &str,
        thread: artisan_api::ThreadId,
    ) -> Agent<impl Backend + use<>> {
        self.hub.admit_agent(name.to_owned(), thread).await
    }
}
