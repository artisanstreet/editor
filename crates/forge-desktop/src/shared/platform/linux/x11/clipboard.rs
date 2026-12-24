use super::engine::{Display, XError};
use crate::shared::{
    ClipboardItem,
    platform::linux::compositor::wire::clipboard::{Kind, Reply, bytes, choose, mimes, receive},
};
use artisan_api::desktop::shared::{ClipboardFailure, IMAGE_LIMIT, TEXT_LIMIT};
use std::time::{Duration, Instant};
use x11rb::{
    connection::{Connection as _, RequestConnection as _},
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux,
            EventMask, PropMode, Property, PropertyNotifyEvent, SELECTION_NOTIFY_EVENT,
            SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
        },
    },
    wrapper::ConnectionExt as _,
};

const PATIENCE: Duration = Duration::from_secs(5);

x11rb::atom_manager! {
    pub(super) Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        INCR,
        ARTISAN_CLIPBOARD,
    }
}

enum Reading {
    Targets,
    Content(Kind),
    Pieces(Kind, Vec<u8>),
}

struct Reader {
    step: Reading,
    reply: Reply,
    until: Instant,
}

struct Sending {
    to: Window,
    property: Atom,
    target: Atom,
    sent: usize,
    item: std::rc::Rc<ClipboardItem>,
    until: Instant,
}

pub(super) struct Selections {
    display: Display,
    window: Window,
    atoms: Atoms,
    reader: Option<Reader>,
    own: Option<std::rc::Rc<ClipboardItem>>,
    sending: Vec<Sending>,
}

fn finish(reply: Reply, result: Result<ClipboardItem, ClipboardFailure>) {
    if reply.send(result).is_err() {
        tracing::debug!("the reader of the clipboard left");
    }
}

const fn limit(kind: Kind) -> usize {
    match kind {
        Kind::Text => TEXT_LIMIT,
        Kind::Image => IMAGE_LIMIT,
    }
}

impl Selections {
    pub(super) fn new(display: &Display, root: Window) -> Result<Self, XError> {
        let atoms = Atoms::new(&**display)?.reply()?;
        let window = display.generate_id()?;
        display
            .create_window(
                0,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )?
            .check()?;
        Ok(Self {
            display: Display::clone(display),
            window,
            atoms,
            reader: None,
            own: None,
            sending: Vec::new(),
        })
    }

    fn piece(&self) -> usize {
        (self.display.maximum_request_bytes() / 2).clamp(4096, 256 * 1024)
    }

    fn request(&self, target: Atom) -> Result<(), XError> {
        self.display
            .convert_selection(
                self.window,
                self.atoms.CLIPBOARD,
                target,
                self.atoms.ARTISAN_CLIPBOARD,
                x11rb::CURRENT_TIME,
            )?
            .check()?;
        Ok(())
    }

    pub(super) fn read(&mut self, reply: Reply) -> Result<(), XError> {
        if let Some(own) = &self.own {
            finish(reply, Ok(ClipboardItem::clone(own)));
            return Ok(());
        }
        let owner = self
            .display
            .get_selection_owner(self.atoms.CLIPBOARD)?
            .reply()?
            .owner;
        if owner == x11rb::NONE {
            finish(reply, Err(ClipboardFailure::Empty));
            return Ok(());
        }
        if let Some(earlier) = self.reader.take() {
            finish(earlier.reply, Err(ClipboardFailure::Failed));
        }
        self.request(self.atoms.TARGETS)?;
        self.reader = Some(Reader {
            step: Reading::Targets,
            reply,
            until: Instant::now() + PATIENCE,
        });
        Ok(())
    }

    pub(super) fn write(
        &mut self,
        item: ClipboardItem,
    ) -> Result<Result<(), ClipboardFailure>, XError> {
        self.display
            .set_selection_owner(self.window, self.atoms.CLIPBOARD, x11rb::CURRENT_TIME)?
            .check()?;
        let owner = self
            .display
            .get_selection_owner(self.atoms.CLIPBOARD)?
            .reply()?
            .owner;
        if owner != self.window {
            return Ok(Err(ClipboardFailure::Denied));
        }
        self.own = Some(std::rc::Rc::new(item));
        Ok(Ok(()))
    }

