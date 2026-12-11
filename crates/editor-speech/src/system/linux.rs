use std::{env, fs, io, path::PathBuf};

use super::Probe;
use crate::keyboard;

type Parse = fn(&str) -> Vec<&str>;

pub(super) fn probe(probe: &mut Probe) {
    if let Some(list) = env::var_os("LANGUAGE") {
        let list = list.to_string_lossy();
        probe.languages.extend_tags(list.split(':'));
    }
    if let Some(layouts) = env::var_os("XKB_DEFAULT_LAYOUT") {
        let layouts = layouts.to_string_lossy();
        push_layouts(probe, layouts.split(','));
    }
    let home = env::var_os("HOME").map(PathBuf::from);
    let sources: [(Option<PathBuf>, Parse); 3] = [
        (
            home.map(|home| home.join(".config/kxkbrc")),
            keyboard::layouts_from_kxkbrc,
        ),
        (
            Some(PathBuf::from("/etc/X11/xorg.conf.d/00-keyboard.conf")),
            keyboard::layouts_from_xorg,
        ),
        (
            Some(PathBuf::from("/etc/default/keyboard")),
            keyboard::layouts_from_default_keyboard,
        ),
    ];
    for (path, parse) in sources {
        let Some(path) = path else { continue };
        match fs::read_to_string(&path) {
            Ok(text) => push_layouts(probe, parse(&text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "read the keyboard layouts");
            }
        }
    }
}

fn push_layouts<'a>(probe: &mut Probe, layouts: impl IntoIterator<Item = &'a str>) {
    for layout in layouts {
        if let Some(language) = keyboard::from_xkb_layout(layout) {
            probe.keyboards.push(language);
        }
    }
}
