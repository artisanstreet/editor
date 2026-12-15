use super::{
    controller::{Menu, SettingsController},
    downloads::{Downloads, Status},
};
use editor_core::{Core, Screen, SettingsPage, delivery::Delivery, runtime};
use editor_speech::{
    MODELS, Model, ModelId,
    download::{self, Source},
    input::{self, Device, Input},
    voice::{ModelState, Reading, Test},
};
use editor_ui::select::{SelectEntry, SelectState};
use std::{cell::RefCell, num::NonZeroUsize, rc::Rc};

#[derive(Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Closed,
    Settings,
    Onboarding,
}

#[derive(Debug, thiserror::Error)]
enum DiscoverError {
    #[error("Couldn’t check for microphones.")]
    Worker(#[source] runtime::JoinError),
    #[error(transparent)]
    List(#[from] input::ListError),
}

type Discovery = Result<Vec<Device>, DiscoverError>;

#[derive(Default)]
pub(super) enum Preview {
    #[default]
    Idle,
    Running {
        test: Test,
        reading: Box<Reading>,
    },
    Failed(String),
}

#[cfg(all(windows, feature = "test-support"))]
struct Recording {
    path: std::path::PathBuf,
    samples: Vec<f32>,
    offset: usize,
}

pub(super) struct Microphone {
    pub(super) select: Rc<RefCell<SelectState<Input>>>,
    scope: Scope,
    devices: Discovery,
    updates: Delivery<Discovery>,
    scan: Option<runtime::AbortOnDropHandle<()>>,
    pub(super) preview: Preview,
    #[cfg(all(windows, feature = "test-support"))]
    recording: Option<Recording>,
}

impl Microphone {
    pub(super) fn new(wake: aqua::mailbox::Sender<()>) -> Self {
        Self {
            select: Rc::new(RefCell::new(SelectState::new(web_time::Instant::now()))),
            scope: Scope::Closed,
            devices: Ok(Vec::new()),
            updates: Delivery::with_wake(NonZeroUsize::MIN, wake),
            scan: None,
            preview: Preview::Idle,
            #[cfg(all(windows, feature = "test-support"))]
            recording: None,
        }
    }

    fn discover(&mut self) {
        let sender = self.updates.sender();
        self.scan = Some(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
            async move {
                let devices = runtime::spawn_blocking(input::devices)
                    .await
                    .map_err(DiscoverError::Worker)
                    .and_then(|result| result.map_err(DiscoverError::List));
                sender.offer(devices).await;
            },
        )));
    }

    pub(super) fn entries(&self, selected: &Input) -> Vec<SelectEntry<Input>> {
        let mut entries = vec![SelectEntry::item(Input::System, "System default")];
        if let Ok(devices) = &self.devices {
            entries.extend(
                devices.iter().map(|device| {
                    SelectEntry::item(Input::Device(device.id.clone()), &device.name)
                }),
            );
        }
        if let Input::Device(id) = selected
            && !self
                .devices
                .as_ref()
                .is_ok_and(|devices| devices.iter().any(|device| &device.id == id))
        {
            entries.push(SelectEntry::item(selected.clone(), "Disconnected input"));
        }
        entries
    }

    pub(super) fn input_problem(&self) -> Option<String> {
        self.devices
            .as_ref()
            .err()
            .map(|error| format!("{error} Try the system default."))
    }

    fn start(&mut self, core: &Core) {
        let wake = self.updates.waker();
        #[cfg(all(windows, feature = "test-support"))]
        if let Some(recording) = &mut self.recording {
            recording.offset = 0;
            self.preview = Preview::Running {
                test: Test::replay(wake),
                reading: Box::default(),
            };
            return;
        }
        self.preview = match Test::start(input(core), wake) {
            Ok(test) => Preview::Running {
                test,
                reading: Box::default(),
            },
            Err(error) => {
                tracing::warn!(?error, "Microphone test failed to start");
                Preview::Failed(error.to_string())
            }
        };
    }

