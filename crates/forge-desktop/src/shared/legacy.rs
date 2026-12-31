use super::{
    hub::{Hub, Viewer},
    keys::from_mac,
    link::Backend,
};
use artisan_api::{
    DeviceId,
    desktop::{
        self as old, ClipboardError, Failure,
        shared::{
            At, Button, ButtonChange, CaptureFailure, ClipboardCommand, ClipboardContent,
            ClipboardFailure, ClipboardText, Codecs, Command, Content, ControlCommand, DisplayId,
            EntryFailure, Envelope, Event, InputFailure, KeyChange, Modifiers, Notice, Obstacle,
            PROTOCOL, Permission, Refusal, Reply, Request, SessionToken, TypedText, Update, Watch,
            Wheel,
        },
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    collections::BTreeMap,
    num::{NonZeroU8, NonZeroU32},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::Mutex,
    time::{Instant, timeout},
};

const IDLE: Duration = Duration::from_secs(15);
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
const SIGHT: Duration = Duration::from_secs(5);

struct Seen {
    device: DeviceId,
    token: SessionToken,
    picture: Option<artisan_api::desktop::shared::PictureId>,
    extent: (u32, u32),
    pointer: Pointer,
    active: Instant,
}

#[derive(Clone, Copy, Default)]
struct Pointer {
    x: u32,
    y: u32,
    pressed: Option<Pressed>,
}

#[derive(Clone, Copy)]
struct Pressed {
    button: Button,
    x: u32,
    y: u32,
    at: Instant,
    clicks: NonZeroU8,
}

impl Pointer {
    fn press(&mut self, button: Button) -> NonZeroU8 {
        let now = Instant::now();
        let clicks = self
            .pressed
            .filter(|last| {
                last.button == button
                    && now.saturating_duration_since(last.at) < DOUBLE_CLICK
                    && last.x.abs_diff(self.x) <= 4
                    && last.y.abs_diff(self.y) <= 4
            })
            .map_or(NonZeroU8::MIN, |last| last.clicks.saturating_add(1));
        self.pressed = Some(Pressed {
            button,
            x: self.x,
            y: self.y,
            at: now,
            clicks,
        });
        clicks
    }
}

pub struct Legacy<B> {
    hub: Arc<Hub<B>>,
    sessions: Mutex<BTreeMap<String, Seen>>,
}

impl<B> std::fmt::Debug for Legacy<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Legacy").finish_non_exhaustive()
    }
}

fn input(event: old::Input, display: DisplayId, pointer: &mut Pointer) -> Result<Command, Failure> {
    if let old::Input::Move { x, y } | old::Input::Click { x, y, .. } = &event {
        (pointer.x, pointer.y) = (*x, *y);
    }
    let at = At {
        display,
        x: pointer.x,
        y: pointer.y,
    };
    let event = match event {
        old::Input::ReadClipboard => return Ok(Command::Clipboard(ClipboardCommand::Read)),
        old::Input::WriteClipboard { text } => {
            let text = ClipboardText::try_from(text).map_err(|error| {
                tracing::info!(%error, "read clipboard text from an older viewer");
                Failure::Input
            })?;
            return Ok(Command::Clipboard(ClipboardCommand::Write(
                ClipboardContent::Text(text),
            )));
        }
        old::Input::Text { text } => Event::Text(TypedText::try_from(text).map_err(invalid)?),
        old::Input::Key { code, flags, down } => Event::Key {
            key: from_mac(code).ok_or(Failure::Input)?,
            change: if down { KeyChange::Down } else { KeyChange::Up },
            modifiers: Modifiers::try_from(flags).map_err(invalid)?,
        },
        old::Input::Move { .. } => Event::Move { at },
        old::Input::Click { button, down, .. } => {
            let button = match button {
                old::Button::Left => Button::Left,
                old::Button::Right => Button::Right,
                old::Button::Middle => Button::Middle,
            };
            Event::Button {
                at,
                button,
                change: if down {
                    ButtonChange::Down {
                        clicks: pointer.press(button),
                    }
                } else {
                    ButtonChange::Up
                },
                modifiers: Modifiers::NONE,
            }
        }
        old::Input::Wheel { x, y } => Event::Wheel {
            at,
            by: Wheel::Pixels { x, y },
            modifiers: Modifiers::NONE,
        },
        old::Input::Reset => Event::ReleaseAll,
    };
    Ok(Command::Input(vec![event]))
}

fn invalid(error: artisan_api::desktop::shared::InvalidEvent) -> Failure {
    tracing::info!(%error, "read input from an older viewer");
    Failure::Input
}

