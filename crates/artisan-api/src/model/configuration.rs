use super::{
    ChoiceSemantic, ConfigBinding, EngineConfig, EngineId, ModelAxis, ModelChoice, ModelControl,
    ModelSpecification, ResolutionChange, ResolvedModelConfig, ThinkingLevel,
};

fn excluded_reasoning(engine: EngineId, model: &str, id: &str, semantic: &ChoiceSemantic) -> bool {
    let opus = engine == EngineId::Claude && model.split('[').next() == Some("claude-opus-5-5");
    matches!(engine, EngineId::Claude | EngineId::Codex)
        && (id == "ultra"
            || matches!(semantic, ChoiceSemantic::Intensity(ThinkingLevel::Max))
            || (opus
                && matches!(
                    semantic,
                    ChoiceSemantic::Intensity(ThinkingLevel::Light | ThinkingLevel::ExtraHigh)
                )))
}

impl super::Model {
    pub fn curate_reasoning(
        &self,
        config: &mut EngineConfig,
        customizations: &[super::ModelCustomization],
    ) {
        for binding in [
            ConfigBinding::Effort(
                config
                    .effort
                    .clone()
                    .or_else(|| self.default_effort.clone()),
            ),
            ConfigBinding::Variant(
                config
                    .variant
                    .clone()
                    .or_else(|| self.default_variant.clone()),
            ),
        ] {
            let (ConfigBinding::Effort(Some(id)) | ConfigBinding::Variant(Some(id))) = &binding
            else {
                continue;
            };
            let semantic = super::reasoning_semantic(config.engine, id);
            if customizations.is_empty()
                && !excluded_reasoning(config.engine, &self.id, id, &semantic)
            {
                continue;
            }
            let spec = self.specification(config.engine, customizations);
            let Some(selected) = spec
                .controls
                .iter()
                .flat_map(|control| &control.choices)
                .find(|choice| choice.binding == binding && spec.excluded_by_curation(choice))
            else {
                continue;
            };
            let limit = if let ChoiceSemantic::Intensity(level) = selected.semantic {
                level
            } else {
                ThinkingLevel::Max
            };
            let replacement = spec
                .visible_choices(ModelAxis::Thinking, config, true)
                .into_iter()
                .filter_map(|choice| {
                    let ChoiceSemantic::Intensity(level) = choice.semantic else {
                        return None;
                    };
                    let same_field = matches!(
                        (&binding, &choice.binding),
                        (ConfigBinding::Effort(_), ConfigBinding::Effort(_))
                            | (ConfigBinding::Variant(_), ConfigBinding::Variant(_))
                    );
                    (same_field && !choice.hidden).then_some((level, choice))
                })
                .min_by_key(|(level, _)| (*level > limit, (*level as u8).abs_diff(limit as u8)));
            if let Some((_, choice)) = replacement {
                *config = choice.apply(config);
            } else {
                if matches!(binding, ConfigBinding::Effort(_)) {
                    config.effort = None;
                } else {
                    config.variant = None;
                }
                config.options.remove("thinking_level");
                config.options.remove("thinking_enabled");
            }
        }
    }
}

impl ModelSpecification {
    pub(super) fn push(&mut self, axis: ModelAxis, choice: ModelChoice) {
        match self
            .controls
            .iter_mut()
            .find(|control| control.axis == axis)
        {
            Some(control) => control.choices.push(choice),
            None => self.controls.push(ModelControl {
                axis,
                choices: vec![choice],
            }),
        }
    }

    fn excluded_by_curation(&self, choice: &ModelChoice) -> bool {
        choice.visibility_override != Some(false)
            && excluded_reasoning(
                self.identity.harness,
                &self.identity.native_id,
                &choice.id,
                &choice.semantic,
            )
    }

