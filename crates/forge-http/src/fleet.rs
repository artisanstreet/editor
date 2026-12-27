use artisan_account::{
    CoreMachineClient,
    network::fleet::{ENDPOINTS, Fleet, PROMPT, SKILLS, portable},
};
use artisan_api::SettingOwner;
use artisan_api::{McpMutation, McpServer, SkillOrigin};
use forge_runs::Hub;
use std::collections::BTreeMap;

#[derive(Debug, thiserror::Error)]
pub(super) enum ApplyError {
    #[error("read the skill catalog for fleet setup")]
    Catalog(#[source] Box<forge_runs::SkillCatalogError>),
    #[error("apply fleet settings for skill {id}")]
    Skill {
        id: String,
        #[source]
        source: Box<forge_runs::SetSkillEnabledError>,
    },
    #[error("decode MCP servers before fleet setup")]
    Servers(#[source] serde_json::Error),
    #[error("apply fleet MCP endpoint {name}")]
    Endpoint {
        name: String,
        #[source]
        source: forge_store::MutateMcpError,
    },
    #[error("read {key} before applying fleet settings")]
    Read {
        key: String,
        #[source]
        source: forge_store::ReadSettingError,
    },
    #[error("write fleet setting {key}")]
    Write {
        key: String,
        #[source]
        source: forge_store::SetSettingError,
    },
    #[error("read the global instructions and their revision")]
    Snapshot(#[source] forge_store::ReadPromptError),
    #[error("apply fleet instructions")]
    Prompt(#[source] Box<forge_runs::SaveGlobalPromptError>),
}

async fn apply_servers(
    hub: &Hub,
    endpoints: BTreeMap<String, Option<McpServer>>,
) -> Result<(), ApplyError> {
    let mut local: Vec<McpServer> =
        match hub
            .store()
            .setting("mcp_servers")
            .await
            .map_err(|source| ApplyError::Read {
                key: "mcp_servers".into(),
                source,
            })? {
            Some(value) => serde_json::from_value(value).map_err(ApplyError::Servers)?,
            None => Vec::new(),
        };
    if !local.is_sorted_by(|left, right| left.name <= right.name) {
        local.sort_by(|left, right| left.name.cmp(&right.name));
    }
    let mut local = local.into_iter().peekable();
    for (name, desired) in endpoints {
        while local.next_if(|server| server.name < name).is_some() {}
        let previous = local.next_if(|server| server.name == name);
        if previous == desired || previous.as_ref().is_some_and(|s| !portable(s)) {
            continue;
        }
        let mutation = match desired {
            Some(server) => McpMutation::Upsert { previous, server },
            None => McpMutation::Remove {
                previous: previous
                    .expect("invariant: removing an endpoint that differs from absent"),
            },
        };
        hub.mcp()
            .mutate(mutation)
            .await
            .map_err(|source| ApplyError::Endpoint { name, source })?;
    }
    Ok(())
}

async fn apply_skills(hub: &Hub, states: &BTreeMap<String, bool>) -> Result<(), ApplyError> {
    let catalog = hub
        .extensions()
        .skill_catalog()
        .await
        .map_err(|source| ApplyError::Catalog(Box::new(source)))?;
    for skill in catalog {
        if skill.origin != SkillOrigin::Discovered
            && let Some(&enabled) = states.get(&skill.id)
            && enabled != skill.enabled
        {
            hub.extensions()
                .switch_skill(&skill.id, enabled)
                .await
                .map_err(|source| ApplyError::Skill {
                    id: skill.id,
                    source: Box::new(source),
                })?;
        }
    }
    Ok(())
}

async fn apply_setting(
    store: &forge_store::Store,
    key: &str,
    value: serde_json::Value,
) -> Result<(), ApplyError> {
    if store
        .setting(key)
        .await
        .map_err(|source| ApplyError::Read {
            key: key.into(),
            source,
        })?
        .as_ref()
        == Some(&value)
    {
        return Ok(());
    }
    store
        .set_setting(key.into(), value)
        .await
        .map_err(|source| ApplyError::Write {
            key: key.into(),
            source,
        })?;
    Ok(())
}

async fn apply_switches(
    store: &forge_store::Store,
    switches: Vec<(&str, serde_json::Value)>,
) -> Result<(), ApplyError> {
    let keys = switches.iter().map(|(key, _)| *key).collect::<Vec<_>>();
    match store.settings(&keys).await {
        Ok(previous) => {
            let changes = switches
                .iter()
                .filter(|(key, value)| previous.get(*key) != Some(value))
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect();
            match store.set_settings(changes).await {
                Ok(()) => return Ok(()),
                Err(error) => {
                    tracing::warn!(
                        count = keys.len(),
                        %error,
                        "retrying fleet switch writes individually"
                    );
                }
            }
        }
        Err(error) => {
            tracing::warn!(
                count = keys.len(),
                %error,
                "retrying fleet switch reads individually"
            );
        }
    }
    for (key, value) in switches {
        apply_setting(store, key, value).await?;
    }
    Ok(())
}

async fn apply(hub: &Hub, fleet: &Fleet) -> Result<(), ApplyError> {
    let store = hub.store();
    let mut settings = fleet.preferences.values(SettingOwner::Forge).peekable();
    while let Some((key, value)) = settings.next() {
        if matches!(key, SKILLS | ENDPOINTS)
            && value.as_object().is_some_and(serde_json::Map::is_empty)
        {
            continue;
        }
        if key == SKILLS {
            apply_skills(
                hub,
                &serde_json::from_value(value).expect("invariant: fleet skill settings validated"),
            )
            .await?;
            continue;
        }
        if key == ENDPOINTS {
            apply_servers(
                hub,
                serde_json::from_value(value)
                    .expect("invariant: fleet endpoint settings validated"),
            )
            .await?;
            continue;
        }
        if key == PROMPT {
            let current = store
                .prompt_snapshot()
                .await
                .map_err(ApplyError::Snapshot)?;
            let serde_json::Value::String(text) = value else {
                unreachable!("invariant: fleet instructions were validated as text");
            };
            if current.text.as_ref() != Some(&text) {
                hub.extensions()
                    .save_global_prompt(artisan_api::SavePrompt {
                        base_version: current.version,
                        text,
                    })
                    .await
                    .map_err(|source| ApplyError::Prompt(Box::new(source)))?;
            }
            continue;
        }
        if value.is_boolean() && settings.peek().is_some_and(|(_, value)| value.is_boolean()) {
            let mut switches = vec![(key, value)];
            while let Some(change) = settings.next_if(|(_, value)| value.is_boolean()) {
                switches.push(change);
            }
            apply_switches(store, switches).await?;
        } else {
            apply_setting(store, key, value).await?;
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub(super) enum FleetError {
    #[error("load the account's first settings")]
    Load(#[source] artisan_account::network::NetworkError),
    #[error("apply the account's first settings at revision {revision}")]
    Apply {
        revision: u64,
        #[source]
        source: ApplyError,
    },
}

pub(super) async fn reconcile(
    hub: &Hub,
    client: &CoreMachineClient,
    revision: &mut Option<u64>,
) -> Result<(), FleetError> {
    let fleet = client.fleet().await.map_err(FleetError::Load)?;
    if *revision != Some(fleet.revision) {
        apply(hub, &fleet)
            .await
            .map_err(|source| FleetError::Apply {
                revision: fleet.revision,
                source,
            })?;
        *revision = Some(fleet.revision);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/fleet.rs"]
mod tests;
