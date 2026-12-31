use super::{
    Action, Capture, Clipboard, ClipboardItem, Consent, Decision, Desktop, HelperContext, Hub,
    Image, Input, Legacy, Link, Observer, Parts, Pointer, Sight, Source, Video, Viewer, run_helper,
};
use crate::frame::{Size, Surface};
use artisan_api::{
    DeviceId,
    desktop::{
        self as old, Quality,
        shared::{
            Button, ButtonChange, CaptureFailure, ClipboardCommand, ClipboardContent,
            ClipboardFailure, ClipboardText, Codecs, Command, Content, Control, Display, DisplayId,
            Displays, EntryFailure, Envelope, Event, Extent, Host, HostPlatform, InputFailure,
            KeyChange, Modifiers, Obstacle, PROTOCOL, Permission, PhysicalKey, PictureId, Position,
            Refusal, Reply, Request, Rotation, Scale, Scene, SessionToken, Setup, Stage, Start,
            Update, VideoCodec, Watch,
        },
    },
};
use desktop_service::{
    broker::{RunError, Settings, run},
    ipc::{
        Access, Account, DeviceAccess, Endpoint, HelperRole, Program, ScreenSession, Seat,
        SessionId, SessionScene,
    },
    platform::{
        Attention, Connector, Installation, Launched, Launcher, Listener, Peer, Platform, Service,
        ServiceStatus, Sessions,
    },
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    convert::Infallible,
    future::ready,
    num::NonZeroU32,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{DuplexStream, duplex},
    sync::mpsc,
    time::{Instant, sleep},
};

const BUSY_PICTURE: usize = 25_000;

type Calls = mpsc::UnboundedSender<(DuplexStream, Peer)>;

#[derive(Debug, thiserror::Error)]
#[error("nothing answers there")]
struct Unreachable;

#[derive(Default)]
struct Seen {
    actions: Vec<Action>,
    pasted: Vec<usize>,
    prompts: usize,
    dismissed: usize,
    sessions: Vec<SessionId>,
}

#[derive(Clone, Copy, Default)]
struct Behaviour {
    video: bool,
    allows: bool,
    sight: Allowance,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Allowance {
    #[default]
    Given,
    Missing,
    LostUnnoticed,
}

const UNSEEN: Obstacle = Obstacle::Permission(Permission::ScreenRecording);

#[derive(Default)]
struct World {
    broker: Option<Calls>,
    helpers: BTreeMap<u32, Calls>,
    process: u32,
    behaviour: Behaviour,
    still: Option<u8>,
    seen: Arc<Mutex<Seen>>,
}

thread_local! {
    static WORLD: RefCell<World> = RefCell::default();
}

fn seen<T>(read: impl FnOnce(&mut Seen) -> T) -> T {
    let shared = WORLD.with_borrow(|world| Arc::clone(&world.seen));
    let mut seen = shared.lock().expect("test lock");
    read(&mut seen)
}

fn owner() -> Account {
    Account::new("sander")
}

fn dial(calls: &Calls, process: u32, program: Program) -> Result<DuplexStream, Unreachable> {
    let (near, far) = duplex(1 << 20);
    let peer = Peer {
        process,
        account: owner(),
        session: None,
        program,
    };
    calls.send((far, peer)).map_err(|_gone| Unreachable)?;
    Ok(near)
}

struct Door(mpsc::UnboundedReceiver<(DuplexStream, Peer)>);

impl Listener for Door {
    type Stream = DuplexStream;
    type Error = Unreachable;

    async fn accept(&mut self) -> Result<(DuplexStream, Peer), Unreachable> {
        self.0.recv().await.ok_or(Unreachable)
    }
}

struct Seats(mpsc::UnboundedReceiver<Seat>);

impl Sessions for Seats {
    type Error = Infallible;

    async fn next(&mut self) -> Result<Seat, Infallible> {
        match self.0.recv().await {
            Some(seat) => Ok(seat),
            None => std::future::pending().await,
        }
    }
}

struct Starter;

impl Launcher for Starter {
    type Error = Infallible;

    fn launch(
        &mut self,
        _role: HelperRole,
        session: &ScreenSession,
    ) -> Result<Launched, Infallible> {
        seen(|seen| seen.sessions.push(session.id.clone()));
        let process = WORLD.with_borrow_mut(|world| {
            world.process += 1;
            world.process
        });
        tokio::spawn(run_helper::<Computer, Screen>());
        Ok(Launched::Process(process))
    }

    fn devices(
        &mut self,
        _role: HelperRole,
        _session: &ScreenSession,
        _helper: &Peer,
    ) -> Result<DeviceAccess, Infallible> {
        Ok(DeviceAccess::Own)
    }

