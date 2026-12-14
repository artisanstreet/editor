use crate::ui::theme::ArtisanTheme;
use aqua_core::{DisplayItem, Rect, Role};
use aqua_ui::element::{Canvas, Element};
use std::time::Duration;
use web_time::Instant;

const MARK_DELAY: Duration = Duration::from_millis(500);
const MARK_FADE: Duration = Duration::from_millis(200);

#[derive(Debug, Default)]
pub struct WordmarkLoader {
    mounted: Option<(&'static str, Instant)>,
}

impl WordmarkLoader {
    pub(crate) fn reset(&mut self) {
        self.mounted = None;
    }

    pub(crate) fn build(
        &mut self,
        theme: &ArtisanTheme,
        clock: &crate::core::Clock,
        reduced_motion: bool,
        key: &'static str,
    ) -> Element {
        let mounted = self.mounted.map_or_else(|| clock.now(), |(_, at)| at);
        self.mounted = Some((key, mounted));
        let clock = clock.clone();
        let started = mounted + MARK_DELAY;
        let height = 48.0 * 2.2515;
        let width = height * (136.675 / 225.15);
        let source: std::sync::Arc<str> =
            editor_assets::get(editor_assets::AssetId::ARTISAN_WORDMARK_STACKED)
                .source
                .into();
        let foreground = theme.colors.text;
        let muted = theme.colors.text_muted;
        Canvas::new()
            .width(width)
            .height(height)
            .on_paint(move |bounds| {
                let vector = |color| DisplayItem::SvgMask {
                    bounds,
                    source: std::sync::Arc::clone(&source),
                    tint: Some(color),
                    opacity: 1.0,
                };
                if reduced_motion {
                    return vec![vector(foreground.to_reference_paint())];
                }
                let elapsed = clock.now().checked_duration_since(started);
                let Some(elapsed) = elapsed else {
                    return Vec::new();
                };
                let opacity = (elapsed.as_secs_f32() / MARK_FADE.as_secs_f32()).clamp(0.0, 1.0);
                let progress = (elapsed.as_secs_f32() / 3.0).fract();
                let band = bounds.w * 0.6;
                let slice_width = band / 9.0;
                let leading = (bounds.w + band).mul_add(progress, -band);
                let mut items = vec![vector(muted.fade(opacity).to_reference_paint())];
                for slice in 0_u8..9 {
                    let left = slice_width.mul_add(f32::from(slice), leading);
                    let position = (f32::from(slice) + 0.5) / 9.0;
                    let strength = (position * std::f32::consts::TAU).cos().mul_add(-0.5, 0.5);
                    items.push(DisplayItem::PushContentMask {
                        bounds: Rect {
                            x: bounds.x + left,
                            y: bounds.y,
                            w: slice_width,
                            h: bounds.h,
                        },
                    });
                    items.push(vector(
                        foreground.fade(opacity * strength).to_reference_paint(),
                    ));
                    items.push(DisplayItem::PopClip);
                }
                items
            })
            .build()
            .with_key(key)
            .debug_selector(key)
            .role(Role::ProgressIndicator)
            .aria_label("Loading")
    }

    pub(crate) fn deadline(&self, now: Instant, reduced_motion: bool) -> Option<Instant> {
        if reduced_motion {
            return None;
        }
        self.mounted
            .map(|(_, mounted)| mounted + MARK_DELAY)
            .filter(|deadline| *deadline > now)
    }

    pub(crate) fn animated_key(&self, now: Instant, reduced_motion: bool) -> Option<&'static str> {
        self.mounted
            .filter(|(_, at)| !reduced_motion && now >= *at + MARK_DELAY)
            .map(|(key, _)| key)
    }
}
