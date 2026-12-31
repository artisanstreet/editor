use diagnostics::RecurringError;
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
#[error("copy a frame")]
struct CopyError(#[source] std::io::Error);

#[test]
fn a_persistent_failure_is_counted_between_reminders_and_a_new_cause_stands_out() {
    let mut reports = RecurringError::new();
    let start = Instant::now();
    let busy = CopyError(std::io::Error::other("busy"));
    let closed = CopyError(std::io::Error::other("closed"));
    let mut printed = Vec::new();
    for second in 0..3600 {
        if let Some((text, skipped)) = reports.report(start + Duration::from_secs(second), &busy) {
            assert_eq!(text, "copy a frame: busy");
            printed.push((second, skipped));
        }
    }
    assert_eq!(printed.len(), 12);
    assert_eq!(printed[0], (0, 0));
    assert_eq!(printed[11], (3300, 299));

    let now = start + Duration::from_secs(3600);
    assert_eq!(
        reports.report(now, &closed),
        Some(("copy a frame: closed", 0))
    );
    assert_eq!(reports.report(now, &busy), Some(("copy a frame: busy", 0)));
    assert_eq!(reports.report(now, &busy), None);
    reports.clear();
    assert_eq!(reports.report(now, &busy), Some(("copy a frame: busy", 0)));
}
