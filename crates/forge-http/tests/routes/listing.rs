use super::{LISTING_BYTES, LISTING_ENTRIES, listing_size};
use artisan_api::{Failure, Limited, ResourceFailure};
use std::path::Path;

#[test]
fn folder_listing_replies_distinguish_utf8_bytes_from_entry_count() {
    let root = Path::new("p");
    let size = |entries, bytes| listing_size(root, entries, bytes, "é", "p/é");
    assert_eq!(
        size(LISTING_ENTRIES - 1, LISTING_BYTES - 6).expect("both bounds are inclusive"),
        LISTING_BYTES
    );
    for (error, subject, limit) in [
        (
            size(11000, LISTING_BYTES - 5).expect_err("one byte too many"),
            Limited::ListingBytes,
            4_194_304,
        ),
        (
            size(LISTING_ENTRIES, 0).expect_err("one entry too many"),
            Limited::Listing,
            32_768,
        ),
    ] {
        let encoded = serde_json::to_vec(&error.wire()).expect("encode the refusal");
        let refusal: Failure = serde_json::from_slice(&encoded).expect("decode the refusal");
        assert_eq!(
            refusal,
            Failure::Resource(ResourceFailure::TooLarge {
                subject,
                actual: None,
                limit
            })
        );
    }
}
