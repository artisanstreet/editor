mod report;

use crate::{
    attach::{AttachError, Source},
    command::{Button, Clipboard, Command, Detail, Spot, Step, WindowId},
    driver::Driver,
    hands::{self, OutOfReach},
    keys::Chord,
    outline::{Content, Coverage, Element, Outline, Places, RawWindow, Ref, Refs},
    protected::{Protection, protection},
    screen::{Area, Frame, Picture, PictureError, Point, decode, show},
    task::{
        Act, Aim, Drawn, FaceFailure, Job, Next, Outcome, Pilot, System, Target, Task, Whereabouts,
    },
};
use artisan_api::{
    ThreadId,
    desktop::{
        Quality,
        shared::{
            Access, ClipboardFailure, ClipboardText, Codecs, ControlFailure, Displays,
            EntryFailure, Envelope, Event, InputFailure, Obstacle, Permission, Scene, Setup, Stage,
            TileCodec, Watch,
        },
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use desktop_service::ipc::Account;
use forge_desktop::shared::{
    Admission, Agent, Backend, Clip, ClipboardItem, Done, Effect, Facts, Ground, Hub, Manner,
    Session, TaskFailure, Turn, Viewed,
};
use futures::{FutureExt as _, future::BoxFuture};
use report::StepReport;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::sync::Notify;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep};

const MENU_REST: Duration = Duration::from_millis(250);
const PASTED: Duration = Duration::from_millis(400);
const IDLE: Duration = Duration::from_mins(10);
const SWEEP: Duration = Duration::from_mins(1);
const READS: usize = 6;
const SETTLES: usize = 3;
const REREAD: Duration = Duration::from_millis(350);
const BETWEEN: Duration = Duration::from_millis(80);
const SETTLE: Duration = Duration::from_millis(300);
const CHECKS: usize = 4;
const POLL: Duration = Duration::from_millis(300);
const LAUNCH: Duration = Duration::from_secs(12);
const TREE_MS: u32 = 4000;
const SLOW_TREE_MS: u32 = 15_000;
const TREE_ELEMENTS: u32 = 2500;
const TREE_DEPTH: u32 = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum DeskFailure {
    #[error(
        "Desktop sharing isn't set up on this computer yet. Ask the user to turn on remote desktop for it in Artisan."
    )]
    NotSetUp {},
    #[error(
        "Artisan's desktop service on this computer is out of date. Ask the user to update Artisan there."
    )]
    Outdated {},
    #[error(
        "The computer hasn't given Artisan the permission it needs: {missing}. Ask the user to allow it."
    )]
    NeedsPermission { missing: String },
    #[error(
        "Someone at that computer said no, so nothing was done. Don't ask again in this thread; ask the user what to do."
    )]
    Declined {},
    #[error(
        "That computer asks someone there before others can use it, and nobody answered within two minutes. Nothing was done. Ask the user to allow it there, then try again."
    )]
    NobodyAnswered {},
    #[error(
        "Agents can only use a desktop someone is signed in to and that isn't locked. Ask the user to unlock the computer."
    )]
    NoDesktop {},
    #[error(
        "The user is using the mouse or keyboard and this needs the foreground, so nothing was done. Try again in a little while."
    )]
    Busy {},
    #[error("The user took over the mouse or keyboard. Stop and ask before you continue.")]
    Interrupted {},
    #[error("The computer use helper stopped. Try again.")]
    HelperGone {},
    #[error("The computer use helper couldn't start on that computer: {cause}")]
    Unavailable { cause: String },
    #[error("{text}")]
    Refused { text: String },
}

fn refused(text: impl Into<String>) -> DeskFailure {
    DeskFailure::Refused { text: text.into() }
}

impl From<TaskFailure> for DeskFailure {
    fn from(failure: TaskFailure) -> Self {
        match failure {
            TaskFailure::NeedsForeground => {
                refused("This app only accepts that in the foreground, so nothing was done.")
            }
            TaskFailure::Foreground(ControlFailure::PersonActive) => Self::Busy {},
            TaskFailure::Foreground(failure) => refused(diagnostics::chain(&failure)),
            TaskFailure::NoDesktop => Self::NoDesktop {},
            TaskFailure::Interrupted => Self::Interrupted {},
            TaskFailure::Unsupported => refused("This computer doesn't support that action."),
            TaskFailure::Failed => refused("The action failed."),
            TaskFailure::HelperGone => Self::HelperGone {},
        }
    }
}

impl From<AttachError> for DeskFailure {
    fn from(error: AttachError) -> Self {
        Self::Unavailable {
            cause: diagnostics::chain(&error),
        }
    }
}

