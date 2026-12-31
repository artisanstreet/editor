pub mod outbox;

use super::{CoreMachineClient, CoreSessionClient, NetworkError, SessionToken};
use artisan_api::{EngineConfig, EngineId, SettingOwner};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const PATH: &str = "/v1/config/fleet";
pub const DEFAULT_ENGINE: &str = "default_engine_config";
pub const PROMPT: &str = "global_prompt";
pub const SKILLS: &str = "skill_states";
pub const ENDPOINTS: &str = "mcp_endpoints";
pub const EXTRA: [&str; 5] = [
    DEFAULT_ENGINE,
    PROMPT,
    artisan_api::MODEL_CONFIGS_KEY,
    artisan_api::HARNESS_CONFIGS_KEY,
    artisan_api::MODEL_GROUPS_KEY,
];

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Preferences(BTreeMap<String, String>);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Fleet {
    pub revision: u64,
    pub preferences: Preferences,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    pub initialize: bool,
    pub preferences: Preferences,
}

impl Preferences {
    pub fn complete_setup(&mut self) {
        self.0.insert("onboarding_complete".into(), "true".into());
    }

    #[must_use]
    pub fn setup_complete(&self) -> bool {
        self.0
            .get("onboarding_complete")
            .is_some_and(|value| value == "true")
    }

    pub fn record(&mut self, key: &str, value: &Value) {
        if SharedPreference::named(key).is_some_and(|preference| preference.accepts(value)) {
            self.0.insert(key.to_owned(), value.to_string());
        }
    }

    pub fn remember_skills(&mut self, catalog: &[artisan_api::CatalogSkill]) {
        self.edit_map(SKILLS, |states| {
            for skill in catalog {
                if skill.origin != artisan_api::SkillOrigin::Discovered {
                    states.insert(skill.id.clone(), skill.enabled.into());
                }
            }
        });
    }

    pub fn remember_servers(&mut self, servers: &[artisan_api::McpServer]) {
        self.edit_map(ENDPOINTS, |endpoints| {
            for server in servers.iter().filter(|server| portable(server)) {
                endpoints.insert(
                    server.name.clone(),
                    serde_json::to_value(server).expect("invariant: MCP endpoints serialize"),
                );
            }
        });
    }

    pub fn change_server(&mut self, mutation: &artisan_api::McpMutation) {
        use artisan_api::McpMutation;
        match mutation {
            McpMutation::Upsert {
                previous: Some(previous),
                ..
            }
            | McpMutation::Remove { previous }
                if portable(previous) =>
            {
                self.edit_map(ENDPOINTS, |endpoints| {
                    endpoints.insert(previous.name.clone(), Value::Null);
                });
            }
            McpMutation::Upsert { .. } | McpMutation::Remove { .. } => {}
        }
        if let McpMutation::Upsert { server, .. } = mutation
            && portable(server)
        {
            self.remember_servers(std::slice::from_ref(server));
        }
    }

    pub fn remember_model(&mut self, config: &EngineConfig) {
        let encoded = serde_json::to_value(config).expect("invariant: engine choices serialize");
        let engine = config.engine.to_string();
        self.edit_map(artisan_api::HARNESS_CONFIGS_KEY, |map| {
            map.insert(engine, encoded.clone());
        });
        if let Some(model) = &config.model {
            self.edit_map(artisan_api::MODEL_CONFIGS_KEY, |map| {
                map.insert(artisan_api::model_config_key(config.engine, model), encoded);
            });
        }
    }

    pub fn remember_group(&mut self, engine: EngineId, group: &artisan_api::ModelGroup) {
        self.edit_map(artisan_api::MODEL_GROUPS_KEY, |map| {
            let groups = map
                .entry(engine.to_string())
                .or_insert_with(|| serde_json::json!({}));
            groups[&group.name] = group.open.into();
        });
    }

    fn edit_map(&mut self, key: &str, edit: impl FnOnce(&mut serde_json::Map<String, Value>)) {
        let previous = self
            .0
            .get(key)
            .and_then(|encoded| decode(key, encoded, SettingOwner::Forge));
        let mut map = if let Some(Value::Object(map)) = previous {
            map
        } else {
            serde_json::Map::new()
        };
        edit(&mut map);
        self.record(key, &Value::Object(map));
    }

    pub fn matches(&self, key: &str, value: &Value) -> bool {
        self.0.get(key) == Some(&value.to_string())
    }

    pub fn acknowledge(&mut self, sent: &Self) {
        self.0.retain(|key, value| sent.0.get(key) != Some(value));
    }

