use super::super::{
    controller::Composer,
    swap::{Faces, voice_glyph},
    transcript::Transcript,
};
use super::{
    ArtisanTheme, AssetId, ComposerAction, ComposerEffect, ComposerOwner, Element, Finish,
    IconButton, IconButtonSize, Primary, Rc, TextRole,
};
use editor_core::{Core, Problem, Screen};
use editor_speech::{
    Language, MODELS, download,
    input::{Input, Microphone},
    voice::{ModelState, Pace, Phase, Reading, Test, Wake},
};
use editor_ui::text::editor::{EditOutcome, Editor};

pub(super) enum Dictation {
    Disabled,
    Ready,
    Recording {
        test: Test,
        reading: Box<Reading>,
        transcript: Transcript,
    },
}

impl Dictation {
    pub(super) fn for_core(core: &Core) -> Self {
        if core
            .settings()
            .get("voice_enabled")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            Self::Ready
        } else {
            Self::Disabled
        }
    }

    pub(super) const fn active(&self) -> bool {
        matches!(self, Self::Recording { .. })
    }

    fn start(core: &Core, wake: Wake) -> Result<Self, Problem> {
        let setting = |key: &str| core.settings().get(key).and_then(serde_json::Value::as_str);
        let selected = setting("speech_model").unwrap_or("auto");
        let mut found = None;
        for model in MODELS {
            if (selected == "auto" || selected == model.slug)
                && download::installed(model).map_err(|error| {
                    Problem::caused_by("Couldn’t check the speech model.", &error)
                })?
            {
                found = Some(model);
                break;
            }
        }
        let model = found.ok_or_else(|| {
            Problem::new("Download a model in Speech settings to use voice input.")
        })?;
        let path = download::model_path(model)
            .map_err(|error| Problem::caused_by("Couldn’t locate the speech model.", &error))?;
        let language = setting("speech_language").and_then(Language::from_code);
        let test = Test::start(Input::from_setting(setting("microphone")), wake)
            .map_err(|error| Problem::caused_by("Couldn’t start the microphone.", &error))?;
        test.recognize(path, language)
            .map_err(|error| Problem::caused_by("Couldn’t start recognition.", &error))?;
        Ok(Self::Recording {
            test,
            reading: Box::default(),
            transcript: Transcript::default(),
        })
    }
}

fn status(reading: &Reading) -> String {
    match &reading.phase {
        Phase::Starting => "Connecting to microphone…".to_owned(),
        Phase::Reconnecting(reason) => format!("{reason} Trying again…"),
        Phase::Listening(microphone) => {
            let listening = match microphone {
                Microphone::Chosen => "Listening",
                Microphone::SystemDefault => "Listening with the system microphone",
            };
            match (&reading.model, reading.pace) {
                (ModelState::Loading, _) => format!("{listening} · Loading speech model…"),
                (_, Pace::PhraseByPhrase) => {
                    format!("{listening} · Your words appear when you pause")
                }
                (
                    ModelState::Missing | ModelState::Ready | ModelState::Failed(_),
                    Pace::Live { .. },
                ) => listening.to_owned(),
            }
        }
        Phase::Finishing => "Finishing your last words…".to_owned(),
        Phase::Stopped => "Microphone off".to_owned(),
    }
}

pub(super) fn write(
    editor: &mut Editor,
    transcript: &mut Transcript,
    reading: &Reading,
) -> EditOutcome {
    if editor.take_interruption() {
        transcript.interrupted();
    }
    let mut outcome = EditOutcome::Unchanged;
    for passage in transcript.advance(reading) {
        match editor.dictate(&passage.words, passage.confirmed) {
            EditOutcome::LimitReached => return EditOutcome::LimitReached,
            EditOutcome::Changed => outcome = EditOutcome::Changed,
            EditOutcome::Unchanged => {}
        }
        if passage.finished {
            editor.finish_phrase();
        }
    }
    outcome
}

