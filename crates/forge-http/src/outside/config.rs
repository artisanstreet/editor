use artisan_api::{EngineConfig, EngineId, EngineStatus, InstallState, Model};
use forge_runs::Refused;

#[derive(Debug, Default)]
pub(crate) struct Wanted {
    pub(crate) harness: Option<EngineId>,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct Saved {
    pub(crate) default: Option<EngineConfig>,
    pub(crate) by_harness: std::collections::BTreeMap<String, EngineConfig>,
}

pub(crate) fn ready(engine: &EngineStatus) -> bool {
    matches!(engine.install, InstallState::Installed { .. })
}

fn named<'a>(engine: &'a EngineStatus, wanted: &str) -> Option<&'a Model> {
    engine
        .models
        .iter()
        .find(|model| model.id == wanted)
        .or_else(|| {
            engine
                .models
                .iter()
                .find(|model| model.name.eq_ignore_ascii_case(wanted))
        })
}

fn installed(engines: &[EngineStatus], harness: EngineId) -> Result<&EngineStatus, Refused> {
    engines
        .iter()
        .find(|engine| engine.engine == harness && ready(engine))
        .ok_or_else(|| Refused(format!("{harness} isn't installed on that computer.")))
}

fn fresh(engine: &EngineStatus, model: Option<String>, saved: &Saved) -> EngineConfig {
    let mut config = EngineConfig::new(engine.engine);
    config.model = model;
    if let Some(default) = &saved.default {
        config.permissions = default.permissions;
    }
    config
}

fn of_harness(engine: &EngineStatus, saved: &Saved) -> EngineConfig {
    saved
        .default
        .as_ref()
        .filter(|config| config.engine == engine.engine)
        .or_else(|| saved.by_harness.get(engine.engine.as_str()))
        .cloned()
        .unwrap_or_else(|| fresh(engine, engine.default_model.clone(), saved))
}

fn with_model(engine: &EngineStatus, model: &Model, saved: &Saved) -> EngineConfig {
    let kept = of_harness(engine, saved);
    if kept.model.as_deref() == Some(model.id.as_str()) {
        kept
    } else {
        fresh(engine, Some(model.id.clone()), saved)
    }
}

pub(crate) fn choose(
    wanted: Wanted,
    saved: &Saved,
    engines: &[EngineStatus],
) -> Result<EngineConfig, Refused> {
    let mut config = match (wanted.harness, wanted.model) {
        (None, None) => match &saved.default {
            Some(default) => default.clone(),
            None => engines
                .iter()
                .find(|engine| ready(engine))
                .map(|engine| of_harness(engine, saved))
                .ok_or_else(|| Refused("No harness is installed on that computer.".to_owned()))?,
        },
        (Some(harness), None) => of_harness(installed(engines, harness)?, saved),
        (Some(harness), Some(model)) => {
            let engine = installed(engines, harness)?;
            let found = named(engine, &model).ok_or_else(|| {
                Refused(format!(
                    "{harness} has no model {model} on that computer; list_models shows them."
                ))
            })?;
            with_model(engine, found, saved)
        }
        (None, Some(model)) => {
            let usual = saved.default.as_ref().map(|config| config.engine);
            let mut offering: Vec<_> = engines
                .iter()
                .filter(|engine| ready(engine))
                .filter_map(|engine| named(engine, &model).map(|found| (engine, found)))
                .collect();
            offering.sort_by_key(|(engine, _)| Some(engine.engine) != usual);
            let (engine, found) = offering.first().ok_or_else(|| {
                Refused(format!(
                    "No harness on that computer has a model {model}; list_models shows them."
                ))
            })?;
            with_model(engine, found, saved)
        }
    };
    if let Some(effort) = wanted.effort {
        let efforts = engines
            .iter()
            .find(|engine| engine.engine == config.engine)
            .zip(config.model.as_deref())
            .and_then(|(engine, model)| named(engine, model))
            .map_or(&[][..], |model| &model.efforts);
        if !efforts.contains(&effort) {
            return Err(Refused(if efforts.is_empty() {
                "That model has no effort setting; leave effort out.".to_owned()
            } else {
                format!("effort is one of {} for that model.", efforts.join(", "))
            }));
        }
        config.effort = Some(effort);
    }
    Ok(config)
}

#[cfg(test)]
#[path = "../../tests/outside/config.rs"]
mod tests;