    fn stop(&mut self, _helper: &Launched) -> Result<(), Infallible> {
        Ok(())
    }
}

struct NoAttention;

impl Attention for NoAttention {
    type Error = Unreachable;

    fn send(&mut self, _session: &ScreenSession) -> Result<(), Unreachable> {
        Err(Unreachable)
    }
}

struct NoService;

impl Service for NoService {
    type Error = Infallible;

    fn program(&self) -> PathBuf {
        PathBuf::new()
    }

    fn status(&self) -> Result<ServiceStatus, Infallible> {
        Ok(ServiceStatus::Missing)
    }

    fn install(&self, _installation: &Installation) -> Result<(), Infallible> {
        Ok(())
    }

    fn start(&self) -> Result<(), Infallible> {
        Ok(())
    }

    fn stop(&self) -> Result<(), Infallible> {
        Ok(())
    }

    fn remove(&self) -> Result<(), Infallible> {
        Ok(())
    }
}

struct Wire {
    process: u32,
    program: Program,
}

impl Connector for Wire {
    type Stream = DuplexStream;
    type Error = Unreachable;

    fn connect(&self) -> impl Future<Output = Result<DuplexStream, Unreachable>> {
        let broker = WORLD.with_borrow(|world| world.broker.clone());
        ready(
            broker
                .ok_or(Unreachable)
                .and_then(|broker| dial(&broker, self.process, self.program)),
        )
    }

    fn link(&self, endpoint: &Endpoint) -> impl Future<Output = Result<DuplexStream, Unreachable>> {
        let helper = match endpoint {
            Endpoint::Pipe(name) => {
                let process: u32 = name.parse().expect("a helper number");
                WORLD.with_borrow(|world| world.helpers.get(&process).cloned())
            }
            Endpoint::Socket(_) => None,
        };
        ready(
            helper
                .ok_or(Unreachable)
                .and_then(|helper| dial(&helper, self.process, self.program)),
        )
    }
}

struct Computer;

impl Platform for Computer {
    type Listener = Door;
    type Sessions = Seats;
    type Launcher = Starter;
    type Attention = NoAttention;
    type Service = NoService;
    type Connector = Wire;
    type Error = Unreachable;

    fn account() -> Result<Account, Unreachable> {
        Ok(Account::new("owner"))
    }

    fn settings() -> PathBuf {
        PathBuf::from("settings.json")
    }

    fn listener() -> Result<Door, Unreachable> {
        Err(Unreachable)
    }

    fn helper_listener(_forge: &Account) -> Result<(Endpoint, Door), Unreachable> {
        let (calls, door) = mpsc::unbounded_channel();
        let process = WORLD.with_borrow_mut(|world| {
            world.helpers.insert(world.process, calls);
            world.process
        });
        Ok((Endpoint::Pipe(process.to_string()), Door(door)))
    }

    fn sessions() -> Result<Seats, Unreachable> {
        Err(Unreachable)
    }

    fn launcher() -> Result<Starter, Unreachable> {
        Ok(Starter)
    }

    fn attention() -> NoAttention {
        NoAttention
    }

    fn service() -> NoService {
        NoService
    }

    fn connector() -> Wire {
        Wire {
            process: WORLD.with_borrow(|world| world.process),
            program: Program::Helper,
        }
    }

