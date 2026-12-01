use crate::conversation::controller::Conversation;
use crate::core::{Core, HostId};
use artisan_api::{Seq, ThreadId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReadWatch {
    wants_read: bool,
    host_live: bool,
    thread: Option<(HostId, ThreadId)>,
    run: Option<(Seq, bool)>,
    activity: Option<(Seq, bool)>,
    rows_epoch: u64,
    gap: Option<Seq>,
    reveal_settled: bool,
}

impl ReadWatch {
    pub(super) fn of(
        conversation: &Conversation,
        core: &Core,
        focused: bool,
        reveal_settled: bool,
    ) -> Self {
        let thread = conversation.open.clone();
        let host = thread.as_ref().and_then(|(host, _)| core.host(host));
        let host_live = host.is_some_and(crate::core::HostData::is_live);
        let id = thread.as_ref().map(|(_, id)| id);
        let run = host
            .zip(id)
            .and_then(|(host, id)| host.runs.get(id))
            .map(|run| (run.seq, run.status().is_live()));
        let summary = host.zip(id).and_then(|(host, id)| host.threads.get(id));
        let unread = summary.is_some_and(artisan_api::Thread::is_unread);
        let activity = summary.map(|thread| (thread.activity_seq, thread.marked_unread));
        let gap = conversation
            .view
            .as_ref()
            .and_then(|view| view.viewport.gap);
        Self {
            wants_read: focused && unread,
            host_live,
            thread,
            run,
            activity,
            rows_epoch: conversation.rows_epoch(),
            gap,
            reveal_settled,
        }
    }

    pub(super) fn wants_recheck(&self, previous: Option<&Self>) -> bool {
        self.wants_read && previous != Some(self)
    }
}
