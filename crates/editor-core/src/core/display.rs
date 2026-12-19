#[cfg(target_arch = "wasm32")]
use std::sync::OnceLock;

const PHONE_SHORT_SIDE_BELOW: f64 = 600.0;
const PHONE_FULL_SIZE: f64 = 0.75;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Standard,
    PhoneBrowser,
}

impl Display {
    #[must_use]
    pub fn of(width: f64, height: f64, touch_first: bool) -> Self {
        if touch_first && width.min(height) < PHONE_SHORT_SIDE_BELOW {
            Self::PhoneBrowser
        } else {
            Self::Standard
        }
    }

    #[cfg(target_arch = "wasm32")]
    #[must_use]
    pub fn current() -> Self {
        static CURRENT: OnceLock<Display> = OnceLock::new();
        *CURRENT.get_or_init(|| {
            browser_display().unwrap_or_else(|error| {
                web_sys::console::warn_1(&error);
                Self::Standard
            })
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub const fn current() -> Self {
        Self::Standard
    }

    #[must_use]
    pub const fn full_size(self) -> f64 {
        match self {
            Self::Standard => 1.0,
            Self::PhoneBrowser => PHONE_FULL_SIZE,
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn browser_display() -> Result<Display, web_sys::wasm_bindgen::JsValue> {
    let window = web_sys::window()
        .ok_or_else(|| web_sys::wasm_bindgen::JsValue::from_str("no browser window"))?;
    let screen = window.screen()?;
    let pointer = window.match_media("(pointer: coarse)")?.ok_or_else(|| {
        web_sys::wasm_bindgen::JsValue::from_str("the browser reports no pointer")
    })?;
    Ok(Display::of(
        f64::from(screen.width()?),
        f64::from(screen.height()?),
        pointer.matches(),
    ))
}
