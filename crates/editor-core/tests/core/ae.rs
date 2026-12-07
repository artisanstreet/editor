use super::failure_detail;

#[test]
fn a_rejected_flag_reports_claps_error_not_its_help_hint() {
    let stderr = "error: unexpected argument '--core_url' found\n\n  tip: a similar argument exists: '--core'\n\nUsage: ae account --core <CORE> <COMMAND>\n\nFor more information, try '--help'.\n";

    assert_eq!(
        failure_detail(stderr),
        "unexpected argument '--core_url' found"
    );
}

#[test]
fn a_failed_step_reports_aes_error_chain() {
    let stderr = "error: start an enrollment for \"desk\": could not reach Core\n";

    assert_eq!(
        failure_detail(stderr),
        "start an enrollment for \"desk\": could not reach Core"
    );
}

#[test]
fn output_without_an_error_line_reports_its_last_line() {
    assert_eq!(
        failure_detail("warming up\nForge stopped\n\n"),
        "Forge stopped"
    );
    assert_eq!(failure_detail("  \n"), "no message");
}
