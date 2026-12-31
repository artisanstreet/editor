use super::feed::Clip;
use crate::core::ForgeClient;
use artisan_api::desktop::{
    Keyboard, Quality,
    shared::{ControlCommand, DisplayId, Event},
};
use std::{
    num::NonZeroU32,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::Notify;

const WAITING_LIMIT: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wish {
    pub display: Option<DisplayId>,
    pub quality: Quality,
    pub mbps: Option<NonZeroU32>,
    pub keyboard: Keyboard,
    pub watching: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    Input(Event),
    Control(ControlCommand),
    ReadClipboard,
    WriteClipboard(Clip),
}

struct Outbox {
    orders: Vec<Order>,
    wish: Wish,
    client: ForgeClient,
    open: bool,
}

struct Shared {
    outbox: Mutex<Outbox>,
    changed: Notify,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Outbox> {
        self.outbox.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Remote(Arc<Shared>);

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote").finish_non_exhaustive()
    }
}

pub(super) struct Orders(Arc<Shared>);

pub(super) fn open(client: ForgeClient, wish: Wish) -> (Remote, Orders) {
    let shared = Arc::new(Shared {
        outbox: Mutex::new(Outbox {
            orders: Vec::new(),
            wish,
            client,
            open: true,
        }),
        changed: Notify::new(),
    });
    (Remote(Arc::clone(&shared)), Orders(shared))
}

impl Remote {
    pub fn send(&self, order: Order) {
        queue(&mut self.0.lock().orders, order);
        self.0.changed.notify_one();
    }

    pub fn wish(&self, wish: Wish) {
        let mut outbox = self.0.lock();
        if outbox.wish != wish {
            outbox.wish = wish;
            drop(outbox);
            self.0.changed.notify_one();
        }
    }

    pub fn travel(&self, client: ForgeClient) {
        self.0.lock().client = client;
        self.0.changed.notify_one();
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.0.lock().open = false;
        self.0.changed.notify_one();
    }
}

impl Orders {
    pub(super) async fn changed(&self) {
        self.0.changed.notified().await;
    }

    pub(super) fn open(&self) -> bool {
        self.0.lock().open
    }

    pub(super) fn waiting(&self) -> bool {
        !self.0.lock().orders.is_empty()
    }

    pub(super) fn take(&self) -> Vec<Order> {
        let mut outbox = self.0.lock();
        let next_write = outbox
            .orders
            .iter()
            .enumerate()
            .filter(|(_, order)| matches!(order, Order::WriteClipboard(_)))
            .nth(1);
        if let Some((end, _)) = next_write {
            return outbox.orders.drain(..end).collect();
        }
        std::mem::take(&mut outbox.orders)
    }

    pub(super) fn release(&self) {
        queue(&mut self.0.lock().orders, Order::Input(Event::ReleaseAll));
    }

    pub(super) fn wish(&self) -> Wish {
        self.0.lock().wish
    }

    pub(super) fn client(&self) -> ForgeClient {
        self.0.lock().client.clone()
    }
}

const fn is_input(order: &Order) -> bool {
    matches!(order, Order::Input(_))
}

fn queue(orders: &mut Vec<Order>, order: Order) {
    if matches!(order, Order::Input(Event::ReleaseAll)) {
        orders.retain(|order| !is_input(order));
    }
    if let (Some(Order::Input(Event::Move { at: waiting })), Order::Input(Event::Move { at })) =
        (orders.last_mut(), &order)
    {
        *waiting = *at;
        return;
    }
    if is_input(&order) && orders.len() >= WAITING_LIMIT {
        orders.retain(|order| !is_input(order));
        orders.push(Order::Input(Event::ReleaseAll));
        return;
    }
    orders.push(order);
}

#[cfg(test)]
#[path = "../../../tests/core/desktop/outbox.rs"]
mod tests;
