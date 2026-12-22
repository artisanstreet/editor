pub use super::browser_view::PairingDialog;
#[cfg(not(target_arch = "wasm32"))]
pub use super::microphone::{KeptAction, VoiceSetup};
#[cfg(not(target_arch = "wasm32"))]
pub use super::speech_view::microphone_menu;
#[cfg(not(target_arch = "wasm32"))]
pub use super::speech_view::speech_menu;
use std::rc::Rc;

use artisan_account::network::plan::{Allowance, RelayQuota};

use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};

use super::{
    about::BuildInfo,
    controller::{Gear, Menu, OpenMenus, SettingsController},
    preferences::SettingKey,
    search::{self, Body, Detail, Hit, Page, Row, Section},
    ui::{self, Ink},
};
use editor_core::{Core, HostData, HostSwitch, Problem, Screen, SettingsPage, SettingsSection};
use editor_ui::{
    carved::{
        Carve, RADIUS_MD, Type,
        avatar::{Avatar, avatar},
        button::{Content, Tone as CarvedTone},
        glyph::Icon,
        menu::{ActionMenu, Entry, MenuItem},
    },
    kit::{ButtonTone, Space, Spaced, Tone},
    segmented_control::{Segment, SegmentedControl},
    select::{Select, SelectEntry, SelectMenu},
    switch::Switch,
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};

