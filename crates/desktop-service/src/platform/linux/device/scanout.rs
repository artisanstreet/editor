use super::{
    Area, Blend, Buffer, Connector, Cursor, DeviceRefusal, Frame, Layer, Levels, Light, Matrix,
    Orientation, Output, Pictured, Slab, Source, Spot, Target, Turn, edid,
};
use drm::{
    ClientCapability, Device as _,
    control::{
        Device as _, GetPlanarFramebufferError, ResourceHandle, connector, crtc, framebuffer,
        plane, property,
    },
};
use rustix::fs::{Mode, OFlags};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::PathBuf,
    time::{Duration, Instant},
};

const CARDS: &str = "/dev/dri";
const RESCAN: Duration = Duration::from_secs(2);
const CLOSE_ON_EXEC: u32 = 0o2_000_000;

#[derive(Debug, thiserror::Error)]
pub(super) enum ScanoutError {
    #[error("list the graphics cards")]
    Cards(#[source] std::io::Error),
    #[error("read the {step} of {card}")]
    Read {
        card: PathBuf,
        step: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("read framebuffer {framebuffer} of {card}")]
    Framebuffer {
        card: PathBuf,
        framebuffer: u32,
        #[source]
        source: GetPlanarFramebufferError,
    },
    #[error("framebuffer {framebuffer} of {card} keeps its memory private")]
    Private { card: PathBuf, framebuffer: u32 },
    #[error("display {connector} is not connected")]
    Gone { connector: String },
    #[error("display {connector} is asleep")]
    Asleep { connector: String },
}

impl ScanoutError {
    pub(super) const fn refusal(&self) -> DeviceRefusal {
        match self {
            Self::Cards(_) | Self::Read { .. } => DeviceRefusal::Failed,
            Self::Framebuffer { .. } | Self::Private { .. } => DeviceRefusal::Unreadable,
            Self::Gone { .. } => DeviceRefusal::Gone,
            Self::Asleep { .. } => DeviceRefusal::Asleep,
        }
    }
}

#[derive(Debug)]
struct Node(OwnedFd);

impl AsFd for Node {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Node {}
impl drm::control::Device for Node {}

struct Card {
    path: PathBuf,
    node: Node,
    properties: BTreeMap<u32, property::Info>,
}

impl std::fmt::Debug for Card {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Card({})", self.path.display())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Setting {
    Number(u64),
    Signed(i64),
    Named(String),
}

type Settings = BTreeMap<String, Setting>;
type Look = (Vec<Output>, Option<Cursor>, Vec<OwnedFd>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Stratum {
    Primary,
    Overlay,
    Cursor,
}

fn number(settings: &Settings, name: &str) -> Option<u64> {
    match settings.get(name)? {
        Setting::Number(value) => Some(*value),
        Setting::Signed(value) => u64::try_from(*value).ok(),
        Setting::Named(_) => None,
    }
}

fn signed(settings: &Settings, name: &str) -> Option<i32> {
    match settings.get(name)? {
        Setting::Signed(value) => i32::try_from(*value).ok(),
        Setting::Number(value) => {
            let low = u32::try_from(*value & u64::from(u32::MAX)).ok()?;
            Some(low.cast_signed())
        }
        Setting::Named(_) => None,
    }
}

fn unsigned(settings: &Settings, name: &str) -> Option<u32> {
    u32::try_from(number(settings, name)?).ok()
}

fn named<'a>(settings: &'a Settings, name: &str) -> Option<&'a str> {
    match settings.get(name)? {
        Setting::Named(value) => Some(value),
        Setting::Number(_) | Setting::Signed(_) => None,
    }
}

pub(super) const fn orientation(bits: u64) -> Orientation {
    Orientation {
        turn: if bits & 2 != 0 {
            Turn::Quarter
        } else if bits & 4 != 0 {
            Turn::Half
        } else if bits & 8 != 0 {
            Turn::ThreeQuarters
        } else {
            Turn::None
        },
        mirror_x: bits & 16 != 0,
        mirror_y: bits & 32 != 0,
    }
}

pub(super) fn stratum(settings: &Settings) -> Stratum {
    match named(settings, "type") {
        Some("Cursor") => Stratum::Cursor,
        Some("Overlay") => Stratum::Overlay,
        Some(_) | None => Stratum::Primary,
    }
}

pub(super) fn placed(settings: &Settings, buffer: Buffer) -> Option<Layer> {
    let fixed = |name| unsigned(settings, name);
    Some(Layer {
        buffer,
        source: Source {
            x: fixed("SRC_X")?,
            y: fixed("SRC_Y")?,
            width: fixed("SRC_W")?,
            height: fixed("SRC_H")?,
        },
        target: Target {
            x: signed(settings, "CRTC_X")?,
            y: signed(settings, "CRTC_Y")?,
            width: unsigned(settings, "CRTC_W")?,
            height: unsigned(settings, "CRTC_H")?,
        },
        orientation: orientation(number(settings, "rotation").unwrap_or(1)),
        blend: match named(settings, "pixel blend mode") {
            Some("None") => Blend::Opaque,
            Some("Coverage") => Blend::Coverage,
            Some(_) | None => Blend::Premultiplied,
        },
        alpha: number(settings, "alpha")
            .and_then(|alpha| u16::try_from(alpha).ok())
            .unwrap_or(u16::MAX),
        matrix: match named(settings, "COLOR_ENCODING") {
            Some(name) if name.contains("601") => Matrix::Bt601,
            Some(name) if name.contains("2020") => Matrix::Bt2020,
            Some(_) | None => Matrix::Bt709,
        },
        levels: match named(settings, "COLOR_RANGE") {
            Some(name) if name.contains("full") => Levels::Full,
            Some(_) | None => Levels::Limited,
        },
    })
}

struct Plane {
    handle: plane::Handle,
    settings: Settings,
    framebuffer: framebuffer::Handle,
}

struct Attached {
    output: Output,
    crtc: Option<crtc::Handle>,
}

impl Card {
    fn failed(&self, step: &'static str) -> impl FnOnce(std::io::Error) -> ScanoutError {
        let card = self.path.clone();
        move |source| ScanoutError::Read { card, step, source }
    }

