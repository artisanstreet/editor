use super::slotted;

fn shown(label: &str, images: usize) -> String {
    let (mut text, slots) = slotted(label, images);
    for slot in slots.iter().rev() {
        text.replace_range(slot.at..=slot.at, &format!("<{}>", slot.image));
    }
    text
}

#[test]
fn a_prompt_shows_its_images_where_they_were_written() {
    for (label, images, expected) in [
        ("[Image 1] The paw icon", 1, "<0> The paw icon"),
        ("[Image 1] [Image 2] Im gonna", 2, "<0> <1> Im gonna"),
        ("Compare [Image 2] é [Image 1]", 2, "Compare <1> é <0>"),
        ("Image", 1, "<0> Image"),
        ("Written before marks", 2, "<0> <1> Written before marks"),
        ("[Image 1] typed by hand", 0, "[Image 1] typed by hand"),
        ("[Image 1] and [Image 9]", 1, "<0> and [Image 9]"),
    ] {
        assert_eq!(shown(label, images), expected);
    }
}
