use super::theme::{ArtisanTheme, Oklch, Opacity};
use aqua_core::{DisplayItem, Insets, Rect, Size};
use aqua_ui::{
    element::{Canvas, Element},
    style::Style,
};

pub const WINDOW_CONTROLS: &str = "artisan-window-controls";
const DIALOG_BLUR: f32 = 4.0;
const VIEWER_BLUR: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    blur: f32,
    shade: Oklch,
}

impl Backdrop {
    #[must_use]
    pub fn dialog(theme: &ArtisanTheme) -> Self {
        Self {
            blur: DIALOG_BLUR,
            shade: theme.colors.black.at(Opacity::DialogBackdrop),
        }
    }

    #[must_use]
    pub fn viewer(theme: &ArtisanTheme, presence: f32) -> Self {
        let shade = if theme.colors.mode.is_dark() {
            theme.colors.background
        } else {
            Oklch::new(0.18, 0.0, 0.0)
        };
        Self {
            blur: VIEWER_BLUR * presence,
            shade: shade.at(Opacity::ViewerBackdrop).fade(presence),
        }
    }

    pub fn panes(
        self,
        window: Size,
        controls: Size,
        strip: Option<Insets>,
    ) -> impl Iterator<Item = Element> {
        areas(window, controls)
            .into_iter()
            .filter_map(move |area| match strip {
                Some(strip) => beside_strip(area, window, strip),
                None => Some(area),
            })
            .map(move |area| self.pane(area))
    }

    fn pane(self, area: Rect) -> Element {
        let fill = self.shade.to_paint();
        Canvas::new()
            .style(Style::new().absolute_at(Some(area.x), Some(area.y), None, None))
            .width(area.w)
            .height(area.h)
            .on_paint(move |bounds| {
                vec![
                    DisplayItem::BackdropBlur {
                        bounds,
                        radius: self.blur,
                    },
                    DisplayItem::Rect {
                        bounds,
                        radius: 0.0,
                        fill,
                        border_width: 0.0,
                        border_color: aqua_core::Oklch::TRANSPARENT,
                        shadow: None,
                    },
                ]
            })
            .build()
            .exclude_from_hit_testing()
    }
}

#[must_use]
pub fn window_controls(app: &aqua::UiApp) -> Size {
    app.find_debug_selector(WINDOW_CONTROLS)
        .and_then(|node| app.tree().visual_rect(node))
        .map_or(Size { w: 0.0, h: 0.0 }, |controls| Size {
            w: controls.w,
            h: controls.y + controls.h,
        })
}

#[must_use]
pub fn areas(window: Size, controls: Size) -> Vec<Rect> {
    let controls = Size {
        w: controls.w.clamp(0.0, window.w),
        h: controls.h.clamp(0.0, window.h),
    };
    let beside = Rect {
        x: 0.0,
        y: 0.0,
        w: window.w - controls.w,
        h: controls.h,
    };
    let below = Rect {
        x: 0.0,
        y: controls.h,
        w: window.w,
        h: window.h - controls.h,
    };
    [beside, below]
        .into_iter()
        .filter(|area| area.w > 0.0 && area.h > 0.0)
        .collect()
}

#[must_use]
pub fn beside_strip(area: Rect, viewport: Size, strip: Insets) -> Option<Rect> {
    let x = area.x.max(strip.left);
    let y = area.y.max(strip.top);
    let w = area.right().min(viewport.w - strip.right) - x;
    let h = area.bottom().min(viewport.h - strip.bottom) - y;
    (w > 0.0 && h > 0.0).then_some(Rect { x, y, w, h })
}
