use super::{CoreMachineClient, CoreSessionClient, NetworkError, SessionToken};
use artisan_api::{EngineConfig, EngineId, SettingOwner};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const PATH: &str = "/v1/config/fleet";
pub const DEFAULT_ENGINE: &str = "default_engine_config";
pub const PROMPT: &str = "global_prompt";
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

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Fleet {
    pub revision: u64,
    pub preferences: Preferences,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Update {
    pub initialize: bool,
    pub preferences: Preferences,
}

impl Preferences {
    pub fn record(&mut self, key: &str, value: &Value) {
        if owner(key, value).is_some() {
            self.0.insert(key.to_owned(), value.to_string());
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
        let mut map = self
            .values(SettingOwner::Forge)
            .find_map(|(name, value)| match value {
                Value::Object(entries) if name == key => Some(entries),
                _ => None,
            })
            .unwrap_or_else(serde_json::Map::new);
        edit(&mut map);
        self.record(key, &Value::Object(map));
    }

    pub fn matches(&self, key: &str, value: &Value) -> bool {
        self.0
            .get(key)
            .is_some_and(|encoded| *encoded == value.to_string())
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
        self.0
            .iter()
            .filter_map(move |(key, encoded)| match serde_json::from_str(encoded) {
                Ok(value) if owner(key, &value) == Some(target) => Some((key.as_str(), value)),
                Ok(_) => None,
                Err(error) => {
                    tracing::warn!(%key,%error,"invalid fleet preference");
                    None
                }
            })
    }

    #[must_use]
    pub fn selected(&self, engine: EngineId) -> bool {
        self.0
            .get(engine.enabled_setting())
            .is_some_and(|s| s == "true")
    }
}

fn owner(key: &str, value: &Value) -> Option<SettingOwner> {
    let valid = match key {
        DEFAULT_ENGINE => EngineConfig::deserialize(value).is_ok(),
        PROMPT => value.is_string(),
        artisan_api::MODEL_CONFIGS_KEY | artisan_api::HARNESS_CONFIGS_KEY => {
            BTreeMap::<String, EngineConfig>::deserialize(value).is_ok()
        }
        artisan_api::MODEL_GROUPS_KEY => {
            BTreeMap::<String, BTreeMap<String, bool>>::deserialize(value).is_ok()
        }
        _ => {
            let decl = artisan_api::setting_decl(key)?;
            return (!decl.needs_approval && decl.check(value).is_ok()).then_some(decl.owner);
        }
    };
    valid.then_some(SettingOwner::Forge)
}

impl CoreSessionClient {
    pub async fn fleet(
        &self,
        session: &SessionToken,
        update: Option<&Update>,
    ) -> Result<Fleet, NetworkError> {
        match update {
            None => self.get(PATH, Some(session), "read fleet settings").await,
            Some(change) => {
                self.post(PATH, change, Some(session), "save fleet settings")
                    .await
            }
        }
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