impl From<PictureError> for DeskFailure {
    fn from(error: PictureError) -> Self {
        match error {
            PictureError::Outside => refused("That area is outside the last picture."),
            PictureError::Base64(_) | PictureError::Decode(_) | PictureError::Encode(_) => {
                refused(diagnostics::chain(&error))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Named {
        app: String,
    },
    Seen {
        text: String,
        picture: Option<Shown>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub caption: String,
    pub picture: Picture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Here,
    Elsewhere,
}

pub(crate) trait Run: Send + Sync {
    fn installed(&self) -> bool;
    fn installed_differs(&self, from: bool) -> BoxFuture<'_, ()>;
    fn run<'a>(
        &'a self,
        origin: Origin,
        thread: &'a ThreadId,
        name: &'a str,
        command: &'a Command,
    ) -> BoxFuture<'a, Result<Reply, DeskFailure>>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Window {
    process: u64,
    handle: u64,
    app: String,
    title: String,
    minimized: bool,
}

#[derive(Debug, Deserialize)]
struct RawWindowRecord {
    window_id: u64,
    pid: Option<u64>,
    bounds: Option<Area>,
    program: Option<String>,
    #[serde(default)]
    app_name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    minimized: bool,
    #[serde(default)]
    z_index: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct RawWindows {
    windows: Vec<RawWindowRecord>,
}

#[derive(Clone, Debug, Deserialize)]
struct RawApp {
    name: String,
    launch_path: Option<String>,
    bundle_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawApps {
    apps: Vec<RawApp>,
}

#[derive(Debug, Default)]
struct Windows {
    known: BTreeMap<WindowId, Window>,
    last: u32,
}

impl Windows {
    fn learn(&mut self, listed: Vec<RawWindowRecord>) -> Vec<WindowId> {
        let mut listed = listed;
        listed.sort_by_key(|record| std::cmp::Reverse(record.z_index));
        let ids: Vec<WindowId> = listed
            .into_iter()
            .filter_map(|record| {
                let process = record.pid?;
                let id = self
                    .known
                    .iter()
                    .find(|(_, window)| {
                        (window.process, window.handle) == (process, record.window_id)
                    })
                    .map_or_else(
                        || {
                            self.last = self
                                .last
                                .checked_add(1)
                                .expect("invariant: windows seen by agents fit in u32");
                            WindowId::new(self.last)
                        },
                        |(id, _)| *id,
                    );
                let app = match record.program {
                    Some(program) if record.app_name == record.title => program,
                    Some(_) | None => record.app_name,
                };
                self.known.insert(
                    id,
                    Window {
                        process,
                        handle: record.window_id,
                        app,
                        title: record.title,
                        minimized: record.minimized,
                    },
                );
                Some(id)
            })
            .collect();
        self.known.retain(|id, _| ids.contains(id));
        ids
    }

    fn list(&self, ids: &[WindowId], app: Option<&str>) -> String {
        let wanted = app.map(str::to_lowercase);
        let lines: Vec<String> = ids
            .iter()
            .filter_map(|id| self.known.get(id).map(|window| (id, window)))
            .filter(|(_, window)| {
                wanted.as_ref().is_none_or(|wanted| {
                    window.app.to_lowercase().contains(wanted)
                        || window.title.to_lowercase().contains(wanted)
                })
            })
            .map(|(id, window)| {
                let state = if window.minimized { " (minimized)" } else { "" };
                let kept = if protection(&window.app).is_some() {
                    " (only the user can use this app)"
                } else {
                    ""
                };
                format!("{id} {}: {:?}{state}{kept}", window.app, window.title)
            })
            .collect();
        if lines.is_empty() {
            app.map_or_else(
                || "No windows are open.".to_owned(),
                |app| format!("No open window matches {app:?}. Use open to start an app."),
            )
        } else {
            lines.join("\n")
        }
    }
}

#[derive(Debug, Default)]
struct View {
    refs: Refs,
    outline: Option<Outline>,
    frame: Option<Frame>,
    size: Option<(u32, u32)>,
    pace: Pace,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pace {
    #[default]
    Untried,
    Slow,
    Hopeless,
}

struct Presence<B: Backend> {
    agent: Agent<B>,
    views: HashMap<(u64, u64), View>,
    screen: Option<(artisan_api::desktop::shared::DisplayId, Frame)>,
}

struct Seat<B: Backend> {
    presence: tokio::sync::Mutex<Presence<B>>,
    used: Mutex<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Answered {
    account: Account,
    admission: Admission,
}

type Entries = HashMap<ThreadId, Arc<tokio::sync::Mutex<Option<Answered>>>>;

type Seats<B> = HashMap<ThreadId, Arc<Seat<B>>>;

struct Inner<B: Backend, S> {
    hub: Arc<Hub<B>>,
    facts: tokio::sync::watch::Receiver<Facts>,
    source: S,
    driver: tokio::sync::Mutex<Option<Arc<Driver>>>,
    windows: Mutex<Windows>,
    seats: Mutex<Seats<B>>,
    entries: Mutex<Entries>,
    occupied: Arc<Notify>,
}

pub struct Desk<B: Backend, S>(Arc<Inner<B, S>>);

impl<B: Backend, S> std::fmt::Debug for Desk<B, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Desk").finish_non_exhaustive()
    }
}

fn unlocked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const fn permission(permission: Permission) -> &'static str {
    match permission {
        Permission::ScreenRecording => "Screen Recording",
        Permission::InputControl => "Accessibility",
        Permission::RemoteDesktop => "Remote Desktop",
        Permission::DesktopPortal => "the desktop's screen sharing prompt",
    }
}

fn installed(facts: &Facts) -> bool {
    facts.host.setup != Setup::ServiceMissing
}

fn open_to_agents(facts: &Facts) -> Result<(), DeskFailure> {
    match &facts.host.setup {
        Setup::ServiceMissing => return Err(DeskFailure::NotSetUp {}),
        Setup::ServiceOutdated => return Err(DeskFailure::Outdated {}),
        Setup::PermissionsMissing(missing) => {
            return Err(DeskFailure::NeedsPermission {
                missing: missing
                    .iter()
                    .copied()
                    .map(permission)
                    .collect::<Vec<_>>()
                    .join(" and "),
            });
        }
        Setup::Ready { .. } => {}
    }
    match facts.stage {
        stage if stage.open_to_agents() => Ok(()),
        Stage::Hidden {
            obstacle: Obstacle::Permission(missing),
            ..
        } => Err(DeskFailure::NeedsPermission {
            missing: permission(missing).to_owned(),
        }),
        Stage::Showing {
            scene: Scene::Protected(_),
            ..
        }
        | Stage::Hidden {
            scene: Scene::Protected(_),
            ..
        } => Err(refused(Protection::Prompt.reason())),
        Stage::Starting | Stage::NoDisplay | Stage::Hidden { .. } | Stage::Showing { .. } => {
            Err(DeskFailure::NoDesktop {})
        }
    }
}

fn read<T: serde::de::DeserializeOwned>(what: &str, data: Value) -> Result<T, DeskFailure> {
    serde_json::from_value(data).map_err(|error| {
        refused(format!(
            "The computer's answer about {what} couldn't be read: {error}"
        ))
    })
}

fn find_app(apps: &[RawApp], wanted: &str) -> Result<RawApp, DeskFailure> {
    let lower = wanted.to_lowercase();
    if let Some(app) = apps.iter().find(|app| app.name.to_lowercase() == lower) {
        return Ok(app.clone());
    }
    let mut near: Vec<&RawApp> = apps
        .iter()
        .filter(|app| app.name.to_lowercase().contains(&lower))
        .collect();
    near.sort_by_key(|app| (app.name.len(), app.name.clone()));
    near.dedup_by(|a, b| a.name == b.name);
    match near.as_slice() {
        [] => Err(refused(format!(
            "No installed app is called {wanted:?}. Ask the user what it's called."
        ))),
        [app] => Ok((*app).clone()),
        many => Err(refused(format!(
            "Several apps match {wanted:?}: {}. Say which.",
            many.iter()
                .take(12)
                .map(|app| app.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn paint(displayed: &Envelope<Viewed>) -> Result<image::DynamicImage, DeskFailure> {
    use artisan_api::desktop::shared::Content;
    let unreadable = || refused("The computer sent no picture of its screen. Try again.");
    let picture = displayed.message.picture.as_ref().ok_or_else(unreadable)?;
    let Content::Tiles { tiles, .. } = &picture.content else {
        return Err(unreadable());
    };
    let mut canvas = image::RgbImage::new(picture.extent.width, picture.extent.height);
    for tile in tiles {
        let bytes = displayed
            .bytes(tile.bytes)
            .map_err(|error| refused(diagnostics::chain(&error)))?;
        let format = match tile.codec {
            TileCodec::Png => image::ImageFormat::Png,
            TileCodec::Jpeg => image::ImageFormat::Jpeg,
        };
        let tile_image = image::load_from_memory_with_format(bytes, format)
            .map_err(PictureError::Decode)?
            .into_rgb8();
        image::imageops::replace(
            &mut canvas,
            &tile_image,
            i64::from(tile.x),
            i64::from(tile.y),
        );
    }
    Ok(canvas.into())
}

impl<B: Backend, S: Source> Desk<B, S> {
    pub fn new(hub: Arc<Hub<B>>, facts: tokio::sync::watch::Receiver<Facts>, source: S) -> Self {
        let mut sessions = facts.clone();
        let inner = Arc::new(Inner {
            hub,
            facts,
            source,
            driver: tokio::sync::Mutex::default(),
            windows: Mutex::default(),
            seats: Mutex::default(),
            entries: Mutex::default(),
            occupied: Arc::default(),
        });
        let weak = Arc::downgrade(&inner);
        let occupied = Arc::clone(&inner.occupied);
        tokio::spawn(async move {
            let mut sweeps = interval(SWEEP);
            sweeps.set_missed_tick_behavior(MissedTickBehavior::Delay);
            let mut vacant = true;
            loop {
                tokio::select! {
                    () = occupied.notified(), if vacant => vacant = false,
                    _ = sweeps.tick(), if !vacant => {
                        let Some(inner) = weak.upgrade() else { return };
                        inner.sweep().await;
                        vacant = unlocked(&inner.seats).is_empty();
                    }
                    changed = sessions.changed() => {
                        let Some(inner) = weak.upgrade().filter(|_| changed.is_ok()) else {
                            return;
                        };
                        let facts = sessions.borrow_and_update().clone();
                        inner.forget_entries_after_sign_out(&facts);
                    }
                }
            }
        });
        Self(inner)
    }
}

impl<B: Backend, S: Source> Inner<B, S> {
    async fn sweep(&self) {
        let now = Instant::now();
        let left: Vec<ThreadId> = {
            let mut seats = unlocked(&self.seats);
            let idle: Vec<ThreadId> = seats
                .iter()
                .filter(|(_, seat)| {
                    Arc::strong_count(seat) == 1 && now - *unlocked(&seat.used) >= IDLE
                })
                .map(|(thread, _)| thread.clone())
                .collect();
            for thread in &idle {
                seats.remove(thread);
            }
            idle
        };
        let mut driver = self.driver.lock().await;
        if let Some(running) = driver.as_ref() {
            for thread in &left {
                running.leave(&thread.0);
            }
        }
        if unlocked(&self.seats).is_empty() {
            *driver = None;
        }
    }

    async fn admit(&self, thread: &ThreadId, name: &str) -> Result<(), DeskFailure> {
        let account = {
            let facts = self.facts.borrow();
            match (&facts.host.setup, &facts.session) {
                (
                    Setup::Ready {
                        access: Access::AskSomeone,
                    },
                    Session::Account(account),
                ) => account.clone(),
                (
                    Setup::Ready {
                        access: Access::AskSomeone,
                    },
                    Session::Moving(_) | Session::SignIn,
                ) => return Err(DeskFailure::NoDesktop {}),
                (
                    Setup::Ready {
                        access: Access::Unattended,
                    }
                    | Setup::ServiceMissing
                    | Setup::ServiceOutdated
                    | Setup::PermissionsMissing(_),
                    _,
                ) => return Ok(()),
            }
        };
        let entry = Arc::clone(unlocked(&self.entries).entry(thread.clone()).or_default());
        let mut answered = entry.lock().await;
        let admission = match answered.as_ref() {
            Some(known) if known.account == account => known.admission,
            Some(_) | None => {
                let admission = self
                    .hub
                    .ask_person(name.to_owned())
                    .await
                    .map_err(|failure| match failure {
                        EntryFailure::ApprovalExpired => DeskFailure::NobodyAnswered {},
                        EntryFailure::Declined => DeskFailure::Declined {},
                        other @ (EntryFailure::PlanRequired
                        | EntryFailure::ServiceMissing
                        | EntryFailure::ServiceOutdated
                        | EntryFailure::PermissionMissing(_)
                        | EntryFailure::AnotherAccount
                        | EntryFailure::HelperFailed
                        | EntryFailure::OnWindows { .. }) => refused(diagnostics::chain(&other)),
                    })?;
                *answered = Some(Answered { account, admission });
                admission
            }
        };
        match admission {
            Admission::Approved => Ok(()),
            Admission::Declined => Err(DeskFailure::Declined {}),
        }
    }

    fn forget_entries_after_sign_out(&self, facts: &Facts) {
        if facts.session == Session::SignIn {
            unlocked(&self.entries).clear();
        }
    }

    async fn driver(&self) -> Result<Arc<Driver>, DeskFailure> {
        let mut held = self.driver.lock().await;
        if let Some(driver) = held.as_ref().filter(|driver| driver.running()) {
            return Ok(Arc::clone(driver));
        }
        *held = None;
        let driver = Arc::new(self.source.open().await?);
        *held = Some(Arc::clone(&driver));
        Ok(driver)
    }

    async fn seat(&self, thread: &ThreadId, name: &str) -> Arc<Seat<B>> {
        if let Some(seat) = unlocked(&self.seats).get(thread) {
            *unlocked(&seat.used) = Instant::now();
            return Arc::clone(seat);
        }
        let agent = self.hub.admit_agent(name.to_owned(), thread.clone()).await;
        let seat = Arc::new(Seat {
            presence: tokio::sync::Mutex::new(Presence {
                agent,
                views: HashMap::new(),
                screen: None,
            }),
            used: Mutex::new(Instant::now()),
        });
        let seat = Arc::clone(unlocked(&self.seats).entry(thread.clone()).or_insert(seat));
        self.occupied.notify_one();
        seat
    }

    fn window(&self, id: WindowId) -> Result<Window, DeskFailure> {
        unlocked(&self.windows)
            .known
            .get(&id)
            .cloned()
            .ok_or_else(|| {
                refused(format!(
                    "{id} isn't open anymore. Call windows for the current ones."
                ))
            })
    }

    async fn serve(
        &self,
        origin: Origin,
        thread: &ThreadId,
        name: &str,
        command: &Command,
    ) -> Result<Reply, DeskFailure> {
        open_to_agents(&self.facts.borrow())?;
        if origin == Origin::Elsewhere {
            self.admit(thread, name).await?;
        }
        let seat = self.seat(thread, name).await;
        let driver = self.driver().await?;
        let mut presence = seat.presence.lock().await;
        let Presence {
            agent,
            views,
            screen,
        } = &mut *presence;
        let session = Sitting {
            pilot: Pilot::new(driver),
            turn: agent.turn().await,
            name: &thread.0,
            windows: &self.windows,
            facts: &self.facts,
        };
        let replied = match command {
            Command::Windows { app } => session.list(app.as_deref()).await,
            Command::Find { app } => session
                .find(app)
                .await
                .map(|app| Reply::Named { app: app.name }),
            Command::Open { app, with } => session.open(app, with).await,
            Command::Name { window } => {
                session.refresh().await?;
                let known = self.window(*window)?;
                guard(&known.app)?;
                Ok(Reply::Named { app: known.app })
            }
            Command::Look {
                window,
                detail,
                query,
                items,
                picture,
                area,
            } => {
                let known = self.window(*window)?;
                guard(&known.app)?;
                let view = views.entry((known.process, known.handle)).or_default();
                session
                    .look(
                        view,
                        (*window, &known),
                        &Glance {
                            detail: *detail,
                            query: query.as_deref(),
                            items: *items,
                            picture: *picture,
                            area: *area,
                        },
                    )
                    .await
            }
            Command::Act {
                window,
                steps,
                picture,
            } => {
                let known = self.window(*window)?;
                guard(&known.app)?;
                let view = views.entry((known.process, known.handle)).or_default();
                session.act(view, (*window, &known), steps, *picture).await
            }
            Command::Screen { display, area } => {
                let displays = self
                    .facts
                    .borrow()
                    .displays
                    .clone()
                    .ok_or(DeskFailure::NoDesktop {})?;
                look_at_screen(agent, screen, &displays, display.as_deref(), *area).await
            }
            Command::Clipboard(clipboard) => session.clipboard(clipboard).await,
        };
        *unlocked(&seat.used) = Instant::now();
        replied
    }
}

fn guard(app: &str) -> Result<(), DeskFailure> {
    protection(app).map_or(Ok(()), |protection| Err(refused(protection.reason())))
}

async fn look_at_screen<B: Backend>(
    agent: &Agent<B>,
    last: &mut Option<(artisan_api::desktop::shared::DisplayId, Frame)>,
    displays: &Displays,
    wanted: Option<&str>,
    area: Option<Area>,
) -> Result<Reply, DeskFailure> {
    let display = match (wanted, area, last.as_ref()) {
        (Some(wanted), _, _) => displays
            .all()
            .iter()
            .enumerate()
            .find(|(position, display)| {
                display.name.eq_ignore_ascii_case(wanted) || (position + 1).to_string() == wanted
            })
            .map(|(_, display)| display)
            .ok_or_else(|| {
                refused(format!(
                    "No display is called {wanted:?}. Displays: {}.",
                    names(displays)
                ))
            })?,
        (None, Some(_), Some((shown, _))) => {
            displays.find(*shown).unwrap_or_else(|| displays.primary())
        }
        (None, _, _) => displays.primary(),
    };
    let watch = Watch::Display {
        display: display.id,
        quality: Quality::Native,
        mbps: None,
        codecs: Codecs::default(),
        shown: None,
    };
    let (_, displayed) = agent
        .look(watch)
        .await
        .map_err(|error| refused(diagnostics::chain(&error)))?;
    let image = paint(&displayed)?;
    let base = last.filter(|(shown, _)| *shown == display.id).map_or_else(
        || Frame::whole(image.width(), image.height()),
        |(_, frame)| frame,
    );
    let (frame, picture) = show(&image, area.map(|area| (base, area)))?;
    *last = Some((display.id, frame));
    Ok(Reply::Seen {
        text: format!(
            "Display {:?}, {}x{} in this picture. Displays: {}. To act, use look on a window.",
            display.name,
            picture.width,
            picture.height,
            names(displays)
        ),
        picture: Some(Shown {
            caption: display.name.clone(),
            picture,
        }),
    })
}

fn names(displays: &Displays) -> String {
    displays
        .all()
        .iter()
        .enumerate()
        .map(|(position, display)| format!("{} {}", position + 1, display.name))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, thiserror::Error)]
enum ByHandFailure {
    #[error("a system prompt is open")]
    Protected,
    #[error(transparent)]
    Desk(#[from] DeskFailure),
    #[error(transparent)]
    Face(#[from] FaceFailure),
    #[error(transparent)]
    Reach(#[from] OutOfReach),
    #[error(transparent)]
    Clipboard(#[from] ClipboardFailure),
    #[error(transparent)]
    Task(#[from] TaskFailure),
}

struct Glance<'a> {
    detail: Detail,
    query: Option<&'a str>,
    items: usize,
    picture: bool,
    area: Option<Area>,
}

struct Sitting<'a, B: Backend> {
    pilot: Pilot,
    turn: Turn<'a, B>,
    name: &'a str,
    windows: &'a Mutex<Windows>,
    facts: &'a tokio::sync::watch::Receiver<Facts>,
}

enum Checked {
    Holds,
    Differs(String),
    Unreadable,
}

impl<B: Backend> Sitting<'_, B> {
    async fn perform(&self, job: Job) -> Result<Done<Outcome>, TaskFailure> {
        let task = Task {
            agent: self.name.to_owned(),
            job,
        };
        self.turn
            .perform(&self.pilot, &task, Manner::ForegroundIfNeeded)
            .await
    }

    async fn ask(
        &self,
        tool: &'static str,
        arguments: Value,
    ) -> Result<(Value, Option<String>), DeskFailure> {
        match self.perform(Job::Ask { tool, arguments }).await?.outcome {
            Outcome::Done { data, picture } => Ok((data, picture)),
            Outcome::Stale => Err(refused("The window changed while it was read. Try again.")),
            Outcome::Protected => Err(refused(Protection::Prompt.reason())),
            Outcome::Incomplete => Err(refused("The computer answered only in part. Try again.")),
            Outcome::NoSuchMenu(text) | Outcome::NoDirectWay(text) | Outcome::Refused(text) => {
                Err(refused(text))
            }
            Outcome::ByHand => {
                unreachable!("invariant: only actions in a window are done by hand, not {tool}")
            }
        }
    }

    async fn deliver(
        &self,
        view: &mut View,
        window: &Window,
        (act, after, next): (Act, Ground, Next),
    ) -> Result<Done<Outcome>, TaskFailure> {
        let job = Job::Act {
            target: target(view, window),
            act: act.clone(),
            after,
            next,
        };
        let done = self.perform(job).await?;
        if done.outcome != Outcome::ByHand {
            return Ok(done);
        }
        let not_direct = match &act {
            Act::Menu(path) => Some(Outcome::NoSuchMenu(format!(
                "This window shows no menu called {}. Look at it for its menus.",
                path.first().map_or("", String::as_str)
            ))),
            Act::Set { .. } => Some(Outcome::NoDirectWay(
                "This element can't be set to a value.".to_owned(),
            )),
            Act::Click { .. }
            | Act::Type { .. }
            | Act::Keys(_)
            | Act::Scroll { .. }
            | Act::Drag { .. } => None,
        };
        if let Some(outcome) = not_direct {
            return Ok(Done { outcome, ..done });
        }
        let outcome = match self.by_hand(view, window, act).await {
            Ok(()) => Outcome::Done {
                data: Value::Null,
                picture: None,
            },
            Err(ByHandFailure::Task(failure)) => return Err(failure),
            Err(ByHandFailure::Protected) => Outcome::Protected,
            Err(ByHandFailure::Face(FaceFailure::Gone(gone))) => return Err(gone.into()),
            Err(ByHandFailure::Face(failure)) => Outcome::Refused(failure.to_string()),
            Err(ByHandFailure::Desk(failure)) => Outcome::Refused(failure.to_string()),
            Err(ByHandFailure::Reach(reason)) => Outcome::Refused(reason.to_string()),
            Err(ByHandFailure::Clipboard(reason)) => Outcome::Refused(reason.to_string()),
        };
        Ok(Done { outcome, ..done })
    }

    async fn announce(&self) -> Result<(), ByHandFailure> {
        self.send(vec![Event::MoveBy { x: 0, y: 0 }]).await
    }

    async fn send(&self, events: Vec<Event>) -> Result<(), ByHandFailure> {
        let Err(failure) = self.turn.input(events).await else {
            return Ok(());
        };
        if let Err(error) = self.turn.input(vec![Event::ReleaseAll]).await {
            tracing::info!(%error, "let go of the mouse and keyboard");
        }
        Err(match failure {
            InputFailure::Untypable => OutOfReach::Untypable.into(),
            InputFailure::NotHolding => TaskFailure::Interrupted.into(),
            InputFailure::Blocked(obstacle) => {
                tracing::info!(?obstacle, "send input for an agent");
                TaskFailure::NoDesktop.into()
            }
            failure @ (InputFailure::Unsupported | InputFailure::Failed) => {
                tracing::warn!(%failure, "send input for an agent");
                TaskFailure::Failed.into()
            }
        })
    }

    async fn copied(&self) -> Result<Option<ClipboardItem>, ClipboardFailure> {
        match self.turn.clip(Clip::Read).await {
            Err(ClipboardFailure::Empty) => Ok(None),
            read => read,
        }
    }

    async fn copy(&self, text: &str) -> Result<(), ClipboardFailure> {
        let text = ClipboardText::try_from(text.to_owned()).map_err(|error| {
            tracing::debug!(%error, "copy text for an agent");
            ClipboardFailure::TooLarge
        })?;
        self.turn
            .clip(Clip::Write(ClipboardItem::Text(text)))
            .await
            .map(drop)
    }

    async fn paste(&self, text: &str, terminal: bool) -> Result<(), ByHandFailure> {
        let before = self.copied().await?;
        self.copy(text).await?;
        let pasted = async {
            for beat in hands::paste(terminal)? {
                self.send(beat.events).await?;
                sleep(beat.rest).await;
            }
            sleep(PASTED).await;
            Ok(())
        }
        .await;
        match before {
            Some(before) => {
                self.turn.clip(Clip::Write(before)).await?;
            }
            None => self.copy("").await?,
        }
        pasted
    }

    async fn whereabouts(&self, window: &Window) -> Result<Area, ByHandFailure> {
        let (data, _) = self.ask("list_windows", json!({})).await?;
        let raw: RawWindows = read("its windows", data)?;
        let prompting = raw.windows.iter().any(|record| {
            record.bounds.is_none_or(Area::seen)
                && [Some(&record.app_name), record.program.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|name| protection(name) == Some(Protection::Prompt))
        });
        if prompting {
            return Err(ByHandFailure::Protected);
        }
        raw.windows
            .into_iter()
            .find(|record| record.window_id == window.handle && record.pid == Some(window.process))
            .and_then(|record| record.bounds)
            .filter(|bounds| bounds.seen())
            .ok_or(ByHandFailure::Reach(OutOfReach::NoPlace))
    }

    async fn by_hand(
        &self,
        view: &mut View,
        window: &Window,
        mut act: Act,
    ) -> Result<(), ByHandFailure> {
        self.announce().await?;
        let above = self.pilot.face(self.name, target(view, window)).await?;
        let bounds = self.whereabouts(window).await?;
        if let Some(aimed) = act.aim()
            && let Aim::Element {
                token,
                at: Whereabouts::Unknown,
                ..
            } = &*aimed
            && let Some(id) = view
                .outline
                .as_ref()
                .and_then(|outline| outline.holder(token))
        {
            self.read_once(view, window, true).await?;
            *aimed = aim(view, Spot::Ref(id))?;
        } else if view.size.is_none() {
            self.read_once(view, window, true).await?;
        }
        let displays = self
            .facts
            .borrow()
            .displays
            .clone()
            .ok_or(TaskFailure::NoDesktop)?;
        let picture = view
            .size
            .map_or((bounds.width, bounds.height), |(width, height)| {
                (f64::from(width), f64::from(height))
            });
        let beats = hands::beats(
            &act,
            &hands::Ground {
                window: bounds,
                picture,
                above: &above,
                displays: &displays,
            },
        )?;
        let terminal = view.outline.as_ref().is_some_and(Outline::terminal);
        for beat in beats {
            let text = if let [Event::Text(text)] = beat.events.as_slice() {
                Some(text.clone())
            } else {
                None
            };
            match (self.send(beat.events).await, text) {
                (Err(ByHandFailure::Reach(OutOfReach::Untypable)), Some(text)) => {
                    self.paste(text.as_str(), terminal).await?;
                }
                (sent, _) => sent?,
            }
            sleep(beat.rest).await;
        }
        Ok(())
    }

    async fn refresh(&self) -> Result<Vec<WindowId>, DeskFailure> {
        let (data, _) = self.ask("list_windows", json!({})).await?;
        let raw: RawWindows = read("its windows", data)?;
        Ok(unlocked(self.windows).learn(raw.windows))
    }

    async fn list(&self, app: Option<&str>) -> Result<Reply, DeskFailure> {
        let ids = self.refresh().await?;
        Ok(Reply::Seen {
            text: unlocked(self.windows).list(&ids, app),
            picture: None,
        })
    }

    async fn find(&self, wanted: &str) -> Result<RawApp, DeskFailure> {
        guard(wanted)?;
        let (data, _) = self.ask("list_apps", json!({})).await?;
        let raw: RawApps = read("its apps", data)?;
        let app = find_app(&raw.apps, wanted)?;
        guard(&app.name)?;
        if let Some(path) = &app.launch_path {
            guard(path)?;
        }
        Ok(app)
    }

    async fn open(&self, wanted: &str, with: &[String]) -> Result<Reply, DeskFailure> {
        let app = self.find(wanted).await?;
        let before = self.refresh().await?;
        let mut arguments = serde_json::Map::new();
        match (&app.launch_path, &app.bundle_id) {
            (_, Some(bundle)) if cfg!(target_os = "macos") => {
                arguments.insert("bundle_id".to_owned(), json!(bundle));
            }
            (_, Some(package)) if cfg!(windows) && package.contains('!') => {
                arguments.insert("aumid".to_owned(), json!(package));
            }
            (Some(path), _) if !cfg!(target_os = "macos") => {
                arguments.insert("launch_path".to_owned(), json!(path));
            }
            (Some(_) | None, _) => {
                arguments.insert("name".to_owned(), json!(app.name));
            }
        }
        if !with.is_empty() {
            let field = if cfg!(target_os = "macos") {
                "urls"
            } else {
                "additional_arguments"
            };
            arguments.insert(field.to_owned(), json!(with));
        }
        let (data, _) = self.ask("launch_app", Value::Object(arguments)).await?;
        let process = data.get("pid").and_then(Value::as_u64);
        let until = Instant::now() + LAUNCH;
        loop {
            let ids = self.refresh().await?;
            let fresh: Vec<WindowId> = ids
                .iter()
                .copied()
                .filter(|id| !before.contains(id))
                .collect();
            let owned: Vec<WindowId> = {
                let windows = unlocked(self.windows);
                ids.iter()
                    .copied()
                    .filter(|id| {
                        windows
                            .known
                            .get(id)
                            .is_some_and(|window| Some(window.process) == process)
                    })
                    .collect()
            };
            let late = Instant::now() >= until;
            let found = if fresh.is_empty() && late {
                owned
            } else {
                fresh
            };
            if !found.is_empty() || late {
                let text = if found.is_empty() {
                    format!(
                        "Started {}, but it has shown no window yet. Call windows in a moment.",
                        app.name
                    )
                } else {
                    format!(
                        "Opened {}.\n{}",
                        app.name,
                        unlocked(self.windows).list(&found, None)
                    )
                };
                return Ok(Reply::Seen {
                    text,
                    picture: None,
                });
            }
            sleep(POLL).await;
        }
    }

    async fn clipboard(&self, clipboard: &Clipboard) -> Result<Reply, DeskFailure> {
        let linux = self.pilot.system() == System::Linux;
        let on_linux = |failure: ClipboardFailure| refused(failure.to_string());
        let text = match clipboard {
            Clipboard::Read {} if linux => match self.copied().await.map_err(on_linux)? {
                Some(ClipboardItem::Text(text)) => {
                    format!("The clipboard holds this text:\n{}", text.as_str())
                }
                Some(ClipboardItem::Png(_)) | None => "The clipboard holds no text.".to_owned(),
            },
            Clipboard::Write { text } if linux => {
                self.copy(text).await.map_err(on_linux)?;
                "Copied to the clipboard.".to_owned()
            }
            Clipboard::Read {} => {
                let (data, _) = self
                    .ask("clipboard_read", json!({ "include_text": true }))
                    .await?;
                match data.get("text").and_then(Value::as_str) {
                    Some(text) => format!("The clipboard holds this text:\n{text}"),
                    None => "The clipboard holds no text.".to_owned(),
                }
            }
            Clipboard::Write { text } => {
                self.ask("clipboard_write", json!({ "text": text })).await?;
                "Copied to the clipboard.".to_owned()
            }
        };
        Ok(Reply::Seen {
            text,
            picture: None,
        })
    }

    async fn read_once(
        &self,
        view: &mut View,
        window: &Window,
        picture: bool,
    ) -> Result<Option<image::DynamicImage>, DeskFailure> {
        let patience = match view.pace {
            Pace::Untried | Pace::Hopeless => TREE_MS,
            Pace::Slow => SLOW_TREE_MS,
        };
        let image = self.read_within(view, window, picture, patience).await?;
        let cut = cut_short(view);
        match (view.pace, cut) {
            (Pace::Untried, true) => {
                view.pace = Pace::Slow;
                let image = self
                    .read_within(view, window, picture, SLOW_TREE_MS)
                    .await?;
                if cut_short(view) {
                    view.pace = Pace::Hopeless;
                }
                Ok(image)
            }
            (Pace::Slow, true) => {
                view.pace = Pace::Hopeless;
                Ok(image)
            }
            (Pace::Hopeless, false) => {
                view.pace = Pace::Untried;
                Ok(image)
            }
            (Pace::Untried | Pace::Slow, false) | (Pace::Hopeless, true) => Ok(image),
        }
    }

    async fn read_within(
        &self,
        view: &mut View,
        window: &Window,
        picture: bool,
        patience: u32,
    ) -> Result<Option<image::DynamicImage>, DeskFailure> {
        let picture = picture || self.pilot.system() == System::Linux;
        let (data, shot) = self
            .ask(
                "get_window_state",
                json!({
                    "pid": window.process,
                    "window_id": window.handle,
                    "tree_format": "elements",
                    "max_elements": TREE_ELEMENTS,
                    "max_depth": TREE_DEPTH,
                    "timeout_ms": patience,
                    "max_image_dimension": 0,
                    "include_screenshot": picture,
                }),
            )
            .await?;
        let raw: RawWindow = read("the window", data)?;
        view.outline = Some(Outline::read(raw, &mut view.refs));
        let image = match shot {
            Some(shot) => Some(
                tokio::task::spawn_blocking(move || decode(&shot))
                    .await
                    .expect("invariant: decoding a picture does not panic")?,
            ),
            None => None,
        };
        if let Some(image) = &image {
            view.size = Some((image.width(), image.height()));
        }
        Ok(image)
    }

    async fn observe(
        &self,
        view: &mut View,
        window: &Window,
        picture: bool,
    ) -> Result<Option<image::DynamicImage>, DeskFailure> {
        let mut lines = view
            .outline
            .as_ref()
            .map(|outline| outline.render(None, usize::MAX));
        let first = lines.is_none();
        for attempt in 1.. {
            let image = self.read_once(view, window, picture).await?;
            let outline = view
                .outline
                .as_ref()
                .expect("invariant: a window that was just read has an outline");
            let now = outline.render(None, usize::MAX);
            let settled = lines.as_ref() == Some(&now);
            let suspicious = view.pace != Pace::Hopeless
                && (outline.sparse()
                    || ((outline.web() || first) && !settled && attempt < SETTLES));
            if !suspicious || settled || attempt >= READS {
                return Ok(image);
            }
            lines = Some(now);
            sleep(REREAD).await;
        }
        unreachable!("invariant: reading a window ends after {READS} attempts")
    }

    async fn look(
        &self,
        view: &mut View,
        (id, window): (WindowId, &Window),
        glance: &Glance<'_>,
    ) -> Result<Reply, DeskFailure> {
        let before = view.outline.clone();
        let image = self.observe(view, window, glance.picture).await?;
        let outline = view
            .outline
            .as_ref()
            .expect("invariant: a window that was just read has an outline");
        let body = match (glance.detail, before) {
            (Detail::Changes, Some(before)) => report::changes(&outline.changes(&before)),
            (Detail::Changes | Detail::All, _) => outline.render(glance.query, glance.items),
        };
        let mut text = format!("{id} {}: {:?}\n{body}", window.app, window.title);
        if cfg!(target_os = "linux")
            && outline.sparse()
            && outline.coverage() != Coverage::OutOfTime
        {
            text.push_str("\nThis app may only share its content if it is started after you began using this computer. Ask the user before you close and reopen it, or use the picture.");
        } else {
            text.push_str(match outline.coverage() {
                Coverage::Whole => "",
                Coverage::OutOfTime => "\nContent is missing: the app answered too slowly to be read in full. Look again, or use the picture.",
                Coverage::Partial => "\nContent is missing: the app shared only part of it. Look again, or use the picture.",
            });
        }
        if outline.places() == Places::Withheld {
            text.push_str("\nPositions are unknown: this app reports the same place for all its elements. Refs still work for type, set and pressing buttons. To put the cursor in a field, scroll, drag, right click or reach something without a ref, use coordinates from the picture.");
        }
        let picture = picture(view, window, image, glance.area)?;
        if let Some(shown) = &picture {
            text = format!(
                "{text}\nPicture: {}x{}. Coordinates in act are pixels of this picture.",
                shown.picture.width, shown.picture.height
            );
        }
        Ok(Reply::Seen { text, picture })
    }

    async fn act(
        &self,
        view: &mut View,
        (id, window): (WindowId, &Window),
        steps: &[Step],
        with_picture: bool,
    ) -> Result<Reply, DeskFailure> {
        let before = view.outline.clone().ok_or_else(|| {
            refused(format!(
                "Look at {id} first, so the steps refer to what is there now."
            ))
        })?;
        let mut reports = Vec::with_capacity(steps.len());
        let mut after = Ground::Background;
        for (position, step) in steps.iter().enumerate() {
            if position > 0 {
                sleep(BETWEEN).await;
            }
            let report = self
                .step(view, window, step, after, next(&steps[position + 1..]))
                .await;
            let stop = report.stops();
            after = report.ground().unwrap_or(after);
            reports.push(report);
            if stop {
                break;
            }
        }
        let head = report::steps(steps, &reports);
        sleep(SETTLE).await;
        let reply = self
            .after(view, (id, window), &head, &before, with_picture)
            .await;
        if self.pilot.lent()
            && let Err(error) = self.announce().await
        {
            tracing::debug!(%error, "announce that the front goes back");
        }
        if let Err(error) = self.perform(Job::HandBack).await {
            tracing::info!(error = %diagnostics::chain(&error), "leave the front to whoever has it now");
        }
        reply
    }

    async fn after(
        &self,
        view: &mut View,
        (id, window): (WindowId, &Window),
        head: &str,
        before: &Outline,
        with_picture: bool,
    ) -> Result<Reply, DeskFailure> {
        let ids = match self.refresh().await {
            Ok(ids) => ids,
            Err(failure) => {
                return Ok(Reply::Seen {
                    text: format!("{head}\nThe window couldn't be read afterwards: {failure}"),
                    picture: None,
                });
            }
        };
        if !ids.contains(&id) {
            return Ok(Reply::Seen {
                text: format!(
                    "{head}\n{id} is closed now. Open windows:\n{}",
                    unlocked(self.windows).list(&ids, None)
                ),
                picture: None,
            });
        }
        let image = match self.observe(view, window, with_picture).await {
            Ok(image) => image,
            Err(failure) => {
                return Ok(Reply::Seen {
                    text: format!("{head}\nThe window couldn't be read afterwards: {failure}"),
                    picture: None,
                });
            }
        };
        let after = view
            .outline
            .as_ref()
            .expect("invariant: a window that was just read has an outline");
        let changes = report::changes(&after.changes(before));
        let others = {
            let windows = unlocked(self.windows);
            let same: Vec<WindowId> = ids
                .iter()
                .copied()
                .filter(|other| *other != id)
                .filter(|other| {
                    windows
                        .known
                        .get(other)
                        .is_some_and(|other| other.process == window.process)
                })
                .collect();
            if same.is_empty() {
                String::new()
            } else {
                format!(
                    "\nOther windows of this app:\n{}",
                    windows.list(&same, None)
                )
            }
        };
        Ok(Reply::Seen {
            text: format!("{head}\nNow in {id}:\n{changes}{others}"),
            picture: picture(view, window, image, None)?,
        })
    }

    async fn step(
        &self,
        view: &mut View,
        window: &Window,
        step: &Step,
        after: Ground,
        next: Next,
    ) -> StepReport {
        if let Step::Wait { text, gone, .. } = step {
            return self
                .wait(view, window, text.as_deref(), *gone, step.patience())
                .await;
        }
        for attempt in 0..2 {
            let act = match self.plan(view, window, step).await {
                Ok(act) => act,
                Err(failure) => return StepReport::Failed(failure.to_string()),
            };
            let done = match self.deliver(view, window, (act, after, next)).await {
                Ok(done) => done,
                Err(failure) => return StepReport::Failed(DeskFailure::from(failure).to_string()),
            };
            let (ground, effect) = (done.ground, done.effect);
            match done.outcome {
                Outcome::Done { .. } => {
                    let report = self.confirm(view, window, step, ground, effect).await;
                    return self.finish(view, window, step, next, report).await;
                }
                Outcome::Incomplete => {
                    return self
                        .confirm(view, window, step, ground, Effect::Unconfirmed)
                        .await
                        .or_incomplete();
                }
                Outcome::Protected => {
                    return StepReport::Failed(Protection::Prompt.reason().to_owned());
                }
                Outcome::NoSuchMenu(text) => {
                    return if let Step::Menu { path } = step {
                        self.walk(view, window, path, text).await
                    } else {
                        StepReport::Failed(text)
                    };
                }
                Outcome::NoDirectWay(text) => {
                    return if let Step::Set { on, value } = step {
                        self.replace(view, window, *on, value, text).await
                    } else {
                        StepReport::Failed(text)
                    };
                }
                Outcome::ByHand => {
                    unreachable!("invariant: delivering an action settles the ones done by hand")
                }
                Outcome::Refused(text) => {
                    let report = StepReport::Failed(text);
                    return self.finish(view, window, step, next, report).await;
                }
                Outcome::Stale if step.by_sight() => {
                    return StepReport::Failed(
                        "The window changed since the picture, so nothing was done. Look at it again."
                            .to_owned(),
                    );
                }
                Outcome::Stale if attempt == 0 => {
                    if let Err(failure) = self.read_once(view, window, step.uses_picture()).await {
                        return StepReport::Failed(failure.to_string());
                    }
                }
                Outcome::Stale => {}
            }
        }
        StepReport::Failed(
            "The window keeps changing, so nothing was done. Look at it again.".to_owned(),
        )
    }

    async fn finish(
        &self,
        view: &mut View,
        window: &Window,
        step: &Step,
        next: Next,
        report: StepReport,
    ) -> StepReport {
        let Step::Set { on, value } = step else {
            return report;
        };
        let Some(role) = view
            .outline
            .as_ref()
            .and_then(|outline| outline.find(*on))
            .map(|element| element.role.clone())
        else {
            return report;
        };
        match report {
            StepReport::Differs { .. }
            | StepReport::Done {
                effect: Effect::Unconfirmed,
                ..
            }
            | StepReport::Failed(_)
                if picks(&role) =>
            {
                self.choose(view, window, *on, value, report).await
            }
            StepReport::Differs { ref now, .. }
                if takes_text(&role) && value.starts_with(now.as_str()) =>
            {
                self.replace(view, window, *on, value, String::new()).await
            }
            StepReport::Done { .. } if next == Next::GoesToFocus && takes_text(&role) => {
                match self.press(view, window, *on, Next::GoesToFocus).await {
                    Ok(ground) => StepReport::Done {
                        ground,
                        effect: Effect::Confirmed,
                    },
                    Err(reason) => StepReport::Failed(format!(
                        "The text is set, but the cursor couldn't be put there: {reason}"
                    )),
                }
            }
            StepReport::Done { .. }
            | StepReport::Differs { .. }
            | StepReport::Incomplete { .. }
            | StepReport::Waited
            | StepReport::Failed(_) => report,
        }
    }

    async fn replace(
        &self,
        view: &mut View,
        window: &Window,
        field: Ref,
        value: &str,
        refusal: String,
    ) -> StepReport {
        let role = match element(view, field) {
            Ok(element) => element.role.clone(),
            Err(failure) => return StepReport::Failed(failure.to_string()),
        };
        if !takes_text(&role) {
            return self
                .choose(view, window, field, value, StepReport::Failed(refusal))
                .await;
        }
        if let Err(reason) = self.press(view, window, field, Next::GoesToFocus).await {
            return StepReport::Failed(reason);
        }
        let all = Chord::parse("mod+a").expect("invariant: mod+a is a chord");
        let write = if value.is_empty() {
            Act::Keys(Chord::parse("Backspace").expect("invariant: Backspace is a key"))
        } else {
            Act::Type {
                text: value.to_owned(),
                into: None,
            }
        };
        for act in [Act::Keys(all), write] {
            match self
                .deliver(view, window, (act, Ground::Foreground, Next::GoesToFocus))
                .await
            {
                Ok(done) => match done.outcome {
                    Outcome::Done { .. } => {}
                    Outcome::Protected => {
                        return StepReport::Failed(Protection::Prompt.reason().to_owned());
                    }
                    Outcome::Stale | Outcome::Incomplete | Outcome::ByHand => {
                        return StepReport::Failed(
                            "The window changed. Look at it again.".to_owned(),
                        );
                    }
                    Outcome::NoSuchMenu(text)
                    | Outcome::NoDirectWay(text)
                    | Outcome::Refused(text) => return StepReport::Failed(text),
                },
                Err(failure) => {
                    return StepReport::Failed(DeskFailure::from(failure).to_string());
                }
            }
        }
        let step = Step::Set {
            on: field,
            value: value.to_owned(),
        };
        self.confirm(view, window, &step, Ground::Foreground, Effect::Unconfirmed)
            .await
    }

    async fn press(
        &self,
        view: &mut View,
        window: &Window,
        id: Ref,
        next: Next,
    ) -> Result<Ground, String> {
        let aim = aim(view, Spot::Ref(id)).map_err(|failure| failure.to_string())?;
        self.press_at(view, window, aim, next)
            .await?
            .ok_or_else(|| "The window changed. Look at it again.".to_owned())
    }

    async fn pick(
        &self,
        view: &mut View,
        window: &Window,
        (option, name): (Ref, &str),
        before: &Outline,
    ) -> Result<Ground, String> {
        let known = aim(view, Spot::Ref(option)).map_err(|failure| failure.to_string())?;
        let swallows_a_press = self.pilot.system() == System::Macos
            && matches!(
                known,
                Aim::Element {
                    pressable: false,
                    ..
                }
            );
        if !swallows_a_press
            && let Some(ground) = self
                .press_at(view, window, known, Next::ChoosesFromIt)
                .await?
        {
            return Ok(ground);
        }
        self.read_once(view, window, true)
            .await
            .map_err(|failure| failure.to_string())?;
        let place = view.outline.as_ref().and_then(|outline| {
            let option = outline.find(outline.entry(name, before)?)?;
            Some(Aim::Pixel(option.area?.centre()))
        });
        let pressed = match place {
            Some(place) => {
                self.press_at(view, window, place, Next::ChoosesFromIt)
                    .await?
            }
            None => None,
        };
        pressed.ok_or_else(|| "The list closed before anything was chosen.".to_owned())
    }

    async fn press_at(
        &self,
        view: &mut View,
        window: &Window,
        aim: Aim,
        next: Next,
    ) -> Result<Option<Ground>, String> {
        let act = Act::Click {
            aim,
            button: Button::Left,
            count: 1,
        };
        let done = self
            .deliver(view, window, (act, Ground::Background, next))
            .await
            .map_err(|failure| DeskFailure::from(failure).to_string())?;
        match done.outcome {
            Outcome::Done { .. } => Ok(Some(done.ground)),
            Outcome::Stale => Ok(None),
            Outcome::Protected => Err(Protection::Prompt.reason().to_owned()),
            Outcome::Incomplete => Err("The window changed. Look at it again.".to_owned()),
            Outcome::NoSuchMenu(text) | Outcome::NoDirectWay(text) | Outcome::Refused(text) => {
                Err(text)
            }
            Outcome::ByHand => {
                unreachable!("invariant: delivering an action settles the ones done by hand")
            }
        }
    }

    async fn entry(
        &self,
        view: &mut View,
        window: &Window,
        name: &str,
        before: &Outline,
    ) -> Option<Ref> {
        for _ in 0..CHECKS {
            if let Err(error) = self.read_once(view, window, false).await {
                tracing::debug!(error = %diagnostics::chain(&error), "look for an entry of an open list");
            } else if let Some(entry) = view
                .outline
                .as_ref()
                .and_then(|outline| outline.entry(name, before))
            {
                return Some(entry);
            }
            sleep(POLL).await;
        }
        None
    }

    async fn close_list(&self, view: &mut View, window: &Window) {
        let escape = Chord::parse("Escape").expect("invariant: Escape is a key");
        let press = (Act::Keys(escape), Ground::Foreground, Next::Anything);
        if let Err(error) = self.deliver(view, window, press).await {
            tracing::info!(error = %diagnostics::chain(&error), "close a list that held no such entry");
        }
    }

    async fn settle_on(
        &self,
        view: &mut View,
        window: &Window,
        option: Ref,
        before: &Outline,
    ) -> Result<(), String> {
        if self.pilot.system() != System::Linux {
            return Ok(());
        }
        sleep(POLL).await;
        self.read_once(view, window, false)
            .await
            .map_err(|failure| failure.to_string())?;
        let Some(outline) = &view.outline else {
            return Ok(());
        };
        let act = match (outline.open_list(before), outline.find(option)) {
            (None, _) => return Ok(()),
            (
                Some(list),
                Some(Element {
                    area: Some(area), ..
                }),
            ) if list.holds(area.centre()) => Act::Click {
                aim: Aim::Pixel(area.centre()),
                button: Button::Left,
                count: 1,
            },
            (Some(_), _) => Act::Keys(Chord::parse("Enter").expect("invariant: Enter is a key")),
        };
        self.deliver(view, window, (act, Ground::Foreground, Next::Anything))
            .await
            .map_err(|failure| DeskFailure::from(failure).to_string())
            .and_then(|done| match done.outcome {
                Outcome::Done { .. } => Ok(()),
                Outcome::Protected => Err(Protection::Prompt.reason().to_owned()),
                Outcome::Stale | Outcome::Incomplete => {
                    Err("The window changed. Look at it again.".to_owned())
                }
                Outcome::NoSuchMenu(text) | Outcome::NoDirectWay(text) | Outcome::Refused(text) => {
                    Err(text)
                }
                Outcome::ByHand => {
                    unreachable!("invariant: delivering an action settles the ones done by hand")
                }
            })
    }

    async fn choose(
        &self,
        view: &mut View,
        window: &Window,
        field: Ref,
        value: &str,
        unchosen: StepReport,
    ) -> StepReport {
        let Some(before) = view.outline.clone() else {
            return unchosen;
        };
        if let Err(reason) = self.press(view, window, field, Next::ChoosesFromIt).await {
            return StepReport::Failed(reason);
        }
        let Some(option) = self.entry(view, window, value, &before).await else {
            self.close_list(view, window).await;
            return unchosen;
        };
        let ground = match self.pick(view, window, (option, value), &before).await {
            Ok(ground) => ground,
            Err(reason) => return StepReport::Failed(reason),
        };
        if let Err(reason) = self.settle_on(view, window, option, &before).await {
            return StepReport::Failed(reason);
        }
        let step = Step::Set {
            on: field,
            value: value.to_owned(),
        };
        let report = self
            .confirm(view, window, &step, ground, Effect::Unconfirmed)
            .await;
        if view
            .outline
            .as_ref()
            .is_some_and(|outline| outline.open_list(&before).is_some())
        {
            self.close_list(view, window).await;
        }
        report
    }

    async fn walk(
        &self,
        view: &mut View,
        window: &Window,
        path: &[String],
        refusal: String,
    ) -> StepReport {
        let mut ground = Ground::Foreground;
        let Some(closed) = view.outline.clone() else {
            return StepReport::Failed(refusal);
        };
        if let Err(failure) = self.read_once(view, window, false).await {
            return StepReport::Failed(failure.to_string());
        }
        let open = path
            .iter()
            .rposition(|name| {
                view.outline.as_ref().is_some_and(|outline| {
                    outline
                        .entry(name, &closed)
                        .is_some_and(|entry| closed.find(entry).is_none())
                })
            })
            .unwrap_or(0);
        let mut above: Option<&String> = open.checked_sub(1).map(|last| &path[last]);
        let mut opener: Option<Ref> = None;
        let mut before = closed;
        for name in &path[open..] {
            let entry = match above {
                None => before.entry(name, &before),
                Some(_) => match (self.entry(view, window, name, &before).await, opener) {
                    (None, Some(opener)) if closed_again(view, &before) => {
                        if let Err(reason) =
                            self.press(view, window, opener, Next::ChoosesFromIt).await
                        {
                            return StepReport::Failed(reason);
                        }
                        self.entry(view, window, name, &before).await
                    }
                    (entry, _) => entry,
                },
            };
            let Some(entry) = entry else {
                let Some(above) = above else {
                    return StepReport::Failed(refusal);
                };
                let there = view
                    .outline
                    .as_ref()
                    .map(|outline| outline.entries_since(&before).join(", "))
                    .filter(|there| !there.is_empty())
                    .map_or_else(String::new, |there| format!("; it holds {there}"));
                self.close_list(view, window).await;
                return StepReport::Failed(format!("{above} has no {name}{there}"));
            };
            if let Some(outline) = view.outline.clone() {
                before = outline;
            }
            if above.is_some() && self.pilot.system() == System::Linux {
                sleep(MENU_REST).await;
            }
            ground = match self.press(view, window, entry, Next::ChoosesFromIt).await {
                Ok(ground) => ground,
                Err(reason) => return StepReport::Failed(reason),
            };
            above = Some(name);
            opener = Some(entry);
        }
        StepReport::Done {
            ground,
            effect: Effect::Unconfirmed,
        }
    }

    async fn plan(
        &self,
        view: &mut View,
        window: &Window,
        step: &Step,
    ) -> Result<Act, DeskFailure> {
        let sighted = step.uses_picture() && view.frame.is_none();
        if sighted || scrolls_blindly(view, step) {
            let image = self.read_once(view, window, true).await?;
            view.frame = view
                .frame
                .or_else(|| image.map(|image| Frame::whole(image.width(), image.height())));
        }
        Ok(match step {
            Step::Click { on, button, count } => Act::Click {
                aim: aim(view, *on)?,
                button: *button,
                count: *count,
            },
            Step::Type { text, on } => Act::Type {
                text: text.clone(),
                into: on.map(|on| aim(view, Spot::Ref(on))).transpose()?,
            },
            Step::Set { on, value } => Act::Set {
                token: element(view, *on)?.token.clone(),
                value: value.clone(),
            },
            Step::Keys { keys } => Act::Keys(Chord::parse(keys).map_err(refused)?),
            Step::Scroll {
                on,
                direction,
                amount,
            } => Act::Scroll {
                aim: aim(view, *on)?,
                within: match on {
                    Spot::Ref(id) => element(view, *id)?.scroller.clone(),
                    Spot::At(_) => None,
                },
                direction: *direction,
                amount: *amount,
            },
            Step::Drag { from, to } => Act::Drag {
                from: place(view, *from)?,
                to: place(view, *to)?,
            },
            Step::Menu { path } => Act::Menu(path.clone()),
            Step::Wait { .. } => {
                unreachable!("invariant: waiting never reaches the app")
            }
        })
    }

    async fn confirm(
        &self,
        view: &mut View,
        window: &Window,
        step: &Step,
        ground: Ground,
        effect: Effect,
    ) -> StepReport {
        let (field, wanted, exact) = match step {
            Step::Type { text, on: Some(on) } => (*on, text, false),
            Step::Set { on, value } => (*on, value, true),
            Step::Click { .. }
            | Step::Type { on: None, .. }
            | Step::Keys { .. }
            | Step::Scroll { .. }
            | Step::Drag { .. }
            | Step::Menu { .. }
            | Step::Wait { .. } => return StepReport::Done { ground, effect },
        };
        if effect == Effect::Confirmed {
            return StepReport::Done { ground, effect };
        }
        let mut last = Checked::Unreadable;
        for _ in 0..CHECKS {
            sleep(POLL).await;
            if let Err(error) = self.read_once(view, window, false).await {
                tracing::debug!(error = %diagnostics::chain(&error), "check a field after changing it");
                continue;
            }
            last = check(view, field, wanted, exact);
            if matches!(last, Checked::Holds) {
                break;
            }
        }
        match last {
            Checked::Holds => StepReport::Done {
                ground,
                effect: Effect::Confirmed,
            },
            Checked::Unreadable => StepReport::Done {
                ground,
                effect: Effect::Unconfirmed,
            },
            Checked::Differs(now) => StepReport::Differs { ground, now },
        }
    }

    async fn wait(
        &self,
        view: &mut View,
        window: &Window,
        text: Option<&str>,
        gone: bool,
        patience: Duration,
    ) -> StepReport {
        let Some(text) = text else {
            sleep(patience).await;
            return StepReport::Waited;
        };
        let until = Instant::now() + patience;
        loop {
            if let Err(failure) = self.read_once(view, window, false).await {
                return StepReport::Failed(failure.to_string());
            }
            let there = view
                .outline
                .as_ref()
                .is_some_and(|outline| outline.mentions(text));
            if there != gone {
                return StepReport::Waited;
            }
            if Instant::now() >= until {
                return StepReport::Failed(if gone {
                    format!("{text:?} is still there after {} s.", patience.as_secs())
                } else {
                    format!("{text:?} didn't appear within {} s.", patience.as_secs())
                });
            }
            sleep(POLL).await;
        }
    }
}

fn picture(
    view: &mut View,
    window: &Window,
    image: Option<image::DynamicImage>,
    area: Option<Area>,
) -> Result<Option<Shown>, DeskFailure> {
    let Some(image) = image else {
        return Ok(None);
    };
    let base = view
        .frame
        .unwrap_or_else(|| Frame::whole(image.width(), image.height()));
    let (frame, picture) = show(&image, area.map(|area| (base, area)))?;
    view.frame = Some(frame);
    Ok(Some(Shown {
        caption: if window.title.trim().is_empty() {
            window.app.clone()
        } else {
            window.title.clone()
        },
        picture,
    }))
}

fn next(rest: &[Step]) -> Next {
    match rest.iter().find(|step| !matches!(step, Step::Wait { .. })) {
        Some(Step::Keys { .. } | Step::Type { on: None, .. }) => Next::GoesToFocus,
        Some(
            Step::Click { .. }
            | Step::Type { on: Some(_), .. }
            | Step::Set { .. }
            | Step::Scroll { .. }
            | Step::Drag { .. }
            | Step::Menu { .. }
            | Step::Wait { .. },
        )
        | None => Next::Anything,
    }
}

fn scrolls_blindly(view: &View, step: &Step) -> bool {
    let Step::Scroll {
        on: Spot::Ref(on), ..
    } = step
    else {
        return false;
    };
    view.outline.as_ref().is_some_and(|outline| {
        outline.places() == Places::Known
            && outline
                .find(*on)
                .is_some_and(|element| element.area.is_none() && element.scroller.is_none())
    })
}

fn target(view: &View, window: &Window) -> Target {
    Target {
        process: window.process,
        window: window.handle,
        drawn: if view.outline.as_ref().is_some_and(Outline::web) {
            Drawn::Web
        } else {
            Drawn::Native
        },
    }
}

fn cut_short(view: &View) -> bool {
    view.outline
        .as_ref()
        .is_some_and(|outline| outline.coverage() == Coverage::OutOfTime)
}

fn picks(role: &str) -> bool {
    role.contains("combo") || matches!(role, "menu button" | "pop up button")
}

fn takes_text(role: &str) -> bool {
    role.contains("edit") || role.contains("text") || role.contains("entry")
}

fn element(view: &View, id: Ref) -> Result<&Element, DeskFailure> {
    let element = view
        .outline
        .as_ref()
        .and_then(|outline| outline.find(id))
        .ok_or_else(|| {
            refused(format!(
                "{id} isn't in this window anymore. Look again for current refs."
            ))
        })?;
    if element.token.is_empty() && element.area.is_none() {
        return Err(refused(format!("{id} can be read but not used.")));
    }
    if !element.enabled {
        return Err(refused(format!(
            "{} [{id}] is disabled.",
            element.describe()
        )));
    }
    Ok(element)
}

fn aim(view: &View, spot: Spot) -> Result<Aim, DeskFailure> {
    match spot {
        Spot::Ref(id) => element(view, id).map(|element| match element.area {
            Some(area) if element.token.is_empty() => Aim::Pixel(area.centre()),
            Some(_) | None => Aim::Element {
                token: element.token.clone(),
                pressable: element.pressable,
                at: match (element.area, view.outline.as_ref().map(Outline::places)) {
                    (Some(area), _) => Whereabouts::Centre(area.centre()),
                    (None, Some(Places::Withheld)) => Whereabouts::Misreported,
                    (None, Some(Places::Known) | None) => Whereabouts::Unknown,
                },
            },
        }),
        Spot::At(at) => native(view, at).map(Aim::Pixel),
    }
}

fn native(view: &View, at: Point) -> Result<Point, DeskFailure> {
    view.frame
        .ok_or_else(|| refused("Look with a screenshot first, so coordinates mean something."))?
        .native(at)
        .ok_or_else(|| {
            refused(format!(
                "{}, {} is outside the last picture of this window.",
                at.x, at.y
            ))
        })
}

fn closed_again(view: &View, before: &Outline) -> bool {
    view.outline
        .as_ref()
        .is_some_and(|outline| outline.entries_since(before).is_empty())
}

fn place(view: &View, spot: Spot) -> Result<Point, DeskFailure> {
    match spot {
        Spot::At(at) => native(view, at),
        Spot::Ref(id) => element(view, id)?
            .area
            .map(Area::centre)
            .ok_or_else(|| refused(format!("{id} has no place on screen. Use coordinates."))),
    }
}

fn check(view: &View, field: Ref, wanted: &str, exact: bool) -> Checked {
    let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    match view
        .outline
        .as_ref()
        .and_then(|outline| outline.find(field))
        .map(|element| &element.content)
    {
        Some(Some(Content::Text(now))) => {
            let (now, wanted) = (flat(now), flat(wanted));
            let holds = if exact {
                now == wanted
            } else {
                now.contains(&wanted)
            };
            if holds {
                Checked::Holds
            } else {
                Checked::Differs(now)
            }
        }
        Some(Some(Content::Hidden) | None) | None => Checked::Unreadable,
    }
}

impl<B: Backend, S: Source> Run for Desk<B, S> {
    fn installed(&self) -> bool {
        installed(&self.0.facts.borrow())
    }

    fn installed_differs(&self, from: bool) -> BoxFuture<'_, ()> {
        let mut facts = self.0.facts.clone();
        async move {
            let differs = facts
                .wait_for(|facts| installed(facts) != from)
                .await
                .map(drop);
            if let Err(error) = differs {
                tracing::debug!(%error, "stop watching for the desktop service");
                std::future::pending::<()>().await;
            }
        }
        .boxed()
    }

    fn run<'a>(
        &'a self,
        origin: Origin,
        thread: &'a ThreadId,
        name: &'a str,
        command: &'a Command,
    ) -> BoxFuture<'a, Result<Reply, DeskFailure>> {
        self.0.serve(origin, thread, name, command).boxed()
    }
}

pub(crate) fn bytes(picture: &Picture) -> Result<Vec<u8>, base64::DecodeError> {
    STANDARD.decode(&picture.data)
}

#[cfg(test)]
#[path = "../tests/desk.rs"]
mod tests;
