use crate::measure::{index, narrow};
use crate::ui::kit::{Divider, Space, Spaced, Surface, TextRole};
use crate::ui::shimmer_text::{ShimmerText, ShimmerTone};
use crate::ui::theme::ArtisanTheme;
use aqua_text::StyledSpan;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::Length;

pub(super) const KEY: &str = "gallery-shimmer-variants";
const SAMPLE: &str = "Working through the reply";

pub(super) fn motion(ui: &aqua::UiApp) -> Option<f64> {
    (ui.host().motion().reduced_motion() != aqua_ui::motion::ReducedMotion::Reduce)
        .then(|| ui.now_secs())
}

#[derive(Clone, Copy)]
enum Variant {
    Forward,
    Reverse,
    Glint,
    Echo,
    Ripple,
    Breathe,
}

impl Variant {
    fn strength(self, x: f32, seconds: f64) -> f32 {
        let phase = |period: f64| narrow((seconds / period).fract());
        let band = |position: f32, center: f32, radius: f32| {
            let t = (1.0 - (position - center).abs() / radius).max(0.0);
            t * t * 2.0f32.mul_add(-t, 3.0)
        };
        let center = phase(3.0).mul_add(2.0, -0.5);
        match self {
            Self::Forward => band(x, center, 0.44),
            Self::Reverse => band(1.0 - x, center, 0.44),
            Self::Glint => band(x, phase(2.0).mul_add(1.75, -0.2), 0.18),
            Self::Echo => band(x, center, 0.22).max(0.55 * band(x, center - 0.32, 0.16)),
            Self::Ripple => band((x - 0.5).abs(), phase(3.0).mul_add(1.2, -0.28), 0.28),
            Self::Breathe => band(phase(3.0), 0.5, 0.5) * 0.7,
        }
    }

    fn sample(self, theme: &ArtisanTheme, seconds: f64) -> Element {
        let style = TextRole::Prose.style(theme);
        let last = index(SAMPLE.chars().count() - 1);
        let spans = SAMPLE
            .chars()
            .enumerate()
            .map(|(i, letter)| {
                let x = narrow(index(i) / last);
                let color = theme
                    .colors
                    .text_muted
                    .animate_to(theme.colors.text, self.strength(x, seconds))
                    .to_reference_text_color();
                StyledSpan::new(letter, style.clone()).hsl_color([
                    color.hue_degrees,
                    color.saturation,
                    color.lightness,
                    color.alpha,
                ])
            })
            .collect();
        TextRole::Prose.text(theme, SAMPLE).spans(spans).build()
    }
}

fn row(theme: &ArtisanTheme, label: &'static str, sample: Element) -> Element {
    Container::row()
        .child(
            Container::new()
                .width(Length::Px(128.0))
                .child(TextRole::LabelStrong.text(theme, label).build())
                .build(),
        )
        .child(sample)
        .build()
}

pub(super) fn variants(theme: &ArtisanTheme, seconds: f64) -> Element {
    let mut rows = Container::column().spaced(Space::S16);
    for (label, variant) in [
        ("Soft right →", Variant::Forward),
        ("Soft left ←", Variant::Reverse),
        ("Glint", Variant::Glint),
        ("Echo", Variant::Echo),
        ("Ripple", Variant::Ripple),
        ("Breathe", Variant::Breathe),
    ] {
        rows = rows.child(row(theme, label, variant.sample(theme, seconds)));
    }
    rows.build().with_key(KEY)
}

pub(super) fn comparison(theme: &ArtisanTheme, motion: Option<f64>) -> Element {
    let current = ShimmerText::new("specimen-shimmer-status", SAMPLE, *theme)
        .tone(ShimmerTone::Muted)
        .active(motion.is_some())
        .build(TextRole::Prose.style(theme));
    let column = Container::column()
        .spaced(Space::S16)
        .child(row(theme, "Current", current))
        .child(Container::new().style(Divider::guide(theme)).build())
        .child(variants(theme, motion.unwrap_or(0.0)));
    Surface::Card.build(theme, vec![column.build()])
}
