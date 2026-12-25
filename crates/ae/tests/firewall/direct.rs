use super::*;

const UFW_ON: &str =
    "# /etc/ufw/ufw.conf\n#\n\n# Set to yes to start on boot.\nENABLED=yes\n\nLOGLEVEL=low\n";
const UFW_DROPS: &str =
    "IPV6=yes\nDEFAULT_INPUT_POLICY=\"DROP\"\nDEFAULT_OUTPUT_POLICY=\"ACCEPT\"\n";

#[test]
fn an_enabled_ufw_that_drops_incoming_connections_stands_between_editors_and_forge() {
    assert!(ufw_filters(UFW_ON, UFW_DROPS));
    assert!(ufw_filters("ENABLED = YES\n", ""));
}

#[test]
fn a_ufw_that_is_off_missing_or_lets_everything_in_does_not() {
    assert!(!ufw_filters("ENABLED=no\n", UFW_DROPS));
    assert!(!ufw_filters("#ENABLED=yes\n", UFW_DROPS));
    assert!(!ufw_filters("", ""));
    assert!(!ufw_filters(UFW_ON, "DEFAULT_INPUT_POLICY=\"ACCEPT\"\n"));
}

#[test]
fn the_macos_firewall_is_on_in_every_state_but_zero() {
    assert_eq!(
        macos_firewall_is_on("Firewall is disabled. (State = 0)\n"),
        Some(false)
    );
    assert_eq!(
        macos_firewall_is_on("Firewall is enabled. (State = 1) \n"),
        Some(true)
    );
    assert_eq!(
        macos_firewall_is_on(
            "Firewall is set to block all non-essential incoming connections. (State = 2)"
        ),
        Some(true)
    );
    assert_eq!(macos_firewall_is_on("usage: socketfilterfw"), None);
}

#[test]
fn macos_tells_a_permitted_forge_from_a_blocked_and_an_unlisted_one() {
    let forge = "/Users/a/Library/Application Support/Artisan Street/Forge/forge";
    assert_eq!(
        macos_app_rule(&format!("Incoming connection to {forge} is permitted. \n")),
        AppRule::Permitted
    );
    assert_eq!(
        macos_app_rule(&format!("Incoming connection to {forge} is blocked. \n")),
        AppRule::Blocked
    );
    assert_eq!(
        macos_app_rule("The application is not part of the firewall \n"),
        AppRule::Unlisted
    );
}

#[test]
fn the_macos_hint_survives_a_folder_name_with_spaces_and_quotes() {
    assert_eq!(
        macos_allow(Path::new("/Users/o'neil/Application Support/Forge/forge")),
        r"sudo /usr/libexec/ApplicationFirewall/socketfilterfw --add '/Users/o'\''neil/Application Support/Forge/forge' && sudo /usr/libexec/ApplicationFirewall/socketfilterfw --unblockapp '/Users/o'\''neil/Application Support/Forge/forge'"
    );
}

#[test]
fn status_names_the_firewall_and_the_command_that_lets_editors_through() {
    assert_eq!(ufw_allow(DirectPort::Primary), "sudo ufw allow 47910/tcp");
    assert_eq!(
        firewalld_allow(DirectPort::Fallback),
        "sudo firewall-cmd --permanent --add-port=27910/tcp && sudo firewall-cmd --reload"
    );
    let unsure = Direct::Unsure {
        by: Guard::Ufw,
        allow: ufw_allow(DirectPort::Primary),
    }
    .to_string();
    assert!(unsure.contains("`sudo ufw allow 47910/tcp`"), "{unsure}");
    assert!(
        unsure
            .split('`')
            .next()
            .is_some_and(|said| said.contains("ufw")),
        "{unsure}"
    );
    let blocked = Direct::Blocked {
        by: Guard::Firewalld,
        allow: firewalld_allow(DirectPort::Fallback),
    }
    .to_string();
    assert!(
        blocked.contains(
            "`sudo firewall-cmd --permanent --add-port=27910/tcp && sudo firewall-cmd --reload`"
        ),
        "{blocked}"
    );
    assert!(
        blocked
            .split('`')
            .next()
            .is_some_and(|said| said.contains("firewalld")),
        "{blocked}"
    );
}
