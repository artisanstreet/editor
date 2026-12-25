use super::{Memory, Wire, input::picture};
use crate::shared::platform::{
    Decision,
    linux::compositor::paint::{Card, Choice},
};
use tokio::sync::oneshot;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{
        wl_pointer::{self, ButtonState},
        wl_surface::{self, WlSurface},
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer,
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};

const LEFT_BUTTON: u32 = 0x110;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Prompt,
    Sharing,
}

enum Role {
    Layer(ZwlrLayerSurfaceV1),
    Toplevel(XdgSurface, XdgToplevel),
}

struct Window {
    surface: WlSurface,
    role: Role,
    card: Card,
    scale: u32,
    configured: bool,
    lit: Option<Choice>,
    shown: Option<Memory>,
    previous: Option<Memory>,
}

impl Drop for Window {
    fn drop(&mut self) {
        match &self.role {
            Role::Layer(layer) => layer.destroy(),
            Role::Toplevel(shell, toplevel) => {
                toplevel.destroy();
                shell.destroy();
            }
        }
        self.surface.destroy();
    }
}

#[derive(Default)]
pub(crate) struct Windows {
    prompt: Option<(Window, oneshot::Sender<Decision>)>,
    sharing: Option<Window>,
    hover: Option<(Place, f32, f32)>,
}

impl Windows {
    fn get(&mut self, place: Place) -> Option<&mut Window> {
        match place {
            Place::Prompt => self.prompt.as_mut().map(|(window, _)| window),
            Place::Sharing => self.sharing.as_mut(),
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "newer versions of the protocol add events"
)]
impl Wire {
    fn window(&self, place: Place, card: Card) -> Option<Window> {
        let compositor = self.globals.compositor.as_ref()?;
        let surface = compositor.create_surface(&self.queue, place);
        let (width, height) = card.size();
        let role = if let Some(layers) = &self.globals.layers {
            let layer = layers.get_layer_surface(
                &surface,
                None,
                Layer::Overlay,
                "artisan-remote-desktop".to_owned(),
                &self.queue,
                place,
            );
            layer.set_size(width, height);
            layer.set_exclusive_zone(0);
            layer.set_anchor(match place {
                Place::Prompt => Anchor::empty(),
                Place::Sharing => Anchor::Top,
            });
            layer.set_margin(8, 0, 0, 0);
            Role::Layer(layer)
        } else {
            let base = self.globals.shell.as_ref()?;
            let shell = base.get_xdg_surface(&surface, &self.queue, place);
            let toplevel = shell.get_toplevel(&self.queue, place);
            let side =
                |length: u32| i32::try_from(length).expect("invariant: a sharing window is small");
            toplevel.set_title("Artisan Remote Desktop".to_owned());
            toplevel.set_app_id("street.artisan.desktop-helper".to_owned());
            toplevel.set_min_size(side(width), side(height));
            toplevel.set_max_size(side(width), side(height));
            Role::Toplevel(shell, toplevel)
        };
        surface.commit();
        Some(Window {
            surface,
            role,
            card,
            scale: 1,
            configured: false,
            lit: None,
            shown: None,
            previous: None,
        })
    }

    pub(super) fn ask(&mut self, name: String, reply: oneshot::Sender<Decision>) {
        if let Some(window) = self.window(Place::Prompt, Card::Prompt { name }) {
            self.windows.prompt = Some((window, reply));
        } else {
            tracing::error!("the compositor offers no way to show a question");
        }
    }

    pub(super) fn withdraw(&mut self) {
        self.windows.prompt = None;
        if matches!(self.windows.hover, Some((Place::Prompt, ..))) {
            self.windows.hover = None;
        }
    }

    pub(super) fn share_with(&mut self, viewers: usize) {
        if viewers == 0 {
            self.windows.sharing = None;
            if matches!(self.windows.hover, Some((Place::Sharing, ..))) {
                self.windows.hover = None;
            }
            return;
        }
        let card = Card::Sharing { viewers };
        if self
            .windows
            .sharing
            .as_ref()
            .is_some_and(|window| window.card == card)
        {
            return;
        }
        if self.globals.layers.is_none() {
            return;
        }
        match self.windows.sharing.as_mut() {
            Some(window) => {
                let (width, height) = card.size();
                window.card = card;
                if let Role::Layer(layer) = &window.role {
                    layer.set_size(width, height);
                    window.configured = false;
                    window.surface.commit();
                }
            }
            None => self.windows.sharing = self.window(Place::Sharing, card),
        }
    }

