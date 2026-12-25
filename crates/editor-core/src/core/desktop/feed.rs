use super::canvas::Patch;
use crate::core::client::CallError;
use aqua::mailbox::{Mailbox, SendError, Sender};
use artisan_api::desktop::{
    Failure,
    shared::{
        Cursor, DecodeError, DisplayId, Displays, EncodeError, Extent, Host, Hotspot, MissingBlob,
        Notice, Refusal, Roster, ShapeId, Stage,
    },
};
use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    sync::{Arc, Mutex, PoisonError},
};

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("write a remote desktop request")]
    Encode(#[from] EncodeError),
    #[error("read the remote desktop answer")]
    Decode(#[from] DecodeError),
    #[error("read data attached to the remote desktop answer")]
    Blob(#[from] MissingBlob),
    #[error("the computer answered {got} to {asked}")]
    Unexpected {
        asked: &'static str,
        got: &'static str,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum Ended {
    #[error(transparent)]
    Refused(Refusal),
    #[error(transparent)]
    Legacy(Failure),
    #[error("reach the computer")]
    Connection(#[source] CallError),
    #[error("the computer did not answer in time")]
    Silent,
    #[error("follow the remote desktop session")]
    Protocol(#[from] ProtocolError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Shared(Host),
    Legacy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub stage: Stage,
    pub roster: Roster,
    pub cursor: Cursor,
    pub displays: Option<Displays>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Film {
    pub display: DisplayId,
    pub extent: Extent,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub id: ShapeId,
    pub extent: Extent,
    pub hotspot: Hotspot,
    pub rgba: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Clip {
    Text(String),
    Png(Vec<u8>),
}

impl std::fmt::Debug for Clip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => write!(f, "Text({} bytes)", text.len()),
            Self::Png(png) => write!(f, "Png({} bytes)", png.len()),
        }
    }
}

#[derive(Debug)]
pub enum News {
    Connected(Link),
    AwaitingApproval {
        seconds_left: Option<u16>,
    },
    Status(Box<Status>),
    Interrupted,
    Painted {
        display: DisplayId,
        extent: Extent,
        patches: BTreeMap<(u32, u32), Patch>,
    },
    Filmed(Film),
    Shape(Shape),
    Clipboard(Clip),
    Notices(Vec<Notice>),
    Ended(Ended),
}

pub struct Feed {
    pub wake: Mailbox<()>,
    waiting: Arc<Mutex<Vec<News>>>,
}

#[derive(Clone)]
pub(super) struct Publisher {
    wake: Sender<()>,
    waiting: Arc<Mutex<Vec<News>>>,
}

impl std::fmt::Debug for Feed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Feed").finish_non_exhaustive()
    }
}

pub(super) fn open() -> (Feed, Publisher) {
    let waiting = Arc::default();
    let wake = Mailbox::new(NonZeroUsize::MIN);
    let publisher = Publisher {
        wake: wake.sender(),
        waiting: Arc::clone(&waiting),
    };
    (Feed { wake, waiting }, publisher)
}

impl Feed {
    pub fn take(&mut self) -> Vec<News> {
        self.wake.drain();
        std::mem::take(&mut *self.waiting.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Publisher {
    pub(super) fn publish(&self, news: News) {
        merge(
            &mut self.waiting.lock().unwrap_or_else(PoisonError::into_inner),
            news,
        );
        match self.wake.send(()) {
            Ok(()) | Err(SendError::Full(()) | SendError::Closed(())) => {}
        }
    }
}

const fn pictures(news: &News) -> bool {
    matches!(news, News::Painted { .. } | News::Filmed(_))
}

const fn turns(news: &News) -> bool {
    matches!(
        news,
        News::Connected(_) | News::AwaitingApproval { .. } | News::Interrupted | News::Ended(_)
    )
}

fn merge(waiting: &mut Vec<News>, news: News) {
    match news {
        News::Status(mut status) => {
            let earlier = waiting
                .iter_mut()
                .rev()
                .take_while(|waiting| !turns(waiting))
                .find_map(|waiting| match waiting {
                    News::Status(earlier) => Some(earlier),
                    News::Connected(_)
                    | News::AwaitingApproval { .. }
                    | News::Interrupted
                    | News::Painted { .. }
                    | News::Filmed(_)
                    | News::Shape(_)
                    | News::Clipboard(_)
                    | News::Notices(_)
                    | News::Ended(_) => None,
                });
            if let Some(earlier) = earlier {
                status.displays = status.displays.or_else(|| earlier.displays.take());
                *earlier = status;
            } else {
                waiting.push(News::Status(status));
            }
        }
        News::Filmed(film) => {
            waiting.retain(|waiting| !pictures(waiting));
            waiting.push(News::Filmed(film));
        }
        News::Painted {
            display,
            extent,
            patches,
        } => {
            if let Some(News::Painted {
                display: shown,
                extent: size,
                patches: earlier,
            }) = waiting.iter_mut().rev().find(|waiting| pictures(waiting))
                && (*shown, *size) == (display, extent)
            {
                earlier.extend(patches);
                return;
            }
            waiting.push(News::Painted {
                display,
                extent,
                patches,
            });
        }
        news @ (News::Connected(_)
        | News::AwaitingApproval { .. }
        | News::Interrupted
        | News::Shape(_)
        | News::Clipboard(_)
        | News::Notices(_)
        | News::Ended(_)) => waiting.push(news),
    }
}

#[cfg(test)]
#[path = "../../../tests/core/desktop/feed.rs"]
mod tests;