    fn run(_serve: impl FnOnce() -> Result<(), RunError>) -> Result<(), Unreachable> {
        Err(Unreachable)
    }
}

struct Screen;

struct Eyes {
    scene: Scene,
    told: bool,
}

struct Lens(u8);

struct Hands;

#[derive(Default)]
struct Board(Option<ClipboardText>);

struct Doorman;

struct Film(&'static [VideoCodec]);

struct Dismissed;

impl Drop for Dismissed {
    fn drop(&mut self) {
        seen(|seen| seen.dismissed += 1);
    }
}

fn display() -> DisplayId {
    DisplayId::stable("one")
}

impl Observer for Eyes {
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        if self.told {
            std::future::pending::<()>().await;
        }
        self.told = true;
        let displays = Displays::new(
            display(),
            vec![Display {
                id: display(),
                name: "One".to_owned(),
                position: Position { x: 0, y: 0 },
                pixels: Extent {
                    width: 32,
                    height: 16,
                },
                scale: Scale::try_from(100).expect("a valid scale"),
                rotation: Rotation::Upright,
            }],
        );
        Ok(Sight {
            stage: match WORLD.with_borrow(|world| world.behaviour.sight) {
                Allowance::Given | Allowance::LostUnnoticed => Stage::Showing {
                    scene: self.scene,
                    control: Control::Possible,
                },
                Allowance::Missing => Stage::Hidden {
                    scene: self.scene,
                    obstacle: UNSEEN,
                },
            },
            displays: Some(displays.expect("one display")),
            pointer: Pointer::Hidden,
            touched: false,
        })
    }
}

impl Capture for Lens {
    fn grab(&mut self, _display: DisplayId) -> impl Future<Output = Result<Image, CaptureFailure>> {
        if WORLD.with_borrow(|world| world.behaviour.sight) != Allowance::Given {
            return ready(Err(CaptureFailure::Blocked(UNSEEN)));
        }
        self.0 = self.0.wrapping_add(1);
        let size = Size::new(32, 16).expect("a small screen");
        let shade = WORLD.with_borrow(|world| world.still.unwrap_or(self.0));
        let surface = Surface::new(size, vec![shade; size.bytes()]).expect("packed pixels");
        ready(Ok(Image(Arc::new(surface))))
    }
}

impl Input for Hands {
    fn apply(
        &mut self,
        action: Action,
        _displays: &Displays,
    ) -> impl Future<Output = Result<(), InputFailure>> {
        seen(|seen| seen.actions.push(action));
        ready(Ok(()))
    }
}

impl Clipboard for Board {
    fn read(&mut self) -> impl Future<Output = Result<ClipboardItem, ClipboardFailure>> {
        ready(
            self.0
                .clone()
                .map(ClipboardItem::Text)
                .ok_or(ClipboardFailure::Empty),
        )
    }

    fn write(&mut self, item: ClipboardItem) -> impl Future<Output = Result<(), ClipboardFailure>> {
        ready(match item {
            ClipboardItem::Text(text) => {
                seen(|seen| seen.pasted.push(seen.actions.len()));
                self.0 = Some(text);
                Ok(())
            }
            ClipboardItem::Png(_) => Err(ClipboardFailure::Unavailable),
        })
    }
}

impl Consent for Doorman {
    async fn ask(&mut self, _name: &str) -> Result<Decision, EntryFailure> {
        seen(|seen| seen.prompts += 1);
        if WORLD.with_borrow(|world| world.behaviour.allows) {
            return Ok(Decision::Allow);
        }
        let dismissed = Dismissed;
        std::future::pending::<()>().await;
        drop(dismissed);
        Ok(Decision::Decline)
    }

    fn show_sharing(&mut self, _viewers: usize) -> impl Future<Output = ()> {
        ready(())
    }

    fn stopped(&mut self) -> impl Future<Output = ()> {
        std::future::pending()
    }
}

impl Video for Film {
    fn codecs(&self) -> &[VideoCodec] {
        self.0
    }

    fn encode(
        &mut self,
        _codec: VideoCodec,
        _image: &Image,
        key: bool,
        mbps: Option<u32>,
    ) -> Result<Vec<u8>, CaptureFailure> {
        Ok(vec![u8::from(key); mbps.map_or(1, |_| BUSY_PICTURE)])
    }
}

impl Source for Screen {
    type Observer = Eyes;
    type Capture = Lens;
    type Input = Hands;
    type Clipboard = Board;
    type Consent = Doorman;

    fn open(context: &HelperContext) -> impl Future<Output = Result<Parts<Self>, EntryFailure>> {
        let scene = match context.session.borrow().scene {
            SessionScene::SignIn => Scene::SignIn,
            SessionScene::Active { .. } => Scene::Desktop,
            SessionScene::Locked { .. } => Scene::Locked,
        };
        ready(Ok(Parts {
            observer: Eyes { scene, told: false },
            capture: Lens(0),
            input: Hands,
            clipboard: Board::default(),
            consent: Doorman,
        }))
    }
}

impl Desktop for Screen {
    type Video = Film;

