use super::DraftPictures;
use crate::composer::draft_body::DraftBody;
use crate::composer::draft_session::{DraftHome, DraftSession};
use crate::composer::persistence::DraftSessions;
use crate::composer::shelf::DraftKeeper;
use aqua::images::ImageAssets;
use artisan_api::ThreadId;
use test_support::editor::core::{connect_client, local_client, test_core};
use test_support::wait::{LIVENESS, wait_until};

#[test]
fn an_unfinished_draft_shows_the_images_kept_on_this_device() {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(&directory.path().join("editor"));
    let forge = test_support::net::SilentListener::bind();
    let (config, client) = local_client("wsl", "wsl", "WSL", &forge.address().to_string());
    connect_client(&mut core, &config, client);

    let mut sessions = DraftSessions::open(directory.path(), DraftKeeper::ThisComputer);
    let mut picture = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 20, 20, 255]))
        .write_to(&mut picture, image::ImageFormat::WebP)
        .unwrap();
    let kept = sessions.shelf().keep_image(picture.get_ref()).unwrap();
    let home = DraftHome::Thread {
        host: config.id.clone(),
        thread: ThreadId("thread".into()),
    };
    let draft = sessions.lease(home, core.host(&config.id).unwrap());
    let waiting = DraftBody {
        text: "[Image 1] Fix these icons".into(),
        images: vec![kept],
        ..DraftBody::default()
    };
    draft.queue(
        DraftBody {
            follow_ups: vec![waiting],
            ..DraftBody::default()
        },
        draft.read(DraftSession::epoch),
    );
    let drafts = sessions.unfinished(None);
    assert_eq!(drafts[0].summary, "[Image 1] Fix these icons");

    let assets = ImageAssets::default();
    let mut pictures = DraftPictures::new(&sessions);
    pictures.follow(&core, &sessions, &drafts);
    assert_eq!(pictures.of(&drafts[0]), [None]);
    wait_until("the image of the draft to be drawn", LIVENESS, || {
        pictures.drain(&assets)
    });
    assert!(matches!(pictures.of(&drafts[0])[..], [Some(_)]));

    pictures.follow(&core, &sessions, &[]);
    assert_eq!(pictures.of(&drafts[0]), [None]);
}
