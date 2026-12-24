use artisan_account::relay_client::RelayClose;
use artisan_api::{ApiError, ErrorCode, Failure};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum NewClientError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error("set up TLS for Forge at {address}")]
    Tls {
        address: String,
        #[source]
        source: artisan_api::tls::TlsConfigError,
    },
    #[error("build the HTTP client for Forge at {address}")]
    Build {
        address: String,
        #[source]
        source: reqwest::Error,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct ComputerName(String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeName {
    Unnamed,
    On(Arc<ComputerName>),
}

impl ForgeName {
    #[must_use]
    pub(crate) fn on(computer: &str) -> Self {
        Self::On(Arc::new(ComputerName(computer.to_owned())))
    }
}

impl std::fmt::Display for ForgeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unnamed => f.write_str("Forge"),
            Self::On(computer) => write!(f, "Forge on {}", computer.0),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{method} {path}")]
pub struct CallError {
    pub forge: ForgeName,
    pub method: reqwest::Method,
    pub path: String,
    #[source]
    pub failure: Box<CallFailure>,
}

#[derive(Debug, thiserror::Error)]
pub enum CallFailure {
    #[error("build the request")]
    Build(#[source] reqwest::Error),
    #[error("reach Forge")]
    Reach(#[source] reqwest::Error),
    #[error("Forge refused the call")]
    Answer(#[source] ResponseError),
    #[error("read Forge's answer")]
    Read(#[source] ReadBodyError),
    #[error("store the preview file")]
    Preview(#[source] crate::core::media::CollectError),
    #[error("reserve memory for the resource at byte {offset}")]
    ReserveResource {
        offset: u64,
        #[source]
        source: std::collections::TryReserveError,
    },
    #[error("write the downloaded resource at byte {offset}")]
    WriteResource {
        offset: u64,
        #[source]
        source: std::io::Error,
    },
    #[error("decode Forge's answer")]
    Decode(#[source] serde_json::Error),
    #[error("Forge's answer is inconsistent: {check}")]
    Inconsistent { check: &'static str },
    #[error("Forge {forge_version} speaks protocol {protocol}; update Forge or the Editor")]
    Incompatible {
        forge_version: String,
        protocol: u32,
    },
    #[error("streaming request bodies cannot travel the Relay")]
    StreamingBody,
    #[error("encode the request body for the Relay")]
    EncodeBody(#[source] serde_json::Error),
    #[error("call through the Relay")]
    Relay(#[source] artisan_account::relay_client::RelayCallError),
    #[error("the request task stopped")]
    Task(#[source] tokio::task::JoinError),
}

#[derive(Debug, thiserror::Error)]
pub enum ResponseError {
    #[error("Forge answered {status}")]
    Refused {
        status: reqwest::StatusCode,
        #[source]
        error: ApiError,
    },
    #[error("Forge answered {status}: {body}")]
    Unexplained {
        status: reqwest::StatusCode,
        body: String,
    },
    #[error("Forge answered {status} and its explanation could not be read")]
    Unreadable {
        status: reqwest::StatusCode,
        #[source]
        source: ReadBodyError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ReadBodyError {
    #[error("the response exceeds {limit} bytes")]
    TooLarge { limit: usize },
    #[error("read a response chunk")]
    Chunk(#[source] reqwest::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum RangeError {
    #[error("source {source_id} has no valid identity")]
    InvalidSource { source_id: artisan_api::ContentId },
    #[error("source {source_id} has no range at {offset} of {limit} bytes")]
    InvalidRange {
        source_id: artisan_api::ContentId,
        offset: u64,
        limit: u64,
    },
    #[error("read source {source_id} at {offset}")]
    Call {
        source_id: artisan_api::ContentId,
        offset: u64,
        #[source]
        source: CallError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum CopyContentError {
    #[error("allocate space to copy source {source_id} at byte {offset}")]
    Allocate {
        source_id: artisan_api::ContentId,
        offset: u64,
        #[source]
        source: std::collections::TryReserveError,
    },
    #[error("read source {source_id}")]
    Range {
        source_id: artisan_api::ContentId,
        #[source]
        source: RangeError,
    },
    #[error("Forge returned source {source_id} from {start} where {offset} was next")]
    Noncontiguous {
        source_id: artisan_api::ContentId,
        offset: u64,
        start: u64,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ExportContentError {
    #[cfg(target_arch = "wasm32")]
    #[error("download the export as {name}")]
    Download {
        name: String,
        #[source]
        source: crate::core::browser_download::DownloadError,
    },
    #[error("export destination {path} has no parent directory")]
    NoParent { path: std::path::PathBuf },
    #[error("create a temporary file beside {path}")]
    Create {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read source {source_id}")]
    Range {
        source_id: artisan_api::ContentId,
        #[source]
        source: RangeError,
    },
    #[error("Forge returned source {source_id} from {start} where {offset} was next")]
    Noncontiguous {
        source_id: artisan_api::ContentId,
        offset: u64,
        start: u64,
    },
    #[error("write the export of {path}")]
    Write {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("save the export to {path}")]
    Persist {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the export task for {path} stopped")]
    Task {
        path: std::path::PathBuf,
        #[source]
        source: tokio::task::JoinError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum RelayClientError {
    #[error("prepare the pinned Forge identity")]
    Prepare(#[source] artisan_account::relay_client::ConnectRelayError),
    #[error("connect to the Forge")]
    Connect(
        #[source]
        artisan_account::connector::Unreached<artisan_account::relay_client::ConnectRelayError>,
    ),
    #[error("the Relay dial task stopped")]
    Task(#[source] tokio::task::JoinError),
}

impl RelayClientError {
    #[must_use]
    pub fn relay_close(&self) -> Option<RelayClose> {
        match self {
            Self::Prepare(error) => error.relay_close(),
            Self::Connect(unreached) => unreached
                .failures
                .iter()
                .find_map(|failed| failed.error().relay_close()),
            Self::Task(_) => None,
        }
    }
}

impl CallError {
    #[must_use]
    pub fn refused(&self) -> Option<&Failure> {
        self.failure.refused()
    }

    #[must_use]
    pub fn too_large(&self) -> bool {
        self.fault() == ForgeFault::TooLarge
            || matches!(
                self.refused(),
                Some(Failure::Resource(artisan_api::ResourceFailure::TooLarge {
                    subject: artisan_api::Limited::File,
                    ..
                }))
            )
    }

    #[must_use]
    pub fn fault(&self) -> ForgeFault {
        self.failure.fault()
    }

    #[must_use]
    pub fn sentence(&self) -> String {
        self.fault().sentence(&self.forge)
    }

    #[must_use]
    pub(crate) fn lost_the_connection(&self) -> bool {
        self.went_unanswered()
            || matches!(*self.failure, CallFailure::Read(ReadBodyError::Chunk(_)))
    }

    #[must_use]
    pub fn went_unanswered(&self) -> bool {
        matches!(
            self.fault(),
            ForgeFault::Unreachable | ForgeFault::Unresponsive
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outdated {
    Forge,
    Editor,
    Unclear,
}

impl Outdated {
    #[must_use]
    pub(crate) fn of(protocol: u32) -> Self {
        match protocol.cmp(&artisan_api::PROTOCOL_VERSION) {
            std::cmp::Ordering::Less => Self::Forge,
            std::cmp::Ordering::Greater => Self::Editor,
            std::cmp::Ordering::Equal => Self::Unclear,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgeFault {
    Unrecognised,
    Unreachable,
    Unresponsive,
    Unauthorized,
    Incompatible(Outdated),
    Unreadable,
    TooLarge,
    Failed,
    Removed,
    OverQuota,
}

impl ForgeFault {
    #[must_use]
    pub(crate) const fn of_close(close: RelayClose) -> Option<Self> {
        match close {
            RelayClose::Revoked | RelayClose::Forbidden => Some(Self::Removed),
            RelayClose::OverQuota => Some(Self::OverQuota),
            RelayClose::Replaced
            | RelayClose::Unauthenticated
            | RelayClose::Protocol
            | RelayClose::SendFailed
            | RelayClose::RoomFull
            | RelayClose::Other { .. } => None,
        }
    }

    #[must_use]
    pub(crate) fn of_relay(close: Option<RelayClose>) -> Self {
        close.and_then(Self::of_close).unwrap_or(Self::Unreachable)
    }

    #[must_use]
    pub(crate) const fn of(failure: &Failure) -> Self {
        match failure {
            Failure::Auth(_) => Self::Unauthorized,
            Failure::Legacy { code } => Self::of_code(*code),
            Failure::Thread(_)
            | Failure::Run(_)
            | Failure::Draft(_)
            | Failure::Setting(_)
            | Failure::Project(_)
            | Failure::Mcp(_)
            | Failure::Agent(_)
            | Failure::Resource(_)
            | Failure::Extension(_)
            | Failure::Engine(_)
            | Failure::Internal => Self::of_code(failure.code()),
        }
    }

    const fn of_code(code: ErrorCode) -> Self {
        match code {
            ErrorCode::NotFound => Self::Unrecognised,
            ErrorCode::Unauthorized => Self::Unauthorized,
            ErrorCode::VersionMismatch => Self::Incompatible(Outdated::Unclear),
            ErrorCode::BadRequest
            | ErrorCode::Conflict
            | ErrorCode::EngineUnavailable
            | ErrorCode::Internal => Self::Failed,
        }
    }

    #[must_use]
    pub(crate) fn sentence(self, forge: &ForgeName) -> String {
        match self {
            Self::Unrecognised => format!("{forge} didn't recognise it."),
            Self::Unreachable => format!("{forge} couldn't be reached."),
            Self::Unresponsive => format!("{forge} is running but didn't answer in time."),
            Self::Unauthorized => format!("{forge} didn't accept this Editor's credential."),
            Self::Incompatible(Outdated::Forge) => format!("{forge} is older than this Editor."),
            Self::Incompatible(Outdated::Editor) => format!("This Editor is older than {forge}."),
            Self::Incompatible(Outdated::Unclear) => {
                format!("{forge} and this Editor speak different versions.")
            }
            Self::Unreadable => format!("The answer from {forge} couldn't be read."),
            Self::TooLarge => format!("It's too large to bring over from {forge}."),
            Self::Failed => format!("{forge} ran into a problem."),
            Self::Removed => "This computer was removed from your account.".to_owned(),
            Self::OverQuota => "Your account has used all of this month's remote data.".to_owned(),
        }
    }
}

impl CallFailure {
    #[must_use]
    fn fault(&self) -> ForgeFault {
        use artisan_account::relay_client::CallFailure as Relay;
        match self {
            Self::Answer(error) => error.fault(),
            Self::Incompatible { protocol, .. } => {
                ForgeFault::Incompatible(Outdated::of(*protocol))
            }
            Self::Relay(error) => match &*error.failure {
                Relay::Refused(error) => ForgeFault::of(&error.failure),
                Relay::Open(_) | Relay::Exchange(_) => ForgeFault::of_relay(error.relay_close()),
                Relay::Closed | Relay::TimedOut => ForgeFault::Unreachable,
                Relay::TooLarge { .. } => ForgeFault::TooLarge,
                Relay::Decode(_) | Relay::Bytes(_) => ForgeFault::Unreadable,
            },
            Self::Reach(error) if error.is_timeout() && !connecting(error) => {
                ForgeFault::Unresponsive
            }
            Self::Reach(_) | Self::Task(_) => ForgeFault::Unreachable,
            Self::Read(ReadBodyError::TooLarge { .. }) | Self::ReserveResource { .. } => {
                ForgeFault::TooLarge
            }
            Self::Read(ReadBodyError::Chunk(_)) | Self::Decode(_) | Self::Inconsistent { .. } => {
                ForgeFault::Unreadable
            }
            Self::Build(_)
            | Self::StreamingBody
            | Self::EncodeBody(_)
            | Self::Preview(_)
            | Self::WriteResource { .. } => ForgeFault::Failed,
        }
    }

    #[must_use]
    fn refused(&self) -> Option<&Failure> {
        use artisan_account::relay_client::CallFailure as Relay;
        match self {
            Self::Answer(error) => error.refused(),
            Self::Relay(error) => match &*error.failure {
                Relay::Refused(error) => Some(&error.failure),
                Relay::Closed
                | Relay::Open(_)
                | Relay::Exchange(_)
                | Relay::TimedOut
                | Relay::Decode(_)
                | Relay::Bytes(_)
                | Relay::TooLarge { .. } => None,
            },
            Self::Build(_)
            | Self::Reach(_)
            | Self::Read(_)
            | Self::Preview(_)
            | Self::ReserveResource { .. }
            | Self::WriteResource { .. }
            | Self::Decode(_)
            | Self::Inconsistent { .. }
            | Self::Incompatible { .. }
            | Self::StreamingBody
            | Self::EncodeBody(_)
            | Self::Task(_) => None,
        }
    }
}

impl ResponseError {
    #[must_use]
    const fn refused(&self) -> Option<&Failure> {
        match self {
            Self::Refused { error, .. } => Some(&error.failure),
            Self::Unexplained { .. } | Self::Unreadable { .. } => None,
        }
    }

    #[must_use]
    pub(crate) const fn fault(&self) -> ForgeFault {
        match self {
            Self::Refused { error, .. } if !error.failure.is_legacy() => {
                ForgeFault::of(&error.failure)
            }
            Self::Refused { status, .. }
            | Self::Unexplained { status, .. }
            | Self::Unreadable { status, .. }
                if matches!(status.as_u16(), 401 | 403) =>
            {
                ForgeFault::Unauthorized
            }
            Self::Refused { error, .. } => ForgeFault::of(&error.failure),
            Self::Unexplained { status, .. } | Self::Unreadable { status, .. }
                if status.as_u16() == 404 =>
            {
                ForgeFault::Unrecognised
            }
            Self::Unexplained { .. } | Self::Unreadable { .. } => ForgeFault::Failed,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn connecting(error: &reqwest::Error) -> bool {
    error.is_connect()
}

#[cfg(target_arch = "wasm32")]
const fn connecting(_error: &reqwest::Error) -> bool {
    false
}
