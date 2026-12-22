use crate::{
    EngineStatus, Item, ItemId, Project, Run, RunId, Seq, Status, Thread, ThreadEdits, ThreadId,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub unread: usize,
    pub running: usize,
    pub questions: usize,
    pub stopped: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<Seq>,
    #[serde(skip)]
    pub live_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edits: Option<ThreadEdits>,
    #[serde(flatten)]
    pub event: Event,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Hello {
        head: Seq,
        protocol: u32,
        forge_version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heartbeat_ms: Option<u64>,
    },
    Project {
        project: Project,
    },
    Thread {
        thread: Thread,
    },
    ThreadRemoved {
        thread_id: ThreadId,
    },
    Item {
        item: Item,
    },
    Run {
        run: Run,
    },
    RunUsage {
        id: RunId,
        thread_id: ThreadId,
        usage: crate::Usage,
    },
    ItemState {
        id: ItemId,
        thread_id: ThreadId,
        status: Status,
        #[serde(default)]
        holds_the_turn: Option<bool>,
    },
    Setting {
        key: String,
        value: serde_json::Value,
    },
    Live {
        thread_id: ThreadId,
        target: LiveTarget,
        text: String,
        append: bool,
        coverage: LiveCoverage,
    },
    Suggestion {
        thread_id: ThreadId,
        text: Option<String>,
    },
    Engine {
        status: EngineStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    EngineInstall {
        engine: crate::EngineId,
        install: crate::InstallState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    EngineUsage {
        engine: crate::EngineId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<crate::UsageLimits>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    EngineDiscovery {
        engine: crate::EngineId,
        discovery: crate::DiscoveryState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    EngineSignIn {
        engine: crate::EngineId,
        sign_in: crate::SignInState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    EditorCall {
        id: String,
        call: crate::EditorCall,
    },
    Browsers {
        browsers: crate::Browsers,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    Activity {
        activity: Activity,
    },
    SettledThreads {
        count: u32,
    },
    Reset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveCoverage {
    pub start: u64,
    pub total: u64,
}

impl LiveCoverage {
    #[must_use]
    pub const fn is_complete(self, retained_bytes: usize) -> bool {
        self.start == 0 && self.total == retained_bytes as u64
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveTarget {
    Text { item_id: ItemId },
    Reasoning { run_id: RunId },
    Shell { item_id: ItemId },
    Progress { item_id: ItemId },
    Status { run_id: RunId },
}

impl Event {
    #[must_use]
    pub const fn thread_id(&self) -> Option<&ThreadId> {
        match self {
            Self::Thread { thread } => Some(&thread.id),
            Self::Item { item } => Some(&item.thread_id),
            Self::Run { run } => Some(&run.thread_id),
            Self::Live { thread_id, .. }
            | Self::ThreadRemoved { thread_id }
            | Self::RunUsage { thread_id, .. }
            | Self::ItemState { thread_id, .. }
            | Self::Suggestion { thread_id, .. } => Some(thread_id),
            Self::Hello { .. }
            | Self::Project { .. }
            | Self::Setting { .. }
            | Self::Engine { .. }
            | Self::EngineInstall { .. }
            | Self::EngineUsage { .. }
            | Self::EngineDiscovery { .. }
            | Self::EngineSignIn { .. }
            | Self::EditorCall { .. }
            | Self::Browsers { .. }
            | Self::Activity { .. }
            | Self::SettledThreads { .. }
            | Self::Reset => None,
        }
    }

    #[must_use]
    pub const fn engines_revision(&self) -> Option<u64> {
        match self {
            Self::Engine { revision, .. }
            | Self::EngineInstall { revision, .. }
            | Self::EngineUsage { revision, .. }
            | Self::EngineDiscovery { revision, .. }
            | Self::EngineSignIn { revision, .. } => *revision,
            Self::Hello { .. }
            | Self::Project { .. }
            | Self::Thread { .. }
            | Self::ThreadRemoved { .. }
            | Self::Item { .. }
            | Self::Run { .. }
            | Self::RunUsage { .. }
            | Self::ItemState { .. }
            | Self::Setting { .. }
            | Self::Live { .. }
            | Self::Suggestion { .. }
            | Self::EditorCall { .. }
            | Self::Browsers { .. }
            | Self::Activity { .. }
            | Self::SettledThreads { .. }
            | Self::Reset => None,
        }
    }

    #[must_use]
    pub const fn browsers_revision(&self) -> Option<u64> {
        match self {
            Self::Browsers { revision, .. } => *revision,
            Self::Hello { .. }
            | Self::Project { .. }
            | Self::Thread { .. }
            | Self::ThreadRemoved { .. }
            | Self::Item { .. }
            | Self::Run { .. }
            | Self::RunUsage { .. }
            | Self::ItemState { .. }
            | Self::Setting { .. }
            | Self::Live { .. }
            | Self::Suggestion { .. }
            | Self::Engine { .. }
            | Self::EngineInstall { .. }
            | Self::EngineUsage { .. }
            | Self::EngineDiscovery { .. }
            | Self::EngineSignIn { .. }
            | Self::EditorCall { .. }
            | Self::Activity { .. }
            | Self::SettledThreads { .. }
            | Self::Reset => None,
        }
    }
}

#[cfg(test)]
#[path = "../tests/event/engine_delta.rs"]
mod engine_delta_tests;