#[derive(Clone, Debug)]
pub enum ViewAction {
    Daemon(super::daemon::Action),
    Navigate(Screen),
    SearchChanged,
    ShowAllFound(SettingsPage, Option<std::borrow::Cow<'static, str>>),
    EngineEdited,
    EnginePresentationChanged,
    EngineAction(artisan_api::EngineId, artisan_api::EngineCommand),
    VersionMenu(artisan_api::EngineId, bool),
    Gear(Option<Gear>),
    EngineUse(artisan_api::EngineId, String),
    EngineCode(artisan_api::EngineId),
    PooledCode(artisan_api::EngineId, artisan_api::AccountId),
    AddAccount(artisan_api::EngineId),
    OpenApiKey,
    CancelApiKey,
    SaveApiKey,
    Manage(super::management::Action),
    AccountEdited,
    AccountPresentationChanged,
    AccountRequestLink,
    AccountBrowser(editor_core::account::BrowserSignIn),
    AccountFinish,
    AccountDismiss,
    AccountRefresh,
    Upgrade,
    MarketplaceAccess(bool),
    AccountSignOut,
    AccountSignOutEverywhere,
    ForgeOpen(String),
    ForgeConnect(String),
    ForgeRemove(String),
    SubagentLimit(
        editor_core::HostId,
        editor_core::HostInstance,
        artisan_api::SubagentLimit,
    ),
    SubagentMenu(bool),
    RetentionMenu(bool),
    SetRetention(editor_core::HostId, editor_core::HostInstance, Option<u32>),
    ArchiveLatest,
    ArchiveOlder,
    Unarchive(artisan_api::ThreadId),
    McpOpen(Option<artisan_api::McpServer>),
    McpRemove(artisan_api::McpServer),
    McpToggle(editor_core::HostInstance, artisan_api::McpServer, bool),
    SkillToggle(editor_core::HostInstance, String, bool),
    ReloadSkills,
    McpSave,
    McpCancel,
    McpEdited,
    McpPresentationChanged,
    ModelOptions(super::model_options::Action),
    MemoryOpen(super::memory::MemoryKey),
    MemoryForget(super::memory::MemoryKey),
    MemorySave,
    MemoryCancel,
    MemoryPresentationChanged,
    ReloadMemories,
    McpSignIn(String),
    McpCancelSignIn(String),
    McpSignOut(String),
    PairBrowser(editor_core::HostInstance),
    DismissBrowserPairing(editor_core::HostInstance),
    RemoveBrowser(editor_core::HostInstance, artisan_api::BrowserId),
    #[cfg(not(target_arch = "wasm32"))]
    DownloadSpeech(editor_speech::ModelId),
    #[cfg(not(target_arch = "wasm32"))]
    KeptSpeech(editor_speech::ModelId, KeptAction),
    OpenUrl(String),
    ToggleLicence(usize),
    ExportDiagnostics,
    DiagnosticsExported(Result<(), Problem>),
    CopyText(String),
    PromptChanged,
    PromptPresentationChanged,
    SavePrompt,
    LoadLatestPrompt,
    RetryPrompt,
    ResolvePrompt(artisan_api::ResolvePrompt),
    FontMenu(bool),
    #[cfg(not(target_arch = "wasm32"))]
    SpeechMenu(bool),
    #[cfg(not(target_arch = "wasm32"))]
    MicrophoneMenu(bool),
    #[cfg(not(target_arch = "wasm32"))]
    ChooseMicrophone(editor_speech::input::Input),
    #[cfg(not(target_arch = "wasm32"))]
    SetVoice(bool),
    SetSharing(&'static str, bool),
    #[cfg(not(target_arch = "wasm32"))]
    Speak(editor_speech::Language),
    SetFont(&'static str),
    SetDarkMode(bool),
    SetTheme(editor_core::ThemePreference),
    SetShowAllModels(bool),
    SetHideBadModelOptions(bool),
    SetCuratedModels(bool),
    SetHighContrast(bool),
    MotionMenu(bool),
    SetReducedMotion(Option<bool>),
    BrowserMenu(bool),
    SetBrowser(editor_core::Browser),
    ZoomMenu(bool),
    SetZoom(u32),
    StreamingMenu(bool),
    SetStreaming(&'static str),
    ArtworkMenu(bool),
    SetArtwork(editor_core::DisplayedArtwork),
    Desktop(super::desktops::Action),
    SetFrameRate(bool),
    SetVsync(bool),
    SetNotifications(bool),
    SetCacheWarnings(bool),
    SetRelayEnabled(bool),
    ReloadSettings,
    SetHostSetting(
        editor_core::HostId,
        editor_core::HostInstance,
        &'static str,
        bool,
    ),
    RetryHostSetting(SettingKey),
    DismissHostSetting(SettingKey),
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per settings action; splitting the match would only move arms elsewhere"
)]
pub fn dispatch(controller: &mut SettingsController, core: &mut Core, action: ViewAction) -> bool {
    if matches!(
        action,
        ViewAction::EngineEdited
            | ViewAction::AccountEdited
            | ViewAction::McpEdited
            | ViewAction::AccountBrowser(_)
            | ViewAction::OpenUrl(_)
            | ViewAction::ExportDiagnostics
            | ViewAction::CopyText(_)
    ) {
        return false;
    }
    if matches!(action, ViewAction::SearchChanged) {
        controller.search_changed(core);
        return true;
    }
    if matches!(
        action,
        ViewAction::PromptPresentationChanged
            | ViewAction::McpPresentationChanged
            | ViewAction::MemoryPresentationChanged
            | ViewAction::AccountPresentationChanged
            | ViewAction::EnginePresentationChanged
    ) {
        return true;
    }
    if matches!(action, ViewAction::PromptChanged) {
        controller.prompt.changed();
        let dirty = controller.prompt_editor.borrow().text() != controller.prompt.saved;
        let changed = controller.reported_prompt_dirty != dirty;
        controller.reported_prompt_dirty = dirty;
        return changed;
    }
    if let ViewAction::ShowAllFound(page, section) = action {
        controller.expanded.insert((page, section));
        return true;
    }
    let before = ViewSnapshot::capture(controller, core);
    match action {
        #[cfg(not(target_arch = "wasm32"))]
        ViewAction::KeptSpeech(id, action) => return controller.kept_model(id, action),
        #[cfg(not(target_arch = "wasm32"))]
        ViewAction::DownloadSpeech(id) => {
            controller.use_model(core, id);
            return true;
        }
        ViewAction::Navigate(screen) => {
            let cleared = controller.clear_search();
            core.navigate(screen);
            if cleared {
                return true;
            }
        }
        ViewAction::EngineAction(engine, action) => controller.engine_action(core, engine, action),
        ViewAction::VersionMenu(engine, open) => {
            controller.reported_menus.report(Menu::Version, open);
            if open && controller.engines.choosing_version.insert(engine) {
                controller.engine_action(core, engine, artisan_api::EngineCommand::Versions {});
            }
            if !open {
                controller.engines.choosing_version.remove(&engine);
            }
        }
        ViewAction::Gear(gear) => {
            controller.gear = match (&controller.gear, gear) {
                (Some(open), Some(next)) if *open == next => None,
                (_, next) => next,
            };
        }
        ViewAction::EngineUse(engine, version) => {
            controller.engines.choosing_version.remove(&engine);
            controller.engine_action(core, engine, artisan_api::EngineCommand::Use { version });
        }
        ViewAction::ToggleLicence(index) => {
            controller.open_licence = (controller.open_licence != Some(index)).then_some(index);
            return true;
        }
        ViewAction::DiagnosticsExported(result) => {
            controller.diagnostics_result = Some(result);
            return true;
        }
        ViewAction::OpenApiKey => controller.engines.open_api_key(),
        ViewAction::CancelApiKey => controller.engines.api_key = None,
        ViewAction::SaveApiKey => {
            if let Some(key) = controller.engines.take_api_key() {
                controller.engine_action(
                    core,
                    artisan_api::EngineId::Codex,
                    artisan_api::EngineCommand::LoginApiKey { key },
                );
            }
        }
        ViewAction::EngineCode(engine) => {
            if let Some(code) = controller.engines.login_code(engine) {
                controller.engine_action(
                    core,
                    engine,
                    artisan_api::EngineCommand::LoginCode { code },
                );
            }
        }
        ViewAction::PooledCode(engine, account) => {
            if let Some(code) = controller.engines.login_code(engine) {
                controller.engine_action(
                    core,
                    engine,
                    artisan_api::EngineCommand::AccountLoginCode { account, code },
                );
            }
        }
        ViewAction::AddAccount(engine) => {
            let command = super::engine_view::add_account_command(
                core.active_host()
                    .and_then(|host| host.engines.get(&engine)),
            );
            controller.engine_action(core, engine, command);
        }
        ViewAction::Manage(action) => {
            let wake = controller.wake_mailbox().sender();
            controller.management.act(core, action, wake);
            return true;
        }
        ViewAction::AccountRequestLink => controller.sign_in.request_link(core),
        ViewAction::AccountFinish => controller.sign_in.finish_sign_in(core),
        ViewAction::AccountDismiss => core.account_mut().dismiss_error(),
        ViewAction::AccountRefresh => core.account_mut().refresh(),
        ViewAction::Upgrade => core.account_mut().upgrade(),
        ViewAction::MarketplaceAccess(allowed) => core.account_mut().allow_marketplace(allowed),
        ViewAction::AccountSignOut => core.account_mut().sign_out(),
        ViewAction::AccountSignOutEverywhere => core.account_mut().sign_out_everywhere(),
        ViewAction::ForgeOpen(machine) => core.navigate(Screen::NewThread {
            host: editor_core::HostId(machine),
            project: None,
        }),
        ViewAction::ForgeConnect(machine) => core.connect_machine(&machine),
        ViewAction::ForgeRemove(machine) => core.account_mut().remove_machine(machine),
        ViewAction::SubagentMenu(open) => controller.reported_menus.report(Menu::Subagents, open),
        ViewAction::SubagentLimit(host, instance, limit) => controller.set_host_setting_for(
            core,
            host,
            instance,
            artisan_api::SUBAGENT_LIMIT_KEY,
            serde_json::json!(limit),
        ),
        ViewAction::RetentionMenu(open) => controller.reported_menus.report(Menu::Retention, open),
        ViewAction::SetRetention(host, instance, days) => controller.set_host_setting_for(
            core,
            host,
            instance,
            artisan_api::THREAD_RETENTION_DAYS_KEY,
            serde_json::json!(days),
        ),
        ViewAction::ArchiveLatest | ViewAction::ArchiveOlder => {
            let direction = if matches!(action, ViewAction::ArchiveLatest) {
                editor_core::ThreadPageDirection::Latest
            } else {
                editor_core::ThreadPageDirection::Older
            };
            if let Some(id) = core.active_host().map(|host| host.id.clone())
                && let Some(host) = core.host_mut(&id)
            {
                host.load_threads(true, direction);
            }
        }
        ViewAction::Unarchive(thread) => controller.unarchive(core, thread),
        ViewAction::McpOpen(server) => controller.open_mcp(server),
        ViewAction::SkillToggle(instance, skill, enabled) => {
            controller.toggle_skill(core, instance, skill, enabled);
        }
        ViewAction::ReloadSkills => {
            if let Some(host) = core
                .active_host()
                .map(|host| host.id.clone())
                .and_then(|id| core.host_mut(&id))
            {
                host.load_skill_catalog(true);
            }
        }
        ViewAction::McpToggle(instance, server, enabled) => {
            controller.toggle_mcp(core, instance, server, enabled);
        }
        ViewAction::McpRemove(server) => controller.remove_mcp(core, server),
        ViewAction::McpSave => controller.save_mcp(core),
        ViewAction::McpCancel => controller.cancel_mcp(),
        ViewAction::ModelOptions(action) => {
            return super::model_options::dispatch(controller, core, action);
        }
        ViewAction::MemoryOpen(key) => controller.open_memory(core, key),
        ViewAction::MemoryForget(key) => controller.forget_memory(core, key),
        ViewAction::MemorySave => controller.save_memory(core),
        ViewAction::MemoryCancel => controller.memory.cancel(),
        ViewAction::ReloadMemories => controller.reload_memories(core),
        ViewAction::EngineEdited
        | ViewAction::EnginePresentationChanged
        | ViewAction::AccountEdited
        | ViewAction::AccountBrowser(_)
        | ViewAction::AccountPresentationChanged
        | ViewAction::McpEdited
        | ViewAction::McpPresentationChanged
        | ViewAction::MemoryPresentationChanged
        | ViewAction::PromptChanged
        | ViewAction::PromptPresentationChanged
        | ViewAction::OpenUrl(_)
        | ViewAction::SearchChanged
        | ViewAction::ShowAllFound(..)
        | ViewAction::ExportDiagnostics
        | ViewAction::CopyText(_) => {}
        ViewAction::McpSignIn(server) => controller.sign_in_mcp(core, &server),
        ViewAction::McpCancelSignIn(server) => controller.cancel_mcp_sign_in(core, &server),
        ViewAction::McpSignOut(server) => controller.sign_out_mcp(core, server),
        ViewAction::PairBrowser(instance) => {
            if let Some(id) = super::browser_view::pairing_forge(core).map(|host| host.id.clone())
                && let Some(host) = core.host_mut_if_instance(&id, instance)
            {
                host.pair_browser();
            }
        }
        ViewAction::DismissBrowserPairing(instance) => {
            if let Some(id) = super::browser_view::pairing_forge(core).map(|host| host.id.clone())
                && let Some(host) = core.host_mut_if_instance(&id, instance)
            {
                host.dismiss_browser_pairing();
            }
        }
        ViewAction::RemoveBrowser(instance, browser) => {
            if let Some(id) =
                super::browser_view::forge_of(core, &browser).map(|host| host.id.clone())
                && let Some(host) = core.host_mut_if_instance(&id, instance)
            {
                host.remove_browser(&browser);
            }
        }
        ViewAction::SavePrompt => controller.save_prompt(core),
        ViewAction::LoadLatestPrompt => controller.load_latest_prompt(core),
        ViewAction::ResolvePrompt(resolution) => controller.resolve_prompt(core, resolution),
        ViewAction::RetryPrompt => {
            let host = core.active_host().map(|host| host.id.clone());
            if let Some(host) = host.and_then(|id| core.host_mut(&id)) {
                host.load_prompt(true);
            }
        }
        ViewAction::FontMenu(open) => controller.reported_menus.report(Menu::Font, open),
        #[cfg(not(target_arch = "wasm32"))]
        ViewAction::MicrophoneMenu(open) => controller.microphone_menu(open),
        #[cfg(not(target_arch = "wasm32"))]
        ViewAction::ChooseMicrophone(input) => {
            controller.choose_input(core, &input);
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        ViewAction::SetVoice(enabled) => {
            controller.set_editor_setting(core, "voice_enabled", enabled.into());
            return true;
        }
        ViewAction::SetSharing(key, enabled) => {
            controller.set_editor_setting(core, key, enabled.into());
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        ViewAction::SpeechMenu(open) => controller.reported_menus.report(Menu::Speech, open),
        #[cfg(not(target_arch = "wasm32"))]
        ViewAction::Speak(language) => {
            let preference = if controller.speech.predicted(core) == Some(language) {
                "auto"
            } else {
                language.code()
            };
            controller.set_editor_setting(core, "speech_language", preference.into());
            return true;
        }
        ViewAction::StreamingMenu(open) => controller.reported_menus.report(Menu::Streaming, open),
        ViewAction::ArtworkMenu(open) => controller.reported_menus.report(Menu::Artwork, open),
        ViewAction::MotionMenu(open) => controller.reported_menus.report(Menu::Motion, open),
        ViewAction::BrowserMenu(open) => controller.reported_menus.report(Menu::Browser, open),
        ViewAction::ZoomMenu(open) => controller.reported_menus.report(Menu::Zoom, open),
        ViewAction::SetFont(font) => controller.set_editor_setting(core, "font_set", font.into()),
        ViewAction::SetDarkMode(enabled) => {
            controller.set_editor_setting(core, "dark_mode", enabled.into());
        }
        ViewAction::SetShowAllModels(enabled) => {
            controller.set_editor_setting(core, artisan_api::SHOW_ALL_MODELS_KEY, enabled.into());
        }
        ViewAction::SetHideBadModelOptions(enabled) => {
            controller.set_editor_setting(
                core,
                artisan_api::HIDE_BAD_MODEL_OPTIONS_KEY,
                enabled.into(),
            );
        }
        ViewAction::SetTheme(choice) => {
            controller.set_editor_setting(core, "theme", choice.as_str().into());
        }
        ViewAction::SetCuratedModels(curated) => {
            controller.set_editor_setting(core, artisan_api::CURATED_MODELS_KEY, curated.into());
        }
        ViewAction::SetHighContrast(choice) => {
            controller.set_editor_setting(core, "high_contrast", choice.into());
        }
        ViewAction::SetReducedMotion(choice) => {
            controller.set_editor_setting(
                core,
                "reduced_motion",
                choice.map_or(serde_json::Value::Null, Into::into),
            );
        }
        ViewAction::SetBrowser(browser) => {
            let name = match browser {
                editor_core::Browser::SystemDefault => String::new(),
                editor_core::Browser::Named(name) => name,
            };
            controller.set_editor_setting(core, "browser", name.into());
        }
        ViewAction::SetZoom(percent) => {
            controller.set_editor_setting(core, artisan_api::ZOOM_KEY, percent.into());
        }
        ViewAction::SetStreaming(mode) => {
            controller.set_editor_setting(core, "streaming_mode", mode.into());
        }
        ViewAction::SetArtwork(artwork) => {
            controller.set_editor_setting(core, "displayed_artwork", artwork.key().into());
        }
        ViewAction::Desktop(action) => controller.desktop_action(core, action),
        ViewAction::SetFrameRate(enabled) => {
            controller.set_editor_setting(core, "lower_refresh_rate", enabled.into());
        }
        ViewAction::SetVsync(enabled) => {
            controller.set_editor_setting(core, "graphics_vsync", enabled.into());
        }
        ViewAction::SetNotifications(enabled) => {
            controller.set_editor_setting(core, "notifications", enabled.into());
        }
        ViewAction::SetCacheWarnings(enabled) => {
            controller.set_editor_setting(core, "cache_warnings", enabled.into());
        }
        ViewAction::SetRelayEnabled(enabled) => core.account_mut().set_relay_enabled(enabled),
        ViewAction::ReloadSettings => controller.reload_editor_settings(core),
        ViewAction::Daemon(action) => {
            super::daemon::dispatch(controller, core, action);
            return true;
        }
        ViewAction::SetHostSetting(host, instance, key, enabled) => {
            if key == artisan_api::daemon::ENABLED {
                super::daemon::set(controller, core, key, &enabled.into());
                return true;
            }
            controller.set_host_setting_for(core, host, instance, key, enabled.into());
        }
        ViewAction::RetryHostSetting(target) => controller.retry_setting(core, target),
        ViewAction::DismissHostSetting(target) => controller.dismiss_setting_failure(&target),
    }
    controller.reported_prompt_dirty =
        controller.prompt_editor.borrow().text() != controller.prompt.saved;
    before != ViewSnapshot::capture(controller, core)
}

pub fn search_editor(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    EditorController::from_shared(
        Rc::clone(&controller.search_editor),
        move |event| match event {
            EditorEvent::Changed | EditorEvent::PresentationChanged => {
                emit(ViewAction::SearchChanged);
            }
            EditorEvent::Submitted
            | EditorEvent::SelectionChanged { .. }
            | EditorEvent::List(_)
            | EditorEvent::PastedFiles { .. } => {}
        },
    )
    .element_with_chrome(Mode::SingleLine, theme, "Search settings…", true, false)
    .with_key("settings-search")
}

pub fn build(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    build_info: &BuildInfo,
    _viewport: aqua_core::Size,
    _visible: bool,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    build_with_account(controller, core, theme, build_info, None, emit)
}

struct Scene<'a> {
    controller: &'a SettingsController,
    core: &'a Core,
    theme: &'a ArtisanTheme,
    build_info: &'a BuildInfo,
    account: Option<&'a editor_ui::chrome::account::Account>,
    emit: Rc<dyn Fn(ViewAction)>,
}

pub fn build_with_account(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    build_info: &BuildInfo,
    account: Option<&editor_ui::chrome::account::Account>,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    let page = match core.screen() {
        Screen::Settings(page) => *page,
        Screen::Home
        | Screen::Thread { .. }
        | Screen::NewThread { .. }
        | Screen::Marketplace
        | Screen::Computers
        | Screen::RemoteDesktop { .. }
        | Screen::Usage => SettingsPage::General,
    };
    let scene = Scene {
        controller,
        core,
        theme,
        build_info,
        account,
        emit,
    };
    let query = controller.search_query();
    if !query.is_empty() {
        return frame(
            controller,
            theme,
            scene.results(&query),
            format!("settings-search-results-{query}"),
            Fit::Content,
        );
    }
    let (content, fit) = match core.active_host() {
        Some(host) if page == SettingsPage::GlobalPrompt && host.outage().is_none() => (
            prompt_page(controller, core, host, theme, &scene.emit),
            Fit::Viewport,
        ),
        Some(_) | None => (scene.page(page), Fit::Content),
    };
    frame(
        controller,
        theme,
        content,
        if page == SettingsPage::Section(SettingsSection::ModelOptions)
            && controller.model_options.is_some()
        {
            "settings-edit-model-option".to_owned()
        } else {
            format!("settings-screen-{page:?}")
        },
        fit,
    )
}

const FORGE_PAGES: [(SettingsPage, &str); 10] = [
    (SettingsPage::Experiments, "daemon mode"),
    (
        SettingsPage::Daemon,
        "daemon personality proactivity initiative",
    ),
    (SettingsPage::DaemonModels, "harness routing fallback roles"),
    (
        SettingsPage::DaemonActivity,
        "watches reminders workspace memory",
    ),
    (SettingsPage::Threads, "conversations agents"),
    (SettingsPage::GlobalPrompt, "system instructions"),
    (SettingsPage::Memory, "memories remember recall forget"),
    (
        SettingsPage::Section(SettingsSection::McpServers),
        "tools extensions",
    ),
    (
        SettingsPage::Section(SettingsSection::Skills),
        "extensions marketplace",
    ),
    (
        SettingsPage::Section(SettingsSection::Browser),
        "extensions helium chrome edge brave chromium tabs",
    ),
];

const FOUND_ROWS: usize = 5;

impl Scene<'_> {
    fn page(&self, page: SettingsPage) -> Element {
        let (theme, emit) = (self.theme, &self.emit);
        let device_error = matches!(
            page.parent(),
            SettingsPage::General | SettingsPage::RemoteDesktops
        )
        .then(|| device_settings_error(self.controller, self.core, theme, Rc::clone(emit)))
        .flatten();
        let host_failures = self
            .core
            .active_host()
            .filter(|host| needs_forge(page) && host.outage().is_none())
            .and_then(|host| host_setting_failures(self.controller, host, theme, emit));
        ui::column()
            .children(device_error)
            .children(host_failures)
            .children(
                self.sections(page)
                    .into_iter()
                    .map(|section| section_view(theme, section)),
            )
            .children(self.engine_error(page))
            .build()
    }

    fn engine_error(&self, page: SettingsPage) -> Option<Element> {
        let SettingsPage::Engine(engine) = page.parent() else {
            return None;
        };
        self.controller.engines.errors.get(&engine).map(|problem| {
            ui::problem(self.theme, format!("engine-error-{engine}"), problem).build()
        })
    }

    fn catalog(&self) -> Vec<Page<Element>> {
        let device = [
            (SettingsPage::General, "preferences"),
            (SettingsPage::Account, "profile identity avatar"),
            (SettingsPage::About, "version"),
            (SettingsPage::Hosts, "machines forges"),
            #[cfg(not(target_arch = "wasm32"))]
            (SettingsPage::RemoteDesktops, "screen sharing"),
            #[cfg(not(target_arch = "wasm32"))]
            (SettingsPage::Speech, "voice dictation"),
        ];
        let engines = self
            .core
            .active_host()
            .into_iter()
            .flat_map(|host| host.engines.keys())
            .map(|engine| {
                let keywords = match engine {
                    artisan_api::EngineId::Codex => "engine harness codex openai",
                    artisan_api::EngineId::Claude
                    | artisan_api::EngineId::OpenCode
                    | artisan_api::EngineId::Antigravity => "engine harness",
                };
                (SettingsPage::Engine(*engine), keywords)
            });
        device
            .into_iter()
            .filter(|(page, _)| *page != SettingsPage::Hosts || !self.core.account().is_local())
            .chain(FORGE_PAGES)
            .chain(engines)
            .filter(|(page, _)| page.available(self.core.daemon_enabled()))
            .map(|(page, keywords)| Page {
                target: page,
                keywords,
                sections: self.sections(page),
            })
            .collect()
    }

    fn results(&self, query: &str) -> Element {
        let (theme, emit) = (self.theme, &self.emit);
        let hits = search::search(query, self.catalog());
        let alone = hits.len() == 1;
        let failures = self
            .core
            .active_host()
            .and_then(|host| host_setting_failures(self.controller, host, theme, emit));
        let mut content = ui::column()
            .children(device_settings_error(
                self.controller,
                self.core,
                theme,
                Rc::clone(emit),
            ))
            .children(failures);
        if hits.is_empty() {
            return content
                .child(ui::card(
                    theme,
                    vec![ui::note(theme, &format!("No settings matching “{query}”."))],
                ))
                .build();
        }
        let mut pages = Vec::new();
        for hit in hits {
            if !pages.contains(&hit.page) {
                pages.push(hit.page);
            }
            let expanded = alone
                || self
                    .controller
                    .expanded
                    .contains(&(hit.page, hit.section.title.clone()));
            content = content.child(found_section(theme, hit, expanded, emit));
        }
        content
            .children(pages.into_iter().filter_map(|page| self.engine_error(page)))
            .build()
    }

    fn sections(&self, page: SettingsPage) -> Vec<Section<Element>> {
        let Self {
            controller,
            core,
            theme,
            ref emit,
            ..
        } = *self;
        if needs_forge(page) {
            return match core.active_host() {
                None => vec![connect_first(theme, page, emit)],
                Some(host) => match host.outage() {
                    Some(outage) => vec![outage_section(theme, page, &outage)],
                    None => self.forge_sections(host, page),
                },
            };
        }
        match page {
            SettingsPage::General => vec![
                appearance(controller, theme, core, emit),
                interface(controller, theme, core, emit),
                performance(controller, theme, core, emit),
            ],
            SettingsPage::Section(SettingsSection::Appearance) => {
                vec![appearance(controller, theme, core, emit)]
            }
            SettingsPage::Section(SettingsSection::Streaming) => {
                vec![Section::rows(
                    "Text streaming",
                    vec![streaming_row(controller, theme, core, Rc::clone(emit))],
                )]
            }
            SettingsPage::Section(SettingsSection::Performance) => {
                vec![performance(controller, theme, core, emit)]
            }
            SettingsPage::Section(SettingsSection::Notifications) => {
                vec![notifications(theme, core, Rc::clone(emit))]
            }
            SettingsPage::Account => {
                super::account_view::page(controller, core, theme, self.account, emit)
            }
            SettingsPage::About => about(controller, theme, self.build_info, emit),
            SettingsPage::RemoteDesktops => super::desktops::page(controller, core, theme, emit),
            #[cfg(not(target_arch = "wasm32"))]
            SettingsPage::Speech => super::speech_view::page(controller, core, theme, emit),
            #[cfg(target_arch = "wasm32")]
            SettingsPage::Speech => {
                unreachable!("invariant: the browser Editor offers no Speech settings")
            }
            SettingsPage::Hosts => hosts(controller, theme, core, emit),
            SettingsPage::Section(_)
            | SettingsPage::Daemon
            | SettingsPage::DaemonModels
            | SettingsPage::DaemonActivity
            | SettingsPage::Experiments
            | SettingsPage::Threads
            | SettingsPage::GlobalPrompt
            | SettingsPage::Memory
            | SettingsPage::Extensions
            | SettingsPage::Engine(_) => {
                unreachable!("invariant: {page:?} is built by its Forge")
            }
        }
    }

    fn forge_sections(&self, host: &HostData, page: SettingsPage) -> Vec<Section<Element>> {
        use SettingsSection as S;
        let Self {
            controller,
            core,
            theme,
            ref emit,
            ..
        } = *self;
        match page {
            SettingsPage::Experiments => vec![Section::rows(
                "Experiments",
                vec![super::daemon::experiment(host, theme, emit)],
            )],
            SettingsPage::Daemon => super::daemon::assistant(controller, host, core, theme, emit),
            SettingsPage::DaemonModels => {
                super::daemon::models(controller, host, core.clock().timestamp(), theme, emit)
            }
            SettingsPage::DaemonActivity => {
                super::daemon::activity(controller, host, core, theme, emit)
            }
            SettingsPage::Threads => vec![
                thread_section(theme, host, ThreadSection::Automation, emit),
                subagents(controller, theme, host, emit),
                thread_section(theme, host, ThreadSection::Assistance, emit),
                super::archive_view::cleanup(controller, host, theme, Rc::clone(emit)),
                super::archive_view::archived(controller, host, theme, emit),
            ],
            SettingsPage::Section(S::Archive) => vec![
                super::archive_view::cleanup(controller, host, theme, Rc::clone(emit)),
                super::archive_view::archived(controller, host, theme, emit),
            ],
            SettingsPage::Section(S::Automation) => vec![
                thread_section(theme, host, ThreadSection::Automation, emit),
                subagents(controller, theme, host, emit),
            ],
            SettingsPage::Section(S::Assistance) => {
                vec![thread_section(theme, host, ThreadSection::Assistance, emit)]
            }
            SettingsPage::GlobalPrompt => vec![
                built_in_prompt(theme, host, emit),
                Section::whole(
                    "Global Prompt",
                    "",
                    ui::prompt_window(prompt_card(controller, core, theme, emit)),
                ),
            ],
            SettingsPage::Memory => super::memory_view::sections(controller, host, theme, emit),
            SettingsPage::Section(S::ModelOptions) => {
                super::model_options::sections(controller, host, theme, emit)
            }
            SettingsPage::Extensions => [S::McpServers, S::Skills, S::Browser]
                .into_iter()
                .flat_map(|section| self.forge_sections(host, SettingsPage::Section(section)))
                .collect(),
            SettingsPage::Section(S::McpServers) => vec![super::mcp_view::section(
                controller,
                core,
                host,
                theme,
                Rc::clone(emit),
            )],
            SettingsPage::Section(S::Skills) => {
                vec![skills_section(controller, host, theme, emit)]
            }
            SettingsPage::Section(S::Browser) => {
                vec![super::browser_view::section(
                    controller,
                    core,
                    theme,
                    core.clock().timestamp(),
                    emit,
                )]
            }
            SettingsPage::Engine(engine)
            | SettingsPage::Section(
                S::Installation(engine) | S::Behaviour(engine) | S::Account(engine),
            ) => super::engine_view::page(controller, host, engine, page, theme, emit),
            SettingsPage::General
            | SettingsPage::Section(
                S::Appearance | S::Streaming | S::Notifications | S::Performance,
            )
            | SettingsPage::Hosts
            | SettingsPage::About
            | SettingsPage::RemoteDesktops
            | SettingsPage::Speech
            | SettingsPage::Account => unreachable!("invariant: {page:?} needs no Forge"),
        }
    }
}

fn needs_forge(page: SettingsPage) -> bool {
    matches!(page, SettingsPage::Section(SettingsSection::ModelOptions))
        || matches!(
            page.parent(),
            SettingsPage::Experiments
                | SettingsPage::Daemon
                | SettingsPage::DaemonModels
                | SettingsPage::DaemonActivity
        )
        || matches!(
            page.parent(),
            SettingsPage::Threads
                | SettingsPage::Memory
                | SettingsPage::Extensions
                | SettingsPage::Engine(_)
        )
}

fn outage_section(
    theme: &ArtisanTheme,
    page: SettingsPage,
    outage: &editor_core::Outage,
) -> Section<Element> {
    Section::rows(
        page.label(),
        vec![Row::Accompanying(ui::row_of(
            theme,
            ui::desc(theme, unavailable(outage)),
            None,
            false,
        ))],
    )
}

fn connect_first(
    theme: &ArtisanTheme,
    page: SettingsPage,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let emit = Rc::clone(emit);
    Section::rows(
        page.label(),
        vec![Row::Accompanying(ui::row_of(
            theme,
            ui::desc(theme, "Connect a computer first."),
            Some(ui::button(
                theme,
                "settings-open-account",
                "Open Computers",
                ButtonTone::Neutral,
                false,
                move || {
                    emit(ViewAction::Navigate(Screen::Settings(SettingsPage::Hosts)));
                },
            )),
            false,
        ))],
    )
}

fn row_view(theme: &ArtisanTheme, row: Row<Element>, described: bool) -> Vec<Element> {
    match row {
        Row::Accompanying(element) => vec![element],
        Row::Found {
            content: search::Content::Custom(content),
            ..
        } => content,
        Row::Found {
            terms,
            content: search::Content::Setting { control, detail },
        } => {
            let description = if described || detail == Detail::Shown {
                terms.description
            } else {
                String::new()
            };
            vec![ui::row(theme, terms.name, description, control)]
        }
    }
}

fn rows_card(theme: &ArtisanTheme, rows: Vec<Row<Element>>) -> Element {
    ui::card(
        theme,
        rows.into_iter()
            .flat_map(|row| row_view(theme, row, false))
            .collect(),
    )
}

fn with_footer(body: Element, footer: Option<Element>) -> Element {
    match footer {
        None => body,
        Some(footer) => ui::stack_gap(10.0)
            .width(Length::Pct(100.0))
            .child(body)
            .child(footer)
            .build(),
    }
}

pub(super) fn section_view(theme: &ArtisanTheme, section: Section<Element>) -> Element {
    let body = match section.body {
        Body::Rows(rows) => rows_card(theme, rows),
        Body::Whole(content) | Body::Editing(content) => content,
    };
    let body = with_footer(body, section.footer);
    match section.title {
        Some(title) => ui::section(theme, &title, section.action, body),
        None => ui::bare_section(body),
    }
}

fn found_section(
    theme: &ArtisanTheme,
    hit: Hit<Element>,
    expanded: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let Hit {
        page,
        section,
        described,
    } = hit;
    let body = match section.body {
        Body::Rows(mut rows) => {
            let total = rows.len();
            let held_back = !expanded && total > FOUND_ROWS + 1;
            if held_back {
                rows.truncate(FOUND_ROWS);
            }
            let mut blocks: Vec<Element> = rows
                .into_iter()
                .flat_map(|row| row_view(theme, row, described))
                .collect();
            if held_back {
                let send = Rc::clone(emit);
                let title = section.title.clone();
                blocks.push(ui::row_of(
                    theme,
                    ui::button(
                        theme,
                        format!("settings-search-all-{page:?}-{title:?}"),
                        format!("Show all {total}"),
                        ButtonTone::Quiet,
                        false,
                        move || send(ViewAction::ShowAllFound(page, title.clone())),
                    ),
                    None,
                    false,
                ));
            }
            ui::card(theme, blocks)
        }
        Body::Whole(content) | Body::Editing(content) => content,
    };
    let open = Rc::clone(emit);
    let heading = ui::found_heading(
        theme,
        page.label(),
        section
            .title
            .as_deref()
            .filter(|title| *title != page.label()),
        move || open(ViewAction::Navigate(Screen::Settings(page))),
    );
    ui::headed_section(heading, section.action, with_footer(body, section.footer))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fit {
    Content,
    Viewport,
}

pub fn scroll_page(key: String, page: Element) -> Element {
    let scroll = Scroll::new()
        .preserve_offset(true)
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(Style::new().column())
        .child(page)
        .build()
        .with_key("settings-main-scroll")
        .debug_selector("settings-main-scroll");
    Container::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(Style::new().min_height(Length::Px(0.0)))
        .child(scroll)
        .build()
        .with_key(key)
}

fn frame(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    content: Element,
    key: String,
    fit: Fit,
) -> Element {
    let page_height = match fit {
        Fit::Content => Style::new(),
        Fit::Viewport => Style::new().min_height(Length::Pct(100.0)),
    };
    let page = Container::new()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .justify(JustifyContent::CENTER)
                .flex_shrink(0.0),
        )
        .style(page_height)
        .child(ui::page_body(theme).child(content).build())
        .build();
    let edges = &controller.scroll_edges;
    Container::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .child(scroll_page(key, page))
        .child(edges.band(
            "settings-edge-top",
            editor_ui::scroll_edge::Edge::Top,
            theme.colors.background,
        ))
        .child(edges.band(
            "settings-edge-bottom",
            editor_ui::scroll_edge::Edge::Bottom,
            theme.colors.background,
        ))
        .build()
}

fn setting_label(key: &'static str) -> &'static str {
    match key {
        artisan_api::THREAD_RETENTION_DAYS_KEY => "Delete inactive threads",
        _ => artisan_api::setting_decl(key).map_or(key, |decl| decl.label),
    }
}

fn host_setting_failures(
    controller: &SettingsController,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let failures = controller.setting_failures(host);
    if failures.is_empty() {
        return None;
    }
    let mut stack = ui::stack(Space::S8);
    for (target, failure) in failures {
        let retry = Rc::clone(emit);
        let dismiss = Rc::clone(emit);
        let retried = target.clone();
        let problem = failure.cause.problem(&format!(
            "Couldn't save “{}” on {}.",
            setting_label(target.key),
            host.name,
        ));
        let key = target.key;
        stack = stack.child(
            ui::problem(theme, format!("settings-error-{key}"), &problem)
                .action(ui::button(
                    theme,
                    format!("settings-retry-{key}"),
                    "Try again",
                    ButtonTone::Neutral,
                    false,
                    move || retry(ViewAction::RetryHostSetting(retried.clone())),
                ))
                .action(ui::button(
                    theme,
                    format!("settings-dismiss-{key}"),
                    "Dismiss",
                    ButtonTone::Quiet,
                    false,
                    move || dismiss(ViewAction::DismissHostSetting(target.clone())),
                ))
                .build(),
        );
    }
    Some(stack.build())
}

fn device_settings_error(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let problem = match (
        core.settings().unreadable(),
        &controller.editor_setting_error,
    ) {
        (Some(error), _) => Problem::caused_by(
            "Couldn't read settings.json. The file is kept as it is and changes here are not saved until it can be read. Fix or remove the file, then reload.",
            error,
        ),
        (None, Some(problem)) => problem.clone(),
        (None, None) => return None,
    };
    Some(
        ui::problem(theme, "settings-device-error", &problem)
            .action(ui::button(
                theme,
                "settings-reload",
                "Reload settings",
                ButtonTone::Neutral,
                false,
                move || emit(ViewAction::ReloadSettings),
            ))
            .build(),
    )
}

const fn unavailable(outage: &editor_core::Outage) -> &'static str {
    match outage {
        editor_core::Outage::Unauthorized => {
            "Forge didn't recognise this Editor. Pair it again under Forges to use this page."
        }
        editor_core::Outage::Incompatible(_) => {
            "Forge and the Editor are on different versions. Update both to use this page."
        }
        editor_core::Outage::WslHung { .. }
        | editor_core::Outage::WslStopped { .. }
        | editor_core::Outage::ForgeStopped { .. }
        | editor_core::Outage::ForgeStalled
        | editor_core::Outage::MachineOffline { .. }
        | editor_core::Outage::MachineRemoved { .. }
        | editor_core::Outage::OverQuota { .. } => {
            "Forge isn't reachable right now. This page comes back as soon as it reconnects."
        }
    }
}
const LICENCE_ROW: f32 = 56.0;
const LICENCE_ROWS: u8 = 10;

#[derive(Clone)]
struct LicenceRow {
    index: usize,
    licence: &'static artisan_payload::licences::Licence,
    open: bool,
    edges: ui::Edges,
}

fn licence_list(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    build: &BuildInfo,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let licences = build.licences;
    if licences.is_empty() {
        return ui::card(
            theme,
            vec![ui::note(theme, "This build carries no licences.")],
        );
    }
    let final_row = licences.len() - 1;
    let rows: Vec<LicenceRow> = licences
        .iter()
        .enumerate()
        .map(|(index, licence)| LicenceRow {
            index,
            licence,
            open: controller.open_licence == Some(index),
            edges: ui::Edges {
                first: index == 0,
                last: index == final_row,
            },
        })
        .collect();
    let visible = u8::try_from(rows.len()).map_or(LICENCE_ROWS, |rows| rows.min(LICENCE_ROWS));
    let theme = *theme;
    let emit = Rc::clone(emit);
    let list = aqua_ui::collection::List::new()
        .items(rows)
        .key(|row| format!("settings-licence-row-{}", row.index))
        .row(move |row| {
            let send = Rc::clone(&emit);
            let index = row.index;
            let item = ui::licence(
                &theme,
                format!("settings-licence-{index}"),
                row.licence.name,
                row.open.then_some(row.licence.text),
                row.edges,
                move || send(ViewAction::ToggleLicence(index)),
            );
            if row.edges.first {
                item
            } else {
                ui::ruled(&theme, item)
            }
        })
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Px(f32::from(visible) * LICENCE_ROW)),
        )
        .estimated_row_height(Length::Px(LICENCE_ROW))
        .virtualize()
        .build()
        .with_key("settings-licences");
    ui::card(&theme, vec![list])
}

const ABOUT_TITLE: Type = Type::sans(17.0, 22.0, 500);

fn about(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    build: &BuildInfo,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let export = Rc::clone(emit);
    let mark = ui::raised(
        avatar(
            theme,
            None,
            "A",
            Avatar {
                edge: 44.0,
                radius: RADIUS_MD,
                initial: Type::sans(18.4, 22.0, 600),
                ring: false,
            },
        ),
        RADIUS_MD,
        theme,
    );
    let carve = Carve::of(theme);
    let heading = ui::stack_gap(3.0)
        .child(
            ui::inline(8.0)
                .child(ui::typed(theme, ABOUT_TITLE, Ink::Plain, "Artisan Editor"))
                .child(ui::inset_tag(
                    theme,
                    if build.official() {
                        "Built by Artisan Street"
                    } else {
                        "Local build"
                    },
                ))
                .build(),
        )
        .child(
            Type::mono(13.0, 19.0, 400)
                .text(theme, carve.ink_dim, build.identifier())
                .wrap(false)
                .build(),
        )
        .build();
    let identity = ui::inline(14.0).child(mark).child(heading).build();
    let hero = ui::about_hero(
        identity,
        ui::typed(theme, ui::DESC, Ink::Muted, build.description()),
    );
    let footer = ui::row_of(
        theme,
        ui::carved(
            theme,
            "settings-export-diagnostics",
            CarvedTone::Horizon,
            Content::IconLabel(Icon::Download, "Export diagnostics".to_owned()),
            false,
            move || export(ViewAction::ExportDiagnostics),
        ),
        None,
        true,
    );
    let mut build_rows = vec![hero, footer];
    if let Some(result) = &controller.diagnostics_result {
        build_rows.push(match result {
            Ok(()) => ui::note(theme, "Diagnostics exported."),
            Err(problem) => {
                ui::block(ui::problem(theme, "settings-export-diagnostics-error", problem).build())
            }
        });
    }
    vec![
        Section::whole(
            "Build",
            "diagnostics export logs",
            ui::card(theme, build_rows),
        ),
        Section::whole(
            "Licences",
            "licenses open source",
            licence_list(controller, theme, build, emit),
        ),
    ]
}

const RELAY_USAGE_TITLE: &str = "Monthly quota for your plan";

fn relay_rows(
    theme: &ArtisanTheme,
    core: &Core,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Row<Element>> {
    let emit = Rc::clone(emit);
    let switch = Switch::new(
        "settings-switch-relay",
        *theme,
        core.account().relay_enabled(),
        "Artisan Datagram Relay",
    )
    .on_change(move |enabled| emit(ViewAction::SetRelayEnabled(enabled)))
    .build();
    let mut rows = vec![Row::described(
        "Artisan Datagram Relay",
        "adr remote",
        "Reach your machines from anywhere. End-to-end encrypted.",
        Detail::Shown,
        Some(switch),
    )];
    if let Some(quota) = core.account().relay_quota() {
        rows.push(Row::custom(
            RELAY_USAGE_TITLE,
            "usage transfer bandwidth limit",
            vec![relay_usage(theme, quota)],
        ));
    }
    rows
}

fn relay_usage(theme: &ArtisanTheme, quota: &RelayQuota) -> Element {
    let title = format!("Monthly quota on {}", quota.subscription.label());
    let used = relay_bytes(quota.bytes_used);
    let (amount, spoken) = match quota.allowance {
        Allowance::Limited { bytes } => {
            let amount = format!("{used} of {}", relay_bytes(bytes));
            (amount.clone(), amount)
        }
        Allowance::Unlimited => (format!("{used} of ∞"), format!("{used}, unlimited")),
    };
    let heading = Container::new()
        .spaced(Space::S24)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::SPACE_BETWEEN),
        )
        .child(ui::label(theme, title.clone()))
        .child(ui::typed(theme, ui::DESC, Ink::Muted, amount).aria_label(spoken))
        .build();
    let usage = ui::stack_gap(10.0).child(heading);
    let usage = match quota.allowance.used_percent(quota.bytes_used) {
        Some(percent) => {
            let bar =
                editor_ui::progress::bar(theme, f64::from(percent), editor_ui::progress::HEIGHT)
                    .aria_label(title);
            usage.child(Container::new().child(bar).build())
        }
        None => usage,
    };
    ui::block(usage.build())
}