    fn active(&self) -> bool {
        matches!(&self.preview, Preview::Running { reading, .. } if reading.phase.active())
    }
}

pub(super) fn input(core: &Core) -> Input {
    Input::from_setting(
        core.settings()
            .get("microphone")
            .and_then(serde_json::Value::as_str),
    )
}

fn model(id: ModelId) -> Model {
    MODELS
        .into_iter()
        .find(|model| model.id == id)
        .expect("invariant: a model id belongs to the speech catalog")
}

fn preferred(core: &Core) -> Option<Model> {
    let slug = core.settings().get("speech_model")?.as_str()?;
    MODELS.into_iter().find(|model| model.slug == slug)
}

pub(super) fn selected(core: &Core, downloads: &Downloads) -> Option<Model> {
    preferred(core).or_else(|| {
        MODELS
            .into_iter()
            .find(|model| matches!(downloads.status(model.id), Status::Downloaded))
    })
}

#[derive(Clone, Copy, Debug)]
pub enum VoiceSetup {
    Ready(ModelId),
    Download(Model),
}

impl SettingsController {
    pub fn voice_setup(&self, core: &Core) -> Option<VoiceSetup> {
        let language = self.speech.language(core);
        let compatible =
            |model: &Model| language.is_none_or(|tongue| model.coverage.supports(tongue));
        let ready = |model: &Model| {
            compatible(model)
                && matches!(
                    self.downloads.status(model.id),
                    Status::Downloaded | Status::Downloading(_)
                )
        };
        if let Some(installed) = preferred(core)
            .filter(ready)
            .or_else(|| MODELS.into_iter().find(ready))
        {
            return Some(VoiceSetup::Ready(installed.id));
        }
        MODELS
            .into_iter()
            .find(|model| compatible(model) && self.downloads.eligible(model))
            .map(VoiceSetup::Download)
    }

    pub fn confirm_voice(&mut self, core: &mut Core, setup: VoiceSetup) {
        if let Some(language) = self.speech.language(core) {
            self.set_editor_setting(core, "speech_language", language.code().into());
        }
        match setup {
            VoiceSetup::Download(model) => self.use_model(core, model.id),
            VoiceSetup::Ready(id) => {
                self.set_editor_setting(core, "speech_model", model(id).slug.into());
            }
        }
    }

    pub fn enter_speech(&mut self) {
        self.microphone.scope = Scope::Onboarding;
        self.microphone.discover();
    }

    pub fn leave_speech(&mut self) {
        self.microphone.scope = Scope::Closed;
        self.microphone.scan = None;
        self.microphone.preview = Preview::Idle;
        self.microphone.select.borrow_mut().set_open(false);
        self.speech_select.borrow_mut().set_open(false);
        self.reported_menus.report(Menu::Speech, false);
        self.reported_menus.report(Menu::Microphone, false);
        self.downloads.invalidate();
    }

    pub(super) fn sync_speech(&mut self, core: &Core) {
        let open = matches!(core.screen(), Screen::Settings(SettingsPage::Speech));
        if self.microphone.scope == Scope::Closed && open {
            self.microphone.scope = Scope::Settings;
            self.microphone.discover();
        } else if self.microphone.scope == Scope::Settings && !open {
            self.leave_speech();
        }
    }

    pub fn accept_downloads(&mut self, from: &mut Self) {
        let empty = Downloads::new(from.wake_mailbox().sender());
        self.downloads = std::mem::replace(&mut from.downloads, empty);
    }

    pub fn restore_speech(&mut self, core: &Core) {
        if core.account().profile().is_some()
            && core
                .settings()
                .get("voice_enabled")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            && let Some(model) = preferred(core)
            && matches!(self.downloads.status(model.id), Status::Available)
        {
            self.downloads.start(model.id, Source::Artisan);
        }
    }

    pub fn microphone_open(&self) -> bool {
        self.microphone.select.borrow().is_open()
    }

