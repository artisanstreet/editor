mod above;
mod front;
mod gnome;
mod hyprland;
mod kde;
mod menus;
mod places;
mod sway;

pub use front::{bring, programs};
pub use menus::with_open_menus;
pub use places::placed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Desktop {
    Gnome,
    Hyprland,
    Kde,
    Sway,
    Other,
    X11,
}

impl Desktop {
    fn of(variable: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name| variable(name).is_some_and(|value| !value.is_empty());
        let named = |wanted: &str| {
            variable("XDG_CURRENT_DESKTOP").is_some_and(|names| {
                names
                    .split(':')
                    .any(|name| name.trim().eq_ignore_ascii_case(wanted))
            })
        };
        if !set("WAYLAND_DISPLAY") {
            Self::X11
        } else if set("HYPRLAND_INSTANCE_SIGNATURE") {
            Self::Hyprland
        } else if set("SWAYSOCK") {
            Self::Sway
        } else if named("kde") {
            Self::Kde
        } else if named("gnome") {
            Self::Gnome
        } else {
            Self::Other
        }
    }

    fn here() -> Self {
        Self::of(|name| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned()))
    }
}

pub fn prepare() {
    let prepared = match Desktop::here() {
        Desktop::Gnome => gnome::install().map_err(|error| crate::chain(&error)),
        Desktop::Kde => kde::allow().map_err(|error| crate::chain(&error)),
        Desktop::Hyprland | Desktop::Sway | Desktop::Other | Desktop::X11 => Ok(()),
    };
    if let Err(error) = prepared {
        eprintln!("prepare this desktop for agents: {error}");
    }
}

#[cfg(test)]
#[path = "../tests/linux.rs"]
mod tests;
