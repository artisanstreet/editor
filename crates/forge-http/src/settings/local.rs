use super::item::Item;
use artisan_api::{
    EngineConfig, EngineId, McpMutation, McpServer, ProjectId, SettingDecl, SettingOwner,
};
use forge_engines::PortableSkill;
use forge_runs::Hub;
use forge_store::SyncMemories;
use forge_store::memories::{MemoryKind, MemoryName, MemoryScope, MemorySelection, NewMemory};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;
use tokio::time::Instant;

const DEFAULT_ENGINE: &str = "default_engine_config";
const PROMPT: &str = "global_prompt";
const SERVERS: &str = "mcp_servers";
const DISABLED_SKILLS: &str = "disabled_skills";
const SKILLS_REVISION: &str = "skills_revision";
const EXTRA_SETTINGS: [&str; 7] = [
    DEFAULT_ENGINE,
    DISABLED_SKILLS,
    PROMPT,
    SERVERS,
    artisan_api::MODEL_CONFIGS_KEY,
    artisan_api::HARNESS_CONFIGS_KEY,
    artisan_api::MODEL_GROUPS_KEY,
];
const REMOTE_LIFETIME: Duration = Duration::from_mins(10);

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadLocalError {
    #[error(transparent)]
    Settings(#[from] forge_store::ReadSettingsError),
    #[error("decode this computer's {key}")]
    Decode {
        key: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("read this computer's skills")]
    Skills(#[source] forge_runs::PackSkillsError),
    #[error(transparent)]
    Memories(#[from] forge_store::memories::SyncMemoriesError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ApplyError {
    #[error("this version of Artisan doesn't know the setting {key}")]
    UnknownSetting { key: String },
    #[error(transparent)]
    Refused(#[from] artisan_api::SettingValueError),
    #[error("decode the shared value")]
    Decode(#[from] serde_json::Error),
    #[error("no project on this computer uses {repository}")]
    ProjectAbsent { repository: String },
    #[error(transparent)]
    ReadSetting(#[from] forge_store::ReadSettingError),
    #[error(transparent)]
    Setting(#[from] forge_store::SetSettingError),
    #[error(transparent)]
    Settings(#[from] forge_store::SetSettingsError),
    #[error(transparent)]
    MapEntry(#[from] forge_store::SetMapEntryError),
    #[error(transparent)]
    ReadPrompt(#[from] forge_store::ReadPromptError),
    #[error("local prompt changed to version {current} during account sync")]
    PromptChanged { current: u64 },
    #[error(transparent)]
    MapEntries(#[from] forge_store::SetMapEntriesError),
    #[error(transparent)]
    Prompt(Box<forge_runs::SaveGlobalPromptError>),
    #[error(transparent)]
    Server(#[from] forge_store::MutateMcpError),
    #[error("make a staging folder for the shared skill")]
    Stage(#[source] std::io::Error),
    #[error("run the skill staging task")]
    StageTask(#[source] tokio::task::JoinError),
    #[error(transparent)]
    Unpack(#[from] forge_engines::UnpackSkillError),
    #[error(transparent)]
    PlaceSkill(Box<forge_runs::PlaceSkillsError>),
    #[error(transparent)]
    KeepSkill(Box<forge_runs::KeepSkillsError>),
    #[error(transparent)]
    RetireSkill(#[from] forge_runs::RetireSkillError),
    #[error(transparent)]
    TurnSkill(#[from] forge_store::SetSkillEnabledError),
    #[error(transparent)]
    TurnSkills(#[from] forge_store::SetSkillsEnabledError),
    #[error(transparent)]
    InvalidMemory(#[from] forge_store::memories::InvalidMemory),
    #[error(transparent)]
    Remember(#[from] forge_store::memories::RememberError),
    #[error(transparent)]
    Forget(#[from] forge_store::memories::ForgetError),
}

#[derive(Deserialize)]
struct MemoryValue {
    kind: MemoryKind,
    description: String,
    body: String,
}

impl From<MemoryValue> for Value {
    fn from(memory: MemoryValue) -> Self {
        let MemoryValue {
            kind,
            description,
            body,
        } = memory;
        Self::Object(Map::from_iter([
            ("kind".to_owned(), Self::from(kind.as_str())),
            ("description".to_owned(), Self::String(description)),
            ("body".to_owned(), Self::String(body)),
        ]))
    }
}

#[derive(Default)]
pub(super) struct Remotes(HashMap<ProjectId, (Instant, Option<String>)>);

impl Remotes {
    async fn of(&mut self, id: &ProjectId, path: &str) -> Option<String> {
        if let Some((read, remote)) = self.0.get(id)
            && read.elapsed() < REMOTE_LIFETIME
        {
            return remote.clone();
        }
        let remote = crate::repository::identity(Path::new(path)).await;
        self.0.insert(id.clone(), (Instant::now(), remote.clone()));
        remote
    }
}

pub(super) struct Local {
    pub enabled: super::EnabledEngines,
    pub values: BTreeMap<Item, Value>,
    projects: BTreeMap<String, Vec<ProjectId>>,
    unreadable: BTreeSet<Item>,
}

fn shared_settings() -> impl Iterator<Item = &'static SettingDecl> {
    artisan_api::SETTINGS
        .iter()
        .filter(|decl| decl.owner == SettingOwner::Forge)
}

pub(super) fn shares(key: &str) -> bool {
    key == SKILLS_REVISION
        || EXTRA_SETTINGS.contains(&key)
        || shared_settings().any(|decl| decl.key == key)
}

fn stored<T: DeserializeOwned + Default>(
    key: &'static str,
    value: Option<Value>,
) -> Result<T, ReadLocalError> {
    match value {
        None | Some(Value::Null) => Ok(T::default()),
        Some(value) => {
            serde_json::from_value(value).map_err(|source| ReadLocalError::Decode { key, source })
        }
    }
}

pub(super) fn checked_setting(key: &str, value: Option<Value>) -> Result<Value, ApplyError> {
    let decl = shared_settings()
        .find(|decl| decl.key == key)
        .ok_or_else(|| ApplyError::UnknownSetting {
            key: key.to_owned(),
        })?;
    let value = value.unwrap_or_else(|| decl.default_value());
    decl.check(&value)?;
    Ok(value)
}

pub(super) fn config_entry<'a>(
    item: &'a Item,
    value: Option<&Value>,
) -> Result<(&'static str, &'a str), ApplyError> {
    match item {
        Item::ModelConfig { model } => {
            value.map(EngineConfig::deserialize).transpose()?;
            Ok((artisan_api::MODEL_CONFIGS_KEY, model))
        }
        Item::HarnessConfig { engine } => {
            value.map(EngineConfig::deserialize).transpose()?;
            Ok((artisan_api::HARNESS_CONFIGS_KEY, engine))
        }
        Item::ModelGroups { engine } => {
            value
                .map(BTreeMap::<String, bool>::deserialize)
                .transpose()?;
            Ok((artisan_api::MODEL_GROUPS_KEY, engine))
        }
        Item::Setting { .. }
        | Item::DefaultEngine
        | Item::Prompt
        | Item::Server { .. }
        | Item::Skill { .. }
        | Item::DisabledSkill { .. }
        | Item::Memory { .. } => {
            unreachable!("invariant: {item:?} must identify a configuration map entry")
        }
    }
}

impl Local {
    pub(super) async fn read(
        hub: &Hub,
        remotes: &mut Remotes,
        scope: forge_store::SyncProjects,
    ) -> Result<Self, ReadLocalError> {
        let mut local = Self {
            enabled: [None; EngineId::ALL.len()],
            values: BTreeMap::new(),
            projects: BTreeMap::new(),
            unreadable: BTreeSet::new(),
        };
        local.read_skills(hub).await?;
        let keys: Vec<_> = shared_settings()
            .map(|decl| decl.key)
            .chain(EXTRA_SETTINGS)
            .collect();
        let snapshot = hub.store().sync_settings(&keys, scope).await?;
        local.read_settings(snapshot.values)?;
        local.read_memories(hub, remotes, snapshot.memories).await?;
        Ok(local)
    }

    fn read_settings(
        &mut self,
        mut settings: BTreeMap<String, Value>,
    ) -> Result<(), ReadLocalError> {
        self.enabled = EngineId::ALL.map(|engine| {
            (settings.get(engine.enabled_setting()) == Some(&Value::Bool(true))).then_some(engine)
        });
        for decl in shared_settings() {
            let Some(value) = settings.remove(decl.key) else {
                continue;
            };
            let item = Item::Setting {
                key: decl.key.to_owned(),
            };
            match decl.check(&value) {
                Ok(()) => {
                    self.values.insert(item, value);
                }
                Err(error) => {
                    tracing::debug!(key = decl.key, %error, "kept a damaged setting on this computer");
                    self.unreadable.insert(item);
                }
            }
        }
        if let Some(value) = settings.remove(DEFAULT_ENGINE) {
            self.values.insert(Item::DefaultEngine, value);
        }
        let mut configs = |key| match settings.remove(key) {
            Some(Value::Object(configs)) => Ok(configs),
            other => stored::<Map<String, Value>>(key, other),
        };
        for (model, value) in configs(artisan_api::MODEL_CONFIGS_KEY)? {
            self.values.insert(Item::ModelConfig { model }, value);
        }
        for (engine, value) in configs(artisan_api::HARNESS_CONFIGS_KEY)? {
            self.values.insert(Item::HarnessConfig { engine }, value);
        }
        for (engine, value) in configs(artisan_api::MODEL_GROUPS_KEY)? {
            self.values.insert(Item::ModelGroups { engine }, value);
        }
        let disabled = settings.remove(DISABLED_SKILLS);
        for id in stored::<BTreeSet<String>>(DISABLED_SKILLS, disabled)? {
            self.values
                .insert(Item::DisabledSkill { id }, Value::Bool(true));
        }
        let prompt = stored::<String>(PROMPT, settings.remove(PROMPT))?;
        if !prompt.is_empty() {
            self.values.insert(Item::Prompt, Value::String(prompt));
        }
        for server in stored::<Vec<McpServer>>(SERVERS, settings.remove(SERVERS))? {
            let value = serde_json::to_value(&server).expect("invariant: MCP servers serialize");
            self.values
                .insert(Item::Server { name: server.name }, value);
        }
        Ok(())
    }

    async fn read_skills(&mut self, hub: &Hub) -> Result<(), ReadLocalError> {
        let skills = hub
            .extensions()
            .pack_skills()
            .await
            .map_err(ReadLocalError::Skills)?;
        for (name, packed) in skills.0 {
            let item = Item::Skill { name };
            match packed {
                Ok(skill) => {
                    self.values.insert(item, skill.into());
                }
                Err(error) => {
                    tracing::debug!(
                        ?item,
                        error = diagnostics::chain(&error),
                        "kept a skill on this computer"
                    );
                    self.unreadable.insert(item);
                }
            }
        }
        Ok(())
    }

    async fn read_memories(
        &mut self,
        hub: &Hub,
        remotes: &mut Remotes,
        source: SyncMemories,
    ) -> Result<(), ReadLocalError> {
        let mut repositories = HashMap::new();
        let memories = match source {
            SyncMemories::Ready(memories) => memories,
            SyncMemories::Discover(projects) => {
                for project in projects {
                    if let Some(remote) = remotes.of(&project.id, &project.path).await {
                        self.projects
                            .entry(remote.clone())
                            .or_default()
                            .push(project.id.clone());
                        repositories.insert(project.id, remote);
                    }
                }
                let selection = if repositories.is_empty() {
                    MemorySelection::Global
                } else if self.projects.len() == repositories.len() {
                    MemorySelection::AllUnordered
                } else {
                    MemorySelection::All
                };
                hub.store().sync_memories(selection).await?
            }
        };
        for memory in memories {
            let project = match &memory.entry.scope {
                MemoryScope::Global => None,
                MemoryScope::Project(id) => match repositories.get(id) {
                    Some(repository) => Some(repository.clone()),
                    None => continue,
                },
            };
            let item = Item::Memory {
                project,
                name: memory.entry.name.into(),
            };
            let value = MemoryValue {
                kind: memory.entry.kind,
                description: memory.entry.description,
                body: memory.body,
            };
            self.values.insert(item, value.into());
        }
        Ok(())
    }

    pub(super) fn withholds(&self, item: &Item) -> bool {
        match item {
            Item::Memory {
                project: Some(repository),
                ..
            } => !self.projects.contains_key(repository),
            Item::Memory { project: None, .. }
            | Item::Setting { .. }
            | Item::DefaultEngine
            | Item::ModelConfig { .. }
            | Item::HarnessConfig { .. }
            | Item::ModelGroups { .. }
            | Item::Prompt
            | Item::Server { .. }
            | Item::Skill { .. }
            | Item::DisabledSkill { .. } => self.unreadable.contains(item),
        }
    }

    pub(super) async fn apply(
        &self,
        hub: &Hub,
        item: &Item,
        value: Option<Value>,
    ) -> Result<(), ApplyError> {
        let store = hub.store();
        match item {
            Item::Setting { key } => {
                let value = checked_setting(key, value)?;
                store.set_setting(key.clone(), value).await?;
            }
            Item::DefaultEngine => {
                if let Some(value) = value {
                    EngineConfig::deserialize(&value)?;
                    store.set_setting(DEFAULT_ENGINE.to_owned(), value).await?;
                }
            }
            Item::ModelConfig { .. } | Item::HarnessConfig { .. } | Item::ModelGroups { .. } => {
                let (key, entry) = config_entry(item, value.as_ref())?;
                store.set_map_entry(key, entry.to_owned(), value).await?;
            }
            Item::Prompt => {
                let text = value.map_or_else(|| Ok(String::new()), serde_json::from_value)?;
                let current = store.prompt_snapshot().await?;
                let planned = self.values.get(item).and_then(Value::as_str);
                if current.text.as_deref().filter(|text| !text.is_empty()) != planned {
                    return Err(ApplyError::PromptChanged {
                        current: current.version,
                    });
                }
                let base_version = current.version;
                hub.extensions()
                    .save_global_prompt(artisan_api::SavePrompt { base_version, text })
                    .await
                    .map_err(|source| ApplyError::Prompt(Box::new(source)))?;
            }
            Item::Server { name } => {
                Self::apply_server(hub, name, self.values.get(item), value).await?;
            }
            Item::Skill { name } => apply_skill(hub, name, value).await?,
            Item::DisabledSkill { id } => {
                store.set_skill_enabled(id.clone(), value.is_none()).await?;
            }
            Item::Memory { project, name } => {
                self.apply_memory(hub, project.as_deref(), name, value)
                    .await?;
            }
        }
        Ok(())
    }

    async fn apply_server(
        hub: &Hub,
        name: &str,
        previous: Option<&Value>,
        value: Option<Value>,
    ) -> Result<(), ApplyError> {
        let previous = previous.map(McpServer::deserialize).transpose()?;
        let mutation = match (value, previous) {
            (Some(value), previous) => McpMutation::Upsert {
                previous,
                server: McpServer {
                    name: name.to_owned(),
                    ..serde_json::from_value(value)?
                },
            },
            (None, Some(previous)) => McpMutation::Remove { previous },
            (None, None) => return Ok(()),
        };
        hub.mcp().mutate(mutation).await?;
        Ok(())
    }

    async fn apply_memory(
        &self,
        hub: &Hub,
        repository: Option<&str>,
        name: &str,
        value: Option<Value>,
    ) -> Result<(), ApplyError> {
        let scopes = match repository {
            None => vec![MemoryScope::Global],
            Some(repository) => self
                .projects
                .get(repository)
                .ok_or_else(|| ApplyError::ProjectAbsent {
                    repository: repository.to_owned(),
                })?
                .iter()
                .cloned()
                .map(MemoryScope::Project)
                .collect(),
        };
        let shared = value
            .map(serde_json::from_value::<MemoryValue>)
            .transpose()?;
        let parsed = MemoryName::parse(name)?;
        for scope in scopes {
            match &shared {
                Some(MemoryValue {
                    kind,
                    description,
                    body,
                }) => {
                    hub.store()
                        .remember(NewMemory::new(scope, name, *kind, description, body)?)
                        .await?;
                }
                None => {
                    hub.store().forget(&scope, &parsed).await?;
                }
            }
        }
        Ok(())
    }
}

async fn apply_skill(hub: &Hub, name: &str, value: Option<Value>) -> Result<(), ApplyError> {
    let Some(value) = value else {
        return Ok(hub.extensions().retire_skill(name).await?);
    };
    let skill: PortableSkill = serde_json::from_value(value)?;
    let unpacked = name.to_owned();
    let staging = tokio::task::spawn_blocking(move || {
        let staging = tempfile::tempdir().map_err(ApplyError::Stage)?;
        skill.unpack(&unpacked, staging.path())?;
        Ok::<_, ApplyError>(staging)
    })
    .await
    .map_err(ApplyError::StageTask)??;
    hub.extensions()
        .place_skills(vec![staging.path().to_owned()])
        .await
        .map_err(|source| ApplyError::PlaceSkill(Box::new(source)))?
        .keep()
        .await
        .map_err(|source| ApplyError::KeepSkill(Box::new(source)))
}
