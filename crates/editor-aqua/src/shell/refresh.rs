use crate::core::{HostChange, SummaryChange, ThreadChange};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Workspace,
    Page,
    SidebarFrame,
    Header,
    Title,
    Transcript,
    Composer,
    Navigator,
    SidePanel,
    Sidebar,
    Settings,
    Palette,
    Preview,
    Dialogs,
    Cover,
}

impl Section {
    pub const ALL: [Self; 15] = [
        Self::Workspace,
        Self::Page,
        Self::SidebarFrame,
        Self::Header,
        Self::Title,
        Self::Transcript,
        Self::Composer,
        Self::Navigator,
        Self::SidePanel,
        Self::Sidebar,
        Self::Settings,
        Self::Palette,
        Self::Preview,
        Self::Dialogs,
        Self::Cover,
    ];

    const fn bit(self) -> u16 {
        1 << self as u16
    }

    const fn extent(self) -> u16 {
        match self {
            Self::Workspace => u16::MAX,
            Self::Page => {
                Self::Page.bit()
                    | Self::Transcript.bit()
                    | Self::Composer.bit()
                    | Self::Navigator.bit()
                    | Self::SidePanel.bit()
            }
            Self::SidebarFrame => Self::SidebarFrame.bit() | Self::Sidebar.bit(),
            Self::Header => Self::Header.bit() | Self::Title.bit(),
            Self::Title
            | Self::Transcript
            | Self::Composer
            | Self::Navigator
            | Self::SidePanel
            | Self::Sidebar
            | Self::Settings
            | Self::Palette
            | Self::Preview
            | Self::Dialogs
            | Self::Cover => self.bit(),
        }
    }

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.extent() & other.bit() != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Refreshed,
    NotMounted,
    Structural(Section),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Refresh(u16);

impl std::fmt::Debug for Refresh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.sections()).finish()
    }
}

impl Refresh {
    pub const NOTHING: Self = Self(0);

    #[must_use]
    pub const fn of(sections: &[Section]) -> Self {
        let mut extent = 0;
        let mut index = 0;
        while index < sections.len() {
            extent |= sections[index].extent();
            index += 1;
        }
        Self(extent)
    }