pub fn relay_bytes(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    const TIB: u64 = 1024 * GIB;
    let (unit, name) = if bytes >= TIB {
        (TIB, "TB")
    } else if bytes >= GIB {
        (GIB, "GB")
    } else {
        (MIB, "MB")
    };
    let tenths = bytes.saturating_mul(10) / unit;
    format!("{}.{} {name}", tenths / 10, tenths % 10)
}

fn hosts(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    vec![
        Section::rows("Artisan Datagram Relay", relay_rows(theme, core, emit)),
        super::computers_view::section(core, theme, controller.gear.as_ref(), emit),
    ]
}

fn notifications(
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let enabled = core.settings().preferences().notifications.on();
    let control = Switch::new("settings-switch-notify", *theme, enabled, "Notify me")
        .on_change(move |enabled| emit(ViewAction::SetNotifications(enabled)))
        .build();
    Section::rows(
        "Notifications",
        vec![Row::described(
            "Notify me",
            "",
            if core.daemon_enabled() {
                "Show system notifications for messages, questions and reminders. Adjust each project in Assistant."
            } else {
                "Uses your system's notifications to tell you when a thread finishes, needs attention or fails."
            },
            Detail::Shown,
            Some(control),
        )],
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThreadSection {
    Automation,
    Assistance,
}

type ThreadControl = (&'static str, HostSwitch, &'static str, &'static str);

fn thread_controls(section: ThreadSection) -> (&'static str, &'static [ThreadControl]) {
    match section {
        ThreadSection::Automation => (
            "Recovery & Continuation",
            &[
                (
                    "settings-switch-retry-overloaded",
                    HostSwitch::RetryWhenOverloaded,
                    "Keep retrying when overloaded",
                    "When the model is overloaded, Artisan keeps rescheduling the thread until the turn finishes.",
                ),
                (
                    "settings-switch-continue-usage-limit",
                    HostSwitch::ContinueAfterUsageLimit,
                    "Continue when usage limit resets",
                    "A thread that stopped at the usage limit continues once the limit resets.",
                ),
                (
                    "settings-switch-continue-restart",
                    HostSwitch::ContinueAfterRestart,
                    "Continue after a restart",
                    "Threads stopped by a shutdown or restart continue automatically afterwards.",
                ),
            ],
        ),
        ThreadSection::Assistance => (
            "Assistance",
            &[
                (
                    "settings-switch-suggestions",
                    HostSwitch::Suggestions,
                    "Suggest next message",
                    "After each turn, the composer offers what you would most likely send next. It is asked of the thread's own engine and reuses its cached conversation, so each one costs a little of that engine's usage.",
                ),
                (
                    "settings-switch-you-should-know",
                    HostSwitch::YouShouldKnow,
                    "You should know",
                    "After a turn that changed things — edits, migrations, installs, decisions — the engine is asked whether there is something you should know but might miss, and the thread shows it as a note. Turns that only looked around are not checked, and checks that find nothing make the next one rarer.",
                ),
                (
                    "settings-switch-titles",
                    HostSwitch::SummaryTitles,
                    "Summary titles",
                    "A thread takes the title its engine writes as it works. Off, it keeps the first line of its first message.",
                ),
            ],
        ),
    }
}

fn thread_section(
    theme: &ArtisanTheme,
    host: &HostData,
    section: ThreadSection,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let (title, entries) = thread_controls(section);
    let rows = entries
        .iter()
        .map(|&(id, switch, label, description)| {
            host_switch(theme, host, switch, id, label, description, emit)
        })
        .collect();
    Section::rows(title, rows)
}

fn subagent_limit(host: &HostData) -> artisan_api::SubagentLimit {
    host.setting(artisan_api::SUBAGENT_LIMIT_KEY)
        .and_then(|value| {
            serde_json::from_value(value.clone())
                .expect("invariant: Forge validated the subagent limit")
        })
}

const SUBAGENT_PRESETS: [u32; 5] = [1, 5, 10, 25, 50];

fn subagent_entries() -> Vec<SelectEntry<artisan_api::SubagentLimit>> {
    SUBAGENT_PRESETS
        .into_iter()
        .map(|count| SelectEntry::item(std::num::NonZeroU32::new(count), count.to_string()))
        .chain([SelectEntry::item(None, "Unlimited")])
        .collect()
}

pub fn subagent_menu(
    controller: &SettingsController,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> SelectMenu<artisan_api::SubagentLimit> {
    let change = Rc::clone(&emit);
    let id = host.id.clone();
    let instance = host.instance();
    SelectMenu::new(
        *theme,
        Some(subagent_limit(host)),
        subagent_entries(),
        Rc::clone(&controller.subagent_select),
        ui::CONTROL_WIDTH,
    )
    .on_change(move |limit| change(ViewAction::SubagentLimit(id.clone(), instance, limit)))
    .on_open_change(move |open| emit(ViewAction::SubagentMenu(open)))
}

fn subagents(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    host: &HostData,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let change = Rc::clone(emit);
    let open = Rc::clone(emit);
    let id = host.id.clone();
    let instance = host.instance();
    let limit = subagent_limit(host);
    let entries = subagent_entries();
    let label = match limit {
        Some(count) if !SUBAGENT_PRESETS.contains(&count.get()) => count.to_string(),
        Some(_) | None => "Concurrent subagents".to_owned(),
    };
    let select = Select::new(
        "settings-subagents",
        *theme,
        Some(limit),
        entries,
        Rc::clone(&controller.subagent_select),
    )
    .label(label)
    .on_change(move |value| change(ViewAction::SubagentLimit(id.clone(), instance, value)))
    .on_open_change(move |visible| open(ViewAction::SubagentMenu(visible)))
    .build();
    Section::rows(
        "Subagents",
        vec![Row::setting(
            "Concurrent subagents",
            "parallel agents limit maximum unlimited",
            ui::fixed(select),
        )],
    )
}

fn host_switch(
    theme: &ArtisanTheme,
    host: &HostData,
    switch: HostSwitch,
    id: &str,
    label: &str,
    description: &str,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Row<Element> {
    let send = Rc::clone(emit);
    let host_id = host.id.clone();
    let instance = host.instance();
    let control = Switch::new(id.to_owned(), *theme, host.switch(switch), label.to_owned())
        .on_change(move |enabled| {
            send(ViewAction::SetHostSetting(
                host_id.clone(),
                instance,
                switch.key(),
                enabled,
            ));
        })
        .build();
    Row::described(label, "", description, Detail::WhenMatched, Some(control))
}

fn skill_row(
    controller: &SettingsController,
    host: &HostData,
    skill: &artisan_api::CatalogSkill,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Row<Element> {
    let instance = host.instance();
    let send = Rc::clone(emit);
    let id = skill.id.clone();
    let control = Switch::new(
        format!("settings-skill-{}", skill.id),
        *theme,
        skill.enabled,
        skill.name.clone(),
    )
    .disabled(controller.skill_pending.contains(&skill.id))
    .on_change(move |enabled| send(ViewAction::SkillToggle(instance, id.clone(), enabled)))
    .build();
    let gear = Gear::Skill(skill.id.clone());
    let open = Rc::clone(emit);
    let chosen = gear.clone();
    let controls = ui::actions()
        .child(control)
        .child(ui::gear(
            theme,
            gear.key(),
            format!("{} options", skill.name),
            controller.gear.as_ref() == Some(&gear),
            move || open(ViewAction::Gear(Some(chosen.clone()))),
        ))
        .build();
    Row::setting(skill.name.clone(), "", controls)
}

fn skills_section(
    controller: &SettingsController,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let open = Rc::clone(emit);
    let action = ui::button(
        theme,
        "settings-manage-skills",
        "Open Marketplace",
        ButtonTone::Primary,
        false,
        move || open(ViewAction::Navigate(Screen::Marketplace)),
    );
    let mut rows = Vec::new();
    if let Some(catalog) = host.skill_catalog() {
        rows.extend(
            catalog
                .iter()
                .filter(|skill| skill.origin != artisan_api::SkillOrigin::Discovered)
                .map(|skill| skill_row(controller, host, skill, theme, emit)),
        );
    }
    if let Some(problem) = host.catalog_load().error.as_ref() {
        let retry = Rc::clone(emit);
        rows.push(Row::Accompanying(
            ui::problem(theme, "settings-skills-load", problem).build(),
        ));
        rows.push(Row::Accompanying(ui::button(
            theme,
            "settings-skills-retry",
            "Try again",
            ButtonTone::Quiet,
            false,
            move || retry(ViewAction::ReloadSkills),
        )));
    } else if rows.is_empty() {
        rows.push(Row::Accompanying(ui::note(
            theme,
            if host.catalog_load().loading {
                "Loading skills…"
            } else {
                "No skills installed."
            },
        )));
    }
    if let Some(problem) = &controller.skill_error {
        rows.push(Row::Accompanying(
            ui::problem(theme, "settings-skills-mutation", problem).build(),
        ));
    }
    Section::rows("Skills", rows).action(Some(action))
}

fn built_in_prompt(
    theme: &ArtisanTheme,
    host: &HostData,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    Section::rows(
        "Built-in",
        vec![host_switch(
            theme,
            host,
            HostSwitch::ArtisanSystemPrompt,
            "settings-artisan-system-prompt",
            "System prompt for Artisan Editor",
            "",
            emit,
        )],
    )
}

fn prompt_page(
    controller: &SettingsController,
    core: &Core,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    ui::column()
        .style(Style::new().flex_grow(1.0))
        .children(host_setting_failures(controller, host, theme, emit))
        .child(section_view(theme, built_in_prompt(theme, host, emit)))
        .child(ui::filled_section(
            theme,
            "Global Prompt",
            prompt_card(controller, core, theme, emit),
        ))
        .build()
}

fn prompt_card(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let form = &controller.prompt;
    let notify = Rc::clone(emit);
    let editor = EditorController::from_shared(
        Rc::clone(&controller.prompt_editor),
        move |event| match event {
            EditorEvent::Changed => notify(ViewAction::PromptChanged),
            EditorEvent::PresentationChanged => notify(ViewAction::PromptPresentationChanged),
            EditorEvent::SelectionChanged { .. }
            | EditorEvent::Submitted
            | EditorEvent::List(_)
            | EditorEvent::PastedFiles { .. } => {}
        },
    );
    let field = Scroll::new()
        .preserve_offset(true)
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(Style::new().axis(aqua_ui::style::Axis::Column))
        .child(editor.element_with_notice_keyed(
            "settings-global-prompt-editor",
            Mode::Source,
            theme,
            if form.loaded {
                "Instructions shared across every thread…"
            } else {
                "Reading the global prompt…"
            },
            true,
            false,
        ))
        .build()
        .with_key("global-prompt-scroll");
    let mut above = ui::stack_gap(12.0)
        .width(Length::Pct(100.0))
        .child(prompt_reconciliation(controller, core, theme, emit));
    if let Some(problem) = form.error.as_ref().or_else(|| {
        core.active_host()
            .and_then(|host| host.prompt_load().error.as_ref())
    }) {
        above = above.child(ui::problem(theme, "settings-global-prompt-error", problem).build());
    }
    let body = ui::prompt_body(theme, above.build(), field, &controller.prompt_edges);
    let mut actions = ui::actions();
    if core
        .active_host()
        .is_some_and(|host| host.prompt_load().error.is_some())
    {
        let send = Rc::clone(emit);
        actions = actions.child(ui::button(
            theme,
            "settings-global-prompt-retry",
            "Try again",
            ButtonTone::Neutral,
            false,
            move || send(ViewAction::RetryPrompt),
        ));
    }
    if form.newer {
        let send = Rc::clone(emit);
        actions = actions.child(ui::button(
            theme,
            "settings-global-prompt-load-latest",
            "Load latest",
            ButtonTone::Neutral,
            form.pending,
            move || send(ViewAction::LoadLatestPrompt),
        ));
    }
    let text = controller.prompt_editor.borrow().text().to_owned();
    let dirty = text != form.saved;
    let save = Rc::clone(emit);
    let status = ui::desc(theme, form.status(&text)).with_key("settings-global-prompt-status");
    actions = actions.child(ui::button(
        theme,
        "settings-global-prompt-save",
        "Save",
        ButtonTone::Primary,
        !form.loaded || !dirty || form.pending || form.newer,
        move || save(ViewAction::SavePrompt),
    ));
    ui::filled_card(
        theme,
        body,
        ui::row_of(theme, status, Some(actions.build()), true),
    )
}

fn prompt_preview(theme: &ArtisanTheme, text: String) -> Element {
    Scroll::new()
        .preserve_offset(true)
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .axis(aqua_ui::style::Axis::Column)
                .max_height(Length::Px(160.0)),
        )
        .child(ui::callout(theme, Tone::Neutral, text))
        .build()
}

#[expect(
    clippy::too_many_lines,
    reason = "the prompt reconciliation card renders each engine status as one branch of a single layout"
)]
fn prompt_reconciliation(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let mut controls = ui::stack(Space::S12);
    let Some(prompt) = core
        .active_host()
        .and_then(|host| host.global_prompt.as_ref())
    else {
        return controls.build();
    };
    let disabled = controller.prompt.pending
        || controller.prompt.newer
        || controller.prompt_editor.borrow().text() != controller.prompt.saved;
    for candidate in &prompt.candidates {
        let engines = candidate
            .engines
            .iter()
            .map(|engine| engine.display_name())
            .collect::<Vec<_>>()
            .join(", ");
        let send = Rc::clone(emit);
        let candidate_id = candidate.id.clone();
        controls = controls.child(
            ui::stack(Space::S8)
                .child(ui::callout(
                    theme,
                    Tone::Info,
                    format!("Prompt found in {engines}"),
                ))
                .child(prompt_preview(theme, candidate.text.clone()))
                .child(
                    Container::new()
                        .child(ui::button(
                            theme,
                            format!("settings-prompt-candidate-{}", candidate.id),
                            "Use this prompt",
                            ButtonTone::Primary,
                            disabled,
                            move || {
                                send(ViewAction::ResolvePrompt(
                                    artisan_api::ResolvePrompt::Choose {
                                        candidate_id: candidate_id.clone(),
                                    },
                                ));
                            },
                        ))
                        .build(),
                )
                .build(),
        );
    }
    for engine in &prompt.engines {
        match engine.status {
            artisan_api::PromptEngineStatus::Drifted => {
                let use_send = Rc::clone(emit);
                let restore_send = Rc::clone(emit);
                let id = engine.engine;
                let mut row = ui::stack(Space::S8).child(ui::callout(
                    theme,
                    Tone::Warning,
                    format!(
                        "{} instructions were edited outside Artisan.",
                        id.display_name()
                    ),
                ));
                if let Some(text) = &engine.external_text {
                    row = row.child(prompt_preview(theme, text.clone()));
                }
                controls = controls.child(
                    row.child(
                        Container::new()
                            .spaced(Space::S8)
                            .child(ui::button(
                                theme,
                                format!("settings-prompt-import-{id}"),
                                "Use engine's version",
                                ButtonTone::Neutral,
                                disabled,
                                move || {
                                    use_send(ViewAction::ResolvePrompt(
                                        artisan_api::ResolvePrompt::UseEngine { engine: id },
                                    ));
                                },
                            ))
                            .child(ui::button(
                                theme,
                                format!("settings-prompt-restore-{id}"),
                                "Restore Artisan's version",
                                ButtonTone::Neutral,
                                disabled,
                                move || {
                                    restore_send(ViewAction::ResolvePrompt(
                                        artisan_api::ResolvePrompt::RestoreEngine { engine: id },
                                    ));
                                },
                            ))
                            .build(),
                    )
                    .build(),
                );
            }
            artisan_api::PromptEngineStatus::Failed => {
                if let Some(reason) = &engine.reason {
                    let name = engine.engine.display_name();
                    controls = controls.child(
                        ui::problem(
                            theme,
                            format!("settings-global-prompt-engine-error-{name}"),
                            &Problem::detailed(
                                format!("Couldn't apply the global prompt to {name}."),
                                reason.clone(),
                            ),
                        )
                        .build(),
                    );
                }
            }
            artisan_api::PromptEngineStatus::Synced
            | artisan_api::PromptEngineStatus::AwaitingChoice
            | artisan_api::PromptEngineStatus::EngineAbsent
            | artisan_api::PromptEngineStatus::Unavailable => {}
        }
    }
    controls.build()
}

fn performance(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    Section::rows(
        "Performance",
        performance_rows(controller, theme, core, Rc::clone(emit)),
    )
}

fn performance_rows(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Vec<Row<Element>> {
    let preferences = core.settings().preferences();
    let mut rows = Vec::with_capacity(2);
    if let Some([limit, native]) = controller.display_rate.choices() {
        let refresh = Rc::clone(&emit);
        let rates = SegmentedControl::new(
            "settings-refresh-rate",
            *theme,
            "Refresh rate",
            preferences.lower_refresh_rate.on(),
            Segment::new(false, native),
        )
        .options([Segment::new(true, limit)])
        .carved()
        .on_change(move |limited| refresh(ViewAction::SetFrameRate(limited)))
        .build();
        rows.push(Row::setting(
            "Refresh rate",
            "display monitor fps 60 hz",
            rates,
        ));
    }
    let vsync = Switch::new(
        "settings-switch-vsync",
        *theme,
        preferences.graphics_vsync.on(),
        "V-Sync",
    )
    .on_change(move |on| emit(ViewAction::SetVsync(on)))
    .build();
    rows.push(Row::setting("V-Sync", "vsync vertical gpu", vsync));
    rows
}

fn streaming_entries() -> Vec<SelectEntry<&'static str>> {
    vec![
        SelectEntry::item("smooth", "Smooth"),
        SelectEntry::item("swift", "Swift"),
    ]
}

fn streaming_value(core: &Core) -> &'static str {
    match core.settings().preferences().streaming {
        editor_core::Streaming::Smooth => "smooth",
        editor_core::Streaming::Swift => "swift",
    }
}

pub fn streaming_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> SelectMenu<&'static str> {
    let change = Rc::clone(&emit);
    SelectMenu::new(
        *theme,
        Some(streaming_value(core)),
        streaming_entries(),
        Rc::clone(&controller.streaming_select),
        ui::CONTROL_WIDTH,
    )
    .on_change(move |mode| change(ViewAction::SetStreaming(mode)))
    .on_open_change(move |open| emit(ViewAction::StreamingMenu(open)))
}

fn streaming_row(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Row<Element> {
    let change = Rc::clone(&emit);
    let select = Select::new(
        "settings-streaming-mode",
        *theme,
        Some(streaming_value(core)),
        streaming_entries(),
        Rc::clone(&controller.streaming_select),
    )
    .label("Text streaming")
    .on_change(move |mode| change(ViewAction::SetStreaming(mode)))
    .on_open_change(move |open| emit(ViewAction::StreamingMenu(open)))
    .build();
    Row::setting("Text streaming", "smooth swift", ui::fixed(select))
}

fn artwork_entries(
    controller: &SettingsController,
) -> Vec<SelectEntry<editor_core::DisplayedArtwork>> {
    std::iter::once(SelectEntry::item(
        editor_core::DisplayedArtwork::None,
        "None",
    ))
    .chain(editor_core::Artwork::ALL.into_iter().map(|artwork| {
        let entry = SelectEntry::item(
            editor_core::DisplayedArtwork::Shown(artwork),
            artwork.title(),
        );
        match controller.artwork_thumbnails.get(&artwork) {
            Some(picture) => entry.with_picture(picture.clone()),
            None => entry,
        }
    }))
    .collect()
}

const ARTWORK_WIDTH: f32 = 196.0;

pub fn artwork_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> SelectMenu<editor_core::DisplayedArtwork> {
    let change = Rc::clone(&emit);
    SelectMenu::new(
        *theme,
        Some(core.settings().preferences().displayed_artwork),
        artwork_entries(controller),
        Rc::clone(&controller.artwork_select),
        ARTWORK_WIDTH,
    )
    .on_change(move |artwork| change(ViewAction::SetArtwork(artwork)))
    .on_open_change(move |open| emit(ViewAction::ArtworkMenu(open)))
}

fn artwork_row(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Row<Element> {
    let change = Rc::clone(&emit);
    let chosen = core.settings().preferences().displayed_artwork;
    let select = Select::new(
        "settings-displayed-artwork",
        *theme,
        Some(chosen),
        artwork_entries(controller),
        Rc::clone(&controller.artwork_select),
    )
    .label("Artwork")
    .on_change(move |artwork| change(ViewAction::SetArtwork(artwork)))
    .on_open_change(move |open| emit(ViewAction::ArtworkMenu(open)))
    .build();
    Row::setting(
        "Artwork",
        "painting picture watercolor cherry blossom tree swallows koi heron jellyfish background",
        Container::new()
            .width(ARTWORK_WIDTH)
            .style(Style::new().flex_shrink(0.0))
            .child(select)
            .build(),
    )
}

fn interface(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    Section::rows(
        "Interface & Models",
        interface_rows(controller, theme, core, Rc::clone(emit)),
    )
}

fn interface_rows(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Vec<Row<Element>> {
    let preferences = core.settings().preferences();
    let notify = Rc::clone(&emit);
    let notifications = Switch::new(
        "settings-switch-notify",
        *theme,
        preferences.notifications.on(),
        "System notifications",
    )
    .on_change(move |value| notify(ViewAction::SetNotifications(value)))
    .build();
    let cache_warnings = Switch::new(
        "settings-switch-cache-warnings",
        *theme,
        preferences.cache_warnings.on(),
        "Token cache warnings",
    )
    .on_change({
        let emit = Rc::clone(&emit);
        move |value| emit(ViewAction::SetCacheWarnings(value))
    })
    .build();
    let curated = Switch::new(
        "settings-switch-models",
        *theme,
        preferences.curated_models(),
        "Curated models",
    )
    .on_change({
        let emit = Rc::clone(&emit);
        move |value| emit(ViewAction::SetCuratedModels(value))
    })
    .build();
    [
        (!core.daemon_enabled()).then(|| streaming_row(controller, theme, core, Rc::clone(&emit))),
        Some(artwork_row(controller, theme, core, Rc::clone(&emit))),
        browser_row(controller, theme, core, Rc::clone(&emit)),
        Some(Row::setting(
            "System notifications",
            "notify alerts",
            notifications,
        )),
        (!core.daemon_enabled()).then(|| {
            Row::setting(
                "Token cache warnings",
                "expired uncached banner cost",
                cache_warnings,
            )
        }),
        Some(Row::setting("Curated models", "picker show all", curated)),
        Some(Row::setting(
            "Model options",
            "customize customizations rules picker labels reasoning speed visibility",
            ui::button(
                theme,
                "model-options",
                "Customize",
                ButtonTone::Neutral,
                false,
                move || {
                    emit(ViewAction::Navigate(Screen::Settings(
                        SettingsPage::Section(SettingsSection::ModelOptions),
                    )));
                },
            ),
        )),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn offered_browsers(
    installed: &[String],
    chosen: &editor_core::Browser,
) -> Vec<editor_core::Browser> {
    let elsewhere = match chosen {
        editor_core::Browser::Named(name)
            if !installed
                .iter()
                .any(|browser| browser.eq_ignore_ascii_case(name)) =>
        {
            Some(name.clone())
        }
        editor_core::Browser::Named(_) | editor_core::Browser::SystemDefault => None,
    };
    std::iter::once(editor_core::Browser::SystemDefault)
        .chain(
            installed
                .iter()
                .cloned()
                .chain(elsewhere)
                .map(editor_core::Browser::Named),
        )
        .collect()
}

fn browser_entries(
    installed: &[String],
    chosen: &editor_core::Browser,
) -> Vec<SelectEntry<editor_core::Browser>> {
    offered_browsers(installed, chosen)
        .into_iter()
        .map(|browser| {
            let label = match &browser {
                editor_core::Browser::SystemDefault => "System default".to_owned(),
                editor_core::Browser::Named(name) => name.clone(),
            };
            SelectEntry::item(browser, label)
        })
        .collect()
}

fn browser_value(controller: &SettingsController, core: &Core) -> editor_core::Browser {
    match &core.settings().preferences().browser {
        editor_core::Browser::SystemDefault => editor_core::Browser::SystemDefault,
        editor_core::Browser::Named(name) => editor_core::Browser::Named(
            controller
                .installed_browsers
                .iter()
                .find(|browser| browser.eq_ignore_ascii_case(name))
                .unwrap_or(name)
                .clone(),
        ),
    }
}

pub fn browser_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> SelectMenu<editor_core::Browser> {
    let chosen = browser_value(controller, core);
    let change = Rc::clone(&emit);
    SelectMenu::new(
        *theme,
        Some(chosen.clone()),
        browser_entries(&controller.installed_browsers, &chosen),
        Rc::clone(&controller.browser_select),
        ui::CONTROL_WIDTH,
    )
    .on_change(move |browser| change(ViewAction::SetBrowser(browser)))
    .on_open_change(move |open| emit(ViewAction::BrowserMenu(open)))
}

fn browser_row(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<Row<Element>> {
    if controller.installed_browsers.is_empty() {
        return None;
    }
    let chosen = browser_value(controller, core);
    let change = Rc::clone(&emit);
    let select = Select::new(
        "settings-search-browser",
        *theme,
        Some(chosen.clone()),
        browser_entries(&controller.installed_browsers, &chosen),
        Rc::clone(&controller.browser_select),
    )
    .label("Search with")
    .on_change(move |browser| change(ViewAction::SetBrowser(browser)))
    .on_open_change(move |open| emit(ViewAction::BrowserMenu(open)))
    .build();
    Some(Row::setting(
        "Search with",
        "browser selected text web",
        ui::fixed(select),
    ))
}

fn font_entries() -> Vec<SelectEntry<&'static str>> {
    vec![
        SelectEntry::item("system", "System"),
        SelectEntry::item("spline", "Spline"),
        SelectEntry::item("artisan", "Artisan Neo"),
    ]
}

fn font_value(core: &Core) -> &'static str {
    match core.settings().preferences().fonts {
        editor_core::Fonts::Spline => "spline",
        editor_core::Fonts::System => "system",
        editor_core::Fonts::Artisan => "artisan",
    }
}

pub fn font_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> SelectMenu<&'static str> {
    let change = Rc::clone(&emit);
    SelectMenu::new(
        *theme,
        Some(font_value(core)),
        font_entries(),
        Rc::clone(&controller.font_select),
        ui::CONTROL_WIDTH,
    )
    .on_change(move |font| change(ViewAction::SetFont(font)))
    .on_open_change(move |open| emit(ViewAction::FontMenu(open)))
}

fn motion_entries() -> Vec<SelectEntry<Option<bool>>> {
    vec![
        SelectEntry::item(None, "System"),
        SelectEntry::item(Some(true), "On"),
        SelectEntry::item(Some(false), "Off"),
    ]
}

pub fn motion_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> SelectMenu<Option<bool>> {
    let change = Rc::clone(&emit);
    SelectMenu::new(
        *theme,
        Some(core.settings().preferences().reduced_motion),
        motion_entries(),
        Rc::clone(&controller.motion_select),
        ui::CONTROL_WIDTH,
    )
    .on_change(move |choice| change(ViewAction::SetReducedMotion(choice)))
    .on_open_change(move |open| emit(ViewAction::MotionMenu(open)))
}

fn appearance(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    Section::rows(
        "Appearance",
        Vec::from(appearance_rows(controller, theme, core, Rc::clone(emit))),
    )
}

fn appearance_rows(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> [Row<Element>; 5] {
    let preferences = core.settings().preferences();
    let send = Rc::clone(&emit);
    let appearance = SegmentedControl::new(
        "settings-theme",
        *theme,
        "Theme",
        preferences.theme,
        Segment::new(editor_core::ThemePreference::System, "System").glyph(Icon::Laptop),
    )
    .options([
        Segment::new(editor_core::ThemePreference::Light, "Light").glyph(Icon::Sun),
        Segment::new(editor_core::ThemePreference::Dark, "Dark").glyph(Icon::Moon),
    ])
    .carved()
    .on_change(move |value| send(ViewAction::SetTheme(value)))
    .build();
    let font_send = Rc::clone(&emit);
    let font_open = Rc::clone(&emit);
    let fonts = Select::new(
        "settings-font-set",
        *theme,
        Some(font_value(core)),
        font_entries(),
        Rc::clone(&controller.font_select),
    )
    .label("Fonts")
    .on_change(move |font| font_send(ViewAction::SetFont(font)))
    .on_open_change(move |open| font_open(ViewAction::FontMenu(open)))
    .build();
    let contrast_emit = Rc::clone(&emit);
    let contrast = Switch::new(
        "settings-higher-contrast",
        *theme,
        preferences.high_contrast.on(),
        "Higher contrast",
    )
    .on_change(move |enabled| contrast_emit(ViewAction::SetHighContrast(enabled)))
    .build();
    let motion_send = Rc::clone(&emit);
    let motion_open = Rc::clone(&emit);
    let motion = Select::new(
        "settings-reduce-motion",
        *theme,
        Some(preferences.reduced_motion),
        motion_entries(),
        Rc::clone(&controller.motion_select),
    )
    .label("Reduce motion")
    .on_change(move |choice| motion_send(ViewAction::SetReducedMotion(choice)))
    .on_open_change(move |open| motion_open(ViewAction::MotionMenu(open)))
    .build();
    [
        Row::setting("Theme", "dark light color mode", appearance),
        Row::setting(
            "Fonts",
            "family artisan neo mono sans spline typography",
            ui::fixed(fonts),
        ),
        Row::setting(
            "Scaling",
            "zoom size text bigger smaller accessibility",
            ui::fixed(zoom_select(
                controller,
                theme,
                preferences.zoom_percent,
                emit,
            )),
        ),
        Row::setting("Higher contrast", "borders accessibility", contrast),
        Row::setting(
            "Reduce motion",
            "animation accessibility",
            ui::fixed(motion),
        ),
    ]
}

fn zoom_entries() -> Vec<SelectEntry<u32>> {
    editor_ui::preferences::Zoom::offered()
        .map(|zoom| SelectEntry::item(zoom.percent(), format!("{}%", zoom.percent())))
        .collect()
}

pub fn zoom_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> SelectMenu<u32> {
    let chosen = core.settings().preferences().zoom_percent;
    let change = Rc::clone(&emit);
    SelectMenu::new(
        *theme,
        Some(chosen),
        zoom_entries(),
        Rc::clone(&controller.zoom_select),
        ui::CONTROL_WIDTH,
    )
    .on_change(move |percent| change(ViewAction::SetZoom(percent)))
    .on_open_change(move |open| emit(ViewAction::ZoomMenu(open)))
}

fn zoom_select(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    chosen: u32,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    let change = Rc::clone(&emit);
    Select::new(
        "settings-zoom",
        *theme,
        Some(chosen),
        zoom_entries(),
        Rc::clone(&controller.zoom_select),
    )
    .label("Scaling")
    .on_change(move |percent| change(ViewAction::SetZoom(percent)))
    .on_open_change(move |open| emit(ViewAction::ZoomMenu(open)))
    .build()
}

#[derive(PartialEq)]
struct ViewSnapshot {
    screen: Screen,
    account: editor_core::AccountPhase,
    account_error: Option<Problem>,
    local_forge: editor_core::LocalForge,
    machine_connections: Vec<(String, bool, bool)>,
    device_settings: ShownPreferences,
    installed_browsers: Vec<String>,
    device_settings_error: (bool, Option<Problem>),
    host_settings: Vec<Option<serde_json::Value>>,
    setting_failures: Vec<(SettingKey, super::preferences::SettingFailure)>,
    host_instance: Option<editor_core::HostInstance>,
    archive_loading: Option<(bool, bool, bool, Option<Problem>)>,
    archive_restoring: std::collections::HashSet<artisan_api::ThreadId>,
    archive_error: Option<Problem>,
    engine_busy: std::collections::BTreeSet<artisan_api::EngineId>,
    engine_cancelling: std::collections::BTreeSet<artisan_api::EngineId>,
    engine_errors: std::collections::HashMap<artisan_api::EngineId, Problem>,
    engine_versions: std::collections::HashSet<artisan_api::EngineId>,
    api_key_open: bool,
    skill_pending: std::collections::HashSet<String>,
    skill_error: Option<Problem>,
    engine_codes: std::collections::HashMap<artisan_api::EngineId, String>,
    mcp_editing: Option<super::extensions::McpEditing>,
    mcp_saving: bool,
    mcp_sign_ins: Vec<(String, editor_core::McpSignInPhase, Option<String>)>,
    mcp_error: Option<Problem>,
    mcp_fields: Vec<String>,
    browsers: Option<BrowserSnapshot>,
    prompt: (bool, bool, bool, bool, Option<Problem>),
    second_factor: String,
    menus: OpenMenus,
    gear: Option<Gear>,
}

type BrowserSnapshot = (
    Option<artisan_api::Browsers>,
    editor_core::BrowserPairing,
    Vec<editor_core::BrowserRemoval>,
);

type ShownPreferences = (
    [bool; 7],
    Option<bool>,
    editor_core::ThemePreference,
    u32,
    editor_core::Fonts,
    editor_core::Streaming,
    editor_core::Browser,
);

fn shown(preferences: &editor_core::EditorPreferences) -> ShownPreferences {
    (
        [
            preferences.notifications.on(),
            preferences.cache_warnings.on(),
            preferences.lower_refresh_rate.on(),
            preferences.graphics_vsync.on(),
            preferences.hide_bad_model_options.on(),
            preferences.show_all_models.on(),
            preferences.high_contrast.on(),
        ],
        preferences.reduced_motion,
        preferences.theme,
        preferences.zoom_percent,
        preferences.fonts,
        preferences.streaming,
        preferences.browser.clone(),
    )
}

impl ViewSnapshot {
    #[expect(
        clippy::too_many_lines,
        reason = "the snapshot compares all settings dispatch effects in one state"
    )]
    fn capture(controller: &SettingsController, core: &Core) -> Self {
        let host = core.active_host();
        let host_keys = [
            "retry_when_overloaded",
            "continue_after_usage_limit",
            "continue_after_restart",
            "suggestions",
            "you_should_know",
            "summary_titles",
            "artisan_system_prompt",
            artisan_api::THREAD_RETENTION_DAYS_KEY,
        ];
        let host_keys = host_keys
            .into_iter()
            .chain(artisan_api::EngineId::ALL.map(artisan_api::EngineId::enabled_setting))
            .chain(
                artisan_api::EngineId::ALL
                    .into_iter()
                    .flat_map(artisan_api::EngineId::behaviours)
                    .map(|option| option.declaration().key),
            );
        Self {
            screen: core.screen().clone(),
            account: core.account().phase().clone(),
            account_error: core.account().last_error().cloned(),
            local_forge: core.account().local_forge(),
            machine_connections: if matches!(core.screen(), Screen::Settings(SettingsPage::Hosts)) {
                core.account()
                    .machines()
                    .into_iter()
                    .map(|machine| {
                        let live = core.machine_live(&machine.id);
                        let connecting = core.machine_connecting(&machine.id);
                        (machine.id, live, connecting)
                    })
                    .collect()
            } else {
                Vec::new()
            },
            device_settings: shown(core.settings().preferences()),
            installed_browsers: controller.installed_browsers.clone(),
            device_settings_error: (
                core.settings().unreadable().is_some(),
                controller.editor_setting_error.clone(),
            ),
            host_settings: host_keys
                .map(|key| {
                    host.and_then(|host| {
                        host.setting(key).cloned().or_else(|| {
                            artisan_api::setting_decl(key)
                                .map(artisan_api::SettingDecl::default_value)
                        })
                    })
                })
                .collect(),
            setting_failures: host.map_or_else(Vec::new, |host| controller.setting_failures(host)),
            host_instance: host.map(HostData::instance),
            archive_loading: host.map(|host| {
                let page = host.thread_page(true);
                (
                    page.is_loading(),
                    page.at_latest(),
                    page.has_older(),
                    page.error().cloned(),
                )
            }),
            archive_restoring: controller.archive.restoring.clone(),
            archive_error: controller.archive.error.clone(),
            engine_busy: controller.engines.busy.clone(),
            engine_cancelling: controller.engines.cancelling.clone(),
            engine_errors: controller.engines.errors.clone(),
            engine_versions: controller.engines.choosing_version.clone(),
            api_key_open: controller.engines.api_key.is_some(),
            skill_pending: controller.skill_pending.clone(),
            skill_error: controller.skill_error.clone(),
            engine_codes: controller
                .engines
                .login_codes
                .iter()
                .map(|(engine, editor)| (*engine, editor.borrow().text().to_owned()))
                .collect(),
            mcp_editing: controller.extensions.editing.clone(),
            mcp_saving: controller.extensions.saving,
            mcp_sign_ins: host
                .into_iter()
                .flat_map(|host| {
                    let servers = match host.mcp_servers() {
                        Ok(servers) => servers,
                        Err(_shown_in_the_mcp_section) => &[],
                    };
                    servers.iter().filter_map(move |server| {
                        let name = server.name.clone();
                        core.mcp_sign_in(&host.id, &name).map(|sign_in| {
                            (
                                name.clone(),
                                sign_in.phase().clone(),
                                sign_in.authorize_url().map(str::to_owned),
                            )
                        })
                    })
                })
                .collect(),
            mcp_error: controller.extensions.error.clone(),
            mcp_fields: controller
                .mcp_editors
                .iter()
                .map(|editor| editor.borrow().text().to_owned())
                .collect(),
            browsers: host.map(|host| {
                let removals = host
                    .browsers()
                    .map_or(&[][..], artisan_api::Browsers::paired)
                    .iter()
                    .map(|browser| host.browser_removal(&browser.id))
                    .collect();
                (host.browsers().cloned(), host.browser_pairing(), removals)
            }),
            prompt: (
                controller.prompt.loaded,
                controller.prompt.pending,
                controller.prompt.newer,
                controller.reported_prompt_dirty,
                controller.prompt.error.clone(),
            ),
            second_factor: controller.sign_in.second_factor.borrow().text().to_owned(),
            menus: controller.reported_menus.clone(),
            gear: controller.gear.clone(),
        }
    }
}

pub fn gear_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<(String, ActionMenu<ViewAction>)> {
    let gear = controller.gear.clone()?;
    let entries = match &gear {
        Gear::Computer(id) => {
            let open = core.machine_live(id).then(|| {
                [
                    Entry::Item(MenuItem::new(
                        ViewAction::ForgeOpen(id.clone()),
                        "Open computer",
                        Icon::Laptop,
                    )),
                    Entry::Separator,
                ]
            });
            open.into_iter()
                .flatten()
                .chain([Entry::Item(
                    MenuItem::new(
                        ViewAction::ForgeRemove(id.clone()),
                        "Delete computer",
                        Icon::Trash,
                    )
                    .danger(),
                )])
                .collect()
        }
        Gear::Mcp(server) => {
            let signed_in = core.active_host().is_some_and(|host| {
                host.settings.mcp_auth().is_ok_and(|auth| {
                    auth.get(&server.name) == Some(&artisan_api::McpAuthStatus::SignedIn)
                })
            });
            let mut entries = Vec::new();
            if signed_in {
                entries.push(Entry::Item(MenuItem::new(
                    ViewAction::McpSignOut(server.name.clone()),
                    "Sign out",
                    Icon::Logout,
                )));
            }
            entries.push(Entry::Item(MenuItem::new(
                ViewAction::McpOpen(Some(server.clone())),
                "Edit server",
                Icon::Pencil,
            )));
            entries.push(Entry::Separator);
            entries.push(Entry::Item(
                MenuItem::new(
                    ViewAction::McpRemove(server.clone()),
                    "Delete server",
                    Icon::Trash,
                )
                .danger(),
            ));
            entries
        }
        Gear::Memory(key) => super::memory_view::gear_entries(key),
        Gear::Skill(_) => vec![Entry::Item(MenuItem::new(
            ViewAction::Navigate(Screen::Marketplace),
            "Open Marketplace",
            Icon::FileText,
        ))],
        Gear::Browser(browser) => super::browser_view::forge_of(core, browser)
            .map(|host| {
                Entry::Item(
                    MenuItem::new(
                        ViewAction::RemoveBrowser(host.instance(), browser.clone()),
                        "Remove browser",
                        Icon::Trash,
                    )
                    .danger(),
                )
            })
            .into_iter()
            .collect(),
        Gear::Account(_) | Gear::PooledAccount(..) | Gear::AddAccount(_) => {
            super::engine_view::gear_entries(&gear)
        }
    };
    let pick = Rc::clone(&emit);
    Some((
        gear.key(),
        ActionMenu::new(
            *theme,
            entries,
            move |action| pick(action),
            move || emit(ViewAction::Gear(None)),
        ),
    ))
}

pub fn engine_version_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<(String, SelectMenu<String>)> {
    let engine = controller.open_version_select()?;
    let status = core.active_host()?.engines.get(&engine)?;
    Some((
        super::engine_view::version_key(engine),
        super::engine_view::version_menu(controller, status, theme, emit),
    ))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn setup_speech(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    ui::column()
        .children(
            super::speech_view::body(controller, core, theme, emit)
                .into_iter()
                .map(|section| section_view(theme, section)),
        )
        .build()
}

pub fn setup_appearance(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let [theme_row, font, scale, _, _] = appearance_rows(controller, theme, core, emit);
    [theme_row, font, scale]
        .into_iter()
        .flat_map(|row| row_view(theme, row, false))
        .collect()
}

pub fn setup_account(
    controller: &SettingsController,
    status: &artisan_api::EngineStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    super::engine_view::setup(controller, status, theme, emit)
}
