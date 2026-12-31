pub use artisan_api::ModelAxis as Axis;
use artisan_api::{EngineConfig, EngineId, Model};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TooltipPlacement {
    Above,
    Beside,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TooltipContent {
    pub anchor: String,
    pub advisory: Option<String>,
    pub text: String,
    pub placement: TooltipPlacement,
}

#[derive(Debug, Default)]
pub struct PickerTooltip {
    pending: Option<(TooltipContent, web_time::Instant)>,
    visible: bool,
    revision: u64,
}

impl PickerTooltip {
    pub fn begin(&mut self, content: TooltipContent, now: web_time::Instant) {
        self.pending = Some((content, now + std::time::Duration::from_millis(500)));
        self.visible = false;
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn clear(&mut self) {
        if self.pending.take().is_some() {
            self.visible = false;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn clear_for(&mut self, anchor: &str) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(content, _)| content.anchor == anchor)
        {
            self.clear();
        }
    }

    pub fn deadline(&self) -> Option<web_time::Instant> {
        self.pending
            .as_ref()
            .filter(|_| !self.visible)
            .map(|(_, deadline)| *deadline)
    }

    pub fn show_due(&mut self, now: web_time::Instant) -> bool {
        if !self.visible
            && self
                .pending
                .as_ref()
                .is_some_and(|(_, deadline)| now >= *deadline)
        {
            self.visible = true;
            self.revision = self.revision.wrapping_add(1);
            return true;
        }
        false
    }

    pub fn shown(&self) -> Option<&TooltipContent> {
        self.pending
            .as_ref()
            .filter(|_| self.visible)
            .map(|(content, _)| content)
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
}

fn reasoning_order(choice: &artisan_api::ModelChoice) -> u8 {
    use artisan_api::{ChoiceSemantic, ThinkingLevel};
    match choice.semantic {
        ChoiceSemantic::Special if choice.id == "persistent" => 1,
        ChoiceSemantic::Special => 2,
        ChoiceSemantic::Intensity(ThinkingLevel::Max) => 3,
        ChoiceSemantic::Default
        | ChoiceSemantic::Intensity(_)
        | ChoiceSemantic::Native
        | ChoiceSemantic::Activation(_)
        | ChoiceSemantic::Speed(_) => 0,
    }
}

#[derive(Debug)]
pub struct AxisOption {
    pub label: String,
    pub special: bool,
    pub description: Option<String>,
    pub advisory: Option<String>,
    pub selected: bool,
    pub apply: EngineConfig,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelRow {
    Engine(EngineId),
    Gate(EngineId),
    Gap(EngineId),
    Group {
        engine: EngineId,
        name: String,
        open: bool,
    },
    Model {
        engine: EngineId,
        id: String,
        index: usize,
    },
}

impl ModelRow {
    #[must_use]
    pub(crate) const fn engine(&self) -> EngineId {
        match self {
            Self::Engine(engine)
            | Self::Gate(engine)
            | Self::Gap(engine)
            | Self::Group { engine, .. }
            | Self::Model { engine, .. } => *engine,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate<'a> {
    NotInstalled,
    Installing { version: &'a str },
    InstallFailed,
    SignIn,
    SignInFailed,
    SigningIn,
    Checking,
    DiscoveringModels,
    DiscoveryRetrying,
    NoModels,
}

impl Gate<'_> {
    #[must_use]
    pub(crate) fn message(self, engine: EngineId) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Self::NotInstalled => "Install this engine to see its models.",
            Self::Installing { version } => {
                return Cow::Owned(format!("Installing {} {version}", engine.display_name()));
            }
            Self::InstallFailed => "Installation didn’t finish. You can try again.",
            Self::SignIn => "Sign in to see your models.",
            Self::SignInFailed => "We couldn’t sign you in. Please try again.",
            Self::SigningIn => "Signing you in…",
            Self::Checking => "Checking if you’re signed in…",
            Self::DiscoveringModels => "Loading models…",
            Self::DiscoveryRetrying => "We couldn’t load the models. We’ll try again shortly.",
            Self::NoModels => "No models are available yet.",
        })
    }

    #[must_use]
    pub(crate) const fn spins(self) -> bool {
        matches!(self, Self::Installing { .. })
    }

    #[must_use]
    pub(crate) const fn offers_settings(self) -> bool {
        match self {
            Self::NotInstalled
            | Self::InstallFailed
            | Self::SignIn
            | Self::SignInFailed
            | Self::DiscoveryRetrying
            | Self::NoModels => true,
            Self::Installing { .. }
            | Self::SigningIn
            | Self::Checking
            | Self::DiscoveringModels => false,
        }
    }
}

#[must_use]
pub(crate) fn gate(status: &artisan_api::EngineStatus) -> Option<Gate<'_>> {
    use artisan_api::{DiscoveryState, InstallState, SignInState};
    match &status.install {
        InstallState::Installed { .. } => {}
        InstallState::Absent => return Some(Gate::NotInstalled),
        InstallState::Downloading { version, .. } | InstallState::Verifying { version } => {
            return Some(Gate::Installing { version });
        }
        InstallState::Failed { .. } => return Some(Gate::InstallFailed),
    }
    match &status.sign_in {
        SignInState::SignedOut
            if status.engine == EngineId::OpenCode && !status.models.is_empty() =>
        {
            None
        }
        SignInState::SignedOut => Some(Gate::SignIn),
        SignInState::Failed { .. } => Some(Gate::SignInFailed),
        SignInState::LoggingIn { .. } => Some(Gate::SigningIn),
        SignInState::Unknown if status.models.is_empty() => Some(Gate::Checking),
        SignInState::SignedIn { .. } if status.models.is_empty() => match status.discovery {
            DiscoveryState::Unknown | DiscoveryState::Refreshing { .. } => {
                Some(Gate::DiscoveringModels)
            }
            DiscoveryState::Unavailable { .. } | DiscoveryState::Stale { .. } => {
                Some(Gate::DiscoveryRetrying)
            }
            DiscoveryState::Fresh { .. } => Some(Gate::NoModels),
        },
        SignInState::Unknown | SignInState::SignedIn { .. } => None,
    }
}

fn engine_enabled(host: &editor_core::HostData, engine: EngineId) -> bool {
    let key = engine.enabled_setting();
    artisan_api::switch_decl(key).switch(host.setting(key)).on()
}

#[must_use]
pub(crate) fn available_engine(
    host: &editor_core::HostData,
    engine: EngineId,
) -> Option<&artisan_api::EngineStatus> {
    host.engines
        .get(&engine)
        .filter(|status| engine_enabled(host, engine) && gate(status).is_none())
}

#[must_use]
pub(crate) fn configured_model<'a>(
    host: &'a editor_core::HostData,
    config: &EngineConfig,
) -> Option<&'a Model> {
    let id = config.model.as_ref()?;
    host.engines
        .get(&config.engine)?
        .models
        .iter()
        .find(|model| &model.id == id)
}

