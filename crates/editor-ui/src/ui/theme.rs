use std::sync::OnceLock;

use aqua_text::FontWeight;

pub type Pixels = f32;

const fn px(value: f32) -> Pixels {
    value
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SrgbComponents {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Oklch {
    l: f32,
    c: f32,
    h: f32,
    a: f32,
    paint: Option<([f32; 4], palette::Hsla)>,
}

impl PartialEq for Oklch {
    fn eq(&self, other: &Self) -> bool {
        self.l == other.l && self.c == other.c && self.h == other.h && self.a == other.a
    }
}
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Opacity {
    Disabled,
    Clear,
    SheenFaint,
    SheenSoft,
    Sheen,
    SheenStrong,
    ScrollEdgeShade,
    ScrollEdgeTint,
    Hairline,
    HairlineFaint,
    HoverTop,
    HoverBottom,
    HoverRing,
    DestructiveHoverStrong,
    DestructiveHoverSoft,
    ToneTint,
    ToneIcon,
    Rule,
    EngineLean,
    EngineEdge,
    MeterTrack,
    ProgressTrack,
    Unavailable,
    Backdrop,
    DialogBackdrop,
    ViewerBackdrop,
    MediaEdge,
    FocusRing,
    SwatchEdge,
    MentionGlyph,
    ChartRule,
    ChartSelection,
    AnnotationRule,
    EventRule,
    AnnotationBand,
    AreaStacked,
    Area,
    ReferenceLine,
    AreaQuiet,
    Overlap,
    BarSolo,
    BoxFill,
    Outlier,
    LegendHidden,
    LabelBacking,
    Dimmed,
    TreemapLeaf,
    TreemapLeafHover,
    TreemapGroup,
    TreemapEdge,
    TreemapHeader,
    TreemapFocusLeaf,
    TreemapFocusLeafHover,
    TreemapFocusGroup,
    TreemapFocusEdge,
    TreemapFocusHeader,
    TreemapFocusSwatch,
    NodeDimmed,
    Flow,
    FlowLit,
    FlowDimmed,
    LabelDimmed,
    Span,
    SpanHover,
    BadgeActive,
    BadgeTint,
    AnnotationEdge,
    NoteHover,
}

impl Opacity {
    #[must_use]
    #[expect(
        clippy::match_same_arms,
        reason = "each opacity token is its own design value; tokens that share a value today stay separate"
    )]
    pub const fn alpha(self) -> f32 {
        match self {
            Self::Disabled => 0.5,
            Self::Clear => 0.0,
            Self::SheenFaint => 0.035,
            Self::SheenSoft => 0.04,
            Self::Sheen => 0.05,
            Self::SheenStrong => 0.08,
            Self::ScrollEdgeShade => 0.26,
            Self::ScrollEdgeTint => 0.5,
            Self::Hairline => 0.08,
            Self::HairlineFaint => 0.04,
            Self::HoverTop => 0.16,
            Self::HoverBottom => 0.07,
            Self::HoverRing => 0.13,
            Self::DestructiveHoverStrong => 0.28,
            Self::DestructiveHoverSoft => 0.14,
            Self::ToneTint => 0.10,
            Self::ToneIcon => 0.8,
            Self::Rule => 0.10,
            Self::EngineLean => 0.14,
            Self::EngineEdge => 0.35,
            Self::MeterTrack => 0.11,
            Self::ProgressTrack => 0.18,
            Self::Unavailable => 0.35,
            Self::Backdrop => 0.9,
            Self::DialogBackdrop => 0.24,
            Self::ViewerBackdrop => 0.97,
            Self::MediaEdge => 0.12,
            Self::FocusRing => 0.5,
            Self::SwatchEdge => 0.22,
            Self::MentionGlyph => 0.85,
            Self::ChartRule => 0.3,
            Self::ChartSelection => 0.08,
            Self::AnnotationRule => 0.7,
            Self::EventRule => 0.55,
            Self::AnnotationBand => 0.06,
            Self::AreaStacked => 0.55,
            Self::Area => 0.22,
            Self::ReferenceLine => 0.5,
            Self::AreaQuiet => 0.14,
            Self::Overlap => 0.5,
            Self::BarSolo => 0.85,
            Self::BoxFill => 0.25,
            Self::Outlier => 0.8,
            Self::LegendHidden => 0.35,
            Self::LabelBacking => 0.7,
            Self::Dimmed => 0.45,
            Self::TreemapLeaf => 0.5,
            Self::TreemapLeafHover => 0.72,
            Self::TreemapGroup => 0.08,
            Self::TreemapEdge => 0.35,
            Self::TreemapHeader => 0.22,
            Self::TreemapFocusLeaf => 0.1,
            Self::TreemapFocusLeafHover => 0.144,
            Self::TreemapFocusGroup => 0.016,
            Self::TreemapFocusEdge => 0.07,
            Self::TreemapFocusHeader => 0.044,
            Self::TreemapFocusSwatch => 0.2,
            Self::NodeDimmed => 0.3,
            Self::Flow => 0.32,
            Self::FlowLit => 0.6,
            Self::FlowDimmed => 0.08,
            Self::LabelDimmed => 0.4,
            Self::Span => 0.55,
            Self::SpanHover => 0.75,
            Self::BadgeActive => 0.9,
            Self::BadgeTint => 0.18,
            Self::AnnotationEdge => 0.3,
            Self::NoteHover => 0.08,
        }
    }
}