impl ComposerOwner {
    pub(super) fn voice_controls(
        &self,
        theme: &ArtisanTheme,
        composer: &Composer,
        face: Primary,
        disabled: bool,
    ) -> (Option<Element>, Option<Element>, bool) {
        if !composer.draft_editable() || composer.questionnaire.writing_answer() {
            return (None, None, disabled);
        }
        let state = self.voice.borrow();
        let (icon, label, preview, finishing) = match &*state {
            Dictation::Disabled => return (None, None, disabled),
            Dictation::Ready => (AssetId::TABLER_MICROPHONE, "Voice input", None, false),
            Dictation::Recording { reading, .. } => (
                AssetId::TABLER_PLAYER_STOP_FILLED,
                "Finish dictation",
                Some(
                    TextRole::Caption
                        .text(theme, status(reading))
                        .wrap(true)
                        .build(),
                ),
                matches!(reading.phase, Phase::Finishing),
            ),
        };
        let emit = Rc::clone(&self.dispatch);
        let tint = self
            .primary_swap
            .get()
            .solar_level(web_time::Instant::now());
        let button = IconButton::new(
            "composer-voice",
            *theme,
            icon,
            label,
            IconButtonSize::Md,
            Finish::Plain,
        )
        .disabled(finishing)
        .on_activate(move |_| emit(ComposerAction::Voice))
        .build_with_glyph(voice_glyph(Faces::at(tint), icon));
        (
            Some(button),
            preview,
            disabled || (state.active() && !matches!(face, Primary::Stop)),
        )
    }

    pub(super) fn toggle_voice(&self, core: &Core) {
        let mut composer = self.controller.borrow_mut();
        if !composer.draft_editable() || composer.questionnaire.writing_answer() {
            return;
        }
        let mut voice = self.voice.borrow_mut();
        match &mut *voice {
            Dictation::Disabled => {}
            Dictation::Ready => match Dictation::start(core, self.answers.waker()) {
                Ok(started) => {
                    composer.notice = None;
                    composer.editor.borrow_mut().start_dictation();
                    *voice = started;
                }
                Err(error) => composer.notice = Some(error),
            },
            Dictation::Recording { test, .. } => test.stop(),
        }
    }

    pub(super) fn drain_voice(&self, core: &Core, effects: &mut Vec<ComposerEffect>) -> bool {
        let mut voice = self.voice.borrow_mut();
        let current = Dictation::for_core(core);
        let mut composer = self.controller.borrow_mut();
        if matches!(current, Dictation::Disabled)
            || matches!(*voice, Dictation::Disabled)
            || !matches!(
                core.screen(),
                Screen::NewThread { .. } | Screen::Thread { .. }
            )
            || !composer.draft_editable()
            || composer.questionnaire.writing_answer()
            || (voice.active() && !composer.editor.borrow().dictating())
        {
            composer.editor.borrow_mut().end_dictation();
            let changed = std::mem::discriminant(&*voice) != std::mem::discriminant(&current);
            *voice = current;
            return changed;
        }
        let Dictation::Recording {
            test,
            reading,
            transcript,
        } = &mut *voice
        else {
            return false;
        };
        let shown = status(reading);
        if let Some(latest) = test.changed() {
            **reading = latest;
        }
        if composer.editor.borrow().marked_range().is_some() {
            return status(reading) != shown;
        }
        let written = write(&mut composer.editor.borrow_mut(), transcript, reading);
        if written == EditOutcome::Changed {
            composer.edited();
            composer.sync_mentions();
            self.editor.reveal_caret();
            effects.push(ComposerEffect::EditorChanged);
        }
        let notice = match (&reading.phase, &reading.model) {
            _ if written == EditOutcome::LimitReached => Some(Problem::new(
                "There isn’t enough room in this message for more words.",
            )),
            (_, ModelState::Failed(error)) => Some(Problem::caused_by(error.to_string(), &**error)),
            (Phase::Stopped, ModelState::Missing | ModelState::Loading | ModelState::Ready) => {
                reading.spoken().is_empty().then(|| {
                    Problem::new("No speech detected. Check the microphone in Speech settings.")
                })
            }
            (
                Phase::Starting | Phase::Listening(_) | Phase::Reconnecting(_) | Phase::Finishing,
                ModelState::Missing | ModelState::Loading | ModelState::Ready,
            ) => return written == EditOutcome::Changed || status(reading) != shown,
        };
        if notice.is_some() {
            composer.notice = notice;
        }
        composer.editor.borrow_mut().end_dictation();
        effects.extend([ComposerEffect::EditorChanged, ComposerEffect::FocusEditor]);
        *voice = Dictation::Ready;
        true
    }
}
