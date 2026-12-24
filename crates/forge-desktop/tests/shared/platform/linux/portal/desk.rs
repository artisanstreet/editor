use super::*;
use crate::shared::platform::linux::compositor::layout::{Logical, Turn};
use artisan_api::desktop::shared::Extent;

fn output(connector: &str, x: i32, width: u32) -> Output {
    Output {
        connector: connector.to_owned(),
        label: connector.to_owned(),
        hardware: String::new(),
        mode: Extent {
            width,
            height: 1080,
        },
        turn: Turn::default(),
        logical: Logical {
            x,
            y: 0,
            width,
            height: 1080,
        },
    }
}

fn paired(
    position: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
    taken: &[&str],
) -> Result<String, &'static str> {
    let layout = Layout::new(vec![
        output("left", 0, 1920),
        output("right", 1920, 2560),
        output("far", 4480, 2560),
    ]);
    let taken = layout
        .outputs()
        .iter()
        .filter(|output| taken.contains(&output.connector.as_str()))
        .map(Output::id)
        .collect();
    match pair(&layout, position, size, &taken) {
        Pairing::Shown(output) => Ok(output.connector.clone()),
        Pairing::Repeated => Err("repeated"),
        Pairing::Unknown => Err("unknown"),
    }
}

#[test]
fn a_shared_screen_finds_its_display() {
    let right = Ok("right".to_owned());
    assert_eq!(paired(Some((1920, 0)), Some((2560, 1080)), &[]), right);
    assert_eq!(paired(None, Some((1920, 1080)), &[]), Ok("left".to_owned()));
    assert_eq!(paired(None, Some((2560, 1080)), &[]), Err("unknown"));
    assert_eq!(paired(None, Some((2560, 1080)), &["far"]), right);
    assert_eq!(paired(None, None, &["left", "far"]), right);
}

#[test]
fn identical_displays_shared_as_one_are_never_shown_as_the_other() {
    assert_eq!(
        paired(Some((0, 0)), Some((1920, 1080)), &["left", "far"]),
        Err("repeated")
    );
}
