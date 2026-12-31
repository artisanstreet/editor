use super::failure_detail;

#[test]
fn failure_detail_keeps_the_cause_and_drops_the_help_hint() {
    assert_eq!(failure_detail("error: enroll: offline"), "enroll: offline");
    let stderr = "error: unexpected argument '--core_url' found\n\n  tip: a similar argument exists: '--core'\n\nUsage: ae account --core <CORE> <COMMAND>\n\nFor more information, try '--help'.\n";

    assert_eq!(
        failure_detail(stderr),
        "unexpected argument '--core_url' found"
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
