use crate::shared::platform::Shape;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::time::Instant;

pub(crate) const PATIENCE: Duration = Duration::from_secs(1);

pub(crate) type Place = (u32, i32, i32);

#[derive(Debug, Default)]
enum Portrait {
    #[default]
    Unseen,
    Due(Instant),
    Blank,
    Drawn(Arc<Shape>),
}

#[derive(Debug, Default)]
struct Look {
    hotspot: (i32, i32),
    portrait: Portrait,
}

#[derive(Debug, Default)]
pub(crate) struct Cursor {
    place: Option<Place>,
    looks: BTreeMap<u32, Look>,
}

impl Cursor {
    pub(crate) fn enter(&mut self, output: u32, now: Instant) {
        let look = self.looks.entry(output).or_default();
        if !matches!(look.portrait, Portrait::Drawn(_)) {
            look.portrait = Portrait::Due(now + PATIENCE);
        }
    }

    pub(crate) fn leave(&mut self, output: u32) {
        if self.place.is_some_and(|(place, ..)| place == output) {
            self.place = None;
        }
        if let Some(look) = self.looks.get_mut(&output)
            && matches!(look.portrait, Portrait::Due(_))
        {
            look.portrait = Portrait::Unseen;
        }
    }

    pub(crate) fn forget(&mut self, output: u32) {
        self.leave(output);
        self.looks.remove(&output);
    }

    pub(crate) fn move_to(&mut self, output: u32, x: i32, y: i32) -> bool {
        self.place.replace((output, x, y)).is_some()
    }

    pub(crate) fn hold_at(&mut self, output: u32, hotspot: (i32, i32)) {
        self.looks.entry(output).or_default().hotspot = hotspot;
    }

    pub(crate) fn hotspot(&self, output: u32) -> (i32, i32) {
        self.looks.get(&output).map_or((0, 0), |look| look.hotspot)
    }

    pub(crate) fn draw(&mut self, output: u32, shape: Option<Shape>) {
        self.looks.entry(output).or_default().portrait =
            shape.map_or(Portrait::Blank, |shape| Portrait::Drawn(Arc::new(shape)));
    }

    pub(crate) fn shown(&self) -> Option<(Place, &Arc<Shape>)> {
        let place = self.place?;
        let own = self.looks.get(&place.0).map(|look| &look.portrait);
        let shape = match own {
            Some(Portrait::Drawn(shape)) => Some(shape),
            Some(Portrait::Blank) => None,
            Some(Portrait::Unseen | Portrait::Due(_)) | None => {
                self.looks.values().find_map(|look| match &look.portrait {
                    Portrait::Drawn(shape) => Some(shape),
                    Portrait::Unseen | Portrait::Due(_) | Portrait::Blank => None,
                })
            }
        };
        shape.map(|shape| (place, shape))
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.looks
            .values()
            .filter_map(|look| match look.portrait {
                Portrait::Due(until) => Some(until),
                Portrait::Unseen | Portrait::Blank | Portrait::Drawn(_) => None,
            })
            .min()
    }

    pub(crate) fn take_silent(&mut self, now: Instant) -> Vec<u32> {
        let mut silent = Vec::new();
        for (output, look) in &mut self.looks {
            if matches!(look.portrait, Portrait::Due(until) if until <= now) {
                look.portrait = Portrait::Unseen;
                silent.push(*output);
            }
        }
        silent
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/compositor/cursor.rs"]
mod tests;
