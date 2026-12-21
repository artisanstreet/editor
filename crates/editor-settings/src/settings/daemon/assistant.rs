use super::controls::{Group, Panel, Setting, row, send};
use super::{
    Action, Avatar, Change, Emit, Field, HostData, Initiative, OptionValue, QuietHours,
    SettingsController,
};
use artisan_api::daemon::{Extra, Eyes, Finish, Profile, Shape};
use editor_ui::{
    segmented_control::{Segment, SegmentedControl},
    select::SelectEntry,
    switch::Switch,
    theme::ArtisanTheme,
};
use std::rc::Rc;

fn identity(panel: &Panel<'_>, profile: &Profile) -> Group {
    let entries = [
        (Avatar::Studio, "Studio"),
        (Avatar::Robot, "Robot"),
        (Avatar::Sun, "Sun"),
        (Avatar::Moon, "Moon"),
        (Avatar::Bolt, "Bolt"),
        (Avatar::User, "Person"),
    ]
    .into_iter()
    .map(|(value, label)| SelectEntry::item(OptionValue::Change(Change::Avatar(value)), label))
    .collect();
    let avatar = panel.select(
        "daemon-avatar",
        "Icon",
        Some(OptionValue::Change(Change::Avatar(profile.avatar))),
        entries,
    );
    Group::rows(
        "Your assistant",
        vec![
            panel.edit(
                Field::Name,
                "Name",
                "What do you call your assistant?",
                &profile.name,
            ),
            row("Icon", "", Some(avatar)),
            panel.edit(
                Field::Personality,
                "Personality",
                "Describe how you like to talk and work. All projects share this style.",
                &profile.personality,
            ),
        ],
    )
}

fn studio(panel: &Panel<'_>, profile: &Profile, core: &editor_core::Core) -> Group {
    let look = profile.appearance;
    let value = |v| OptionValue::Change(Change::Appearance(v));
    let preview = aqua_ui::element::Container::row()
        .style(aqua_ui::style::Style::new().align(aqua_ui::AlignItems::CENTER))
        .child(editor_ui::companion::view(look, 96.))
        .child(panel.button("daemon-preview", "Try Groove", Action::PreviewGroove))
        .build();
    let mut rows = vec![row(
        "Preview",
        "See the dance without listening to system audio.",
        Some(preview),
    )];
    let entries = Shape::ALL
        .iter()
        .map(|&choice| {
            let label = match choice {
                Shape::Wisp => "Wisp",
                Shape::Orb => "Orb",
                Shape::Bloom => "Bloom",
                Shape::Squircle => "Squircle",
                Shape::Pebble => "Pebble",
                Shape::Heart => "Heart",
                Shape::Kitten => "Kitten",
                Shape::Star => "Star",
                Shape::Cloud => "Cloud",
                Shape::Pear => "Pear",
                Shape::Gem => "Gem",
                Shape::Drop => "Drop",
            };
            SelectEntry::item(
                value(artisan_api::daemon::Appearance {
                    shape: choice,
                    ..look
                }),
                label,
            )
        })
        .collect();
    rows.push(row(
        "Shape",
        "",
        Some(panel.select("daemon-shape", "Shape", Some(value(look)), entries)),
    ));
    let entries = Finish::ALL
        .iter()
        .map(|&choice| {
            let label = match choice {
                Finish::Glacier => "Glacier",
                Finish::Aurora => "Aurora",
                Finish::Orchid => "Orchid",
                Finish::Sunset => "Sunset",
                Finish::Ember => "Ember",
                Finish::Citrus => "Citrus",
                Finish::Lagoon => "Lagoon",
                Finish::Moonstone => "Moonstone",
                Finish::Obsidian => "Obsidian",
                Finish::Iridescent => "Iridescent",
                Finish::Chrome => "Chrome",
                Finish::Gold => "Gold",
                Finish::PurpleGold => "Purple Gold",
                Finish::CandyRed => "Candy Red",
                Finish::BlackTitanium => "Black Titanium",
                Finish::Custom => "Custom pearl",
            };
            SelectEntry::item(
                value(artisan_api::daemon::Appearance {
                    finish: choice,
                    ..look
                }),
                label,
            )
        })
        .collect();
    rows.push(row(
        "Finish",
        "",
        Some(panel.select("daemon-finish", "Finish", Some(value(look)), entries)),
    ));
    if look.finish == Finish::Custom {
        rows.push(panel.edit(
            Field::Pearl,
            "Pearl colors",
            "Two hex colors",
            &look.pearl.to_string(),
        ));
    }
    let entries = Eyes::ALL
        .iter()
        .map(|&choice| {
            let label = match choice {
                Eyes::Rune => "Rune",
                Eyes::Button => "Button",
                Eyes::Joy => "Joy",
                Eyes::Sleepy => "Sleepy",
                Eyes::Wink => "Wink",
                Eyes::Cyclops => "Cyclops",
            };
            SelectEntry::item(
                value(artisan_api::daemon::Appearance {
                    eyes: choice,
                    ..look
                }),
                label,
            )
        })
        .collect();
    rows.push(row(
        "Eyes",
        "",
        Some(panel.select("daemon-eyes", "Eyes", Some(value(look)), entries)),
    ));
    let entries = Extra::ALL
        .iter()
        .map(|&choice| {
            let label = match choice {
                Extra::None => "None",
                Extra::Orbit => "Orbit",
                Extra::Crown => "Crown",
                Extra::Wings => "Wings",
                Extra::Antenna => "Antenna",
                Extra::Sprout => "Sprout",
            };
            SelectEntry::item(
                value(artisan_api::daemon::Appearance {
                    extra: choice,
                    ..look
                }),
                label,
            )
        })
        .collect();
    rows.push(row(
        "Extra",
        "",
        Some(panel.select("daemon-extra", "Extra", Some(value(look)), entries)),
    ));
    if cfg!(any(windows, target_os = "macos", target_os = "linux")) {
        let emit = Rc::clone(panel.emit);
        let groove = Switch::new(
            "daemon-groove",
            *panel.theme,
            core.settings().preferences().daemon_groove.on(),
            "Groove",
        )
        .on_change(move |on| emit(super::ViewAction::Daemon(Action::Groove(on))))
        .build();
        rows.insert(1,row(
            "Groove",
            if panel.form.groove_failed.get() {
                "Can't hear playback. Check your output device and audio permissions, then turn Groove off and on."
            }else{
                "Move to the beat of this computer’s audio. Processed locally, never recorded. No microphone."
            },
            Some(groove),
        ));
    }
    Group::rows("Avatar studio", rows)
}

