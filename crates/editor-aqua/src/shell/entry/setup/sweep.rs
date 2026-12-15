use super::Setup;
use crate::{
    shell::layout::Size,
    ui::theme::{ArtisanTheme, Oklch},
};
use aqua::style::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::{
    element::{Container, Element},
    style::Style,
};

const BARS: [(f32, f32, f32); 23] = [
    (-183.0, 1.0, 0.09),
    (-153.0, 3.0, 0.17),
    (-139.0, 1.0, 0.32),
    (-112.0, 6.0, 0.12),
    (-97.0, 2.0, 0.36),
    (-86.0, 1.0, 0.19),
    (-69.0, 9.0, 0.42),
    (-57.0, 1.0, 0.71),
    (-44.0, 4.0, 0.29),
    (-35.0, 2.0, 0.76),
    (-26.0, 7.0, 0.55),
    (-15.0, 1.0, 0.91),
    (-10.0, 4.0, 0.72),
    (-3.0, 2.0, 1.0),
    (4.0, 8.0, 0.76),
    (16.0, 1.0, 0.97),
    (21.0, 3.0, 0.61),
    (31.0, 6.0, 0.33),
    (45.0, 1.0, 0.55),
    (62.0, 3.0, 0.21),
    (74.0, 1.0, 0.36),
    (91.0, 5.0, 0.13),
    (113.0, 1.0, 0.25),
];

fn strip(x: f32, y: f32, width: f32, height: f32, from: Oklch, to: Oklch, angle: f32) -> Element {
    Container::new()
        .width(width)
        .height(height)
        .style(
            Style::new()
                .absolute_at(Some(x), Some(y), None, None)
                .background_paint(BackgroundPaint::LinearGradient {
                    angle,
                    color_space: GradientColorSpace::Srgb,
                    stops: [
                        BackgroundStop {
                            percentage: 0.0,
                            color: from.to_reference_paint(),
                        },
                        BackgroundStop {
                            percentage: 1.0,
                            color: to.to_reference_paint(),
                        },
                    ],
                }),
        )
        .build()
}

pub(super) fn mark(theme: &ArtisanTheme) -> Element {
    let colors = &theme.colors;
    Container::new()
        .width(154.0)
        .height(60.0)
        .children(BARS.map(|(offset, w, energy)| {
            let height = energy.mul_add(46.0, 10.0);
            strip(
                offset.mul_add(0.50, 94.0),
                (60.0 - height) * 0.5,
                (w * 0.55).max(1.0),
                height,
                colors.text.fade(energy),
                colors.action_top.fade(energy),
                180.0,
            )
        }))
        .build()
        .aria_hidden()
}

impl Setup {
    pub(crate) fn cover(
        &self,
        theme: &ArtisanTheme,
        size: Size,
        outgoing: impl FnOnce() -> Element,
    ) -> Option<Element> {
        if !self.revealing() {
            return None;
        }
        let colors = &theme.colors;
        let t = self.progress;
        let phase = t * t * 2.0_f32.mul_add(-t, 3.0);
        let edge = phase.mul_add(size.width + 640.0, -252.0);
        let height = size.height;
        let width = size.width;
        let frame = colors.frame;
        let blue = colors.action_top;
        let warm = colors.claude;
        let white = colors.text;
        let cut = edge.clamp(0.0, width);
        let departing = Container::new()
            .style(
                Style::new()
                    .absolute_at(Some(cut), Some(0.0), Some(0.0), Some(0.0))
                    .clip(true),
            )
            .child(
                Container::column()
                    .width(width)
                    .height(height)
                    .style(Style::new().absolute_at(None, Some(0.0), Some(0.0), None))
                    .child(outgoing())
                    .build(),
            )
            .build();
        let mut sheet = Container::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .child(departing)
            .child(strip(
                edge - 174.0,
                0.0,
                174.0,
                height,
                frame.fade(0.0),
                frame,
                90.0,
            ))
            .child(strip(
                edge - 260.0,
                0.0,
                260.0,
                height,
                blue.fade(0.0),
                blue.fade(0.36),
                90.0,
            ))
            .child(strip(
                edge,
                0.0,
                189.0,
                height,
                blue.fade(0.36),
                blue.fade(0.0),
                90.0,
            ));
        for (offset, w, energy) in BARS {
            let x = offset.mul_add((1.0 - t).mul_add(0.45, 0.94), edge);
            let reach = (height * 0.5) * energy.sqrt();
            let mid = height * 0.5;
            let flare = white.fade(energy);
            let tail = blue.fade(energy * 0.06);
            sheet = sheet
                .child(strip(x, mid - reach, w, reach, tail, flare, 180.0))
                .child(strip(x, mid, w, reach, flare, tail, 180.0));
            if w >= 3.0 || energy > 0.8 {
                sheet = sheet
                    .child(strip(
                        x - 2.0,
                        reach.mul_add(-0.75, mid),
                        2.0,
                        reach * 1.5,
                        warm.fade(energy * 0.65),
                        warm.fade(energy * 0.15),
                        180.0,
                    ))
                    .child(strip(
                        x + w,
                        reach.mul_add(-0.75, mid),
                        2.0,
                        reach * 1.5,
                        blue.fade(energy),
                        blue.fade(0.0),
                        180.0,
                    ));
            }
        }
        Some(sheet.build().exclude_from_hit_testing().aria_hidden())
    }
}
