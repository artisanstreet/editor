#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod computer;

use super::{
    controller::{Menu, SettingsController},
    search::{Detail, Row, Section},
    ui,
    view::ViewAction,
};
use aqua_ui::element::Element;
use artisan_api::desktop::{Chord, LayoutKeys, Limit, Preferences, Quality, SETTINGS_KEY, Touch};
use editor_core::Core;
use editor_ui::{
    kit::ButtonTone,
    select::{Select, SelectEntry, SelectMenu, SelectState},
    theme::ArtisanTheme,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum Mapping {
    #[default]
    Idle,
    Source,
    Target(Chord),
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Menu(bool),
    Quality(Quality),
    Bandwidth(Limit),
    Actual(bool),
    Keyboard(LayoutKeys),
    Touch(Touch),
    Record,
    Cancel,
    Remove(Chord),
    #[cfg(not(target_arch = "wasm32"))]
    Computer(editor_core::desktop::Step),
}

impl SettingsController {
    #[must_use]
    pub fn recording_shortcut(&self) -> bool {
        !matches!(self.mapping, Mapping::Idle)
    }

    pub fn record_shortcut(&mut self, core: &mut Core, chord: Option<Chord>) {
        match (self.mapping, chord) {
            (_, None) => self.mapping = Mapping::Idle,
            (Mapping::Source, Some(source)) => self.mapping = Mapping::Target(source),
            (Mapping::Target(source), Some(target)) => {
                let mut prefs = core.settings().preferences().remote_desktops.clone();
                prefs.bindings.retain(|(from, _)| *from != source);
                if source != target {
                    prefs.bindings.push((source, target));
                }
                self.save_desktops(core, &prefs);
            }
            (Mapping::Idle, Some(_)) => {
                unreachable!("invariant: a shortcut requires an active recording")
            }
        }
    }

    pub(super) fn desktop_action(&mut self, core: &mut Core, action: Action) {
        let mut prefs = core.settings().preferences().remote_desktops.clone();
        match action {
            Action::Menu(open) => {
                self.reported_menus.report(Menu::Desktop, open);
                return;
            }
            Action::Record => {
                self.mapping = Mapping::Source;
                return;
            }
            Action::Cancel => {
                self.mapping = Mapping::Idle;
                return;
            }
            #[cfg(not(target_arch = "wasm32"))]
            Action::Computer(step) => {
                self.computer.change(core.this_computer(), step);
                return;
            }
            Action::Quality(quality) => prefs.quality = quality,
            Action::Bandwidth(limit) => prefs.limit = limit,
            Action::Actual(actual) => prefs.actual = actual,
            Action::Keyboard(keyboard) => prefs.keyboard = keyboard,
            Action::Touch(touch) => prefs.touch = touch,
            Action::Remove(source) => prefs.bindings.retain(|(from, _)| *from != source),
        }
        self.save_desktops(core, &prefs);
    }

    fn save_desktops(&mut self, core: &mut Core, prefs: &Preferences) {
        self.mapping = Mapping::Idle;
        self.set_editor_setting(
            core,
            SETTINGS_KEY,
            serde_json::to_value(prefs).expect("invariant: remote desktop preferences serialize"),
        );
    }
}

#[derive(Debug)]
struct Dropdown<T: 'static> {
    key: &'static str,
    label: &'static str,
    options: &'static [(T, &'static str)],
    action: fn(T) -> Action,
    state: Rc<RefCell<SelectState<T>>>,
}

