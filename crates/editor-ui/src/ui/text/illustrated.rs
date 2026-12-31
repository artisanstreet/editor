use super::slice::slice;
use super::tokens::{PictureSlot, pictured};
use crate::ui::kit::TextRole;
use crate::ui::theme::ArtisanTheme;
use aqua_core::ImageRef;
use aqua_ui::element::Text;
use artisan_mentions::MentionKind;

const GLYPH_IN_EVERY_FONT: char = 'M';

#[must_use]
pub fn illustrated(
    role: TextRole,
    theme: &ArtisanTheme,
    label: &str,
    images: &[Option<ImageRef>],
) -> Text {
    let (text, slots) = slotted(label, images.len());
    let slots = slots
        .into_iter()
        .map(|slot| PictureSlot {
            range: slot.at..slot.at + GLYPH_IN_EVERY_FONT.len_utf8(),
            image: images[slot.image].clone(),
        })
        .collect();
    pictured(role, theme, &text, slots)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    at: usize,
    image: usize,
}

fn slotted(label: &str, images: usize) -> (String, Vec<Slot>) {
    let marks = artisan_mentions::image_marks(label, images);
    let mut text = String::with_capacity(label.len());
    let mut slots = Vec::new();
    let mut slot = |text: &mut String, image| {
        slots.push(Slot {
            at: text.len(),
            image,
        });
        text.push(GLYPH_IN_EVERY_FONT);
    };
    if marks.is_empty() {
        for image in 0..images {
            slot(&mut text, image);
            text.push(' ');
        }
    }
    let mut copied = 0;
    for mark in marks {
        let MentionKind::Image(image) = mark.kind else {
            unreachable!("invariant: image marks only name images");
        };
        text.push_str(slice(label, copied..mark.range.start));
        slot(&mut text, image);
        copied = mark.range.end;
    }
    text.push_str(slice(label, copied..));
    (text, slots)
}

#[cfg(test)]
#[path = "../../../tests/ui/text/illustrated.rs"]
mod tests;
