use super::{Intake, MAX_FILE_BYTES};

const LIMIT: u64 = MAX_FILE_BYTES as u64;

#[test]
fn every_file_type_is_taken_and_only_pictures_may_exceed_the_limit() {
    for (mime, bytes, intake) in [
        ("image/png", 1, Intake::Picture),
        ("image/heic", LIMIT + 1, Intake::OversizedPicture),
        ("application/pdf", LIMIT, Intake::File),
        ("", 12, Intake::File),
        ("text/plain", LIMIT + 1, Intake::TooLarge),
        ("video/mp4", LIMIT + 1, Intake::TooLarge),
    ] {
        assert_eq!(Intake::of(mime, bytes), intake, "{mime} of {bytes} bytes");
    }
}

#[test]
fn a_picture_that_cannot_be_shown_is_attached_as_a_file_within_the_limit() {
    assert_eq!(Intake::Picture.undecoded(), Intake::File);
    assert_eq!(Intake::OversizedPicture.undecoded(), Intake::TooLarge);
}
