const VAULTS: [&str; 24] = [
    "1password",
    "bitwarden",
    "dashlane",
    "enpass",
    "gnome secrets",
    "gopass",
    "keepass",
    "keepassdx",
    "keepassxc",
    "keeper",
    "keeper password manager",
    "keychain access",
    "kwalletmanager",
    "kwalletmanager5",
    "lastpass",
    "nordpass",
    "padloc",
    "passwords",
    "passwords and keys",
    "proton pass",
    "protonpass",
    "roboform",
    "seahorse",
    "strongbox",
];

const PROMPTS: [&str; 26] = [
    "authentication agent",
    "consent",
    "coreautha",
    "coreservicesuiagent",
    "credentialuibroker",
    "credwiz",
    "gcr-prompter",
    "hyprpolkitagent",
    "ksecretd",
    "kwalletd5",
    "kwalletd6",
    "lockapp",
    "logonui",
    "loginwindow",
    "lxpolkit",
    "org.kde.polkit-kde-authentication-agent-1",
    "polkit-gnome-authentication-agent-1",
    "polkit-kde-authentication-agent-1",
    "polkit-mate-authentication-agent-1",
    "screensaverengine",
    "securityagent",
    "universalaccessauthwarn",
    "usernotificationcenter",
    "windows security",
    "xdg-desktop-portal-gnome",
    "xdg-desktop-portal-kde",
];

const ARTISAN: [&str; 5] = [
    "artisan",
    "artisan editor",
    "artisan-desktop-helper",
    "artisan-editor",
    "editor-aqua",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Protection {
    Vault,
    Prompt,
    Artisan,
}

impl Protection {
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::Vault => "Password managers are always left to the user.",
            Self::Prompt => "System security prompts and lock screens are always left to the user.",
            Self::Artisan => {
                "Artisan's own window holds the user's approvals, so agents can't use it."
            }
        }
    }
}

pub(crate) fn protection(app: &str) -> Option<Protection> {
    let lower = app.trim().to_lowercase();
    let file = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);
    let name = [".exe", ".app", ".desktop"]
        .iter()
        .find_map(|suffix| file.strip_suffix(suffix))
        .unwrap_or(file);
    let is = |known: &[&str]| known.contains(&name);
    if is(&ARTISAN) {
        Some(Protection::Artisan)
    } else if is(&PROMPTS) || name.starts_with("pinentry") {
        Some(Protection::Prompt)
    } else if is(&VAULTS) || name.starts_with("1password") || name.starts_with("keepass") {
        Some(Protection::Vault)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "../tests/protected.rs"]
mod tests;
