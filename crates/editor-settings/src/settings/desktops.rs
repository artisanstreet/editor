use super::{
    controller::SettingsController,
    search::{Detail, Row, Section},
    ui,
    view::ViewAction,
};
use aqua_ui::element::Element;
use artisan_api::desktop::{Chord, LayoutKeys, Limit, Preferences, Quality, SETTINGS_KEY};
use editor_core::Core;
use editor_ui::{
    kit::ButtonTone,
    segmented_control::{Segment, SegmentedControl},
    theme::ArtisanTheme,
};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum Mapping {
    #[default]
    Idle,
    Source,
    Target(Chord),
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Quality(Quality),
    Bandwidth(Limit),
    Actual(bool),
    Keyboard(LayoutKeys),
    Record,
    Cancel,
    Remove(Chord),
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
            Action::Record => {
                self.mapping = Mapping::Source;
                return;
            }
            Action::Cancel => {
                self.mapping = Mapping::Idle;
                return;
            }
            Action::Quality(quality) => prefs.quality = quality,
            Action::Bandwidth(limit) => prefs.limit = limit,
            Action::Actual(actual) => prefs.actual = actual,
            Action::Keyboard(keyboard) => prefs.keyboard = keyboard,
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

fn choice<T: Copy + Eq + 'static>(
    theme: &ArtisanTheme,
    actions: &Rc<dyn Fn(ViewAction)>,
    label: &'static str,
    current: T,
    options: &[(T, &'static str)],
    action: fn(T) -> Action,
) -> Element {
    let send = Rc::clone(actions);
    let (&(first, name), rest) = options
        .split_first()
        .expect("invariant: a desktop setting offers at least one choice");
    SegmentedControl::new(
        format!("desktop-{label}"),
        *theme,
        label,
        current,
        Segment::new(first, name),
    )
    .options(rest.iter().map(|(value, name)| Segment::new(*value, *name)))
    .carved()
    .on_change(move |value| send(ViewAction::Desktop(action(value))))
    .build()
}

pub(super) fn page(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    actions: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let prefs = &core.settings().preferences().remote_desktops;
    let quality = choice(
        theme,
        actions,
        "Picture quality",
        prefs.quality,
        &[
            (Quality::Clarity, "Clarity"),
            (Quality::Balanced, "Balanced"),
            (Quality::Competitive, "Competitive"),
            (Quality::Native, "Native"),
        ],
        Action::Quality,
    );
    let limit = choice(
        theme,
        actions,
        "Bandwidth limit",
        prefs.limit,
        &[
            (Limit::Ten, "10 Mbps"),
            (Limit::Fifty, "50 Mbps"),
            (Limit::Hundred, "100 Mbps"),
            (Limit::Unlimited, "Unlimited"),
        ],
        Action::Bandwidth,
    );
    let scale = choice(
        theme,
        actions,
        "Display size",
        prefs.actual,
        &[(false, "Fit to window"), (true, "Actual pixels")],
        Action::Actual,
    );
    let keys = choice(
        theme,
        actions,
        "Keyboard",
        prefs.keyboard,
        &[
            (LayoutKeys::Familiar, "Familiar"),
            (LayoutKeys::Native, "Native"),
            (LayoutKeys::Physical, "Physical"),
            (LayoutKeys::Custom, "Custom"),
        ],
        Action::Keyboard,
    );
    let picture = match prefs.quality {
        Quality::Clarity => "Lossless text and colour at up to 60 fps.",
        Quality::Balanced => "Up to 90 fps. Moving areas sharpen when they stop.",
        Quality::Competitive => "Stronger compression for fast motion at up to 240 fps.",
        Quality::Native => "Lossless updates at up to 120 fps on a fast connection.",
    };
    let keyboard = match prefs.keyboard {
        LayoutKeys::Familiar => "Type with your layout. Ctrl sends Command outside Mac terminals.",
        LayoutKeys::Native => "Type with your layout. The Windows key sends Command.",
        LayoutKeys::Physical => "Send key presses using the Mac’s keyboard layout.",
        LayoutKeys::Custom => "Use the shortcuts you define below. Other keys use Native mode.",
    };
    let size = if prefs.actual {
        "Show pixels one to one. Drag with the middle mouse button to pan."
    } else {
        "Show the whole screen at its original aspect ratio."
    };

    let mut sections = vec![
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
            vec![Row::described(
                "Keyboard",
                "layout familiar native physical custom",
                keyboard,
                Detail::WhenMatched,
                Some(keys),
            )],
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
