use super::{
    engine::{Display, XError},
    monitors::Arrangement,
};
use crate::shared::platform::{
    Decision,
    linux::compositor::paint::{Card, Choice},
};
use tokio::sync::oneshot;
use x11rb::{
    connection::Connection as _,
    protocol::{
        Event,
        xproto::{
            ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask,
            Gcontext, ImageFormat, StackMode, Visibility, Window, WindowClass,
        },
    },
};

const PLAIN_DEPTH: u8 = 24;
const LEFT: u8 = 1;
const ROWS: usize = 64;

struct Shown {
    window: Window,
    context: Gcontext,
    card: Card,
    scale: u32,
    lit: Option<Choice>,
}

pub(super) struct Cards {
    display: Display,
    root: Window,
    depth: u8,
    prompt: Option<(Shown, oneshot::Sender<Decision>)>,
    sharing: Option<Shown>,
}

fn short(value: u32) -> u16 {
    u16::try_from(value).expect("invariant: a card is far smaller than an X11 window can be")
}

fn corner(card: &Card, scale: u32, arrangement: &Arrangement) -> Option<(i32, i32)> {
    let monitor = arrangement.first()?;
    let (width, height) = card.size();
    let along = |start: i32, length: u32, size: u32| {
        start + (length.saturating_sub(size * scale) / 2).cast_signed()
    };
    let x = along(monitor.x, monitor.extent.width, width);
    Some(match card {
        Card::Prompt { .. } => (x, along(monitor.y, monitor.extent.height, height)),
        Card::Sharing { .. } => (x, monitor.y + 8),
    })
}

impl Cards {
    pub(super) fn new(display: &Display, screen: usize) -> Self {
        let screen = &display.setup().roots[screen];
        Self {
            display: Display::clone(display),
            root: screen.root,
            depth: screen.root_depth,
            prompt: None,
            sharing: None,
        }
    }

