use super::browser_startup::{Event, Startup};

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
