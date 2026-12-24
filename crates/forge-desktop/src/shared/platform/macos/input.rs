use super::{
    Shared,
    held::{Down, release_kind},
    permissions::{self, Grant},
    screens::Screen,
};
use crate::shared::{held::Action, keys, platform::Input};
use artisan_api::desktop::shared::{
    At, Button, ButtonChange, Displays, EntryFailure, InputFailure, KeyChange, Obstacle, Pen,
    Permission, Phase, TypedText, Wheel,
};
use desktop_service::ipc::{ScreenSession, SessionScene};
use objc2_core_foundation::{CFDictionary, CFRetained, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMouseSubtype, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventType, CGMouseButton, CGScrollEventUnit,
};
use objc2_io_kit::{
    IOHIDGetModifierLockState, IOHIDSetModifierLockState, IOObjectRelease, IOServiceClose,
    IOServiceGetMatchingService, IOServiceMatching, IOServiceOpen, io_connect_t,
    kIOHIDCapsLockState, kIOHIDParamConnectType, kIOMainPortDefault,
};
use std::{
    sync::{Arc, Mutex, PoisonError, atomic::Ordering},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle, time::Instant};

pub(super) const MARK: i64 = 0x4152_5449_5341_4e01;
const CAPS_LOCK: u16 = 57;
const GRANT_CHECK: Duration = Duration::from_secs(1);
const GESTURE_END: Duration = Duration::from_millis(90);
const SETTLE: Duration = Duration::from_millis(100);
const TEXT_UNITS: usize = 20;
const NOTCH: i32 = 120;
const POINTS_PER_LINE: i32 = 10;
const TABLET: i64 = 0x4152;
const FULL_PRESSURE: f64 = 1024.0;
const SCROLL_PHASE: CGEventField = CGEventField(99);

const MODIFIERS: [(u16, u64, u64); 8] = [
    (59, CGEventFlags::MaskControl.0, 0x01),
    (56, CGEventFlags::MaskShift.0, 0x02),
    (60, CGEventFlags::MaskShift.0, 0x04),
    (55, CGEventFlags::MaskCommand.0, 0x08),
    (54, CGEventFlags::MaskCommand.0, 0x10),
    (58, CGEventFlags::MaskAlternate.0, 0x20),
    (61, CGEventFlags::MaskAlternate.0, 0x40),
    (62, CGEventFlags::MaskControl.0, 0x2000),
];

pub(super) fn flags_for(held: &[u16]) -> CGEventFlags {
    CGEventFlags(
        MODIFIERS
            .iter()
            .filter(|(code, _, _)| held.contains(code))
            .fold(0, |flags, (_, shared, side)| flags | shared | side),
    )
}

pub(super) fn typed_pieces(text: &str) -> Vec<Vec<u16>> {
    let mut pieces: Vec<Vec<u16>> = Vec::new();
    for character in text.chars() {
        let mut units = [0; 2];
        let units = character.encode_utf16(&mut units);
        match pieces.last_mut() {
            Some(piece) if piece.len() + units.len() <= TEXT_UNITS => {
                piece.extend_from_slice(units);
            }
            _ => pieces.push(units.to_vec()),
        }
    }
    pieces
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Notches {
    left: (i32, i32),
}

impl Notches {
    pub(super) const fn lines(&mut self, x: i32, y: i32) -> (i32, i32) {
        let total = (self.left.0.saturating_add(x), self.left.1.saturating_add(y));
        self.left = (total.0 % NOTCH, total.1 % NOTCH);
        (total.0 / NOTCH, total.1 / NOTCH)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollPhase {
    Began = 1,
    Changed = 2,
    Ended = 4,
}

unsafe extern "C" {
    static mach_task_self_: libc::mach_port_t;
}

struct Source(CFRetained<CGEventSource>);

#[expect(
    clippy::non_send_fields_in_send_ty,
    reason = "event sources may be used from any thread"
)]
unsafe impl Send for Source {}
unsafe impl Sync for Source {}

fn post(event: Option<&CGEvent>, flags: CGEventFlags) -> Result<(), InputFailure> {
    let event = event.ok_or(InputFailure::Failed)?;
    CGEvent::set_integer_value_field(Some(event), CGEventField::EventSourceUserData, MARK);
    CGEvent::set_flags(Some(event), flags);
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event));
    Ok(())
}

