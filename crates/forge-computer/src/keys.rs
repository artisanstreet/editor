#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chord {
    held: Vec<&'static str>,
    key: String,
}

fn modifier(name: &str) -> Option<&'static str> {
    match name {
        "ctrl" | "control" => Some("ctrl"),
        "shift" => Some("shift"),
        "alt" | "option" | "opt" => Some("alt"),
        "cmd" | "command" | "super" | "win" | "windows" | "meta" => {
            Some(if cfg!(target_os = "macos") {
                "cmd"
            } else if cfg!(windows) {
                "win"
            } else {
                "super"
            })
        }
        "mod" | "cmdorctrl" => Some(if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        }),
        _ => None,
    }
}

fn named(key: &str) -> Option<&'static str> {
    Some(match key {
        "enter" | "return" => "return",
        "esc" | "escape" => "escape",
        "tab" => "tab",
        "space" | "spacebar" => "space",
        "backspace" => "backspace",
        "delete" | "del" => {
            if cfg!(target_os = "macos") {
                "forward_delete"
            } else {
                "delete"
            }
        }
        "up" | "arrowup" => "up",
        "down" | "arrowdown" => "down",
        "left" | "arrowleft" => "left",
        "right" | "arrowright" => "right",
        "home" => "home",
        "end" => "end",
        "pageup" | "page_up" | "pgup" => "pageup",
        "pagedown" | "page_down" | "pgdn" => "pagedown",
        "insert" | "ins" => "insert",
        _ => return None,
    })
}

fn function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .map(str::parse::<u8>)
        .is_some_and(|number| number.is_ok_and(|number| (1..=20).contains(&number)))
}

impl Chord {
    pub(crate) fn parse(text: &str) -> Result<Self, &'static str> {
        let lower = text.trim().to_lowercase();
        let (before, last) = match lower.strip_suffix('+') {
            Some("") => ("", "+"),
            Some(before) if before.ends_with('+') => (before.trim_end_matches('+'), "+"),
            Some(_) => return Err("the chord ends without a key"),
            None => lower.rsplit_once('+').unwrap_or(("", &lower)),
        };
        let held = before
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(modifier)
            .collect::<Option<Vec<_>>>()
            .ok_or("only ctrl, shift, alt, cmd, super and mod can be held in a chord")?;
        let last = last.trim();
        let key = if let Some(name) = named(last) {
            name.to_owned()
        } else if function_key(last) || last.chars().count() == 1 {
            last.to_owned()
        } else if modifier(last).is_some() {
            return Err("a chord needs a key besides its modifiers");
        } else {
            return Err("unknown key; use names like Enter, Escape, Tab, Down, F5 or ctrl+s");
        };
        Ok(Self { held, key })
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn plain(&self) -> bool {
        self.held.is_empty()
    }

    pub(crate) fn all(&self) -> Vec<&str> {
        self.held
            .iter()
            .copied()
            .chain([self.key.as_str()])
            .collect()
    }
}

#[cfg(test)]
#[path = "../tests/keys.rs"]
mod tests;
