use artisan_api::desktop::shared::{
    At, Display, DisplayId, Displays, Extent, Position, Rotation, Scale,
};
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_core_foundation::{CFRetained, CFUUID, CGPoint, CGRect};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsActive,
    CGDisplayIsAsleep, CGDisplayMirrorsDisplay, CGDisplayMode, CGDisplayRotation, CGError,
    CGGetOnlineDisplayList, CGMainDisplayID,
};
use objc2_foundation::{NSNumber, ns_string};
use std::{
    collections::{BTreeMap, BTreeSet},
    ptr::NonNull,
    sync::{Mutex, PoisonError},
};

const MOST: u32 = 32;

#[link(name = "ColorSync", kind = "framework")]
unsafe extern "C-unwind" {
    fn CGDisplayCreateUUIDFromDisplayID(display: CGDirectDisplayID) -> Option<NonNull<CFUUID>>;
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Screen {
    pub(super) number: CGDirectDisplayID,
    pub(super) bounds: CGRect,
    pub(super) asleep: bool,
    pub(super) primary: bool,
    pub(super) display: Display,
}

impl Screen {
    pub(super) fn point(&self, at: At) -> CGPoint {
        let at = at.within(self.display.pixels);
        let along = |at: u32, pixels: u32, points: f64| f64::from(at) * points / f64::from(pixels);
        CGPoint {
            x: self.bounds.origin.x
                + along(at.x, self.display.pixels.width, self.bounds.size.width),
            y: self.bounds.origin.y
                + along(at.y, self.display.pixels.height, self.bounds.size.height),
        }
    }

    fn at(&self, point: CGPoint) -> Option<At> {
        let (x, y) = (
            point.x - self.bounds.origin.x,
            point.y - self.bounds.origin.y,
        );
        let inside =
            x >= 0.0 && y >= 0.0 && x < self.bounds.size.width && y < self.bounds.size.height;
        inside.then(|| {
            At {
                display: self.display.id,
                x: whole(x * f64::from(self.display.pixels.width) / self.bounds.size.width),
                y: whole(y * f64::from(self.display.pixels.height) / self.bounds.size.height),
            }
            .within(self.display.pixels)
        })
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "float casts saturate, and display sizes are small positive numbers"
)]
pub(super) const fn whole(value: f64) -> u32 {
    value.round() as u32
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "float casts saturate, and display positions are small"
)]
const fn signed(value: f64) -> i32 {
    value.round() as i32
}

pub(super) const fn rotation(degrees: f64) -> Rotation {
    match signed(degrees).rem_euclid(360) {
        45..135 => Rotation::Quarter,
        135..225 => Rotation::Half,
        225..315 => Rotation::ThreeQuarters,
        _ => Rotation::Upright,
    }
}

pub(super) fn at_point(screens: &[Screen], point: CGPoint) -> Option<At> {
    screens.iter().find_map(|screen| screen.at(point))
}

pub(super) fn displays(screens: &[Screen]) -> Option<Displays> {
    let first = screens
        .iter()
        .find(|screen| screen.primary)
        .or_else(|| screens.first())?;
    let all = screens
        .iter()
        .map(|screen| screen.display.clone())
        .collect();
    Some(
        Displays::new(first.display.id, all)
            .expect("invariant: listed screens are distinct and have pixels"),
    )
}

pub(super) fn on_main<T: Send>(work: impl FnOnce(MainThreadMarker) -> T + Send) -> T {
    if let Some(marker) = MainThreadMarker::new() {
        return work(marker);
    }
    let mut done = None;
    DispatchQueue::main().exec_sync(|| {
        let marker =
            MainThreadMarker::new().expect("invariant: the main queue runs on the main thread");
        done = Some(work(marker));
    });
    done.expect("invariant: the main queue ran the work it was given")
}

fn names() -> BTreeMap<CGDirectDisplayID, String> {
    on_main(|marker| {
        NSScreen::screens(marker)
            .iter()
            .filter_map(|screen| {
                let number = screen
                    .deviceDescription()
                    .objectForKey(ns_string!("NSScreenNumber"))?
                    .downcast::<NSNumber>()
                    .ok()?;
                Some((number.as_u32(), screen.localizedName().to_string()))
            })
            .collect()
    })
}