    pub(super) fn microphone_menu(&mut self, open: bool) {
        if open {
            self.microphone.discover();
        }
        self.reported_menus.report(Menu::Microphone, open);
    }

    pub(super) fn choose_input(&mut self, core: &mut Core, input: &Input) {
        self.microphone.preview = Preview::Idle;
        self.set_editor_setting(core, "microphone", input.setting().into());
    }

    pub(super) fn use_model(&mut self, core: &mut Core, id: ModelId) {
        let source = if core.account().is_local() {
            Source::Publisher
        } else {
            Source::Artisan
        };
        self.downloads.start(id, source);
        self.set_editor_setting(core, "speech_model", model(id).slug.into());
        self.refresh_preview(core);
    }

    pub(super) fn refresh_preview(&mut self, core: &Core) {
        if self.microphone.active() {
            self.microphone.start(core);
            self.attach_model(core);
        }
    }

    pub(super) fn toggle_preview(&mut self, core: &Core) {
        self.drain_voice(core);
        if let Preview::Running { test, reading } = &mut self.microphone.preview
            && reading.phase.active()
        {
            test.stop();
        } else {
            self.microphone.start(core);
            self.attach_model(core);
        }
    }

    fn attach_model(&mut self, core: &Core) {
        if !matches!(&self.microphone.preview, Preview::Running { reading, .. } if reading.phase.active() && matches!(reading.model, ModelState::Missing))
        {
            return;
        }
        let Some(model) = selected(core, &self.downloads)
            .filter(|model| matches!(self.downloads.status(model.id), Status::Downloaded))
        else {
            return;
        };
        #[cfg(all(windows, feature = "test-support"))]
        let path = self.microphone.recording.as_ref().map_or_else(
            || download::model_path(model),
            |recording| Ok(recording.path.clone()),
        );
        #[cfg(not(all(windows, feature = "test-support")))]
        let path = download::model_path(model);
        let path = match path {
            Ok(path) => path,
            Err(error) => {
                tracing::warn!(?error, model = ?model.id, "Speech model location unavailable");
                self.microphone.preview = Preview::Failed(error.to_string());
                return;
            }
        };
        if let Preview::Running { test, .. } = &self.microphone.preview
            && let Err(error) = test.recognize(path, self.speech.language(core))
        {
            tracing::warn!(?error, model = ?model.id, "Speech recognition failed to start");
            self.microphone.preview = Preview::Failed(error.to_string());
        }
    }

    pub(super) fn drain_voice(&mut self, core: &Core) -> bool {
        let mut changed = false;
        for devices in self.microphone.updates.drain() {
            if let Err(error) = &devices {
                tracing::warn!(?error, "Unable to discover microphones");
            }
            self.microphone.devices = devices;
            changed = true;
        }
        if let Preview::Running { test, reading } = &mut self.microphone.preview
            && let Some(latest) = test.changed()
        {
            **reading = latest;
            changed = true;
        }
        self.attach_model(core);
        changed
    }

    #[cfg(all(windows, feature = "test-support"))]
    pub fn stage_recording(&mut self, path: std::path::PathBuf, samples: Vec<f32>) {
        let model = MODELS
            .into_iter()
            .find(|model| path.file_name().is_some_and(|name| name == model.file))
            .expect("invariant: recording uses a model from the speech catalog");
        self.downloads.stage_model(model.id);
        self.microphone.recording = Some(Recording {
            path,
            samples,
            offset: 0,
        });
    }

    #[cfg(all(windows, feature = "test-support"))]
    pub fn advance_recording(&mut self, samples: usize) {
        if let Some(recording) = &mut self.microphone.recording
            && let Preview::Running { test, reading } = &self.microphone.preview
            && reading.phase.active()
        {
            let end = recording.samples.len().min(recording.offset + samples);
            test.feed_recording(&recording.samples[recording.offset..end]);
            recording.offset = end;
        }
    }
}