    #[must_use]
    pub const fn merge(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub const fn covers(self, section: Section) -> bool {
        self.0 & section.bit() != 0
    }

    pub fn sections(self) -> impl Iterator<Item = Section> {
        Section::ALL.into_iter().filter(move |section| {
            self.covers(*section)
                && !Section::ALL.into_iter().any(|wider| {
                    wider != *section && self.covers(wider) && wider.contains(*section)
                })
        })
    }

    #[must_use]
    pub fn apply(self, mut refresh: impl FnMut(Section) -> Outcome) -> Self {
        let mut wanted = self;
        let mut attempted = Self::NOTHING;
        let mut refreshed = Self::NOTHING;
        while let Some(section) = wanted
            .sections()
            .find(|section| !attempted.covers(*section))
        {
            attempted.0 |= section.extent();
            match refresh(section) {
                Outcome::Refreshed => refreshed.0 |= section.extent(),
                Outcome::NotMounted => {}
                Outcome::Structural(wider) => {
                    assert!(
                        wider != section && wider.contains(section),
                        "invariant: {section:?} can only escalate to a section around it, not {wider:?}"
                    );
                    wanted.0 |= wider.extent();
                }
            }
        }
        refreshed
    }
}

const WINDOW: &[Section] = &[Section::Workspace];
const TRANSCRIPT: &[Section] = &[Section::Transcript];
const THREAD: &[Section] = &[Section::Page, Section::Header];
const PROJECT_MARKS: &[Section] = &[
    Section::Palette,
    Section::Sidebar,
    Section::Header,
    Section::Page,
    Section::Settings,
];
const IMAGES: &[Section] = &[
    Section::Transcript,
    Section::Composer,
    Section::Navigator,
    Section::Preview,
];
const NONE: &[Section] = &[];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cause {
    OpenThread(ThreadChange),
    ListedThread(ThreadChange),
    MentionedThread(ThreadChange),
    ManagedThread(ThreadChange),
    AssistantThread(ThreadChange),
    ThreadSummary(SummaryChange),
    Host(HostChange),
    Unmounted,
    Network,
    Screen,
    Hosts,
    HostReset,
    Account,
    EditorSettings,
    WindowGeometry,
    WindowAppearance,
    EntryActions,
    EntryState,
    Daemon,
    Desktop,
    SidebarForm,
    Signing,
    Introduction,
    ConnectionAnimation,
    LiveText,
    ThreadItems,
    AssistantItems,
    ConversationState,
    MarkdownMedia,
    RowsInvalidated,
    RowSources,
    StoredRows,
    RowActions,
    Viewport,
    Rows,
    Following,
    Reveals,
    Projections,
    AfterLayout,
    LayoutMotion,
    Disclosure,
    WorkClock,
    CodeFrame,
    ComposerHeight,
    Landed,
    LandingExpiry,
    MediaAssets,
    ConversationImages,
    HostImages,
    ConversationInvalidated,
    Navigation,
    RevealActed,
    SidePanel,
    CacheExpiry,
    SidebarNotices,
    PageState,
    PageActions,
    UsageClock,
    ComposerState,
    ComposerStrip,
    QuestionPages,
    QuestionSource,
    ImagePreview,
    Inspector,
    PaletteState,
    PaletteInput,
    ActionFailures,
    ActivityDialog,
    SettingsState,
    SettingsActions,
    SettingsPane,
    SpeechDownload,
    McpSignIn,
    WslDistro,
    DisplayRate,
    Titlebar,
    TitleReveal,
    TitleRevealed,
    SidebarState,
    SidebarTick,
    SidebarMotion,
    SidebarAnimation,
    SidebarResize,
    SidebarActions,
    SidebarPicker,
    SidebarEvents,
    SidebarSettled,
    Avatar,
    EngineInstall,
    Gallery,
}

const fn open_thread(change: ThreadChange) -> &'static [Section] {
    match change {
        ThreadChange::Presence
        | ThreadChange::Project
        | ThreadChange::Archived
        | ThreadChange::Parked
        | ThreadChange::Lineage
        | ThreadChange::Run => &[Section::Page, Section::Header, Section::Sidebar],
        ThreadChange::Title | ThreadChange::Activity | ThreadChange::Reading => {
            &[Section::Header, Section::Sidebar]
        }
        ThreadChange::Waiting | ThreadChange::BackgroundWork => &[
            Section::Transcript,
            Section::Composer,
            Section::SidePanel,
            Section::Header,
            Section::Sidebar,
        ],
        ThreadChange::Config => &[Section::Composer, Section::SidePanel, Section::Sidebar],
        ThreadChange::Usage => &[Section::SidePanel],
        ThreadChange::Tools
        | ThreadChange::Suggestion
        | ThreadChange::Editing
        | ThreadChange::Queued => &[Section::Composer],
        ThreadChange::Sending => &[Section::Transcript, Section::Composer],
    }
}

const fn thread_summary(change: SummaryChange) -> &'static [Section] {
    match change {
        SummaryChange::Work => &[Section::SidePanel],
        SummaryChange::Questions => &[Section::SidePanel, Section::Composer],
        SummaryChange::Outline => THREAD,
        SummaryChange::Problem => &[Section::Page],
    }
}

const fn host(change: HostChange) -> &'static [Section] {
    match change {
        HostChange::Connection | HostChange::Metadata | HostChange::Wsl => WINDOW,
        HostChange::Settings | HostChange::Projects => &[
            Section::SidebarFrame,
            Section::Page,
            Section::Header,
            Section::Settings,
            Section::Dialogs,
        ],
        HostChange::ForgeUpdate => &[
            Section::SidebarFrame,
            Section::Page,
            Section::Header,
            Section::Settings,
            Section::Cover,
        ],
        HostChange::Activity => &[Section::SidebarFrame, Section::Page, Section::Dialogs],
        HostChange::Repository | HostChange::Icons => PROJECT_MARKS,
        HostChange::Threads => &[Section::Sidebar, Section::Settings],
        HostChange::Engines | HostChange::EngineUsage => {
            &[Section::Page, Section::SidebarFrame, Section::Settings]
        }
        HostChange::Skills | HostChange::Prompt | HostChange::Browsers => {
            &[Section::Page, Section::Settings]
        }
        HostChange::Preferences => &[Section::Composer, Section::Settings],
        HostChange::Rollback => &[Section::SidebarFrame, Section::Settings],
    }
}

