use crate::{RunOutcome, Thread, daemon::Profile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttentionReason {
    Question,
    Stopped(RunOutcome),
}

#[derive(Clone, Copy, Debug)]
pub struct AttentionPolicy<'a> {
    pub assistant: Option<&'a Profile>,
    pub continues_after_restart: bool,
}

impl AttentionPolicy<'_> {
    #[must_use]
    pub fn notifies(&self, thread: &Thread, reason: AttentionReason) -> bool {
        if thread.archived || thread.parent_thread_id.is_some() {
            return false;
        }
        if thread.is_daemon() && self.assistant.is_none() {
            return false;
        }
        match reason {
            AttentionReason::Question => true,
            AttentionReason::Stopped(outcome) => {
                !thread.background_work
                    && thread.parked_until.is_none()
                    && self.announces(outcome)
                    && !self.muted(thread)
            }
        }
    }

    const fn announces(&self, outcome: RunOutcome) -> bool {
        match outcome {
            RunOutcome::Done | RunOutcome::Failed | RunOutcome::Refused => true,
            RunOutcome::Interrupted => !self.continues_after_restart,
            RunOutcome::Cancelled => false,
        }
    }

    fn muted(&self, thread: &Thread) -> bool {
        thread.is_daemon()
            && self.assistant.is_some_and(|profile| {
                !profile.notifications(&thread.project_id)
                    || profile.quiet(&thread.project_id, thread.activity_at)
            })
    }
}