    fn video() -> Film {
        Film(if WORLD.with_borrow(|world| world.behaviour.video) {
            &[VideoCodec::H264]
        } else {
            &[]
        })
    }
}

struct Setting {
    hub: Arc<Hub<Link>>,
    seats: mpsc::UnboundedSender<Seat>,
    device: DeviceId,
    files: tempfile::TempDir,
}

fn active(id: &str) -> Seat {
    Seat::Showing(ScreenSession {
        id: SessionId::new(id),
        scene: SessionScene::Active { account: owner() },
    })
}

fn forge(program: Program) -> Arc<Hub<Link>> {
    Hub::start(Link::start(
        Wire {
            process: 1000,
            program,
        },
        Host {
            platform: HostPlatform::Linux,
            setup: Setup::ServiceMissing,
            upkeep: artisan_api::desktop::shared::Upkeep::Current,
            capabilities: Vec::new(),
        },
    ))
}

fn start(access: Access, behaviour: Behaviour) -> Setting {
    let files = tempfile::tempdir().expect("a settings folder");
    let path = files.path().join("settings.json");
    Settings {
        owner: owner(),
        access,
    }
    .save(&path)
    .expect("settings are saved");
    let (calls, door) = mpsc::unbounded_channel();
    let (seats, changes) = mpsc::unbounded_channel();
    seats.send(active("1")).expect("the broker listens");
    WORLD.with_borrow_mut(|world| {
        *world = World {
            broker: Some(calls),
            behaviour,
            ..World::default()
        };
    });
    tokio::spawn(async move {
        run(&path, Door(door), Seats(changes), Starter, NoAttention)
            .await
            .expect("the broker keeps running");
    });
    Setting {
        hub: forge(Program::Forge),
        seats,
        device: DeviceId::new(),
        files,
    }
}

async fn ask(hub: &Arc<Hub<Link>>, device: &DeviceId, request: Request) -> Envelope<Reply> {
    let viewer = Viewer {
        device: device.clone(),
    };
    let wire = Envelope::new(request).encode().expect("encodes");
    let reply = hub.serve(viewer, wire).await.expect("answers");
    Envelope::decode(&reply).expect("decodes")
}

impl Setting {
    async fn ask(&self, request: Request) -> Envelope<Reply> {
        ask(&self.hub, &self.device, request).await
    }

    async fn ready(&self) {
        self.hub
            .subscribe()
            .wait_for(|facts| {
                facts.displays.is_some() && matches!(facts.host.setup, Setup::Ready { .. })
            })
            .await
            .expect("the helper connects");
    }

    async fn open(&self) -> SessionToken {
        let version = PROTOCOL.agree(PROTOCOL).expect("one version");
        let name = "Laptop".to_owned();
        let reply = self.ask(Request::Open { version, name }).await.message;
        let Reply::Opened { session } = reply else {
            panic!("expected a session, got {reply:?}");
        };
        session
    }