fn initiative(panel: &Panel<'_>, value: Initiative) -> Setting {
    let emit = Rc::clone(panel.emit);
    let control = SegmentedControl::new(
        "daemon-initiative",
        *panel.theme,
        "Initiative",
        value,
        Segment::new(Initiative::Passive, "Passive"),
    )
    .options([
        Segment::new(Initiative::Proactive, "Proactive"),
        Segment::new(Initiative::Cracked, "Cracked"),
    ])
    .carved()
    .on_change(move |value| send(&emit, Change::Initiative(value)))
    .build();
    let detail = match value {
        Initiative::Passive => "Only acts on requests and watches you set.",
        Initiative::Proactive => "Investigates failures and asks before editing.",
        Initiative::Cracked => {
            "Can start local test repairs in clean projects. Review the changes before publishing."
        }
    };
    row("Initiative", detail, Some(control))
}

fn notifications(panel: &Panel<'_>, profile: &Profile) -> Setting {
    let emit = Rc::clone(panel.emit);
    let enabled = profile.notifications(&panel.form.project());
    let control = Switch::new(
        "daemon-notifications",
        *panel.theme,
        enabled,
        "Chat notifications",
    )
    .on_change(move |on| send(&emit, Change::Notifications(on)))
    .build();
    row(
        "Chat notifications",
        "Notify for replies and project updates. Reminders and questions follow General settings.",
        Some(control),
    )
}

