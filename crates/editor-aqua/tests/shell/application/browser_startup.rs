use super::browser_startup::{Event, Presentation, Startup};
use crate::core::ConnectionStatus;

#[test]
fn connection_after_the_first_frame_releases_the_browser_without_another_repaint() {
    let mut startup = Startup::FirstFrame("Workspace");
    let mut visible = Vec::new();
    startup.update(Event::Presented, |_| false);
    startup.update(Event::Drained, |workspace| {
        visible.push(*workspace);
        true
    });
    assert_eq!(visible, ["Workspace"]);
    startup.update(Event::Drained, |_| panic!("repeated reveal after wake"));
    startup.update(Event::Presented, |_| panic!("repeated reveal after draw"));
}

#[test]
fn a_fast_connection_does_not_reveal_an_empty_canvas() {
    let mut startup = Startup::FirstFrame("Workspace");
    startup.update(Event::Drained, |_| panic!("the canvas has no frame yet"));
    let mut visible = None;
    startup.update(Event::Presented, |workspace| {
        visible = Some(*workspace);
        true
    });
    assert_eq!(visible, Some("Workspace"));
}

#[test]
fn a_restored_browser_waits_for_a_painted_workspace_and_reveals_it_before_live_data() {
    let mut startup = Startup::FirstFrame(());
    let mut seen = Vec::new();
    for (event, restored, painted) in [
        (Event::Drained, true, true),
        (Event::Presented, false, true),
        (Event::Drained, true, false),
        (Event::Presented, true, true),
    ] {
        startup.update(event, |()| {
            let view = Presentation::for_computer(&ConnectionStatus::Connecting, restored, painted);
            let done = view != Presentation::Wait;
            seen.push(view);
            done
        });
    }
    assert_eq!(
        seen,
        [
            Presentation::Wait,
            Presentation::Wait,
            Presentation::Workspace
        ]
    );
    startup.update(Event::Drained, |()| {
        panic!("the first live result must not reopen the loading screen")
    });
    assert_eq!(
        Presentation::for_computer(&ConnectionStatus::Reconnecting { attempt: 1 }, true, true),
        Presentation::Wait,
        "a previous failure still needs the lost-computer screen"
    );
}
