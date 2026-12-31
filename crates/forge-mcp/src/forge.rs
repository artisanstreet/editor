use crate::server::Failure;
use forge_runs::{ErrorClass, error};

#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    #[error(transparent)]
    Delegate(#[from] forge_runs::daemon::DelegateError),
    #[error(transparent)]
    Daemon(#[from] forge_runs::daemon::ManageError),
    #[error(transparent)]
    AnswerAgent(#[from] forge_runs::AnswerAgentError),
    #[error(transparent)]
    AgentQuery(#[from] forge_runs::AgentQueryError),
    #[error(transparent)]
    TrackRemoteAgent(#[from] forge_runs::TrackRemoteAgentError),
    #[error(transparent)]
    RemoteAgentMoved(#[from] forge_runs::RemoteAgentMovedError),
    #[error(transparent)]
    AdoptSkill(#[from] forge_runs::AdoptSkillError),
    #[error(transparent)]
    DiscardSkill(#[from] forge_runs::DiscardSkillError),
    #[error(transparent)]
    MarketplaceInstall(#[from] forge_runs::MarketplaceInstallError),
    #[error(transparent)]
    MarketplaceSearch(#[from] forge_runs::MarketplaceSearchError),
    #[error(transparent)]
    Approval(#[from] forge_runs::ApprovalError),
    #[error(transparent)]
    CallEditor(#[from] forge_runs::CallEditorError),
    #[error(transparent)]
    CancelAgent(#[from] forge_runs::CancelAgentError),
    #[error(transparent)]
    Cancel(#[from] forge_runs::CancelError),
    #[error(transparent)]
    GlobalPrompt(#[from] forge_runs::GlobalPromptError),
    #[error(transparent)]
    InstallSkill(#[from] forge_runs::InstallSkillError),
    #[error(transparent)]
    McpAuth(#[from] forge_runs::McpAuthError),
    #[error(transparent)]
    McpStore(#[from] forge_runs::McpStoreError),
    #[error(transparent)]
    MessageAgent(#[from] forge_runs::MessageAgentError),
    #[error(transparent)]
    MessageThread(#[from] forge_runs::MessageThreadError),
    #[error(transparent)]
    ReconfigureThread(#[from] forge_runs::ReconfigureThreadError),
    #[error(transparent)]
    SaveGlobalPrompt(#[from] forge_runs::SaveGlobalPromptError),
    #[error(transparent)]
    SetSkillEnabled(#[from] forge_runs::SetSkillEnabledError),
    #[error(transparent)]
    SkillCatalog(#[from] forge_runs::SkillCatalogError),
    #[error(transparent)]
    SpawnAgent(#[from] forge_runs::SpawnAgentError),
    #[error(transparent)]
    StartThread(#[from] forge_runs::StartThreadError),
    #[error(transparent)]
    PendingRequests(#[from] forge_store::PendingRequestsError),
    #[error(transparent)]
    ReadItem(#[from] forge_store::ReadItemError),
    #[error(transparent)]
    ReadScopedItem(#[from] forge_store::ReadScopedItemError),
    #[error(transparent)]
    ReadProject(#[from] forge_store::ReadProjectError),
    #[error(transparent)]
    ReadSetting(#[from] forge_store::ReadSettingError),
    #[error(transparent)]
    ReadSettings(#[from] forge_store::ReadSettingsError),
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    RemoveProject(#[from] forge_store::RemoveProjectError),
    #[error(transparent)]
    ReadProjects(#[from] forge_store::ReadProjectsError),
    #[error(transparent)]
    TokenHistory(#[from] forge_store::TokenHistoryError),
    #[error(transparent)]
    TranscriptPage(#[from] forge_store::TranscriptPageError),
    #[error(transparent)]
    ItemContext(#[from] forge_store::ItemContextError),
    #[error(transparent)]
    CreateProject(#[from] forge_store::CreateProjectError),
    #[error(transparent)]
    MarkUnread(#[from] forge_store::MarkUnreadError),
    #[error(transparent)]
    MutateMcp(#[from] forge_store::MutateMcpError),
    #[error(transparent)]
    RecallGrep(#[from] forge_store::RecallGrepError),
    #[error(transparent)]
    RecallSearch(#[from] forge_store::RecallSearchError),
    #[error(transparent)]
    RecallTouching(#[from] forge_store::RecallTouchingError),
    #[error(transparent)]
    SetDefaultModel(#[from] forge_store::SetDefaultModelError),
    #[error(transparent)]
    SetSetting(#[from] forge_store::SetSettingError),
    #[error(transparent)]
    SettleThread(#[from] forge_store::SettleThreadError),
    #[error(transparent)]
    UpdateThread(#[from] forge_store::UpdateThreadError),
    #[error(transparent)]
    DiscoverWorkers(#[from] forge_store::discovery::DiscoverWorkersError),
    #[error(transparent)]
    FileActivity(#[from] forge_store::discovery::FileActivityError),
    #[error(transparent)]
    Remember(#[from] forge_store::memories::RememberError),
    #[error(transparent)]
    Forget(#[from] forge_store::memories::ForgetError),
    #[error(transparent)]
    MemorySearch(#[from] forge_store::memories::SearchError),
    #[error(transparent)]
    MemoryHistory(#[from] forge_store::memories::HistoryError),
    #[error(transparent)]
    MemoryIndex(#[from] forge_store::memories::MemoryIndexError),
    #[error(transparent)]
    ReadMemory(#[from] forge_store::memories::ReadMemoryError),
}

impl ForgeError {
    #[must_use]
    fn class(&self) -> ErrorClass {
        match self {
            Self::AgentQuery(error) => error.class(),
            Self::AnswerAgent(error) => error.class(),
            Self::AdoptSkill(error) => error.class(),
            Self::DiscardSkill(error) => error.class(),
            Self::MarketplaceInstall(error) => error.class(),
            Self::MarketplaceSearch(error) => error.class(),
            Self::Approval(error) => error.class(),
            Self::CallEditor(error) => error.class(),
            Self::CancelAgent(error) => error.class(),
            Self::Cancel(error) => error.class(),
            Self::GlobalPrompt(error) => error.class(),
            Self::InstallSkill(error) => error.class(),
            Self::McpAuth(error) => error.class(),
            Self::MessageAgent(error) => error.class(),
            Self::MessageThread(error) => error.class(),
            Self::ReconfigureThread(error) => error.class(),
            Self::SaveGlobalPrompt(error) => error.class(),
            Self::SetSkillEnabled(error) => error.class(),
            Self::SkillCatalog(error) => error.class(),
            Self::SpawnAgent(error) => error.class(),
            Self::StartThread(error) => error.class(),
            Self::CreateProject(error) => error::create_project(&error.cause),
            Self::MarkUnread(error) => error::write(&error.cause),
            Self::MutateMcp(error) => error::setting(&error.cause),
            Self::RecallGrep(error) => error::grep(&error.cause),
            Self::RecallSearch(error) => error::recall_search(&error.cause),
            Self::RecallTouching(error) => error::content(&error.cause),
            Self::SetDefaultModel(error) => error::setting(&error.cause),
            Self::SetSetting(error) => error::setting(&error.cause),
            Self::SettleThread(error) => error::write(&error.cause),
            Self::UpdateThread(error) => error::update_thread(&error.cause),
            Self::ReadThread(_)
            | Self::Daemon(_)
            | Self::Delegate(_)
            | Self::ReadItem(_)
            | Self::ReadScopedItem(_)
            | Self::TokenHistory(_)
            | Self::TranscriptPage(_)
            | Self::ItemContext(_)
            | Self::PendingRequests(_)
            | Self::ReadSetting(_)
            | Self::ReadSettings(_)
            | Self::ReadProjects(_)
            | Self::ReadProject(_)
            | Self::RemoveProject(_)
            | Self::DiscoverWorkers(_)
            | Self::FileActivity(_)
            | Self::Remember(_)
            | Self::Forget(_)
            | Self::MemorySearch(_)
            | Self::MemoryHistory(_)
            | Self::MemoryIndex(_)
            | Self::ReadMemory(_)
            | Self::McpStore(_)
            | Self::TrackRemoteAgent(_)
            | Self::RemoteAgentMoved(_) => ErrorClass::Internal,
        }
    }

    pub(crate) fn failure(&self) -> Failure {
        Failure::classified(self.class(), self)
    }
}
