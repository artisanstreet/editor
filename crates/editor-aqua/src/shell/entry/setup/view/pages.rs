use super::{
    Action, ArtisanTheme, ButtonTone, Carve, Core, Destination, Element, Entry, Icon, Rc, Space,
    between, glyph, heading, ui,
};
use crate::settings::view::{self, ViewAction};
use crate::shell::entry::setup::{Feature, Mode, Permissions};
use crate::ui::{
    kit::{Spaced, Surface},
    segmented_control::{Segment, SegmentedControl},
    switch::Switch,
    text::mount::EditorController,
};

impl Feature {
    fn copy(self) -> (&'static str, &'static str) {
        match self {
            Self::Voice => (
                "Voice",
                "Speak instead of typing. Your speech is transcribed on this computer.",
            ),
            Self::Notifications => (
                "Notifications",
                "Get notified when an agent finishes or needs your attention.",
            ),
            Self::Suggestions => (
                "Suggestions",
                "Suggest a follow-up message after each turn.",
            ),
            Self::Resume => (
                "Continue after restart",
                "Resume interrupted work when Forge starts again.",
            ),
            Self::ComputerUse => (
                "Computer use",
                "Let agents see and control the agent display on this computer.",
            ),
            Self::Telemetry => (
                "Telemetry",
                artisan_api::switch_decl(self.key()).description,
            ),
        }
    }
}

