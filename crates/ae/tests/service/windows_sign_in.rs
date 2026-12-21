use super::*;

#[test]
fn windows_starts_the_named_distributions_forge_and_keeps_the_distribution_running() {
    assert_eq!(
        command("Ubuntu-24.04").expect("a plain distribution name fits"),
        "conhost.exe --headless wsl.exe -d \"Ubuntu-24.04\" --exec sh -c \"cd && .local/bin/ae forge start; exec tail -f /dev/null\""
    );
}

#[test]
fn a_distribution_name_that_would_break_out_of_the_command_is_refused() {
    for distro in ["", "Ubu\"ntu", "%TEMP%", "two\nlines"] {
        assert!(
            matches!(command(distro), Err(SignInError::Unrepresentable { .. })),
            "{distro:?}"
        );
    }
}
