use std::{
    error::Error,
    time::{Duration, Instant},
};

const REMINDER: Duration = Duration::from_secs(300);

#[derive(Debug)]
struct Report {
    text: String,
    at: Instant,
    skipped: u64,
}

#[derive(Debug, Default)]
pub struct RecurringError(Option<Report>);

impl RecurringError {
    pub const fn new() -> Self {
        Self(None)
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn report(&mut self, now: Instant, error: &dyn Error) -> Option<(&str, u64)> {
        let text = crate::chain(error);
        let skipped = if let Some(last) = &mut self.0
            && last.text == text
        {
            if now.saturating_duration_since(last.at) < REMINDER {
                last.skipped += 1;
                return None;
            }
            last.skipped
        } else {
            0
        };
        let report = self.0.insert(Report {
            text,
            at: now,
            skipped: 0,
        });
        Some((&report.text, skipped))
    }
}
