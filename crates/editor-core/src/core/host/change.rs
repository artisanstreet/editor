use artisan_api::{Run, Thread};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThreadChange {
    Presence,
    Title,
    Project,
    Archived,
    Config,
    Activity,
    Reading,
    Parked,
    BackgroundWork,
    Queued,
    Lineage,
    Run,
    Usage,
    Waiting,
    Tools,
    Suggestion,
    Sending,
    Editing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostChange {
    Connection,
    Metadata,
    Settings,
    Activity,
    Projects,
    Repository,
    Threads,
    Engines,
    EngineUsage,
    Skills,
    Prompt,
    Browsers,
    Wsl,
    Preferences,
    Rollback,
    ForgeUpdate,
    Icons,
}

impl HostChange {
    #[must_use]
    pub const fn moves_lists(self) -> bool {
        match self {
            Self::Connection
            | Self::Metadata
            | Self::Projects
            | Self::Repository
            | Self::Threads => true,
            Self::Settings
            | Self::Activity
            | Self::Wsl
            | Self::Rollback
            | Self::Engines
            | Self::EngineUsage
            | Self::Skills
            | Self::Prompt
            | Self::Browsers
            | Self::Preferences
            | Self::ForgeUpdate
            | Self::Icons => false,
        }
    }
}

impl ThreadChange {
    #[expect(
        clippy::unneeded_field_pattern,
        reason = "a new thread field has to be sorted into the change it causes"
    )]
    pub(super) fn between(old: Option<&Thread>, new: &Thread) -> Vec<Self> {
        let Some(old) = old else {
            return vec![Self::Presence];
        };
        let Thread {
            id: _,
            project_id,
            title,
            config,
            activity_seq,
            activity_at,
            prompted_at,
            read_seq,
            marked_unread,
            settled_seq,
            seq: _,
            created_at,
            updated_at,
            archived,
            parent_thread_id,
            spawned_by,
            parked_until,
            background_work,
            queued,
        } = new;
        [
            (Self::Project, old.project_id != *project_id),
            (Self::Title, old.title != *title),
            (Self::Config, old.config != *config),
            (
                Self::Activity,
                old.activity_seq != *activity_seq
                    || old.activity_at != *activity_at
                    || old.prompted_at != *prompted_at
                    || old.created_at != *created_at
                    || old.updated_at != *updated_at,
            ),
            (
                Self::Reading,
                old.read_seq != *read_seq
                    || old.marked_unread != *marked_unread
                    || old.settled_seq != *settled_seq,
            ),
            (Self::Archived, old.archived != *archived),
            (
                Self::Lineage,
                old.parent_thread_id != *parent_thread_id || old.spawned_by != *spawned_by,
            ),
            (Self::Parked, old.parked_until != *parked_until),
            (
                Self::BackgroundWork,
                old.background_work != *background_work,
            ),
            (Self::Queued, old.queued != *queued),
        ]
        .into_iter()
        .filter_map(|(change, changed)| changed.then_some(change))
        .collect()
    }

    #[expect(
        clippy::unneeded_field_pattern,
        reason = "a new run field has to be sorted into the change it causes"
    )]
    pub(super) fn between_runs(old: Option<&Run>, new: &Run) -> Vec<Self> {
        let Some(old) = old else {
            return vec![Self::Run];
        };
        let Run {
            config,
            id,
            thread_id: _,
            engine,
            model,
            input_cutoff,
            state,
            usage,
            session_id: _,
            seq,
            started_at,
            continuation,
            seat,
        } = new;
        let run = old.id != *id
            || old.state != *state
            || old.config != *config
            || old.engine != *engine
            || old.model != *model
            || old.input_cutoff != *input_cutoff
            || old.started_at != *started_at
            || old.continuation != *continuation
            || old.seat != *seat
            || (!new.status().is_live() && old.seq != *seq);
        [(Self::Run, run), (Self::Usage, old.usage != *usage)]
            .into_iter()
            .filter_map(|(change, changed)| changed.then_some(change))
            .collect()
    }

    #[must_use]
    pub const fn moves_lists(self) -> bool {
        match self {
            Self::Presence
            | Self::Title
            | Self::Project
            | Self::Archived
            | Self::Config
            | Self::Activity
            | Self::Reading
            | Self::Parked
            | Self::BackgroundWork
            | Self::Queued
            | Self::Lineage
            | Self::Run
            | Self::Waiting => true,
            Self::Usage | Self::Tools | Self::Suggestion | Self::Sending | Self::Editing => false,
        }
    }
}