    fn open(path: PathBuf) -> Result<Option<Self>, ScanoutError> {
        let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let node = Node(
            rustix::fs::open(&path, flags, Mode::empty()).map_err(|error| ScanoutError::Read {
                card: path.clone(),
                step: "device",
                source: error.into(),
            })?,
        );
        if let Err(error) = node.release_master_lock() {
            tracing::debug!(?path, %error, "the graphics card already has another master");
        }
        if let Err(error) = node.resource_handles() {
            tracing::debug!(?path, %error, "skip a graphics card without displays");
            return Ok(None);
        }
        for capability in [
            ClientCapability::UniversalPlanes,
            ClientCapability::Atomic,
            ClientCapability::CursorPlaneHotspot,
        ] {
            if let Err(error) = node.set_client_capability(capability, true) {
                tracing::debug!(?path, ?capability, %error, "a graphics card lacks a capability");
            }
        }
        Ok(Some(Self {
            path,
            node,
            properties: BTreeMap::new(),
        }))
    }

    fn settings(&mut self, handle: impl ResourceHandle) -> Result<Settings, ScanoutError> {
        let values = self
            .node
            .get_properties(handle)
            .map_err(self.failed("properties"))?;
        let mut settings = Settings::new();
        for (property, value) in &values {
            let key = u32::from(*property);
            if !self.properties.contains_key(&key) {
                let info = self
                    .node
                    .get_property(*property)
                    .map_err(self.failed("property names"))?;
                self.properties.insert(key, info);
            }
            let info = &self.properties[&key];
            let setting = match info.value_type() {
                property::ValueType::Enum(values) => {
                    let Some(value) = values.get_value_from_raw_value(*value) else {
                        continue;
                    };
                    Setting::Named(value.name().to_string_lossy().into_owned())
                }
                property::ValueType::SignedRange(..) => Setting::Signed(value.cast_signed()),
                property::ValueType::Unknown
                | property::ValueType::Boolean
                | property::ValueType::UnsignedRange(..)
                | property::ValueType::Bitmask
                | property::ValueType::Blob
                | property::ValueType::Object
                | property::ValueType::CRTC
                | property::ValueType::Connector
                | property::ValueType::Encoder
                | property::ValueType::Framebuffer
                | property::ValueType::Plane
                | property::ValueType::Property => Setting::Number(*value),
            };
            settings.insert(info.name().to_string_lossy().into_owned(), setting);
        }
        Ok(settings)
    }

