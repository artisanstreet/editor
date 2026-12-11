use std::time::Duration;
use web_time::Instant;

use aqua_core::Transform2D;
use artisan_api::ThreadId;

use crate::composer::draft_session::Posting;
use crate::ui::chrome::glide::{CubicBezier, Glide, Transition};

pub(crate) const DOCK_KEY: &str = "composer-dock";
pub(crate) const STAGE_KEY: &str = "new-thread-stage";
const MOVE: Transition = Transition {
    duration: Duration::from_millis(400),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Centered {
    composer_bottom: f32,
    stage_bottom: f32,
}

#[derive(Clone, Debug, PartialEq)]
enum Stage {
    Away,
    Centered(Option<Centered>),
    Launched { from: f32, thread: ThreadId },
    Docked(ThreadId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComposerGlide {
    stage: Stage,
    shift: Glide,
}

impl Default for ComposerGlide {
    fn default() -> Self {
        Self {
            stage: Stage::Away,
            shift: Glide::Resting(0.0),
        }
    }
}

pub(crate) enum Route<'a> {
    NewThread(Posting),
    Thread {
        thread: &'a ThreadId,
        sent: Option<ThreadId>,
    },
    Elsewhere,
}

impl ComposerGlide {
    pub(crate) fn follow(
        &mut self,
        route: Route<'_>,
        lift: f32,
        now: Instant,
        reduced_motion: bool,
    ) {
        match route {
            Route::NewThread(posting) => self.new_thread(posting, lift, now, reduced_motion),
            Route::Thread { thread, sent } => {
                if let Some(sent) = sent.filter(|sent| sent == thread) {
                    self.new_thread(Posting::Sending(sent), lift, now, reduced_motion);
                }
                self.leave(Some(thread));
            }
            Route::Elsewhere => self.leave(None),
        }
    }

    fn observe_centered(&mut self, composer_bottom: f32, stage_bottom: f32) {
        if let Stage::Centered(_) = self.stage {
            self.stage = Stage::Centered(Some(Centered {
                composer_bottom,
                stage_bottom,
            }));
        }
    }

    fn new_thread(&mut self, posting: Posting, lift: f32, now: Instant, reduced_motion: bool) {
        match posting {
            Posting::Sending(thread) => self.launch(thread, lift, now, reduced_motion),
            Posting::Accepted(thread) if self.launched_into(&thread) => {}
            Posting::Accepted(_) | Posting::Idle | Posting::Failed => {
                self.center(now, reduced_motion);
            }
        }
    }

    #[must_use]
    pub(crate) fn awaits(&self, posting: &Posting) -> bool {
        self.wants_launch(posting) != self.launched()
    }

    fn wants_launch(&self, posting: &Posting) -> bool {
        match posting {
            Posting::Sending(_) => true,
            Posting::Accepted(thread) => self.launched_into(thread),
            Posting::Idle | Posting::Failed => false,
        }
    }

    fn center(&mut self, now: Instant, reduced_motion: bool) {
        match &self.stage {
            Stage::Centered(_) => {}
            Stage::Away | Stage::Docked(_) => {
                self.stage = Stage::Centered(None);
                self.shift = Glide::Resting(0.0);
            }
            Stage::Launched { from, .. } => {
                let back = self.shift(now) - from;
                self.stage = Stage::Centered(None);
                self.shift = Glide::Resting(back).retarget(0.0, now, MOVE, reduced_motion);
            }
        }
    }

    fn launched_into(&self, thread: &ThreadId) -> bool {
        matches!(&self.stage, Stage::Launched { thread: sent, .. } if sent == thread)
    }

    fn launch(&mut self, thread: ThreadId, lift: f32, now: Instant, reduced_motion: bool) {
        let centered = match &self.stage {
            Stage::Launched { .. } => return,
            Stage::Away | Stage::Docked(_) => None,
            Stage::Centered(centered) => *centered,
        };
        if let Some(centered) = centered {
            let from = centered.composer_bottom + lift - centered.stage_bottom;
            let start = from + self.shift(now);
            self.stage = Stage::Launched { from, thread };
            self.shift = Glide::Resting(start).retarget(0.0, now, MOVE, reduced_motion);
        } else {
            self.stage = Stage::Launched { from: 0.0, thread };
            self.shift = Glide::Resting(0.0);
        }
    }

    fn leave(&mut self, thread: Option<&ThreadId>) {
        match (&self.stage, thread) {
            (Stage::Launched { thread: sent, .. }, Some(thread)) if sent == thread => {
                self.stage = Stage::Docked(thread.clone());
            }
            (Stage::Docked(docked), Some(thread)) if docked == thread => {}
            _ => *self = Self::default(),
        }
    }

    #[must_use]
    pub(crate) const fn launched(&self) -> bool {
        matches!(self.stage, Stage::Launched { .. })
    }

    #[must_use]
    pub(crate) fn shift(&self, now: Instant) -> f32 {
        self.shift.value(now, MOVE)
    }

    #[must_use]
    fn transform(&self, now: Instant) -> Transform2D {
        Transform2D::translate(0.0, self.shift(now))
    }

    pub(crate) fn sync(&mut self, ui: &mut aqua::UiApp, now: Instant) -> bool {
        let keyed = |ui: &aqua::UiApp, key: &str| {
            ui.tree()
                .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key)))
        };
        if let Stage::Centered(_) = self.stage
            && let (Some(dock), Some(stage)) = (keyed(ui, DOCK_KEY), keyed(ui, STAGE_KEY))
            && let (Some(composer), Some(stage)) = (
                ui.tree().pre_transform_rect(dock),
                ui.tree().pre_transform_rect(stage),
            )
        {
            self.observe_centered(composer.y + composer.h, stage.y + stage.h);
        }
        let moving = self.shift.running();
        if moving
            && let Some(dock) = keyed(ui, DOCK_KEY)
            && let Some(record) = ui.tree().get(dock)
        {
            let mut paint = record.paint().clone();
            paint.transform = Some(self.transform(now));
            ui.tree_mut().set_paint(dock, paint);
        }
        self.shift = self.shift.settle(now);
        moving
    }
}

#[cfg(test)]
#[path = "../../tests/shell/composer_glide.rs"]
mod tests;