    pub fn extend(&mut self, changes: Self) {
        self.0.extend(changes.0);
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn values(&self, target: SettingOwner) -> impl Iterator<Item = (&str, Value)> {
        self.0.iter().filter_map(move |(key, encoded)| {
            decode(key, encoded, target).map(|value| (key.as_str(), value))
        })
    }

    #[must_use]
    pub fn selected(&self, engine: EngineId) -> bool {
        self.0
            .get(engine.enabled_setting())
            .is_some_and(|s| s == "true")
    }
}

#[must_use]
pub fn portable(server: &artisan_api::McpServer) -> bool {
    server.command.is_empty()
        && server.args.is_empty()
        && server.env.is_empty()
        && server.headers.is_empty()
        && server.url.as_deref().is_some_and(|raw| {
            reqwest::Url::parse(raw).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && matches!(url.path(), "/" | "/mcp" | "/sse" | "/mcp/" | "/sse/")
            })
        })
}

fn decode(key: &str, encoded: &str, target: SettingOwner) -> Option<Value> {
    let preference = SharedPreference::named(key)?;
    if preference.owner() != target {
        return None;
    }
    match serde_json::from_str(encoded) {
        Ok(value) => preference.accepts(&value).then_some(value),
        Err(error) => {
            tracing::warn!(%key, %error, "invalid fleet preference");
            None
        }
    }
}

enum SharedPreference {
    Setting(&'static artisan_api::SettingDecl),
    Skills,
    Endpoints,
    DefaultEngine,
    Prompt,
    Configs,
    Groups,
}

impl SharedPreference {
    fn named(key: &str) -> Option<Self> {
        match key {
            "microphone" | artisan_api::ZOOM_KEY => None,
            SKILLS => Some(Self::Skills),
            ENDPOINTS => Some(Self::Endpoints),
            DEFAULT_ENGINE => Some(Self::DefaultEngine),
            PROMPT => Some(Self::Prompt),
            artisan_api::MODEL_CONFIGS_KEY | artisan_api::HARNESS_CONFIGS_KEY => {
                Some(Self::Configs)
            }
            artisan_api::MODEL_GROUPS_KEY => Some(Self::Groups),
            _ => artisan_api::setting_decl(key)
                .filter(|decl| !decl.stays_on_this_computer)
                .map(Self::Setting),
        }
    }

    fn owner(&self) -> SettingOwner {
        match self {
            Self::Setting(decl) => decl.owner,
            Self::Skills
            | Self::Endpoints
            | Self::DefaultEngine
            | Self::Prompt
            | Self::Configs
            | Self::Groups => SettingOwner::Forge,
        }
    }

    fn accepts(&self, value: &Value) -> bool {
        match self {
            Self::Setting(decl) => decl.check(value).is_ok(),
            Self::Skills => BTreeMap::<String, bool>::deserialize(value).is_ok(),
            Self::Endpoints => BTreeMap::<String, Option<artisan_api::McpServer>>::deserialize(
                value,
            )
            .is_ok_and(|entries| {
                entries.iter().all(|(name, server)| {
                    server
                        .as_ref()
                        .is_none_or(|s| s.name == *name && portable(s))
                })
            }),
            Self::DefaultEngine => EngineConfig::deserialize(value).is_ok(),
            Self::Prompt => value.is_string(),
            Self::Configs => BTreeMap::<String, EngineConfig>::deserialize(value).is_ok(),
            Self::Groups => BTreeMap::<String, BTreeMap<String, bool>>::deserialize(value).is_ok(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FleetError {
    #[error("Core refused the fleet settings as invalid")]
    Refused(#[source] NetworkError),
    #[error("Core did not accept this session for fleet settings")]
    Unauthorized(#[source] NetworkError),
    #[error("fleet settings did not reach Core")]
    Unavailable(#[source] NetworkError),
}

impl From<NetworkError> for FleetError {
    fn from(error: NetworkError) -> Self {
        match error.status() {
            Some(401 | 403) => Self::Unauthorized(error),
            Some(408 | 429) => Self::Unavailable(error),
            Some(400..=499) => Self::Refused(error),
            Some(_) | None => Self::Unavailable(error),
        }
    }
}

#[derive(Debug)]
pub enum FleetSync<'a> {
    Read,
    Write(&'a Update),
}

impl CoreSessionClient {
    pub async fn fleet(
        &self,
        session: &SessionToken,
        sync: FleetSync<'_>,
    ) -> Result<Fleet, FleetError> {
        let answer = match sync {
            FleetSync::Read => self.get(PATH, Some(session), "read fleet settings").await,
            FleetSync::Write(change) => {
                self.post(PATH, change, Some(session), "save fleet settings")
                    .await
            }
        };
        answer.map_err(FleetError::from)
    }
}

impl CoreMachineClient {
    pub async fn fleet(&self) -> Result<Fleet, NetworkError> {
        let action = "read fleet settings";
        let request = self.signed(
            self.core.http.get(self.core.url(PATH)),
            "GET",
            PATH,
            b"",
            action,
        )?;
        CoreSessionClient::read(CoreSessionClient::send(request, action).await?, action).await
    }
}

impl std::fmt::Debug for Preferences {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preferences")
            .field("count", &self.0.len())
            .finish()
    }
}
