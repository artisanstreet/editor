use crate::core::{
    client::{CallError, ForgeClient},
    desktop::feed::{Ended, ProtocolError},
    runtime::{BoxFuture, TimerInstant},
};
use artisan_api::desktop::shared::{Envelope, Refusal, Reply};
use futures::{StreamExt as _, stream::FuturesUnordered};
use std::time::Duration;

#[derive(Debug)]
pub(super) enum Trouble {
    Unreachable(CallError),
    Silent,
    Refused(Refusal),
    Protocol(ProtocolError),
}

impl From<Trouble> for Ended {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Unreachable(error) => Self::Connection(error),
            Trouble::Silent => Self::Silent,
            Trouble::Refused(refusal) => Self::Refused(refusal),
            Trouble::Protocol(error) => Self::Protocol(error),
        }
    }
}

pub(super) struct Landing {
    pub sequence: u64,
    pub sent: TimerInstant,
    pub watched: bool,
    pub bytes: Vec<u8>,
    pub answer: Result<Envelope<Reply>, Trouble>,
}

struct Departed {
    sequence: u64,
    sent: TimerInstant,
    watched: bool,
    bytes: Vec<u8>,
}

type Answer = (u64, Result<Envelope<Reply>, Trouble>);

#[derive(Default)]
pub(super) struct Flights {
    departed: Vec<Departed>,
    answers: FuturesUnordered<BoxFuture<'static, Answer>>,
}

impl Flights {
    pub(super) const fn is_empty(&self) -> bool {
        self.departed.is_empty()
    }

    pub(super) const fn count(&self) -> usize {
        self.departed.len()
    }

    pub(super) fn unanswered(&mut self, lost: Landing) -> Vec<(u64, Vec<u8>)> {
        self.answers.clear();
        let mut unanswered: Vec<_> = self
            .departed
            .drain(..)
            .map(|flight| (flight.sequence, flight.bytes))
            .chain([(lost.sequence, lost.bytes)])
            .collect();
        unanswered.sort_unstable_by_key(|(sequence, _)| *sequence);
        unanswered
    }

    pub(super) fn watching(&self) -> bool {
        self.departed.iter().any(|flight| flight.watched)
    }

    pub(super) fn talking(&self) -> bool {
        self.departed.iter().any(|flight| !flight.watched)
    }

    pub(super) fn settled_at(&self, settle: Duration) -> TimerInstant {
        self.departed
            .iter()
            .map(|flight| flight.sent + settle)
            .max()
            .unwrap_or_else(TimerInstant::now)
    }

    fn depart(&mut self, client: ForgeClient, departed: Departed) {
        let (sequence, bytes) = (departed.sequence, departed.bytes.clone());
        self.departed.push(departed);
        self.answers.push(Box::pin(async move {
            (sequence, super::call(&client, bytes).await)
        }));
    }

    pub(super) fn watch(&mut self, client: ForgeClient, sequence: u64, bytes: Vec<u8>) {
        self.depart(
            client,
            Departed {
                sequence,
                sent: TimerInstant::now(),
                watched: true,
                bytes,
            },
        );
    }

    pub(super) fn talk(&mut self, client: ForgeClient, sequence: u64, bytes: Vec<u8>) {
        self.depart(
            client,
            Departed {
                sequence,
                sent: TimerInstant::now(),
                watched: false,
                bytes,
            },
        );
    }

    pub(super) async fn land(&mut self) -> Landing {
        let (sequence, answer) = self
            .answers
            .next()
            .await
            .expect("invariant: a flight is under way");
        let index = self
            .departed
            .iter()
            .position(|flight| flight.sequence == sequence)
            .expect("invariant: every answer belongs to a flight");
        let Departed {
            sent,
            watched,
            bytes,
            ..
        } = self.departed.swap_remove(index);
        Landing {
            sequence,
            sent,
            watched,
            bytes,
            answer,
        }
    }

    pub(super) fn newest(&mut self, lost: Landing) -> (u64, Vec<u8>) {
        self.answers.clear();
        self.departed
            .drain(..)
            .map(|flight| (flight.sequence, flight.bytes))
            .chain([(lost.sequence, lost.bytes)])
            .max_by_key(|(sequence, _)| *sequence)
            .expect("invariant: the lost flight is a candidate")
    }
}
