use super::{Protection, protection};

#[test]
fn protected_apps_are_known_by_name_path_and_program() {
    for (app, kind) in [
        ("1Password 8", Protection::Vault),
        (
            r"C:\Program Files\KeePassXC\KeePassXC.exe",
            Protection::Vault,
        ),
        ("/System/Applications/Passwords.app", Protection::Vault),
        ("/usr/bin/pinentry-qt", Protection::Prompt),
        ("consent.exe", Protection::Prompt),
        ("SecurityAgent", Protection::Prompt),
        ("Artisan Editor", Protection::Artisan),
    ] {
        assert_eq!(protection(app), Some(kind), "{app}");
    }
}

#[test]
fn ordinary_apps_with_similar_names_stay_usable() {
    for app in [
        "Notes",
        "Password Generator Docs",
        "Artisan Bakery",
        "Consent Forms",
    ] {
        assert_eq!(protection(app), None, "{app}");
    }
}