    async fn exchange(
        &self,
        session: &SessionToken,
        sequence: u64,
        commands: Vec<Command>,
        codecs: Codecs,
        shown: Option<PictureId>,
    ) -> Envelope<Reply> {
        self.ask(Request::Exchange {
            session: session.clone(),
            sequence,
            commands,
            watch: Watch::Display {
                display: display(),
                quality: Quality::Native,
                mbps: None,
                codecs,
                shown,
            },
        })
        .await
    }
}

impl Setting {
    async fn look(&self, session: &SessionToken, turn: u64, start: Start) -> Update {
        let reply = self
            .ask(Request::Look {
                session: session.clone(),
                turn,
                start,
                watch: Watch::Display {
                    display: display(),
                    quality: Quality::Competitive,
                    mbps: None,
                    codecs: Codecs::video(vec![VideoCodec::H264]),
                    shown: None,
                },
            })
            .await;
        let Reply::Update(update) = reply.message else {
            panic!("expected a picture, got {:?}", reply.message);
        };
        *update
    }
}

fn press() -> Command {
    Command::Input(vec![Event::Key {
        key: PhysicalKey::try_from(4).expect("the A key"),
        change: KeyChange::Down,
        modifiers: Modifiers::NONE,
    }])
}

#[tokio::test(start_paused = true)]
async fn remote_access_changes_only_after_the_service_saves_the_policy() {
    use desktop_service::ipc::{
        BrokerEvent, BrokerRefusal, BrokerReply, BrokerRequest, ForgeMessage, greet, receive, send,
    };

    async fn message(stream: &mut DuplexStream) -> ForgeMessage {
        tokio::time::timeout(Duration::from_secs(5), receive(stream))
            .await
            .expect("the broker responds")
            .unwrap()
    }

    let setting = start(Access::AskSomeone, Behaviour::default());
    setting.ready().await;
    let path = setting.files.path().join("settings.json");
    let staging = path.with_extension("next");
    std::fs::create_dir(&staging).unwrap();
    let connect = |process| async move {
        let mut stream = Wire {
            process,
            program: Program::Administrator,
        }
        .connect()
        .await
        .unwrap();
        greet(&mut stream).await.unwrap();
        assert_eq!(
            message(&mut stream).await,
            ForgeMessage::Event(BrokerEvent::Access(Access::AskSomeone))
        );
        stream
    };
    let mut editor = connect(2000).await;
    let request = BrokerRequest::SetAccess(Access::Unattended);
    send(&mut editor, &request).await.unwrap();
    assert_eq!(
        message(&mut editor).await,
        ForgeMessage::Reply(BrokerReply::Refused(BrokerRefusal::Settings))
    );
    assert_eq!(Settings::load(&path).unwrap().access, Access::AskSomeone);
    let mut observer = connect(2001).await;
    std::fs::remove_dir(staging).unwrap();
    send(&mut editor, &request).await.unwrap();
    for client in [&mut editor, &mut observer] {
        assert_eq!(
            message(client).await,
            ForgeMessage::Event(BrokerEvent::Access(Access::Unattended))
        );
    }
    assert_eq!(
        message(&mut editor).await,
        ForgeMessage::Reply(BrokerReply::Done)
    );
    assert_eq!(Settings::load(&path).unwrap().access, Access::Unattended);
}

#[tokio::test(start_paused = true)]
async fn a_viewer_sees_types_and_copies_and_is_followed_through_sign_out() {
    let setting = start(Access::Unattended, Behaviour::default());
    setting.ready().await;
    let session = setting.open().await;
    let text = ClipboardText::try_from("copied".to_owned()).expect("short text");
    let write = ClipboardCommand::Write(ClipboardContent::Text(text.clone()));
    let first = setting
        .exchange(
            &session,
            0,
            vec![Command::Clipboard(write), press()],
            Codecs::default(),
            None,
        )
        .await;
    let Reply::Update(update) = &first.message else {
        panic!("expected an update, got {:?}", first.message);
    };
    assert!(update.notices.is_empty(), "{:?}", update.notices);
    assert_eq!(
        seen(|seen| (seen.pasted.clone(), seen.actions.len())),
        (vec![0], 1),
        "a paste key comes after the clipboard it pastes"
    );
    let picture = update.picture.as_ref().expect("a first picture");
    let Content::Tiles { tiles, .. } = &picture.content else {
        panic!("expected tiles, got {:?}", picture.content);
    };
    let tile = image::load_from_memory(first.bytes(tiles[0].bytes).expect("the tile's bytes"))
        .expect("a readable tile");
    assert_eq!((tile.width(), tile.height()), (32, 16));

    let read = vec![Command::Clipboard(ClipboardCommand::Read)];
    let second = setting
        .exchange(&session, 1, read, Codecs::default(), Some(picture.id))
        .await;
    let Reply::Update(update) = second.message else {
        panic!("expected an update, got {:?}", second.message);
    };
    assert_eq!(update.clipboard, Some(ClipboardContent::Text(text)));

    setting
        .seats
        .send(Seat::Showing(ScreenSession {
            id: SessionId::new("0"),
            scene: SessionScene::SignIn,
        }))
        .expect("the broker listens");
    setting
        .hub
        .subscribe()
        .wait_for(|facts| {
            matches!(
                facts.stage,
                Stage::Showing {
                    scene: Scene::SignIn,
                    ..
                }
            )
        })
        .await
        .expect("the sign-in screen is shared");
    sleep(Duration::from_millis(1)).await;
    let released = seen(|seen| {
        assert_eq!(seen.sessions, [SessionId::new("1"), SessionId::new("0")]);
        seen.actions
            .iter()
            .filter(|action| {
                matches!(
                    action,
                    Action::Key {
                        change: KeyChange::Up,
                        ..
                    }
                )
            })
            .count()
    });
    assert!(released >= 1, "the first session keeps no key held");
    let third = setting
        .exchange(&session, 2, Vec::new(), Codecs::default(), None)
        .await;
    let Reply::Update(update) = third.message else {
        panic!("expected an update, got {:?}", third.message);
    };
    assert!(update.picture.is_some());
}

#[tokio::test(start_paused = true)]
async fn video_continues_from_the_picture_a_viewer_has_and_restarts_when_it_lost_one() {
    let behaviour = Behaviour {
        video: true,
        ..Behaviour::default()
    };
    let setting = start(Access::Unattended, behaviour);
    setting.ready().await;
    let session = setting.open().await;
    let mut shown = None;

    for (sequence, lost) in [(0, false), (1, false), (2, true)] {
        if lost {
            shown = Some(PictureId::new(999));
        }
        let codecs = Codecs::video(vec![VideoCodec::Av1, VideoCodec::H264]);
        let reply = setting
            .exchange(&session, sequence, Vec::new(), codecs, shown)
            .await;
        let Reply::Update(update) = reply.message else {
            panic!("expected an update, got {:?}", reply.message);
        };
        let picture = update.picture.expect("the screen changes every time");
        if sequence == 1 {
            let Content::DeltaFrame { after, .. } = picture.content else {
                panic!("expected a delta while the viewer has its base frame");
            };
            assert_eq!(
                Some(after),
                shown,
                "a delta must apply to the previously displayed frame"
            );
            assert_ne!(picture.id, after);
        } else {
            assert!(
                matches!(picture.content, Content::KeyFrame { .. }),
                "expected a keyframe at {sequence}"
            );
        }
        shown = Some(picture.id);
    }
}

#[tokio::test(start_paused = true)]
async fn pictures_asked_for_ahead_continue_from_each_other_even_when_the_requests_overtake() {
    let behaviour = Behaviour {
        video: true,
        ..Behaviour::default()
    };
    let setting = start(Access::Unattended, behaviour);
    setting.ready().await;
    let session = setting.open().await;
    let (second, first) = tokio::join!(
        setting.look(&session, 1, Start::Continue),
        setting.look(&session, 0, Start::Continue),
    );
    let after_a_loss = setting.look(&session, 9, Start::Afresh).await;
    let [first, second, again] = [first, second, after_a_loss]
        .map(|update| update.picture.expect("the screen changes every time"));
    assert!(matches!(first.content, Content::KeyFrame { .. }));
    assert!(
        matches!(second.content, Content::DeltaFrame { after, .. } if after == first.id),
        "{second:?} must follow {:?}",
        first.id
    );
    assert!(
        matches!(again.content, Content::KeyFrame { .. }),
        "a viewer that lost pictures starts again without waiting for the missing turns"
    );
}

#[tokio::test(start_paused = true)]
async fn a_click_reaches_a_still_screen_while_its_picture_is_awaited() {
    let setting = start(Access::Unattended, Behaviour::default());
    WORLD.with_borrow_mut(|world| world.still = Some(7));
    setting.ready().await;
    let session = setting.open().await;
    for turn in 0..2 {
        let settling = setting.look(&session, turn, Start::Continue).await;
        assert!(
            settling.picture.is_some(),
            "a rough picture is followed by a sharp one"
        );
    }
    let began = Instant::now();
    let click = async {
        setting
            .ask(Request::Exchange {
                session: session.clone(),
                sequence: 0,
                commands: vec![press()],
                watch: Watch::Paused,
            })
            .await;
        began.elapsed()
    };
    let (waiting, clicked) = tokio::join!(setting.look(&session, 2, Start::Continue), click);
    assert!(waiting.picture.is_none(), "nothing changed on the screen");
    assert_eq!(seen(|seen| seen.actions.len()), 1);
    assert!(
        clicked < Duration::from_millis(20),
        "the click took {clicked:?} while a picture was awaited"
    );
}

#[tokio::test(start_paused = true)]
async fn pictures_that_stay_too_large_come_slower_instead_of_passing_the_bandwidth_limit() {
    let behaviour = Behaviour {
        video: true,
        ..Behaviour::default()
    };
    let setting = start(Access::Unattended, behaviour);
    setting.ready().await;
    let session = setting.open().await;
    let limit = NonZeroU32::MIN;
    let mut pictures = Vec::new();
    let mut shown = None;
    for sequence in 0..12 {
        let reply = setting
            .ask(Request::Exchange {
                session: session.clone(),
                sequence,
                commands: Vec::new(),
                watch: Watch::Display {
                    display: display(),
                    quality: Quality::Native,
                    mbps: Some(limit),
                    codecs: Codecs::video(vec![VideoCodec::H264]),
                    shown,
                },
            })
            .await;
        let Reply::Update(update) = reply.message else {
            panic!("expected an update, got {:?}", reply.message);
        };
        if let Some(picture) = update.picture {
            shown = Some(picture.id);
            pictures.push(Instant::now());
        }
    }
    assert!(
        pictures.len() >= 2,
        "only {} pictures arrived in twelve polls",
        pictures.len()
    );
    let gaps: Vec<Duration> = pictures.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let allowed = Duration::from_millis(200)..=Duration::from_millis(220);
    assert!(
        gaps.iter().all(|gap| allowed.contains(gap)),
        "25 kB pictures at {limit} Mbit/s came {gaps:?} apart"
    );
}

#[tokio::test(start_paused = true)]
async fn closing_a_viewer_takes_its_question_off_the_screen() {
    let setting = start(Access::AskSomeone, Behaviour::default());
    setting.ready().await;
    let session = setting.open().await;
    let waiting = setting
        .exchange(&session, 0, Vec::new(), Codecs::default(), None)
        .await;
    assert!(matches!(waiting.message, Reply::AwaitingApproval { .. }));
    assert_eq!(seen(|seen| (seen.prompts, seen.dismissed)), (1, 0));
    let closed = setting.ask(Request::Close { session }).await;
    assert_eq!(closed.message, Reply::Closed);
    sleep(Duration::from_millis(1)).await;
    assert_eq!(seen(|seen| (seen.prompts, seen.dismissed)), (1, 1));
}

#[tokio::test(start_paused = true)]
async fn a_forge_without_the_service_says_so() {
    let hub = forge(Program::Forge);
    let version = PROTOCOL.agree(PROTOCOL).expect("one version");
    let name = "Laptop".to_owned();
    let reply = ask(&hub, &DeviceId::new(), Request::Open { version, name }).await;
    assert_eq!(
        reply.message,
        Reply::Refused(Refusal::Entry(EntryFailure::ServiceMissing))
    );
}

struct Unplugged(Arc<AtomicU32>);

impl Connector for Unplugged {
    type Stream = DuplexStream;
    type Error = Unreachable;

