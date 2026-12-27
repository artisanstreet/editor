use crate::error::AtStep as _;
use crate::error::{StorageError, operation_error};
use crate::writer::{ModelSettings, WriteFailure};
use crate::{Store, read};
use artisan_api::{EngineId, Seq};
use rusqlite::params;
use serde::Deserialize as _;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub enum SyncProjects {
    All,
    WithMemories,
}

#[derive(Debug)]
pub struct SyncSettings {
    pub values: BTreeMap<String, serde_json::Value>,
    pub memories: SyncMemories,
}

#[derive(Debug)]
pub enum SyncMemories {
    Ready(Vec<crate::memories::SyncMemory>),
    Discover(Vec<artisan_api::Project>),
}

#[derive(Debug, thiserror::Error)]
pub enum ReadSettingsError {
    #[error("read selected settings")]
    Read(#[from] StorageError),
    #[error("decode setting {key}")]
    Decode {
        key: String,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SettingFailure {
    #[error("the model customizations are invalid")]
    Customizations(#[source] artisan_api::ModelCustomizationsError),
    #[error("the revision is exhausted")]
    RevisionExhausted,
    #[error("the global prompt's version {version} doesn't fit the store")]
    PromptVersion {
        version: u64,
        #[source]
        source: std::num::TryFromIntError,
    },
    #[error("MCP entry {server} changed; reload before saving")]
    McpChanged { server: String },
    #[error("MCP server needs a name")]
    McpUnnamed,
    #[error("MCP server {server} needs a command or URL")]
    McpTargetMissing { server: String },
    #[error("MCP name {server} already exists")]
    McpNameTaken { server: String },
    #[error(transparent)]
    Write(#[from] WriteFailure),
}

impl From<StorageError> for SettingFailure {
    fn from(error: StorageError) -> Self {
        Self::Write(error.into())
    }
}

operation_error!(ReadSettingError(StorageError), "read setting {key}", key: String);
operation_error!(SetSettingError(SettingFailure), "save setting {key}", key: String);
operation_error!(SetSettingsError(SettingFailure), "save {count} settings", count: usize);
operation_error!(BumpRevisionError(SettingFailure), "bump revision {key}", key: String);
operation_error!(MutateMcpError(SettingFailure), "change the MCP servers");
operation_error!(SetDefaultAccessError(SettingFailure), "set the default access for {engine}", engine: EngineId);
operation_error!(SetDefaultModelError(SettingFailure), "make {model} the default {engine} model", engine: EngineId, model: String);
operation_error!(SetModelConfigError(SettingFailure), "remember the config of {engine} model {model}", engine: EngineId, model: String);
operation_error!(SetModelGroupError(WriteFailure), "remember {engine} model group {group}", engine: EngineId, group: String);
operation_error!(SetSkillsEnabledError(WriteFailure), "turn {count} skills on or off", count: usize);
operation_error!(SetSkillEnabledError(WriteFailure), "turn skill {skill} on or off", skill: String);
operation_error!(SavePromptError(SettingFailure), "save the global prompt over version {base}", base: u64);
operation_error!(
    ApplyConfigBundleError(SettingFailure),
    "apply a config bundle"
);

pub const CONFIG_SYNC_KEY: &str = "config_sync";

#[derive(Debug)]
pub struct PromptSnapshot {
    pub text: Option<String>,
    pub version: u64,
}

#[derive(Debug)]
pub struct PromptEdit {
    pub base: u64,
    pub text: String,
}

#[derive(Debug)]
pub struct ConfigBundle {
    pub enable_skills: Vec<String>,
    pub prompt: Option<PromptEdit>,
    pub mcp: Vec<artisan_api::McpMutation>,
    pub record: serde_json::Value,
}

#[derive(Debug)]
pub enum BundleCommit {
    Applied { forgotten: ForgottenMcpServers },
    PromptChanged { latest: u64 },
}
operation_error!(
    ReadPromptError(StorageError),
    "read the global prompt and its version"
);
operation_error!(
    ReadPromptSwitchError(StorageError),
    "read the global prompt with switch {key}", key: &'static str,
);
operation_error!(
    PromptVersionError(StorageError),
    "read the global prompt's version"
);
operation_error!(ReadDraftError(StorageError), "read draft {scope}", scope: String);
operation_error!(SetDraftError(SettingFailure), "save draft {scope}", scope: String);
operation_error!(SetMcpSecretError(StorageError), "save a secret of MCP server {server}", server: String);
operation_error!(ReadSecretError(StorageError), "read secret {key}", key: String);
operation_error!(SetSecretError(StorageError), "save secret {key}", key: String);

impl Store {
    pub async fn subagent_limit(&self) -> Result<artisan_api::SubagentLimit, ReadSettingError> {
        self.read(read::subagent_limit)
            .await
            .map_err(|cause| ReadSettingError {
                key: artisan_api::SUBAGENT_LIMIT_KEY.to_owned(),
                cause: Box::new(cause),
            })
    }

    pub async fn setting(&self, key: &str) -> Result<Option<serde_json::Value>, ReadSettingError> {
        let read_key = key.to_owned();
        let key = key.to_owned();
        self.read(move |conn| read::setting(conn, &read_key))
            .await
            .map_err(|cause| ReadSettingError {
                key,
                cause: Box::new(cause),
            })
    }

    pub async fn setting_pair<A, B>(
        &self,
        keys: [&'static str; 2],
    ) -> Result<(Option<A>, Option<B>), ReadSettingsError>
    where
        A: serde::de::DeserializeOwned + Send + 'static,
        B: serde::de::DeserializeOwned + Send + 'static,
    {
        self.read(move |conn| read::setting_pair(conn, keys)).await
    }

    pub async fn switches<const N: usize>(
        &self,
        keys: [&'static str; N],
    ) -> Result<[artisan_api::Switch; N], ReadSettingsError> {
        self.read(move |conn| {
            let values = read::setting_values(conn, keys)?;
            Ok(std::array::from_fn(|index| {
                artisan_api::switch_decl(keys[index]).switch(values[index].as_ref())
            }))
        })
        .await
    }

    pub async fn settings(
        &self,
        keys: &[&str],
    ) -> Result<BTreeMap<String, serde_json::Value>, ReadSettingsError> {
        let requested = read::to_body(keys)?;
        self.read(move |conn| {
            let step = "settings/values.sql";
            let mut statement = conn
                .prepare_cached(include_str!("sql/settings/values.sql"))
                .at(step)?;
            let rows = statement
                .query_map([requested], read::setting_row)
                .at(step)?;
            let mut settings = BTreeMap::new();
            for row in rows {
                let (key, body) = row.at(step)?;
                let value = body.map_err(|source| ReadSettingsError::Decode {
                    key: key.clone(),
                    source,
                })?;
                settings.insert(key, value);
            }
            Ok(settings)
        })
        .await
    }

    pub async fn sync_settings(
        &self,
        keys: &[&str],
        scope: SyncProjects,
    ) -> Result<SyncSettings, ReadSettingsError> {
        let requested = read::to_body(keys)?;
        self.read(move |conn| {
            let step = "settings/sync.sql";
            let mut statement = conn
                .prepare_cached(include_str!("sql/settings/sync.sql"))
                .at(step)?;
            let mut rows = statement
                .query(params![requested, matches!(scope, SyncProjects::All)])
                .at(step)?;
            let mut values = BTreeMap::new();
            let mut projects = Vec::new();
            while let Some(row) = rows.next().at(step)? {
                if let Some(key) = row.get::<_, Option<String>>(0).at(step)? {
                    let value = read::json_column(row, 1).at(step)?.map_err(|source| {
                        ReadSettingsError::Decode {
                            key: key.clone(),
                            source,
                        }
                    })?;
                    values.insert(key, value);
                } else {
                    let project = read::json_column(row, 1)
                        .at(step)?
                        .map_err(StorageError::decode::<artisan_api::Project>)?;
                    projects.push(project);
                }
            }
            let memories = if projects.is_empty() {
                SyncMemories::Ready(crate::memories::MemorySelection::Global.read(conn)?)
            } else {
                SyncMemories::Discover(projects)
            };
            Ok(SyncSettings { values, memories })
        })
        .await
    }

    pub async fn set_setting(
        &self,
        key: String,
        value: serde_json::Value,
    ) -> Result<Seq, SetSettingError> {
        let saved = key.clone();
        let bytes = crate::encoded::len(&value);
        self.write_carrying(bytes, move |tx| save_checked_setting(tx, key, value))
            .await
            .map_err(|cause| SetSettingError {
                key: saved,
                cause: Box::new(cause),
            })
    }

    pub async fn set_settings(
        &self,
        changes: Vec<(String, serde_json::Value)>,
    ) -> Result<(), SetSettingsError> {
        if changes.is_empty() {
            return Ok(());
        }
        let count = changes.len();
        let bytes = crate::encoded::len(&changes);
        self.write_carrying(bytes, move |tx| {
            for (key, value) in changes {
                save_checked_setting(tx, key, value)?;
            }
            Ok(())
        })
        .await
        .map_err(|cause| SetSettingsError {
            count,
            cause: Box::new(cause),
        })
    }

    pub async fn set_setting_if_absent(
        &self,
        key: String,
        value: serde_json::Value,
    ) -> Result<bool, SetSettingError> {
        let saved = key.clone();
        let bytes = key.len().saturating_add(crate::encoded::len(&value));
        self.write_carrying(bytes, move |tx| {
            if read::setting(tx, &key)?.is_some() {
                return Ok(false);
            }
            tx.save_setting_over(key, value, None)?;
            Ok(true)
        })
        .await
        .map_err(|cause| SetSettingError {
            key: saved,
            cause: Box::new(cause),
        })
    }

    pub async fn bump_revision(&self, key: String) -> Result<u64, BumpRevisionError> {
        let bumped = key.clone();
        self.write(move |tx| {
            let old = read::setting(tx, &key)?;
            let revision = old
                .as_ref()
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(SettingFailure::RevisionExhausted)?;
            tx.save_setting_over(key, serde_json::json!(revision), old.as_ref())?;
            Ok(revision)
        })
        .await
        .map_err(|cause| BumpRevisionError {
            key: bumped,
            cause: Box::new(cause),
        })
    }

    pub async fn mutate_mcp(
        &self,
        mutation: artisan_api::McpMutation,
    ) -> Result<McpChange, MutateMcpError> {
        self.mutate_mcp_together(vec![mutation]).await
    }

    async fn mutate_mcp_together(
        &self,
        mutations: Vec<artisan_api::McpMutation>,
    ) -> Result<McpChange, MutateMcpError> {
        let bytes = crate::encoded::len(&mutations);
        self.write_carrying(bytes, move |tx| change_servers(tx, mutations))
            .await
            .map_err(|cause| MutateMcpError {
                cause: Box::new(cause),
            })
    }

    pub async fn set_default_access(
        &self,
        engine: EngineId,
        permissions: artisan_api::Permissions,
    ) -> Result<artisan_api::EngineConfig, SetDefaultAccessError> {
        self.write(move |tx| {
            let [default, harnesses] = read::setting_values(
                tx,
                ["default_engine_config", artisan_api::HARNESS_CONFIGS_KEY],
            )?;
            let current = engine_config(engine, default.as_ref())?;
            let previous = engine_config(
                engine,
                harnesses
                    .as_ref()
                    .and_then(|configs| configs.get(engine.as_str())),
            )?;
            let mut config = current
                .or(previous)
                .unwrap_or_else(|| artisan_api::EngineConfig::new(engine));
            let settings = ModelSettings::load(tx, harnesses, config.model.as_deref())?;
            if let Some(model) = &config.model
                && let Some(saved) = settings.saved(engine, model)
            {
                config = saved;
            }
            config.permissions = permissions;
            tx.save_setting_over(
                "default_engine_config".into(),
                read::to_value(&config)?,
                default.as_ref(),
            )?;
            tx.remember_model_config_over(&config, settings)?;
            Ok(config)
        })
        .await
        .map_err(|cause| SetDefaultAccessError {
            engine,
            cause: Box::new(cause),
        })
    }

    pub async fn set_default_model(
        &self,
        engine: EngineId,
        model: artisan_api::Model,
    ) -> Result<artisan_api::EngineConfig, SetDefaultModelError> {
        let chosen = model.id.clone();
        self.write(move |tx| {
            let [harnesses, models, default, overrides] = read::setting_values(
                tx,
                [
                    artisan_api::HARNESS_CONFIGS_KEY,
                    artisan_api::MODEL_CONFIGS_KEY,
                    "default_engine_config",
                    artisan_api::MODEL_CUSTOMIZATIONS_KEY,
                ],
            )?;
            let settings = ModelSettings::new(harnesses, models);
            let saved = settings.saved(engine, &model.id);
            let mut config = match saved {
                Some(config) => config,
                None => engine_config(engine, settings.harness(engine).or(default.as_ref()))?
                    .unwrap_or_else(|| artisan_api::EngineConfig::new(engine)),
            };
            config.model = Some(model.id.clone());
            let customizations = overrides
                .as_ref()
                .map(artisan_api::model_customizations)
                .transpose()
                .map_err(SettingFailure::Customizations)?
                .unwrap_or_default();
            config = model.resolve_config(&config, &customizations).effective;
            tx.save_setting_over(
                "default_engine_config".into(),
                read::to_value(&config)?,
                default.as_ref(),
            )?;
            tx.remember_model_config_over(&config, settings)?;
            Ok(config)
        })
        .await
        .map_err(|cause| SetDefaultModelError {
            engine,
            model: chosen,
            cause: Box::new(cause),
        })
    }

    pub async fn set_model_config(
        &self,
        mut config: artisan_api::EngineConfig,
        model: &artisan_api::Model,
    ) -> Result<artisan_api::EngineConfig, SetModelConfigError> {
        config.model = Some(model.id.clone());
        let (engine, chosen) = (config.engine, model.id.clone());
        let model = model.clone();
        self.write(move |tx| {
            let [overrides, harnesses, models] = read::setting_values(
                tx,
                [
                    artisan_api::MODEL_CUSTOMIZATIONS_KEY,
                    artisan_api::HARNESS_CONFIGS_KEY,
                    artisan_api::MODEL_CONFIGS_KEY,
                ],
            )?;
            let customizations = overrides
                .as_ref()
                .map(artisan_api::model_customizations)
                .transpose()
                .map_err(SettingFailure::Customizations)?
                .unwrap_or_default();
            config = model.resolve_config(&config, &customizations).effective;
            tx.remember_model_config_over(&config, ModelSettings::new(harnesses, models))?;
            Ok(config)
        })
        .await
        .map_err(|cause| SetModelConfigError {
            engine,
            model: chosen,
            cause: Box::new(cause),
        })
    }

    pub async fn set_model_group(
        &self,
        engine: EngineId,
        group: artisan_api::ModelGroup,
    ) -> Result<(), SetModelGroupError> {
        let name = group.name.clone();
        self.write(move |tx| {
            let key = artisan_api::MODEL_GROUPS_KEY;
            let old = read::setting(tx, key)?;
            let saved = old
                .as_ref()
                .and_then(|groups| groups.get(engine.as_str()))
                .and_then(|groups| groups.get(&group.name));
            if saved == Some(&serde_json::Value::Bool(group.open)) {
                return Ok(());
            }
            tx.edit_object_setting_over(key, old, |groups| {
                let entry = groups
                    .entry(engine.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                if !entry.is_object() {
                    tracing::warn!(
                        key = artisan_api::MODEL_GROUPS_KEY,
                        %engine,
                        found = crate::writer::json_kind(entry),
                        "replacing a damaged model group entry that should hold an object"
                    );
                    *entry = serde_json::json!({});
                }
                entry
                    .as_object_mut()
                    .expect("invariant: the model group entry was just made an object")
                    .insert(group.name, serde_json::Value::Bool(group.open));
            })
        })
        .await
        .map_err(|cause| SetModelGroupError {
            engine,
            group: name,
            cause: Box::new(cause),
        })
    }

    pub async fn set_skill_enabled(
        &self,
        id: String,
        enabled: bool,
    ) -> Result<(), SetSkillEnabledError> {
        let skill = id.clone();
        self.write(move |tx| turn_skills(tx, [id], enabled))
            .await
            .map_err(|cause| SetSkillEnabledError {
                skill,
                cause: Box::new(cause),
            })
    }

    pub async fn set_skills_enabled(
        &self,
        ids: Vec<String>,
        enabled: bool,
    ) -> Result<(), SetSkillsEnabledError> {
        if ids.is_empty() {
            return Ok(());
        }
        let count = ids.len();
        let bytes = crate::encoded::len(&ids);
        self.write_carrying(bytes, move |tx| turn_skills(tx, ids, enabled))
            .await
            .map_err(|cause| SetSkillsEnabledError {
                count,
                cause: Box::new(cause),
            })
    }

    pub async fn save_prompt_version(
        &self,
        base: u64,
        text: String,
    ) -> Result<Result<u64, u64>, SavePromptError> {
        self.write_carrying(text.len(), move |tx| {
            let latest = read::prompt_version(tx)?;
            if latest != base {
                return Ok(Err(latest));
            }
            save_prompt(tx, latest, text).map(Ok)
        })
        .await
        .map_err(|cause| SavePromptError {
            base,
            cause: Box::new(cause),
        })
    }

    pub async fn apply_config_bundle(
        &self,
        bundle: ConfigBundle,
    ) -> Result<BundleCommit, ApplyConfigBundleError> {
        let bytes = bundle.prompt.as_ref().map_or(0, |prompt| prompt.text.len())
            + crate::encoded::len(&bundle.record)
            + bundle.mcp.iter().map(crate::encoded::len).sum::<usize>();
        self.write_carrying(bytes, move |tx| {
            let ConfigBundle {
                enable_skills,
                prompt,
                mcp,
                record,
            } = bundle;
            if let Some(prompt) = &prompt {
                let latest = read::prompt_version(tx)?;
                if latest != prompt.base {
                    return Ok(BundleCommit::PromptChanged { latest });
                }
            }
            if !enable_skills.is_empty() {
                turn_skills(tx, enable_skills, true)?;
            }
            if let Some(PromptEdit { base, text }) = prompt {
                save_prompt(tx, base, text)?;
            }
            let forgotten = if mcp.is_empty() {
                ForgottenMcpServers(Vec::new())
            } else {
                change_servers(tx, mcp)?.forgotten
            };
            tx.save_setting(CONFIG_SYNC_KEY.to_owned(), record)?;
            Ok(BundleCommit::Applied { forgotten })
        })
        .await
        .map_err(|cause| ApplyConfigBundleError {
            cause: Box::new(cause),
        })
    }

    pub async fn prompt_snapshot(&self) -> Result<PromptSnapshot, ReadPromptError> {
        self.read(read::prompt_snapshot)
            .await
            .map_err(|cause| ReadPromptError {
                cause: Box::new(cause),
            })
    }

    pub async fn prompt_with_switch(
        &self,
        key: &'static str,
    ) -> Result<(PromptSnapshot, artisan_api::Switch), ReadPromptSwitchError> {
        self.read(move |conn| read::prompt_with_switch(conn, key))
            .await
            .map_err(|cause| ReadPromptSwitchError {
                key,
                cause: Box::new(cause),
            })
    }

    pub async fn prompt_version(&self) -> Result<u64, PromptVersionError> {
        self.read(read::prompt_version)
            .await
            .map_err(|cause| PromptVersionError {
                cause: Box::new(cause),
            })
    }

    pub async fn draft(&self, scope: &str) -> Result<artisan_api::DraftSnapshot, ReadDraftError> {
        let read_scope = scope.to_owned();
        self.read(move |conn| read::draft(conn, &read_scope))
            .await
            .map_err(|cause| ReadDraftError {
                scope: scope.to_owned(),
                cause: Box::new(cause),
            })
    }

    pub async fn set_draft(
        &self,
        scope: String,
        request: artisan_api::WriteDraft,
    ) -> Result<artisan_api::DraftWriteResult, SetDraftError> {
        let saved = scope.clone();
        let bytes = crate::encoded::len(&request);
        self.write_carrying(bytes, move |tx| {
            let current = read::draft(tx, &scope)?;
            if current.revision != request.expected_revision {
                return Ok(artisan_api::DraftWriteResult {
                    saved: false,
                    current,
                });
            }
            if current.body == request.body {
                return Ok(artisan_api::DraftWriteResult {
                    saved: true,
                    current,
                });
            }
            let current = artisan_api::DraftSnapshot {
                revision: current
                    .revision
                    .checked_add(1)
                    .ok_or(SettingFailure::RevisionExhausted)?,
                body: request.body,
            };
            let step = "settings/set_draft.sql";
            tx.prepare_cached(include_str!("sql/settings/set_draft.sql"))
                .at(step)?
                .execute(params![
                    scope,
                    read::to_body(&current.body)?,
                    current.revision
                ])
                .at(step)?;
            Ok(artisan_api::DraftWriteResult {
                saved: true,
                current,
            })
        })
        .await
        .map_err(|cause| SetDraftError {
            scope: saved,
            cause: Box::new(cause),
        })
    }

    pub async fn set_mcp_secret(
        &self,
        server: String,
        url: String,
        secret: McpSecret,
        value: String,
    ) -> Result<bool, SetMcpSecretError> {
        let named = server.clone();
        let bytes = server
            .len()
            .saturating_add(url.len())
            .saturating_add(value.len());
        self.write_carrying(bytes, move |tx| {
            let servers: Vec<artisan_api::McpServer> = read::setting(tx, "mcp_servers")?
                .map(read::from_value)
                .transpose()?
                .unwrap_or_default();
            let listed = servers
                .iter()
                .any(|listed| listed.name == server && listed.url.as_deref() == Some(url.as_str()));
            if listed {
                crate::secrets::set_secret(tx, &secret.key(&server), Some(&value))?;
            }
            Ok(listed)
        })
        .await
        .map_err(|cause| SetMcpSecretError {
            server: named,
            cause: Box::new(cause),
        })
    }

    pub async fn secret(&self, key: &str) -> Result<Option<String>, ReadSecretError> {
        let read_key = key.to_owned();
        let key = key.to_owned();
        self.read(move |conn| crate::secrets::secret(conn, &read_key))
            .await
            .map_err(|cause| ReadSecretError {
                key,
                cause: Box::new(cause),
            })
    }

    pub async fn set_secret(&self, key: &str, value: Option<String>) -> Result<(), SetSecretError> {
        let saved = key.to_owned();
        let key = key.to_owned();
        let bytes = key
            .len()
            .saturating_add(value.as_ref().map_or(0, String::len));
        self.write_carrying(bytes, move |tx| {
            crate::secrets::set_secret(tx, &key, value.as_deref())
        })
        .await
        .map_err(|cause| SetSecretError {
            key: saved,
            cause: Box::new(cause),
        })
    }

    pub async fn update_secret<T, F>(&self, key: &str, update: F) -> Result<T, SetSecretError>
    where
        T: Send + 'static,
        F: FnOnce(Option<String>) -> SecretUpdate<T> + Send + 'static,
    {
        let saved = key.to_owned();
        let key = key.to_owned();
        self.write(move |tx| {
            let current = crate::secrets::secret(tx, &key)?;
            match update(current) {
                SecretUpdate::Keep(outcome) => Ok(outcome),
                SecretUpdate::Write { value, outcome } => {
                    crate::secrets::set_secret(tx, &key, value.as_deref())?;
                    Ok(outcome)
                }
            }
        })
        .await
        .map_err(|cause| SetSecretError {
            key: saved,
            cause: Box::new(cause),
        })
    }

    pub async fn secret_or_insert(
        &self,
        key: &str,
        value: String,
    ) -> Result<String, SetSecretError> {
        let saved = key.to_owned();
        let key = key.to_owned();
        let bytes = key.len().saturating_add(value.len());
        self.write_carrying(bytes, move |tx| {
            crate::secrets::secret_or_insert(tx, &key, &value)
        })
        .await
        .map_err(|cause| SetSecretError {
            key: saved,
            cause: Box::new(cause),
        })
    }
}

#[cfg(test)]
#[path = "../tests/settings/context_window.rs"]
mod context_window_tests;

#[derive(Debug)]
#[must_use = "servers whose sign-in was forgotten must have their pending sign-ins ended"]
pub struct McpChange {
    pub servers: Vec<artisan_api::McpServer>,
    pub forgotten: ForgottenMcpServers,
}

#[derive(Debug)]
#[must_use = "servers whose sign-in was forgotten must have their pending sign-ins ended"]
pub struct ForgottenMcpServers(pub(crate) Vec<String>);

impl ForgottenMcpServers {
    pub fn into_names(self) -> Vec<String> {
        self.0
    }
}

#[derive(Debug)]
pub enum SecretUpdate<T> {
    Keep(T),
    Write { value: Option<String>, outcome: T },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpSecret {
    Tokens,
    Client,
}

impl McpSecret {
    #[must_use]
    pub fn key(self, server: &str) -> String {
        match self {
            Self::Tokens => format!("mcp_oauth:{server}"),
            Self::Client => format!("mcp_oauth_client:{server}"),
        }
    }
}

fn forget_mcp_secrets(tx: &crate::writer::Tx<'_>, server: &str) -> Result<(), StorageError> {
    tx.prepare_cached(include_str!("sql/mcp/forget.sql"))
        .at("mcp/forget.sql")?
        .execute(params![
            McpSecret::Tokens.key(server),
            McpSecret::Client.key(server)
        ])
        .at("mcp/forget.sql")?;
    Ok(())
}

fn engine_config(
    engine: EngineId,
    stored: Option<&serde_json::Value>,
) -> Result<Option<artisan_api::EngineConfig>, StorageError> {
    let config = stored
        .map(artisan_api::EngineConfig::deserialize)
        .transpose()
        .map_err(StorageError::decode::<artisan_api::EngineConfig>)?;
    Ok(config.filter(|config| config.engine == engine))
}

fn setting_list<T: serde::de::DeserializeOwned + Default>(
    value: Option<&serde_json::Value>,
) -> Result<T, StorageError> {
    match value {
        Some(value) => T::deserialize(value).map_err(StorageError::decode::<T>),
        None => Ok(T::default()),
    }
}

fn change_servers(
    tx: &mut crate::writer::Tx<'_>,
    mutations: Vec<artisan_api::McpMutation>,
) -> Result<McpChange, SettingFailure> {
    let old = read::setting(tx, "mcp_servers")?;
    let mut servers = setting_list(old.as_ref())?;
    let mut forgotten = Vec::new();
    for mutation in mutations {
        forgotten.extend(apply_mcp_mutation(tx, &mut servers, mutation)?);
    }
    servers.sort_by(|a, b| a.name.cmp(&b.name));
    tx.save_setting_over(
        "mcp_servers".into(),
        read::to_value(&servers)?,
        old.as_ref(),
    )?;
    Ok(McpChange {
        servers,
        forgotten: ForgottenMcpServers(forgotten),
    })
}

fn turn_skills(
    tx: &mut crate::writer::Tx<'_>,
    ids: impl IntoIterator<Item = String>,
    enabled: bool,
) -> Result<(), WriteFailure> {
    let old = read::setting(tx, "disabled_skills")?;
    let mut disabled = setting_list::<std::collections::BTreeSet<String>>(old.as_ref())?;
    for id in ids {
        if enabled {
            disabled.remove(&id);
        } else {
            disabled.insert(id);
        }
    }
    tx.save_setting_over(
        "disabled_skills".into(),
        serde_json::Value::Array(
            disabled
                .into_iter()
                .map(serde_json::Value::String)
                .collect(),
        ),
        old.as_ref(),
    )
    .map(drop)
}

fn save_checked_setting(
    tx: &mut crate::writer::Tx<'_>,
    key: String,
    value: serde_json::Value,
) -> Result<Seq, SettingFailure> {
    if key == artisan_api::MODEL_CUSTOMIZATIONS_KEY {
        artisan_api::model_customizations(&value).map_err(SettingFailure::Customizations)?;
    }
    Ok(tx.save_setting(key, value)?)
}

fn save_prompt(
    tx: &mut crate::writer::Tx<'_>,
    base: u64,
    text: String,
) -> Result<u64, SettingFailure> {
    let version = base
        .checked_add(1)
        .ok_or(SettingFailure::RevisionExhausted)?;
    let stored = i64::try_from(version)
        .map_err(|source| SettingFailure::PromptVersion { version, source })?;
    tx.execute(
        include_str!("sql/settings/save_prompt_version.sql"),
        params![stored, text, tx.now()],
    )
    .at("settings/save_prompt_version.sql")?;
    tx.save_setting("global_prompt".to_owned(), serde_json::Value::String(text))?;
    tx.save_setting("global_prompt_version".into(), serde_json::json!(version))?;
    Ok(version)
}

fn apply_mcp_mutation(
    tx: &crate::writer::Tx<'_>,
    servers: &mut Vec<artisan_api::McpServer>,
    mutation: artisan_api::McpMutation,
) -> Result<Option<String>, SettingFailure> {
    use artisan_api::McpMutation;
    let previous = match &mutation {
        McpMutation::Upsert { previous, .. } => previous.as_ref(),
        McpMutation::Remove { previous } => Some(previous),
    };
    if let Some(previous) = previous
        && servers.iter().find(|server| server.name == previous.name) != Some(previous)
    {
        return Err(SettingFailure::McpChanged {
            server: previous.name.clone(),
        });
    }
    if let McpMutation::Upsert { server, .. } = &mutation {
        if server.name.trim().is_empty() {
            return Err(SettingFailure::McpUnnamed);
        }
        if server.command.trim().is_empty()
            && server.url.as_ref().is_none_or(|url| url.trim().is_empty())
        {
            return Err(SettingFailure::McpTargetMissing {
                server: server.name.clone(),
            });
        }
        if servers.iter().any(|other| {
            other.name == server.name && previous.is_none_or(|old| old.name != other.name)
        }) {
            return Err(SettingFailure::McpNameTaken {
                server: server.name.clone(),
            });
        }
    }
    let forgotten = match previous {
        Some(previous) => {
            servers.retain(|server| server.name != previous.name);
            let kept = match &mutation {
                McpMutation::Upsert { server, .. } => {
                    server.name == previous.name && server.url == previous.url
                }
                McpMutation::Remove { .. } => false,
            };
            if kept {
                None
            } else {
                forget_mcp_secrets(tx, &previous.name)?;
                Some(previous.name.clone())
            }
        }
        None => None,
    };
    if let McpMutation::Upsert { server, .. } = mutation {
        servers.push(server);
    }
    Ok(forgotten)
}
