use std::path::{Path, PathBuf};

const ENTRY: &str = "artisan-forge.desktop";

pub(super) fn entry_path(config: &Path) -> PathBuf {
    config.join("autostart").join(ENTRY)
}

fn argument(path: &Path) -> String {
    let mut quoted = String::from('"');
    for character in path.to_string_lossy().chars() {
        match character {
            '"' | '`' | '$' => {
                quoted.push_str(r"\\");
                quoted.push(character);
            }
            '\\' => quoted.push_str(r"\\\\"),
            '%' => quoted.push_str("%%"),
            '\n' => quoted.push_str(r"\n"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

fn command(forge: &Path) -> String {
    format!("Exec={} --log ", argument(forge))
}

pub(super) fn entry_text(forge: &Path, log: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Artisan Forge\n{}{}\nTerminal=false\nNoDisplay=true\n",
        command(forge),
        argument(log)
    )
}

pub(super) fn entry_runs(text: &str, forge: &Path) -> bool {
    let command = command(forge);
    text.lines().any(|line| line.starts_with(&command))
}

pub(super) fn exists() -> bool {
    !crate::platform::in_wsl()
        && std::env::var_os("XDG_CURRENT_DESKTOP").is_some_and(|desktop| !desktop.is_empty())
}

#[cfg(test)]
#[path = "../../tests/service/session.rs"]
mod tests;