const fn shown_when(moves: bool, sections: &'static [Section]) -> &'static [Section] {
    if moves { sections } else { NONE }
}

impl Cause {
    #[must_use]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::OpenThread(_) => "open_thread",
            Self::ListedThread(_) => "listed_thread",
            Self::MentionedThread(_) => "mentioned_thread",
            Self::ManagedThread(_) => "managed_thread",
            Self::AssistantThread(_) => "assistant_thread",
            Self::ThreadSummary(_) => "thread_summary",
            Self::Host(_) => "host_state",
            Self::Unmounted => "unmounted",
            Self::Network => "network",
            Self::Screen => "screen",
            Self::Hosts => "hosts",
            Self::HostReset => "host_reset",
            Self::Account => "account",
            Self::EditorSettings => "editor_settings",
            Self::WindowGeometry => "window_geometry",
            Self::WindowAppearance => "window_appearance",
            Self::EntryActions => "entry_actions",
            Self::EntryState => "entry_state",
            Self::Daemon => "daemon",
            Self::Desktop => "desktop",
            Self::SidebarForm => "sidebar_form",
            Self::Signing => "anim_signing",
            Self::Introduction => "anim_introduction",
            Self::ConnectionAnimation => "connection_anim",
            Self::LiveText => "live_text",
            Self::ThreadItems => "thread_items",
            Self::AssistantItems => "assistant_items",
            Self::ConversationState => "conversation_state",
            Self::MarkdownMedia => "markdown_media",
            Self::RowsInvalidated => "conv_rows_invalidated",
            Self::RowSources => "conv_row_sources",
            Self::StoredRows => "conv_stored",
            Self::RowActions => "row_actions",
            Self::Viewport => "viewport",
            Self::Rows => "rows",
            Self::Following => "following",
            Self::Reveals => "reveals",
            Self::Projections => "projections",
            Self::AfterLayout => "after_layout",
            Self::LayoutMotion => "layout_motion",
            Self::Disclosure => "disclosure",
            Self::WorkClock => "anim_clock",
            Self::CodeFrame => "code_frame",
            Self::ComposerHeight => "composer_height",
            Self::Landed => "landed",
            Self::LandingExpiry => "landing_expiry",
            Self::MediaAssets => "media_assets",
            Self::ConversationImages => "conversation_images",
            Self::HostImages => "host_images",
            Self::ConversationInvalidated => "conv_invalidated",
            Self::Navigation => "navigation",
            Self::RevealActed => "anim_reveal",
            Self::SidePanel => "side_panel",
            Self::CacheExpiry => "cache_expiry",
            Self::SidebarNotices => "sidebar_notices",
            Self::PageState => "page_state",
            Self::PageActions => "page_actions",
            Self::UsageClock => "usage_clock",
            Self::ComposerState => "composer_state",
            Self::ComposerStrip => "composer_strip",
            Self::QuestionPages => "question_pages",
            Self::QuestionSource => "question_source",
            Self::ImagePreview => "conv_image_preview",
            Self::Inspector => "inspector",
            Self::PaletteState => "palette_state",
            Self::PaletteInput => "in_palette",
            Self::ActionFailures => "action_failures",
            Self::ActivityDialog => "activity_dialog",
            Self::SettingsState => "settings_state",
            Self::SettingsActions => "settings_actions",
            Self::SettingsPane => "settings_pane",
            Self::SpeechDownload => "anim_speech_download",
            Self::McpSignIn => "mcp_sign_in",
            Self::WslDistro => "wsl_distro",
            Self::DisplayRate => "display_rate",
            Self::Titlebar => "titlebar",
            Self::TitleReveal => "title_reveal",
            Self::TitleRevealed => "title_revealed",
            Self::SidebarState => "sidebar_state",
            Self::SidebarTick => "sidebar_tick",
            Self::SidebarMotion => "sidebar_motion",
            Self::SidebarAnimation => "anim_sidebar",
            Self::SidebarResize => "anim_sidebar_resize",
            Self::SidebarActions => "sidebar_actions",
            Self::SidebarPicker => "sidebar_picker",
            Self::SidebarEvents => "anim_events",
            Self::SidebarSettled => "anim_sidebar_settled",
            Self::Avatar => "avatar",
            Self::EngineInstall => "engine_install",
            Self::Gallery => "gallery",
        }
    }

    #[must_use]
    pub const fn sections(self) -> &'static [Section] {
        match self {
            Self::OpenThread(change) => open_thread(change),
            Self::ListedThread(change) => shown_when(change.moves_lists(), &[Section::Sidebar]),
            Self::MentionedThread(change) => shown_when(
                change.moves_lists(),
                &[Section::Sidebar, Section::Transcript],
            ),
            Self::ManagedThread(change) => shown_when(change.moves_lists(), &[Section::Settings]),
            Self::AssistantThread(change) => shown_when(
                change.moves_lists(),
                &[
                    Section::Sidebar,
                    Section::Page,
                    Section::Header,
                    Section::Dialogs,
                ],
            ),
            Self::ThreadSummary(change) => thread_summary(change),
            Self::Host(change) => host(change),
            Self::Unmounted
            | Self::Network
            | Self::Screen
            | Self::Hosts
            | Self::HostReset
            | Self::Account
            | Self::EditorSettings
            | Self::WindowGeometry
            | Self::WindowAppearance
            | Self::EntryActions
            | Self::EntryState
            | Self::Daemon
            | Self::Desktop
            | Self::SidebarForm
            | Self::Signing
            | Self::Introduction
            | Self::Gallery => WINDOW,
            Self::LiveText
            | Self::ThreadItems
            | Self::ConversationState
            | Self::MarkdownMedia
            | Self::RowsInvalidated
            | Self::RowSources
            | Self::StoredRows
            | Self::RowActions
            | Self::Viewport
            | Self::Rows
            | Self::Following
            | Self::Reveals
            | Self::Projections
            | Self::AfterLayout
            | Self::LayoutMotion
            | Self::Disclosure
            | Self::WorkClock
            | Self::CodeFrame
            | Self::ComposerHeight
            | Self::Landed
            | Self::LandingExpiry => TRANSCRIPT,
            Self::MediaAssets | Self::ConversationImages => {
                &[Section::Transcript, Section::Preview]
            }
            Self::HostImages => IMAGES,
            Self::ConversationInvalidated
            | Self::Navigation
            | Self::RevealActed
            | Self::SidePanel => THREAD,
            Self::CacheExpiry | Self::PageState | Self::PageActions | Self::UsageClock => {
                &[Section::Page]
            }
            Self::ComposerState
            | Self::ComposerStrip
            | Self::QuestionPages
            | Self::QuestionSource => &[Section::Composer],
            Self::ImagePreview => &[Section::Preview],
            Self::ConnectionAnimation => &[Section::Cover],
            Self::Inspector | Self::AssistantItems => &[Section::SidePanel, Section::Dialogs],
            Self::PaletteState | Self::PaletteInput => &[Section::Palette],
            Self::ActionFailures | Self::SidebarPicker => &[Section::Dialogs],
            Self::ActivityDialog | Self::SidebarActions => {
                &[Section::SidebarFrame, Section::Dialogs]
            }
            Self::SettingsState
            | Self::SettingsActions
            | Self::SettingsPane
            | Self::SpeechDownload
            | Self::McpSignIn
            | Self::WslDistro
            | Self::DisplayRate => &[Section::Settings],
            Self::Titlebar => &[Section::Header],
            Self::TitleReveal => &[Section::Sidebar, Section::Title],
            Self::TitleRevealed => &[Section::Sidebar, Section::Header],
            Self::SidebarState | Self::SidebarTick | Self::SidebarNotices => &[Section::Sidebar],
            Self::SidebarMotion | Self::SidebarAnimation | Self::SidebarResize => {
                &[Section::SidebarFrame]
            }
            Self::SidebarEvents | Self::SidebarSettled => {
                &[Section::SidebarFrame, Section::Page, Section::Header]
            }
            Self::Avatar => &[Section::SidebarFrame, Section::Settings],
            Self::EngineInstall => &[Section::Page, Section::Settings],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Invalidation {
    causes: Vec<Cause>,
}

impl From<Cause> for Invalidation {
    fn from(cause: Cause) -> Self {
        Self {
            causes: vec![cause],
        }
    }
}

impl Invalidation {
    pub fn note(&mut self, cause: Cause, changed: bool) {
        if changed && !self.causes.contains(&cause) {
            self.causes.push(cause);
        }
    }

    pub fn extend(&mut self, other: Self) {
        for cause in other.causes {
            self.note(cause, true);
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.causes.is_empty()
    }

    #[must_use]
    pub fn refresh(&self) -> Refresh {
        self.causes.iter().fold(Refresh::NOTHING, |refresh, cause| {
            refresh.merge(Refresh::of(cause.sections()))
        })
    }

    #[must_use]
    pub(crate) fn labels(&self) -> Vec<&'static str> {
        self.causes.iter().map(|cause| cause.label()).collect()
    }
}