    fn attached(&mut self) -> Result<Vec<Attached>, ScanoutError> {
        let resources = self
            .node
            .resource_handles()
            .map_err(self.failed("displays"))?;
        let mut found = Vec::new();
        for handle in resources.connectors() {
            let info = self
                .node
                .get_connector(*handle, false)
                .map_err(self.failed("display"))?;
            if info.state() != connector::State::Connected {
                continue;
            }
            let settings = self.settings(*handle)?;
            let edid = match number(&settings, "EDID") {
                Some(blob) if blob != 0 => match self.node.get_property_blob(blob) {
                    Ok(edid) => edid,
                    Err(error) => {
                        tracing::debug!(card = ?self.path, %error, "a display lost its description");
                        Vec::new()
                    }
                },
                Some(_) | None => Vec::new(),
            };
            let crtc = match info.current_encoder() {
                Some(encoder) => self
                    .node
                    .get_encoder(encoder)
                    .map_err(self.failed("encoder"))?
                    .crtc(),
                None => None,
            };
            let (crtc, light) = self.light(crtc)?;
            let connector = info.to_string();
            let name = edid::monitor_name(&edid).unwrap_or_else(|| connector.clone());
            found.push(Attached {
                output: Output {
                    connector: Connector(connector.clone()),
                    hardware: format!("{connector}/{}", edid::serial(&edid).unwrap_or_default()),
                    name,
                    light,
                },
                crtc,
            });
        }
        Ok(found)
    }

    fn light(
        &mut self,
        crtc: Option<crtc::Handle>,
    ) -> Result<(Option<crtc::Handle>, Light), ScanoutError> {
        let Some(crtc) = crtc else {
            return Ok((None, Light::Asleep));
        };
        let mode = self
            .node
            .get_crtc(crtc)
            .map_err(self.failed("picture size"))?
            .mode();
        let settings = self.settings(crtc)?;
        let active = number(&settings, "ACTIVE") != Some(0);
        Ok(match mode {
            Some(mode) if active => {
                let (width, height) = mode.size();
                let area = Area {
                    width: u32::from(width),
                    height: u32::from(height),
                };
                (Some(crtc), Light::Lit(area))
            }
            Some(_) | None => (None, Light::Asleep),
        })
    }

    fn planes(&mut self, crtc: crtc::Handle) -> Result<Vec<Plane>, ScanoutError> {
        let handles = self.node.plane_handles().map_err(self.failed("planes"))?;
        let mut planes = Vec::new();
        for handle in handles {
            let info = self.node.get_plane(handle).map_err(self.failed("plane"))?;
            let Some(framebuffer) = info.framebuffer().filter(|_| info.crtc() == Some(crtc)) else {
                continue;
            };
            planes.push(Plane {
                handle,
                settings: self.settings(handle)?,
                framebuffer,
            });
        }
        planes.sort_by_key(|plane| {
            (
                number(&plane.settings, "zpos").unwrap_or(0),
                stratum(&plane.settings),
                u32::from(plane.handle),
            )
        });
        Ok(planes)
    }

    fn buffer(
        &self,
        framebuffer: framebuffer::Handle,
    ) -> Result<(Buffer, Vec<OwnedFd>), ScanoutError> {
        let number = u32::from(framebuffer);
        let info = self
            .node
            .get_planar_framebuffer(framebuffer)
            .map_err(|source| ScanoutError::Framebuffer {
                card: self.path.clone(),
                framebuffer: number,
                source,
            })?;
        let mut memory = Vec::new();
        let mut slabs = Vec::new();
        let mut failure = None;
        for (index, handle) in info.buffers().into_iter().enumerate() {
            let Some(handle) = handle else { continue };
            match self.node.buffer_to_prime_fd(handle, CLOSE_ON_EXEC) {
                Ok(exported) => {
                    memory.push(exported);
                    slabs.push(Slab {
                        offset: info.offsets()[index],
                        pitch: info.pitches()[index],
                    });
                }
                Err(error) => failure = Some(error),
            }
        }
        let mut closing = BTreeSet::new();
        for handle in info.buffers().into_iter().flatten() {
            if closing.insert(u32::from(handle))
                && let Err(error) = self.node.close_buffer(handle)
            {
                tracing::warn!(card = ?self.path, %error, "release a framebuffer handle");
            }
        }
        if let Some(error) = failure {
            return Err(self.failed("picture memory")(error));
        }
        if memory.is_empty() {
            return Err(ScanoutError::Private {
                card: self.path.clone(),
                framebuffer: number,
            });
        }
        let (width, height) = info.size();
        Ok((
            Buffer {
                framebuffer: number,
                format: info.pixel_format() as u32,
                modifier: info.modifier().map(u64::from),
                area: Area { width, height },
                slabs,
            },
            memory,
        ))
    }

