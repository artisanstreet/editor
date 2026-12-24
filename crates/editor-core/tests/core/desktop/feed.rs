use super::{Film, News, Status, merge};
use crate::core::desktop::Patch;
use artisan_api::desktop::shared::{
    Cursor, Display, DisplayId, Displays, Extent, Holder, ParticipantId, Position, Roster,
    Rotation, Scale, Stage,
};
use std::collections::BTreeMap;

const SIZE: Extent = Extent {
    width: 1,
    height: 1,
};

fn display() -> DisplayId {
    DisplayId::stable("one")
}

fn painted(at: (u32, u32), shade: u8) -> News {
    News::Painted {
        display: display(),
        extent: SIZE,
        patches: BTreeMap::from([(
            at,
            Patch {
                extent: SIZE,
                rgba: vec![shade; 4],
            },
        )]),
    }
}

fn status(stage: Stage, displays: Option<Displays>) -> News {
    News::Status(Box::new(Status {
        stage,
        roster: Roster {
            you: ParticipantId::new(1),
            participants: vec![],
            holder: Holder::Nobody,
            asking: vec![],
        },
        cursor: Cursor::Hidden,
        displays,
    }))
}

#[test]
fn pictures_the_screen_never_drew_collapse_into_the_latest() {
    let mut waiting = Vec::new();
    merge(&mut waiting, painted((0, 0), 1));
    merge(&mut waiting, painted((512, 0), 2));
    merge(&mut waiting, painted((0, 0), 3));
    let [News::Painted { patches, .. }] = waiting.as_slice() else {
        panic!("expected one merged picture, got {waiting:?}")
    };
    assert_eq!(patches[&(0, 0)].rgba, [3; 4]);
    assert_eq!(patches[&(512, 0)].rgba, [2; 4]);
    merge(
        &mut waiting,
        News::Filmed(Film {
            display: display(),
            extent: SIZE,
            rgba: vec![4; 4],
        }),
    );
    merge(&mut waiting, painted((0, 0), 5));
    assert!(matches!(
        waiting.as_slice(),
        [News::Filmed(_), News::Painted { .. }]
    ));
}

#[test]
fn a_newer_status_keeps_a_display_list_that_was_not_seen_yet() {
    let displays = Displays::new(
        display(),
        vec![Display {
            id: display(),
            name: "One".to_owned(),
            position: Position { x: 0, y: 0 },
            pixels: SIZE,
            scale: Scale::try_from(100).expect("a valid scale"),
            rotation: Rotation::Upright,
        }],
    )
    .expect("a valid list");
    let mut waiting = Vec::new();
    merge(
        &mut waiting,
        status(Stage::Starting, Some(displays.clone())),
    );
    merge(&mut waiting, status(Stage::NoDisplay, None));
    let [News::Status(status)] = waiting.as_slice() else {
        panic!("expected one status, got {waiting:?}")
    };
    assert_eq!(status.stage, Stage::NoDisplay);
    assert_eq!(status.displays.as_ref(), Some(&displays));
}

#[test]
fn a_newer_status_stays_ahead_of_the_picture_it_introduced() {
    let mut waiting = Vec::new();
    merge(&mut waiting, status(Stage::Starting, None));
    merge(&mut waiting, painted((0, 0), 1));
    merge(&mut waiting, status(Stage::NoDisplay, None));
    let [News::Status(status), News::Painted { .. }] = waiting.as_slice() else {
        panic!("expected the status first, got {waiting:?}")
    };
    assert_eq!(status.stage, Stage::NoDisplay);
}

#[test]
fn the_status_that_ends_an_interruption_stays_after_it() {
    let mut waiting = Vec::new();
    merge(&mut waiting, status(Stage::Starting, None));
    merge(&mut waiting, News::Interrupted);
    merge(&mut waiting, status(Stage::NoDisplay, None));
    assert!(
        matches!(
            waiting.as_slice(),
            [News::Status(_), News::Interrupted, News::Status(_)]
        ),
        "got {waiting:?}"
    );
}