    fn connect(&self) -> impl Future<Output = Result<DuplexStream, Unreachable>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        ready(Err(Unreachable))
    }

    fn link(&self, _: &Endpoint) -> impl Future<Output = Result<DuplexStream, Unreachable>> {
        ready(Err(Unreachable))
    }
}

#[tokio::test(start_paused = true)]
async fn a_forge_without_the_service_looks_ever_less_often_until_someone_asks() {
    let tries = Arc::new(AtomicU32::new(0));
    let link = Link::start(
        Unplugged(Arc::clone(&tries)),
        Host {
            platform: HostPlatform::Linux,
            setup: Setup::ServiceMissing,
            upkeep: artisan_api::desktop::shared::Upkeep::Current,
            capabilities: Vec::new(),
        },
    );
    sleep(Duration::from_mins(10)).await;
    let idle = tries.load(Ordering::Relaxed);
    assert!(
        (5..=12).contains(&idle),
        "an idle Forge looked {idle} times in ten minutes"
    );
    link.interest().show();
    sleep(Duration::from_secs(1)).await;
    assert_eq!(tries.load(Ordering::Relaxed), idle + 1);
}

#[tokio::test(start_paused = true)]
async fn a_forge_the_service_does_not_recognize_asks_for_an_update() {
    let setting = start(Access::Unattended, Behaviour::default());
    let hub = forge(Program::UnrecognizedForge);
    hub.subscribe()
        .wait_for(|facts| facts.host.setup != Setup::ServiceMissing)
        .await
        .expect("the service answers");
    let version = PROTOCOL.agree(PROTOCOL).expect("one version");
    let name = "Laptop".to_owned();
    let reply = ask(&hub, &setting.device, Request::Open { version, name }).await;
    assert_eq!(
        reply.message,
        Reply::Refused(Refusal::Entry(EntryFailure::ServiceOutdated))
    );
}

