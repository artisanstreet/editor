use super::side::Kind;
use crate::shared::platform::linux::{
    compositor::{
        keyboard::{Keyboard, KeymapError, generated},
        wire::input::read_keymap,
    },
    x11,
};
use kbvm::xkb::{Context, diagnostic::WriteToLog, rmlvo::Group};
use std::{
    fs::File,
    time::{Duration, Instant},
};
use wayland_client::{
    ConnectError, Connection, Dispatch, DispatchError, QueueHandle, WEnum,
    protocol::{
        wl_keyboard::{self, WlKeyboard},
        wl_registry::{self, WlRegistry},
        wl_seat::{self, WlSeat},
    },
};

const FRESH: Duration = Duration::from_secs(5);
const RECENT: Duration = Duration::from_secs(1);
const CAPS_LOCK: u16 = 58;
const LOCK: u32 = 2;

#[derive(Debug, thiserror::Error)]
pub(super) enum LearnError {
    #[error("connect to the Wayland compositor")]
    Connect(#[from] ConnectError),
    #[error("ask the Wayland compositor for its keyboard")]
    Exchange(#[from] DispatchError),
    #[error("read the keyboard layout of the compositor")]
    Read(#[source] std::io::Error),
    #[error("the compositor has no keyboard layout")]
    Silent,
    #[error("ask the X11 server for its keyboard layout")]
    X11(#[source] std::io::Error),
    #[error("ask the system for its keyboard layout")]
    System(#[from] zbus::Error),
    #[error("understand the keyboard layout")]
    Understand(#[from] KeymapError),
}

#[derive(Default)]
struct Asking {
    seat: Option<WlSeat>,
    source: Option<Result<String, std::io::Error>>,
}

impl Dispatch<WlRegistry, ()> for Asking {
    fn event(
        state: &mut Self,
        proxy: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _conn: &Connection,
        qhandle: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == "wl_seat"
            && state.seat.is_none()
        {
            state.seat = Some(proxy.bind(name, version.min(7), qhandle, ()));
        }
    }
}

impl Dispatch<WlSeat, ()> for Asking {
    fn event(
        _state: &mut Self,
        proxy: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _conn: &Connection,
        qhandle: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
            && capabilities.contains(wl_seat::Capability::Keyboard)
        {
            proxy.get_keyboard(qhandle, ());
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Asking {
    fn event(
        state: &mut Self,
        _keyboard: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap {
            format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
            fd,
            size,
        } = event
        {
            state.source = Some(read_keymap(&File::from(fd), size));
        }
    }
}

fn from_wayland() -> Result<Keyboard, LearnError> {
    let connection = Connection::connect_to_env()?;
    let mut queue = connection.new_event_queue();
    connection.display().get_registry(&queue.handle(), ());
    let mut asking = Asking::default();
    for _ in 0..4 {
        queue.roundtrip(&mut asking)?;
        if asking.source.is_some() {
            break;
        }
    }
    let source = asking
        .source
        .ok_or(LearnError::Silent)?
        .map_err(LearnError::Read)?;
    if generated(&source) {
        return Err(LearnError::Silent);
    }
    Ok(Keyboard::new(source)?)
}

fn from_x11() -> Result<Keyboard, LearnError> {
    let source = x11::keymap().map_err(LearnError::X11)?;
    Ok(Keyboard::new(source)?)
}

async fn from_system() -> Result<Keyboard, LearnError> {
    let bus = zbus::Connection::system().await?;
    let locale = zbus::Proxy::new(
        &bus,
        "org.freedesktop.locale1",
        "/org/freedesktop/locale1",
        "org.freedesktop.locale1",
    )
    .await?;
    let read = async |name: &str| locale.get_property::<String>(name).await;
    let names = Names {
        layout: read("X11Layout").await?,
        model: read("X11Model").await?,
        variant: read("X11Variant").await?,
        options: read("X11Options").await?,
    };
    Ok(Keyboard::new(names.keymap())?)
}

#[derive(Clone, Debug, Default)]
pub(super) struct Names {
    pub(super) layout: String,
    pub(super) model: String,
    pub(super) variant: String,
    pub(super) options: String,
}

impl Names {
    pub(super) fn keymap(&self) -> String {
        let groups: Vec<_> =
            Group::from_layouts_and_variants(&self.layout, &self.variant).collect();
        let options: Vec<_> = self
            .options
            .split(',')
            .filter(|option| !option.is_empty())
            .collect();
        Context::default()
            .keymap_from_names(
                WriteToLog,
                None,
                Some(self.model.as_str()).filter(|model| !model.is_empty()),
                (!self.layout.is_empty()).then_some(groups.as_slice()),
                Some(&options),
            )
            .format()
            .to_string()
    }
}

#[derive(Debug)]
pub(super) struct Keymap {
    keyboard: Keyboard,
    learned: Instant,
}

impl Keymap {
    pub(super) fn fresh(&self) -> bool {
        self.learned.elapsed() < FRESH
    }

    pub(super) async fn learn(kind: Kind, earlier: Option<Self>) -> Result<Self, LearnError> {
        let shown = match kind {
            Kind::Gnome | Kind::Kde | Kind::Wayland => tokio::task::spawn_blocking(from_wayland)
                .await
                .expect("invariant: reading the keyboard layout does not panic"),
            Kind::X11 => tokio::task::spawn_blocking(from_x11)
                .await
                .expect("invariant: reading the keyboard layout does not panic"),
            Kind::Text => Err(LearnError::Silent),
        };
        let keyboard = match shown {
            Ok(keyboard) => keyboard,
            Err(error) => {
                tracing::info!(error = %diagnostics::chain(&error), "use the keyboard layout of the system");
                from_system().await?
            }
        };
        let learned = Instant::now();
        Ok(match earlier {
            Some(earlier) if earlier.keyboard.source() == keyboard.source() => {
                Self { learned, ..earlier }
            }
            Some(_) | None => Self { keyboard, learned },
        })
    }

    pub(super) fn pressed(&mut self, code: u16, down: bool) {
        self.keyboard.press(code, down);
    }

    pub(super) fn ready(&mut self, group: Option<u32>, capital: bool) -> &Keyboard {
        if let Some(group) = group {
            self.keyboard.start_from(group);
        }
        if (self.keyboard.held().locked & LOCK != 0) != capital {
            self.keyboard.press(CAPS_LOCK, true);
            self.keyboard.press(CAPS_LOCK, false);
        }
        &self.keyboard
    }
}

#[derive(Debug)]
pub(super) struct Groups {
    kind: Kind,
    asked: Option<(Instant, Option<u32>)>,
}

pub(super) fn mru_group(sources: &str, recent: &str) -> Option<u32> {
    let split = |text: &str| -> Vec<String> {
        text.split("('")
            .skip(1)
            .filter_map(|source| source.split_once("')"))
            .map(|(source, _)| source.to_owned())
            .collect()
    };
    let sources = split(sources);
    let latest = split(recent).into_iter().next()?;
    let index = sources.iter().position(|source| *source == latest)?;
    u32::try_from(index).ok()
}

async fn gnome() -> Result<Option<u32>, std::io::Error> {
    let read = |name: &'static str| async move {
        let output = tokio::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.input-sources", name])
            .kill_on_drop(true)
            .output()
            .await?;
        Ok::<_, std::io::Error>(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    Ok(mru_group(
        &read("sources").await?,
        &read("mru-sources").await?,
    ))
}

async fn kde() -> Result<u32, zbus::Error> {
    let bus = zbus::Connection::session().await?;
    let keyboard = zbus::Proxy::new(
        &bus,
        "org.kde.keyboard",
        "/Layouts",
        "org.kde.KeyboardLayouts",
    )
    .await?;
    keyboard.call("getLayout", &()).await
}

impl Groups {
    pub(super) const fn new(kind: Kind) -> Self {
        Self { kind, asked: None }
    }

    pub(super) const fn kind(&self) -> Kind {
        self.kind
    }

    pub(super) async fn active(&mut self) -> Option<u32> {
        if let Some((asked, group)) = self.asked
            && asked.elapsed() < RECENT
        {
            return group;
        }
        let group = match self.kind {
            Kind::Gnome => match gnome().await {
                Ok(group) => group,
                Err(error) => {
                    tracing::info!(%error, "ask GNOME for its keyboard layout");
                    None
                }
            },
            Kind::Kde => match kde().await {
                Ok(group) => Some(group),
                Err(error) => {
                    tracing::info!(error = %diagnostics::chain(&error), "ask KDE for its keyboard layout");
                    None
                }
            },
            Kind::X11 => match x11::group() {
                Ok(group) => Some(group),
                Err(error) => {
                    tracing::info!(error = %diagnostics::chain(&error), "ask X11 for its keyboard layout");
                    None
                }
            },
            Kind::Wayland | Kind::Text => None,
        };
        self.asked = Some((Instant::now(), group));
        group
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/drm/keymap.rs"]
mod tests;
