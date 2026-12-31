use aqua_core::{Point, Rect};
use artisan_api::EngineId;
use std::time::Duration;
use web_time::Instant;

pub const DWELL: Duration = Duration::from_millis(120);
pub const AIMED_DWELL: Duration = Duration::from_millis(300);
const MARGIN: f32 = 12.0;
const RETREAT: f32 = 6.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelTarget {
    pub engine: EngineId,
    pub id: String,
}

impl ModelTarget {
    #[must_use]
    pub(crate) fn row_key(&self) -> String {
        format!("composer-model-{}-{}", self.engine, self.id)
    }

    #[must_use]
    pub(crate) fn is(&self, engine: EngineId, id: &str) -> bool {
        self.engine == engine && self.id == id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Dwelling {
    target: ModelTarget,
    due: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Aim {
    apex: Point,
    reached: f32,
}

impl Aim {
    fn toward(self, to: Point, card: Rect) -> Option<Self> {
        let near = if card.x >= self.apex.x {
            card.x
        } else {
            card.right()
        };
        let reached = (to.x - self.apex.x) / (near - self.apex.x);
        let edge = |corner: f32| (corner - self.apex.y).mul_add(reached, self.apex.y);
        let retreat = RETREAT / (near - self.apex.x).abs();
        let inside =
            reached > 0.0 && (edge(card.y - MARGIN)..=edge(card.bottom() + MARGIN)).contains(&to.y);
        (inside && reached >= self.reached - retreat).then_some(Self {
            apex: self.apex,
            reached: reached.max(self.reached),
        })
    }
}

#[derive(Debug, Default)]
pub struct ModelHover {
    shown: Option<ModelTarget>,
    over: Option<ModelTarget>,
    dwelling: Option<Dwelling>,
    pointer: Option<Point>,
    aim: Option<Aim>,
}

impl ModelHover {
    pub fn steer(&mut self, to: Point, card: Rect, now: Instant) {
        let from = self.pointer.replace(to);
        let leaving = self.over.is_some() && self.over == self.shown;
        let aim = self
            .aim
            .filter(|_| !leaving)
            .or_else(|| from.map(|apex| Aim { apex, reached: 0.0 }));
        let before = aim.map_or(0.0, |aim| aim.reached);
        self.aim = aim.and_then(|aim| aim.toward(to, card));
        let advancing = self.aim.is_some_and(|aim| aim.reached > before);
        let due = now + self.dwell();
        if let Some(dwelling) = &mut self.dwelling {
            dwelling.due = if advancing {
                due
            } else {
                dwelling.due.min(due)
            };
        }
    }

    #[must_use]
    pub const fn passing(&self) -> bool {
        self.aim.is_some()
    }

    #[must_use]
    pub const fn crossing(&self) -> Option<&ModelTarget> {
        self.over.as_ref()
    }

    const fn dwell(&self) -> Duration {
        if self.passing() { AIMED_DWELL } else { DWELL }
    }

    pub fn enter(&mut self, target: ModelTarget, now: Instant) {
        let due = now + self.dwell();
        self.over = Some(target.clone());
        self.dwelling = (self.shown.as_ref() != Some(&target)).then_some(Dwelling { target, due });
    }

    pub fn leave(&mut self, target: &ModelTarget) {
        self.over.take_if(|over| over == target);
        self.dwelling.take_if(|dwelling| dwelling.target == *target);
    }

    pub fn show(&mut self, target: ModelTarget) {
        self.dwelling = None;
        self.shown = Some(target);
    }

    pub(super) fn hide(&mut self) {
        self.shown = None;
        self.aim = None;
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        match self.dwelling.take_if(|dwelling| now >= dwelling.due) {
            Some(dwelling) => {
                self.shown = Some(dwelling.target);
                true
            }
            None => false,
        }
    }

    #[must_use]
    pub const fn waiting(&self) -> bool {
        self.dwelling.is_some()
    }

    #[must_use]
    pub const fn shown(&self) -> Option<&ModelTarget> {
        self.shown.as_ref()
    }
}

#[cfg(test)]
#[path = "../../tests/composer/model_hover.rs"]
mod tests;
