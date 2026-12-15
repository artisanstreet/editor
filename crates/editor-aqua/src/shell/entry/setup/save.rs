use super::{Core, Destination, EngineId, Entry, Feature, Page, Problem, SettingOwner, Setup};
use crate::core::{
    ForgeClient, SettingsSave,
    delivery::Delivery,
    runtime::{self, AbortOnDropHandle},
};
use artisan_account::network::fleet::{DEFAULT_ENGINE, EXTRA, PROMPT, Preferences};
use artisan_api::{Permissions, SavePrompt};
use std::num::NonZeroUsize;

pub(super) enum Progress {
    Idle,
    Applying {
        destination: Destination,
        done: Delivery<Result<Preferences, Problem>>,
        _work: AbortOnDropHandle<()>,
    },
    Syncing(Destination),
    Failed(Destination, Problem),
    CompletionFailed(Destination, Problem),
}

struct Changes {
    switches: Vec<(&'static str, bool)>,
    default: Option<(EngineId, Permissions)>,
    prompt: Option<SavePrompt>,
}

impl Changes {
    async fn apply(
        self,
        client: ForgeClient,
        mut preferences: Preferences,
    ) -> Result<Preferences, Problem> {
        for (key, value) in self.switches {
            client
                .set_setting(key, &value.into())
                .await
                .map_err(|error| {
                    Problem::calling_forge(
                        &format!("Couldn't save {}.", artisan_api::switch_decl(key).label),
                        &error,
                    )
                })?;
        }
        if let Some((engine, permissions)) = self.default {
            let config = client
                .set_default_access(engine, permissions)
                .await
                .map_err(|error| {
                    Problem::calling_forge("Couldn't save your default engine.", &error)
                })?;
            if !preferences.is_empty() {
                preferences.remember_model(&config);
                preferences.record(
                    DEFAULT_ENGINE,
                    &serde_json::to_value(config)
                        .expect("invariant: engine configuration serializes"),
                );
            }
        }
        if let Some(save) = self.prompt {
            client.save_global_prompt(&save).await.map_err(|error| {
                Problem::calling_forge("Couldn't save your instructions.", &error)
            })?;
        }
        Ok(preferences)
    }
}

impl Setup {
    fn changes(&self, core: &Core, host: &crate::core::HostData) -> Changes {
        let mut switches: Vec<_> = self
            .features
            .iter()
            .filter(|(feature, enabled)| {
                artisan_api::switch_decl(feature.key()).owner == SettingOwner::Forge
                    && feature.read(core) != **enabled
            })
            .map(|(feature, enabled)| (feature.key(), *enabled))
            .collect();
        for engine in EngineId::ALL {
            if self.selected.contains(&engine)
                && host
                    .setting(engine.enabled_setting())
                    .and_then(serde_json::Value::as_bool)
                    == Some(false)
            {
                switches.push((engine.enabled_setting(), true));
            }
        }
        let default = self.preferred.and_then(|engine| {
            let prior = host.settings.default_engine_config();
            if prior.is_some_and(|config| {
                config.engine == engine && config.permissions == self.permissions
            }) {
                None
            } else {
                Some((engine, self.permissions))
            }
        });
        let text = self.instructions.borrow().text().to_owned();
        let prompt = host
            .global_prompt
            .as_ref()
            .filter(|prompt| prompt.text != text)
            .map(|prompt| SavePrompt {
                base_version: prompt.version,
                text,
            });
        Changes {
            switches,
            default,
            prompt,
        }
    }

