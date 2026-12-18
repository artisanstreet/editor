use artisan_api::SettingDecl;
use serde_json::Value;
#[cfg(target_arch = "wasm32")]
use std::sync::OnceLock;

const PHONE_SHORT_SIDE_BELOW: f64 = 600.0;
const PHONE_ZOOM_PERCENT: u32 = 75;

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
    pub fn zoom_percent(self, stored: Option<&Value>) -> u32 {
        let decl = artisan_api::setting_decl(artisan_api::ZOOM_KEY)
            .expect("invariant: the scaling is a declared Editor setting");
        stored
            .filter(|value| decl.check(value).is_ok())
            .map_or_else(|| self.default_zoom_percent(decl), whole_percent)
    }

    fn default_zoom_percent(self, decl: &SettingDecl) -> u32 {
        match self {
            Self::Standard => whole_percent(&decl.default_value()),
            Self::PhoneBrowser => PHONE_ZOOM_PERCENT,
        }
    }
}

fn whole_percent(value: &Value) -> u32 {
    value
        .as_u64()
        .and_then(|percent| u32::try_from(percent).ok())
        .expect("invariant: an accepted scaling is a whole percent")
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
