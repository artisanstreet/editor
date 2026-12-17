use super::{Action, ArtisanTheme, ButtonTone, Core, Element, Entry, Progress, Rc, Space, ui};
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
        Self::step(
            ui::card(theme, rows),
            self.primary(theme, "Continue", Action::Next),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn speech_proceed(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        use view::VoiceSetup;
        let choice = self.controller.voice_setup(core);
        let label = match choice {
            Some(VoiceSetup::Download(_)) => "Download and continue",
            Some(VoiceSetup::Ready(_)) | None => "Continue",
        };
        self.primary(theme, label, Action::ConfirmVoice(choice))
    }

    pub(super) fn speech(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        #[cfg(not(target_arch = "wasm32"))]
        let proceed = self.speech_proceed(core, theme);
        #[cfg(target_arch = "wasm32")]
        let proceed = self.primary(theme, "Continue", Action::Next);
        Self::step(
            view::setup_speech(&self.controller, core, theme, &self.emit()),
            proceed,
        )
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
        let problem = match &self.setup.save {
            Progress::Failed(problem) => {
                Some(ui::problem(theme, "setup-save-error", problem).build())
            }
            Progress::Idle | Progress::Applying { .. } => None,
        };
        let saving = matches!(self.setup.save, Progress::Applying { .. });
        Self::step(
            ui::stack(Space::S24)
                .child(view::setup_appearance(
                    &self.controller,
                    core,
                    theme,
                    self.emit(),
                ))
                .child(ui::card(theme, rows))
                .children(problem)
                .build(),
            ui::button(
                theme,
                "setup-Continue",
                "Continue",
                ButtonTone::Primary,
                saving,
                self.choose(Action::Next),
            ),
        )
    }
}
