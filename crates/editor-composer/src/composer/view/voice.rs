use super::super::{
    controller::Composer,
    swap::{Faces, voice_glyph},
};
use super::{
    ArtisanTheme, AssetId, ComposerAction, ComposerEffect, ComposerOwner, Element, Finish,
    IconButton, IconButtonSize, Primary, Rc, TextRole,
};
use editor_core::{Core, Problem, Screen};
use editor_speech::{
    Language, MODELS, download,
    input::Input,
    voice::{ModelState, Phase, Reading, Test, Wake},
};
use editor_ui::text::editor::{EditOutcome, Editor};

pub(super) enum Dictation {
    Disabled,
    Ready,
    Recording { test: Test, reading: Box<Reading> },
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
        })
    }
}

fn transcript(theme: &ArtisanTheme, reading: &Reading) -> Element {
    let status = match reading.phase {
        Phase::Starting => "Connecting to microphone…",
        Phase::Listening if matches!(reading.model, ModelState::Loading) => {
            "Listening · Loading speech model…"
        }
        Phase::Listening => "Listening · Press stop to insert your words",
        Phase::Finishing => "Finishing transcription…",
        Phase::Stopped | Phase::Failed(_) => "Microphone off",
    };
    let text = [reading.committed.as_str(), reading.tentative.as_str()].join(" ");
    let prompt = if text.trim().is_empty() {
        status.to_owned()
    } else {
        let start = text
            .char_indices()
            .rev()
            .nth(155)
            .map_or(0, |(offset, _)| offset);
        format!("{status}\n{}", text.split_at(start).1.trim())
    };
    TextRole::Caption.text(theme, prompt).wrap(true).build()
}

pub(super) fn insert(editor: &mut Editor, text: &str) -> Result<(), Problem> {
    if text.trim().is_empty() {
        return Err(Problem::new(
            "No speech detected. Check the microphone in Speech settings.",
        ));
    }
    let selected = editor.selection();
    let (left, _) = editor.text().split_at(selected.start);
    let (_, right) = editor.text().split_at(selected.end);
    let space = left
        .chars()
        .next_back()
        .is_some_and(|ch| !ch.is_whitespace() && !matches!(ch, '(' | '[' | '{' | '“' | '‘'));
    let tail = right.chars().next().is_some_and(char::is_alphanumeric);
    let words = format!(
        "{}{}{}",
        if space { " " } else { "" },
        text.trim(),
        if tail { " " } else { "" }
    );
    match editor.replace(selected, &words) {
        EditOutcome::Changed => Ok(()),
        EditOutcome::LimitReached => Err(Problem::new(
            "There isn’t enough room in this message for the transcript.",
        )),
        EditOutcome::Unchanged => Err(Problem::new("The message can’t be edited right now.")),
    }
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
                Some(transcript(theme, reading)),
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
        {
            let changed = std::mem::discriminant(&*voice) != std::mem::discriminant(&current);
            *voice = current;
            return changed;
        }
        let Dictation::Recording { test, reading } = &mut *voice else {
            return false;
        };
        let Some(latest) = test.changed() else {
            return false;
        };
        match (&latest.phase, &latest.model) {
            (Phase::Failed(error), _) => {
                composer.notice = Some(Problem::caused_by(error.to_string(), &**error));
            }
            (_, ModelState::Failed(error)) => {
                composer.notice = Some(Problem::caused_by(error.to_string(), &**error));
            }
            (Phase::Stopped, _) => {
                let inserted = insert(&mut composer.editor.borrow_mut(), &latest.committed);
                match inserted {
                    Ok(()) => {
                        composer.edited();
                        composer.sync_mentions();
                        effects
                            .extend([ComposerEffect::EditorChanged, ComposerEffect::FocusEditor]);
                    }
                    Err(problem) => composer.notice = Some(problem),
                }
            }
            (
                Phase::Starting | Phase::Listening | Phase::Finishing,
                ModelState::Missing | ModelState::Loading | ModelState::Ready,
            ) => {
                **reading = latest;
                return true;
            }
        }
        *voice = Dictation::Ready;
        true
    }
}
