use artisan_api::desktop::shared::{
    Codecs, DecodeError, Display, DisplayId, Displays, Envelope, Event, Extent, InvalidDisplays,
    Modifiers, PROTOCOL, PhysicalKey, Position, Request, Rotation, Scale, TypedText, Versions,
    VideoCodec,
};

fn display(name: &str, width: u32) -> Display {
    Display {
        id: DisplayId::stable(name),
        name: name.to_owned(),
        position: Position { x: 0, y: 0 },
        pixels: Extent {
            width,
            height: 1080,
        },
        scale: Scale::try_from(150).expect("a valid scale"),
        rotation: Rotation::Upright,
    }
}

#[test]
fn attachments_arrive_with_the_message_that_refers_to_them() {
    let sent = Envelope::build(|attach| vec![attach(vec![1, 2, 3]), attach(Vec::new())]);
    let wire = sent.encode().expect("encodes");
    let received =
        Envelope::<Vec<artisan_api::desktop::shared::Blob>>::decode(&wire).expect("decodes");
    let [first, second] = received.message.as_slice() else {
        panic!("two attachments");
    };
    assert_eq!(received.bytes(*first).expect("attached"), [1, 2, 3]);
    assert!(received.bytes(*second).expect("attached").is_empty());
}

#[test]
fn damaged_and_oversized_messages_are_refused_without_reading_past_the_end() {
    let wire = Envelope::build(|attach| attach(vec![7; 40]))
        .encode()
        .expect("encodes");
    for length in 0..wire.len() {
        Envelope::<artisan_api::desktop::shared::Blob>::decode(&wire[..length])
            .expect_err("a cut message is refused");
    }
    let mut longer = wire.clone();
    longer.push(0);
    assert!(matches!(
        Envelope::<artisan_api::desktop::shared::Blob>::decode(&longer),
        Err(DecodeError::Trailing { bytes: 1 })
    ));
    let mut claimed = wire;
    claimed[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        Envelope::<artisan_api::desktop::shared::Blob>::decode(&claimed),
        Err(DecodeError::BlobCount { .. })
    ));
    let older = br#"{"Open":null}"#;
    assert!(matches!(
        Envelope::<Request>::decode(older),
        Err(DecodeError::Magic)
    ));
}

#[test]
fn versions_agree_on_the_newest_both_ends_know() {
    let versions = |oldest, newest| Versions::try_from((oldest, newest)).expect("a valid range");
    let agreed = versions(1, 4).agree(versions(2, 3)).expect("they overlap");
    assert_eq!(agreed.to_string(), "3");
    assert!(versions(1, 1).agree(PROTOCOL).is_none());
    serde_json::from_str::<Versions>("[3,2]").expect_err("a backwards range is refused");
}

#[test]
fn display_lists_always_have_their_primary_and_no_duplicates() {
    let one = display("one", 1920);
    let two = display("two", 2560);
    let displays = Displays::new(two.id, vec![one.clone(), two.clone()]).expect("valid");
    let json = serde_json::to_string(&displays).expect("serializes");
    assert_eq!(
        serde_json::from_str::<Displays>(&json).expect("round trips"),
        displays
    );
    assert_eq!(
        Displays::new(two.id, vec![one.clone()]),
        Err(InvalidDisplays::Primary { primary: two.id })
    );
    assert_eq!(
        Displays::new(one.id, vec![one.clone(), one.clone()]),
        Err(InvalidDisplays::Duplicate { display: one.id })
    );
    assert_eq!(
        Displays::new(one.id, vec![display("one", 0)]),
        Err(InvalidDisplays::Empty { display: one.id })
    );
}

#[test]
fn input_from_the_network_is_checked_while_it_is_read() {
    PhysicalKey::try_from(0x03).expect_err("not a key");
    PhysicalKey::try_from(0xe8).expect_err("past the last modifier");
    Modifiers::try_from(16).expect_err("an unknown modifier");
    TypedText::try_from("line\nbreak".to_owned()).expect_err("a control character");
    serde_json::from_str::<Event>(r#"{"Text":"\u0003"}"#).expect_err("a control character");
    let typed: Event = serde_json::from_str(r#"{"Text":"blåbær"}"#).expect("printable text");
    assert_eq!(
        typed,
        Event::Text(TypedText::try_from("blåbær".to_owned()).expect("printable text"))
    );
}

#[test]
fn video_uses_the_viewers_first_choice_the_computer_can_encode() {
    let codecs = Codecs::video(vec![VideoCodec::Av1, VideoCodec::Hevc, VideoCodec::H264]);
    assert_eq!(
        codecs.first_of(&[VideoCodec::H264, VideoCodec::Hevc]),
        Some(VideoCodec::Hevc)
    );
    assert_eq!(codecs.first_of(&[]), None);
}