fn online() -> Vec<CGDirectDisplayID> {
    let mut numbers = vec![0; MOST as usize];
    let mut count = 0;
    let listed = unsafe { CGGetOnlineDisplayList(MOST, numbers.as_mut_ptr(), &raw mut count) };
    if listed != CGError::Success {
        tracing::warn!(code = listed.0, "list the displays");
        return Vec::new();
    }
    numbers.truncate(count as usize);
    numbers.retain(|number| {
        CGDisplayMirrorsDisplay(*number) == 0
            && (CGDisplayIsActive(*number) || CGDisplayIsAsleep(*number))
    });
    numbers
}

fn hardware(number: CGDirectDisplayID) -> String {
    let found = unsafe { CGDisplayCreateUUIDFromDisplayID(number) };
    found
        .map(|found| unsafe { CFRetained::from_raw(found) })
        .and_then(|found| CFUUID::new_string(None, Some(&found)))
        .map_or_else(|| format!("display {number}"), |text| text.to_string())
}

fn measure(number: CGDirectDisplayID, name: Option<&String>, id: DisplayId) -> Option<Screen> {
    let bounds = CGDisplayBounds(number);
    let mode = CGDisplayCopyDisplayMode(number)?;
    let width = |length: usize| {
        f64::from(u32::try_from(length).expect("invariant: a display width fits in u32"))
    };
    let ratio =
        width(CGDisplayMode::pixel_width(Some(&mode))) / width(CGDisplayMode::width(Some(&mode)));
    let extent = Extent {
        width: whole(bounds.size.width * ratio),
        height: whole(bounds.size.height * ratio),
    };
    let percent = u16::try_from(whole(ratio * 100.0)).unwrap_or(u16::MAX);
    let scale = match Scale::try_from(percent) {
        Ok(scale) => scale,
        Err(error) => {
            tracing::warn!(number, percent, %error, "leave out a display with an unusable scale");
            return None;
        }
    };
    (extent.width > 0 && extent.height > 0).then(|| Screen {
        number,
        bounds,
        asleep: CGDisplayIsAsleep(number),
        primary: number == CGMainDisplayID(),
        display: Display {
            id,
            name: name.map_or_else(|| "Display".to_owned(), Clone::clone),
            position: Position {
                x: signed(bounds.origin.x),
                y: signed(bounds.origin.y),
            },
            pixels: extent,
            scale,
            rotation: rotation(CGDisplayRotation(number)),
        },
    })
}

#[derive(Debug, Default)]
struct Known {
    names: BTreeMap<CGDirectDisplayID, String>,
    screens: Vec<Screen>,
}

#[derive(Debug, Default)]
pub(super) struct Screens(Mutex<Known>);

impl Screens {
    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn all(&self) -> Vec<Screen> {
        self.known().screens.clone()
    }

    pub(super) fn find(&self, id: DisplayId) -> Option<Screen> {
        self.known()
            .screens
            .iter()
            .find(|screen| screen.display.id == id)
            .cloned()
    }

    pub(super) fn refresh(&self) -> Vec<Screen> {
        let numbers = online();
        let mut known_names = self.known().names.clone();
        if numbers
            .iter()
            .any(|number| !known_names.contains_key(number))
        {
            known_names = names();
        }
        let mut seen = BTreeSet::new();
        let screens: Vec<Screen> = numbers
            .iter()
            .filter_map(|number| {
                let hardware = hardware(*number);
                let mut id = DisplayId::stable(&hardware);
                if !seen.insert(id) {
                    id = DisplayId::stable(&format!("{hardware} {number}"));
                    seen.insert(id);
                }
                measure(*number, known_names.get(number), id)
            })
            .collect();
        let mut known = self.known();
        known.names = known_names;
        known.screens.clone_from(&screens);
        drop(known);
        screens
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/macos/screens.rs"]
mod tests;