    pub(super) fn expire(&mut self) {
        let now = Instant::now();
        if self
            .reader
            .as_ref()
            .is_some_and(|reader| reader.until < now)
            && let Some(reader) = self.reader.take()
        {
            tracing::warn!("the clipboard owner did not answer");
            finish(reader.reply, Err(ClipboardFailure::Failed));
        }
        self.sending.retain(|sending| sending.until >= now);
    }

    fn take_property(&self) -> Result<(Atom, Vec<u8>), XError> {
        let words = u32::try_from(IMAGE_LIMIT / 4 + 1)
            .expect("invariant: the clipboard limit fits in 32 bits");
        let found = self
            .display
            .get_property(
                true,
                self.window,
                self.atoms.ARTISAN_CLIPBOARD,
                AtomEnum::ANY,
                0,
                words,
            )?
            .reply()?;
        Ok((found.type_, found.value))
    }

    fn targets(&self, value: &[u8]) -> Result<Vec<(Atom, String)>, XError> {
        value
            .as_chunks::<4>()
            .0
            .iter()
            .take(128)
            .map(|atom| {
                let atom = Atom::from_ne_bytes(*atom);
                let name = self.display.get_atom_name(atom)?.reply()?.name;
                Ok((atom, String::from_utf8_lossy(&name).into_owned()))
            })
            .collect()
    }

    fn arrived(&mut self, event: &SelectionNotifyEvent) -> Result<(), XError> {
        let Some(mut reader) = self
            .reader
            .take_if(|_| event.selection == self.atoms.CLIPBOARD)
        else {
            return Ok(());
        };
        if event.property == x11rb::NONE {
            finish(reader.reply, Err(ClipboardFailure::Empty));
            return Ok(());
        }
        let (kind, value) = self.take_property()?;
        match reader.step {
            Reading::Targets => {
                let targets = self.targets(&value)?;
                let names: Vec<_> = targets.iter().map(|(_, name)| name.clone()).collect();
                let Some((wanted, name)) = choose(&names) else {
                    finish(reader.reply, Err(ClipboardFailure::Empty));
                    return Ok(());
                };
                let target = targets
                    .iter()
                    .find(|(_, known)| known == name)
                    .map(|(atom, _)| *atom)
                    .expect("invariant: the chosen target was offered");
                self.request(target)?;
                reader.step = Reading::Content(wanted);
                self.reader = Some(reader);
            }
            Reading::Content(wanted) if kind == self.atoms.INCR => {
                reader.step = Reading::Pieces(wanted, Vec::new());
                self.reader = Some(reader);
            }
            Reading::Content(wanted) if value.len() > limit(wanted) => {
                finish(reader.reply, Err(ClipboardFailure::TooLarge));
            }
            Reading::Content(wanted) => finish(reader.reply, receive(wanted, value)),
            Reading::Pieces(..) => self.reader = Some(reader),
        }
        Ok(())
    }

    fn piece_arrived(&mut self) -> Result<(), XError> {
        if !matches!(
            &self.reader,
            Some(Reader {
                step: Reading::Pieces(..),
                ..
            })
        ) {
            return Ok(());
        }
        let (_, value) = self.take_property()?;
        let Some(mut reader) = self.reader.take() else {
            return Ok(());
        };
        let Reading::Pieces(kind, received) = &mut reader.step else {
            unreachable!("invariant: the reader was just seen receiving pieces");
        };
        if value.is_empty() {
            let result = receive(*kind, std::mem::take(received));
            finish(reader.reply, result);
        } else if received.len() + value.len() > limit(*kind) {
            finish(reader.reply, Err(ClipboardFailure::TooLarge));
        } else {
            received.extend(value);
            reader.until = Instant::now() + PATIENCE;
            self.reader = Some(reader);
        }
        Ok(())
    }

