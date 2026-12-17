pub use super::browser_view::PairingDialog;
#[cfg(not(target_arch = "wasm32"))]
pub use super::microphone::{KeptAction, VoiceSetup};
#[cfg(not(target_arch = "wasm32"))]
pub use super::speech_view::microphone_menu;
pub use super::speech_view::speech_menu;
use std::rc::Rc;

use artisan_account::network::RelayQuota;

use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};

use super::{
    about::BuildInfo,
    controller::{Gear, Menu, OpenMenus, SettingsController},
    preferences::SettingKey,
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
    kit::{ButtonTone, Space, Spaced, TextRole, Tone},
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
    Navigate(Screen),
    SearchChanged,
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
    AccountProvider(editor_core::account::Provider),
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
    ForgeEnroll,
    ForgeConfirm,
    ForgeRefresh,
    ForgeClaim,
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
    McpSignIn(String),
    McpCancelSignIn(String),
    McpSignOut(String),
    PairBrowser(editor_core::HostInstance),
    DismissBrowserPairing(editor_core::HostInstance),
    RemoveBrowser(editor_core::HostInstance, artisan_api::BrowserId),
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
    SpeechMenu(bool),
    #[cfg(not(target_arch = "wasm32"))]
    MicrophoneMenu(bool),
    #[cfg(not(target_arch = "wasm32"))]
    ChooseMicrophone(editor_speech::input::Input),
    #[cfg(not(target_arch = "wasm32"))]
    SetVoice(bool),
    SetTelemetry(bool),
    Speak(editor_speech::Language),
    SetFont(&'static str),
    SetDarkMode(bool),
    SetTheme(editor_core::ThemePreference),
    SetShowAllModels(bool),
    SetHideBadModelOptions(bool),
    SetCuratedModels(bool),
    SetHighContrast(bool),
    ZoomMenu(bool),
    SetZoom(u32),
    StreamingMenu(bool),
    SetStreaming(&'static str),
    ArtworkMenu(bool),
    SetArtwork(editor_core::DisplayedArtwork),
    SetFrameRate(bool),
    SetVsync(bool),
    SetNotifications(bool),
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
            | ViewAction::AccountProvider(_)
            | ViewAction::OpenUrl(_)
            | ViewAction::ExportDiagnostics
            | ViewAction::CopyText(_)
    ) {
        return false;
    }
    if matches!(action, ViewAction::SearchChanged) {
        if !controller.search_editor.borrow().text().trim().is_empty()
            && let Some(host) = core.active_host().map(|host| host.id.clone())
            && let Some(host) = core.host_mut(&host)
        {
            host.load_skill_catalog(false);
        }
        return true;
    }
    if matches!(
        action,
        ViewAction::PromptPresentationChanged
            | ViewAction::McpPresentationChanged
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
    let before = ViewSnapshot::capture(controller, core);
    match action {
        #[cfg(not(target_arch = "wasm32"))]
        ViewAction::KeptSpeech(id, action) => return controller.kept_model(id, action),
        ViewAction::DownloadSpeech(id) => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                controller.use_model(core, id);
                return true;
            }
            #[cfg(target_arch = "wasm32")]
            unreachable!("native model download {id:?} dispatched in a browser");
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
        ViewAction::ForgeEnroll => core.account_mut().enroll_this_forge(),
        ViewAction::ForgeConfirm => core.account_mut().confirm_forge(),
        ViewAction::ForgeRefresh => core.account_mut().refresh_local_forge(),
        ViewAction::ForgeClaim => controller.claim_forge(core),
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
        ViewAction::EngineEdited
        | ViewAction::EnginePresentationChanged
        | ViewAction::AccountEdited
        | ViewAction::AccountProvider(_)
        | ViewAction::AccountPresentationChanged
        | ViewAction::McpEdited
        | ViewAction::McpPresentationChanged
        | ViewAction::PromptChanged
        | ViewAction::PromptPresentationChanged
        | ViewAction::OpenUrl(_)
        | ViewAction::SearchChanged
        | ViewAction::ExportDiagnostics
        | ViewAction::CopyText(_) => {}
        ViewAction::McpSignIn(server) => controller.sign_in_mcp(core, &server),
        ViewAction::McpCancelSignIn(server) => controller.cancel_mcp_sign_in(core, &server),
        ViewAction::McpSignOut(server) => controller.sign_out_mcp(core, server),
        ViewAction::PairBrowser(instance) => {
            if let Some(id) = core.active_host().map(|host| host.id.clone())
                && let Some(host) = core.host_mut_if_instance(&id, instance)
            {
                host.pair_browser();
            }
        }
        ViewAction::DismissBrowserPairing(instance) => {
            if let Some(id) = core.active_host().map(|host| host.id.clone())
                && let Some(host) = core.host_mut_if_instance(&id, instance)
            {
                host.dismiss_browser_pairing();
            }
        }
        ViewAction::RemoveBrowser(instance, browser) => {
            if let Some(id) = core.active_host().map(|host| host.id.clone())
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
        ViewAction::SetVoice(enabled) => {
            controller.set_editor_setting(core, "voice_enabled", enabled.into());
            return true;
        }
        ViewAction::SetTelemetry(enabled) => {
            if !core.account().is_local() {
                controller.set_editor_setting(core, "telemetry", enabled.into());
            }
            return true;
        }
        ViewAction::SpeechMenu(open) => controller.reported_menus.report(Menu::Speech, open),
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
            controller.set_editor_setting(core, "curated_models", curated.into());
        }
        ViewAction::SetHighContrast(choice) => {
            controller.set_editor_setting(core, "high_contrast", choice.into());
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
        ViewAction::SetFrameRate(enabled) => {
            controller.set_editor_setting(core, "lower_refresh_rate", enabled.into());
        }
        ViewAction::SetVsync(enabled) => {
            controller.set_editor_setting(core, "graphics_vsync", enabled.into());
        }
        ViewAction::SetNotifications(enabled) => {
            controller.set_editor_setting(core, "notifications", enabled.into());
        }
        ViewAction::SetRelayEnabled(enabled) => core.account_mut().set_relay_enabled(enabled),
        ViewAction::ReloadSettings => controller.reload_editor_settings(core),
        ViewAction::SetHostSetting(host, instance, key, enabled) => {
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

#[expect(
    clippy::too_many_lines,
    reason = "routes every settings page and wraps it in the shared frame"
)]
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
    let search = controller
        .search_editor
        .borrow()
        .text()
        .trim()
        .to_lowercase();
    if !search.is_empty() {
        let results = settings_search(controller, core, theme, &search, &emit);
        return frame(
            controller,
            theme,
            results,
            "settings-search-results".to_owned(),
            Fit::Content,
        );
    }
    let forge_backed = matches!(
        page.parent(),
        SettingsPage::Threads | SettingsPage::Extensions | SettingsPage::Engine(_)
    ) || page == SettingsPage::GlobalPrompt;
    if forge_backed && let Some(outage) = core.active_host().and_then(HostData::outage) {
        return frame(
            controller,
            theme,
            ui::section(
                theme,
                page.label(),
                None,
                ui::card(
                    theme,
                    vec![ui::row_of(
                        theme,
                        ui::desc(theme, unavailable(&outage)),
                        None,
                        false,
                    )],
                ),
            ),
            format!("settings-screen-{page:?}"),
            Fit::Content,
        );
    }
    if page == SettingsPage::GlobalPrompt && core.active_host().is_some() {
        return frame(
            controller,
            theme,
            prompt(controller, core, theme, emit),
            format!("settings-screen-{page:?}"),
            Fit::Viewport,
        );
    }
    let emit_for_error = Rc::clone(&emit);
    let content = match (page.parent(), core.active_host()) {
        (SettingsPage::General, _) if page == SettingsPage::General => ui::column()
            .child(appearance(controller, theme, core, Rc::clone(&emit)))
            .child(interface(controller, theme, core, Rc::clone(&emit)))
            .child(performance(controller, theme, core, emit))
            .build(),
        (SettingsPage::General, _)
            if page == SettingsPage::Section(SettingsSection::Appearance) =>
        {
            appearance(controller, theme, core, emit)
        }
        (SettingsPage::General, _) if page == SettingsPage::Section(SettingsSection::Streaming) => {
            streaming(controller, theme, core, emit)
        }
        (SettingsPage::General, _)
            if page == SettingsPage::Section(SettingsSection::Performance) =>
        {
            performance(controller, theme, core, emit)
        }
        (SettingsPage::General, _)
            if page == SettingsPage::Section(SettingsSection::Notifications) =>
        {
            notifications(theme, core, emit)
        }
        (SettingsPage::Threads, Some(host))
            if page == SettingsPage::Threads
                || page == SettingsPage::Section(SettingsSection::Archive) =>
        {
            let mut content = ui::column();
            if page == SettingsPage::Threads {
                content = content
                    .child(thread_section(
                        theme,
                        host,
                        ThreadSection::Automation,
                        &emit,
                    ))
                    .child(subagents(controller, theme, host, &emit))
                    .child(thread_section(
                        theme,
                        host,
                        ThreadSection::Assistance,
                        &emit,
                    ));
            }
            content
                .child(super::archive_view::cleanup(
                    controller,
                    host,
                    theme,
                    Rc::clone(&emit),
                ))
                .child(super::archive_view::archived(
                    controller, host, theme, &emit,
                ))
                .build()
        }
        (SettingsPage::Threads, Some(host))
            if page == SettingsPage::Section(SettingsSection::Automation) =>
        {
            ui::column()
                .child(thread_section(
                    theme,
                    host,
                    ThreadSection::Automation,
                    &emit,
                ))
                .child(subagents(controller, theme, host, &emit))
                .build()
        }
        (SettingsPage::Threads, Some(host))
            if page == SettingsPage::Section(SettingsSection::Assistance) =>
        {
            thread_section(theme, host, ThreadSection::Assistance, &emit)
        }
        (SettingsPage::Extensions, Some(host))
            if page == SettingsPage::Extensions
                || page == SettingsPage::Section(SettingsSection::McpServers) =>
        {
            let mut content = ui::column().child(super::mcp_view::section(
                controller,
                core,
                host,
                theme,
                Rc::clone(&emit),
            ));
            if page == SettingsPage::Extensions {
                content = content
                    .child(skills_section(controller, host, theme, &emit))
                    .child(super::browser_view::section(
                        controller,
                        host,
                        theme,
                        core.clock().timestamp(),
                        &emit,
                    ));
            }
            content.build()
        }
        (SettingsPage::Extensions, Some(host))
            if page == SettingsPage::Section(SettingsSection::Skills) =>
        {
            skills_section(controller, host, theme, &emit)
        }
        (SettingsPage::Extensions, Some(host))
            if page == SettingsPage::Section(SettingsSection::Browser) =>
        {
            super::browser_view::section(controller, host, theme, core.clock().timestamp(), &emit)
        }
        (SettingsPage::Engine(engine), Some(host)) => {
            super::engine_view::page(controller, host, engine, page, theme, &emit)
        }
        (SettingsPage::Account, _) => {
            super::account_view::page(controller, core, theme, account, &emit)
        }
        (SettingsPage::About, _) => about(controller, theme, build_info, &emit),
        (SettingsPage::Speech, _) => super::speech_view::page(controller, core, theme, &emit),
        (SettingsPage::Hosts, _) => hosts(controller, theme, core, &emit),
        _ => ui::section(
            theme,
            page.label(),
            None,
            ui::card(
                theme,
                vec![ui::row_of(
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
                )],
            ),
        ),
    };
    let host_failures = core
        .active_host()
        .and_then(|host| host_setting_failures(controller, host, theme, &emit_for_error));
    let content = match (
        page.parent(),
        device_settings_error(controller, core, theme, emit_for_error),
        host_failures,
    ) {
        (SettingsPage::General, Some(error), _) => ui::column().child(error).child(content).build(),
        (
            SettingsPage::Threads | SettingsPage::Extensions | SettingsPage::Engine(_),
            _,
            Some(failures),
        ) => ui::column().child(failures).child(content).build(),
        _ => content,
    };
    frame(
        controller,
        theme,
        content,
        format!("settings-screen-{page:?}"),
        Fit::Content,
    )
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

#[expect(
    clippy::too_many_lines,
    reason = "the search builds live controls and links from one settings catalog"
)]
fn settings_search(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    search: &str,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let matches = |terms: &str| {
        search
            .split_whitespace()
            .all(|word| terms.to_lowercase().contains(word))
    };
    let mut results = Vec::new();
    for (group, rows) in [
        (
            "Appearance",
            Vec::from(appearance_rows(controller, theme, core, Rc::clone(emit))),
        ),
        (
            "Interface & Models",
            Vec::from(interface_rows(controller, theme, core, Rc::clone(emit))),
        ),
        (
            "Performance",
            performance_rows(controller, theme, core, Rc::clone(emit)),
        ),
    ] {
        let rows: Vec<_> = rows
            .into_iter()
            .filter_map(|(terms, row)| matches(&format!("general {group} {terms}")).then_some(row))
            .collect();
        if !rows.is_empty() {
            results.push(ui::section(theme, group, None, ui::card(theme, rows)));
        }
    }
    if let Some(host) = core.active_host() {
        results.extend(search_host_controls(
            controller, host, theme, emit, &matches,
        ));
    }
    let mut links = Vec::new();
    for (terms, label, target) in [
        (
            "profile identity account avatar",
            "Account",
            SettingsPage::Account,
        ),
        (
            "computers forges machines pairing relay",
            "Computers",
            SettingsPage::Hosts,
        ),
        (
            "threads restore archive retention cleanup",
            "Threads",
            SettingsPage::Threads,
        ),
        (
            "system global prompt instructions",
            "Global Prompt",
            SettingsPage::GlobalPrompt,
        ),
        (
            "mcp servers tools extensions",
            "MCPs",
            SettingsPage::Section(SettingsSection::McpServers),
        ),
        (
            "skills extensions marketplace",
            "Skills",
            SettingsPage::Section(SettingsSection::Skills),
        ),
        (
            "browser extension chrome helium edge brave chromium pair tabs",
            "Browser",
            SettingsPage::Section(SettingsSection::Browser),
        ),
        (
            "about build version diagnostics licences licenses",
            "About",
            SettingsPage::About,
        ),
    ] {
        if matches(terms) && !(core.account().is_local() && target == SettingsPage::Hosts) {
            let send = Rc::clone(emit);
            links.push(ui::row(
                theme,
                label,
                "",
                Some(ui::button(
                    theme,
                    format!("settings-search-{target:?}"),
                    "Open",
                    ButtonTone::Quiet,
                    false,
                    move || send(ViewAction::Navigate(Screen::Settings(target))),
                )),
            ));
        }
    }
    if !links.is_empty() {
        results.push(ui::section(theme, "Pages", None, ui::card(theme, links)));
    }
    if let Some(host) = core.active_host() {
        let mut engines = Vec::new();
        for status in host.engines.values() {
            let name = status.engine.display_name();
            let terms = if status.engine == artisan_api::EngineId::Codex {
                format!("{name} engine account version install API key")
            } else {
                format!("{name} engine account version install")
            };
            if matches(&terms)
                || status.engine.behaviours().iter().any(|option| {
                    matches(&format!("{name} Behaviour {}", option.declaration().label))
                })
            {
                let send = Rc::clone(emit);
                let engine = status.engine;
                engines.push(ui::row(
                    theme,
                    name,
                    "",
                    Some(ui::button(
                        theme,
                        format!("settings-search-{engine}"),
                        "Open",
                        ButtonTone::Quiet,
                        false,
                        move || {
                            send(ViewAction::Navigate(Screen::Settings(
                                SettingsPage::Engine(engine),
                            )));
                        },
                    )),
                ));
            }
        }
        if !engines.is_empty() {
            results.push(ui::section(
                theme,
                "Engines",
                None,
                ui::card(theme, engines),
            ));
        }
    }
    if results.is_empty() {
        results.push(ui::card(
            theme,
            vec![ui::note(
                theme,
                &format!("No settings matching “{}”.", search.trim()),
            )],
        ));
    }
    ui::column().children(results).build()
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
        | editor_core::Outage::MachineOffline { .. } => {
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
) -> Element {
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
    let licences = licence_list(controller, theme, build, emit);
    ui::column()
        .child(ui::section(
            theme,
            "Build",
            None,
            ui::card(theme, build_rows),
        ))
        .child(ui::section(theme, "Licences", None, licences))
        .build()
}

const RELAY_USAGE_TITLE: &str = "Monthly quota for your plan";

fn relay_rows(theme: &ArtisanTheme, core: &Core, emit: &Rc<dyn Fn(ViewAction)>) -> Vec<Element> {
    let emit = Rc::clone(emit);
    let switch = Switch::new(
        "settings-switch-relay",
        *theme,
        core.account().relay_enabled(),
        "Artisan Datagram Relay",
    )
    .on_change(move |enabled| emit(ViewAction::SetRelayEnabled(enabled)))
    .build();
    let mut rows = vec![ui::row(
        theme,
        "Artisan Datagram Relay",
        "Reach your machines from anywhere. End-to-end encrypted.",
        Some(switch),
    )];
    if let Some(quota) = core.account().relay_quota() {
        rows.push(relay_usage(theme, quota));
    }
    rows
}

fn relay_usage(theme: &ArtisanTheme, quota: &RelayQuota) -> Element {
    let amount = format!(
        "{} of {}",
        relay_bytes(quota.bytes_used),
        relay_bytes(quota.bytes_limit),
    );
    let heading = Container::new()
        .spaced(Space::S24)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::SPACE_BETWEEN),
        )
        .child(ui::label(theme, RELAY_USAGE_TITLE))
        .child(ui::typed(theme, ui::DESC, Ink::Muted, amount))
        .build();
    let bar = editor_ui::progress::bar(
        theme,
        f64::from(quota.used_percent()),
        editor_ui::progress::HEIGHT,
    )
    .aria_label(RELAY_USAGE_TITLE);
    ui::block(
        ui::stack_gap(10.0)
            .child(heading)
            .child(Container::new().child(bar).build())
            .build(),
    )
}

