pub mod access;
pub mod account;
pub mod ae;
mod agent_calls;
#[cfg(target_arch = "wasm32")]
pub mod browser_download;
pub mod client;
pub mod clock;
pub mod completion;
pub mod config_file;
pub mod connection;
pub mod delivery;
pub mod desktop;
pub mod display;
pub mod host;
pub mod hosts;
pub mod mcp_sign_in;
pub mod media;
pub mod media_http;
mod model_groups;
pub mod problem;
pub mod range_window;
pub mod resident;
pub mod runtime;
pub mod screen;
pub mod services;
pub mod settings;
mod settings_writer;
pub mod store;
pub mod telemetry;
pub mod wsl;

pub use access::EntryGate;
pub use account::{
    AUTH_ORIGIN, Account, AccountEvent, AccountLink, AccountMachine, AccountPhase, LocalForge,
    SessionEnd, sign_in_destination,
};
pub use ae::{Ae, AeError, RunAe};
pub use artisan_account::network::telemetry::TelemetryEvent;
pub use client::{ForgeClient, ForgePath};
pub use clock::{Clock, TimeSource};
pub use completion::{CompletionKey, CompletionScope, CompletionSlot};
pub use connection::ConnectionStatus;
pub use display::Display;
pub use host::{
    Adoption, Attention, Badge, BlobImage, BrowserPairing, BrowserRemoval, CatalogMark,
    CatalogRead, DEFAULT_ENGINE_CONFIG_KEY, EditReport, EditThreadError, ForgeLocation, HandBack,
    HostChange, HostData, HostEvent, HostInstance, HostSettingError, HostSettings, HostSwitch,
    LiveSnapshot, LoadThreadError, LocalSend, MCP_SERVERS_KEY, McpServersError, NewThread, Outage,
    PostGate, ProjectionLoad, Restaged, SendAttempt, SendReceipt, SendSettlement, Staging,
    SummaryChange, ThreadChange, ThreadEdit, ThreadHold, ThreadPage, ThreadPageDirection,
    ThreadSummary, ThreadUnavailable, WslMachine, WslRecovery, WslStatus,
};
#[cfg(not(target_arch = "wasm32"))]
pub use hosts::IdentityError;
pub use hosts::{
    DataDirError, DesktopFileError, EditorFiles, EditorSettings, HostConfig, HostId, HostKind,
};
pub use mcp_sign_in::{McpSignIn, McpSignInPhase};
pub use model_groups::OpenModelGroups;
pub use problem::Problem;
pub use range_window::{CollectionWindow, ContentWindow, RangePage, RangeState, RangeWindow};
pub use resident::ResidentBytes;
pub use screen::{DeepLinkError, DraggedThread, Screen, SettingsPage, SettingsSection};
pub use services::{DialRelay, RelayDialRequest, RelayRoute, Services};
pub use settings::{
    Artwork, DisplayedArtwork, EditorPreferences, Fonts, SetSettingError, Settings,
    StoredSettingError, Streaming, ThemePreference,
};
pub use settings_writer::{SettingsSave, SettingsShutdown, drain_settings};
pub use store::{Core, CoreEvent, OpenCoreError, StartupPrefetch};
pub use telemetry::{Reporting, Telemetry};
pub use wsl::{ControlWsl, InstalledWsl, Wsl, WslAwake};
pub mod diagnostics;