fn poll(events: Vec<old::Input>) -> old::Poll {
    old::Poll {
        capture: true,
        mbps: None,
        quality: Quality::Native,
        keyboard: old::Keyboard::Native,
        events,
    }
}

#[tokio::test(start_paused = true)]
async fn an_older_viewer_recovers_the_picture_hidden_by_a_clipboard_failure() {
    let setting = start(Access::Unattended, Behaviour::default());
    setting.ready().await;
    let legacy = Legacy::new(Arc::clone(&setting.hub));
    let device = DeviceId::new();
    let old::Reply::Opened(session) = legacy.serve(&device, old::Request::Open).await else {
        panic!("expected a session");
    };
    let update = |sequence, events| {
        legacy.serve(
            &device,
            old::Request::Update {
                session: session.clone(),
                sequence,
                poll: poll(events),
            },
        )
    };
    let old::Reply::Frame(first) = update(0, Vec::new()).await else {
        panic!("expected the first picture");
    };
    WORLD.with_borrow_mut(|world| world.still = Some(150));
    let rejected = update(1, vec![old::Input::ReadClipboard]).await;
    assert!(matches!(
        rejected,
        old::Reply::ClipboardFailed(old::ClipboardError::Empty)
    ));
    let old::Reply::Frame(next) = update(2, Vec::new()).await else {
        panic!("expected the next picture");
    };
    let [tile] = next.tiles.as_slice() else {
        panic!("the viewer never received the changed picture");
    };
    let decoded = |tile: &old::Tile| {
        image::load_from_memory(&tile.decode().expect("base64"))
            .expect("a readable tile")
            .to_rgba8()
    };
    assert_ne!(decoded(tile), decoded(&first.tiles[0]));
}

