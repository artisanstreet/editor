use super::flight::Trouble;
use crate::core::{client::ForgeClient, runtime::BoxFuture};
use artisan_api::desktop::shared::{Envelope, Picture, Reply, Start};
use futures::{StreamExt as _, stream::FuturesUnordered};
use std::collections::BTreeMap;

pub(super) struct Look {
    pub turn: u64,
    pub answer: Result<Envelope<Reply>, Trouble>,
}

pub(super) struct Looks {
    next: u64,
    wanted: u64,
    start: Start,
    flights: FuturesUnordered<BoxFuture<'static, Look>>,
    landed: BTreeMap<u64, Option<Envelope<Picture>>>,
}

impl Looks {
    pub(super) fn new() -> Self {
        Self {
            next: 0,
            wanted: 0,
            start: Start::Afresh,
            flights: FuturesUnordered::new(),
            landed: BTreeMap::new(),
        }
    }

    pub(super) fn restart(&mut self) {
        self.flights.clear();
        self.landed.clear();
        self.wanted = self.next;
        self.start = Start::Afresh;
    }

    pub(super) fn ahead(&self) -> usize {
        self.flights.len() + self.landed.len()
    }

    pub(super) fn flying(&self) -> bool {
        !self.flights.is_empty()
    }

    pub(super) const fn turn(&self) -> (u64, Start) {
        (self.next, self.start)
    }

    pub(super) fn depart(&mut self, client: ForgeClient, bytes: Vec<u8>) {
        let turn = self.next;
        self.next += 1;
        self.start = Start::Continue;
        self.flights.push(Box::pin(async move {
            Look {
                turn,
                answer: super::call(&client, bytes).await,
            }
        }));
    }

    pub(super) async fn land(&mut self) -> Look {
        self.flights
            .next()
            .await
            .expect("invariant: a look is under way")
    }

    pub(super) fn keep(&mut self, turn: u64, picture: Option<Envelope<Picture>>) {
        self.landed.insert(turn, picture);
        while self.landed.get(&self.wanted).is_some_and(Option::is_none) {
            self.landed.remove(&self.wanted);
            self.wanted += 1;
        }
    }

    pub(super) fn deliverable(&self) -> bool {
        self.landed.contains_key(&self.wanted)
    }

    pub(super) fn deliver(&mut self) -> Envelope<Picture> {
        let picture = self
            .landed
            .remove(&self.wanted)
            .flatten()
            .expect("invariant: the wanted picture has landed");
        self.wanted += 1;
        while self.landed.get(&self.wanted).is_some_and(Option::is_none) {
            self.landed.remove(&self.wanted);
            self.wanted += 1;
        }
        picture
    }
}
