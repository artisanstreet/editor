mod input;
mod preferences;
mod session;
use preferences::{LayoutKeys, Preferences, Profile};

use crate::shell::host::Shell;
use crate::ui::kit::TextRole;
use aqua::images::{DecodedImage, ImageHandle};
use aqua::prelude::{InputEvent, ObservedWindowState};
use aqua::style::BackgroundPaint;
use aqua_core::{Key, NamedKey, Point, PointerButton};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Media},
    style::Style,
};
use artisan_api::desktop::{Button, Input, Poll, Quality};
use tokio::sync::mpsc;

const BAR: f32 = 48.0;

#[derive(Default)]
pub(super) struct Desktop {
    viewer: Option<Viewer>,
    intercepted: bool,
}

struct Viewer {
    client: crate::core::ForgeClient,
    name: String,
    profile: Profile,
    settings: Preferences,
    keys: input::Keys,
    binding: Option<input::Chord>,
    state: State,
    viewport: (f32, f32),
    scale: f32,
    offset: (f32, f32),
    pan: Option<Point>,
}

enum State {
    Ready,
    Failed(String),
    Active {
        sender: session::Queue,
        updates: session::Updates,
        display: Option<Display>,
    },
}

struct Display {
    images: std::collections::BTreeMap<(u32, u32), (u32, u32, ImageHandle)>,
    width: u32,
    height: u32,
}

impl Desktop {
    pub(super) fn intercept(
        &mut self,
        shell: &Shell,
        ui: &aqua::UiApp,
        event: &InputEvent,
    ) -> bool {
        self.intercepted = false;
        if input::toggle(event) {
            self.viewer = if self.viewer.is_some() {
                None
            } else {
                shell.core.active_host().map(Viewer::new)
            };
            self.intercepted = true;
        } else if let Some(viewer) = &mut self.viewer {
            let ready = !matches!(viewer.state, State::Active { .. });
            let clicked = |id: &str| {
                let InputEvent::PointerDown(pointer, PointerButton::Primary) = event else {
                    return false;
                };
                ui.find_debug_selector(id)
                    .and_then(|node| ui.tree().visual_rect(node))
                    .is_some_and(|rect| rect.contains(pointer.position))
            };
            if ready
                && (clicked("desktop-host")
                    || matches!(event,InputEvent::KeyDown(k) if k.key==Key::Named(NamedKey::Tab)&& !k.repeat))
            {
                let mut hosts = shell.core.hosts().map(|(_, host)| host);
                let first = shell.core.hosts().next().map(|(_, host)| host);
                if let Some(next) = hosts
                    .find(|host| host.id == viewer.profile.host)
                    .and_then(|_| hosts.next())
                    .or(first)
                {
                    *viewer = Viewer::new(next);
                }
            } else if ready && clicked("desktop-connect") {
                viewer.connect();
            } else if viewer.handle(event) {
                self.viewer = None
            }
            self.intercepted = true;
        }
        self.intercepted
    }

    pub(super) fn consumed(&mut self, event: &InputEvent, ctx: &mut aqua::AppCtx<'_>) -> bool {
        if self.intercepted
            && let Some(viewer) = &mut self.viewer
            && matches!(viewer.state, State::Active { .. })
            && let Some(copy) = input::clipboard(event)
        {
            if copy {
                viewer.send(Input::ReadClipboard)
            } else {
                match ctx.clipboard().get_text() {
                    Ok(Some(text)) if text.len() <= 8192 => {
                        viewer.send(Input::WriteClipboard { text })
                    }
                    Ok(Some(_)) => {
                        viewer.state = State::Failed("Clipboard text exceeds 8 KiB".into())
                    }
                    Ok(None) => tracing::debug!("no text on the clipboard"),
                    Err(error) => viewer.state = State::Failed(error.to_string()),
                }
            }
        }
        std::mem::take(&mut self.intercepted)
    }
    pub(super) fn active(&self) -> bool {
        self.viewer.is_some()
    }
    pub(super) fn streaming(&self) -> bool {
        self.viewer
            .as_ref()
            .is_some_and(|v| matches!(v.state, State::Active { .. }))
    }

