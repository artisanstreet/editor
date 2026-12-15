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

fn pixel_clip() -> Arc<Clip> {
    Arc::new(Clip {
        file: NamedTempFile::new().unwrap(),
        width: 1,
        height: 1,
        duration: Some(Duration::from_secs(8)),
    })
}

#[tokio::test(start_paused = true)]
async fn a_seek_preserves_fast_frames_and_variable_gaps_on_the_source_clock() {
    let clip = pixel_clip();
    let start = Duration::from_secs(3);
    let pixels = [1, 2, 3, 4, 5].map(|n| [n; 4]).concat();
    let times = b"1000\n9333\n17667\n67667\n84333\n";
    let mut seen = Vec::new();
    let clock = Instant::now();
    present(&clip, start, Mode::Play, &pixels[..], &times[..], |frame| {
        seen.push((frame.data, frame.position, clock.elapsed()));
    })
    .await
    .unwrap();
    let offsets = [1000, 9333, 17667, 67667, 84333];
    assert_eq!(seen.len(), offsets.len());
    for ((index, (data, position, elapsed)), micros) in seen.iter().enumerate().zip(offsets) {
        let offset = Duration::from_micros(micros);
        assert_eq!(data.as_ref(), &[u8::try_from(index + 1).unwrap(); 4]);
        assert_eq!(*position, start + offset);
        assert!(
            *elapsed >= offset && *elapsed <= offset + Duration::from_millis(1),
            "frame {index} was due at {offset:?} and arrived at {elapsed:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn seeking_a_paused_video_shows_the_preview_immediately_without_moving_the_playhead() {
    let clip = pixel_clip();
    let start = Duration::from_millis(1250);
    let clock = Instant::now();
    let mut preview = None;
    present(
        &clip,
        start,
        Mode::Seek,
        &[42; 4][..],
        &b"250000\n"[..],
        |frame| {
            preview = Some((frame.data, frame.position, clock.elapsed()));
        },
    )
    .await
    .unwrap();
    assert_eq!(preview, Some((Arc::from([42; 4]), start, Duration::ZERO)));
}

#[tokio::test(start_paused = true)]
async fn a_full_pixel_pipe_can_drain_before_the_timestamp_arrives() {
    use tokio::io::AsyncWriteExt;
    let clip = pixel_clip();
    let (pixels, mut image) = tokio::io::duplex(1);
    let (times, mut pts) = tokio::io::duplex(1);
    let write = async move {
        image.write_all(&[1, 2, 3, 4]).await.unwrap();
        pts.write_all(b"12345\n").await.unwrap();
    };
    let mut picture = None;
    let read = present(
        &clip,
        Duration::ZERO,
        Mode::Play,
        pixels,
        BufReader::new(times),
        |frame| picture = Some((frame.data, frame.position)),
    );
    let ((), result) =
        tokio::time::timeout(Duration::from_secs(1), async { tokio::join!(write, read) })
            .await
            .expect("the decoder stalled while the frame pipe was full");
    result.unwrap();
    assert_eq!(
        picture,
        Some((Arc::from([1, 2, 3, 4]), Duration::from_micros(12345)))
    );
}

#[tokio::test(start_paused = true)]
async fn a_video_cannot_display_pixels_without_their_timestamp() {
    let clip = pixel_clip();
    for (data, times) in [
        (&[1u8; 4][..], &b""[..]),
        (&[][..], &b"0\n"[..]),
        (&[1; 4][..], &b"N/A\n"[..]),
        (&[1; 3][..], &b"0\n"[..]),
    ] {
        let result = present(&clip, Duration::ZERO, Mode::Play, data, times, |_| {
            panic!("invalid frame was displayed");
        })
        .await;
        assert!(
            matches!(
                result,
                Err(Error::Unpaired | Error::Timestamp(_) | Error::Read(_))
            ),
            "expected a decoding failure, received {result:?}"
        );
    }
}