impl Oklch {
    #[must_use]
    pub(crate) const fn new(l: f32, c: f32, h: f32) -> Self {
        Self {
            l,
            c,
            h,
            a: 1.0,
            paint: None,
        }
    }
    #[must_use]
    pub const fn with_alpha(mut self, a: f32) -> Self {
        self.a = a;
        if let Some((mut source, mut paint)) = self.paint {
            source[3] = a;
            paint.alpha = a;
            self.paint = Some((source, paint));
        }
        self
    }
    #[must_use]
    pub const fn at(self, purpose: Opacity) -> Self {
        self.with_alpha(self.a * purpose.alpha())
    }
    #[must_use]
    pub fn fade(self, amount: f32) -> Self {
        self.with_alpha(self.a * amount.clamp(0.0, 1.0))
    }
    #[must_use]
    pub fn animate_to(self, to: Self, progress: f32) -> Self {
        let t = progress.clamp(0.0, 1.0);
        if t <= 0.0 {
            return self;
        }
        if t >= 1.0 {
            return to;
        }
        let from = if self.c < 1e-4 { to.h } else { self.h };
        let target = if to.c < 1e-4 { from } else { to.h };
        let delta = (target - from + 540.0) % 360.0 - 180.0;
        Self::new(
            (to.l - self.l).mul_add(t, self.l),
            (to.c - self.c).mul_add(t, self.c),
            f32::mul_add(delta, t, from).rem_euclid(360.0),
        )
        .with_alpha((to.a - self.a).mul_add(t, self.a))
    }
    #[must_use]
    pub fn to_srgb(self) -> SrgbComponents {
        let [r, g, b, a] = color::AlphaColor::<color::Oklch>::new([self.l, self.c, self.h, self.a])
            .convert::<color::Srgb>()
            .components;
        SrgbComponents {
            r: r.clamp(0.0, 1.0),
            g: g.clamp(0.0, 1.0),
            b: b.clamp(0.0, 1.0),
            a,
        }
    }
    #[must_use]
    pub fn to_reference_paint(self) -> aqua::style::Hsla {
        let hsla = self.to_palette_paint();
        aqua::style::Hsla {
            h: hsla.hue.into_positive_degrees() / 360.0,
            s: hsla.saturation,
            l: hsla.lightness,
            a: hsla.alpha,
        }
    }

    #[must_use]
    pub fn to_reference_text_color(self) -> aqua::style::HslTextColor {
        let paint = self.to_palette_paint();
        aqua::style::HslTextColor {
            hue_degrees: paint.hue.into_raw_degrees(),
            saturation: paint.saturation,
            lightness: paint.lightness,
            alpha: paint.alpha,
        }
    }

