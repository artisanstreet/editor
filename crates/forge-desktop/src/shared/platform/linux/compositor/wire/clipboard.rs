use super::Wire;
use crate::shared::ClipboardItem;
use artisan_api::desktop::shared::{ClipboardFailure, ClipboardText, IMAGE_LIMIT, TEXT_LIMIT};
use image::{ImageFormat, ImageReader, Limits};
use std::{io::Cursor, os::fd::OwnedFd, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::unix::pipe,
    sync::oneshot,
    time::timeout,
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, event_created_child, protocol::wl_seat::WlSeat,
};
use wayland_protocols::ext::data_control::v1::client as standard;
use wayland_protocols_wlr::data_control::v1::client as wlroots;

const TRANSFER: Duration = Duration::from_secs(5);
const LARGEST_SIDE: u32 = 16_384;
const TEXTS: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];
const IMAGES: [&str; 3] = ["image/png", "image/jpeg", "image/jpg"];

pub(crate) type Reply = oneshot::Sender<Result<ClipboardItem, ClipboardFailure>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Image,
}

pub(crate) fn choose(offered: &[String]) -> Option<(Kind, &str)> {
    let first = |known: &[&str]| {
        known
            .iter()
            .find_map(|wanted| {
                offered
                    .iter()
                    .find(|mime| mime.eq_ignore_ascii_case(wanted))
            })
            .map(String::as_str)
    };
    first(&TEXTS)
        .map(|mime| (Kind::Text, mime))
        .or_else(|| first(&IMAGES).map(|mime| (Kind::Image, mime)))
}

pub(crate) const fn mimes(item: &ClipboardItem) -> &'static [&'static str] {
    match item {
        ClipboardItem::Text(_) => &TEXTS,
        ClipboardItem::Png(_) => &["image/png"],
    }
}

pub(crate) fn bytes(item: &ClipboardItem) -> &[u8] {
    match item {
        ClipboardItem::Text(text) => text.as_str().as_bytes(),
        ClipboardItem::Png(png) => png,
    }
}

pub(crate) fn receive(kind: Kind, received: Vec<u8>) -> Result<ClipboardItem, ClipboardFailure> {
    if received.is_empty() {
        return Err(ClipboardFailure::Empty);
    }
    match kind {
        Kind::Text => {
            let text = String::from_utf8(received).map_err(|error| {
                tracing::warn!(%error, "read clipboard text");
                ClipboardFailure::Failed
            })?;
            ClipboardText::try_from(text)
                .map(ClipboardItem::Text)
                .map_err(|error| {
                    tracing::debug!(%error, "read clipboard text");
                    ClipboardFailure::TooLarge
                })
        }
        Kind::Image if received.starts_with(b"\x89PNG\r\n\x1a\n") => {
            Ok(ClipboardItem::Png(received))
        }
        Kind::Image => {
            let convert = || -> Result<Vec<u8>, image::ImageError> {
                let mut reader = ImageReader::new(Cursor::new(received)).with_guessed_format()?;
                let mut limits = Limits::default();
                limits.max_image_width = Some(LARGEST_SIDE);
                limits.max_image_height = Some(LARGEST_SIDE);
                reader.limits(limits);
                let mut png = Vec::new();
                reader
                    .decode()?
                    .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)?;
                Ok(png)
            };
            match convert() {
                Ok(png) if png.len() > IMAGE_LIMIT => Err(ClipboardFailure::TooLarge),
                Ok(png) => Ok(ClipboardItem::Png(png)),
                Err(error) => {
                    tracing::warn!(%error, "convert a clipboard image");
                    Err(ClipboardFailure::Failed)
                }
            }
        }
    }
}

pub(crate) async fn drain(kind: Kind, pipe: OwnedFd) -> Result<ClipboardItem, ClipboardFailure> {
    let failed = |error: &std::io::Error| {
        tracing::warn!(%error, "receive the clipboard");
        ClipboardFailure::Failed
    };
    let limit = match kind {
        Kind::Text => TEXT_LIMIT,
        Kind::Image => IMAGE_LIMIT,
    };
    unblock(&pipe).map_err(|error| failed(&error))?;
    let source = pipe::Receiver::from_owned_fd(pipe).map_err(|error| failed(&error))?;
    let mut received = Vec::new();
    let mut limited =
        source.take(u64::try_from(limit).expect("invariant: a clipboard limit fits in u64") + 1);
    match timeout(TRANSFER, limited.read_to_end(&mut received)).await {
        Ok(Ok(_)) if received.len() > limit => Err(ClipboardFailure::TooLarge),
        Ok(Ok(_)) => receive(kind, received),
        Ok(Err(error)) => Err(failed(&error)),
        Err(error) => {
            tracing::warn!(%error, "the clipboard owner did not answer");
            Err(ClipboardFailure::Failed)
        }
    }
}

pub(crate) fn collect(kind: Kind, pipe: OwnedFd, reply: Reply) {
    tokio::spawn(async move {
        if reply.send(drain(kind, pipe).await).is_err() {
            tracing::debug!("the reader of the clipboard left");
        }
    });
}

