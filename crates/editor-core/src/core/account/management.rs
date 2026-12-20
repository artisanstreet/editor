use super::{
    AbortOnDropHandle, Account, Message, NetworkError, SessionEnd, SessionToken,
    passkeys::{self, AddPasskeyError},
    runtime,
};
use crate::core::Problem;
use artisan_account::network::settings::{Change, Enrollment, Outcome, Settings};

#[derive(Default)]
pub struct Management {
    pub(super) generation: u64,
    revision: u64,
    task: Option<AbortOnDropHandle<()>>,
    settings: Option<Settings>,
    enrollment: Option<Enrollment>,
    problem: Option<Problem>,
}

impl Management {
    pub(super) fn close(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Self::default()
        };
    }

    #[must_use]
    pub const fn settings(&self) -> Option<&Settings> {
        self.settings.as_ref()
    }

    #[must_use]
    pub const fn enrollment(&self) -> Option<&Enrollment> {
        self.enrollment.as_ref()
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub const fn problem(&self) -> Option<&Problem> {
        self.problem.as_ref()
    }

    #[must_use]
    pub const fn busy(&self) -> bool {
        self.task.is_some()
    }
}

impl Management {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn run(&mut self, work: impl Future<Output = ()> + Send + 'static) {
        self.task = Some(AbortOnDropHandle::new(runtime().spawn(work)));
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn run(&mut self, work: impl Future<Output = ()> + 'static) {
        self.task = Some(AbortOnDropHandle::new(runtime().spawn(work)));
    }
}

impl Account {
    #[must_use]
    pub const fn management(&self) -> &Management {
        &self.management
    }

    pub fn close_management(&mut self) {
        self.management.close();
    }

    pub fn manage(&mut self, change: Change) {
        let Some((session, generation)) = self.begin_management() else {
            return;
        };
        let http = self.http.clone();
        let sender = self.delivery.sender();
        if matches!(change, Change::Reload) {
            self.management.enrollment = None;
        }
        self.management.run(async move {
            let result = http.account_change(&session, change).await;
            sender.offer(Message::Managed(generation, result)).await;
        });
        self.changed();
    }

    pub(super) fn begin_management(&mut self) -> Option<(SessionToken, u64)> {
        if self.management.busy() || self.profile().is_none() {
            return None;
        }
        let session = self
            .session
            .clone()
            .expect("invariant: a signed-in account has a session");
        self.management.generation += 1;
        self.management.problem = None;
        Some((session, self.management.generation))
    }

    fn management_saved(&mut self) {
        self.management.revision += 1;
        self.management.settings = None;
        self.refresh();
        self.manage(Change::Reload);
    }

    pub(super) fn passkey_added(&mut self, result: Result<(), AddPasskeyError>) {
        self.management.task = None;
        match result {
            Ok(()) => self.management_saved(),
            Err(AddPasskeyError::Challenge(source) | AddPasskeyError::Save(source))
                if let Some(ended) = SessionEnd::of(&source) =>
            {
                self.clear_session(Some(ended));
            }
            Err(error) => {
                if let Some(message) = passkeys::add_failure(&error) {
                    tracing::warn!(error = %diagnostics::chain(&error), "adding a passkey failed");
                    self.management.problem = Some(Problem::caused_by(message, &error));
                }
            }
        }
        self.changed();
    }

    pub(super) fn managed(&mut self, result: Result<Outcome, NetworkError>) {
        let management = &mut self.management;
        management.task = None;
        match result {
            Ok(Outcome::Loaded(settings)) => management.settings = Some(settings),
            Ok(Outcome::Enrolling(enrollment)) => management.enrollment = Some(enrollment),
            Ok(Outcome::Disabled) => self.clear_session(None),
            Ok(Outcome::Saved) => self.management_saved(),
            Err(error) if let Some(ended) = SessionEnd::of(&error) => {
                self.clear_session(Some(ended));
            }
            Err(error) => {
                let message = match error.core_code() {
                    Some("forbidden") => "Check your authenticator code and try again.",
                    Some("conflict") => {
                        "That change is unavailable. Check your username or keep another sign-in method."
                    }
                    Some("bad_request") => "Check the value you entered and try again.",
                    Some("rate_limited") => "Too many requests. Wait a moment and try again.",
                    Some(_) | None => {
                        "Couldn’t reach your account. Check your connection and try again."
                    }
                };
                tracing::warn!(error = %diagnostics::chain(&error), "account settings request failed");
                management.problem = Some(Problem::caused_by(message, &error));
            }
        }
        self.changed();
    }
}

impl std::fmt::Debug for Management {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Management")
            .field("generation", &self.generation)
            .field("busy", &self.busy())
            .finish_non_exhaustive()
    }
}