#[tokio::test(start_paused = true)]
async fn an_older_viewer_still_connects_sees_double_clicks_and_copies() {
    let behaviour = Behaviour {
        video: true,
        allows: true,
        ..Behaviour::default()
    };
    let setting = start(Access::AskSomeone, behaviour);
    setting.ready().await;
    let legacy = Legacy::new(Arc::clone(&setting.hub));
    let device = DeviceId::new();
    let old::Reply::Opened(session) = legacy.serve(&device, old::Request::Open).await else {
        panic!("expected a session");
    };
    let update = |sequence, events| {
        let request = old::Request::Update {
            session: session.clone(),
            sequence,
            poll: poll(events),
        };
        legacy.serve(&device, request)
    };
    let mut sequence = 0;
    let frame = loop {
        let reply = update(sequence, Vec::new()).await;
        if let old::Reply::Frame(frame) = reply {
            break frame;
        }
        assert!(
            matches!(reply, old::Reply::AwaitingApproval),
            "expected a frame, got {reply:?}"
        );
        sequence += 1;
        assert!(sequence < 10, "the approval arrives");
    };
    assert_eq!((frame.width, frame.height), (32, 16));
    let tile = frame.tiles[0].decode().expect("base64");
    image::load_from_memory(&tile).expect("a readable tile");

    let click = |down| old::Input::Click {
        x: 3,
        y: 4,
        button: old::Button::Left,
        down,
    };
    let clicked = update(
        sequence + 1,
        vec![
            old::Input::WriteClipboard {
                text: "copied".to_owned(),
            },
            click(true),
            click(false),
            click(true),
            click(false),
            old::Input::ReadClipboard,
        ],
    )
    .await;
    let old::Reply::Frame(frame) = clicked else {
        panic!("expected a frame, got {clicked:?}");
    };
    assert_eq!(frame.clipboard.as_deref(), Some("copied"));
    let clicks: Vec<u8> = seen(|seen| {
        seen.actions
            .iter()
            .filter_map(|action| {
                let Action::Button {
                    at,
                    button: Button::Left,
                    change: ButtonChange::Down { clicks },
                } = action
                else {
                    return None;
                };
                ((at.x, at.y) == (3, 4)).then_some(clicks.get())
            })
            .collect()
    });
    assert_eq!(clicks, [1, 2]);
}

#[tokio::test(start_paused = true)]
async fn a_computer_that_may_not_show_its_screen_says_so_before_asking_anyone() {
    let behaviour = Behaviour {
        allows: true,
        sight: Allowance::Missing,
        ..Behaviour::default()
    };
    let setting = start(Access::AskSomeone, behaviour);
    setting
        .hub
        .subscribe()
        .wait_for(|facts| facts.displays.is_some() && facts.host.setup != Setup::ServiceMissing)
        .await
        .expect("the helper describes the desktop");
    let version = PROTOCOL.agree(PROTOCOL).expect("one version");
    let name = "Laptop".to_owned();
    let reply = ask(
        &setting.hub,
        &setting.device,
        Request::Open { version, name },
    )
    .await;
    assert_eq!(
        reply.message,
        Reply::Refused(Refusal::Entry(EntryFailure::PermissionMissing(
            Permission::ScreenRecording
        )))
    );
    let older = Legacy::new(Arc::clone(&setting.hub))
        .serve(&DeviceId::new(), old::Request::Open)
        .await;
    assert!(
        matches!(older, old::Reply::Failed(old::Failure::Permissions)),
        "expected missing permissions, got {older:?}"
    );
    assert_eq!(seen(|seen| seen.prompts), 0);
}

#[tokio::test(start_paused = true)]
async fn an_older_viewer_stops_waiting_when_the_approved_screen_may_not_be_shown() {
    let behaviour = Behaviour {
        allows: true,
        sight: Allowance::LostUnnoticed,
        ..Behaviour::default()
    };
    let setting = start(Access::AskSomeone, behaviour);
    setting.ready().await;
    let legacy = Legacy::new(Arc::clone(&setting.hub));
    let device = DeviceId::new();
    let old::Reply::Opened(session) = legacy.serve(&device, old::Request::Open).await else {
        panic!("expected a session");
    };
    for sequence in 0..10 {
        let request = old::Request::Update {
            session: session.clone(),
            sequence,
            poll: poll(Vec::new()),
        };
        let reply = legacy.serve(&device, request).await;
        if matches!(reply, old::Reply::Failed(old::Failure::Permissions)) {
            return;
        }
        assert!(
            matches!(reply, old::Reply::AwaitingApproval),
            "expected missing permissions, got {reply:?}"
        );
    }
    panic!("the older viewer still waits for approval");
}