fn quiet(panel: &Panel<'_>, hours: Option<QuietHours>) -> Vec<Setting> {
    let emit = Rc::clone(panel.emit);
    let enabled = Switch::new("daemon-quiet", *panel.theme, hours.is_some(), "Quiet hours")
        .on_change(move |on| {
            send(
                &emit,
                Change::Quiet(on.then_some(QuietHours {
                    start_utc: 22,
                    end_utc: 7,
                })),
            );
        })
        .build();
    let shared = panel.form.scope.as_ref().is_some_and(|project| {
        panel
            .host
            .settings
            .daemon_profile()
            .projects
            .get(project)
            .is_none_or(|options| options.quiet.is_none())
    });
    let mut rows = vec![row(
        "Quiet hours",
        if shared {
            "Uses shared hours. Change this switch or the times to override them here."
        } else {
            "Hold reminders and background work during these hours."
        },
        Some(enabled),
    )];
    if let Some(current) = hours {
        for (key, label, start) in [
            ("daemon-sleep", "From (UTC)", true),
            ("daemon-wake", "Until (UTC)", false),
        ] {
            let entries = (0..24)
                .filter_map(|hour| {
                    let period = if start {
                        QuietHours {
                            start_utc: hour,
                            ..current
                        }
                    } else {
                        QuietHours {
                            end_utc: hour,
                            ..current
                        }
                    };
                    (period.start_utc != period.end_utc).then(|| {
                        SelectEntry::item(
                            OptionValue::Change(Change::Quiet(Some(period))),
                            format!("{hour:02}:00"),
                        )
                    })
                })
                .collect();
            rows.push(row(
                label,
                "",
                Some(panel.select(
                    key,
                    label,
                    Some(OptionValue::Change(Change::Quiet(Some(current)))),
                    entries,
                )),
            ));
        }
    }
    rows
}

pub(in crate::settings) fn assistant(
    controller: &SettingsController,
    host: &HostData,
    core: &editor_core::Core,
    theme: &ArtisanTheme,
    emit: &Emit,
) -> Vec<Group> {
    let panel = Panel {
        form: &controller.daemon,
        host,
        theme,
        emit,
    };
    let profile = host.settings.daemon_profile();
    let mut groups = panel.errors();
    groups.push(identity(&panel, profile));
    if profile.avatar == Avatar::Studio {
        groups.push(studio(&panel, profile, core));
    }
    let project = panel.form.project();
    let options = profile.projects.get(&project);
    let mut rows = vec![panel.scope("daemon-assistant-scope")];
    if !project.is_scratch() {
        rows.push(panel.edit(
            Field::Project,
            "Project instructions",
            "Additional guidance for this project only.",
            options.map_or("", |rules| rules.instructions.as_str()),
        ));
    }
    rows.push(initiative(&panel, profile.initiative(&project)));
    rows.push(notifications(&panel, profile));
    let entries = (1..=8)
        .map(|count| {
            SelectEntry::item(
                OptionValue::Change(Change::Concurrency(count)),
                count.to_string(),
            )
        })
        .collect();
    let concurrency = options
        .and_then(|rules| rules.concurrency)
        .unwrap_or(profile.concurrency);
    rows.push(row(
        "Parallel tasks",
        "How many workers can run at once.",
        Some(panel.select(
            "daemon-capacity",
            "Tasks",
            Some(OptionValue::Change(Change::Concurrency(concurrency))),
            entries,
        )),
    ));
    if project.is_scratch() {
        let toggle = Rc::clone(emit);
        let pause = Switch::new(
            "daemon-pause",
            *theme,
            profile.paused,
            "Pause background work",
        )
        .on_change(move |value| send(&toggle, Change::Pause(value)))
        .build();
        rows.push(row(
            "Pause background work",
            "You can still chat, receive reminders and stop running tasks.",
            Some(pause),
        ));
        rows.extend(quiet(&panel, profile.quiet));
    } else {
        rows.push(
            panel.edit(
                Field::ProjectLimit,
                "Daily background limit",
                "Leave blank to use the shared budget.",
                &options
                    .and_then(|rules| rules.daily_limit)
                    .map_or_else(String::new, |limit| limit.to_string()),
            ),
        );
        rows.extend(quiet(&panel, profile.quiet_hours(&project)));
        if options.is_some_and(|options| options.quiet.is_some()) {
            rows.push(row(
                "Use shared hours",
                "Keep the other project settings.",
                Some(panel.button(
                    "daemon-inherit-hours",
                    "Reset",
                    Action::Select(OptionValue::Change(Change::SharedHours)),
                )),
            ));
        }
        if options.is_some() {
            rows.push(row(
                "Use shared settings",
                "Remove this project’s overrides, including model choices.",
                Some(panel.button(
                    "daemon-inherit",
                    "Reset",
                    Action::Select(OptionValue::Change(Change::InheritProject)),
                )),
            ));
        }
    }
    groups.push(Group::rows("How it works", rows));
    groups
}
