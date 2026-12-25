use super::*;

#[test]
fn long_text_is_split_between_letters() {
    let text = "blåbærsyltetøy 🎉".repeat(40);
    let split = parts(&text, 64);
    assert!(split.iter().all(|part| part.len() <= 64), "{split:?}");
    assert_eq!(split.concat(), text);
}

#[test]
fn a_jump_to_another_display_goes_around_the_edge_of_the_top_bar() {
    let left = Area {
        x: 0.0,
        y: 0.0,
        width: 1280.0,
        height: 800.0,
    };
    let right = Area { x: 1280.0, ..left };
    let below = Area { y: 800.0, ..left };
    let areas = [left, right, below];
    let from = Spot { x: 700.0, y: 500.0 };
    assert_eq!(
        crossing(&areas, from, Spot { x: 1285.0, y: 7.0 }),
        [
            Spot { x: 700.0, y: 400.0 },
            Spot {
                x: 1285.0,
                y: 400.0
            }
        ]
    );
    assert_eq!(
        crossing(&areas, from, Spot { x: 5.0, y: 900.0 }),
        [Spot { x: 640.0, y: 500.0 }, Spot { x: 640.0, y: 900.0 }]
    );
    assert_eq!(crossing(&areas, from, Spot { x: 5.0, y: 7.0 }), []);
}