    fn draw(&mut self, place: Place) {
        let Some(window) = self.windows.get(place).filter(|window| window.configured) else {
            return;
        };
        let (card, lit, scale) = (window.card.clone(), window.lit, window.scale);
        let painting = card.paint(lit, scale);
        let side =
            |length: u32| i32::try_from(length).expect("invariant: a sharing window is small");
        let extent = (
            side(painting.width),
            side(painting.height),
            side(painting.width) * 4,
        );
        let Some(memory) = picture(self, &painting.bgra, extent) else {
            return;
        };
        let Some(window) = self.windows.get(place) else {
            return;
        };
        window.surface.set_buffer_scale(side(scale));
        window.surface.attach(Some(&memory.buffer), 0, 0);
        window.surface.damage_buffer(0, 0, extent.0, extent.1);
        window.surface.commit();
        window.previous = window.shown.replace(memory);
    }

    fn decide(&mut self, choice: Choice) {
        let decision = match choice {
            Choice::Allow => Decision::Allow,
            Choice::Decline => Decision::Decline,
            Choice::Stop => {
                self.share_with(0);
                self.stops.send_modify(|stops| *stops += 1);
                return;
            }
        };
        if let Some((window, reply)) = self.windows.prompt.take() {
            drop(window);
            self.withdraw();
            if reply.send(decision).is_err() {
                tracing::debug!("the viewer left before the prompt was answered");
            }
        }
    }

    pub(super) fn window_pointer(&mut self, event: wl_pointer::Event) {
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                let place = [Place::Prompt, Place::Sharing].into_iter().find(|place| {
                    self.windows
                        .get(*place)
                        .is_some_and(|window| window.surface == surface)
                });
                self.windows.hover =
                    place.map(|place| (place, narrow(surface_x), narrow(surface_y)));
            }
            wl_pointer::Event::Leave { .. } => {
                if let Some((place, ..)) = self.windows.hover.take() {
                    self.light(place, None);
                }
                return;
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if let Some((_, x, y)) = &mut self.windows.hover {
                    (*x, *y) = (narrow(surface_x), narrow(surface_y));
                }
            }
            wl_pointer::Event::Button {
                button: LEFT_BUTTON,
                state: WEnum::Value(ButtonState::Released),
                ..
            } => {
                if let Some(choice) = self.aimed() {
                    self.decide(choice);
                }
                return;
            }
            _ => return,
        }
        let choice = self.aimed();
        if let Some((place, ..)) = self.windows.hover {
            self.light(place, choice);
        }
    }

    fn aimed(&mut self) -> Option<Choice> {
        let (place, x, y) = self.windows.hover?;
        self.windows.get(place)?.card.hit(x, y)
    }

    fn light(&mut self, place: Place, choice: Option<Choice>) {
        let changed = self.windows.get(place).is_some_and(|window| {
            let changed = window.lit != choice;
            window.lit = choice;
            changed
        });
        if changed {
            self.draw(place);
        }
    }

    fn configured(&mut self, place: Place) {
        if let Some(window) = self.windows.get(place) {
            window.configured = true;
        }
        self.draw(place);
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "positions inside a small window"
)]
const fn narrow(value: f64) -> f32 {
    value as f32
}

impl Dispatch<WlSurface, Place> for Wire {
    fn event(
        wire: &mut Self,
        _surface: &WlSurface,
        event: wl_surface::Event,
        place: &Place,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event
            && let Ok(scale) = u32::try_from(factor.clamp(1, 4))
            && let Some(window) = wire.windows.get(*place)
            && window.scale != scale
        {
            window.scale = scale;
            wire.draw(*place);
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, Place> for Wire {
    fn event(
        wire: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        place: &Place,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, .. } => {
                layer.ack_configure(serial);
                wire.configured(*place);
            }
            zwlr_layer_surface_v1::Event::Closed => match place {
                Place::Prompt => wire.decide(Choice::Decline),
                Place::Sharing => wire.share_with(0),
            },
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, Place> for Wire {
    fn event(
        wire: &mut Self,
        shell: &XdgSurface,
        event: xdg_surface::Event,
        place: &Place,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            shell.ack_configure(serial);
            wire.configured(*place);
        }
    }
}

impl Dispatch<XdgToplevel, Place> for Wire {
    fn event(
        wire: &mut Self,
        _toplevel: &XdgToplevel,
        event: xdg_toplevel::Event,
        _place: &Place,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        if matches!(event, xdg_toplevel::Event::Close) {
            wire.decide(Choice::Decline);
        }
    }
}

impl Dispatch<XdgWmBase, ()> for Wire {
    fn event(
        _wire: &mut Self,
        base: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}