    fn cursor(
        &mut self,
        connector: &Connector,
        crtc: crtc::Handle,
    ) -> Result<Option<(Cursor, Vec<OwnedFd>)>, ScanoutError> {
        for plane in self.planes(crtc)? {
            if stratum(&plane.settings) != Stratum::Cursor {
                continue;
            }
            let (buffer, memory) = self.buffer(plane.framebuffer)?;
            let hotspot = unsigned(&plane.settings, "HOTSPOT_X")
                .zip(unsigned(&plane.settings, "HOTSPOT_Y"))
                .map(|(x, y)| Spot { x, y });
            return Ok(placed(&plane.settings, buffer).map(|layer| {
                (
                    Cursor {
                        connector: connector.clone(),
                        layer,
                        hotspot,
                    },
                    memory,
                )
            }));
        }
        Ok(None)
    }

    fn frame(&mut self, crtc: crtc::Handle, area: Area) -> Result<Pictured<Frame>, ScanoutError> {
        let mut memory = Vec::new();
        let mut layers = Vec::new();
        for plane in self.planes(crtc)? {
            if stratum(&plane.settings) == Stratum::Cursor {
                continue;
            }
            let (buffer, exported) = self.buffer(plane.framebuffer)?;
            if let Some(layer) = placed(&plane.settings, buffer) {
                layers.push(layer);
                memory.extend(exported);
            }
        }
        Ok(Pictured {
            value: Frame { area, layers },
            memory,
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct Scanout {
    cards: Vec<Card>,
    scanned: Option<Instant>,
}

impl Scanout {
    fn rescan(&mut self) -> Result<(), ScanoutError> {
        if self
            .scanned
            .is_some_and(|scanned| scanned.elapsed() < RESCAN)
        {
            return Ok(());
        }
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(CARDS).map_err(ScanoutError::Cards)? {
            let entry = entry.map_err(ScanoutError::Cards)?;
            if entry.file_name().as_encoded_bytes().starts_with(b"card") {
                paths.push(entry.path());
            }
        }
        paths.sort();
        self.cards.retain(|card| paths.contains(&card.path));
        for path in paths {
            if self.cards.iter().all(|card| card.path != path) {
                self.cards.extend(Card::open(path)?);
            }
        }
        self.scanned = Some(Instant::now());
        Ok(())
    }

    pub(super) fn look(&mut self) -> Result<Look, ScanoutError> {
        self.rescan()?;
        let mut outputs = Vec::new();
        let mut shown = None;
        for card in &mut self.cards {
            for attached in card.attached()? {
                if let Some(crtc) = attached.crtc.filter(|_| shown.is_none()) {
                    match card.cursor(&attached.output.connector, crtc) {
                        Ok(cursor) => shown = cursor,
                        Err(error) => {
                            tracing::debug!(error = %diagnostics::chain(&error), "the pointer changed while it was read");
                        }
                    }
                }
                outputs.push(attached.output);
            }
        }
        let (cursor, memory) = shown.map_or_else(
            || (None, Vec::new()),
            |(cursor, memory)| (Some(cursor), memory),
        );
        Ok((outputs, cursor, memory))
    }

    pub(super) fn frame(&mut self, connector: &Connector) -> Result<Pictured<Frame>, ScanoutError> {
        self.rescan()?;
        for card in &mut self.cards {
            for attached in card.attached()? {
                if attached.output.connector != *connector {
                    continue;
                }
                let asleep = || ScanoutError::Asleep {
                    connector: connector.0.clone(),
                };
                return match (attached.crtc, attached.output.light) {
                    (Some(crtc), Light::Lit(area)) => card.frame(crtc, area),
                    (None, _) | (Some(_), Light::Asleep) => Err(asleep()),
                };
            }
        }
        Err(ScanoutError::Gone {
            connector: connector.0.clone(),
        })
    }
}

#[cfg(test)]
#[path = "../../../../tests/platform/linux/device/scanout.rs"]
mod tests;