    pub(super) fn update(&mut self, shell: &Shell, ctx: &mut aqua::AppCtx<'_>) -> bool {
        let Some(viewer) = self.viewer.as_mut() else {
            return false;
        };
        let State::Active {
            updates, display, ..
        } = &mut viewer.state
        else {
            return false;
        };
        match updates.try_recv() {
            Ok(Ok(session::Delivery::Clipboard(text))) => {
                if let Err(error) = ctx.clipboard().set_text(text) {
                    viewer.state = State::Failed(error.to_string());
                }
            }
            Ok(Ok(session::Delivery::Image {
                width,
                height,
                patches,
            })) => {
                if display
                    .as_ref()
                    .is_none_or(|current| current.width != width || current.height != height)
                {
                    *display = Some(Display {
                        width,
                        height,
                        images: std::collections::BTreeMap::new(),
                    });
                }
                let display = display
                    .as_mut()
                    .expect("invariant: the first patch creates a display");
                for patch in patches {
                    let pixels = patch.pixels;
                    let uploaded =
                        DecodedImage::from_rgba(pixels.width, pixels.height, pixels.data)
                            .map_err(|error| error.to_string())
                            .and_then(|image| {
                                shell
                                    .images()
                                    .insert(image)
                                    .map_err(|error| error.to_string())
                            });
                    match uploaded {
                        Ok(handle) => {
                            display
                                .images
                                .insert(patch.origin, (pixels.width, pixels.height, handle));
                        }
                        Err(error) => {
                            viewer.state = State::Failed(error);
                            return true;
                        }
                    }
                }
            }
            Ok(Err(error)) => viewer.state = State::Failed(error.to_string()),
            Err(mpsc::error::TryRecvError::Empty) => return false,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                viewer.state = State::Failed("Desktop connection closed".into())
            }
        }
        true
    }

    pub(super) fn build(&mut self, shell: &Shell, window: &ObservedWindowState) -> Option<Element> {
        let viewer = self.viewer.as_mut()?;
        let width = crate::measure::narrow(window.inner_size.width);
        let height = crate::measure::narrow(window.inner_size.height);
        viewer.viewport = (width, (height - BAR).max(1.0));
        viewer.scale = crate::measure::narrow(window.scale_factor);
        let theme = shell.preferences.theme();
        let label = |words: String, strong: bool| {
            let role = if strong {
                TextRole::LabelStrong
            } else {
                TextRole::Label
            };
            role.text(&theme, words)
                .hsl_color(
                    if strong {
                        theme.colors.text
                    } else {
                        theme.colors.text_muted
                    }
                    .to_reference_text_color(),
                )
                .build()
        };
        let center = Style::new()
            .align(AlignItems::CENTER)
            .justify(JustifyContent::CENTER);
        let mut bar =
            Container::row()
                .width(width)
                .height(BAR)
                .style(Style::new().background_paint(BackgroundPaint::Solid(
                    theme.colors.surface.to_reference_paint(),
                )));
        let labels = [
            format!("Picture   ·   {:?}", viewer.settings.quality),
            format!("Keys   ·   {:?}", viewer.settings.keyboard),
            viewer
                .settings
                .limit
                .mbps()
                .map_or_else(|| "No bandwidth limit".into(), |n| format!("{n} Mbps")),
            if viewer.settings.actual {
                "1∶1   ·   Middle drag"
            } else {
                "Fit to window"
            }
            .into(),
            String::from("Close  ×"),
        ];
        for title in labels {
            bar = bar.child(
                Container::new()
                    .width(width / 5.0)
                    .height(BAR)
                    .style(center.clone())
                    .child(label(title, true))
                    .build(),
            );
        }
        let content = match &viewer.state {
            State::Active {
                display: Some(display),
                ..
            } => {
                let layout = viewer.layout(display);
                Container::new()
                    .width(width)
                    .height(viewer.viewport.1)
                    .clip(true)
                    .child(
                        Container::new()
                            .width(layout.width)
                            .height(layout.height)
                            .style(Style::new().absolute_at(
                                Some(layout.x),
                                Some(layout.y),
                                None,
                                None,
                            ))
                            .children(display.images.iter().map(|(&(x, y), (w, h, image))| {
                                let width = *w as f32 * layout.scale;
                                let height = *h as f32 * layout.scale;
                                Container::new()
                                    .width(width)
                                    .height(height)
                                    .style(Style::new().absolute_at(
                                        Some(x as f32 * layout.scale),
                                        Some(y as f32 * layout.scale),
                                        None,
                                        None,
                                    ))
                                    .child(
                                        Media::new(image.clone())
                                            .width(width)
                                            .height(height)
                                            .fit(aqua_core::image::ImageFit::Contain)
                                            .build(),
                                    )
                                    .build()
                            }))
                            .build(),
                    )
                    .build()
            }
            state => {
                let (message, action) = match state {
                    State::Ready => (
                        match viewer.settings.quality {
                            Quality::Clarity => {
                                "Lossless text and colour at up to 60 fps. Slower connections reduce frame rate."
                            }
                            Quality::Balanced => {
                                "Up to 90 fps. Moving regions sharpen when motion stops."
                            }
                            Quality::Competitive => {
                                "Up to 240 fps. Moving regions use stronger compression."
                            }
                            Quality::Native => {
                                "Lossless updates at up to 120 fps. Best on a fast local network."
                            }
                        },
                        "Connect     ↵",
                    ),
                    State::Failed(reason) => (reason.as_str(), "Reconnect     ↵"),
                    State::Active { .. } => ("Connecting…", ""),
                };
                let route = if viewer.profile.path == crate::core::ForgePath::Relay {
                    "ADR · Plus required"
                } else {
                    "Direct"
                };
                let cycle = if shell.core.hosts().nth(1).is_some() {
                    "    ⇥"
                } else {
                    ""
                };
                let host = Container::row()
                    .height(40.0)
                    .padding(10.0)
                    .radius(9.0)
                    .style(center.clone().background_paint(BackgroundPaint::Solid(
                        theme.colors.raised.to_reference_paint(),
                    )))
                    .child(label(format!("{}   ·   {route}{cycle}", viewer.name), true))
                    .build()
                    .debug_selector("desktop-host");
                let help = match viewer.settings.keyboard {
                    LayoutKeys::Familiar => {
                        "Use your local layout. Ctrl shortcuts send Command outside Mac terminals."
                            .into()
                    }
                    LayoutKeys::Native => {
                        "Type with your local layout. Use Win for Command.".into()
                    }
                    LayoutKeys::Physical => {
                        "Send key presses and releases using the Mac key positions.".into()
                    }
                    LayoutKeys::Custom if viewer.binding.is_some() => {
                        "Press the replacement shortcut, or repeat the first to remove it.".into()
                    }
                    LayoutKeys::Custom => format!(
                        "{} mappings   ·   Press a shortcut to remap it. Win sends Command.",
                        viewer.settings.bindings.len()
                    ),
                };
                let connect = (!action.is_empty()).then(|| {
                    Container::new()
                        .width(160.0)
                        .height(38.0)
                        .radius(9.0)
                        .style(center.clone().background_paint(BackgroundPaint::Solid(
                            theme.colors.primary.to_reference_paint(),
                        )))
                        .child(
                            TextRole::LabelStrong
                                .text(&theme, action)
                                .hsl_color(theme.colors.primary_text.to_reference_text_color())
                                .build(),
                        )
                        .build()
                        .debug_selector("desktop-connect")
                });
                Container::column()
                    .width(width)
                    .height(viewer.viewport.1)
                    .style(center)
                    .gap(16.0)
                    .child(TextRole::Heading.text(&theme,"Remote desktop").build())
                    .child(host)
                    .child(label(message.into(),false))
                    .child(label(help,false))
                    .children(connect)
                    .child(label("Ctrl + Shift + D to return to the editor".into(),false))
                    .child(label("Ctrl + Shift + C to fetch clipboard text   ·   Ctrl + Shift + V to send it".into(),false))
                    .build()
            }
        };
        Some(
            Container::column()
                .width(width)
                .height(height)
                .style(Style::new().background_paint(BackgroundPaint::Solid(
                    theme.colors.background.to_reference_paint(),
                )))
                .child(bar.build())
                .child(content)
                .build(),
        )
    }
}