    pub fn visible_choices(
        &self,
        axis: ModelAxis,
        config: &EngineConfig,
        hide_bad: bool,
    ) -> Vec<ModelChoice> {
        let mut choices: Vec<_> = self
            .controls
            .iter()
            .find(|control| control.axis == axis)
            .into_iter()
            .flat_map(|control| &control.choices)
            .filter_map(|choice| {
                if hide_bad && self.excluded_by_curation(choice) {
                    return None;
                }
                let hidden = choice.visibility_override == Some(true);
                if hidden && !choice.binding.selected(config) {
                    None
                } else {
                    let mut choice = choice.clone();
                    choice.hidden = hidden;
                    Some(choice)
                }
            })
            .collect();
        let mut preferred = std::collections::BTreeMap::new();
        for choice in &choices {
            if let ChoiceSemantic::Intensity(level) = choice.semantic {
                if choice.binding.selected(config) {
                    preferred.insert(level, choice.id.clone());
                } else {
                    preferred.entry(level).or_insert_with(|| choice.id.clone());
                }
            }
        }
        choices.retain(|choice| match choice.semantic {
            ChoiceSemantic::Intensity(level) => preferred.get(&level) == Some(&choice.id),
            ChoiceSemantic::Default
            | ChoiceSemantic::Activation(_)
            | ChoiceSemantic::Special
            | ChoiceSemantic::Speed(_)
            | ChoiceSemantic::Native => true,
        });
        if choices
            .iter()
            .all(|choice| choice.semantic == ChoiceSemantic::Default)
            && matches!(
                axis,
                ModelAxis::Thinking
                    | ModelAxis::Activation
                    | ModelAxis::Special
                    | ModelAxis::Variant
                    | ModelAxis::Speed
            )
        {
            Vec::new()
        } else {
            choices
        }
    }

    pub fn resolve(&self, requested: &EngineConfig) -> ResolvedModelConfig {
        let mut effective = requested.clone();
        let mut changes = Vec::new();
        for (axis, value, fallback) in [
            (
                ModelAxis::Thinking,
                requested.effort.clone(),
                ConfigBinding::Effort(None),
            ),
            (
                ModelAxis::Variant,
                requested.variant.clone(),
                ConfigBinding::Variant(None),
            ),
            (
                ModelAxis::Speed,
                requested.speed.clone(),
                ConfigBinding::Speed(None),
            ),
        ] {
            if let Some(value) = value {
                let offered = self
                    .controls
                    .iter()
                    .flat_map(|control| &control.choices)
                    .any(|choice| match (&choice.binding, &fallback) {
                        (ConfigBinding::Effort(Some(id)), ConfigBinding::Effort(_))
                        | (ConfigBinding::Variant(Some(id)), ConfigBinding::Variant(_))
                        | (ConfigBinding::Speed(Some(id)), ConfigBinding::Speed(_)) => id == &value,
                        _ => false,
                    });
                if !offered {
                    effective = fallback.apply(&effective);
                    changes.push(ResolutionChange {
                        axis,
                        requested: value,
                        reason: "No longer advertised; using the engine default.".into(),
                    });
                }
            }
        }
        for (axis, key, value) in [
            (
                ModelAxis::Context,
                "context_window",
                requested.context_window_override(),
            ),
            (
                ModelAxis::Compaction,
                requested.compaction_window_key(),
                requested.compaction_window_override(),
            ),
        ] {
            if requested.options.contains_key(key) {
                let offered = value.is_some()
                    && self
                        .controls
                        .iter()
                        .find(|control| control.axis == axis)
                        .is_some_and(|control| {
                            control
                                .choices
                                .iter()
                                .any(|choice| choice.binding.selected(requested))
                        });
                if !offered {
                    effective.options.remove(key);
                    if axis == ModelAxis::Compaction {
                        effective.options.remove(EngineConfig::LEGACY_COMPACTION);
                    }
                    changes.push(ResolutionChange {
                        axis,
                        requested: requested.options[key].to_string(),
                        reason: "No longer offered; using the engine default.".into(),
                    });
                }
            }
        }
        ResolvedModelConfig {
            requested: requested.clone(),
            effective,
            changes,
        }
    }
}