    fn show(&self, card: Card, arrangement: &Arrangement) -> Result<Option<Shown>, XError> {
        if self.depth != PLAIN_DEPTH {
            return Err(XError::Pixels { depth: self.depth });
        }
        let scale = (arrangement.percent / 100).clamp(1, 4);
        let Some((x, y)) = corner(&card, scale, arrangement) else {
            return Ok(None);
        };
        let place = |value: i32| i16::try_from(value).expect("invariant: X11 places are 16 bits");
        let (width, height) = card.size();
        let window = self.display.generate_id()?;
        let context = self.display.generate_id()?;
        let events = EventMask::EXPOSURE
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION
            | EventMask::LEAVE_WINDOW
            | EventMask::VISIBILITY_CHANGE;
        self.display
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                window,
                self.root,
                place(x),
                place(y),
                short(width * scale),
                short(height * scale),
                0,
                WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new()
                    .override_redirect(1)
                    .event_mask(events),
            )?
            .check()?;
        self.display
            .create_gc(context, window, &CreateGCAux::new())?
            .check()?;
        self.display.map_window(window)?.check()?;
        let shown = Shown {
            window,
            context,
            card,
            scale,
            lit: None,
        };
        self.paint(&shown)?;
        Ok(Some(shown))
    }

    fn paint(&self, shown: &Shown) -> Result<(), XError> {
        let painting = shown.card.paint(shown.lit, shown.scale);
        let row = painting.width as usize * 4;
        for (index, rows) in painting.bgra.chunks(row * ROWS).enumerate() {
            let y = i16::try_from(index * ROWS).expect("invariant: a card is small");
            let height = u16::try_from(rows.len() / row).expect("invariant: a card is small");
            self.display.put_image(
                ImageFormat::Z_PIXMAP,
                shown.window,
                shown.context,
                short(painting.width),
                height,
                0,
                y,
                0,
                PLAIN_DEPTH,
                rows,
            )?;
        }
        Ok(())
    }

    fn close(&self, shown: &Shown) -> Result<(), XError> {
        self.display.free_gc(shown.context)?.check()?;
        self.display.destroy_window(shown.window)?.check()?;
        Ok(())
    }

    pub(super) fn ask(
        &mut self,
        name: String,
        reply: oneshot::Sender<Decision>,
        arrangement: &Arrangement,
    ) -> Result<(), XError> {
        self.withdraw()?;
        self.prompt = self
            .show(Card::Prompt { name }, arrangement)?
            .map(|shown| (shown, reply));
        Ok(())
    }

    pub(super) fn withdraw(&mut self) -> Result<(), XError> {
        match self.prompt.take() {
            Some((shown, _)) => self.close(&shown),
            None => Ok(()),
        }
    }

    pub(super) fn share(
        &mut self,
        viewers: usize,
        arrangement: &Arrangement,
    ) -> Result<(), XError> {
        if let Some(shown) = self.sharing.take() {
            self.close(&shown)?;
        }
        if viewers > 0 {
            self.sharing = self.show(Card::Sharing { viewers }, arrangement)?;
        }
        Ok(())
    }

    pub(super) fn rearranged(&self, arrangement: &Arrangement) -> Result<(), XError> {
        let cards = self
            .sharing
            .iter()
            .chain(self.prompt.as_ref().map(|(shown, _)| shown));
        for shown in cards {
            if let Some((x, y)) = corner(&shown.card, shown.scale, arrangement) {
                self.display
                    .configure_window(shown.window, &ConfigureWindowAux::new().x(x).y(y))?
                    .check()?;
            }
        }
        Ok(())
    }

    fn known(&mut self, window: Window) -> Option<&mut Shown> {
        self.sharing
            .iter_mut()
            .chain(self.prompt.as_mut().map(|(shown, _)| shown))
            .find(|shown| shown.window == window)
    }

    fn light(&mut self, window: Window, place: Option<(i16, i16)>) -> Result<(), XError> {
        let Some(shown) = self.known(window) else {
            return Ok(());
        };
        let lit = place.and_then(|(x, y)| choice(shown, x, y));
        if shown.lit == lit {
            return Ok(());
        }
        shown.lit = lit;
        let shown = self
            .sharing
            .iter()
            .chain(self.prompt.as_ref().map(|(shown, _)| shown))
            .find(|shown| shown.window == window)
            .expect("invariant: the card was just found");
        self.paint(shown)
    }

    fn chosen(&mut self, window: Window, x: i16, y: i16) -> Result<bool, XError> {
        let Some(choice) = self.known(window).and_then(|shown| choice(shown, x, y)) else {
            return Ok(false);
        };
        let decision = match choice {
            Choice::Stop => return Ok(true),
            Choice::Allow => Decision::Allow,
            Choice::Decline => Decision::Decline,
        };
        if let Some((shown, reply)) = self.prompt.take() {
            self.close(&shown)?;
            if reply.send(decision).is_err() {
                tracing::debug!("the viewer left before the prompt was answered");
            }
        }
        Ok(false)
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "x11rb lists every event of every X11 extension"
    )]
    pub(super) fn handle(&mut self, event: &Event) -> Result<bool, XError> {
        match event {
            Event::Expose(event) => {
                let shown = self
                    .sharing
                    .iter()
                    .chain(self.prompt.as_ref().map(|(shown, _)| shown))
                    .find(|shown| shown.window == event.window);
                if let Some(shown) = shown {
                    self.paint(shown)?;
                }
            }
            Event::VisibilityNotify(event) if event.state != Visibility::UNOBSCURED => {
                if self.known(event.window).is_some() {
                    self.display
                        .configure_window(
                            event.window,
                            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                        )?
                        .check()?;
                }
            }
            Event::MotionNotify(event) => {
                self.light(event.event, Some((event.event_x, event.event_y)))?;
            }
            Event::LeaveNotify(event) => self.light(event.event, None)?,
            Event::ButtonRelease(event) if event.detail == LEFT => {
                return self.chosen(event.event, event.event_x, event.event_y);
            }
            _ => {}
        }
        Ok(false)
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a card scale is a small whole number"
)]
fn choice(shown: &Shown, x: i16, y: i16) -> Option<Choice> {
    let scale = shown.scale as f32;
    shown.card.hit(f32::from(x) / scale, f32::from(y) / scale)
}
