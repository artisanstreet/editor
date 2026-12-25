use super::{
    capture::{self, Shot},
    cards::Cards,
    clipboard::Selections,
    input::Hands,
    monitors::{Arrangement, arrangement},
    person::Person,
    pointer::Mouse,
};
use crate::shared::platform::linux::compositor::wire::{Engine, Order, Picked, View};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{rc::Rc, sync::mpsc as threads, time::Duration};
use tokio::sync::{mpsc, oneshot, watch};
use x11rb::{
    connection::{Connection as _, RequestConnection as _},
    errors::{ConnectError, ConnectionError, ReplyError, ReplyOrIdError},
    protocol::{
        ErrorKind, Event, damage, randr, shm, xfixes, xinput, xkb,
        xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask, Window},
        xtest,
    },
    rust_connection::RustConnection,
};

const TICK: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 12_000_000,
};
const REPUBLISH: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub(in crate::shared::platform::linux) enum OpenError {
    #[error("connect to the X11 display")]
    Connect(#[from] ConnectError),
    #[error("prepare the X11 display")]
    Prepare(#[from] XError),
    #[error("the X11 thread ended before it opened the display")]
    Ended(#[from] oneshot::error::RecvError),
}

#[derive(Debug, thiserror::Error)]
pub(in crate::shared::platform::linux) enum XError {
    #[error("exchange messages with the X11 server")]
    Connection(#[from] ConnectionError),
    #[error("the X11 server refused a request")]
    Reply(#[from] ReplyError),
    #[error("the X11 server has no identifiers left")]
    Identifier(#[from] ReplyOrIdError),
    #[error("the X11 server does not offer {name}")]
    Missing { name: &'static str },
    #[error("wait for the X11 server")]
    Wait(#[from] rustix::io::Errno),
    #[error("share picture memory with the X11 server")]
    Memory(#[source] std::io::Error),
    #[error("the X11 server shows pixels in an unknown way, {depth} bits deep")]
    Pixels { depth: u8 },
    #[error("the captured picture does not fit a desktop frame")]
    Frame(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl XError {
    pub(super) const fn vanished(&self) -> bool {
        matches!(
            self,
            Self::Reply(ReplyError::X11Error(error))
                if matches!(error.error_kind, ErrorKind::Window | ErrorKind::Match | ErrorKind::Drawable)
        )
    }
}

pub(super) type Display = Rc<RustConnection>;

struct Front {
    display: Display,
    root: Window,
    arrangement: Arrangement,
    published: Option<std::time::Instant>,
    hands: Hands,
    mouse: Mouse,
    person: Person,
    selections: Selections,
    cards: Cards,
    shots: threads::Sender<Shot>,
    view: watch::Sender<View>,
    stops: watch::Sender<u64>,
}

fn require(display: &RustConnection, name: &'static str) -> Result<(), XError> {
    if display.extension_information(name)?.is_some() {
        Ok(())
    } else {
        Err(XError::Missing { name })
    }
}

impl Front {
    fn open(
        display: RustConnection,
        screen: usize,
        shots: threads::Sender<Shot>,
        view: watch::Sender<View>,
        stops: watch::Sender<u64>,
    ) -> Result<Self, XError> {
        for name in [
            randr::X11_EXTENSION_NAME,
            xfixes::X11_EXTENSION_NAME,
            xtest::X11_EXTENSION_NAME,
        ] {
            require(&display, name)?;
        }
        randr::ConnectionExt::randr_query_version(&display, 1, 5)?.reply()?;
        xfixes::ConnectionExt::xfixes_query_version(&display, 5, 0)?.reply()?;
        let display = Rc::new(display);
        let root = display.setup().roots[screen].root;
        randr::ConnectionExt::randr_select_input(
            &*display,
            root,
            randr::NotifyMask::SCREEN_CHANGE
                | randr::NotifyMask::CRTC_CHANGE
                | randr::NotifyMask::OUTPUT_CHANGE,
        )?
        .check()?;
        display
            .change_window_attributes(
                root,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )?
            .check()?;
        Ok(Self {
            display: Rc::clone(&display),
            root,
            arrangement: arrangement(&display, root)?,
            published: None,
            hands: Hands::new(&display, root)?,
            mouse: Mouse::new(&display, root)?,
            person: Person::new(&display, root)?,
            selections: Selections::new(&display, root)?,
            cards: Cards::new(&display, screen),
            shots,
            view,
            stops,
        })
    }

    fn rearranged(&mut self) -> Result<(), XError> {
        let arrangement = arrangement(&self.display, self.root)?;
        if arrangement != self.arrangement || self.published.is_none() {
            self.arrangement = arrangement;
            self.cards.rearranged(&self.arrangement)?;
            self.view.send_modify(|view| {
                view.displays = self.arrangement.layout.displays();
                view.layout = Some(self.arrangement.layout.clone());
            });
        }
        self.published = Some(std::time::Instant::now());
        Ok(())
    }

    fn handle(&mut self, event: &Event) -> Result<(), XError> {
        if let Event::RandrScreenChangeNotify(_)
        | Event::RandrNotify(_)
        | Event::PropertyNotify(_) = event
        {
            self.published = self
                .published
                .filter(|published| published.elapsed() < Duration::from_millis(100));
        }
        if self.person.noticed(event)? {
            self.view.send_modify(|view| view.touches += 1);
        }
        self.mouse.handle(event);
        self.selections.handle(event)?;
        if self.cards.handle(event)? {
            self.stops.send_modify(|stops| *stops += 1);
        }
        Ok(())
    }

    fn obey(&mut self, order: Order) -> Result<(), XError> {
        match order {
            Order::Grab { display, reply } => {
                let monitor = self.arrangement.find(display).copied();
                let shot = Shot {
                    display,
                    monitor,
                    reply,
                };
                if let Err(error) = self.shots.send(shot) {
                    tracing::warn!(%error, "the X11 capture thread ended");
                }
            }
            Order::PickKeyboard { reply, .. } => {
                if reply.send(Ok(Picked::Same)).is_err() {
                    tracing::debug!("the sender of desktop input left");
                }
            }
            Order::Act { action, reply, .. } => {
                let result = self.hands.act(&action, &self.arrangement);
                if reply.send(result).is_err() {
                    tracing::debug!("the sender of desktop input left");
                }
            }
            Order::Read { reply } => self.selections.read(reply)?,
            Order::Write { item, reply } => {
                let result = self.selections.write(item)?;
                if reply.send(result).is_err() {
                    tracing::debug!("the writer of the clipboard left");
                }
            }
            Order::Ask { name, reply } => self.cards.ask(name, reply, &self.arrangement)?,
            Order::Withdraw => self.cards.withdraw()?,
            Order::Share { viewers } => self.cards.share(viewers, &self.arrangement)?,
            Order::Decoded { .. } => {
                unreachable!("invariant: X11 pictures are decoded by their capture thread")
            }
            Order::Injected { .. } | Order::Activity { .. } | Order::Pointed { .. } => {
                unreachable!("invariant: X11 notices activity at the computer itself")
            }
        }
        Ok(())
    }

    fn turn(&mut self, inbox: &mut mpsc::UnboundedReceiver<Order>) -> Result<bool, XError> {
        while let Some(event) = self.display.poll_for_event()? {
            self.handle(&event)?;
        }
        loop {
            match inbox.try_recv() {
                Ok(order) => match self.obey(order) {
                    Err(error) if error.vanished() => {
                        tracing::debug!(error = %diagnostics::chain(&error), "a window left while it was used");
                    }
                    result => result?,
                },
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => return Ok(false),
            }
        }
        if self
            .published
            .is_none_or(|published| published.elapsed() > REPUBLISH)
        {
            self.rearranged()?;
        }
        self.selections.expire();
        let pointer = self.mouse.look(&self.arrangement)?;
        self.view.send_if_modified(|view| {
            let changed = view.pointer != pointer;
            if changed {
                view.pointer = pointer;
            }
            changed
        });
        self.display.flush()?;
        let mut waiting = [PollFd::new(self.display.stream(), PollFlags::IN)];
        match poll(&mut waiting, Some(&TICK)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => Ok(true),
            Err(error) => Err(error.into()),
        }
    }
}

fn prepare_capture() -> Result<threads::Sender<Shot>, OpenError> {
    let (display, screen) = x11rb::connect(None)?;
    for name in [damage::X11_EXTENSION_NAME, shm::X11_EXTENSION_NAME] {
        if let Err(error) = require(&display, name) {
            tracing::info!(error = %diagnostics::chain(&error), "capture X11 without an extension");
        }
    }
    let (shots, wanted) = threads::channel();
    let camera = capture::Camera::new(display, screen)?;
    std::thread::spawn(move || camera.serve(&wanted));
    Ok(shots)
}

fn front(view: watch::Sender<View>, stops: watch::Sender<u64>) -> Result<Front, OpenError> {
    let shots = prepare_capture()?;
    let (display, screen) = x11rb::connect(None)?;
    for name in [xinput::X11_EXTENSION_NAME, xkb::X11_EXTENSION_NAME] {
        require(&display, name)?;
    }
    let mut front = Front::open(display, screen, shots, view, stops)?;
    front.rearranged()?;
    Ok(front)
}

pub(in super::super) async fn open() -> Result<Engine, OpenError> {
    let (orders, mut inbox) = mpsc::unbounded_channel();
    let (view, seen) = watch::channel(View::default());
    let (stops, stopped) = watch::channel(0);
    let (ready, opened) = oneshot::channel();
    std::thread::spawn(move || {
        let mut front = match front(view, stops) {
            Ok(front) => {
                if ready.send(Ok(())).is_err() {
                    return;
                }
                front
            }
            Err(error) => {
                if ready.send(Err(error)).is_err() {
                    tracing::debug!("nobody waits for the X11 display any more");
                }
                return;
            }
        };
        loop {
            match front.turn(&mut inbox) {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    tracing::error!(error = %diagnostics::chain(&error), "the X11 connection ended");
                    return;
                }
            }
        }
    });
    opened.await??;
    Ok(Engine {
        orders,
        view: seen,
        stops: stopped,
        controls: true,
        clipboard: true,
        idle: true,
    })
}
