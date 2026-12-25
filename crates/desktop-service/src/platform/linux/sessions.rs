use super::{
    environment,
    lockers::{self, Screensaver},
    login::{self, CONSOLE, Graphics, LoginError},
};
use crate::ipc::{Account, ScreenSession, Seat, SessionId, SessionScene};
use futures::{FutureExt as _, StreamExt as _};
use std::time::{Duration, Instant};
use zbus::{
    MatchRule, MessageStream,
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const LOGIN: &str = "org.freedesktop.login1";
const SEAT: &str = "/org/freedesktop/login1/seat/seat0";
const LOOK_AGAIN: Duration = Duration::from_secs(1);
const HANDOVER: Duration = Duration::from_secs(4);
const DISPLAY_START: Duration = Duration::from_secs(12);
const TEXT_START: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("connect to the system bus")]
    Bus(#[source] Box<zbus::Error>),
    #[error("follow the login service")]
    Follow(#[source] Box<zbus::Error>),
    #[error("ask the login service for {property} of {object}")]
    Property {
        object: String,
        property: &'static str,
        #[source]
        source: Box<zbus::Error>,
    },
    #[error("understand {property} of {object}")]
    Shape {
        object: String,
        property: &'static str,
        #[source]
        source: Box<zbus::zvariant::Error>,
    },
}

#[derive(Debug, thiserror::Error)]
enum DisplayError {
    #[error("read the session")]
    Login(#[from] LoginError),
    #[error("list the programs of the session")]
    Programs(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Facts {
    pub(super) id: String,
    pub(super) user: u32,
    pub(super) class: String,
    pub(super) state: String,
    pub(super) lock_hint: bool,
}

fn signs_in(class: &str) -> bool {
    matches!(class, "greeter" | "lock-screen")
}

pub(super) fn seat(facts: Option<&Facts>, covered: bool, empty_for: Duration) -> Seat {
    let Some(facts) = facts else {
        return if empty_for < HANDOVER {
            Seat::Changing
        } else {
            Seat::Showing(ScreenSession {
                id: SessionId::new(CONSOLE),
                scene: SessionScene::SignIn,
            })
        };
    };
    if facts.state == "closing" {
        return Seat::Changing;
    }
    let account = Account::new(facts.user.to_string());
    let scene = if signs_in(&facts.class) {
        SessionScene::SignIn
    } else if facts.lock_hint || covered {
        SessionScene::Locked { account }
    } else {
        SessionScene::Active { account }
    };
    Seat::Showing(ScreenSession {
        id: SessionId::new(&facts.id),
        scene,
    })
}

struct Watch {
    bus: zbus::Connection,
    signals: MessageStream,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Display {
    Awaited,
    Assumed,
    Found,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sighting {
    Shown,
    Missing,
    MissingTooLong,
}

pub(super) const fn follow(display: Display, sighting: Sighting) -> (Display, bool) {
    match (display, sighting) {
        (Display::Found, Sighting::Shown | Sighting::Missing | Sighting::MissingTooLong)
        | (Display::Awaited, Sighting::Shown) => (Display::Found, true),
        (Display::Awaited, Sighting::Missing) => (Display::Awaited, false),
        (Display::Awaited, Sighting::MissingTooLong)
        | (Display::Assumed, Sighting::Missing | Sighting::MissingTooLong) => {
            (Display::Assumed, true)
        }
        (Display::Assumed, Sighting::Shown) => (Display::Found, false),
    }
}

#[derive(Clone, Debug)]
struct Arrival {
    session: SessionId,
    since: Instant,
    display: Display,
}

#[derive(Debug, Default)]
pub struct Sessions {
    arrival: Option<Arrival>,
    watch: Option<Watch>,
    last: Option<Seat>,
    empty_since: Option<Instant>,
    screensaver: Option<Screensaver>,
}

async fn property<T>(
    bus: &zbus::Connection,
    object: &str,
    interface: &str,
    name: &'static str,
) -> Result<T, SessionError>
where
    T: TryFrom<OwnedValue, Error = zbus::zvariant::Error>,
{
    let failed = |source| SessionError::Property {
        object: object.to_owned(),
        property: name,
        source: Box::new(source),
    };
    let reply = bus
        .call_method(
            Some(LOGIN),
            object,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(interface, name),
        )
        .await
        .map_err(failed)?;
    let value: OwnedValue = reply.body().deserialize().map_err(failed)?;
    T::try_from(value).map_err(|source| SessionError::Shape {
        object: object.to_owned(),
        property: name,
        source: Box::new(source),
    })
}

struct Named {
    id: String,
    object: OwnedObjectPath,
}

impl TryFrom<OwnedValue> for Named {
    type Error = zbus::zvariant::Error;

    fn try_from(value: OwnedValue) -> Result<Self, Self::Error> {
        let (id, object) = <(String, OwnedObjectPath)>::try_from(value)?;
        Ok(Self { id, object })
    }
}

struct Owner(u32);

impl TryFrom<OwnedValue> for Owner {
    type Error = zbus::zvariant::Error;

    fn try_from(value: OwnedValue) -> Result<Self, Self::Error> {
        let (user, _) = <(u32, OwnedObjectPath)>::try_from(value)?;
        Ok(Self(user))
    }
}

async fn watch() -> Result<Watch, SessionError> {
    let bus = zbus::Connection::system()
        .await
        .map_err(|error| SessionError::Bus(Box::new(error)))?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(LOGIN)
        .map_err(|error| SessionError::Follow(Box::new(error)))?
        .build();
    let listener = zbus::Connection::system()
        .await
        .map_err(|error| SessionError::Bus(Box::new(error)))?;
    let signals = MessageStream::for_match_rule(rule, &listener, Some(64))
        .await
        .map_err(|error| SessionError::Follow(Box::new(error)))?;
    Ok(Watch { bus, signals })
}

async fn facts(bus: &zbus::Connection) -> Result<Option<Facts>, SessionError> {
    let Named { id, object } =
        property(bus, SEAT, "org.freedesktop.login1.Seat", "ActiveSession").await?;
    if id.is_empty() {
        return Ok(None);
    }
    let session = "org.freedesktop.login1.Session";
    let Owner(user) = property(bus, object.as_str(), session, "User").await?;
    Ok(Some(Facts {
        id,
        user,
        class: property(bus, object.as_str(), session, "Class").await?,
        state: property(bus, object.as_str(), session, "State").await?,
        lock_hint: property(bus, object.as_str(), session, "LockedHint").await?,
    }))
}

fn displayed(session: &SessionId) -> Result<(Graphics, bool), DisplayError> {
    let entry = login::look_up(session)?;
    let around = environment::surroundings(
        environment::processes()?,
        entry.user,
        session,
        entry.graphics,
    );
    let shown = ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|name| around.variables.contains_key(*name));
    Ok((entry.graphics, shown))
}

impl Sessions {
    fn ready(&mut self, session: &SessionId) -> bool {
        let arrival = match &mut self.arrival {
            Some(arrival) if arrival.session == *session => arrival,
            other => other.insert(Arrival {
                session: session.clone(),
                since: Instant::now(),
                display: Display::Awaited,
            }),
        };
        if arrival.display == Display::Found {
            return true;
        }
        let missing = |patience| {
            if arrival.since.elapsed() > patience {
                Sighting::MissingTooLong
            } else {
                Sighting::Missing
            }
        };
        let sighting = match displayed(session) {
            Ok((_, true)) => Sighting::Shown,
            Ok((Graphics::X11 | Graphics::Wayland, false)) => missing(DISPLAY_START),
            Ok((Graphics::Unstated, false)) => missing(TEXT_START),
            Err(error) => {
                tracing::info!(%session, error = %diagnostics::chain(&error), "look for the display of a session");
                missing(DISPLAY_START)
            }
        };
        let (next, ready) = follow(arrival.display, sighting);
        if next != arrival.display {
            tracing::info!(%session, from = ?arrival.display, to = ?next, "look for the display of a session");
            arrival.display = next;
        }
        ready
    }

    fn settle(&mut self, facts: Option<&Facts>, covered: bool) -> Seat {
        let empty_for = match facts {
            Some(_) => {
                self.empty_since = None;
                Duration::ZERO
            }
            None => self.empty_since.get_or_insert_with(Instant::now).elapsed(),
        };
        let seat = seat(facts, covered, empty_for);
        match &seat {
            Seat::Showing(shown) if shown.id.as_str() != CONSOLE && !self.ready(&shown.id) => {
                Seat::Changing
            }
            Seat::Showing(_) | Seat::Changing => seat,
        }
    }

    async fn covered(&mut self, facts: &Facts) -> bool {
        match environment::programs(facts.user) {
            Ok(programs) if programs.iter().any(|program| lockers::locks(program)) => return true,
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(session = %facts.id, %error, "look for a screen locker");
            }
        }
        let session = SessionId::new(&facts.id);
        let known = self
            .screensaver
            .take()
            .filter(|known| known.watches(&session));
        let screensaver = match known {
            Some(known) => known,
            None => match login::look_up(&session) {
                Ok(entry) => Screensaver::new(session, entry),
                Err(error) => {
                    tracing::info!(%session, error = %diagnostics::chain(&error), "look for the screensaver of a session");
                    return false;
                }
            },
        };
        self.screensaver.insert(screensaver).covering().await
    }

    async fn look(&mut self) -> Result<Seat, SessionError> {
        let watch = match &mut self.watch {
            Some(watch) => watch,
            empty @ None => empty.insert(watch().await?),
        };
        let facts = facts(&watch.bus).await?;
        let covered = match &facts {
            Some(facts) if !facts.lock_hint && !signs_in(&facts.class) => self.covered(facts).await,
            Some(_) | None => false,
        };
        Ok(self.settle(facts.as_ref(), covered))
    }

    async fn changed(&mut self) {
        let Some(watch) = &mut self.watch else {
            return;
        };
        let first = tokio::time::timeout(LOOK_AGAIN, watch.signals.next()).await;
        let mut waiting = watch.signals.by_ref().ready_chunks(64);
        if let (Ok(None), _) | (Ok(Some(_)), Some(None)) = (first, waiting.next().now_or_never()) {
            tracing::warn!("the system bus closed, connect to it again");
            self.watch = None;
        }
    }
}

impl crate::platform::Sessions for Sessions {
    type Error = SessionError;

    async fn next(&mut self) -> Result<Seat, SessionError> {
        loop {
            let seat = match self.look().await {
                Ok(seat) => seat,
                Err(error @ (SessionError::Bus(_) | SessionError::Follow(_))) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "wait for the login service");
                    self.watch = None;
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
                Err(error @ (SessionError::Property { .. } | SessionError::Shape { .. })) => {
                    tracing::info!(error = %diagnostics::chain(&error), "a session ended while it was read");
                    Seat::Changing
                }
            };
            if self.last.as_ref() != Some(&seat) {
                tracing::info!(?seat, "the computer shows another session");
                self.last = Some(seat.clone());
                return Ok(seat);
            }
            self.changed().await;
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/platform/linux/sessions.rs"]
mod tests;