const fn refused(refusal: &Refusal) -> Failure {
    match refusal {
        Refusal::Version { .. } | Refusal::Malformed => Failure::Unsupported,
        Refusal::Entry(entry) => match entry {
            EntryFailure::PlanRequired => Failure::PlusRequired,
            EntryFailure::ServiceMissing | EntryFailure::ServiceOutdated => Failure::Disabled,
            EntryFailure::PermissionMissing(_) => Failure::Permissions,
            EntryFailure::Declined => Failure::Declined,
            EntryFailure::ApprovalExpired => Failure::ApprovalExpired,
            EntryFailure::AnotherAccount | EntryFailure::HelperFailed => {
                Failure::DesktopUnavailable
            }
            EntryFailure::OnWindows { .. } => Failure::Unsupported,
        },
        Refusal::Expired => Failure::Expired,
        Refusal::ApproverLeft | Refusal::Stopped => Failure::Declined,
    }
}

#[derive(Clone, Copy)]
enum Progress {
    NothingShown,
    Showing,
}

const fn blocked(obstacle: Obstacle, progress: Progress) -> Option<Failure> {
    match (obstacle, progress) {
        (Obstacle::Permission(Permission::DesktopPortal), _) => Some(Failure::Declined),
        (Obstacle::Permission(_), _) => Some(Failure::Permissions),
        (Obstacle::SystemForbids | Obstacle::AnotherAccount, Progress::NothingShown) => {
            Some(Failure::DesktopUnavailable)
        }
        (Obstacle::SystemForbids | Obstacle::AnotherAccount, Progress::Showing)
        | (Obstacle::DisplayAsleep, _) => None,
    }
}

fn noticed(notice: Notice, progress: Progress) -> Option<old::Reply> {
    match notice {
        Notice::Clipboard(failure) => Some(old::Reply::ClipboardFailed(match failure {
            ClipboardFailure::NotHolding | ClipboardFailure::Denied => ClipboardError::Denied,
            ClipboardFailure::Unavailable => ClipboardError::Unsupported,
            ClipboardFailure::Empty => ClipboardError::Empty,
            ClipboardFailure::TooLarge => ClipboardError::TooLarge,
            ClipboardFailure::Failed => ClipboardError::Unavailable,
        })),
        Notice::Capture(CaptureFailure::Failed) => Some(old::Reply::Failed(Failure::Capture)),
        Notice::Input(InputFailure::Failed) => Some(old::Reply::Failed(Failure::Input)),
        Notice::Capture(CaptureFailure::Blocked(obstacle)) => {
            blocked(obstacle, progress).map(old::Reply::Failed)
        }
        Notice::Capture(CaptureFailure::DisplayGone { .. })
        | Notice::Input(
            InputFailure::NotHolding
            | InputFailure::Blocked(_)
            | InputFailure::Untypable
            | InputFailure::Unsupported,
        )
        | Notice::Control(_)
        | Notice::ControlDeclined => None,
    }
}

fn frame(update: &Update, reply: &Envelope<Reply>, last: (u32, u32)) -> old::Reply {
    let clipboard = match &update.clipboard {
        Some(ClipboardContent::Text(text)) if text.as_str().len() > 65_536 => {
            return old::Reply::ClipboardFailed(ClipboardError::TooLarge);
        }
        Some(ClipboardContent::Text(text)) => Some(text.as_str().to_owned()),
        Some(ClipboardContent::Png(_)) => {
            return old::Reply::ClipboardFailed(ClipboardError::Empty);
        }
        None => None,
    };
    let (width, height) = update.picture.as_ref().map_or(last, |picture| {
        (picture.extent.width, picture.extent.height)
    });
    let mut frame = old::Frame {
        clipboard,
        copies: Vec::new(),
        width,
        height,
        tiles: Vec::new(),
    };
    if let Some(picture) = &update.picture {
        let Content::Tiles { copies, tiles } = &picture.content else {
            unreachable!("invariant: older viewers are only sent tiles");
        };
        frame.copies = copies
            .iter()
            .map(|copy| old::CopyRows {
                x: copy.x,
                y: copy.y,
                source: copy.source,
                width: copy.width,
                height: copy.height,
            })
            .collect();
        frame.tiles = tiles
            .iter()
            .map(|tile| old::Tile {
                x: tile.x,
                y: tile.y,
                pixels: STANDARD.encode(
                    reply
                        .bytes(tile.bytes)
                        .expect("invariant: every tile has its bytes"),
                ),
            })
            .collect();
    }
    old::Reply::Frame(frame)
}

impl<B: Backend> Legacy<B> {
    pub fn new(hub: Arc<Hub<B>>) -> Self {
        Self {
            hub,
            sessions: Mutex::default(),
        }
    }

    pub async fn serve(&self, device: &DeviceId, request: old::Request) -> old::Reply {
        match self.answer(device, request).await {
            Ok(reply) => reply,
            Err(failure) => old::Reply::Failed(failure),
        }
    }

    async fn ask(&self, device: &DeviceId, request: Request) -> Result<Envelope<Reply>, Failure> {
        let viewer = Viewer {
            device: device.clone(),
        };
        self.hub
            .reply(&viewer, Envelope::new(request))
            .await
            .map_err(|refusal| refused(&refusal))
    }