fn relay_bytes(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    let (unit, name) = if bytes >= GIB {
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
) -> Element {
    let relay = ui::section(
        theme,
        "Artisan Datagram Relay",
        None,
        ui::card(theme, relay_rows(theme, core, emit)),
    );
    let enrolled = core.account().machines();
    let open: Vec<_> = core
        .hosts()
        .filter(|(config, _)| !enrolled.iter().any(|machine| machine.id == config.id.0))
        .map(|(config, host)| {
            let (status, ink) = match &host.status {
                editor_core::ConnectionStatus::Live => ("Connected", Ink::Success),
                editor_core::ConnectionStatus::Connecting
                | editor_core::ConnectionStatus::Reconnecting { .. } => ("Connecting…", Ink::Muted),
                editor_core::ConnectionStatus::Offline { .. } => ("Disconnected", Ink::Danger),
            };
            ui::row(
                theme,
                config.name.clone(),
                "",
                Some(ui::line(theme, TextRole::Label, ink, status)),
            )
        })
        .collect();
    let mut content = ui::column()
        .child(relay)
        .children(super::account_view::computers(
            controller, core, theme, emit,
        ));
    if !open.is_empty() {
        content = content.child(ui::section(
            theme,
            "Open Forges",
            None,
            ui::card(theme, open),
        ));
    }
    content.build()
}

fn notifications(theme: &ArtisanTheme, core: &Core, emit: Rc<dyn Fn(ViewAction)>) -> Element {
    let enabled = core.settings().preferences().notifications.on();
    let control = Switch::new("settings-switch-notify", *theme, enabled, "Notify me")
        .on_change(move |enabled| emit(ViewAction::SetNotifications(enabled)))
        .build();
    let row = ui::row(
        theme,
        "Notify me",
        "Uses your system's notifications to tell you when a thread finishes, needs attention or fails.",
        Some(control),
    );
    ui::section(theme, "Notifications", None, ui::card(theme, vec![row]))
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
) -> Element {
    let (title, entries) = thread_controls(section);
    let rows = entries
        .iter()
        .map(|&(id, switch, label, _)| host_switch(theme, host, switch, id, label, emit))
        .collect();
    ui::section(theme, title, None, ui::card(theme, rows))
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
) -> Element {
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
    let row = ui::row(theme, "Concurrent subagents", "", Some(ui::fixed(select)));
    ui::section(theme, "Subagents", None, ui::card(theme, vec![row]))
}

fn host_switch(
    theme: &ArtisanTheme,
    host: &HostData,
    switch: HostSwitch,
    id: &str,
    label: &str,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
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
    ui::row(theme, label, "", Some(control))
}

fn search_host_controls(
    controller: &SettingsController,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
    matches: &impl Fn(&str) -> bool,
) -> Vec<Element> {
    let mut sections = Vec::new();
    for section in [ThreadSection::Automation, ThreadSection::Assistance] {
        let (title, entries) = thread_controls(section);
        let rows: Vec<_> = entries
            .iter()
            .filter(|&&(_, _, label, description)| {
                matches(&format!("threads {title} {label} {description}"))
            })
            .map(|&(id, switch, label, _)| host_switch(theme, host, switch, id, label, emit))
            .collect();
        if !rows.is_empty() {
            sections.push(ui::section(theme, title, None, ui::card(theme, rows)));
        }
    }
    if matches("threads subagents concurrent parallel agents limit maximum unlimited engines") {
        sections.push(subagents(controller, theme, host, emit));
    }
    if matches("threads delete inactive threads retention cleanup archive days") {
        sections.push(super::archive_view::cleanup(
            controller,
            host,
            theme,
            Rc::clone(emit),
        ));
    }
    let prompt_label = "System prompt for Artisan Editor";
    if matches(&format!(
        "{prompt_label} forge global prompt built-in instructions"
    )) {
        let row = host_switch(
            theme,
            host,
            HostSwitch::ArtisanSystemPrompt,
            "settings-artisan-system-prompt",
            prompt_label,
            emit,
        );
        sections.push(ui::section(
            theme,
            "Global Prompt",
            None,
            ui::card(theme, vec![row]),
        ));
    }
    if let Ok(servers) = host.mcp_servers() {
        let rows: Vec<_> = servers
            .iter()
            .filter(|server| matches(&format!("mcp server tool {}", server.name)))
            .map(|server| {
                ui::row(
                    theme,
                    server.name.clone(),
                    "",
                    Some(super::mcp_view::toggle(
                        controller, host, server, theme, emit,
                    )),
                )
            })
            .collect();
        if !rows.is_empty() {
            sections.push(ui::section(theme, "MCPs", None, ui::card(theme, rows)));
        }
    }
    if let Some(catalog) = host.skill_catalog() {
        let rows: Vec<_> = catalog
            .iter()
            .filter(|skill| {
                skill.origin != artisan_api::SkillOrigin::Discovered
                    && matches(&format!("skills marketplace {}", skill.name))
            })
            .map(|skill| skill_row(controller, host, skill, theme, emit))
            .collect();
        if !rows.is_empty() {
            sections.push(ui::section(theme, "Skills", None, ui::card(theme, rows)));
        }
    }
    sections
}

fn skill_row(
    controller: &SettingsController,
    host: &HostData,
    skill: &artisan_api::CatalogSkill,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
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
            move || open(ViewAction::Gear(Some(chosen.clone()))),
        ))
        .build();
    ui::row(theme, skill.name.clone(), "", Some(controls))
}

