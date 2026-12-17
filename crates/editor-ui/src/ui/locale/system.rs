use super::FALLBACK;
use icu_locale_core::Locale;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SystemLocales {
    pub numbers: Locale,
    pub time: Locale,
}

impl SystemLocales {
    #[cfg(any(not(windows), test))]
    pub(crate) fn from_environment(variable: impl Fn(&str) -> Option<String>) -> Self {
        let category = |name: &str| {
            ["LC_ALL", name, "LANG"]
                .into_iter()
                .find_map(|key| variable(key).filter(|value| !value.is_empty()))
                .and_then(|value| posix_locale(&value))
                .unwrap_or(FALLBACK)
        };
        Self {
            numbers: category("LC_NUMERIC"),
            time: category("LC_TIME"),
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn uniform(locale: Locale) -> Self {
        Self {
            numbers: locale.clone(),
            time: locale,
        }
    }
}

#[cfg(any(not(windows), test))]
pub(super) fn posix_locale(value: &str) -> Option<Locale> {
    let name = value
        .split(['.', '@'])
        .next()
        .expect("invariant: split yields at least one piece");
    match name {
        "" | "C" | "POSIX" => None,
        name => match Locale::try_from_str(&name.replace('_', "-")) {
            Ok(locale) => Some(locale),
            Err(error) => {
                tracing::warn!(value, %error, "parse the locale setting; formatting for en-US");
                None
            }
        },
    }
}

#[cfg(windows)]
pub(super) fn detect() -> SystemLocales {
    let key = match windows_registry::CURRENT_USER.open(r"Control Panel\International") {
        Ok(key) => key,
        Err(error) => {
            tracing::warn!(%error, "read the Windows regional settings");
            return SystemLocales::uniform(FALLBACK);
        }
    };
    let mut locales = SystemLocales::uniform(match key.get_string("LocaleName") {
        Ok(name) => windows_locale(&name),
        Err(error) => {
            tracing::warn!(%error, "read the Windows user locale");
            FALLBACK
        }
    });
    match key.get_string("iTime") {
        Ok(cycle) => apply_hour_cycle(&mut locales.time, &cycle),
        Err(error) => tracing::warn!(%error, "use the locale's default clock"),
    }
    locales
}

#[cfg(any(windows, test))]
pub(super) fn apply_hour_cycle(locale: &mut Locale, cycle: &str) {
    use icu_locale_core::extensions::unicode::{key, value};
    let hour_cycle = match cycle {
        "0" => value!("h12"),
        "1" => value!("h23"),
        other => {
            tracing::warn!(other, "unknown Windows clock preference");
            return;
        }
    };
    locale
        .extensions
        .unicode
        .keywords
        .set(key!("hc"), hour_cycle);
}

#[cfg(any(windows, test))]
pub(super) fn windows_locale(name: &str) -> Locale {
    let tag = name.split_once('_').map_or(name, |(tag, _sort_order)| tag);
    match Locale::try_from_str(tag) {
        Ok(locale) => locale,
        Err(error) => {
            tracing::warn!(name, %error, "parse the Windows user locale; formatting for en-US");
            FALLBACK
        }
    }
}

#[cfg(not(windows))]
pub(super) fn detect() -> SystemLocales {
    SystemLocales::from_environment(|key| {
        let value = std::env::var_os(key).map(|value| value.to_string_lossy().into_owned());
        #[cfg(any(target_arch = "wasm32", target_vendor = "apple"))]
        if key == "LANG" && value.as_deref().is_none_or(str::is_empty) {
            return sys_locale::get_locale();
        }
        value
    })
}
