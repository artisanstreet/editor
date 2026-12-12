use super::{AbortOnDropHandle, Account, Message, NetworkError, is_session_invalid, runtime};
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

impl Account {
    #[must_use]
    pub const fn management(&self) -> &Management {
        &self.management
    }

    pub fn close_management(&mut self) {
        self.management.close();
    }

    pub fn manage(&mut self, change: Change) {
        if self.management.busy() || self.profile().is_none() {
            return;
        }
        let session = self
            .session
            .clone()
            .expect("invariant: a signed-in account has a session");
        let http = self.http.clone();
        let sender = self.delivery.sender();
        let management = &mut self.management;
        management.generation += 1;
        management.problem = None;
        if matches!(change, Change::Reload) {
            management.enrollment = None;
        }
        let generation = management.generation;
        management.task = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let result = http.account_change(&session, change).await;
            sender.offer(Message::Managed(generation, result)).await;
        })));
        self.changed();
    }

    pub(super) fn managed(&mut self, result: Result<Outcome, NetworkError>) {
        let management = &mut self.management;
        management.task = None;
        match result {
            Ok(Outcome::Loaded(settings)) => management.settings = Some(settings),
            Ok(Outcome::Enrolling(enrollment)) => management.enrollment = Some(enrollment),
            Ok(Outcome::Disabled) => self.clear_session(),
            Ok(Outcome::Saved) => {
                management.revision += 1;
                management.settings = None;
                self.refresh();
                self.manage(Change::Reload);
            }
            Err(error) if is_session_invalid(&error) => self.clear_session(),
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
