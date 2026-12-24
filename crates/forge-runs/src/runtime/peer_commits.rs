use crate::Hub;
use artisan_api::{Event, Item, ItemKind, Status, ThreadId};

impl Hub {
    pub fn peer_committed(&self, commit: &Event) {
        match commit {
            Event::Thread { thread } => {
                self.agent_thread_moved(&thread.id);
                self.resume_pending();
            }
            Event::ThreadRemoved { thread_id } => self.agent_thread_moved(thread_id),
            Event::Run { run } => {
                self.agent_thread_moved(&run.thread_id);
                if !run.is_live() {
                    self.resume_pending();
                }
            }
            Event::Item { item } => {
                self.agent_moved(&item.id, Some(&item.thread_id));
                if let Some(child) = child_thread(item) {
                    self.agent_thread_moved(child);
                }
                if lets_a_turn_start(item) {
                    self.resume_pending();
                }
            }
            Event::Hello { .. }
            | Event::Project { .. }
            | Event::RunUsage { .. }
            | Event::ItemState { .. }
            | Event::Setting { .. }
            | Event::Live { .. }
            | Event::Suggestion { .. }
            | Event::Engine { .. }
            | Event::EngineInstall { .. }
            | Event::EngineUsage { .. }
            | Event::EngineDiscovery { .. }
            | Event::EngineSignIn { .. }
            | Event::EditorCall { .. }
            | Event::Browsers { .. }
            | Event::Activity { .. }
            | Event::SettledThreads { .. }
            | Event::Reset => {}
        }
    }
}

const fn child_thread(item: &Item) -> Option<&ThreadId> {
    if let ItemKind::Agent { thread, .. } = &item.kind {
        thread.as_ref()
    } else {
        None
    }
}

const fn lets_a_turn_start(item: &Item) -> bool {
    match item.kind {
        ItemKind::UserMessage { .. } => matches!(item.status, Status::Running),
        ItemKind::Agent { .. } => item.status.is_terminal(),
        ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => false,
    }
}
