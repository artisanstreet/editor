use super::*;

#[test]
fn requested_edges_round_up_to_a_bucket_and_cap_at_the_largest() {
    let cases = [
        (0, 128),
        (1, 128),
        (128, 128),
        (129, 256),
        (480, 512),
        (720, 768),
        (769, 1024),
        (1440, 1536),
        (2048, 2048),
        (2049, 2048),
        (u32::MAX, 2048),
    ];
    for (requested, bucket) in cases {
        assert_eq!(
            ImageSize::requested(Some(requested)),
            ImageSize::Fit(Edge::fit(bucket)),
            "edge={requested}"
        );
        assert_eq!(Edge::fit(requested).pixels(), bucket, "edge={requested}");
    }
    assert_eq!(ImageSize::requested(None), ImageSize::Original);
}

#[test]
fn display_edges_cover_the_physical_pixels_of_the_frame() {
    assert_eq!(Edge::covering(480.0, 1.0).pixels(), 512);
    assert_eq!(Edge::covering(480.0, 1.5).pixels(), 768);
    assert_eq!(Edge::covering(576.0, 2.0).pixels(), 1536);
    assert_eq!(Edge::covering(96.0, 1.25).pixels(), 128);
    assert_eq!(Edge::covering(1200.0, 3.0).pixels(), 2048);
    assert_eq!(Edge::covering(f32::NAN, 1.0), Edge::SMALLEST);
    assert_eq!(Edge::covering(f32::INFINITY, 1.0), Edge::LARGEST);
}

#[test]
fn a_larger_copy_covers_a_smaller_request_but_never_the_original() {
    let small = ImageSize::Fit(Edge::fit(512));
    let large = ImageSize::Fit(Edge::fit(1024));
    assert!(large.covers(small));
    assert!(!small.covers(large));
    assert!(ImageSize::Original.covers(large));
    assert!(!large.covers(ImageSize::Original));
}