impl<T: Copy + Eq + 'static> Dropdown<T> {
    fn new(
        key: &'static str,
        label: &'static str,
        options: &'static [(T, &'static str)],
        action: fn(T) -> Action,
    ) -> Self {
        Self {
            key,
            label,
            options,
            action,
            state: Rc::new(RefCell::new(SelectState::new(web_time::Instant::now()))),
        }
    }

    fn entries(&self) -> Vec<SelectEntry<T>> {
        self.options
            .iter()
            .map(|&(value, label)| SelectEntry::item(value, label))
            .collect()
    }

    fn trigger(&self, current: T, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
        let change = Rc::clone(emit);
        let open = Rc::clone(emit);
        let action = self.action;
        ui::fixed(
            Select::new(
                self.key,
                *theme,
                Some(current),
                self.entries(),
                Rc::clone(&self.state),
            )
            .label(self.label)
            .on_change(move |value| change(ViewAction::Desktop(action(value))))
            .on_open_change(move |visible| open(ViewAction::Desktop(Action::Menu(visible))))
            .build(),
        )
    }

    fn popup(&self, current: T, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Popup {
        let is_open = self.state.borrow().is_open();
        let content = is_open.then(|| {
            let change = Rc::clone(emit);
            let open = Rc::clone(emit);
            let action = self.action;
            SelectMenu::new(
                *theme,
                Some(current),
                self.entries(),
                Rc::clone(&self.state),
                ui::CONTROL_WIDTH,
            )
            .on_change(move |value| change(ViewAction::Desktop(action(value))))
            .on_open_change(move |visible| open(ViewAction::Desktop(Action::Menu(visible))))
            .into_parts()
        });
        (self.key, content)
    }
}

type Popup = (
    &'static str,
    Option<(Element, aqua_ui::popup::PopupOptions)>,
);

#[derive(Debug)]
pub struct Controls {
    quality: Dropdown<Quality>,
    limit: Dropdown<Limit>,
    size: Dropdown<bool>,
    keyboard: Dropdown<LayoutKeys>,
    touch: Dropdown<Touch>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            quality: Dropdown::new(
                "settings-desktop-quality",
                "Picture quality",
                &[
                    (Quality::Clarity, "Clarity"),
                    (Quality::Balanced, "Balanced"),
                    (Quality::Competitive, "Competitive"),
                    (Quality::Native, "Native"),
                ],
                Action::Quality,
            ),
            limit: Dropdown::new(
                "settings-desktop-limit",
                "Bandwidth limit",
                &[
                    (Limit::Ten, "10 Mbps"),
                    (Limit::Fifty, "50 Mbps"),
                    (Limit::Hundred, "100 Mbps"),
                    (Limit::Unlimited, "Unlimited"),
                ],
                Action::Bandwidth,
            ),
            size: Dropdown::new(
                "settings-desktop-size",
                "Display size",
                &[(false, "Fit to window"), (true, "Actual pixels")],
                Action::Actual,
            ),
            keyboard: Dropdown::new(
                "settings-desktop-keyboard",
                "Keyboard",
                &[
                    (LayoutKeys::Familiar, "Familiar"),
                    (LayoutKeys::Native, "Native"),
                    (LayoutKeys::Physical, "Physical"),
                    (LayoutKeys::Custom, "Custom"),
                ],
                Action::Keyboard,
            ),
            touch: Dropdown::new(
                "settings-desktop-touch",
                "Touch",
                &[(Touch::Direct, "Direct"), (Touch::Trackpad, "Trackpad")],
                Action::Touch,
            ),
        }
    }
}

impl Controls {
    pub fn popups(
        &self,
        prefs: &Preferences,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) -> [Popup; 5] {
        [
            self.quality.popup(prefs.quality, theme, emit),
            self.limit.popup(prefs.limit, theme, emit),
            self.size.popup(prefs.actual, theme, emit),
            self.keyboard.popup(prefs.keyboard, theme, emit),
            self.touch.popup(prefs.touch, theme, emit),
        ]
    }

    pub(super) fn advance_edges(
        &self,
        ui: &mut aqua::UiApp,
        theme: &ArtisanTheme,
        reduced: bool,
        now: web_time::Instant,
    ) -> bool {
        self.quality
            .state
            .borrow()
            .advance_edges(ui, theme, reduced, now)
            || self
                .limit
                .state
                .borrow()
                .advance_edges(ui, theme, reduced, now)
            || self
                .size
                .state
                .borrow()
                .advance_edges(ui, theme, reduced, now)
            || self
                .keyboard
                .state
                .borrow()
                .advance_edges(ui, theme, reduced, now)
            || self
                .touch
                .state
                .borrow()
                .advance_edges(ui, theme, reduced, now)
    }
}

