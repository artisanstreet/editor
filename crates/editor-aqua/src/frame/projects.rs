use artisan_api::ThreadId;
use editor_ui::motion::Typewriter;
use std::collections::HashMap;
use web_time::Instant;

#[derive(Default)]
pub(crate) struct Titles {
    pending: HashMap<ThreadId, Phase>,
    observe_calls: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Typing {
    pub(crate) title: String,
    pub(crate) shown: String,
}

enum Phase {
    Waiting,
    Typing(Typewriter),
}

impl Titles {
    #[cfg(test)]
    pub(crate) const fn observe_calls(&self) -> u64 {
        self.observe_calls
    }

    pub(crate) fn observe(&mut self, id: &ThreadId, title: Option<&str>, now: Instant) {
        self.observe_calls = self.observe_calls.saturating_add(1);
        let Some(title) = title.map(str::trim).filter(|text| !text.is_empty()) else {
            self.pending.entry(id.clone()).or_insert(Phase::Waiting);
            return;
        };
        if let Some(phase @ Phase::Waiting) = self.pending.get_mut(id) {
            *phase = Phase::Typing(Typewriter::new(title.to_owned(), now));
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

    pub(crate) fn typing(&self, now: Instant, reduced: bool) -> HashMap<ThreadId, Typing> {
        self.pending
            .iter()
            .filter_map(|(id, phase)| match phase {
                Phase::Typing(typing) if !reduced => {
                    let mut shown = typing.text().to_owned();
                    typing.reveal(&mut shown, now);
                    Some((
                        id.clone(),
                        Typing {
                            title: typing.text().to_owned(),
                            shown,
                        },
                    ))
                }
                Phase::Typing(_) | Phase::Waiting => None,
            })
            .collect()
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
