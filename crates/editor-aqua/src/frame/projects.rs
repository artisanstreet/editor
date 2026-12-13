use artisan_api::ThreadId;
use editor_ui::motion::Typewriter;
use std::collections::HashMap;
use std::time::Duration;
use web_time::Instant;

const REVEAL: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct Titles {
    pending: HashMap<ThreadId, Phase>,
}

enum Phase {
    Waiting,
    Typing(Typewriter),
}

impl Titles {
    pub(crate) fn observe(&mut self, id: &ThreadId, title: Option<&str>, now: Instant) {
        let Some(title) = title.map(str::trim).filter(|text| !text.is_empty()) else {
            self.pending.entry(id.clone()).or_insert(Phase::Waiting);
            return;
        };
        if let Some(phase @ Phase::Waiting) = self.pending.get_mut(id) {
            *phase = Phase::Typing(Typewriter::new(title.to_owned(), now, REVEAL));
        }
    }

    pub(crate) fn advance(&mut self, now: Instant, reduced: bool) -> bool {
        let mut refresh = false;
        self.pending.retain(|_, phase| match phase {
            Phase::Waiting => true,
            Phase::Typing(typing) => {
                refresh = true;
                !reduced && typing.active(now)
            }
        });
        refresh
    }

    pub(crate) fn reveal(&self, id: &ThreadId, text: &mut String, now: Instant, reduced: bool) {
        if !reduced && let Some(Phase::Typing(typing)) = self.pending.get(id) {
            typing.reveal(text, now);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/frame/projects.rs"]
mod tests;

#[must_use]
pub(crate) fn title_of(title: Option<&str>) -> String {
    title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("New thread")
        .to_owned()
}
