use super::{Host, Platform};
use crate::serve;
use artisan_api::{
    DeviceId,
    desktop::{Failure, Frame, Input, Keyboard, Poll, Quality, Reply, Request},
};
use std::time::Duration;
use tokio::time::timeout;

#[tokio::test]
#[ignore = "use a disposable Windows desktop with an empty text editor focused, approve once, then click Stop sharing after typing finishes"]
async fn approval_permits_capture_text_and_clipboard_until_local_revocation() {
    let owner = DeviceId::from("00000000-0000-7000-8000-000000000001");
    let Reply::Opened(session) = serve(&owner, Request::Open).await else {
        panic!("the viewer could not start a session")
    };
    let mut sequence = 0;
    let mut update = |capture, events| {
        let request = Request::Update {
            session: session.clone(),
            sequence,
            poll: Poll {
                capture,
                events,
                keyboard: Keyboard::Native,
                quality: Quality::Clarity,
                mbps: None,
            },
        };
        sequence += 1;
        serve(&owner, request)
    };
    let first = timeout(Duration::from_secs(60), async {
        loop {
            match update(true, vec![]).await {
                Reply::AwaitingApproval => {}
                Reply::Frame(frame) => break frame,
                reply @ (Reply::ClipboardFailed(_)
                | Reply::Opened(_)
                | Reply::Closed
                | Reply::Failed(_)) => {
                    panic!("expected a first frame after local approval, got {reply:?}")
                }
            }
        }
    })
    .await
    .expect("approval before timeout");
    let (width, height) = (first.width, first.height);
    assert!(
        first.tiles.iter().any(|tile| {
            let image = image::load_from_memory(&tile.decode().expect("base64"))
                .expect("a readable frame tile")
                .into_rgb8();
            image.pixels().any(|pixel| pixel != image.get_pixel(0, 0))
        }),
        "expected visible controls on the shared display"
    );
    let x = width / 3;
    let y = height / 2;
    let Reply::Frame(moved) = update(true, vec![Input::Move { x, y }]).await else {
        panic!("expected a frame with the pointer at its new position");
    };
    assert_pointer_moved(&first, &moved, x, y);
    let text = "Text shared from Artisan";
    let clipboard = "A shared clipboard 🌍\r\nこんにちは";
    let input = vec![
        Input::Text {
            text: text.to_owned(),
        },
        Input::WriteClipboard {
            text: clipboard.to_owned(),
        },
        Input::ReadClipboard,
    ];
    let Reply::Frame(frame) = update(false, input).await else {
        panic!("expected the clipboard in a frame without image data");
    };
    assert_eq!(frame.clipboard.as_deref(), Some(clipboard));
    assert!(frame.tiles.is_empty());
    timeout(Duration::from_secs(30), async {
        loop {
            match update(true, vec![]).await {
                Reply::Frame(_) => {}
                Reply::Failed(Failure::Declined) => break,
                reply @ (Reply::ClipboardFailed(_)
                | Reply::Opened(_)
                | Reply::AwaitingApproval
                | Reply::Closed
                | Reply::Failed(_)) => {
                    panic!("expected the local Stop sharing action to revoke access, got {reply:?}")
                }
            }
        }
    })
    .await
    .expect("stop sharing at the host");
    assert!(matches!(
        update(true, vec![]).await,
        Reply::Failed(Failure::Expired)
    ));
}

#[tokio::test]
#[ignore = "decline the Windows sharing request at the host"]
async fn local_refusal_never_grants_the_viewer_access() {
    let owner = DeviceId::from("00000000-0000-7000-8000-000000000001");
    let result = timeout(Duration::from_secs(60), Host::approve(owner))
        .await
        .expect("decline before timeout");
    assert!(matches!(result, Err(Failure::Declined)));
}

fn assert_pointer_moved(first: &Frame, moved: &Frame, x: u32, y: u32) {
    let changed = moved.tiles.iter().any(|tile| {
        let Some(old) = first
            .tiles
            .iter()
            .find(|prior| (prior.x, prior.y) == (tile.x, tile.y))
        else {
            return false;
        };
        let read = |part: &artisan_api::desktop::Tile| {
            image::load_from_memory(&part.decode().expect("base64"))
                .expect("a readable pointer tile")
                .into_rgb8()
        };
        let before = read(old);
        read(tile).enumerate_pixels().any(|(dx, dy, now)| {
            (tile.x + dx).abs_diff(x) < 32
                && (tile.y + dy).abs_diff(y) < 32
                && now != before.get_pixel(dx, dy)
        })
    });
    assert!(
        changed,
        "the pointer should appear at the new position on a blank editor"
    );
}