impl Viewer {
    fn new(host: &crate::core::HostData) -> Self {
        let profile = Profile {
            host: host.id.clone(),
            path: host.client.path(),
        };
        let (settings, state) = match profile.load() {
            Ok(settings) => (settings, State::Ready),
            Err(error) => (Preferences::default(), State::Failed(error.to_string())),
        };
        Viewer {
            client: host.client.clone(),
            name: host.name.clone(),
            profile,
            settings,
            keys: input::Keys::default(),
            binding: None,
            state,
            viewport: (0.0, 0.0),
            scale: 1.0,
            offset: (0.0, 0.0),
            pan: None,
        }
    }
    fn connect(&mut self) {
        let (sender, updates) = session::start(self.client.clone(), self.poll(Vec::new()));
        self.state = State::Active {
            sender,
            updates,
            display: None,
        };
    }
    fn poll(&self, events: Vec<Input>) -> Poll {
        Poll {
            capture: true,
            quality: self.settings.quality,
            keyboard: self.settings.keyboard.mode(),
            mbps: self.settings.limit.mbps(),
            events,
        }
    }
    fn handle(&mut self, event: &InputEvent) -> bool {
        if let InputEvent::PointerDown(p, PointerButton::Primary) = event
            && p.position.y < BAR
        {
            if p.position.x < self.viewport.0 / 5.0 {
                self.settings.quality = match self.settings.quality {
                    Quality::Clarity => Quality::Balanced,
                    Quality::Balanced => Quality::Competitive,
                    Quality::Competitive => Quality::Native,
                    Quality::Native => Quality::Clarity,
                };
            } else if p.position.x < self.viewport.0 * 0.4 {
                self.settings.keyboard = match self.settings.keyboard {
                    LayoutKeys::Familiar => LayoutKeys::Native,
                    LayoutKeys::Native => LayoutKeys::Physical,
                    LayoutKeys::Physical => LayoutKeys::Custom,
                    LayoutKeys::Custom => LayoutKeys::Familiar,
                };
            } else if p.position.x < self.viewport.0 * 0.6 {
                self.settings.limit = self.settings.limit.next();
            } else if p.position.x < self.viewport.0 * 0.8 {
                self.settings.actual = !self.settings.actual;
                self.offset = (0.0, 0.0);
                self.pan = None;
            } else {
                return true;
            }
            self.keys.clear();
            self.binding = None;
            if let Err(error) = self.profile.save(self.settings.clone()) {
                self.state = State::Failed(error.to_string());
            }
            self.send(Input::Reset);
            return false;
        }
        let State::Active { display, .. } = &self.state else {
            if let InputEvent::KeyDown(k) = event {
                if k.key == Key::Named(NamedKey::Escape) {
                    return true;
                }
                if k.key == Key::Named(NamedKey::Enter) && !k.repeat {
                    self.connect();
                } else if self.settings.keyboard == LayoutKeys::Custom
                    && let Some(chord) = input::Chord::shortcut(event)
                {
                    if let Some(source) = self.binding.take() {
                        self.settings.bindings.retain(|(from, _)| *from != source);
                        if source != chord {
                            self.settings.bindings.push((source, chord));
                        }
                        if let Err(error) = self.profile.save(self.settings.clone()) {
                            self.state = State::Failed(error.to_string())
                        }
                    } else {
                        self.binding = Some(chord)
                    }
                }
            }
            return false;
        };
        if input::clipboard(event).is_some() {
            return false;
        }
        if let Some(display) = display {
            if self.settings.actual {
                match event {
                    InputEvent::PointerDown(p, PointerButton::Middle) => {
                        self.pan = Some(p.position);
                        return false;
                    }
                    InputEvent::PointerMove(p) if self.pan.is_some() => {
                        let previous = self
                            .pan
                            .replace(p.position)
                            .expect("invariant: middle drag has a previous pointer");
                        let layout = self.layout(display);
                        self.offset = (
                            layout.x + p.position.x - previous.x,
                            layout.y + p.position.y - previous.y,
                        );
                        return false;
                    }
                    InputEvent::PointerUp(_, PointerButton::Middle) => {
                        self.pan = None;
                        return false;
                    }
                    InputEvent::PointerCancel { .. } | InputEvent::Focused(false) => {
                        self.pan = None
                    }
                    _ => {}
                }
            }
            let layout = self.layout(display);
            let point = |at| layout.position(self.viewport, at);
            let action = match event {
                InputEvent::PointerMove(p) => point(p.position).map(|(x, y)| Input::Move { x, y }),
                InputEvent::PointerDown(p, b) | InputEvent::PointerUp(p, b) => {
                    let button = match b {
                        PointerButton::Primary => Button::Left,
                        PointerButton::Middle => Button::Middle,
                        PointerButton::Secondary => Button::Right,
                        PointerButton::Extra(_) => return false,
                    };
                    let down = matches!(event, InputEvent::PointerDown(..));
                    point(p.position)
                        .map(|(x, y)| Input::Click { x, y, button, down })
                        .or_else(|| (!down).then_some(Input::Reset))
                }
                InputEvent::Scroll { delta, .. } => Some(Input::Wheel {
                    x: delta.x.round() as i32,
                    y: delta.y.round() as i32,
                }),
                _ => self.keys.action(
                    event,
                    self.settings.keyboard.mode(),
                    if self.settings.keyboard == LayoutKeys::Custom {
                        &self.settings.bindings
                    } else {
                        &[]
                    },
                ),
            };
            if let Some(action) = action {
                self.send(action)
            }
        }
        false
    }