fn skills_section(
    controller: &SettingsController,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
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
        rows.push(ui::problem(theme, "settings-skills-load", problem).build());
        rows.push(ui::button(
            theme,
            "settings-skills-retry",
            "Try again",
            ButtonTone::Quiet,
            false,
            move || retry(ViewAction::ReloadSkills),
        ));
    } else if rows.is_empty() {
        rows.push(ui::note(
            theme,
            if host.catalog_load().loading {
                "Loading skills…"
            } else {
                "No skills installed."
            },
        ));
    }
    if let Some(problem) = &controller.skill_error {
        rows.push(ui::problem(theme, "settings-skills-mutation", problem).build());
    }
    ui::section(theme, "Skills", Some(action), ui::card(theme, rows))
}

#[expect(
    clippy::too_many_lines,
    reason = "the prompt page coordinates load and save controls with the editor"
)]
fn prompt(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    let form = &controller.prompt;
    let notify = Rc::clone(&emit);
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
    let built_in = core.active_host().map(|host| {
        host_switch(
            theme,
            host,
            HostSwitch::ArtisanSystemPrompt,
            "settings-artisan-system-prompt",
            "System prompt for Artisan Editor",
            &emit,
        )
    });
    let setting_failures = core
        .active_host()
        .and_then(|host| host_setting_failures(controller, host, theme, &emit));
    let page = ui::column()
        .style(Style::new().flex_grow(1.0))
        .children(setting_failures)
        .children(
            built_in.map(|row| ui::section(theme, "Built-in", None, ui::card(theme, vec![row]))),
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
        .child(prompt_reconciliation(controller, core, theme, &emit));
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
        let send = Rc::clone(&emit);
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
        let send = Rc::clone(&emit);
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
    let status = ui::desc(theme, form.status(&text)).with_key("settings-global-prompt-status");
    actions = actions.child(ui::button(
        theme,
        "settings-global-prompt-save",
        "Save",
        ButtonTone::Primary,
        !form.loaded || !dirty || form.pending || form.newer,
        move || emit(ViewAction::SavePrompt),
    ));
    let card = ui::filled_card(
        theme,
        body,
        ui::row_of(theme, status, Some(actions.build()), true),
    );
    page.child(ui::filled_section(theme, "Global Prompt", card))
        .build()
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
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    ui::section(
        theme,
        "Performance",
        None,
        ui::card(
            theme,
            performance_rows(controller, theme, core, emit)
                .into_iter()
                .map(|(_, row)| row)
                .collect(),
        ),
    )
}

fn performance_rows(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Vec<(&'static str, Element)> {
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
        rows.push((
            "refresh rate display monitor fps 60 hz",
            ui::row(theme, "Refresh rate", "", Some(rates)),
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
    rows.push((
        "vsync v-sync vertical sync gpu",
        ui::row(theme, "V-Sync", "", Some(vsync)),
    ));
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

fn streaming(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    ui::section(
        theme,
        "Text streaming",
        None,
        ui::card(theme, vec![streaming_row(controller, theme, core, emit)]),
    )
}

fn streaming_row(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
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
    ui::row(theme, "Text streaming", "", Some(ui::fixed(select)))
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
        ui::CONTROL_WIDTH,
    )
    .on_change(move |artwork| change(ViewAction::SetArtwork(artwork)))
    .on_open_change(move |open| emit(ViewAction::ArtworkMenu(open)))
}

fn artwork_row(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    let change = Rc::clone(&emit);
    let chosen = core.settings().preferences().displayed_artwork;
    let select = Select::new(
        "settings-displayed-artwork",
        *theme,
        Some(chosen),
        artwork_entries(controller),
        Rc::clone(&controller.artwork_select),
    )
    .label("Displayed artwork")
    .on_change(move |artwork| change(ViewAction::SetArtwork(artwork)))
    .on_open_change(move |open| emit(ViewAction::ArtworkMenu(open)))
    .build();
    ui::row(theme, "Displayed artwork", "", Some(ui::fixed(select)))
}

fn interface(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    let rows = interface_rows(controller, theme, core, emit);
    ui::section(
        theme,
        "Interface & Models",
        None,
        ui::card(theme, rows.into_iter().map(|(_, row)| row).collect()),
    )
}

fn interface_rows(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> [(&'static str, Element); 4] {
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
    let curated = Switch::new(
        "settings-switch-models",
        *theme,
        !preferences.show_all_models.on() && preferences.hide_bad_model_options.on(),
        "Curated models",
    )
    .on_change({
        let emit = Rc::clone(&emit);
        move |value| emit(ViewAction::SetCuratedModels(value))
    })
    .build();
    [
        (
            "text streaming smooth swift",
            streaming_row(controller, theme, core, Rc::clone(&emit)),
        ),
        (
            "displayed artwork painting photograph picture engraving background",
            artwork_row(controller, theme, core, emit),
        ),
        (
            "system notifications notify alerts",
            ui::row(theme, "System notifications", "", Some(notifications)),
        ),
        (
            "curated models model picker show all",
            ui::row(theme, "Curated models", "", Some(curated)),
        ),
    ]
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

fn appearance(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    let rows = appearance_rows(controller, theme, core, emit);
    ui::section(
        theme,
        "Appearance",
        None,
        ui::card(theme, rows.into_iter().map(|(_, row)| row).collect()),
    )
}

fn appearance_rows(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> [(&'static str, Element); 4] {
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
    [
        (
            "theme dark light color",
            ui::row(theme, "Theme", "", Some(appearance)),
        ),
        (
            "fonts font family artisan neo mono sans spline typography",
            ui::row(theme, "Fonts", "", Some(ui::fixed(fonts))),
        ),
        (
            "scaling zoom scale size text bigger smaller accessibility",
            ui::row(
                theme,
                "Scaling",
                "",
                Some(ui::fixed(zoom_select(
                    controller,
                    theme,
                    preferences.zoom_percent,
                    emit,
                ))),
            ),
        ),
        (
            "higher contrast borders accessibility",
            ui::row(theme, "Higher contrast", "", Some(contrast)),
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
    forge_code: String,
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
    [bool; 6],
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
            forge_code: controller.forge_code.borrow().text().to_owned(),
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
        Gear::Skill(_) => vec![Entry::Item(MenuItem::new(
            ViewAction::Navigate(Screen::Marketplace),
            "Open Marketplace",
            Icon::FileText,
        ))],
        Gear::Browser(browser) => core
            .active_host()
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
) -> Option<SelectMenu<String>> {
    let Screen::Settings(SettingsPage::Engine(engine)) = core.screen() else {
        return None;
    };
    let status = core.active_host()?.engines.get(engine)?;
    Some(super::engine_view::version_menu(
        controller, status, theme, emit,
    ))
}

pub fn setup_speech(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    super::speech_view::body(controller, core, theme, emit)
}

pub fn setup_appearance(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let [(_, theme_row), (_, font), (_, scale), _] = appearance_rows(controller, theme, core, emit);
    vec![theme_row, font, scale]
}

pub fn setup_account(
    controller: &SettingsController,
    status: &artisan_api::EngineStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    super::engine_view::setup(controller, status, theme, emit)
}
