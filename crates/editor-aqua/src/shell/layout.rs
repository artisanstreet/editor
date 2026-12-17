pub use crate::ui::chrome::TITLEBAR_HEIGHT;
use crate::ui::form::Form;

#[cfg(not(target_os = "ios"))]
const COLUMN_WIDTH: f32 = 327.0;
#[cfg(not(target_os = "ios"))]
const LAUNCH_CHAT_WIDTH: f32 = 864.0;
pub(crate) const MIN_WINDOW_WIDTH: f32 = 720.0;
pub(crate) const MIN_WINDOW_HEIGHT: f32 = 480.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    #[must_use]
    pub fn form(self) -> Form {
        Form::of(self.width, self.height)
    }
}

#[cfg(not(target_os = "ios"))]
pub(crate) fn launch_size(visible: Option<Size>) -> Size {
    let mut size = Size {
        width: 2.0_f32.mul_add(COLUMN_WIDTH, LAUNCH_CHAT_WIDTH),
        height: 900.0,
    };
    if let Some(visible) = visible {
        size.width = size.width.min(visible.width).max(MIN_WINDOW_WIDTH);
        size.height = size.height.min(visible.height).max(MIN_WINDOW_HEIGHT);
    }
    size
}

pub(crate) const SETTINGS_MAX_WIDTH: f32 = 1320.0;
pub(crate) const SETTINGS_MARGIN: f32 = 20.0;
const SETTINGS_BLOCK_MARGIN: f32 = if cfg!(any(target_arch = "wasm32", target_os = "ios")) {
    SETTINGS_MARGIN
} else {
    TITLEBAR_HEIGHT + SETTINGS_MARGIN / 2.0
};
const SETTINGS_PHONE_BLOCK_MARGIN: f32 = if cfg!(any(target_arch = "wasm32", target_os = "ios")) {
    crate::frame::view::PHONE_PADDING
} else {
    TITLEBAR_HEIGHT
};
const SETTINGS_RAIL_WIDTH: f32 = 276.0;
const SETTINGS_SHORT_RAIL_WIDTH: f32 = 220.0;

pub(crate) fn settings_margin(form: Form) -> f32 {
    if form.phone() {
        crate::frame::view::PHONE_PADDING
    } else {
        SETTINGS_MARGIN
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingsLayout {
    pub size: Size,
    pub navigation_width: f32,
    pub fold_gap: f32,
}

impl SettingsLayout {
    #[must_use]
    pub fn page_form(self, window: Form) -> Form {
        if self.fold_gap > 0.0 {
            Form::of(
                self.size.width - self.navigation_width - self.fold_gap,
                self.size.height,
            )
        } else {
            window
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingsSpace {
    pub window: Size,
    pub fold: Option<crate::shell::duo::Span>,
}

#[must_use]
pub fn settings_layout(SettingsSpace { window, fold }: SettingsSpace) -> SettingsLayout {
    let form = window.form();
    let block_margin = if form.phone() {
        SETTINGS_PHONE_BLOCK_MARGIN
    } else {
        SETTINGS_BLOCK_MARGIN
    };
    let size = Size {
        width: 2.0f32
            .mul_add(-settings_margin(form), window.width)
            .clamp(1.0, SETTINGS_MAX_WIDTH),
        height: 2.0f32
            .mul_add(-block_margin, window.height)
            .clamp(1.0, 880.0),
    };
    if let Some(fold) = fold {
        return SettingsLayout {
            size,
            navigation_width: fold.start - settings_margin(form),
            fold_gap: fold.end - fold.start,
        };
    }
    SettingsLayout {
        size,
        navigation_width: match form {
            Form::Desktop => SETTINGS_RAIL_WIDTH.min(size.width * 0.4),
            Form::Short => SETTINGS_SHORT_RAIL_WIDTH,
            Form::Narrow => size.width,
        },
        fold_gap: 0.0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntryLayout {
    width: f32,
    max_height: f32,
}

const CONTROL_WIDTH: f32 = crate::ui::kit::control::caption::WIDTH;
const CONTROL_GLYPH: f32 = crate::ui::kit::IconSize::Md.px();
const CONTROLS_WIDTH: f32 = if cfg!(target_os = "macos") {
    0.0
} else {
    CONTROL_WIDTH * 3.0
};
pub(crate) const CONTROL_INSET_X: f32 = (CONTROL_WIDTH - CONTROL_GLYPH) / 2.0;
pub(crate) const CONTROL_INK_INSET: f32 = CONTROL_GLYPH * 5.0 / 24.0;

pub(crate) fn caption_controls(theme: &crate::ui::theme::ArtisanTheme) -> aqua_core::Size {
    if cfg!(any(
        target_arch = "wasm32",
        target_os = "ios",
        target_os = "macos"
    )) {
        aqua_core::Size { w: 0.0, h: 0.0 }
    } else {
        aqua_core::Size {
            w: CONTROL_WIDTH * 3.0,
            h: crate::frame::strip::bar_height(theme),
        }
    }
}

pub(crate) fn meter_right(inspector: Option<f32>) -> f32 {
    inspector.unwrap_or(0.0).max(CONTROLS_WIDTH) + crate::ui::kit::Space::S12.px()
}

pub(crate) fn header_right_inset(meter_right: f32, has_meter: bool) -> f32 {
    if has_meter {
        (meter_right + crate::ui::kit::Space::S24.px() - CONTROLS_WIDTH).max(0.0)
    } else {
        0.0
    }
}