impl Source {
    fn scroll(
        &self,
        by: (i32, i32),
        phase: ScrollPhase,
        at: CGPoint,
        flags: CGEventFlags,
    ) -> Result<(), InputFailure> {
        let event = CGEvent::new_scroll_wheel_event2(
            Some(&self.0),
            CGScrollEventUnit::Pixel,
            2,
            by.1.saturating_neg(),
            by.0.saturating_neg(),
            0,
        );
        CGEvent::set_location(event.as_deref(), at);
        CGEvent::set_integer_value_field(event.as_deref(), SCROLL_PHASE, phase as i64);
        post(event.as_deref(), flags)
    }
}

struct Pressed {
    button: u32,
    clicks: i64,
}

type Gesture = Arc<Mutex<Option<Instant>>>;

struct CapsLock(io_connect_t);

impl CapsLock {
    fn open() -> Option<Self> {
        let service = unsafe {
            IOServiceGetMatchingService(
                kIOMainPortDefault,
                IOServiceMatching(c"IOHIDSystem".as_ptr())
                    .map(|found| CFRetained::cast_unchecked::<CFDictionary>(found)),
            )
        };
        let mut connection = 0;
        let code = unsafe {
            IOServiceOpen(
                service,
                mach_task_self_,
                kIOHIDParamConnectType,
                &raw mut connection,
            )
        };
        IOObjectRelease(service);
        if code == 0 {
            Some(Self(connection))
        } else {
            tracing::warn!(code, "reach the caps lock state");
            None
        }
    }

    fn read(&self) -> Option<bool> {
        let mut on = false;
        let selector = kIOHIDCapsLockState.cast_signed();
        let read = unsafe { IOHIDGetModifierLockState(self.0, selector, &raw mut on) };
        (read == 0).then_some(on)
    }

    fn switch(&self, on: bool) -> bool {
        self.read() == Some(!on)
            && IOHIDSetModifierLockState(self.0, kIOHIDCapsLockState.cast_signed(), on) == 0
            && self.read() == Some(on)
    }
}

impl Drop for CapsLock {
    fn drop(&mut self) {
        let code = IOServiceClose(self.0);
        if code != 0 {
            tracing::debug!(code, "close the caps lock connection");
        }
    }
}

pub struct MacInput {
    shared: Arc<Shared>,
    session: watch::Receiver<ScreenSession>,
    source: Arc<Source>,
    caps_lock: Option<CapsLock>,
    down: Down,
    pressed: Vec<Pressed>,
    notches: Notches,
    gesture: Gesture,
    ending: Option<JoinHandle<()>>,
    typed_caps: bool,
    pen_near: bool,
    checked: Option<(Instant, Grant)>,
    placed: Option<(Instant, CGPoint)>,
}

impl std::fmt::Debug for MacInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacInput")
            .field("down", &self.down)
            .finish_non_exhaustive()
    }
}

const fn number(button: Button) -> u32 {
    match button {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
        Button::Back => 3,
        Button::Forward => 4,
    }
}

const fn press_kind(button: u32) -> CGEventType {
    match button {
        0 => CGEventType::LeftMouseDown,
        1 => CGEventType::RightMouseDown,
        _ => CGEventType::OtherMouseDown,
    }
}

const fn drag_kind(button: u32) -> CGEventType {
    match button {
        0 => CGEventType::LeftMouseDragged,
        1 => CGEventType::RightMouseDragged,
        _ => CGEventType::OtherMouseDragged,
    }
}