pub(super) fn page(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    actions: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let prefs = &core.settings().preferences().remote_desktops;
    let controls = &controller.desktops;
    let quality = controls.quality.trigger(prefs.quality, theme, actions);
    let limit = controls.limit.trigger(prefs.limit, theme, actions);
    let scale = controls.size.trigger(prefs.actual, theme, actions);
    let keys = controls.keyboard.trigger(prefs.keyboard, theme, actions);
    let touch = controls.touch.trigger(prefs.touch, theme, actions);
    let picture = match prefs.quality {
        Quality::Clarity => "Lossless text and colour at up to 60 fps.",
        Quality::Balanced => "Up to 90 fps. Moving areas sharpen when they stop.",
        Quality::Competitive => {
            "Stronger compression for fast motion, as fast as the remote screen refreshes."
        }
        Quality::Native => "Lossless updates at up to 120 fps on a fast connection.",
    };
    let keyboard = match prefs.keyboard {
        LayoutKeys::Familiar => {
            "Type with your layout. Shortcuts follow this device, so Ctrl + C sends Command + C to a Mac."
        }
        LayoutKeys::Native => {
            "Type with your layout. Ctrl, Alt and the Windows or Command key are sent unchanged."
        }
        LayoutKeys::Physical => "Send key presses using the remote computer’s keyboard layout.",
        LayoutKeys::Custom => "Use the shortcuts you define below. Other keys are sent unchanged.",
    };
    let size = if prefs.actual {
        "Show pixels one to one. Drag with the middle mouse button, or pinch and drag with two fingers, to pan."
    } else {
        "Show the whole screen at its original aspect ratio."
    };

    let mut sections = vec![
        #[cfg(not(target_arch = "wasm32"))]
        controller.computer.section(theme, actions),
        Section::rows(
            "Display",
            vec![
                Row::described(
                    "Picture quality",
                    "clarity balanced competitive native fps",
                    picture,
                    Detail::WhenMatched,
                    Some(quality),
                ),
                Row::described(
                    "Bandwidth limit",
                    "connection network mbps unlimited",
                    "Lower limits can reduce the frame rate.",
                    Detail::WhenMatched,
                    Some(limit),
                ),
                Row::described(
                    "Display size",
                    "fit window actual pixels",
                    size,
                    Detail::WhenMatched,
                    Some(scale),
                ),
            ],
        ),
        Section::rows(
            "Input",
            vec![
                Row::described(
                    "Keyboard",
                    "layout familiar native physical custom",
                    keyboard,
                    Detail::WhenMatched,
                    Some(keys),
                ),
                Row::described(
                    "Touch",
                    "finger tablet phone direct trackpad pointer",
                    match prefs.touch {
                        Touch::Direct => {
                            "Tap what you want to click. Hold for a right click, and scroll or zoom with two fingers."
                        }
                        Touch::Trackpad => {
                            "Slide anywhere to move the pointer. Tap to click, and hold to drag."
                        }
                    },
                    Detail::WhenMatched,
                    Some(touch),
                ),
            ],
        ),
    ];
    if prefs.keyboard == LayoutKeys::Custom {
        sections.push(shortcuts(theme, prefs, controller.mapping, actions));
    }
    sections
}

fn shortcuts(
    theme: &ArtisanTheme,
    prefs: &Preferences,
    mapping: Mapping,
    actions: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let (label, prompt, action) = match mapping {
        Mapping::Idle => (
            "Add shortcut",
            "Keyboard shortcuts".to_owned(),
            Action::Record,
        ),
        Mapping::Source => (
            "Cancel",
            "Press the shortcut on this computer.".into(),
            Action::Cancel,
        ),
        Mapping::Target(source) => (
            "Cancel",
            format!("Press the shortcut to send for {}.", source.label()),
            Action::Cancel,
        ),
    };
    let send = Rc::clone(actions);
    let mut rows = vec![Row::setting(
        prompt,
        "record mapping",
        ui::button(
            theme,
            "desktop-record",
            label,
            ButtonTone::Neutral,
            false,
            move || send(ViewAction::Desktop(action)),
        ),
    )];
    for (index, &(source, target)) in prefs.bindings.iter().enumerate() {
        let send = Rc::clone(actions);
        rows.push(Row::setting(
            format!("{} → {}", source.label(), target.label()),
            "mapping",
            ui::button(
                theme,
                format!("desktop-remove-{index}"),
                "Remove",
                ButtonTone::Neutral,
                false,
                move || send(ViewAction::Desktop(Action::Remove(source))),
            ),
        ));
    }
    Section::rows("Custom shortcuts", rows)
}
