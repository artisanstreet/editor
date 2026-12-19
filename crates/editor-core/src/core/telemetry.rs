#[cfg(not(target_arch = "wasm32"))]
mod crashes;
mod sender;

use crate::core::{
    EditorFiles, Settings,
    config_file::{self, ReadConfigError},
    runtime::{AbortOnDropHandle, runtime},
};
use artisan_account::network::{
    CoreSessionClient,
    telemetry::{InstallId, Purpose, Recorded, TelemetryEvent},
};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, time::Duration};
use tokio::sync::mpsc::UnboundedSender;

pub const USAGE_KEY: &str = "share_usage";
pub const CRASHES_KEY: &str = "share_crashes";
const MOST_QUEUED: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reporting {
    Off,
    Every(Duration),
}

impl Reporting {
    pub(crate) fn installed() -> Self {
        if cfg!(debug_assertions) {
            Self::Off
        } else {
            Self::Every(Duration::from_secs(20))
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Consent {
    usage: bool,
    crashes: bool,
}

impl Consent {
    fn of(settings: &Settings) -> Self {
        let on = |key| artisan_api::switch_decl(key).switch(settings.get(key)).on();
        Self {
            usage: on(USAGE_KEY),
            crashes: on(CRASHES_KEY),
        }
    }

    const fn given(self) -> bool {
        self.usage || self.crashes
    }

    const fn covers(self, event: &TelemetryEvent) -> bool {
        match event.purpose() {
            Purpose::Usage => self.usage,
            Purpose::Crashes => self.crashes,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    install: Option<Install>,
}

#[derive(Serialize, Deserialize)]
struct Install {
    id: InstallId,
    version: String,
    queue: VecDeque<Recorded>,
}

impl Install {
    fn new(id: InstallId) -> Self {
        Self {
            id,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            queue: VecDeque::new(),
        }
    }

    fn push(&mut self, event: Recorded) {
        if self.queue.len() == MOST_QUEUED {
            self.queue.pop_front();
        }
        self.queue.push_back(event);
    }
}

enum Command {
    Follow { id: InstallId, consent: Consent },
    Forget,
    Record(Recorded),
}

enum State {
    Off,
    Refused,
    Sharing { id: InstallId, consent: Consent },
}

pub struct Telemetry {
    state: State,
    commands: Option<UnboundedSender<Command>>,
    _sender: Option<AbortOnDropHandle<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    _run: Option<diagnostics::RunMarker>,
}

impl std::fmt::Debug for Telemetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Telemetry").finish_non_exhaustive()
    }
}

impl Telemetry {
    pub(super) fn open(
        files: &EditorFiles,
        settings: &Settings,
        http: CoreSessionClient,
        reporting: Reporting,
    ) -> Self {
        let Reporting::Every(pace) = reporting else {
            return Self {
                state: State::Off,
                commands: None,
                _sender: None,
                #[cfg(not(target_arch = "wasm32"))]
                _run: None,
            };
        };
        let path = files.dir.join("telemetry.json");
        let stored: Result<Stored, ReadConfigError> = config_file::read(&path);
        let install = match stored {
            Ok(stored) => stored.install,
            Err(error) => {
                tracing::warn!(error = %::diagnostics::chain(&error), "replacing the unreadable telemetry queue");
                None
            }
        };
        let previous = install.as_ref().map(|install| install.version.clone());
        let (commands, received) = tokio::sync::mpsc::unbounded_channel();
        let sender = runtime().spawn(sender::run(path, http, pace, received));
        #[cfg(not(target_arch = "wasm32"))]
        let crashes::Collected { run, events } = crashes::collect(files).unwrap_or_else(|error| {
            tracing::warn!(
                error = %::diagnostics::chain(&error),
                "couldn't check whether the last run ended early"
            );
            crashes::Collected::default()
        });
        let mut telemetry = Self {
            state: State::Refused,
            commands: Some(commands),
            _sender: Some(AbortOnDropHandle::new(sender)),
            #[cfg(not(target_arch = "wasm32"))]
            _run: run,
        };
        telemetry.agree(
            Consent::of(settings),
            install.map_or_else(InstallId::random, |install| install.id),
        );
        #[cfg(not(target_arch = "wasm32"))]
        for event in events {
            telemetry.record(event);
        }
        telemetry.record(TelemetryEvent::Opened);
        if let Some(from) = previous.filter(|version| version != env!("CARGO_PKG_VERSION")) {
            telemetry.record(TelemetryEvent::Updated { from });
        }
        telemetry
    }

    #[must_use]
    pub const fn install_id(&self) -> Option<&InstallId> {
        match &self.state {
            State::Sharing { id, .. } => Some(id),
            State::Off | State::Refused => None,
        }
    }

    pub(super) fn follow(&mut self, settings: &Settings) {
        let consent = Consent::of(settings);
        match &self.state {
            State::Off => {}
            State::Refused if !consent.given() => {}
            State::Refused => self.agree(consent, InstallId::random()),
            State::Sharing { consent: known, .. } if *known == consent => {}
            State::Sharing { id, .. } => self.agree(consent, id.clone()),
        }
    }

    fn agree(&mut self, consent: Consent, id: InstallId) {
        if consent.given() {
            self.command(Command::Follow {
                id: id.clone(),
                consent,
            });
            self.state = State::Sharing { id, consent };
        } else {
            self.command(Command::Forget);
            self.state = State::Refused;
        }
    }

    pub fn record(&self, event: TelemetryEvent) {
        if let State::Sharing { consent, .. } = &self.state
            && consent.covers(&event)
        {
            self.command(Command::Record(Recorded::new(event, artisan_api::now())));
        }
    }

    fn command(&self, command: Command) {
        if let Some(commands) = &self.commands
            && commands.send(command).is_err()
        {
            tracing::warn!("telemetry stopped before the Editor closed");
        }
    }
}
