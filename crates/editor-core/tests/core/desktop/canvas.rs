use super::{Canvas, CanvasError, Strokes};
use artisan_api::desktop::shared::{CopyRows, Extent};
use image::{ImageEncoder as _, codecs::png::PngEncoder};

const fn extent(width: u32, height: u32) -> Extent {
    Extent { width, height }
}

fn png(width: u32, height: u32, shade: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            &[shade, shade, shade, 255].repeat((width * height) as usize),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .expect("the test tile encodes");
    bytes
}

fn strokes(
    extent: Extent,
    copies: Vec<CopyRows>,
    tiles: Vec<(u32, u32, Vec<u8>)>,
) -> Strokes<'static> {
    Strokes {
        extent,
        copies,
        tiles: tiles
            .into_iter()
            .map(|(x, y, bytes)| (x, y, bytes.into()))
            .collect(),
    }
}

#[test]
fn a_changed_tile_leaves_its_neighbours_alone_and_cannot_leave_the_screen() {
    let mut canvas = Canvas::new();
    let size = extent(3, 1);
    canvas
        .paint(strokes(size, vec![], vec![(0, 0, png(3, 1, 42))]))
        .expect("the first picture is drawn");
    let patches = canvas
        .paint(strokes(size, vec![], vec![(1, 0, png(1, 1, 0))]))
        .expect("the change is drawn");
    assert_eq!(patches.len(), 1);
    assert_eq!(
        patches[0].1.rgba,
        [42, 42, 42, 255, 0, 0, 0, 255, 42, 42, 42, 255]
    );
    for at in [2, u32::MAX] {
        assert!(matches!(
            canvas.paint(strokes(size, vec![], vec![(at, 0, png(2, 1, 0))])),
            Err(CanvasError::Outside { .. })
        ));
    }
}

#[test]
fn scrolling_reads_the_earlier_picture_even_when_rows_overlap() {
    let mut canvas = Canvas::new();
    let size = extent(1, 4);
    let rows = (0..4)
        .map(|y| (0, y, png(1, 1, u8::try_from(y).expect("four rows"))))
        .collect();
    canvas
        .paint(strokes(size, vec![], rows))
        .expect("the first picture is drawn");
    let swap = |source, y| CopyRows {
        x: 0,
        y,
        source,
        width: 1,
        height: 2,
    };
    let patches = canvas
        .paint(strokes(size, vec![swap(2, 0), swap(0, 2)], vec![]))
        .expect("the scroll is drawn");
    let shades: Vec<u8> = patches[0].1.rgba.iter().step_by(4).copied().collect();
    assert_eq!(shades, [2, 3, 0, 1]);
}

#[test]
fn only_the_patches_a_change_touches_are_sent_to_the_screen() {
    let mut canvas = Canvas::new();
    let size = extent(1024, 600);
    canvas
        .paint(strokes(size, vec![], vec![(0, 0, png(1, 1, 0))]))
        .expect("the first picture is drawn");
    let origins = |patches: Vec<((u32, u32), super::Patch)>| {
        patches.into_iter().map(|(at, _)| at).collect::<Vec<_>>()
    };
    let small = canvas
        .paint(strokes(size, vec![], vec![(600, 10, png(8, 8, 9))]))
        .expect("the change is drawn");
    assert_eq!(origins(small), [(512, 0)]);
    let across = canvas
        .paint(strokes(size, vec![], vec![(508, 508, png(8, 8, 9))]))
        .expect("the change is drawn");
    assert_eq!(origins(across), [(0, 0), (0, 512), (512, 0), (512, 512)]);
}

#[test]
fn the_first_tiles_after_video_repaint_the_whole_screen() {
    let mut canvas = Canvas::new();
    let size = extent(600, 2);
    canvas
        .film(size, &[7; 600 * 2 * 4])
        .expect("the frame matches the screen");
    let patches = canvas
        .paint(strokes(size, vec![], vec![(0, 0, png(1, 1, 0))]))
        .expect("the change is drawn");
    assert_eq!(patches.len(), 2);
    assert_eq!(patches[1].1.rgba[..4], [7, 7, 7, 7]);
}
