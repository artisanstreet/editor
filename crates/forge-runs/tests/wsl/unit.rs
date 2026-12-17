use super::{FindDistributionError, distribution_in};

#[test]
fn the_distribution_is_read_from_where_windows_sees_the_root_folder() {
    for (root, name) in [
        (r"\\wsl.localhost\Ubuntu\", "Ubuntu"),
        (r"\\wsl$\Ubuntu-24.04\", "Ubuntu-24.04"),
        (r"\\wsl.localhost\My Distro", "My Distro"),
    ] {
        assert_eq!(distribution_in(root).expect(root), name);
    }
    for root in ["", "/", r"C:\", r"\\wsl.localhost\", r"\\studio\share\"] {
        assert!(
            matches!(
                distribution_in(root),
                Err(FindDistributionError::Unnamed { .. })
            ),
            "{root} names no distribution"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_forge_started_as_a_service_still_knows_its_distribution() {
    let super::Machine::Wsl { .. } = super::Machine::current() else {
        return;
    };
    let found = super::ask_wsl().expect("WSL names its distribution without the login variables");
    if let Ok(inherited) = std::env::var(super::NAME_VARIABLE) {
        assert_eq!(found, inherited);
    }
}
