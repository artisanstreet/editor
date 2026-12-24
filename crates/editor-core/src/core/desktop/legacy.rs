pub(super) mod keys;

use super::{
    canvas::Strokes,
    feed::{Clip, Ended, Link, News, ProtocolError, Publisher, Status},
    outbox::{Order, Orders},
    painter::Painter,
    session::pace,
};
use crate::core::{
    client::ForgeClient,
    runtime::{TimerInstant, defer, timeout_at},
};
use artisan_api::desktop::{
    Button as OldButton, ClipboardError, Failure, Frame, Input, Poll, Reply, Request,
    shared::{
        Button, ButtonChange, CaptureFailure, ClipboardFailure, Control, CopyRows, Cursor, Display,
        DisplayId, Displays, Event, Extent, Holder, InputFailure, KeyChange, Modifiers, Notice,
        Participant, ParticipantId, Position, Role, Roster, Rotation, Scale, Scene, Stage, Wheel,
    },
};
use std::time::Duration;

const ANSWER: Duration = Duration::from_secs(15);
const APPROVAL_POLL: Duration = Duration::from_millis(250);
const RESTING: Duration = Duration::from_secs(5);
const TEXT_LIMIT: usize = 8192;
const EVENT_LIMIT: usize = 256;

pub(super) async fn run(
    orders: &Orders,
    publisher: &Publisher,
    painter: &Painter,
) -> Result<(), Ended> {
    publisher.publish(News::Connected(Link::Legacy));
    let session = match ask(&orders.client(), &Request::Open).await? {
        Reply::Opened(session) => session,
        Reply::Failed(failure) => return Err(Ended::Legacy(failure)),
        other @ (Reply::Closed
        | Reply::Frame(_)
        | Reply::AwaitingApproval
        | Reply::ClipboardFailed(_)) => return Err(unexpected("open", &other)),
    };
    let result = follow(orders, publisher, painter, &session).await;
    match ask(&orders.client(), &Request::Close { session }).await {
        Ok(Reply::Closed | Reply::Failed(_)) => {}
        Ok(other) => tracing::debug!(
            error = %diagnostics::chain(&unexpected("close", &other)),
            "close the remote desktop"
        ),
        Err(error) => {
            tracing::debug!(error = %diagnostics::chain(&error), "close the remote desktop");
        }
    }
    result
}

async fn ask(client: &ForgeClient, request: &Request) -> Result<Reply, Ended> {
    timeout_at(TimerInstant::now() + ANSWER, client.desktop(request))
        .await
        .map_err(|error| {
            tracing::debug!(%error, "a remote desktop request timed out");
            Ended::Silent
        })?
        .map_err(Ended::Connection)
}

const fn unexpected(asked: &'static str, got: &Reply) -> Ended {
    Ended::Protocol(ProtocolError::Unexpected {
        asked,
        got: match got {
            Reply::AwaitingApproval => "awaiting approval",
            Reply::ClipboardFailed(_) => "a clipboard failure",
            Reply::Opened(_) => "opened",
            Reply::Frame(_) => "a frame",
            Reply::Closed => "closed",
            Reply::Failed(_) => "a failure",
        },
    })
}

async fn follow(
    orders: &Orders,
    publisher: &Publisher,
    painter: &Painter,
    session: &str,
) -> Result<(), Ended> {
    let mut due = TimerInstant::now();
    let mut extent = None;
    let mut resting = false;
    for sequence in 0..u64::MAX {
        let start = loop {
            if !orders.open() {
                return Ok(());
            }
            let now = TimerInstant::now();
            if now >= due || orders.waiting() || (resting && orders.wish().watching) {
                break now;
            }
            tokio::select! {
                () = orders.changed() => {}
                () = defer(due.saturating_duration_since(now)) => {}
            }
        };
        let wish = orders.wish();
        let capture = wish.watching && (start >= due || resting);
        let (events, reading) = translate(orders.take(), publisher);
        let request = Request::Update {
            session: session.to_owned(),
            sequence,
            poll: Poll {
                capture,
                mbps: wish.mbps.map(std::num::NonZero::get),
                quality: wish.quality,
                keyboard: wish.keyboard,
                events,
            },
        };
        let mut bytes = 0;
        match ask(&orders.client(), &request).await? {
            Reply::AwaitingApproval => {
                publisher.publish(News::AwaitingApproval { seconds_left: None });
                due = TimerInstant::now() + APPROVAL_POLL;
                continue;
            }
            Reply::ClipboardFailed(error) => {
                publisher.publish(News::Notices(vec![Notice::Clipboard(clipboard(error))]));
            }
            Reply::Frame(mut frame) => {
                if let Some(text) = frame.clipboard.take().filter(|_| reading) {
                    publisher.publish(News::Clipboard(Clip::Text(text)));
                }
                bytes = frame.tiles.iter().map(|tile| tile.pixels.len()).sum();
                let size = Extent {
                    width: frame.width,
                    height: frame.height,
                };
                let empty = frame.tiles.is_empty() && frame.copies.is_empty();
                if !empty && extent.replace(size) != Some(size) {
                    publisher.publish(News::Status(Box::new(status(size))));
                }
                if !empty {
                    match strokes(frame) {
                        Ok(strokes) => painter.show_strokes(screen(), strokes).await,
                        Err(error) => {
                            tracing::warn!(%error, "read a remote desktop tile");
                            publisher.publish(News::Notices(vec![Notice::Capture(
                                CaptureFailure::Failed,
                            )]));
                        }
                    }
                }
            }
            Reply::Failed(failure) => return Err(Ended::Legacy(failure)),
            other @ (Reply::Opened(_) | Reply::Closed) => {
                return Err(unexpected("an update", &other));
            }
        }
        resting = !wish.watching;
        if resting {
            due = start + RESTING;
        } else if capture {
            due = start + pace(wish, bytes);
        }
    }
    Err(Ended::Legacy(Failure::Expired))
}