fn unblock(pipe: &OwnedFd) -> std::io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(pipe)?;
    rustix::fs::fcntl_setfl(pipe, flags | rustix::fs::OFlags::NONBLOCK)?;
    Ok(())
}

pub(crate) async fn pour(item: &ClipboardItem, pipe: OwnedFd) -> std::io::Result<()> {
    unblock(&pipe)?;
    let mut sender = pipe::Sender::from_owned_fd(pipe)?;
    timeout(TRANSFER, sender.write_all(bytes(item))).await?
}

pub(crate) fn supply(item: Arc<ClipboardItem>, pipe: OwnedFd) {
    tokio::spawn(async move {
        if let Err(error) = pour(&item, pipe).await {
            tracing::warn!(%error, "hand over the clipboard");
        }
    });
}

pub(crate) enum DataControl {
    Standard(standard::ext_data_control_manager_v1::ExtDataControlManagerV1),
    Wlroots(wlroots::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1),
}

enum Device {
    Standard(standard::ext_data_control_device_v1::ExtDataControlDeviceV1),
    Wlroots(wlroots::zwlr_data_control_device_v1::ZwlrDataControlDeviceV1),
}

#[derive(Clone, PartialEq)]
enum Offer {
    Standard(standard::ext_data_control_offer_v1::ExtDataControlOfferV1),
    Wlroots(wlroots::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1),
}

#[derive(PartialEq)]
enum Given {
    Standard(standard::ext_data_control_source_v1::ExtDataControlSourceV1),
    Wlroots(wlroots::zwlr_data_control_source_v1::ZwlrDataControlSourceV1),
}

impl Offer {
    fn destroy(&self) {
        match self {
            Self::Standard(offer) => offer.destroy(),
            Self::Wlroots(offer) => offer.destroy(),
        }
    }
}