impl Entry {
    pub(super) fn features(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        let rows = Feature::ALL
            .into_iter()
            .filter(|feature| *feature != Feature::Telemetry || !core.account().is_local())
            .map(|feature| {
                let (label, description) = feature.copy();
                let target = Rc::clone(&self.setup.action);
                let toggle = Switch::new(
                    format!("setup-switch-{}", feature.key()),
                    *theme,
                    self.setup.feature(core, feature),
                    label,
                )
                .on_change(move |enabled| {
                    target.replace(Some(Action::Feature(feature, enabled)));
                })
                .build();
                ui::row(theme, label, description, Some(toggle))
            })
            .collect();
        ui::stack(Space::S24)
            .child(heading(
                theme,
                "Make Artisan yours",
                "Choose the features you want to use. You can change them later in Settings.",
                false,
            ))
            .child(ui::card(theme, rows))
            .child(self.footer(theme, "Continue"))
            .build()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn speech_footer(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        use view::VoiceSetup;
        let defer = || {
            self.control(
                theme,
                "Not now",
                Action::ConfirmVoice(None),
                ButtonTone::Neutral,
            )
        };
        let choice = self.controller.voice_setup(core);
        let proceed = |label: &str| self.primary(theme, label, Action::ConfirmVoice(choice));
        let next = match choice {
            Some(VoiceSetup::Ready(_)) => proceed("Continue"),
            Some(VoiceSetup::Download(model)) => {
                let size = (model.bytes + 500_000) / 1_000_000;
                ui::actions()
                    .child(defer())
                    .child(proceed(&format!("Download and continue · {size} MB")))
                    .build()
            }
            None => defer(),
        };
        between(self.back_button(theme), next)
    }

    pub(super) fn speech(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        #[cfg(not(target_arch = "wasm32"))]
        let footer = self.speech_footer(core, theme);
        #[cfg(target_arch = "wasm32")]
        let footer = self.footer(theme, "Continue");
        ui::stack(Space::S16)
            .child(heading(
                theme,
                "Let’s hear your voice",
                "Speech recognition runs on this computer. Your test stays here.",
                false,
            ))
            .child(view::setup_speech(
                &self.controller,
                core,
                theme,
                &self.emit(),
            ))
            .child(footer)
            .build()
    }

    pub(super) fn computer_use(&self, theme: &ArtisanTheme) -> Element {
        let access = ui::row(
            theme,
            "Screen access",
            "An agent can see the configured agent display, move the pointer and type on this computer.",
            None,
        );
        let pause = ui::row(
            theme,
            "Shared input",
            "The mouse and keyboard are shared, even on a virtual monitor. Your input pauses automation.",
            None,
        );
        let approval = ui::row(
            theme,
            "Your approval",
            "Moving your windows, launching apps and reading the shared clipboard still require approval.",
            None,
        );
        ui::stack(Space::S24)
            .child(heading(
                theme,
                "Allow computer use?",
                "This permission applies only to this computer. Review it before continuing.",
                false,
            ))
            .child(ui::card(theme, vec![access, pause, approval]))
            .child(between(
                self.back_button(theme),
                ui::actions()
                    .child(self.control(
                        theme,
                        "Not now",
                        Action::DeclineComputerUse,
                        ButtonTone::Neutral,
                    ))
                    .child(self.primary(theme, "Allow on this computer", Action::Next))
                    .build(),
            ))
            .build()
    }

    pub(super) fn personalize(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        let target = Rc::clone(&self.setup.action);
        let permissions = SegmentedControl::new(
            "setup-access",
            *theme,
            "Default permissions",
            self.setup.permissions,
            Segment::new(Permissions::Auto, "Auto"),
        )
        .options([Segment::new(Permissions::Full, "Full access")])
        .carved()
        .on_change(move |choice| {
            target.replace(Some(Action::Permissions(choice)));
        })
        .build();
        let send = self.emit();
        let field = EditorController::from_shared(Rc::clone(&self.setup.instructions), move |_| {
            send(ViewAction::AccountPresentationChanged);
        })
        .element_with_notice_keyed(
            "setup-instructions",
            Mode::Prompt,
            theme,
            "For example, explain the trade-offs before editing files.",
            true,
            false,
        );
        let editor = Surface::Field.build(
            theme,
            vec![ui::stack(Space::S4).padded(Space::S12).child(field).build()],
        );
        let mut rows = Vec::new();
        if self.setup.preferred.is_some() {
            let explanation = match self.setup.permissions {
                Permissions::Auto => "Let the engine ask for approval when needed.",
                Permissions::Full => {
                    "Allow the engine to run commands and edit files without asking."
                }
            };
            rows.push(ui::row(
                theme,
                "Default permissions",
                explanation,
                Some(permissions),
            ));
        }
        rows.push(ui::block(
            ui::stack(Space::S8)
                .child(ui::label(theme, "Global instructions (optional)"))
                .child(editor)
                .build(),
        ));
        ui::stack(Space::S24)
            .child(heading(
                theme,
                "How should Artisan feel?",
                "Preview your preferences here. Scaling applies to this computer.",
                false,
            ))
            .child(view::setup_appearance(
                &self.controller,
                core,
                theme,
                self.emit(),
            ))
            .child(ui::card(theme, rows))
            .child(self.footer(theme, "Continue"))
            .build()
    }

    pub(super) fn projects(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        let mut projects: Vec<_> = core
            .active_host()
            .into_iter()
            .flat_map(|host| host.projects.values())
            .filter(|project| !project.removed && !project.id.is_scratch())
            .collect();
        projects.sort_by_key(|project| std::cmp::Reverse(project.seq));
        let mut rows = vec![ui::row(
            theme,
            "Open a folder",
            "Choose a project on this computer.",
            Some(self.primary(theme, "Choose folder", Action::Open(Destination::Folder))),
        )];
        for project in projects.into_iter().take(5) {
            let target = self.choose(Action::Open(Destination::Project(project.id.clone())));
            let open = ui::button(
                theme,
                format!("setup-project-{}", project.id),
                "Open",
                ButtonTone::Neutral,
                false,
                target,
            );
            rows.push(ui::machine_row(
                Some(ui::tile(glyph(
                    Icon::FolderCode,
                    20.0,
                    Carve::of(theme).ink_dim,
                ))),
                ui::stack(Space::S4)
                    .child(ui::label(theme, &project.name))
                    .child(ui::desc(theme, &project.path))
                    .build(),
                Some(open),
                true,
            ));
        }
        ui::stack(Space::S24)
            .child(heading(
                theme,
                "What are you working on?",
                "Start with a project or open an empty workspace.",
                false,
            ))
            .child(ui::card(theme, rows))
            .child(between(
                self.back_button(theme),
                self.control(
                    theme,
                    "Start without a project",
                    Action::Open(Destination::Workspace),
                    ButtonTone::Neutral,
                ),
            ))
            .build()
    }
}