fn screen() -> DisplayId {
    DisplayId::stable("the shared screen")
}

fn status(pixels: Extent) -> Status {
    let you = ParticipantId::new(0);
    Status {
        stage: Stage::Showing {
            scene: Scene::Desktop,
            control: Control::Possible,
        },
        roster: Roster {
            you,
            participants: vec![Participant {
                id: you,
                name: String::new(),
                role: Role::Person,
            }],
            holder: Holder::Participant(you),
            asking: Vec::new(),
        },
        cursor: Cursor::Hidden,
        displays: match Displays::new(
            screen(),
            vec![Display {
                id: screen(),
                name: "Shared screen".to_owned(),
                position: Position { x: 0, y: 0 },
                pixels,
                scale: Scale::try_from(100).expect("invariant: 100% is a valid scale"),
                rotation: Rotation::Upright,
            }],
        ) {
            Ok(displays) => Some(displays),
            Err(error) => {
                tracing::warn!(%error, "describe the shared screen");
                None
            }
        },
    }
}

fn strokes(frame: Frame) -> Result<Strokes<'static>, base64::DecodeError> {
    Ok(Strokes {
        extent: Extent {
            width: frame.width,
            height: frame.height,
        },
        copies: frame
            .copies
            .into_iter()
            .map(|copy| CopyRows {
                x: copy.x,
                y: copy.y,
                source: copy.source,
                width: copy.width,
                height: copy.height,
            })
            .collect(),
        tiles: frame
            .tiles
            .into_iter()
            .map(|tile| Ok((tile.x, tile.y, tile.decode()?.into())))
            .collect::<Result<_, base64::DecodeError>>()?,
    })
}

const fn clipboard(error: ClipboardError) -> ClipboardFailure {
    match error {
        ClipboardError::Denied => ClipboardFailure::Denied,
        ClipboardError::Unsupported => ClipboardFailure::Unavailable,
        ClipboardError::Empty => ClipboardFailure::Empty,
        ClipboardError::TooLarge => ClipboardFailure::TooLarge,
        ClipboardError::Unavailable => ClipboardFailure::Failed,
    }
}

fn translate(orders: Vec<Order>, publisher: &Publisher) -> (Vec<Input>, bool) {
    let mut reading = false;
    let mut notices = Vec::new();
    let mut events = Vec::new();
    for order in orders {
        match order {
            Order::Input(event) => match input(event) {
                Ok(event) => events.extend(event),
                Err(failure) => notices.push(Notice::Input(failure)),
            },
            Order::ReadClipboard => {
                reading = true;
                events.push(Input::ReadClipboard);
            }
            Order::WriteClipboard(Clip::Text(text)) if text.len() <= TEXT_LIMIT => {
                events.push(Input::WriteClipboard { text });
            }
            Order::WriteClipboard(Clip::Text(_)) => {
                notices.push(Notice::Clipboard(ClipboardFailure::TooLarge));
            }
            Order::WriteClipboard(Clip::Png(_)) => {
                notices.push(Notice::Clipboard(ClipboardFailure::Unavailable));
            }
            Order::Control(_) => {}
        }
    }
    if events.len() > EVENT_LIMIT {
        events = vec![Input::Reset];
    }
    notices.dedup();
    if !notices.is_empty() {
        publisher.publish(News::Notices(notices));
    }
    (events, reading)
}

fn input(event: Event) -> Result<Option<Input>, InputFailure> {
    Ok(match event {
        Event::Key { key, .. } if key.usage() >= 0xe0 => None,
        Event::Key {
            key,
            change,
            modifiers,
        } => Some(Input::Key {
            code: keys::mac(key).ok_or(InputFailure::Unsupported)?,
            flags: flags(modifiers),
            down: match change {
                KeyChange::Down | KeyChange::Repeat => true,
                KeyChange::Up => false,
            },
        }),
        Event::Text(text) => Some(Input::Text { text: text.into() }),
        Event::Move { at } => Some(Input::Move { x: at.x, y: at.y }),
        Event::Button {
            at, button, change, ..
        } => Some(Input::Click {
            x: at.x,
            y: at.y,
            button: match button {
                Button::Left => OldButton::Left,
                Button::Right => OldButton::Right,
                Button::Middle => OldButton::Middle,
                Button::Back | Button::Forward => return Err(InputFailure::Unsupported),
            },
            down: matches!(change, ButtonChange::Down { .. }),
        }),
        Event::Wheel { by, .. } => Some(match by {
            Wheel::Pixels { x, y } => Input::Wheel { x, y },
            Wheel::Notches120 { x, y } => Input::Wheel {
                x: x * 16 / 120,
                y: y * 16 / 120,
            },
        }),
        Event::MoveBy { .. } | Event::Touch { .. } | Event::Pen { .. } | Event::SecureAttention => {
            return Err(InputFailure::Unsupported);
        }
        Event::ReleaseAll => Some(Input::Reset),
    })
}

fn flags(modifiers: Modifiers) -> u8 {
    modifiers.into()
}

#[cfg(test)]
#[path = "../../../tests/core/desktop/legacy.rs"]
mod tests;
