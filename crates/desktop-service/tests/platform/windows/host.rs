use super::{SERVICE_CONTROL_SESSIONCHANGE, SERVICE_CONTROL_STOP, control, signals};

#[test]
fn each_session_change_wakes_the_watcher_without_clearing_a_pending_stop() {
    let mut watcher = signals();
    for (event, stopping) in [
        (SERVICE_CONTROL_SESSIONCHANGE, false),
        (SERVICE_CONTROL_SESSIONCHANGE, false),
        (SERVICE_CONTROL_STOP, true),
        (SERVICE_CONTROL_SESSIONCHANGE, true),
    ] {
        assert_eq!(
            unsafe { control(event, 0, std::ptr::null_mut(), std::ptr::null_mut()) },
            0
        );
        assert!(
            watcher
                .has_changed()
                .expect("the service signal sender is live")
        );
        assert_eq!(watcher.borrow_and_update().stopping, stopping);
    }
}
