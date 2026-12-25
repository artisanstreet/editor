use super::{Painter, start};
use crate::core::{
    desktop::feed::{self, Feed, News},
    runtime::runtime,
};
use artisan_api::desktop::shared::{
    Content, DisplayId, Envelope, Extent, Picture, PictureId, VideoCodec,
};
use test_support::wait::{LIVENESS, wait_until};

const KEY: &[u8] = include_bytes!("decoder/key.h264");
const DELTA: &[u8] = include_bytes!("decoder/delta.h264");
const DAMAGED: &[u8] = &[0, 0, 0, 1, 0x65, 1, 2, 3];

#[derive(Clone, Copy)]
enum Kind {
    Key,
    Delta,
}

fn picture(number: u64, kind: Kind, video: &[u8]) -> Envelope<Picture> {
    let mut envelope = Envelope::new(());
    let bytes = envelope.attach(video.to_vec());
    let codec = VideoCodec::H264;
    envelope.map(|()| Picture {
        id: PictureId::new(number),
        display: DisplayId::stable("one"),
        extent: Extent {
            width: 65,
            height: 33,
        },
        content: match kind {
            Kind::Key => Content::KeyFrame { codec, bytes },
            Kind::Delta => Content::DeltaFrame {
                codec,
                after: PictureId::new(number - 1),
                bytes,
            },
        },
    })
}

fn show(painter: &Painter, pictures: &[(Kind, &[u8])]) {
    for (number, (kind, video)) in (1..).zip(pictures) {
        runtime().block_on(painter.show(picture(number, *kind, video)));
    }
}

fn filmed(feed: &mut Feed) {
    wait_until("the picture", LIVENESS, || {
        feed.take()
            .iter()
            .any(|news| matches!(news, News::Filmed(_)))
    });
}

#[test]
fn pictures_already_on_the_way_after_a_damaged_one_do_not_end_video() {
    let (mut feed, publisher) = feed::open();
    let painter = runtime().block_on(start(publisher));
    if painter.codecs().first_of(&[VideoCodec::H264]).is_none() {
        return;
    }
    show(&painter, &[(Kind::Key, KEY)]);
    filmed(&mut feed);
    let late = [(Kind::Delta, DELTA); 4];
    show(&painter, &[(Kind::Delta, DAMAGED)]);
    show(&painter, &late);
    show(&painter, &[(Kind::Key, KEY)]);
    filmed(&mut feed);
    assert!(painter.repaint_needed());
    assert_eq!(
        painter.codecs().first_of(&[VideoCodec::H264]),
        Some(VideoCodec::H264)
    );
}

#[test]
fn video_joined_without_its_key_frame_asks_for_one_and_then_plays() {
    let (mut feed, publisher) = feed::open();
    let painter = runtime().block_on(start(publisher));
    if painter.codecs().first_of(&[VideoCodec::H264]).is_none() {
        return;
    }
    show(&painter, &[(Kind::Delta, DELTA)]);
    wait_until("the request for a key frame", LIVENESS, || {
        painter.repaint_needed()
    });
    show(&painter, &[(Kind::Delta, DELTA), (Kind::Key, KEY)]);
    filmed(&mut feed);
    assert!(!painter.repaint_needed());
}
