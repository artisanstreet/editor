use crate::Hub;
use artisan_api::daemon::board::{Activity, Board};
use artisan_api::daemon::{
    Availability, Catalog, ENABLED, InvalidProfile, PROFILE, Profile, Role, Selection,
};
use artisan_api::{
    EngineConfig, EngineStatus, Item, ItemKind, ProjectId, RunId, Seq, Thread, ThreadId, Timestamp,
};

#[derive(Debug, thiserror::Error)]
pub enum RouteError {
    #[error(transparent)]
    Settings(#[from] forge_store::ReadSettingError),
    #[error(transparent)]
    Profile(#[from] InvalidProfile),
    #[error(transparent)]
    Preferences(#[from] forge_store::daemon::PreferencesError),
    #[error("read the default model")]
    Default(#[source] serde_json::Error),
    #[error(transparent)]
    Read(#[from] forge_store::daemon::ReadBoardError),
    #[error(transparent)]
    Write(#[from] forge_store::daemon::UpdateBoardError),
    #[error("{} could not start in project {project}",role.label())]
    Blocked {
        project: ProjectId,
        role: Role,
        #[source]
        source: Availability,
    },
}

pub(crate) struct Route {
    pub run: RunId,
    pub selection: Selection,
    pub profile: Profile,
    pub role: Role,
    pub reset: Seq,
    pub revision: Seq,
}

struct Request {
    project: ProjectId,
    role: Role,
    now: Timestamp,
    images: bool,
    automatic: bool,
    engines: Vec<EngineStatus>,
    default: Option<EngineConfig>,
    profile: Profile,
    revision: Seq,
}

impl Request {
    fn select(&self, board: &Board) -> Result<Selection, Availability> {
        let profile = &self.profile;
        let background = self.role.background();
        if (self.automatic || self.role.maintenance())
            && (profile.paused || profile.quiet(&self.project, self.now))
        {
            return Err(Availability::Paused);
        }
        let catalog = Catalog::for_request(
            self.engines.iter().collect(),
            board,
            profile,
            self.now,
            background,
            self.images,
        );
        catalog.choose(
            &profile.assignment(&self.project, self.role),
            self.default.as_ref(),
        )
    }

    fn admit(
        self,
        board: &mut Board,
        owner: Option<(ThreadId, RunId)>,
    ) -> Result<Route, Availability> {
        let selection = self.select(board)?;
        let reset = board.reset_after(&self.project);
        let role = self.role;
        let (thread, run) = match owner {
            Some((thread, run)) => (Some(thread), run),
            None => (None, RunId::new()),
        };
        board.reserve(
            &self.profile,
            &self.project,
            role,
            self.now,
            &run,
            &selection,
        )?;
        if let Some(reason) = selection.fallback {
            let model = selection.config.model.as_deref().unwrap_or("default model");
            board.record(Activity {
                at: self.now,
                project: self.project,
                role,
                detail: artisan_api::daemon::board::Detail::Note(format!(
                    "Using {model}. {reason}"
                )),
                thread,
            });
        }
        Ok(Route {
            run,
            selection,
            profile: self.profile,
            role,
            reset,
            revision: self.revision,
        })
    }
}

impl Hub {
    pub(super) async fn cool_down(
        &self,
        engine: artisan_api::EngineId,
        model: String,
        seat: artisan_api::Seat,
        failure: forge_engines::Retry,
    ) -> Result<artisan_api::Continuation, RouteError> {
        use artisan_api::Continuation;
        use forge_engines::Retry;
        let now = self.store().now();
        let continuation = match failure {
            Retry::Overloaded => {
                self.store()
                    .update_daemon(move |board| board.cool(engine, model, now, now + 300_000))
                    .await?;
                Continuation::Overloaded
            }
            Retry::SignedOut => {
                self.store()
                    .update_daemon(move |board| board.cool(engine, model, now, now + 60_000))
                    .await?;
                Continuation::Overloaded
            }
            Retry::UsageLimit { resets_at } => {
                let until = resets_at.filter(|at| *at > now).unwrap_or(now + 900_000);
                if engine != artisan_api::EngineId::OpenCode {
                    self.engines().rest(engine, seat.clone(), until);
                }
                self.store()
                    .update_daemon(move |board| board.rest(engine, &model, seat, now, until))
                    .await?;
                Continuation::UsageLimit
            }
        };
        Ok(continuation)
    }

    pub async fn daemon_profile(&self) -> Result<Profile, RouteError> {
        Ok(Profile::read(
            self.store().setting(PROFILE).await?.as_ref(),
        )?)
    }

    pub(crate) async fn accepts_daemon_reply(
        &self,
        project: &ProjectId,
        expected: &Profile,
    ) -> Result<bool, RouteError> {
        let current = match self.store().setting_pair([ENABLED, PROFILE]).await {
            Ok((enabled, profile)) => {
                let switch = artisan_api::switch_decl(ENABLED).switch(enabled.as_ref());
                crate::side::switch_enabled(ENABLED, switch)
                    && &Profile::read(profile.as_ref())? == expected
            }
            Err(error) => {
                tracing::debug!(
                    error = diagnostics::chain(&error),
                    "retrying the Daemon settings separately"
                );
                self.enabled(ENABLED).await && &self.daemon_profile().await? == expected
            }
        };
        Ok(current && !expected.quiet(project, self.store().now()))
    }

    pub(super) async fn default_config(&self) -> Result<Option<EngineConfig>, RouteError> {
        self.store()
            .setting("default_engine_config")
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(RouteError::Default)
    }

    async fn daemon_request(
        &self,
        project: &ProjectId,
        role: Role,
        images: bool,
        automatic: bool,
    ) -> Result<Request, RouteError> {
        let preferences = self.store().daemon_preferences().await?;
        preferences.profile.validate()?;
        let engines = preferences
            .engines
            .into_iter()
            .map(|engine| (self.inner.catalog)(self.engines(), engine))
            .collect();
        Ok(Request {
            project: project.clone(),
            role,
            now: self.store().now(),
            images,
            automatic,
            engines,
            default: preferences.default_model,
            profile: preferences.profile,
            revision: preferences.revision,
        })
    }

    pub(crate) async fn preview_route(
        &self,
        project: &ProjectId,
        role: Role,
        automatic: bool,
    ) -> Result<Selection, RouteError> {
        let request = self.daemon_request(project, role, false, automatic).await?;
        let board = self.store().daemon_board().await?;
        request
            .select(&board)
            .map_err(|source| RouteError::Blocked {
                project: project.clone(),
                role,
                source,
            })
    }

    pub(crate) async fn role_route(
        &self,
        project: &ProjectId,
        role: Role,
        owner: Option<(ThreadId, RunId)>,
        images: bool,
        automatic: bool,
    ) -> Result<Route, RouteError> {
        let request = self
            .daemon_request(project, role, images, automatic)
            .await?;
        self.store()
            .update_daemon(move |board| request.admit(board, owner))
            .await?
            .map_err(|source| RouteError::Blocked {
                project: project.clone(),
                role,
                source,
            })
    }

    pub(crate) async fn conversation_route(
        &self,
        thread: &Thread,
        run: &RunId,
        pending: &[Item],
    ) -> Result<Option<Route>, RouteError> {
        let Some(role) = thread.daemon_role() else {
            return Ok(None);
        };
        let images = pending.iter().any(
            |item| matches!(&item.kind, ItemKind::UserMessage { images,.. } if !images.is_empty()),
        );
        let automatic = thread.is_automatic_repair();
        if automatic
            && (!self.enabled(ENABLED).await
                || self.daemon_profile().await?.initiative(&thread.project_id)
                    != artisan_api::daemon::Initiative::Cracked)
        {
            return Err(RouteError::Blocked {
                project: thread.project_id.clone(),
                role,
                source: Availability::Paused,
            });
        }
        self.role_route(
            &thread.project_id,
            role,
            Some((thread.id.clone(), run.clone())),
            images,
            automatic,
        )
        .await
        .map(Some)
    }
}

#[derive(Default)]
pub(crate) enum Recovery {
    #[default]
    Ordinary,
    Eligible {
        project: ProjectId,
        role: Role,
        images: bool,
    },
    Committed,
}

impl Recovery {
    pub(crate) fn begin(route: &Route, thread: &Thread, pending: &[Item]) -> Self {
        if pending.is_empty() {
            return Self::Committed;
        }
        let images = pending.iter().any(
            |item| matches!(&item.kind,ItemKind::UserMessage{images,..} if !images.is_empty()),
        );
        Self::Eligible {
            project: thread.project_id.clone(),
            role: route.role,
            images,
        }
    }

    pub(crate) fn observe(&mut self, kind: &ItemKind) {
        if matches!(self, Self::Eligible { .. })
            && matches!(
                kind,
                ItemKind::Tool { .. }
                    | ItemKind::Agent { .. }
                    | ItemKind::Question { .. }
                    | ItemKind::AssistantMessage {
                        phase: artisan_api::Phase::Final,
                        ..
                    }
                    | ItemKind::Image { .. }
            )
        {
            *self = Self::Committed;
        }
    }

    pub(crate) async fn retry(
        &self,
        hub: &Hub,
        run: &artisan_api::Run,
        failure: forge_engines::Retry,
    ) -> Result<Option<forge_store::Park>, RouteError> {
        let Self::Eligible {
            project,
            role,
            images,
        } = self
        else {
            return Ok(None);
        };
        let now = hub.store().now();
        let engine = run.engine;
        let seat = run.seat.clone();
        let model = run
            .config
            .as_ref()
            .and_then(|config| config.model.clone())
            .or_else(|| run.model.clone());
        let Some(model) = model else { return Ok(None) };
        let continuation = hub.cool_down(engine, model, seat, failure).await?;
        let request = hub.daemon_request(project, *role, *images, false).await?;
        let board = hub.store().daemon_board().await?;
        match request.select(&board) {
            Ok(_) => Ok(Some(forge_store::Park {
                continuation,
                due_at: now,
            })),
            Err(reason) => {
                let entry = Activity {
                    at: now,
                    project: project.clone(),
                    role: *role,
                    detail: artisan_api::daemon::board::Detail::Note(format!(
                        "No fallback available. {reason}"
                    )),
                    thread: Some(run.thread_id.clone()),
                };
                hub.store()
                    .update_daemon(move |board| board.record(entry))
                    .await?;
                Ok(None)
            }
        }
    }
}
