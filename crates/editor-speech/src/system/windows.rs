use windows_registry::CURRENT_USER;

use super::Probe;
use crate::{Language, keyboard};

const USER_PROFILE: &str = r"Control Panel\International\User Profile";
const INTERNATIONAL: &str = r"Control Panel\International";
const PRELOAD: &str = r"Keyboard Layout\Preload";

pub(super) fn probe(probe: &mut Probe) {
    match CURRENT_USER
        .open(USER_PROFILE)
        .and_then(|key| key.get_multi_string("Languages"))
    {
        Ok(tags) => probe.languages.extend_tags(tags.iter().map(String::as_str)),
        Err(error) => tracing::warn!(%error, key = USER_PROFILE, "read the Windows user languages"),
    }
    match CURRENT_USER
        .open(INTERNATIONAL)
        .and_then(|key| key.get_string("LocaleName"))
    {
        Ok(name) => probe.format = Language::from_tag(&name),
        Err(error) => {
            tracing::warn!(%error, key = INTERNATIONAL, "read the Windows regional format");
        }
    }
    match preload() {
        Ok(layouts) => {
            for layout in layouts {
                if let Some(language) = keyboard::from_windows_layout(&layout) {
                    probe.keyboards.push(language);
                }
            }
        }
        Err(error) => tracing::warn!(%error, key = PRELOAD, "read the Windows keyboard layouts"),
    }
}

fn preload() -> windows_registry::Result<Vec<String>> {
    let key = CURRENT_USER.open(PRELOAD)?;
    let mut entries: Vec<(u32, String)> = Vec::new();
    for (name, value) in key.values()? {
        let layout = String::try_from(value)?;
        match name.parse::<u32>() {
            Ok(order) => entries.push((order, layout)),
            Err(error) => tracing::warn!(name, %error, "read a Windows keyboard layout slot"),
        }
    }
    entries.sort_by_key(|(order, _)| *order);
    Ok(entries.into_iter().map(|(_, layout)| layout).collect())
}