impl Given {
    fn destroy(&self) {
        match self {
            Self::Standard(source) => source.destroy(),
            Self::Wlroots(source) => source.destroy(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Selection {
    device: Option<Device>,
    arriving: Vec<(Offer, Vec<String>)>,
    current: Option<(Offer, Vec<String>)>,
    given: Option<(Given, Arc<ClipboardItem>)>,
}

impl Selection {
    fn offered(&mut self, offer: Offer) {
        self.arriving.push((offer, Vec::new()));
    }

    fn describe(&mut self, offer: &Offer, mime: String) {
        if let Some((_, mimes)) = self.arriving.iter_mut().find(|(known, _)| known == offer) {
            mimes.push(mime);
        }
    }

    fn select(&mut self, offer: Option<&Offer>) {
        if let Some((old, _)) = self.current.take() {
            old.destroy();
        }
        if let Some(index) =
            offer.and_then(|offer| self.arriving.iter().position(|(known, _)| known == offer))
        {
            self.current = Some(self.arriving.remove(index));
        }
    }

    fn discard(&mut self, offer: Option<&Offer>) {
        if let Some(offer) = offer {
            self.arriving.retain(|(known, _)| known != offer);
            offer.destroy();
        }
    }

    fn requested(&self, source: &Given, mime: &str, pipe: OwnedFd) {
        if let Some((_, item)) = self.given.as_ref().filter(|(known, _)| known == source)
            && mimes(item).contains(&mime)
        {
            supply(Arc::clone(item), pipe);
        }
    }

    fn replaced(&mut self, source: &Given) {
        if self
            .given
            .as_ref()
            .is_some_and(|(known, _)| known == source)
        {
            self.given = None;
        }
        source.destroy();
    }

    fn finished(&mut self) {
        for (offer, _) in self.arriving.drain(..).chain(self.current.take()) {
            offer.destroy();
        }
        self.given = None;
        self.device = None;
    }
}

impl Wire {
    pub(super) fn watch_clipboard(&mut self, seat: &WlSeat) {
        self.selection.device = self.globals.data.as_ref().map(|manager| match manager {
            DataControl::Standard(manager) => {
                Device::Standard(manager.get_data_device(seat, &self.queue, ()))
            }
            DataControl::Wlroots(manager) => {
                Device::Wlroots(manager.get_data_device(seat, &self.queue, ()))
            }
        });
    }

    pub(super) fn read_clipboard(&self, reply: Reply) {
        let answer = |reply: Reply, result| {
            if reply.send(result).is_err() {
                tracing::debug!("the reader of the clipboard left");
            }
        };
        if self.selection.device.is_none() {
            return answer(reply, Err(ClipboardFailure::Unavailable));
        }
        if let Some((_, item)) = &self.selection.given {
            return answer(reply, Ok(ClipboardItem::clone(item)));
        }
        let Some((offer, mimes)) = &self.selection.current else {
            return answer(reply, Err(ClipboardFailure::Empty));
        };
        let Some((kind, mime)) = choose(mimes) else {
            return answer(reply, Err(ClipboardFailure::Empty));
        };
        let flags = rustix::pipe::PipeFlags::CLOEXEC | rustix::pipe::PipeFlags::NONBLOCK;
        match rustix::pipe::pipe_with(flags) {
            Ok((receiver, sender)) => {
                use std::os::fd::AsFd as _;
                match offer {
                    Offer::Standard(offer) => offer.receive(mime.to_owned(), sender.as_fd()),
                    Offer::Wlroots(offer) => offer.receive(mime.to_owned(), sender.as_fd()),
                }
                collect(kind, receiver, reply);
            }
            Err(error) => {
                tracing::error!(%error, "open a pipe for the clipboard");
                answer(reply, Err(ClipboardFailure::Failed));
            }
        }
    }

    pub(super) fn write_clipboard(&mut self, item: ClipboardItem) -> Result<(), ClipboardFailure> {
        let (Some(manager), Some(device)) = (&self.globals.data, &self.selection.device) else {
            return Err(ClipboardFailure::Unavailable);
        };
        let given = match (manager, device) {
            (DataControl::Standard(manager), Device::Standard(device)) => {
                let source = manager.create_data_source(&self.queue, ());
                for mime in mimes(&item) {
                    source.offer((*mime).to_owned());
                }
                device.set_selection(Some(&source));
                Given::Standard(source)
            }
            (DataControl::Wlroots(manager), Device::Wlroots(device)) => {
                let source = manager.create_data_source(&self.queue, ());
                for mime in mimes(&item) {
                    source.offer((*mime).to_owned());
                }
                device.set_selection(Some(&source));
                Given::Wlroots(source)
            }
            (DataControl::Standard(_), Device::Wlroots(_))
            | (DataControl::Wlroots(_), Device::Standard(_)) => {
                unreachable!("invariant: the clipboard device comes from its own manager")
            }
        };
        self.selection.given = Some((given, Arc::new(item)));
        Ok(())
    }
}

macro_rules! data_control {
    (
        $kind:ident, $protocol:ident,
        $manager_module:ident $manager:ident,
        $device_module:ident $device:ident,
        $offer_module:ident $offer:ident,
        $source_module:ident $source:ident
    ) => {
        wayland_client::delegate_noop!(Wire: $protocol::$manager_module::$manager);

        impl Dispatch<$protocol::$device_module::$device, ()> for Wire {
            fn event(
                wire: &mut Self,
                device: &$protocol::$device_module::$device,
                event: $protocol::$device_module::Event,
                (): &(),
                _connection: &Connection,
                _queue: &QueueHandle<Self>,
            ) {
                use $protocol::$device_module::Event;
                let selection = &mut wire.selection;
                match event {
                    Event::DataOffer { id } => selection.offered(Offer::$kind(id)),
                    Event::Selection { id } => {
                        selection.select(id.map(Offer::$kind).as_ref());
                    }
                    Event::PrimarySelection { id } => {
                        selection.discard(id.map(Offer::$kind).as_ref());
                    }
                    Event::Finished => {
                        device.destroy();
                        selection.finished();
                    }
                    _ => {}
                }
            }

            event_created_child!(Wire, $protocol::$device_module::$device, [
                $protocol::$device_module::EVT_DATA_OFFER_OPCODE
                    => ($protocol::$offer_module::$offer, ()),
            ]);
        }

        impl Dispatch<$protocol::$offer_module::$offer, ()> for Wire {
            fn event(
                wire: &mut Self,
                offer: &$protocol::$offer_module::$offer,
                event: $protocol::$offer_module::Event,
                (): &(),
                _connection: &Connection,
                _queue: &QueueHandle<Self>,
            ) {
                if let $protocol::$offer_module::Event::Offer { mime_type } = event {
                    wire.selection
                        .describe(&Offer::$kind(offer.clone()), mime_type);
                }
            }
        }

        impl Dispatch<$protocol::$source_module::$source, ()> for Wire {
            fn event(
                wire: &mut Self,
                source: &$protocol::$source_module::$source,
                event: $protocol::$source_module::Event,
                (): &(),
                _connection: &Connection,
                _queue: &QueueHandle<Self>,
            ) {
                use $protocol::$source_module::Event;
                let source = Given::$kind(source.clone());
                match event {
                    Event::Send { mime_type, fd } => {
                        wire.selection.requested(&source, &mime_type, fd);
                    }
                    Event::Cancelled => wire.selection.replaced(&source),
                    _ => {}
                }
            }
        }
    };
}

data_control!(
    Standard, standard,
    ext_data_control_manager_v1 ExtDataControlManagerV1,
    ext_data_control_device_v1 ExtDataControlDeviceV1,
    ext_data_control_offer_v1 ExtDataControlOfferV1,
    ext_data_control_source_v1 ExtDataControlSourceV1
);
data_control!(
    Wlroots, wlroots,
    zwlr_data_control_manager_v1 ZwlrDataControlManagerV1,
    zwlr_data_control_device_v1 ZwlrDataControlDeviceV1,
    zwlr_data_control_offer_v1 ZwlrDataControlOfferV1,
    zwlr_data_control_source_v1 ZwlrDataControlSourceV1
);

#[cfg(test)]
#[path = "../../../../../../tests/shared/platform/linux/compositor/wire/clipboard.rs"]
mod tests;
