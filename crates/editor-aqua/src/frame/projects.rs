use artisan_api::ThreadId;
use std::collections::HashMap;
use web_time::Instant;

const REVEAL_MS: u128 = 500;

#[derive(Default)]
pub(crate) struct Titles {
    pending: HashMap<ThreadId, Phase>,
}

enum Phase {
    Waiting,
    Typing {
        start: Instant,
        ends: Vec<usize>,
        title: String,
    },
}

impl Titles {
    pub(crate) fn observe(&mut self, id: &ThreadId, title: Option<&str>, now: Instant) {
        let Some(title) = title.map(str::trim).filter(|text| !text.is_empty()) else {
            self.pending.entry(id.clone()).or_insert(Phase::Waiting);
            return;
        };
        if let Some(phase @ Phase::Waiting) = self.pending.get_mut(id) {
            let model = aqua_text::TextModel::new(title);
            let mut ends = Vec::new();
            let mut at = 0;
            while at < title.len() {
                at = model.next_grapheme(at);
                ends.push(at);
            }
            *phase = Phase::Typing {
                start: now,
                ends,
                title: title.to_owned(),
            };
        }
    }

    pub(crate) fn advance(&mut self, now: Instant, reduced: bool) -> bool {
        let mut refresh = false;
        self.pending.retain(|_, phase| match phase {
            Phase::Waiting => true,
            Phase::Typing { start, .. } => {
                refresh = true;
                !reduced && now.saturating_duration_since(*start).as_millis() < REVEAL_MS
            }
        });
        refresh
    }

    pub(crate) fn reveal(&self, id: &ThreadId, text: &mut String, now: Instant, reduced: bool) {
        if !reduced
            && let Some(Phase::Typing { start, ends, title }) = self.pending.get(id)
            && text == title
        {
            let elapsed = now
                .saturating_duration_since(*start)
                .as_millis()
                .min(REVEAL_MS);
            let index = elapsed * ends.len() as u128 / REVEAL_MS;
            if let Ok(index) = usize::try_from(index)
                && let Some(end) = ends.get(index)
            {
                text.truncate(*end);
            }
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