fn pointer() -> CGPoint {
    CGEvent::location(CGEvent::new(None).as_deref())
}

pub(super) fn clamped(screens: &[Screen], from: CGPoint, to: CGPoint) -> CGPoint {
    let holds = |screen: &&Screen, point: CGPoint| {
        let (origin, size) = (screen.bounds.origin, screen.bounds.size);
        (origin.x..origin.x + size.width).contains(&point.x)
            && (origin.y..origin.y + size.height).contains(&point.y)
    };
    if screens.iter().any(|screen| holds(&screen, to)) {
        return to;
    }
    let nearest = screens
        .iter()
        .find(|screen| holds(screen, from))
        .or_else(|| screens.first());
    nearest.map_or(from, |screen| {
        let (origin, size) = (screen.bounds.origin, screen.bounds.size);
        CGPoint {
            x: to.x.clamp(origin.x, origin.x + size.width - 1.0),
            y: to.y.clamp(origin.y, origin.y + size.height - 1.0),
        }
    })
}

impl MacInput {
    pub(super) fn open(
        shared: Arc<Shared>,
        session: watch::Receiver<ScreenSession>,
    ) -> Result<Self, EntryFailure> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .ok_or(EntryFailure::HelperFailed)?;
        CGEventSource::set_user_data(Some(&source), MARK);
        CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
        Ok(Self {
            shared,
            session,
            source: Arc::new(Source(source)),
            caps_lock: CapsLock::open(),
            down: Down::default(),
            pressed: Vec::new(),
            notches: Notches::default(),
            gesture: Gesture::default(),
            ending: None,
            typed_caps: false,
            pen_near: false,
            checked: None,
            placed: None,
        })
    }

    fn allowed(&mut self) -> Result<(), InputFailure> {
        let grant = match self.checked {
            Some((at, Grant::Given)) if at.elapsed() < GRANT_CHECK => Grant::Given,
            _ => permissions::control(),
        };
        self.checked = Some((Instant::now(), grant));
        match grant {
            Grant::Given => Ok(()),
            Grant::Missing => Err(InputFailure::Blocked(Obstacle::Permission(
                Permission::InputControl,
            ))),
        }
    }

    fn point(&self, at: At) -> Result<CGPoint, InputFailure> {
        self.shared
            .screens
            .find(at.display)
            .map(|screen| screen.point(at))
            .ok_or(InputFailure::Failed)
    }

    fn flags(&self) -> CGEventFlags {
        flags_for(&self.down.keys)
    }

    fn caps_lock_flag(&self) -> u64 {
        let on = self.typed_caps
            || CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState).0
                & CGEventFlags::MaskAlphaShift.0
                != 0;
        if on {
            CGEventFlags::MaskAlphaShift.0
        } else {
            0
        }
    }

    fn switch_caps_lock(&mut self) -> Result<(), InputFailure> {
        let on = self.caps_lock_flag() == 0;
        let keyboard = self
            .caps_lock
            .as_ref()
            .is_some_and(|keyboard| keyboard.switch(on));
        self.typed_caps = on && !keyboard;
        if keyboard {
            return Ok(());
        }
        let event = CGEvent::new_keyboard_event(Some(&self.source.0), CAPS_LOCK, on);
        CGEvent::set_type(event.as_deref(), CGEventType::FlagsChanged);
        post(
            event.as_deref(),
            CGEventFlags(
                self.flags().0
                    | if on {
                        CGEventFlags::MaskAlphaShift.0
                    } else {
                        0
                    },
            ),
        )
    }

    fn key(&mut self, code: u16, change: KeyChange) -> Result<(), InputFailure> {
        if code == CAPS_LOCK {
            return if change == KeyChange::Down {
                self.switch_caps_lock()
            } else {
                Ok(())
            };
        }
        let down = change != KeyChange::Up;
        if self.down.note_key(code, down) {
            self.down.tell_the_agent();
        }
        let event = CGEvent::new_keyboard_event(Some(&self.source.0), code, down);
        let natural = CGEvent::flags(event.as_deref()).0
            & (CGEventFlags::MaskNumericPad.0 | CGEventFlags::MaskSecondaryFn.0);
        if change == KeyChange::Repeat {
            CGEvent::set_integer_value_field(
                event.as_deref(),
                CGEventField::KeyboardEventAutorepeat,
                1,
            );
        }
        post(
            event.as_deref(),
            CGEventFlags(self.flags().0 | natural | self.caps_lock_flag()),
        )
    }

    fn text(&self, text: &TypedText) -> Result<(), InputFailure> {
        for piece in typed_pieces(text.as_str()) {
            for down in [true, false] {
                let event = CGEvent::new_keyboard_event(Some(&self.source.0), 0, down);
                unsafe {
                    CGEvent::keyboard_set_unicode_string(
                        event.as_deref(),
                        piece.len() as _,
                        piece.as_ptr(),
                    );
                }
                post(event.as_deref(), CGEventFlags(0))?;
            }
        }
        Ok(())
    }

    fn place(&mut self, at: CGPoint) {
        self.placed = Some((Instant::now(), at));
    }

    fn whereabouts(&self) -> CGPoint {
        match self.placed {
            Some((when, at)) if when.elapsed() < SETTLE => at,
            Some(_) | None => pointer(),
        }
    }

    fn move_to(&mut self, to: CGPoint, by: Option<(i32, i32)>) -> Result<(), InputFailure> {
        let (kind, button, clicks) = self
            .pressed
            .first()
            .map_or((CGEventType::MouseMoved, 0, 0), |pressed| {
                (drag_kind(pressed.button), pressed.button, pressed.clicks)
            });
        let from = self.whereabouts();
        self.place(to);
        let event = CGEvent::new_mouse_event(Some(&self.source.0), kind, to, CGMouseButton(button));
        let set = |field, value| CGEvent::set_integer_value_field(event.as_deref(), field, value);
        let across = by.map_or_else(|| step(from.x, to.x), |(x, _)| i64::from(x));
        let along = by.map_or_else(|| step(from.y, to.y), |(_, y)| i64::from(y));
        set(CGEventField::MouseEventDeltaX, across);
        set(CGEventField::MouseEventDeltaY, along);
        if clicks > 0 {
            set(CGEventField::MouseEventClickState, clicks);
        }
        post(event.as_deref(), self.flags())
    }

    fn button(
        &mut self,
        at: CGPoint,
        button: u32,
        change: ButtonChange,
    ) -> Result<(), InputFailure> {
        let (kind, clicks) = match change {
            ButtonChange::Down { clicks } => {
                let clicks = i64::from(clicks.get());
                self.pressed.retain(|pressed| pressed.button != button);
                self.pressed.push(Pressed { button, clicks });
                (press_kind(button), clicks)
            }
            ButtonChange::Up => {
                let clicks = self
                    .pressed
                    .iter()
                    .find(|pressed| pressed.button == button)
                    .map_or(1, |pressed| pressed.clicks);
                self.pressed.retain(|pressed| pressed.button != button);
                (release_kind(button), clicks)
            }
        };
        self.place(at);
        self.down.note_button(button, change != ButtonChange::Up);
        self.down.tell_the_agent();
        let event = CGEvent::new_mouse_event(Some(&self.source.0), kind, at, CGMouseButton(button));
        CGEvent::set_integer_value_field(
            event.as_deref(),
            CGEventField::MouseEventClickState,
            clicks,
        );
        post(event.as_deref(), self.flags())
    }

    fn notches(&mut self, at: CGPoint, x: i32, y: i32) -> Result<(), InputFailure> {
        let lines = self.notches.lines(x, y);
        let event = CGEvent::new_scroll_wheel_event2(
            Some(&self.source.0),
            CGScrollEventUnit::Line,
            2,
            lines.1.saturating_neg(),
            lines.0.saturating_neg(),
            0,
        );
        let event = event.as_deref();
        CGEvent::set_location(event, at);
        for (by, exact, points) in [
            (
                y,
                CGEventField::ScrollWheelEventFixedPtDeltaAxis1,
                CGEventField::ScrollWheelEventPointDeltaAxis1,
            ),
            (
                x,
                CGEventField::ScrollWheelEventFixedPtDeltaAxis2,
                CGEventField::ScrollWheelEventPointDeltaAxis2,
            ),
        ] {
            CGEvent::set_double_value_field(event, exact, -f64::from(by) / f64::from(NOTCH));
            CGEvent::set_integer_value_field(
                event,
                points,
                i64::from(by.saturating_neg()) * i64::from(POINTS_PER_LINE) / i64::from(NOTCH),
            );
        }
        post(event, self.flags())
    }

    fn pixels(&mut self, at: CGPoint, x: i32, y: i32) -> Result<(), InputFailure> {
        let flags = self.flags();
        let began = self
            .gesture
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(Instant::now())
            .is_none();
        let phase = if began {
            ScrollPhase::Began
        } else {
            ScrollPhase::Changed
        };
        if began {
            let (gesture, source) = (Arc::clone(&self.gesture), Arc::clone(&self.source));
            self.ending = Some(tokio::spawn(end_gesture(gesture, source)));
        }
        self.source.scroll((x, y), phase, at, flags)
    }

    fn pen(&mut self, at: CGPoint, phase: Phase, pen: Pen) -> Result<(), InputFailure> {
        if !self.pen_near {
            self.pen_proximity(pen, true)?;
        }
        let button = u32::from(pen.barrel);
        let held = self.pressed.iter().any(|pressed| pressed.button == button);
        let kind = match phase {
            Phase::Down => press_kind(button),
            Phase::Move if held => drag_kind(button),
            Phase::Hover | Phase::Move => CGEventType::MouseMoved,
            Phase::Up | Phase::Cancel => release_kind(button),
        };
        match phase {
            Phase::Down => {
                self.pressed.retain(|pressed| pressed.button != button);
                self.pressed.push(Pressed { button, clicks: 1 });
                self.down.note_button(button, true);
                self.down.tell_the_agent();
            }
            Phase::Up | Phase::Cancel => {
                self.pressed.retain(|pressed| pressed.button != button);
                self.down.note_button(button, false);
                self.down.tell_the_agent();
            }
            Phase::Hover | Phase::Move => {}
        }
        if held || !matches!(phase, Phase::Up | Phase::Cancel) {
            let event =
                CGEvent::new_mouse_event(Some(&self.source.0), kind, at, CGMouseButton(button));
            let event = event.as_deref();
            let pressure = f64::from(u16::from(pen.pressure)) / FULL_PRESSURE;
            let whole = |field, value| CGEvent::set_integer_value_field(event, field, value);
            let exact = |field, value| CGEvent::set_double_value_field(event, field, value);
            whole(
                CGEventField::MouseEventSubtype,
                i64::from(CGEventMouseSubtype::TabletPoint.0),
            );
            exact(CGEventField::MouseEventPressure, pressure);
            exact(CGEventField::TabletEventPointPressure, pressure);
            exact(CGEventField::TabletEventTiltX, f64::from(pen.tilt_x) / 90.0);
            exact(CGEventField::TabletEventTiltY, f64::from(pen.tilt_y) / 90.0);
            whole(CGEventField::TabletEventDeviceID, TABLET);
            whole(CGEventField::MouseEventClickState, 1);
            post(event, self.flags())?;
        }
        if matches!(phase, Phase::Up | Phase::Cancel) {
            self.pen_proximity(pen, false)?;
        }
        Ok(())
    }

    fn pen_proximity(&mut self, pen: Pen, near: bool) -> Result<(), InputFailure> {
        let event = CGEvent::new(Some(&self.source.0));
        let event = event.as_deref();
        CGEvent::set_type(event, CGEventType::TabletProximity);
        let whole = |field, value| CGEvent::set_integer_value_field(event, field, value);
        whole(
            CGEventField::TabletProximityEventPointerType,
            if pen.eraser { 3 } else { 1 },
        );
        whole(CGEventField::TabletProximityEventDeviceID, TABLET);
        whole(
            CGEventField::TabletProximityEventEnterProximity,
            i64::from(near),
        );
        post(event, self.flags())?;
        self.pen_near = near;
        Ok(())
    }

    async fn confirm(&self, wanted: CGPoint) -> Result<(), InputFailure> {
        if self.session.borrow().scene != SessionScene::SignIn {
            return Ok(());
        }
        let until = Instant::now() + SETTLE;
        let near =
            |now: CGPoint| (now.x - wanted.x).abs() <= 2.0 && (now.y - wanted.y).abs() <= 2.0;
        let mut arrived = near(pointer());
        while !arrived && Instant::now() < until {
            tokio::time::sleep(SETTLE / 10).await;
            arrived = near(pointer());
        }
        self.shared.ignored.store(!arrived, Ordering::Relaxed);
        if arrived {
            Ok(())
        } else {
            Err(InputFailure::Blocked(Obstacle::SystemForbids))
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "float casts saturate, and pointer steps are small"
)]
fn step(from: f64, to: f64) -> i64 {
    (to - from).round() as i64
}