    async fn answer(
        &self,
        device: &DeviceId,
        request: old::Request,
    ) -> Result<old::Reply, Failure> {
        match request {
            old::Request::Open => self.open(device).await,
            old::Request::Close { session } => {
                let seen = self.take(device, &session).await?;
                self.ask(
                    device,
                    Request::Close {
                        session: seen.token,
                    },
                )
                .await?;
                Ok(old::Reply::Closed)
            }
            old::Request::Update {
                session,
                sequence,
                poll,
            } => {
                let seen = self.take(device, &session).await?;
                self.update(device, session, sequence, poll, seen).await
            }
        }
    }

    async fn take(&self, device: &DeviceId, session: &str) -> Result<Seen, Failure> {
        let mut sessions = self.sessions.lock().await;
        if sessions
            .get(session)
            .is_none_or(|seen| seen.device != *device)
        {
            return Err(Failure::Expired);
        }
        sessions.remove(session).ok_or(Failure::Expired)
    }

    async fn open(&self, device: &DeviceId) -> Result<old::Reply, Failure> {
        let (_, version) = <(u16, u16)>::from(PROTOCOL);
        let version = PROTOCOL
            .agree(
                (version, version)
                    .try_into()
                    .expect("invariant: one version is a valid range"),
            )
            .expect("invariant: Forge supports its newest desktop protocol");
        let opened = self
            .ask(
                device,
                Request::Open {
                    version,
                    name: "Artisan Editor".to_owned(),
                },
            )
            .await?;
        let Reply::Opened { session: token } = opened.message else {
            unreachable!("invariant: opening a desktop answers with its session");
        };
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(|error| {
            tracing::error!(%device, %error, "issue a desktop session");
            Failure::Capture
        })?;
        let session = hex::encode(random);
        let now = Instant::now();
        let mut sessions = self.sessions.lock().await;
        sessions.retain(|_, seen| now.saturating_duration_since(seen.active) < IDLE);
        sessions.insert(
            session.clone(),
            Seen {
                device: device.clone(),
                token,
                picture: None,
                extent: (0, 0),
                pointer: Pointer::default(),
                active: now,
            },
        );
        drop(sessions);
        Ok(old::Reply::Opened(session))
    }

    async fn update(
        &self,
        device: &DeviceId,
        session: String,
        sequence: u64,
        poll: old::Poll,
        mut seen: Seen,
    ) -> Result<old::Reply, Failure> {
        let mut facts = self.hub.subscribe();
        let display = match timeout(SIGHT, facts.wait_for(|facts| facts.displays.is_some())).await {
            Ok(Ok(facts)) => facts
                .displays
                .as_ref()
                .expect("invariant: the desktop facts have displays")
                .primary()
                .clone(),
            Ok(Err(error)) => {
                tracing::warn!(%device, %error, "the desktop ended before an older viewer saw it");
                return Err(Failure::DesktopUnavailable);
            }
            Err(error) => {
                tracing::info!(%device, %error, "no display for an older viewer");
                return Err(Failure::DesktopUnavailable);
            }
        };
        if seen.extent == (0, 0) {
            seen.extent = (display.pixels.width, display.pixels.height);
        }
        let first = seen.picture.is_none();
        let mut commands = Vec::new();
        if first {
            commands.push(Command::Control(ControlCommand::Take));
        } else {
            for event in poll.events {
                commands.push(input(event, display.id, &mut seen.pointer)?);
            }
        }
        let reply = self
            .ask(
                device,
                Request::Exchange {
                    session: seen.token.clone(),
                    sequence,
                    commands,
                    watch: if poll.capture || first {
                        Watch::Display {
                            display: display.id,
                            quality: poll.quality,
                            mbps: poll.mbps.and_then(NonZeroU32::new),
                            codecs: Codecs::default(),
                            shown: seen.picture,
                        }
                    } else {
                        Watch::Paused
                    },
                },
            )
            .await?;
        let answer = match &reply.message {
            Reply::AwaitingApproval { .. } => old::Reply::AwaitingApproval,
            Reply::Update(update) => {
                let progress = if seen.picture.is_some() || update.picture.is_some() {
                    Progress::Showing
                } else {
                    Progress::NothingShown
                };
                let answer = update
                    .notices
                    .iter()
                    .copied()
                    .find_map(|notice| noticed(notice, progress))
                    .unwrap_or_else(|| frame(update, &reply, seen.extent));
                if matches!(answer, old::Reply::Frame(_))
                    && let Some(picture) = &update.picture
                {
                    seen.picture = Some(picture.id);
                    seen.extent = (picture.extent.width, picture.extent.height);
                }
                answer
            }
            Reply::Welcome { .. } | Reply::Opened { .. } | Reply::Closed | Reply::Refused(_) => {
                unreachable!("invariant: a desktop exchange answers with an update")
            }
        };
        if !matches!(answer, old::Reply::Failed(_)) {
            seen.active = Instant::now();
            self.sessions.lock().await.insert(session, seen);
        }
        Ok(answer)
    }
}
