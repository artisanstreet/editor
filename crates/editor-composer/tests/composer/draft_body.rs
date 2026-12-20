use super::DraftBody;
use artisan_api::BlobHash;

fn draft(text: &str, images: &[&str]) -> DraftBody {
    DraftBody {
        text: text.to_owned(),
        images: images.iter().map(|name| BlobHash((*name).into())).collect(),
        ..DraftBody::default()
    }
}

#[test]
fn images_pasted_on_two_computers_keep_their_place_in_the_merged_text() {
    let base = draft("Fix this now", &[]);
    let here = draft("Fix [Image 1] this now", &["here"]);
    let there = draft("Fix this now [Image 1]", &["there"]);
    assert_eq!(
        base.merge(&here, &there),
        Some(draft(
            "Fix [Image 2] this now [Image 1]",
            &["there", "here"]
        ))
    );
}

#[test]
fn removing_an_image_elsewhere_keeps_text_typed_here_on_the_right_image() {
    let base = draft("[Image 1] and [Image 2] end", &["first", "second"]);
    let here = draft("[Image 1] and [Image 2] end here", &["first", "second"]);
    let there = draft("and [Image 1] end", &["second"]);
    assert_eq!(
        base.merge(&here, &there),
        Some(draft("and [Image 1] end here", &["second"]))
    );
}