#[must_use]
pub(crate) fn offered_engines(host: &editor_core::HostData) -> Vec<&artisan_api::EngineStatus> {
    host.engines
        .values()
        .filter(|status| engine_enabled(host, status.engine))
        .collect()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Model,
    Project,
    Host,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisKey {
    Home,
    End,
    Up,
    Down,
    Accept,
    Dismiss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisKeyResult {
    Moved,
    Choose(usize),
    Dismiss,
    Ignored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisCursor {
    Pointer(usize),
    Keys(usize),
}
impl AxisCursor {
    fn index(self) -> usize {
        match self {
            Self::Pointer(index) | Self::Keys(index) => index,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct PickerState {
    show_all_models: bool,
    pub hide_bad_model_options: bool,
    pub(crate) customizations: Vec<artisan_api::ModelCustomization>,
    pub menu: Option<Menu>,
    pub(crate) open_serial: u64,
    pub(crate) axis: Option<Axis>,
    pub axis_cursor: Option<AxisCursor>,
    pub(crate) models: Vec<ModelRow>,
    pub(crate) projects: Vec<artisan_api::ProjectId>,
    pub(crate) project_edges: editor_ui::scroll_edge::ScrollEdges,
    pub(crate) model_edges: editor_ui::scroll_edge::ScrollEdges,
    groups: editor_core::OpenModelGroups,
}

impl std::fmt::Debug for PickerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PickerState")
            .field("menu", &self.menu)
            .field("open_serial", &self.open_serial)
            .field("axis", &self.axis)
            .field("models", &self.models.len())
            .field("projects", &self.projects.len())
            .finish_non_exhaustive()
    }
}
impl PickerState {
    pub(crate) fn refresh_settings(
        &mut self,
        core: &editor_core::Core,
        host: &editor_core::HostData,
    ) {
        let preferences = core.settings().preferences();
        self.show_all_models = preferences.show_all_models.on();
        self.hide_bad_model_options = preferences.hide_bad_model_options.on();
        if &self.groups != core.model_groups() {
            self.groups.clone_from(core.model_groups());
        }
        let customizations = host.settings.model_customizations();
        if self.customizations != customizations {
            self.customizations.clear();
            self.customizations.extend_from_slice(customizations);
        }
    }

    pub(crate) fn for_target(core: &editor_core::Core, host: &editor_core::HostId) -> Self {
        let mut picker = Self::default();
        if let Some(host) = core.host(host) {
            picker.refresh_settings(core, host);
        }
        picker
    }

    pub fn axis_options(
        &self,
        axis: Axis,
        config: &EngineConfig,
        model: Option<&Model>,
    ) -> Vec<AxisOption> {
        let Some(model) = model else {
            return Vec::new();
        };
        let mut effective = model.resolve_config(config, &self.customizations).effective;
        self.curate_reasoning(model, &mut effective);
        let base = effective.clone();
        effective.effort = effective.effort.or_else(|| model.default_effort.clone());
        effective.variant = effective.variant.or_else(|| model.default_variant.clone());
        effective.speed = effective.speed.or_else(|| {
            model
                .speeds
                .iter()
                .find(|speed| speed.default)
                .map(|speed| speed.id.clone())
        });
        let spec = model.specification(config.engine, &self.customizations);
        let hide = self.hide_bad_model_options;
        let mut choices = spec.visible_choices(axis, &effective, hide);
        if axis == Axis::Thinking {
            choices.extend(spec.visible_choices(Axis::Special, &effective, hide));
            choices.sort_by_key(reasoning_order);
        }
        choices
            .into_iter()
            .filter(|choice| {
                choice.semantic != artisan_api::ChoiceSemantic::Default
                    || matches!(
                        choice.binding,
                        artisan_api::ConfigBinding::Context(_)
                            | artisan_api::ConfigBinding::Compaction(_)
                    )
            })
            .map(|choice| {
                let description = if choice.hidden {
                    Some(format!(
                        "Selected option hidden by preference. {}",
                        choice.description.as_deref().unwrap_or_default()
                    ))
                } else {
                    choice.description.clone()
                };
                AxisOption {
                    label: choice.label.clone(),
                    special: axis == Axis::Thinking && reasoning_order(&choice) > 0,
                    description,
                    advisory: choice.advisory.clone(),
                    selected: choice.binding.selected(&effective),
                    apply: choice.apply(&base),
                }
            })
            .collect()
    }

    pub fn keyboard_axis_cursor(&self) -> Option<usize> {
        match self.axis_cursor {
            Some(AxisCursor::Keys(index)) => Some(index),
            _ => None,
        }
    }

    pub fn axis_key(&mut self, key: AxisKey, selected: usize, count: usize) -> AxisKeyResult {
        if count == 0 {
            return AxisKeyResult::Ignored;
        }
        let current = self
            .axis_cursor
            .map_or(selected, AxisCursor::index)
            .min(count - 1);
        let next = match key {
            AxisKey::Home => 0,
            AxisKey::End => count - 1,
            AxisKey::Up => current.saturating_sub(1),
            AxisKey::Down => (current + 1).min(count - 1),
            AxisKey::Accept => return AxisKeyResult::Choose(current),
            AxisKey::Dismiss => return AxisKeyResult::Dismiss,
        };
        self.axis_cursor = Some(AxisCursor::Keys(next));
        AxisKeyResult::Moved
    }

    pub(crate) fn refresh(&mut self, host: &editor_core::HostData, current: Option<&EngineConfig>) {
        if self.menu.is_none() {
            return;
        }
        let current_engine = current.map(|config| config.engine);
        let chosen = current.and_then(|config| config.model.as_deref());
        let mut rows = Vec::new();
        for status in offered_engines(host) {
            self.push_engine_rows(host, status, chosen, current_engine, &mut rows);
        }
        self.models = rows;
        let mut projects: Vec<_> = host
            .projects
            .values()
            .filter(|project| !project.removed && !project.id.is_scratch())
            .collect();
        let activity =
            host.threads
                .values()
                .fold(std::collections::HashMap::new(), |mut activity, thread| {
                    let at = thread.activity_at.max(thread.created_at);
                    activity
                        .entry(&thread.project_id)
                        .and_modify(|latest: &mut i64| *latest = (*latest).max(at))
                        .or_insert(at);
                    activity
                });
        projects.sort_by(|a, b| {
            let recent = |project: &artisan_api::Project| {
                activity
                    .get(&project.id)
                    .copied()
                    .unwrap_or_default()
                    .max(project.created_at)
            };
            recent(b)
                .cmp(&recent(a))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        self.projects = projects
            .into_iter()
            .map(|project| project.id.clone())
            .collect();
    }
    pub(crate) fn toggle_group(&mut self, engine: EngineId, name: String, open: bool) {
        self.groups.entry(engine).or_default().insert(name, !open);
    }
    pub(crate) fn curated_config(
        &self,
        host: &editor_core::HostData,
        mut config: EngineConfig,
    ) -> EngineConfig {
        if let Some(id) = config.model.as_deref()
            && let Some(status) = host.engines.get(&config.engine)
            && let Some(model) = status.models.iter().find(|model| model.id == id)
        {
            let selected = if self.show_all_models {
                model
            } else {
                super::model_line::curated_model(config.engine, &status.models, id).unwrap_or(model)
            };
            if selected.id != id {
                config.model = Some(selected.id.clone());
                config = selected
                    .resolve_config(&config, &self.customizations)
                    .effective;
            }
            self.curate_reasoning(selected, &mut config);
        }
        config
    }

    fn curate_reasoning(&self, model: &Model, config: &mut EngineConfig) {
        if self.hide_bad_model_options
            && matches!(config.engine, EngineId::Claude | EngineId::Codex)
        {
            model.curate_reasoning(config, &self.customizations);
        }
    }

    pub(crate) fn model_config(
        &self,
        host: &editor_core::HostData,
        current: Option<EngineConfig>,
        engine: EngineId,
        id: &str,
    ) -> Option<EngineConfig> {
        let status = available_engine(host, engine)?;
        let model = status.models.iter().find(|model| model.id == id)?;
        let preference = current.clone();
        let current = current.filter(|config| config.engine == engine);
        let saved = host.settings.saved_model_config(engine, id).cloned();
        let carry = saved.is_none()
            && preference.as_ref().is_some_and(|config| {
                config.model.as_deref() != Some(id) || config.engine != engine
            });
        let mut config = match current {
            Some(config) if config.model.as_deref() == Some(id) => config,
            current => saved.unwrap_or_else(|| {
                let mut config = current.unwrap_or_else(|| EngineConfig::new(engine));
                config.model = Some(id.to_owned());
                config.effort = None;
                config.speed = None;
                config.variant = None;
                config
            }),
        };
        let customizations = host.settings.model_customizations();
        if carry && let Some(preference) = &preference {
            config = model.carry_thinking_preference(preference, &config, customizations);
        }
        config = model.resolve_config(&config, customizations).effective;
        self.curate_reasoning(model, &mut config);
        Some(config)
    }
    pub(crate) fn pane_config(
        &self,
        host: &editor_core::HostData,
        current: Option<EngineConfig>,
    ) -> Option<EngineConfig> {
        let engine = current.as_ref()?.engine;
        if !engine_enabled(host, engine) {
            return None;
        }
        let id = current
            .as_ref()
            .and_then(|config| config.model.as_deref())
            .map(str::to_owned)
            .or_else(|| {
                self.models.iter().find_map(|row| match row {
                    ModelRow::Model {
                        engine: row_engine,
                        id,
                        ..
                    } if *row_engine == engine => Some(id.clone()),
                    ModelRow::Engine(_)
                    | ModelRow::Gate(_)
                    | ModelRow::Gap(_)
                    | ModelRow::Group { .. }
                    | ModelRow::Model { .. } => None,
                })
            })?;
        self.model_config(host, current, engine, &id)
    }

    fn push_engine_rows(
        &self,
        host: &editor_core::HostData,
        status: &artisan_api::EngineStatus,
        chosen: Option<&str>,
        current_engine: Option<EngineId>,
        rows: &mut Vec<ModelRow>,
    ) {
        let engine = status.engine;
        if gate(status).is_some_and(|state| state.offers_settings() || status.models.is_empty()) {
            rows.push(ModelRow::Engine(engine));
            rows.push(ModelRow::Gate(engine));
            return;
        }
        let chosen = chosen.filter(|_| current_engine == Some(engine));
        let models: Vec<_> =
            super::model_line::visible_models(engine, &status.models, self.show_all_models)
                .into_iter()
                .map(|index| (index, &status.models[index]))
                .collect();
        if models.iter().all(|(_, model)| model.group.is_none()) {
            rows.push(ModelRow::Engine(engine));
            rows.extend(sectioned(engine, &models));
            return;
        }
        let mut groups: Vec<(&str, Vec<(usize, &Model)>)> = Vec::new();
        for (index, model) in models {
            let name = model.group.as_deref().unwrap_or_default();
            match groups.iter_mut().find(|(group, _)| *group == name) {
                Some((_, members)) => members.push((index, model)),
                None => groups.push((name, vec![(index, model)])),
            }
        }
        let selected = groups.iter().position(|(_, members)| {
            members
                .iter()
                .any(|(_, model)| chosen == Some(model.id.as_str()))
        });
        for (position, (name, members)) in groups.into_iter().enumerate() {
            let open = self
                .groups
                .get(&engine)
                .and_then(|groups| groups.get(name))
                .copied()
                .or_else(|| host.settings.model_group_open(engine, name))
                .unwrap_or_else(|| selected.unwrap_or(0) == position);
            rows.push(ModelRow::Group {
                engine,
                name: name.to_owned(),
                open,
            });
            if open {
                rows.extend(members.into_iter().map(|(index, model)| ModelRow::Model {
                    engine,
                    id: model.id.clone(),
                    index,
                }));
            }
        }
    }
}

fn sectioned(engine: EngineId, models: &[(usize, &Model)]) -> Vec<ModelRow> {
    let mut rows = Vec::with_capacity(models.len());
    let mut section = None;
    for (index, model) in models {
        let here = model.section.as_deref();
        if section.is_some_and(|previous| previous != here) {
            rows.push(ModelRow::Gap(engine));
        }
        section = Some(here);
        rows.push(ModelRow::Model {
            engine,
            id: model.id.clone(),
            index: *index,
        });
    }
    rows
}

#[cfg(test)]
#[path = "../../tests/composer/picker.rs"]
mod tests;