    #[must_use]
    #[expect(
        clippy::float_cmp,
        reason = "cache validity requires the exact source components"
    )]
    fn to_palette_paint(self) -> palette::Hsla {
        use palette::IntoColor;
        match self.paint {
            Some((source, paint)) if source == [self.l, self.c, self.h, self.a] => paint,
            _ => {
                let color = self.to_srgb();
                palette::Srgba::new(color.r, color.g, color.b, color.a).into_color()
            }
        }
    }

    #[must_use]
    pub fn to_paint(self) -> aqua_core::Oklch {
        aqua_core::Oklch::new(self.l, self.c, self.h).with_alpha(self.a)
    }

    fn resolved(mut self) -> Self {
        self.paint = Some(([self.l, self.c, self.h, self.a], self.to_palette_paint()));
        self
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Contrast {
    #[default]
    Standard,
    High,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Motion {
    #[default]
    Full,
    Reduced,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ThemeMode {
    Light,
    #[default]
    Dark,
}

impl ThemeMode {
    #[must_use]
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale([Oklch; 12]);

impl Scale {
    #[must_use]
    pub(crate) const fn step(&self, n: usize) -> Oklch {
        assert!(n >= 1 && n <= 12, "scale steps run 1..=12");
        self.0[n - 1]
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusScale {
    pub bg: Oklch,
    pub border: Oklch,
    pub solid: Oklch,
    pub text: Oklch,
    pub contrast: Oklch,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BannerColors {
    pub bg: Oklch,
    pub border: Oklch,
    pub text: Oklch,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyntaxColors {
    pub(crate) comment: Oklch,
    pub(crate) string: Oklch,
    pub(crate) number: Oklch,
    pub(crate) keyword: Oklch,
    pub(crate) r#type: Oklch,
    pub(crate) function: Oklch,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnsiColors(pub [Oklch; 16]);
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorTokens {
    pub mode: ThemeMode,
    pub contrast: Contrast,
    pub gray: Scale,
    pub accent: Scale,
    pub accent_contrast: Oklch,
    pub red: StatusScale,
    pub amber: StatusScale,
    pub green: StatusScale,
    pub link: Oklch,
    pub link_gradient: [Oklch; 2],
    pub black: Oklch,
    pub white: Oklch,
    pub scrim: Oklch,
    pub shadow: Oklch,
    pub palette: [Oklch; 8],
    pub claude: Oklch,
    pub antigravity: Oklch,
    pub ansi: AnsiColors,
    pub frame: Oklch,
    pub background: Oklch,
    pub surface: Oklch,
    pub raised: Oklch,
    pub hover: Oklch,
    pub selected: Oklch,
    pub pressed: Oklch,
    pub line: Oklch,
    pub line_strong: Oklch,
    pub text: Oklch,
    pub text_muted: Oklch,
    pub text_faint: Oklch,
    pub ring: Oklch,
    pub text_selection: Oklch,
    pub primary: Oklch,
    pub primary_hover: Oklch,
    pub primary_text: Oklch,
    pub action_top: Oklch,
    pub action_bottom: Oklch,
    pub action_hover_top: Oklch,
    pub action_hover_bottom: Oklch,
    pub action_text: Oklch,
    pub destructive: Oklch,
    pub destructive_hover: Oklch,
    pub destructive_text: Oklch,
    pub destructive_contrast: Oklch,
    pub banner_info: BannerColors,
    pub banner_warning: BannerColors,
    pub banner_success: BannerColors,
    pub banner_error: BannerColors,
    pub favourite: Oklch,
    pub unread: Oklch,
    pub needs_answer: Oklch,
    pub question_tint: Oklch,
    pub mention_skill: Oklch,
    pub mention_connector: Oklch,
    pub mention_command: Oklch,
    pub syntax: SyntaxColors,
}
mod polar {
    type Lch = (f32, f32, f32);

    pub(super) const WHITE: Lch = (1.0, 0.0, 0.0);
    pub(super) const BLACK: Lch = (0.0, 0.0, 0.0);
    pub(super) const PANEL: Lch = (0.988, 0.004, 264.0);
    pub(super) const GRAY_50: Lch = (0.985, 0.002, 247.839);
    pub(super) const GRAY_100: Lch = (0.967, 0.003, 264.542);
    pub(super) const GRAY_200: Lch = (0.928, 0.006, 264.531);
    pub(super) const GRAY_300: Lch = (0.872, 0.01, 258.338);
    pub(super) const GRAY_400: Lch = (0.707, 0.022, 261.325);
    pub(super) const GRAY_500: Lch = (0.551, 0.027, 264.364);
    pub(super) const SLATE_MUTED: Lch = (0.47, 0.03, 260.0);
    pub(super) const SLATE_FAINT: Lch = (0.53, 0.027, 264.364);
    pub(super) const GRAY_600: Lch = (0.446, 0.03, 256.802);
    pub(super) const GRAY_900: Lch = (0.21, 0.034, 264.665);

    pub(super) const fn under_panel((l, c, h): Lch) -> Lch {
        (l - (WHITE.0 - PANEL.0), c, h)
    }

    pub(super) const POLAR_50: Lch = (0.8845, 0.0, 0.0);
    pub(super) const POLAR_100: Lch = (0.8373, 0.0, 0.0);
    pub(super) const POLAR_300: Lch = (0.7090, 0.0, 0.0);
    pub(super) const POLAR_400: Lch = (0.6154, 0.0, 0.0);
    pub(super) const POLAR_500: Lch = (0.5634, 0.0, 0.0);
    pub(super) const POLAR_600: Lch = (0.2801, 0.0, 0.0);
    pub(super) const POLAR_700: Lch = (0.2484, 0.0, 0.0);
    pub(super) const POLAR_800: Lch = (0.2100, 0.0, 0.0);
    pub(super) const POLAR_900: Lch = (0.1757, 0.0, 0.0);
    pub(super) const POLAR_950: Lch = (0.1394, 0.0, 0.0);
    pub(super) const EMERALD_50: Lch = (0.979, 0.021, 166.113);
    pub(super) const EMERALD_300: Lch = (0.845, 0.143, 164.978);
    pub(super) const EMERALD_400: Lch = (0.765, 0.177, 163.223);
    pub(super) const EMERALD_500: Lch = (0.696, 0.17, 162.48);
    pub(super) const EMERALD_600: Lch = (0.596, 0.145, 163.225);
    pub(super) const EMERALD_700: Lch = (0.508, 0.118, 165.612);
    pub(super) const EMERALD_900: Lch = (0.378, 0.077, 168.94);
    pub(super) const EMERALD_950: Lch = (0.262, 0.051, 172.552);
    pub(super) const RED_50: Lch = (0.971, 0.013, 17.38);
    pub(super) const RED_300: Lch = (0.808, 0.114, 19.571);
    pub(super) const RED_400: Lch = (0.704, 0.191, 22.216);
    pub(super) const RED_600: Lch = (0.577, 0.245, 27.325);
    pub(super) const RED_700: Lch = (0.505, 0.213, 27.518);
    pub(super) const RED_800: Lch = (0.444, 0.177, 26.899);
    pub(super) const RED_950: Lch = (0.258, 0.092, 26.042);
    pub(super) const PINK_400: Lch = (0.718, 0.202, 349.761);
    pub(super) const PINK_600: Lch = (0.592, 0.249, 0.584);
    pub(super) const AMBER_50: Lch = (0.987, 0.022, 95.277);
    pub(super) const AMBER_300: Lch = (0.879, 0.169, 91.605);
    pub(super) const AMBER_400: Lch = (0.828, 0.189, 84.429);
    pub(super) const AMBER_500: Lch = (0.769, 0.188, 70.08);
    pub(super) const AMBER_600: Lch = (0.666, 0.179, 58.318);
    pub(super) const AMBER_700: Lch = (0.555, 0.163, 48.998);
    pub(super) const AMBER_800: Lch = (0.473, 0.137, 46.201);
    pub(super) const AMBER_900: Lch = (0.414, 0.112, 45.904);
    pub(super) const AMBER_950: Lch = (0.279, 0.077, 45.635);
    pub(super) const INDIGO_50: Lch = (0.962, 0.018, 272.314);
    pub(super) const INDIGO_100: Lch = (0.93, 0.034, 272.788);
    pub(super) const INDIGO_200: Lch = (0.87, 0.065, 274.039);
    pub(super) const INDIGO_300: Lch = (0.785, 0.115, 274.713);
    pub(super) const INDIGO_400: Lch = (0.673, 0.182, 276.935);
    pub(super) const INDIGO_500: Lch = (0.585, 0.233, 277.117);
    pub(super) const INDIGO_600: Lch = (0.511, 0.262, 276.966);
    pub(super) const INDIGO_700: Lch = (0.457, 0.24, 277.023);
    pub(super) const INDIGO_800: Lch = (0.398, 0.195, 277.366);
    pub(super) const INDIGO_900: Lch = (0.359, 0.144, 278.697);
    pub(super) const INDIGO_950: Lch = (0.257, 0.09, 281.288);
    pub(super) const BLUE_100: Lch = (0.932, 0.032, 255.585);
    pub(super) const BLUE_300: Lch = (0.809, 0.105, 251.813);
    pub(super) const BLUE_400: Lch = (0.707, 0.165, 254.624);
    pub(super) const SKY_400: Lch = (0.676, 0.075, 250.22);
    pub(super) const SKY_700: Lch = (0.497, 0.106, 256.73);
    pub(super) const BLUE_500: Lch = (0.623, 0.214, 259.815);
    pub(super) const BLUE_600: Lch = (0.546, 0.245, 262.881);
    pub(super) const BLUE_700: Lch = (0.488, 0.243, 264.376);
    pub(super) const BLUE_900: Lch = (0.379, 0.146, 265.522);
    pub(super) const SYSTEM_BLUE: Lch = (0.603, 0.218, 257.424);
    pub(super) const SYSTEM_BLUE_DARK: Lch = (0.624, 0.206, 255.486);
    pub(super) const PURPLE_300: Lch = (0.827, 0.119, 306.383);
    pub(super) const PURPLE_400: Lch = (0.714, 0.203, 305.504);
    pub(super) const PURPLE_600: Lch = (0.558, 0.288, 302.321);
    pub(super) const PURPLE_700: Lch = (0.496, 0.265, 301.924);
    pub(super) const CYAN_300: Lch = (0.865, 0.127, 207.078);
    pub(super) const CYAN_400: Lch = (0.789, 0.154, 211.53);
    pub(super) const CYAN_600: Lch = (0.609, 0.126, 221.723);
    pub(super) const CYAN_700: Lch = (0.52, 0.105, 223.128);
    pub(super) const CLAUDE_CLAY: Lch = (0.6724, 0.1308, 38.76);
    pub(super) const ANTIGRAVITY_BLUE: Lch = (0.6346, 0.1975, 258.17);
    pub(super) const CHART: [Lch; 8] = [
        (0.7019, 0.1540, 32.23),
        (0.7979, 0.1127, 59.06),
        (0.8418, 0.0902, 72.08),
        (0.8204, 0.0834, 167.10),
        (0.6482, 0.1443, 264.09),
        (0.4236, 0.1469, 266.98),
        (0.7578, 0.1234, 357.99),
        (0.8353, 0.0078, 17.31),
    ];
}
fn in_gamut((l, c, h): (f32, f32, f32)) -> (f32, f32, f32) {
    let fits = |c: f32| {
        color::AlphaColor::<color::Oklch>::new([l, c, h, 1.0])
            .convert::<color::Srgb>()
            .components[..3]
            .iter()
            .all(|channel| (-1e-4..=1.0 + 1e-4).contains(channel))
    };
    if fits(c) {
        return (l, c, h);
    }
    let (mut low, mut high) = (0.0_f32, c);
    for _ in 0..24 {
        let mid = f32::midpoint(low, high);
        if fits(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    (l, low, h)
}

fn token(lch: (f32, f32, f32)) -> Oklch {
    let (l, c, h) = in_gamut(lch);
    Oklch::new(l, c, h).resolved()
}

impl ColorTokens {
    fn build(mode: ThemeMode, contrast: Contrast) -> Self {
        let standard = Self::standard(mode);
        match contrast {
            Contrast::Standard => standard,
            Contrast::High => standard.high_contrast(),
        }
    }

    fn high_contrast(self) -> Self {
        use polar::{
            AMBER_300, AMBER_900, BLUE_300, BLUE_700, BLUE_900, EMERALD_300, EMERALD_900, GRAY_200,
            GRAY_600, INDIGO_300, INDIGO_700, POLAR_300, POLAR_600, RED_300, RED_800, RED_950,
        };
        let dark = self.mode.is_dark();
        let pick = |light: (f32, f32, f32), dark_value: (f32, f32, f32)| {
            token(if dark { dark_value } else { light })
        };
        let red = StatusScale {
            solid: token(RED_800),
            text: pick(RED_800, RED_300),
            ..self.red
        };
        let amber = StatusScale {
            text: pick(AMBER_900, AMBER_300),
            ..self.amber
        };
        let green = StatusScale {
            text: pick(EMERALD_900, EMERALD_300),
            ..self.green
        };
        Self {
            contrast: Contrast::High,
            red,
            amber,
            green,
            link: pick(BLUE_900, BLUE_300),
            selected: pick(GRAY_200, POLAR_600),
            line: pick(GRAY_600, POLAR_300),
            line_strong: self.text,
            text_muted: self.text,
            text_faint: self.text,
            ring: pick(BLUE_700, AMBER_300),
            destructive: red.solid,
            destructive_hover: token(RED_950),
            destructive_text: red.text,
            banner_info: BannerColors {
                text: pick(INDIGO_700, INDIGO_300),
                ..self.banner_info
            },
            banner_warning: BannerColors {
                text: amber.text,
                ..self.banner_warning
            },
            banner_success: BannerColors {
                text: green.text,
                ..self.banner_success
            },
            banner_error: BannerColors {
                text: red.text,
                ..self.banner_error
            },
            favourite: amber.text,
            unread: pick(BLUE_900, BLUE_300),
            mention_skill: pick(BLUE_900, BLUE_300),
            mention_connector: self.text,
            mention_command: amber.text,
            syntax: SyntaxColors {
                comment: self.text,
                ..self.syntax
            },
            ..self
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one constructor assigning every palette token for the mode in display order"
    )]
    fn standard(mode: ThemeMode) -> Self {
        use polar::{
            AMBER_50, AMBER_300, AMBER_400, AMBER_500, AMBER_600, AMBER_700, AMBER_800, AMBER_950,
            ANTIGRAVITY_BLUE, BLACK, BLUE_100, BLUE_300, BLUE_400, BLUE_500, BLUE_600, BLUE_700,
            BLUE_900, CHART, CLAUDE_CLAY, CYAN_300, CYAN_400, CYAN_600, CYAN_700, EMERALD_50,
            EMERALD_300, EMERALD_400, EMERALD_500, EMERALD_600, EMERALD_700, EMERALD_950, GRAY_50,
            GRAY_100, GRAY_200, GRAY_300, GRAY_400, GRAY_500, GRAY_600, GRAY_900, INDIGO_50,
            INDIGO_100, INDIGO_200, INDIGO_300, INDIGO_400, INDIGO_500, INDIGO_600, INDIGO_700,
            INDIGO_800, INDIGO_900, INDIGO_950, PANEL, PINK_400, PINK_600, POLAR_50, POLAR_100,
            POLAR_300, POLAR_400, POLAR_500, POLAR_600, POLAR_700, POLAR_800, POLAR_900, POLAR_950,
            PURPLE_300, PURPLE_400, PURPLE_600, PURPLE_700, RED_50, RED_300, RED_400, RED_600,
            RED_700, RED_950, SKY_400, SKY_700, SLATE_FAINT, SLATE_MUTED, SYSTEM_BLUE,
            SYSTEM_BLUE_DARK, WHITE, under_panel,
        };
        let dark = mode.is_dark();
        let pick = |light: (f32, f32, f32), dark_value: (f32, f32, f32)| {
            token(if dark { dark_value } else { light })
        };
        let ramp = |light: [(f32, f32, f32); 12], dark_value: [(f32, f32, f32); 12]| {
            Scale(if dark { dark_value } else { light }.map(token))
        };
        let gray = ramp(
            [
                WHITE, GRAY_50, GRAY_100, GRAY_200, GRAY_200, GRAY_200, GRAY_300, GRAY_400,
                GRAY_500, GRAY_600, GRAY_500, GRAY_900,
            ],
            [
                POLAR_950, POLAR_900, POLAR_800, POLAR_700, POLAR_600, POLAR_700, POLAR_600,
                POLAR_500, POLAR_500, POLAR_400, POLAR_400, POLAR_50,
            ],
        );
        let accent = ramp(
            [
                INDIGO_50, INDIGO_50, INDIGO_50, INDIGO_100, INDIGO_100, INDIGO_200, INDIGO_300,
                INDIGO_300, INDIGO_500, INDIGO_600, INDIGO_500, INDIGO_900,
            ],
            [
                INDIGO_950, INDIGO_950, INDIGO_950, INDIGO_900, INDIGO_900, INDIGO_800, INDIGO_700,
                INDIGO_700, INDIGO_500, INDIGO_400, INDIGO_500, INDIGO_100,
            ],
        );
        let accent_contrast = token(WHITE);
        let red = StatusScale {
            bg: pick(RED_50, RED_950),
            border: pick(RED_300, RED_700),
            solid: token(RED_600),
            text: pick(RED_700, RED_400),
            contrast: token(WHITE),
        };
        let amber = StatusScale {
            bg: pick(AMBER_50, AMBER_950),
            border: pick(AMBER_300, AMBER_700),
            solid: token(AMBER_500),
            text: pick(AMBER_800, AMBER_400),
            contrast: token(AMBER_950),
        };
        let green = StatusScale {
            bg: pick(EMERALD_50, EMERALD_950),
            border: pick(EMERALD_300, EMERALD_700),
            solid: pick(EMERALD_500, EMERALD_600),
            text: pick(EMERALD_700, EMERALD_400),
            contrast: token(EMERALD_950),
        };
        let link = pick(SKY_700, SKY_400);
        let black = token(BLACK);
        let white = token(WHITE);
        let banner = |scale: StatusScale| BannerColors {
            bg: scale.bg,
            border: scale.border,
            text: scale.text,
        };
        let text_faint = pick(SLATE_FAINT, POLAR_400);
        let ansi = if dark {
            [
                POLAR_700,
                RED_400,
                EMERALD_400,
                AMBER_400,
                BLUE_400,
                PURPLE_400,
                CYAN_400,
                POLAR_100,
                POLAR_500,
                RED_300,
                EMERALD_300,
                AMBER_300,
                BLUE_300,
                PURPLE_300,
                CYAN_300,
                WHITE,
            ]
        } else {
            [
                GRAY_900,
                RED_600,
                EMERALD_600,
                AMBER_600,
                BLUE_600,
                PURPLE_600,
                CYAN_600,
                GRAY_200,
                GRAY_500,
                RED_700,
                EMERALD_700,
                AMBER_700,
                BLUE_700,
                PURPLE_700,
                CYAN_700,
                GRAY_50,
            ]
        };
        Self {
            mode,
            contrast: Contrast::Standard,
            gray,
            accent,
            accent_contrast,
            red,
            amber,
            green,
            link,
            link_gradient: if dark {
                [
                    Oklch::new(0.68, 0.155, 262.0),
                    Oklch::new(0.91, 0.065, 244.0),
                ]
            } else {
                [
                    Oklch::new(0.37, 0.16, 262.0),
                    Oklch::new(0.55, 0.145, 250.0),
                ]
            },
            black,
            white,
            scrim: black.with_alpha(0.7).resolved(),
            shadow: black.with_alpha(0.06).resolved(),
            palette: CHART.map(token),
            claude: token(CLAUDE_CLAY),
            antigravity: token(ANTIGRAVITY_BLUE),
            ansi: AnsiColors(ansi.map(token)),
            frame: pick(GRAY_100, POLAR_950),
            background: pick(PANEL, POLAR_900),
            surface: pick(under_panel(GRAY_50), POLAR_800),
            raised: pick(under_panel(GRAY_100), POLAR_800),
            hover: pick(under_panel(GRAY_200), POLAR_700),
            selected: pick(under_panel(GRAY_100), POLAR_700),
            pressed: pick(under_panel(GRAY_200), POLAR_600),
            line: pick(under_panel(GRAY_200), POLAR_700),
            line_strong: pick(under_panel(GRAY_300), POLAR_600),
            text: pick(BLACK, WHITE),
            text_muted: pick(SLATE_MUTED, POLAR_300),
            text_faint,
            ring: token(BLUE_500),
            text_selection: pick(BLUE_100, BLUE_900),
            primary: pick(BLACK, WHITE),
            primary_hover: pick(POLAR_600, POLAR_50),
            primary_text: pick(WHITE, BLACK),
            action_top: token(BLUE_500),
            action_bottom: token(BLUE_700),
            action_hover_top: token(BLUE_400),
            action_hover_bottom: token(BLUE_600),
            action_text: token(WHITE),
            destructive: red.solid,
            destructive_hover: token(RED_700),
            destructive_text: red.text,
            destructive_contrast: red.contrast,
            banner_info: BannerColors {
                bg: pick(INDIGO_50, INDIGO_950),
                border: pick(INDIGO_300, INDIGO_700),
                text: pick(INDIGO_600, INDIGO_400),
            },
            banner_warning: banner(amber),
            banner_success: banner(green),
            banner_error: banner(red),
            favourite: amber.text,
            unread: pick(SYSTEM_BLUE, SYSTEM_BLUE_DARK),
            needs_answer: pick(PINK_600, PINK_400),
            question_tint: pick(INDIGO_50, INDIGO_950),
            mention_skill: link,
            mention_connector: pick(GRAY_500, POLAR_300),
            mention_command: amber.text,
            syntax: SyntaxColors {
                comment: pick((0.56511, 0.01888, 250.968), (0.66247, 0.01814, 250.922)),
                string: pick((0.32103, 0.10845, 259.113), (0.85599, 0.07683, 244.093)),
                number: pick((0.45095, 0.16414, 258.179), (0.78565, 0.11535, 246.660)),
                keyword: pick((0.55175, 0.20512, 24.525), (0.73450, 0.16261, 25.784)),
                r#type: pick((0.46567, 0.13706, 43.346), (0.79915, 0.14119, 60.101)),
                function: pick((0.56307, 0.20689, 294.969), (0.80051, 0.12745, 305.856)),
            },
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypographyTokens {
    pub fonts: FontSet,
    pub sans: FontRole,
    pub mono: FontRole,
    pub heading: FontRole,
    pub tracking_em: f32,
    pub control_text: Pixels,
    pub editor_text_desktop: Pixels,
    pub label_text: Pixels,
    pub scale: f32,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FontSet {
    #[default]
    Spline,
    System,
    Artisan,
}

impl FontSet {
    #[must_use]
    pub(crate) const fn chosen(fonts: editor_core::Fonts) -> Self {
        match fonts {
            editor_core::Fonts::Spline => Self::Spline,
            editor_core::Fonts::System => Self::System,
            editor_core::Fonts::Artisan => Self::Artisan,
        }
    }

    const fn sans(self) -> &'static str {
        match self {
            Self::Spline => "Spline Sans",
            Self::Artisan => "Artisan Neo",
            Self::System if cfg!(target_arch = "wasm32") => "Spline Sans",
            Self::System if cfg!(target_os = "windows") => "Segoe UI Variable",
            Self::System => ".SystemUIFont",
        }
    }

    const fn mono(self) -> &'static str {
        match self {
            Self::Spline => "Spline Sans Mono",
            Self::Artisan => "Artisan Neo Mono",
            Self::System if cfg!(target_arch = "wasm32") => "Spline Sans Mono",
            Self::System if cfg!(target_os = "windows") => "Cascadia Mono",
            Self::System if cfg!(target_vendor = "apple") => "Menlo",
            Self::System => "DejaVu Sans Mono",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontRole {
    pub family: &'static str,
}
#[derive(Debug)]
pub struct ProseTypography;
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::struct_field_names,
    reason = "every field is a pixel measure and the suffix names the unit, as across the theme"
)]
pub struct ProseHeading {
    pub(crate) size_px: f32,
    pub(crate) line_px: f32,
    pub(crate) margin_top_px: f32,
    pub(crate) margin_bottom_px: f32,
}

impl ProseTypography {
    pub(crate) const BODY_SIZE_PX: f32 = 16.0;
    pub(crate) const BODY_LINE_PX: f32 = 28.0;
    pub(crate) const BODY_WEIGHT: FontWeight = FontWeight::NORMAL;
    const TRACKING_EM: f32 = -0.04;
    pub(crate) const HEADING_WEIGHT: FontWeight = FontWeight(630);
    pub const STRONG_WEIGHT: FontWeight = FontWeight(600);
    pub(crate) const LINK_WEIGHT: FontWeight = FontWeight::MEDIUM;
    pub(crate) const CODE_SIZE_PX: f32 = 14.0;
    pub(crate) const CODE_LINE_PX: f32 = 24.0;
    pub(crate) const PARAGRAPH_MARGIN_PX: f32 = 20.0;
    pub(crate) const FENCE_MARGIN_PX: f32 = 24.0;
    pub(crate) const LIST_MARGIN_PX: f32 = 20.0;
    pub(crate) const LIST_INDENT_PX: f32 = 26.0;
    pub(crate) const QUOTE_INDENT_PX: f32 = 12.0;
    pub(crate) const QUOTE_BAR_PX: f32 = 1.0;
    pub(crate) const QUOTE_BAR_INSET_PX: f32 = 5.0;
    pub(crate) const ITEM_GAP_PX: f32 = 8.0;
    pub(crate) const ITEM_PARAGRAPH_MARGIN_PX: f32 = 12.0;
    pub(crate) const NESTED_LIST_MARGIN_PX: f32 = 12.0;
    pub(crate) const TABLE_SIZE_PX: f32 = 14.0;
    pub(crate) const TABLE_LINE_PX: f32 = 24.0;
    pub(crate) const TABLE_MARGIN_PX: f32 = 28.0;
    pub(crate) const TABLE_CELL_PAD_PX: f32 = 8.0;
    #[must_use]
    pub(crate) const fn heading(level: u8) -> ProseHeading {
        match level {
            1 => ProseHeading {
                size_px: 30.0,
                line_px: 37.5,
                margin_top_px: 0.0,
                margin_bottom_px: 80.0 / 3.0,
            },
            2 => ProseHeading {
                size_px: 24.0,
                line_px: 30.0,
                margin_top_px: 48.0,
                margin_bottom_px: 24.0,
            },
            3 => ProseHeading {
                size_px: 20.0,
                line_px: 27.5,
                margin_top_px: 32.0,
                margin_bottom_px: 12.0,
            },
            _ => ProseHeading {
                size_px: 18.0,
                line_px: 24.75,
                margin_top_px: 27.0,
                margin_bottom_px: 9.0,
            },
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpacingTokens;

impl SpacingTokens {
    const BASE_PX: f32 = 4.0;
    #[must_use]
    pub(crate) fn steps(count: f32) -> Pixels {
        px(Self::BASE_PX * count)
    }
}
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RadiusStep {
    X3s,
    X2s,
    X2sMid,
    Xs,
    Sm,
    Md,
    Lg,
    LgMid,
    Xl,
    XlMid,
    X2l,
    X2lMid,
    X3l,
    X4l,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RadiusTokens;

impl RadiusTokens {
    #[must_use]
    pub(crate) const fn value(step: RadiusStep) -> Pixels {
        match step {
            RadiusStep::X3s => px(1.0),
            RadiusStep::X2s => px(2.0),
            RadiusStep::X2sMid => px(3.0),
            RadiusStep::Xs => px(4.0),
            RadiusStep::Sm => px(6.0),
            RadiusStep::Md => px(8.0),
            RadiusStep::Lg => px(10.0),
            RadiusStep::LgMid => px(12.0),
            RadiusStep::Xl => px(14.0),
            RadiusStep::XlMid => px(16.0),
            RadiusStep::X2l => px(18.0),
            RadiusStep::X2lMid => px(20.0),
            RadiusStep::X3l => px(22.0),
            RadiusStep::X4l => px(26.0),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    pub(crate) color: Oklch,
    pub(crate) offset_x: Pixels,
    pub(crate) offset_y: Pixels,
    pub(crate) blur_radius: Pixels,
    pub(crate) spread_radius: Pixels,
}

impl From<ShadowLayer> for aqua::ShadowLayer {
    fn from(layer: ShadowLayer) -> Self {
        Self {
            dx: layer.offset_x,
            dy: layer.offset_y,
            blur: layer.blur_radius,
            spread: layer.spread_radius,
            inset: false,
            color: layer.color.to_paint(),
        }
    }
}

impl From<ShadowLayer> for aqua_ui::style::HslaShadowLayer {
    fn from(layer: ShadowLayer) -> Self {
        Self {
            dx: layer.offset_x,
            dy: layer.offset_y,
            blur: layer.blur_radius,
            spread: layer.spread_radius,
            inset: false,
            color: layer.color.to_reference_paint(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElevationTokens {
    hairline: ShadowLayer,
    raised: [ShadowLayer; 3],
    floating: [ShadowLayer; 2],
    overlay: [ShadowLayer; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cast {
    pub(crate) dy: f32,
    pub(crate) blur: f32,
    pub(crate) spread: f32,
    pub(crate) alpha: f32,
}

impl Cast {
    pub(crate) const KEY: [Self; 2] = [
        Self::new(1.5, 3.5, -1.0, 0.06),
        Self::new(4.0, 9.0, -1.0, 0.06),
    ];
    pub(crate) const REST: [Self; 2] = [
        Self::new(1.5, 4.0, -1.0, 0.05),
        Self::new(5.0, 12.0, -2.0, 0.06),
    ];
    const FLOAT: [Self; 2] = [
        Self::new(2.0, 5.0, -1.0, 0.05),
        Self::new(8.0, 20.0, -4.0, 0.07),
    ];
    pub(crate) const OVERLAY: [Self; 2] = [
        Self::new(2.0, 6.0, -1.0, 0.05),
        Self::new(14.0, 32.0, -6.0, 0.08),
    ];
    pub(crate) const STACK: [Self; 2] = [
        Self::new(3.0, 7.0, -1.0, 0.22),
        Self::new(9.0, 18.0, -3.0, 0.16),
    ];
    pub(crate) const PRESS: [Self; 2] = [
        Self::new(1.0, 2.5, -0.5, 0.10),
        Self::new(3.0, 6.0, -1.0, 0.08),
    ];
    pub(crate) const LIFT: [Self; 2] = [
        Self::new(1.0, 2.5, -0.5, 0.10),
        Self::new(4.0, 10.0, -2.0, 0.12),
    ];

    const DARK_WEIGHT: f32 = 1.7;
    const ALPHA_CAP: f32 = 0.6;

    #[must_use]
    const fn new(dy: f32, blur: f32, spread: f32, alpha: f32) -> Self {
        Self {
            dy,
            blur,
            spread,
            alpha,
        }
    }

    #[must_use]
    pub(crate) fn alpha_in(self, mode: ThemeMode) -> f32 {
        match mode {
            ThemeMode::Light => self.alpha,
            ThemeMode::Dark => (self.alpha * Self::DARK_WEIGHT).min(Self::ALPHA_CAP),
        }
    }
}

impl ElevationTokens {
    #[must_use]
    pub(crate) const fn drops(&self, elevation: Elevation) -> &[ShadowLayer] {
        match elevation {
            Elevation::Raised => &self.raised,
            Elevation::Floating => &self.floating,
            Elevation::Overlay => &self.overlay,
        }
    }
    fn build(mode: ThemeMode, colors: &ColorTokens) -> Self {
        let shadow = |color: Oklch, strength: f32, oy: f32, blur: f32, spread: f32| ShadowLayer {
            color: color.with_alpha(strength).resolved(),
            offset_x: px(0.0),
            offset_y: px(oy),
            blur_radius: px(blur),
            spread_radius: px(spread),
        };
        let edge = match mode {
            ThemeMode::Light => 0.07,
            ThemeMode::Dark => 0.10,
        };
        let cast = |cast: Cast| {
            shadow(
                colors.black,
                cast.alpha_in(mode),
                cast.dy,
                cast.blur,
                cast.spread,
            )
        };
        let [rest_contact, rest_ambient] = Cast::REST.map(cast);
        Self {
            hairline: shadow(colors.gray.step(12), edge, 0.0, 0.0, 0.5),
            raised: [
                shadow(colors.white, 0.08, -0.5, 0.0, 0.0),
                rest_contact,
                rest_ambient,
            ],
            floating: Cast::FLOAT.map(cast),
            overlay: Cast::OVERLAY.map(cast),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Elevation {
    Raised,
    Floating,
    Overlay,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DensityTokens {
    pub(crate) control_default: Pixels,
    pub(crate) command_list_max_height: Pixels,
    pub(crate) control_sm: Pixels,
    pub(crate) badge_height: Pixels,
    pub(crate) card_padding_compact: Pixels,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InteractionTokens {
    pub focus_ring_width: Pixels,
    pub motion: Motion,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArtisanTheme {
    pub colors: ColorTokens,
    pub typography: TypographyTokens,
    pub spacing: SpacingTokens,
    pub radius: RadiusTokens,
    pub elevation: ElevationTokens,
    pub density: DensityTokens,
    pub interaction: InteractionTokens,
    pub form: crate::ui::form::Form,
}

impl aqua::theme::Theme for ArtisanTheme {
    fn appearance(&self) -> aqua::Appearance {
        match self.colors.mode {
            ThemeMode::Light => aqua::Appearance::Light,
            ThemeMode::Dark => aqua::Appearance::Dark,
        }
    }
}

impl TypographyTokens {
    #[must_use]
    pub const fn new(fonts: FontSet) -> Self {
        Self {
            fonts,
            sans: FontRole {
                family: fonts.sans(),
            },
            mono: FontRole {
                family: fonts.mono(),
            },
            heading: FontRole {
                family: fonts.sans(),
            },
            tracking_em: match fonts {
                FontSet::Spline => ProseTypography::TRACKING_EM,
                FontSet::System | FontSet::Artisan => 0.0,
            },
            control_text: px(14.0),
            editor_text_desktop: px(14.0),
            label_text: px(12.0),
            scale: 1.0,
        }
    }

    #[must_use]
    pub(crate) fn scaled(self, scale: f32) -> Self {
        Self {
            control_text: px(14.0 * scale),
            editor_text_desktop: px(14.0 * scale),
            label_text: px(12.0 * scale),
            scale,
            ..self
        }
    }

    #[must_use]
    pub(crate) fn size(&self, px: f32) -> f32 {
        px * self.scale
    }
}
impl ArtisanTheme {
    #[must_use]
    pub fn resolved() -> Self {
        *Self::for_mode(ThemeMode::Dark)
    }
    #[must_use]
    pub fn for_mode(mode: ThemeMode) -> &'static Self {
        Self::for_mode_and_contrast(mode, Contrast::Standard)
    }

    #[must_use]
    pub fn for_mode_and_contrast(mode: ThemeMode, contrast: Contrast) -> &'static Self {
        static LIGHT: OnceLock<ArtisanTheme> = OnceLock::new();
        static DARK: OnceLock<ArtisanTheme> = OnceLock::new();
        static LIGHT_HIGH: OnceLock<ArtisanTheme> = OnceLock::new();
        static DARK_HIGH: OnceLock<ArtisanTheme> = OnceLock::new();
        let slot = match (mode, contrast) {
            (ThemeMode::Light, Contrast::Standard) => &LIGHT,
            (ThemeMode::Dark, Contrast::Standard) => &DARK,
            (ThemeMode::Light, Contrast::High) => &LIGHT_HIGH,
            (ThemeMode::Dark, Contrast::High) => &DARK_HIGH,
        };
        slot.get_or_init(|| Self::build(mode, contrast))
    }

    #[must_use]
    pub(crate) const fn reduced_motion(&self) -> bool {
        matches!(self.interaction.motion, Motion::Reduced)
    }

    fn build(mode: ThemeMode, contrast: Contrast) -> Self {
        let colors = ColorTokens::build(mode, contrast);
        Self {
            colors,
            typography: TypographyTokens::new(FontSet::Spline),
            spacing: SpacingTokens,
            radius: RadiusTokens,
            elevation: ElevationTokens::build(mode, &colors),
            density: DensityTokens {
                control_default: px(36.0),
                command_list_max_height: px(288.0),
                control_sm: px(32.0),
                badge_height: px(20.0),
                card_padding_compact: px(16.0),
            },
            interaction: InteractionTokens {
                focus_ring_width: px(3.0),
                motion: Motion::Full,
            },
            form: crate::ui::form::Form::default(),
        }
    }
}
