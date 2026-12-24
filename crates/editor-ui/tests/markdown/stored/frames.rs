use super::*;

fn leaves(source: &[u64], metadata: u64) -> Vec<SourceLeafDescriptor> {
    let mut start = 0;
    source
        .iter()
        .zip(0..)
        .map(|(bytes, ordinal)| {
            let leaf = SourceLeafDescriptor {
                ordinal,
                source_start: start,
                source_end: start + bytes,
                metadata_start: ordinal * metadata,
                metadata_end: (ordinal + 1) * metadata,
            };
            start += bytes;
            leaf
        })
        .collect()
}

fn framed(leaves: &[SourceLeafDescriptor], wanted: usize, with_metadata: bool) -> Range<u64> {
    let frame = frame_around(&leaves[wanted], 100, with_metadata, |ordinal| {
        leaves.get(usize::try_from(ordinal).unwrap()).cloned()
    });
    for pair in frame.windows(2) {
        assert_eq!(pair[0].ordinal + 1, pair[1].ordinal);
    }
    frame[0].ordinal..frame.last().unwrap().ordinal + 1
}

#[test]
fn a_frame_grows_around_the_wanted_leaf_until_one_response_is_full() {
    let leaves = leaves(&[40, 40, 10, 10, 10, 60, 10], 1);
    assert_eq!(framed(&leaves, 3, true), 2..7);
    assert_eq!(framed(&leaves, 0, true), 0..4);
    assert_eq!(framed(&leaves, 6, true), 2..7);
}

#[test]
fn a_leaf_larger_than_one_response_is_still_framed_whole_and_alone() {
    let leaves = leaves(&[10, 500, 10], 1);
    assert_eq!(framed(&leaves, 1, true), 1..2);
}

#[test]
fn metadata_counts_toward_a_full_response_only_when_it_is_fetched() {
    let leaves = leaves(&[1; 10], 30);
    assert_eq!(framed(&leaves, 0, true), 0..3);
    assert_eq!(framed(&leaves, 0, false), 0..10);
}

#[test]
fn a_frame_never_reaches_across_a_leaf_that_is_already_loading() {
    let leaves = leaves(&[10; 6], 1);
    let frame = frame_around(&leaves[3], 100, true, |ordinal| {
        (ordinal != 1)
            .then(|| leaves.get(usize::try_from(ordinal).unwrap()).cloned())
            .flatten()
    });
    assert_eq!(
        frame.iter().map(|leaf| leaf.ordinal).collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );
}
