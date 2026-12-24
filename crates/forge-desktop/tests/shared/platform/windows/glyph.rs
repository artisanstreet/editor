use super::{BLACK, CLEAR, Drawn, Masks, WHITE, draw};

const ON: [u8; 4] = [255, 255, 255, 0];
const OFF: [u8; 4] = [0; 4];

#[test]
fn a_text_pointer_that_inverts_the_screen_gets_an_outline() {
    let stacked = [ON, ON, ON, ON, ON, OFF, OFF, ON, OFF, OFF];
    assert_eq!(
        draw(&Masks::Monochrome { stacked: &stacked }, 5),
        Drawn(vec![CLEAR, WHITE, BLACK, WHITE, CLEAR]),
        "the bar is black with white beside it"
    );
}

#[test]
fn a_pointer_without_transparency_uses_its_mask() {
    let mask = [OFF, ON];
    let color = [[10, 20, 30, 0], OFF];
    assert_eq!(
        draw(
            &Masks::Color {
                mask: &mask,
                color: &color
            },
            2
        ),
        Drawn(vec![[30, 20, 10, 255], CLEAR]),
        "masked pixels show the screen"
    );
    let smooth = [[10, 20, 30, 128], OFF];
    assert_eq!(
        draw(
            &Masks::Color {
                mask: &mask,
                color: &smooth
            },
            2
        ),
        Drawn(vec![[30, 20, 10, 128], CLEAR]),
        "smooth edges are kept"
    );
}
