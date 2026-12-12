use super::*;

#[test]
fn phone_recordings_fit_the_player_in_display_orientation() {
    let data = br#"{"streams":[{"width":1920,"height":1080,"side_data_list":[{"rotation":-90}]}],"format":{"duration":"2.875"}}"#;
    let clip = metadata(data, NamedTempFile::new().unwrap()).unwrap();
    assert_eq!((clip.width, clip.height), (720, 1280));
    assert_eq!(clip.duration, Some(Duration::from_millis(2875)));
}

#[test]
fn invalid_streams_never_reach_frame_allocation_or_seeking() {
    for data in [
        r#"{"streams":[],"format":{}}"#,
        r#"{"streams":[{"width":0,"height":600}],"format":{}}"#,
        r#"{"streams":[{"width":800,"height":600}],"format":{"duration":"NaN"}}"#,
    ] {
        assert!(
            matches!(
                metadata(data.as_bytes(), NamedTempFile::new().unwrap()),
                Err(Error::Invalid | Error::Duration(_))
            ),
            "invalid video metadata was accepted"
        );
    }
}
