use artisan_markdown_index::Spine;

#[test]
fn truncation_matches_vec_across_chunks_and_preserves_the_shared_original() {
    for size in [0, 2, 63, 64, 65, 129] {
        let original: Spine<_> = (0..size).collect();
        for len in [0, 1, 63, 64, 65, 128, 129, usize::MAX] {
            let mut expected: Vec<_> = (0..size).collect();
            expected.truncate(len);
            let mut actual = original.clone();
            actual.truncate(len);
            assert!(actual.iter().eq(&expected));
        }
        assert!(original.iter().copied().eq(0..size));
    }
}
