pub(crate) mod capture;
pub(crate) mod clipboard;
pub(crate) mod input;
mod outputs;
mod window;

use super::{
    cursor::Cursor,
    keyboard::{Keyboard, TextKeys},
    layout::{Layout, Measure, Spot},
    pixels::RasterError,
    presence::{Presence, SETTLE},
};
use crate::shared::{
    Action, ClipboardItem,
    platform::{Decision, Image, Pointer},
};
use artisan_api::desktop::shared::{
    CaptureFailure, ClipboardFailure, DisplayId, Displays, InputFailure,
};
use async_io::Async;
use capture::{Screen, Tracking};
use clipboard::{DataControl, Selection};
use outputs::OutputSlot;
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use std::{
    collections::BTreeMap,
    fs::File,
    io,
    os::fd::{AsFd, OwnedFd},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::Instant,
};
use wayland_client::{
    ConnectError, Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle, WEnum,
    backend::WaylandError,
    delegate_noop,
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::WlPointer,
        wl_registry::{self, WlRegistry},
        wl_seat::{self, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::{
    ext::{
        idle_notify::v1::client::{
            ext_idle_notification_v1::{self, ExtIdleNotificationV1},
            ext_idle_notifier_v1::ExtIdleNotifierV1,
        },
        image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
    },
    xdg::{
        shell::client::xdg_wm_base::XdgWmBase,
        xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1,
    },
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::{
    layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1,
    output_power_management::v1::client::zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    },
};
use window::Windows;

const TICK: Duration = Duration::from_millis(250);

#[derive(Debug, thiserror::Error)]
pub enum WireError {
    #[error("connect to the Wayland compositor")]
    Connect(#[from] ConnectError),
    #[error("exchange messages with the Wayland compositor")]
    Exchange(#[from] WaylandError),
    #[error("handle a message from the Wayland compositor")]
    Dispatch(#[from] DispatchError),
    #[error("wait for the Wayland compositor")]
    Wait(#[source] io::Error),
    #[error("start the Wayland connection")]
    Start(#[source] tokio::task::JoinError),
    #[error("the compositor does not offer {interface}")]
    Missing { interface: &'static str },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum MemoryError {
    #[error("create {bytes} bytes of shared memory")]
    Create {
        bytes: usize,
        #[source]
        source: rustix::io::Errno,
    },
    #[error("fill {bytes} bytes of shared memory")]
    Fill {
        bytes: usize,
        #[source]
        source: io::Error,
    },
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub layout: Option<Layout>,
    pub displays: Option<Displays>,
    pub pointer: Pointer,
    pub touches: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picked {
    Same,
    Another,
}

#[derive(Debug)]
pub enum Order {
    Grab {
        display: DisplayId,
        reply: oneshot::Sender<Result<Image, CaptureFailure>>,
    },
    Decoded {
        display: DisplayId,
        result: Result<Image, RasterError>,
    },
    PickKeyboard {
        action: Action,
        group: Option<u32>,
        reply: oneshot::Sender<Result<Picked, InputFailure>>,
    },
    Act {
        action: Action,
        group: Option<u32>,
        reply: oneshot::Sender<Result<(), InputFailure>>,
    },
    Read {
        reply: oneshot::Sender<Result<ClipboardItem, ClipboardFailure>>,
    },
    Write {
        item: ClipboardItem,
        reply: oneshot::Sender<Result<(), ClipboardFailure>>,
    },
    Ask {
        name: String,
        reply: oneshot::Sender<Decision>,
    },
    Withdraw,
    Injected {
        aimed: Option<Spot>,
    },
    Activity {
        present: bool,
    },
    Pointed {
        spot: Spot,
    },
    Share {
        viewers: usize,
    },
}

#[derive(Clone, Debug)]
pub struct Engine {
    pub orders: mpsc::UnboundedSender<Order>,
    pub view: watch::Receiver<View>,
    pub stops: watch::Receiver<u64>,
    pub controls: bool,
    pub clipboard: bool,
    pub idle: bool,
}

#[derive(Default)]
struct Globals {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    seat: Option<WlSeat>,
    xdg_outputs: Option<ZxdgOutputManagerV1>,
    sources: Option<ExtOutputImageCaptureSourceManagerV1>,
    copies: Option<ExtImageCopyCaptureManagerV1>,
    screencopy: Option<ZwlrScreencopyManagerV1>,
    pointers: Option<ZwlrVirtualPointerManagerV1>,
    keyboards: Option<ZwpVirtualKeyboardManagerV1>,
    data: Option<DataControl>,
    layers: Option<ZwlrLayerShellV1>,
    shell: Option<XdgWmBase>,
    idle: Option<ExtIdleNotifierV1>,
    power: Option<ZwlrOutputPowerManagerV1>,
}

pub(super) struct Wire {
    queue: QueueHandle<Self>,
    globals: Globals,
    outputs: BTreeMap<u32, OutputSlot>,
    layout: Layout,
    published: bool,
    screens: BTreeMap<DisplayId, Screen>,
    cursors: BTreeMap<u32, Tracking>,
    cursor: Cursor,
    pointer: Option<WlPointer>,
    seat_keyboard: Option<WlKeyboard>,
    seat_group: u32,
    keyboard: Option<Keyboard>,
    virtual_pointer: Option<ZwlrVirtualPointerV1>,
    keys: Option<ZwpVirtualKeyboardV1>,
    text: Option<ZwpVirtualKeyboardV1>,
    letters: TextKeys,
    hand_back: Option<Instant>,
    wheel: super::wheel::Steps,
    selection: Selection,
    windows: Windows,
    idle: Option<ExtIdleNotificationV1>,
    presence: Presence,
    measure: Measure,
    orders: mpsc::UnboundedSender<Order>,
    view: watch::Sender<View>,
    stops: watch::Sender<u64>,
    started: Instant,
    tick_at: Instant,
}

pub(super) struct Memory {
    pub file: Arc<File>,
    pub buffer: WlBuffer,
    pool: WlShmPool,
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

fn memory(bytes: usize) -> Result<File, MemoryError> {
    let create = |source| MemoryError::Create { bytes, source };
    let descriptor = memfd_create("artisan-desktop", MemfdFlags::CLOEXEC).map_err(create)?;
    let length = u64::try_from(bytes).expect("invariant: usize fits in u64");
    ftruncate(&descriptor, length).map_err(create)?;
    Ok(File::from(descriptor))
}

impl Wire {
    fn now(&self) -> u32 {
        let elapsed = self.started.elapsed().as_millis() % u128::from(u32::MAX);
        u32::try_from(elapsed).expect("invariant: the time was wrapped to u32")
    }

    fn share(&self, file: File, extent: (i32, i32, i32), format: wl_shm::Format) -> Option<Memory> {
        let shm = self.globals.shm.as_ref()?;
        let (width, height, stride) = extent;
        let pool = shm.create_pool(file.as_fd(), stride * height, &self.queue, ());
        let buffer = pool.create_buffer(0, width, height, stride, format, &self.queue, ());
        Some(Memory {
            file: Arc::new(file),
            buffer,
            pool,
        })
    }

    fn touch(&self) {
        self.view.send_modify(|view| view.touches += 1);
    }

    fn settle(&mut self) {
        self.lay_out();
        self.show_pointer();
    }

    fn show_pointer(&self) {
        let pointer = self.pointer_now();
        self.view.send_if_modified(|view| {
            let changed = view.pointer != pointer;
            if changed {
                view.pointer = pointer;
            }
            changed
        });
    }

    fn pointer_now(&self) -> Pointer {
        let Some(((output, x, y), shape)) = self.cursor.shown() else {
            return Pointer::Hidden;
        };
        self.outputs
            .get(&output)
            .and_then(OutputSlot::finished)
            .map_or(Pointer::Hidden, |output| {
                let pixels = output.pixels();
                let limit = |value: i32, length: u32| {
                    u32::try_from(value).map_or(0, |value| value.min(length.saturating_sub(1)))
                };
                Pointer::Shown {
                    at: artisan_api::desktop::shared::At {
                        display: output.id(),
                        x: limit(x, pixels.width),
                        y: limit(y, pixels.height),
                    },
                    shape: Arc::clone(shape),
                }
            })
    }

    fn cursor_reported(&mut self, output: u32, seen: (i32, i32)) {
        let Some(known) = self.outputs.get(&output).and_then(OutputSlot::finished) else {
            return;
        };
        if let Some(aimed) = self.presence.aimed().filter(|aimed| known.holds(*aimed)) {
            self.measure = self.measure.learn(&known, aimed, seen);
        }
        let Some((x, y)) = self.measure.pixel(&known, seen) else {
            return;
        };
        let exact = self.presence.exact(known.spot(x, y)).and_then(|aimed| {
            self.outputs.iter().find_map(|(name, slot)| {
                let known = slot.finished().filter(|known| known.holds(aimed))?;
                let at = known.pixel(aimed);
                Some((*name, at.x, at.y))
            })
        });
        let (output, x, y) = exact.unwrap_or((output, x, y));
        self.pointer_seen(output, x.cast_signed(), y.cast_signed());
    }

    fn pointer_seen(&mut self, output: u32, x: i32, y: i32) {
        let known = self.cursor.move_to(output, x, y);
        let inside = |value: i32| {
            u32::try_from(value.max(0)).expect("invariant: the position is not negative")
        };
        let spot: Option<Spot> = self
            .outputs
            .get(&output)
            .and_then(OutputSlot::finished)
            .map(|output| output.spot(inside(x), inside(y)));
        if let Some(spot) = spot.filter(|_| known)
            && self.presence.pointer(Instant::now(), spot)
        {
            self.touch();
        }
    }

    fn obey(&mut self, order: Order) {
        match order {
            Order::Grab { display, reply } => self.grab(display, reply),
            Order::Decoded { display, result } => self.decoded(display, result),
            Order::PickKeyboard {
                action,
                group,
                reply,
            } => {
                let picked = self.pick_keyboard(&action, group);
                if reply.send(picked).is_err() {
                    tracing::debug!("the sender of desktop input left");
                }
            }
            Order::Act {
                action,
                group,
                reply,
            } => {
                let result = self.act(&action, group);
                if reply.send(result).is_err() {
                    tracing::debug!("the sender of desktop input left");
                }
            }
            Order::Read { reply } => self.read_clipboard(reply),
            Order::Write { item, reply } => {
                let result = self.write_clipboard(item);
                if reply.send(result).is_err() {
                    tracing::debug!("the writer of the clipboard left");
                }
            }
            Order::Ask { name, reply } => self.ask(name, reply),
            Order::Withdraw => self.withdraw(),
            Order::Injected { aimed } => match aimed {
                Some(spot) => self.presence.aim(Instant::now(), spot),
                None => self.presence.inject(Instant::now()),
            },
            Order::Activity { present: true } => {
                if self.presence.resumed(Instant::now()) {
                    self.touch();
                }
            }
            Order::Activity { present: false } => self.presence.idled(),
            Order::Pointed { spot } => {
                if self.presence.pointer(Instant::now(), spot) {
                    self.touch();
                }
            }
            Order::Share { viewers } => self.share_with(viewers),
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let ticking = self.presence.watching().then_some(self.tick_at);
        self.screens
            .values()
            .filter_map(Screen::deadline)
            .chain(ticking)
            .chain(self.hand_back)
            .chain(self.cursor_deadline())
            .min()
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if now >= self.tick_at {
            self.tick_at = now + TICK;
        }
        if self.presence.tick(now) {
            self.touch();
        }
        self.expire(now);
        self.renew_silent_cursors(now);
        self.hand_back(now);
    }
}

fn flush(connection: &Connection) -> Result<bool, WaylandError> {
    match connection.flush() {
        Ok(()) => Ok(false),
        Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => Ok(true),
        Err(error) => Err(error),
    }
}

async fn drive(
    connection: Connection,
    mut queue: EventQueue<Wire>,
    mut wire: Wire,
    mut orders: mpsc::UnboundedReceiver<Order>,
    socket: Async<OwnedFd>,
) -> Result<(), WireError> {
    loop {
        queue.dispatch_pending(&mut wire)?;
        wire.settle();
        let blocked = flush(&connection)?;
        let deadline = wire.deadline();
        tokio::select! {
            ready = socket.readable() => {
                ready.map_err(WireError::Wait)?;
                if let Some(guard) = connection.prepare_read() {
                    match guard.read() {
                        Ok(_) => {}
                        Err(WaylandError::Io(error))
                            if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            ready = socket.writable(), if blocked => ready.map_err(WireError::Wait)?,
            order = orders.recv() => match order {
                Some(order) => wire.obey(order),
                None => return Ok(()),
            },
            () = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => wire.tick(),
        }
    }
}

impl Engine {
    pub async fn open() -> Result<Self, WireError> {
        let (orders, inbox) = mpsc::unbounded_channel();
        let (view, seen) = watch::channel(View::default());
        let (stops, stopped) = watch::channel(0);
        let own = orders.downgrade();
        let (connection, queue, wire) =
            tokio::task::spawn_blocking(move || -> Result<_, WireError> {
                let connection = Connection::connect_to_env()?;
                let mut queue = connection.new_event_queue();
                let handle = queue.handle();
                connection.display().get_registry(&handle, ());
                let orders = own
                    .upgrade()
                    .expect("invariant: the engine keeps its own order channel while it opens");
                let mut wire = Wire::new(handle, orders, view, stops);
                queue.roundtrip(&mut wire)?;
                wire.equip()?;
                queue.roundtrip(&mut wire)?;
                queue.roundtrip(&mut wire)?;
                wire.settle();
                Ok((connection, queue, wire))
            })
            .await
            .map_err(WireError::Start)??;
        let controls = wire.virtual_pointer.is_some() && wire.keys.is_some();
        let clipboard = wire.globals.data.is_some();
        let idle = wire.idle.is_some();
        let descriptor = connection
            .backend()
            .poll_fd()
            .try_clone_to_owned()
            .map_err(WireError::Wait)?;
        let socket = Async::new(descriptor).map_err(WireError::Wait)?;
        tokio::spawn(async move {
            if let Err(error) = drive(connection, queue, wire, inbox, socket).await {
                tracing::error!(error = %diagnostics::chain(&error), "the Wayland connection ended");
            }
        });
        Ok(Self {
            orders,
            view: seen,
            stops: stopped,
            controls,
            clipboard,
            idle,
        })
    }
}

impl Wire {
    fn new(
        queue: QueueHandle<Self>,
        orders: mpsc::UnboundedSender<Order>,
        view: watch::Sender<View>,
        stops: watch::Sender<u64>,
    ) -> Self {
        Self {
            queue,
            globals: Globals::default(),
            outputs: BTreeMap::new(),
            layout: Layout::default(),
            published: false,
            screens: BTreeMap::new(),
            cursors: BTreeMap::new(),
            cursor: Cursor::default(),
            pointer: None,
            seat_keyboard: None,
            seat_group: 0,
            keyboard: None,
            virtual_pointer: None,
            keys: None,
            text: None,
            letters: TextKeys::default(),
            hand_back: None,
            wheel: super::wheel::Steps::default(),
            selection: Selection::default(),
            windows: Windows::default(),
            idle: None,
            presence: Presence::default(),
            measure: Measure::default(),
            orders,
            view,
            stops,
            started: Instant::now(),
            tick_at: Instant::now(),
        }
    }

    fn equip(&mut self) -> Result<(), WireError> {
        let missing = |interface| WireError::Missing { interface };
        if self.globals.compositor.is_none() {
            return Err(missing("wl_compositor"));
        }
        if self.globals.shm.is_none() {
            return Err(missing("wl_shm"));
        }
        let seat = self
            .globals
            .seat
            .clone()
            .ok_or_else(|| missing("wl_seat"))?;
        if let Some(pointers) = &self.globals.pointers {
            self.virtual_pointer =
                Some(pointers.create_virtual_pointer(Some(&seat), &self.queue, ()));
        }
        if let Some(keyboards) = &self.globals.keyboards {
            self.keys = Some(keyboards.create_virtual_keyboard(&seat, &self.queue, ()));
            self.text = Some(keyboards.create_virtual_keyboard(&seat, &self.queue, ()));
        }
        if let Some(idle) = &self.globals.idle {
            let settle = u32::try_from(SETTLE.as_millis())
                .expect("invariant: the idle time is under a minute");
            self.idle = Some(if idle.version() >= 2 {
                idle.get_input_idle_notification(settle, &seat, &self.queue, ())
            } else {
                idle.get_idle_notification(settle, &seat, &self.queue, ())
            });
        }
        self.watch_clipboard(&seat);
        Ok(())
    }
}

macro_rules! keep {
    ($slot:expr, $registry:expr, $name:expr, $offered:expr, $known:expr, $queue:expr) => {
        $slot = Some($registry.bind($name, $offered.min($known), $queue, ()))
    };
}

impl Dispatch<WlRegistry, ()> for Wire {
    fn event(
        wire: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _connection: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                let globals = &mut wire.globals;
                match interface.as_str() {
                    "wl_output" => {
                        let output = registry.bind(name, version.min(4), queue, name);
                        wire.outputs.insert(name, OutputSlot::new(output));
                    }
                    "wl_compositor" => {
                        keep!(globals.compositor, registry, name, version, 6, queue);
                    }
                    "wl_shm" => keep!(globals.shm, registry, name, version, 1, queue),
                    "wl_seat" if globals.seat.is_none() => {
                        keep!(globals.seat, registry, name, version, 7, queue);
                    }
                    "zxdg_output_manager_v1" => {
                        keep!(globals.xdg_outputs, registry, name, version, 3, queue);
                    }
                    "ext_output_image_capture_source_manager_v1" => {
                        keep!(globals.sources, registry, name, version, 1, queue);
                    }
                    "ext_image_copy_capture_manager_v1" => {
                        keep!(globals.copies, registry, name, version, 1, queue);
                    }
                    "zwlr_screencopy_manager_v1" => {
                        keep!(globals.screencopy, registry, name, version, 3, queue);
                    }
                    "zwlr_virtual_pointer_manager_v1" => {
                        keep!(globals.pointers, registry, name, version, 2, queue);
                    }
                    "zwp_virtual_keyboard_manager_v1" => {
                        keep!(globals.keyboards, registry, name, version, 1, queue);
                    }
                    "ext_data_control_manager_v1" => {
                        globals.data =
                            Some(DataControl::Standard(registry.bind(name, 1, queue, ())));
                    }
                    "zwlr_data_control_manager_v1" => {
                        if !matches!(globals.data, Some(DataControl::Standard(_))) {
                            globals.data = Some(DataControl::Wlroots(registry.bind(
                                name,
                                version.min(2),
                                queue,
                                (),
                            )));
                        }
                    }
                    "zwlr_layer_shell_v1" => {
                        keep!(globals.layers, registry, name, version, 4, queue);
                    }
                    "xdg_wm_base" => keep!(globals.shell, registry, name, version, 5, queue),
                    "ext_idle_notifier_v1" => {
                        keep!(globals.idle, registry, name, version, 2, queue);
                    }
                    "zwlr_output_power_manager_v1" => {
                        keep!(globals.power, registry, name, version, 1, queue);
                    }
                    name if name.starts_with("hyprland_") => wire.measure = Measure::Points,
                    _ => {}
                }
            }
            wl_registry::Event::GlobalRemove { name } => wire.output_removed(name),
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for Wire {
    fn event(
        wire: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _connection: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        {
            if capabilities.contains(wl_seat::Capability::Pointer) {
                if wire.pointer.is_none() {
                    wire.pointer = Some(seat.get_pointer(queue, ()));
                }
            } else if let Some(pointer) = wire.pointer.take() {
                wire.cursors.clear();
                wire.cursor = Cursor::default();
                pointer.release();
            }
            if capabilities.contains(wl_seat::Capability::Keyboard) {
                if wire.seat_keyboard.is_none() {
                    wire.seat_keyboard = Some(seat.get_keyboard(queue, ()));
                }
            } else if let Some(keyboard) = wire.seat_keyboard.take() {
                keyboard.release();
            }
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "newer versions of the protocol add events"
)]
impl Dispatch<WlKeyboard, ()> for Wire {
    fn event(
        wire: &mut Self,
        _keyboard: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } => wire.learn_keymap(&File::from(fd), size),
            wl_keyboard::Event::Modifiers { group, .. } => wire.seat_group = group,
            _ => {}
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for Wire {
    fn event(
        wire: &mut Self,
        _notification: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        (): &(),
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => wire.presence.idled(),
            ext_idle_notification_v1::Event::Resumed => {
                if wire.presence.resumed(Instant::now()) {
                    wire.touch();
                }
            }
            _ => {}
        }
    }
}

delegate_noop!(Wire: WlCompositor);
delegate_noop!(Wire: ignore WlShm);
delegate_noop!(Wire: WlShmPool);
delegate_noop!(Wire: ignore WlBuffer);
delegate_noop!(Wire: ZxdgOutputManagerV1);
delegate_noop!(Wire: ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(Wire: ExtImageCopyCaptureManagerV1);
delegate_noop!(Wire: ZwlrScreencopyManagerV1);
delegate_noop!(Wire: ZwlrVirtualPointerManagerV1);
delegate_noop!(Wire: ZwlrVirtualPointerV1);
delegate_noop!(Wire: ZwpVirtualKeyboardManagerV1);
delegate_noop!(Wire: ZwpVirtualKeyboardV1);
delegate_noop!(Wire: ZwlrLayerShellV1);
delegate_noop!(Wire: ExtIdleNotifierV1);
delegate_noop!(Wire: ZwlrOutputPowerManagerV1);