async fn end_gesture(gesture: Gesture, source: Arc<Source>) {
    loop {
        tokio::time::sleep(GESTURE_END).await;
        let mut last = gesture.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_none_or(|last| last.elapsed() >= GESTURE_END) {
            *last = None;
            break;
        }
    }
    if let Err(error) = source.scroll((0, 0), ScrollPhase::Ended, pointer(), CGEventFlags(0)) {
        tracing::warn!(error = %diagnostics::chain(&error), "end a scroll gesture");
    }
}

impl Drop for MacInput {
    fn drop(&mut self) {
        if let Some(ending) = self.ending.take() {
            ending.abort();
        }
        for pressed in std::mem::take(&mut self.pressed) {
            if let Err(error) = self.button(pointer(), pressed.button, ButtonChange::Up) {
                tracing::warn!(error = %diagnostics::chain(&error), "release a mouse button");
            }
        }
        for code in self.down.keys.clone() {
            if let Err(error) = self.key(code, KeyChange::Up) {
                tracing::warn!(error = %diagnostics::chain(&error), "release a key");
            }
        }
    }
}

impl Input for MacInput {
    async fn apply(&mut self, action: Action, _displays: &Displays) -> Result<(), InputFailure> {
        self.allowed()?;
        match action {
            Action::Key { key, change } => {
                let code = keys::mac(key).ok_or(InputFailure::Unsupported)?;
                self.key(code, change)
            }
            Action::Text(text) => self.text(&text),
            Action::Move { at } => {
                let to = self.point(at)?;
                self.move_to(to, None)?;
                self.confirm(to).await
            }
            Action::MoveBy { x, y } => {
                let from = self.whereabouts();
                let to = CGPoint {
                    x: from.x + f64::from(x),
                    y: from.y + f64::from(y),
                };
                self.move_to(clamped(&self.shared.screens.all(), from, to), Some((x, y)))
            }
            Action::Button { at, button, change } => {
                let to = self.point(at)?;
                self.button(to, number(button), change)?;
                self.confirm(to).await
            }
            Action::Wheel { at, by } => {
                let at = self.point(at)?;
                match by {
                    Wheel::Notches120 { x, y } => self.notches(at, x, y),
                    Wheel::Pixels { x, y } => self.pixels(at, x, y),
                }
            }
            Action::Touch { .. } => Err(InputFailure::Unsupported),
            Action::Pen { at, phase, pen } => {
                let at = self.point(at)?;
                self.pen(at, phase, pen)
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/macos/input.rs"]
mod tests;
