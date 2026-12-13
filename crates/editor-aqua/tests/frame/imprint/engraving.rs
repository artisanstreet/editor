use editor_aqua::frame::imprint::engraving::{Canvas, Dots, Picture, dots, paint};
use editor_aqua::ui::theme::ThemeMode;

const SIDE: u32 = 96;

fn picture(luma: impl Fn(u32, u32) -> u8) -> Picture {
    Picture::from_luma(image::GrayImage::from_fn(SIDE, SIDE, |x, y| {
        image::Luma([match x {
            0 | 1 => 0,
            x if x >= SIDE - 2 => 255,
            x => luma(x, y),
        }])
    }))
}

const CANVAS: Canvas = Canvas {
    width: SIDE,
    height: SIDE,
    cell: 1,
};

fn inked(dots: &Dots, columns: std::ops::Range<u32>, rows: std::ops::Range<u32>) -> u32 {
    let count = rows
        .flat_map(|row| columns.clone().map(move |column| (column, row)))
        .filter(|&(column, row)| dots.inked(column, row))
        .count();
    u32::try_from(count).expect("invariant: a test canvas has fewer cells than u32::MAX")
}

fn density(dots: &Dots, columns: std::ops::Range<u32>, rows: std::ops::Range<u32>) -> f64 {
    let cells = columns.len() * rows.len();
    let cells =
        u32::try_from(cells).expect("invariant: a test canvas has fewer cells than u32::MAX");
    f64::from(inked(dots, columns, rows)) / f64::from(cells)
}

#[test]
fn isolated_extremes_do_not_change_the_engraved_midtones_at_the_percentile_boundary() {
    let levels = |tails| {
        Picture::from_luma(image::GrayImage::from_fn(100, 100, |x, y| {
            image::Luma([match x {
                0 if tails => 0,
                99 if tails && y > 0 => 255,
                0..=9 => 48,
                90..=99 => 192,
                _ => 120,
            }])
        }))
    };
    let canvas = Canvas {
        width: 100,
        height: 100,
        cell: 1,
    };
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        assert!(
            dots(&levels(false), canvas, mode) == dots(&levels(true), canvas, mode),
            "{mode:?} dots stay stable when values outside the black and white points change"
        );
    }
}

#[test]
fn downsampling_averages_each_source_box_and_keeps_partial_device_cells() {
    let canvas = Canvas {
        width: 167,
        height: 91,
        cell: 2,
    };
    let levels = |x: u32, y: u32| match x {
        0..=3 => 0,
        80.. => 255,
        _ if (x + y).is_multiple_of(2) => 85,
        _ => 170,
    };
    let original = Picture::from_luma(image::GrayImage::from_fn(168, 92, |x, y| {
        let value = levels(x / 2, y / 2);
        image::Luma([match value {
            0 | 255 => value,
            _ if x % 2 == y % 2 => value - 34,
            _ => value + 34,
        }])
    }));
    let averaged = Picture::from_luma(image::GrayImage::from_fn(84, 46, |x, y| {
        image::Luma([levels(x, y)])
    }));
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        let expected = dots(&averaged, canvas, mode);
        let painted = paint(&dots(&original, canvas, mode), canvas, mode);
        for y in 0..canvas.height {
            for x in 0..canvas.width {
                assert_eq!(
                    painted
                        .pixel_at(x, y)
                        .expect("a device pixel in the canvas")[3]
                        > 0,
                    expected.inked(x / 2, y / 2),
                    "{mode:?} ink at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn a_sky_brighter_than_the_cutoff_stays_blank_while_the_land_below_is_engraved() {
    let scene = picture(|_, y| if y < SIDE / 2 { 255 } else { 140 });
    let engraved = dots(&scene, CANVAS, ThemeMode::Dark);

    assert_eq!(
        inked(&engraved, 4..SIDE - 4, 0..SIDE / 2),
        0,
        "the sky is cut out of the imprint"
    );
    assert!(
        density(&engraved, 4..SIDE - 4, SIDE / 2..SIDE) > 0.2,
        "the land under the sky is pressed into the panel"
    );
}

#[test]
fn light_panels_engrave_the_dark_half_of_a_picture_and_dark_panels_the_bright_half() {
    let scene = picture(|x, _| if x < SIDE / 2 { 89 } else { 166 });
    let lower = SIDE / 2..SIDE;
    let (shadow, light) = (4..SIDE / 2 - 4, SIDE / 2 + 4..SIDE - 4);

    let dark = dots(&scene, CANVAS, ThemeMode::Dark);
    assert!(
        density(&dark, light.clone(), lower.clone())
            > density(&dark, shadow.clone(), lower.clone()) + 0.2,
        "a dark panel lifts the bright half of the picture"
    );
    let bright = dots(&scene, CANVAS, ThemeMode::Light);
    assert!(
        density(&bright, shadow, lower.clone()) > density(&bright, light, lower) + 0.2,
        "a light panel presses in the dark half of the picture"
    );
}

#[test]
fn the_imprint_fades_in_from_the_top_of_the_panel() {
    let scene = picture(|_, _| 153);
    let engraved = dots(&scene, CANVAS, ThemeMode::Dark);

    let top = density(&engraved, 4..SIDE - 4, 0..SIDE / 8);
    let bottom = density(&engraved, 4..SIDE - 4, SIDE - SIDE / 8..SIDE);
    assert!(
        bottom > top + 0.2,
        "the top of the panel, where the transcript starts, carries fewer dots ({top} at the top, {bottom} at the bottom)"
    );
}

#[test]
fn each_dot_covers_a_whole_cell_of_device_pixels_in_the_theme_ink() {
    let scene = picture(|_, y| if y < SIDE / 2 { 255 } else { 140 });
    let canvas = Canvas {
        width: SIDE * 2,
        height: SIDE * 2,
        cell: 2,
    };
    for (mode, colour) in [(ThemeMode::Dark, 255), (ThemeMode::Light, 0)] {
        let engraved = dots(&scene, canvas, mode);
        let pixels = paint(&engraved, canvas, mode);
        let (column, row) = (SIDE / 2..SIDE)
            .flat_map(|row| (4..SIDE - 4).map(move |column| (column, row)))
            .find(|&(column, row)| engraved.inked(column, row))
            .expect("the land is engraved");
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let pixel = pixels
                .pixel_at(column * 2 + dx, row * 2 + dy)
                .expect("a pixel inside the engraved dot");
            assert_eq!(pixel[0], colour, "{mode:?} dots use the theme ink");
            assert!(pixel[3] > 0, "{mode:?} dots are visible");
        }
        assert_eq!(
            pixels.pixel_at(SIDE, 4).expect("a pixel in the sky")[3],
            0,
            "{mode:?} panels stay bare where the sky was cut"
        );
    }
}