    fn supply(&mut self, event: &SelectionRequestEvent, property: Atom) -> Result<bool, XError> {
        let Some(own) = self.own.clone() else {
            return Ok(false);
        };
        let mut offered = vec![self.atoms.TARGETS];
        for mime in mimes(&own) {
            offered.push(
                self.display
                    .intern_atom(false, mime.as_bytes())?
                    .reply()?
                    .atom,
            );
        }
        let to = event.requestor;
        if event.target == self.atoms.TARGETS {
            self.display
                .change_property32(PropMode::REPLACE, to, property, AtomEnum::ATOM, &offered)?
                .check()?;
            return Ok(true);
        }
        if !offered.contains(&event.target) {
            return Ok(false);
        }
        let content = bytes(&own);
        if content.len() <= self.piece() {
            self.display
                .change_property8(PropMode::REPLACE, to, property, event.target, content)?
                .check()?;
            return Ok(true);
        }
        let length = u32::try_from(content.len()).expect("invariant: clipboard content is limited");
        self.display
            .change_window_attributes(
                to,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )?
            .check()?;
        self.display
            .change_property32(PropMode::REPLACE, to, property, self.atoms.INCR, &[length])?
            .check()?;
        self.sending.push(Sending {
            to,
            property,
            target: event.target,
            sent: 0,
            item: own,
            until: Instant::now() + PATIENCE,
        });
        Ok(true)
    }

    fn requested(&mut self, event: &SelectionRequestEvent) -> Result<(), XError> {
        let property = if event.property == x11rb::NONE {
            event.target
        } else {
            event.property
        };
        let supplied = self.supply(event, property)?;
        let answer = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: event.time,
            requestor: event.requestor,
            selection: event.selection,
            target: event.target,
            property: if supplied { property } else { x11rb::NONE },
        };
        self.display
            .send_event(false, event.requestor, EventMask::NO_EVENT, answer)?
            .check()?;
        Ok(())
    }

    fn send_more(&mut self, event: &PropertyNotifyEvent) -> Result<(), XError> {
        let piece = self.piece();
        let Some(index) = self
            .sending
            .iter()
            .position(|sending| sending.to == event.window && sending.property == event.atom)
        else {
            return Ok(());
        };
        let sending = &mut self.sending[index];
        let content = bytes(&sending.item);
        let end = (sending.sent + piece).min(content.len());
        let part = &content[sending.sent..end];
        self.display
            .change_property8(
                PropMode::REPLACE,
                sending.to,
                sending.property,
                sending.target,
                part,
            )?
            .check()?;
        let finished = part.is_empty();
        sending.sent = end;
        sending.until = Instant::now() + PATIENCE;
        if finished {
            self.sending.swap_remove(index);
        }
        Ok(())
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "x11rb lists every event of every X11 extension"
    )]
    pub(super) fn handle(&mut self, event: &Event) -> Result<(), XError> {
        let result = match event {
            Event::SelectionNotify(event) if event.requestor == self.window => self.arrived(event),
            Event::SelectionRequest(event) if event.owner == self.window => self.requested(event),
            Event::SelectionClear(event) if event.owner == self.window => {
                self.own = None;
                Ok(())
            }
            Event::PropertyNotify(event) if event.window == self.window => {
                if event.state == Property::NEW_VALUE && event.atom == self.atoms.ARTISAN_CLIPBOARD
                {
                    self.piece_arrived()
                } else {
                    Ok(())
                }
            }
            Event::PropertyNotify(event) if event.state == Property::DELETE => {
                self.send_more(event)
            }
            _ => Ok(()),
        };
        match result {
            Err(error) if error.vanished() => {
                tracing::debug!(error = %diagnostics::chain(&error), "a clipboard reader left");
                Ok(())
            }
            result => result,
        }
    }
}