    fn layout(&self, display: &Display) -> Layout {
        Layout::new(
            self.viewport,
            (display.width, display.height),
            self.settings.actual.then_some(self.scale),
            self.offset,
        )
    }
    fn send(&mut self, event: Input) {
        if let State::Active { sender, .. } = &self.state
            && let Err(error) = sender.push(self.poll(vec![event]))
        {
            self.state = State::Failed(format!("Desktop input stopped ({error})"));
        }
    }
}

struct Layout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    scale: f32,
}
impl Layout {
    fn new(view: (f32, f32), source: (u32, u32), actual: Option<f32>, offset: (f32, f32)) -> Self {
        let (w, h) = (source.0 as f32, source.1 as f32);
        let scale = actual.map_or_else(|| (view.0 / w).min(view.1 / h), f32::recip);
        let axis = |available: f32, extent: f32, pan: f32| {
            let space = available - extent * scale;
            let origin = if space >= 0.0 {
                space / 2.0
            } else {
                pan.clamp(space, 0.0)
            };
            actual.map_or(origin, |factor| (origin * factor).round() / factor)
        };
        Self {
            x: axis(view.0, w, offset.0),
            y: axis(view.1, h, offset.1),
            width: w * scale,
            height: h * scale,
            scale,
        }
    }

    fn position(&self, view: (f32, f32), point: Point) -> Option<(u32, u32)> {
        let x = point.x - self.x;
        let y = point.y - BAR - self.y;
        ((0.0..view.0).contains(&point.x)
            && (BAR..BAR + view.1).contains(&point.y)
            && (0.0..self.width).contains(&x)
            && (0.0..self.height).contains(&y))
        .then_some(((x / self.scale) as u32, (y / self.scale) as u32))
    }
}

#[cfg(test)]
#[path = "../../../tests/shell/root/desktop.rs"]
mod tests;