    fn preferences(
        &self,
        core: &Core,
        host: &crate::core::HostData,
        changes: &Changes,
    ) -> Preferences {
        let mut values = Preferences::default();
        for decl in artisan_api::SETTINGS {
            let value = match decl.owner {
                SettingOwner::Editor => core.settings().get(decl.key),
                SettingOwner::Forge => host.setting(decl.key),
            };
            if decl.key != "dark_mode"
                && !EngineId::ALL.into_iter().any(|engine| {
                    engine.enabled_setting() == decl.key
                        && !self.selected.contains(&engine)
                        && value.is_none()
                })
            {
                values.record(
                    decl.key,
                    &value.cloned().unwrap_or_else(|| decl.default_value()),
                );
            }
        }
        values.record(
            "theme",
            &core.settings().preferences().theme.as_str().into(),
        );
        if let Some(catalog) = host.skill_catalog() {
            values.remember_skills(catalog);
        }
        if let Ok(servers) = host.mcp_servers() {
            values.remember_servers(servers);
        }
        for key in EXTRA {
            if let Some(value) = host.setting(key) {
                values.record(key, value);
            }
        }
        for &(key, value) in &changes.switches {
            values.record(key, &value.into());
        }
        if let Some(prompt) = &host.global_prompt {
            let text = changes
                .prompt
                .as_ref()
                .map_or(&prompt.text, |save| &save.text);
            values.record(PROMPT, &text.clone().into());
        }
        values.complete_setup();
        values
    }
}

impl Entry {
    fn start_save(&self, core: &mut Core, destination: Destination) -> Result<Progress, Problem> {
        for feature in [Feature::Voice, Feature::Notifications, Feature::Telemetry] {
            if let Some(&enabled) = self.setup.features.get(&feature)
                && !(feature == Feature::Telemetry && core.account().is_local())
            {
                core.set_setting(feature.key(), enabled.into())
                    .map_err(|error| Problem::caused_by("Couldn't save your settings.", &error))?;
            }
        }
        let host = core
            .active_host()
            .filter(|host| host.is_live())
            .ok_or_else(|| Problem::new("Reconnect this computer to finish setup."))?;
        let changes = self.setup.changes(core, host);
        let preferences = if core.account().is_local() {
            Preferences::default()
        } else {
            self.setup.preferences(core, host, &changes)
        };
        let done = Delivery::with_wake(NonZeroUsize::MIN, self.controller.wake_mailbox().sender());
        let sender = done.sender();
        let client = host.client.clone();
        let work = runtime::runtime().spawn(async move {
            sender.offer(changes.apply(client, preferences).await).await;
        });
        Ok(Progress::Applying {
            destination,
            done,
            _work: AbortOnDropHandle::new(work),
        })
    }

    pub(super) fn save_setup(&mut self, core: &mut Core, destination: Destination) {
        self.setup.save = self
            .start_save(core, destination.clone())
            .unwrap_or_else(|error| Progress::Failed(destination, error));
        self.show_setup(core, Page::Saving);
    }

    pub(super) fn retry_save(&mut self, core: &mut Core) {
        match &self.setup.save {
            Progress::Failed(destination, _) => self.save_setup(core, destination.clone()),
            Progress::Syncing(_) => core.account_mut().refresh_fleet(),
            Progress::CompletionFailed(destination, _) => {
                self.finish_setup(core, destination.clone());
            }
            Progress::Idle | Progress::Applying { .. } => {}
        }
    }

    pub(super) fn poll_save(&mut self, core: &mut Core) -> bool {
        let destination = match &mut self.setup.save {
            Progress::Idle | Progress::Failed(..) | Progress::CompletionFailed(..) => return false,
            Progress::Applying {
                done, destination, ..
            } => {
                if matches!(core.settings_save(), SettingsSave::Saving) {
                    return false;
                }
                let Some(result) = done.drain_one() else {
                    return false;
                };
                let destination = destination.clone();
                let preferences = match result {
                    Ok(saved) => saved,
                    Err(error) => {
                        self.setup.save = Progress::Failed(destination, error);
                        return true;
                    }
                };
                if let SettingsSave::Failed(error) = core.settings_save() {
                    let problem = Problem::caused_by("Couldn't save your settings.", &**error);
                    self.setup.save = Progress::Failed(destination, problem);
                    return true;
                }
                if !core.account().is_local() {
                    let initialize = core
                        .account()
                        .fleet()
                        .is_some_and(|fleet| fleet.revision == 0);
                    core.account_mut().publish_fleet(preferences, initialize);
                    self.setup.save = Progress::Syncing(destination);
                    return true;
                }
                destination
            }
            Progress::Syncing(destination) => {
                if core.account().publishing_fleet() {
                    return false;
                }
                destination.clone()
            }
        };
        self.finish_setup(core, destination);
        true
    }

    pub(super) fn finish_setup(&mut self, core: &mut Core, destination: Destination) {
        if self.setup.preview_returning.is_none() {
            core.account_mut().finish_setup();
            if !core.account().setup_complete() {
                let problem = core
                    .account()
                    .last_error()
                    .or_else(|| core.account().fleet_error())
                    .cloned()
                    .unwrap_or_else(|| Problem::new("Reconnect your computer to finish setup."));
                self.setup.save = Progress::CompletionFailed(destination, problem);
                self.show_setup(core, Page::Saving);
                return;
            }
        }
        self.setup.save = Progress::Idle;
        self.show_setup(core, Page::Workspace);
        self.setup.reveal.set(true);
        if let Some((_, workspace)) = &mut self.workspace {
            #[cfg(not(target_arch = "wasm32"))]
            workspace.settings.accept_downloads(&mut self.controller);
            match destination {
                Destination::Workspace => {}
                Destination::Folder => workspace.sidebar.add_project(core),
                Destination::Project(project) => workspace.sidebar.new_thread(core, Some(project)),
            }
        }
    }
}
