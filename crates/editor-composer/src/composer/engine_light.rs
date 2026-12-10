use artisan_api::EngineId;
use editor_ui::chrome::glide::{CubicBezier, Glide, Transition};
use std::time::Duration;
use web_time::Instant;

const LIGHT_WIDTH: f32 = 32.0;

const TRAVEL: Transition = Transition {
    duration: Duration::from_millis(250),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};

#[derive(Debug)]
struct Lit {
    engine: EngineId,
    glide: Glide,
}

#[derive(Debug, Default)]
pub struct EngineLight {
    lit: Option<Lit>,
}

impl EngineLight {
    pub fn measure(
        &mut self,
        engine: EngineId,
        left: f32,
        width: f32,
        now: Instant,
        reduced_motion: bool,
    ) -> bool {
        let target = light_left(left, width);
        let glide = match self.lit.take() {
            Some(lit) if lit.engine == engine => {
                let unchanged = lit.glide.target().to_bits() == target.to_bits();
                let glide = if unchanged {
                    lit.glide
                } else {
                    Glide::Resting(target)
                };
                self.lit = Some(Lit { engine, glide });
                return !unchanged;
            }
            Some(lit) => lit.glide.retarget(target, now, TRAVEL, reduced_motion),
            None => Glide::Resting(target),
        };
        self.lit = Some(Lit { engine, glide });
        true
    }

    pub fn animating(&self) -> bool {
        self.lit.as_ref().is_some_and(|lit| lit.glide.running())
    }

    pub fn frame(&mut self, now: Instant) -> Option<(f32, bool)> {
        let lit = self.lit.as_mut()?;
        let left = lit.glide.value(now, TRAVEL);
        lit.glide = lit.glide.settle(now);
        Some((left, lit.glide.running()))
    }
}

fn light_left(left: f32, width: f32) -> f32 {
    left + ((width - LIGHT_WIDTH) / 2.0).max(0.0)
}

#[cfg(test)]
#[path = "../../tests/composer/engine_light.rs"]
mod tests;
