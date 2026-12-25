use skrifa::{
    FontRef, GlyphId, MetadataProvider as _,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};
use zeno::{Command, Mask, Vector};

const REGULAR: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../editor-assets/fonts/spline-sans-400.ttf"
));
const STRONG: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../editor-assets/fonts/spline-sans-600.ttf"
));

type Color = [u8; 3];
const SURFACE: Color = [0x1c, 0x1c, 0x1f];
const EDGE: Color = [0x3a, 0x3a, 0x40];
const TITLE: Color = [0xf4, 0xf4, 0xf5];
const BODY: Color = [0xb4, 0xb4, 0xbb];
const QUIET: Color = [0x2e, 0x2e, 0x33];
const QUIET_LIT: Color = [0x3d, 0x3d, 0x44];
const PRIMARY: Color = [0xf4, 0xf4, 0xf5];
const PRIMARY_LIT: Color = [0xff, 0xff, 0xff];
const ON_PRIMARY: Color = [0x18, 0x18, 0x1b];
const LIVE: Color = [0xef, 0x44, 0x44];

const MARGIN: f32 = 20.0;
const PROMPT_WIDTH: u32 = 400;
const LINE: f32 = 20.0;
const BUTTON_HEIGHT: f32 = 36.0;
const BUTTON_WIDTH: f32 = 112.0;
const PILL_HEIGHT: u32 = 44;
const STOP_WIDTH: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Allow,
    Decline,
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Card {
    Prompt { name: String },
    Sharing { viewers: usize },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Area {
    fn holds(self, x: f32, y: f32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Painting {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Copy)]
enum Weight {
    Regular,
    Strong,
}

struct Face {
    font: FontRef<'static>,
    size: Size,
}

impl Face {
    fn new(weight: Weight, line: f32) -> Self {
        let bytes = match weight {
            Weight::Regular => REGULAR,
            Weight::Strong => STRONG,
        };
        let font = FontRef::new(bytes).expect("invariant: the bundled font is valid");
        let whole = font.metrics(Size::unscaled(), LocationRef::default());
        let em = f32::from(whole.units_per_em) / (whole.ascent - whole.descent);
        Self {
            font,
            size: Size::new(line * em),
        }
    }

    fn glyph(&self, letter: char) -> GlyphId {
        self.font.charmap().map(letter).unwrap_or_default()
    }

    fn advance(&self, glyph: GlyphId) -> f32 {
        self.font
            .glyph_metrics(self.size, LocationRef::default())
            .advance_width(glyph)
            .unwrap_or_default()
    }

    fn outline(&self, glyph: GlyphId, origin: Vector) -> Vec<Command> {
        let mut trace = Trace {
            origin,
            path: Vec::new(),
        };
        if let Some(outline) = self.font.outline_glyphs().get(glyph) {
            outline
                .draw(
                    DrawSettings::unhinted(self.size, LocationRef::default()),
                    &mut trace,
                )
                .expect("invariant: the bundled font holds whole outlines");
        }
        trace.path
    }
}

struct Trace {
    origin: Vector,
    path: Vec<Command>,
}

impl Trace {
    fn place(&self, x: f32, y: f32) -> Vector {
        Vector::new(self.origin.x + x, self.origin.y - y)
    }
}

impl OutlinePen for Trace {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.push(Command::MoveTo(self.place(x, y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.path.push(Command::LineTo(self.place(x, y)));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.path
            .push(Command::QuadTo(self.place(cx0, cy0), self.place(x, y)));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.path.push(Command::CurveTo(
            self.place(cx0, cy0),
            self.place(cx1, cy1),
            self.place(x, y),
        ));
    }

    fn close(&mut self) {
        self.path.push(Command::Close);
    }
}

fn width(text: &str, weight: Weight, size: f32) -> f32 {
    let face = Face::new(weight, size);
    text.chars()
        .map(|letter| face.advance(face.glyph(letter)))
        .sum()
}

fn shorten(text: &str, weight: Weight, size: f32, room: f32) -> String {
    if width(text, weight, size) <= room {
        return text.to_owned();
    }
    let mut kept = String::new();
    for letter in text.chars() {
        kept.push(letter);
        if width(&kept, weight, size) + width("…", weight, size) > room {
            kept.pop();
            break;
        }
    }
    kept.push('…');
    kept
}

fn wrap(text: &str, size: f32, room: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let word = shorten(word, Weight::Regular, size, room);
        match lines.last_mut() {
            Some(line) if width(&format!("{line} {word}"), Weight::Regular, size) <= room => {
                line.push(' ');
                line.push_str(&word);
            }
            Some(_) | None => lines.push(word),
        }
    }
    lines
}

impl Card {
    fn body(name: &str) -> Vec<String> {
        #[expect(
            clippy::cast_precision_loss,
            reason = "the width of a window is far below the precision of f32"
        )]
        let room = 2.0f32.mul_add(-MARGIN, PROMPT_WIDTH as f32);
        let name = shorten(name, Weight::Regular, 14.0, room);
        wrap(
            &format!("{name} wants to see this screen and use its mouse, keyboard and clipboard."),
            14.0,
            room,
        )
    }

    fn label(viewers: usize) -> String {
        if viewers == 1 {
            "1 viewer sees this screen".to_owned()
        } else {
            format!("{viewers} viewers see this screen")
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "window sizes are small and positive"
    )]
    pub(crate) fn size(&self) -> (u32, u32) {
        match self {
            Self::Prompt { name } => {
                let lines = Self::body(name).len() as f32;
                (
                    PROMPT_WIDTH,
                    lines
                        .mul_add(LINE, 48.0 + 20.0 + BUTTON_HEIGHT + MARGIN)
                        .ceil() as u32,
                )
            }
            Self::Sharing { viewers } => (
                (16.0
                    + 18.0
                    + width(&Self::label(*viewers), Weight::Regular, 14.0)
                    + 14.0
                    + STOP_WIDTH
                    + 6.0)
                    .ceil() as u32,
                PILL_HEIGHT,
            ),
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "window sizes are far below the precision of f32"
    )]
    fn buttons(&self) -> Vec<(Choice, Area)> {
        let (wide, tall) = self.size();
        let (wide, tall) = (wide as f32, tall as f32);
        match self {
            Self::Prompt { .. } => {
                let y = tall - MARGIN - BUTTON_HEIGHT;
                let allow = Area {
                    x: wide - MARGIN - BUTTON_WIDTH,
                    y,
                    width: BUTTON_WIDTH,
                    height: BUTTON_HEIGHT,
                };
                let decline = Area {
                    x: allow.x - 8.0 - BUTTON_WIDTH,
                    ..allow
                };
                vec![(Choice::Decline, decline), (Choice::Allow, allow)]
            }
            Self::Sharing { .. } => vec![(
                Choice::Stop,
                Area {
                    x: wide - 6.0 - STOP_WIDTH,
                    y: 6.0,
                    width: STOP_WIDTH,
                    height: tall - 12.0,
                },
            )],
        }
    }

    pub(crate) fn hit(&self, x: f32, y: f32) -> Option<Choice> {
        self.buttons()
            .into_iter()
            .find(|(_, area)| area.holds(x, y))
            .map(|(choice, _)| choice)
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "window sizes are far below the precision of f32"
    )]
    pub(crate) fn paint(&self, lit: Option<Choice>, scale: u32) -> Painting {
        let (wide, tall) = self.size();
        let mut canvas = Canvas::new(wide * scale, tall * scale, scale as f32);
        let whole = Area {
            x: 0.0,
            y: 0.0,
            width: wide as f32,
            height: tall as f32,
        };
        let radius = match self {
            Self::Prompt { .. } => 14.0,
            Self::Sharing { .. } => whole.height / 2.0,
        };
        canvas.fill(whole, radius, EDGE);
        canvas.fill(
            Area {
                x: 1.0,
                y: 1.0,
                width: whole.width - 2.0,
                height: whole.height - 2.0,
            },
            radius - 1.0,
            SURFACE,
        );
        match self {
            Self::Prompt { name } => {
                canvas.write(
                    "Share this computer?",
                    MARGIN,
                    36.0,
                    Weight::Strong,
                    16.0,
                    TITLE,
                );
                for (index, line) in Self::body(name).iter().enumerate() {
                    let y = (index as f32).mul_add(LINE, 62.0);
                    canvas.write(line, MARGIN, y, Weight::Regular, 14.0, BODY);
                }
            }
            Self::Sharing { viewers } => {
                let middle = whole.height / 2.0;
                canvas.fill(
                    Area {
                        x: 16.0,
                        y: middle - 4.0,
                        width: 8.0,
                        height: 8.0,
                    },
                    4.0,
                    LIVE,
                );
                canvas.write(
                    &Self::label(*viewers),
                    34.0,
                    middle + 5.0,
                    Weight::Regular,
                    14.0,
                    TITLE,
                );
            }
        }
        for (choice, area) in self.buttons() {
            let bright = lit == Some(choice);
            let (text, fill, ink) = match (choice, bright) {
                (Choice::Allow, false) => ("Allow", PRIMARY, ON_PRIMARY),
                (Choice::Allow, true) => ("Allow", PRIMARY_LIT, ON_PRIMARY),
                (Choice::Decline, false) => ("Decline", QUIET, TITLE),
                (Choice::Decline, true) => ("Decline", QUIET_LIT, TITLE),
                (Choice::Stop, false) => ("Stop", QUIET, TITLE),
                (Choice::Stop, true) => ("Stop", QUIET_LIT, TITLE),
            };
            let corner = match choice {
                Choice::Allow | Choice::Decline => 8.0,
                Choice::Stop => area.height / 2.0,
            };
            canvas.fill(area, corner, fill);
            let start = (area.width - width(text, Weight::Strong, 14.0)).mul_add(0.5, area.x);
            let base = area.height.mul_add(0.5, area.y) + 5.0;
            canvas.write(text, start, base, Weight::Strong, 14.0, ink);
        }
        canvas.painting
    }
}

struct Canvas {
    painting: Painting,
    scale: f32,
}

impl Canvas {
    fn new(width: u32, height: u32, scale: f32) -> Self {
        Self {
            painting: Painting {
                width,
                height,
                bgra: vec![0; width as usize * height as usize * 4],
            },
            scale,
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a blended channel stays between 0 and 255"
    )]
    fn blend(&mut self, x: u32, y: u32, color: Color, coverage: f32) {
        if x >= self.painting.width || y >= self.painting.height || coverage <= 0.0 {
            return;
        }
        let coverage = coverage.min(1.0);
        let start = (y as usize * self.painting.width as usize + x as usize) * 4;
        let [red, green, blue] = color;
        for (channel, value) in self.painting.bgra[start..start + 4]
            .iter_mut()
            .zip([blue, green, red, 0xff])
        {
            *channel = f32::from(*channel)
                .mul_add(1.0 - coverage, f32::from(value) * coverage)
                .round() as u8;
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "pixels of a small window"
    )]
    fn fill(&mut self, area: Area, radius: f32, color: Color) {
        let scale = self.scale;
        let (half_width, half_height) = (area.width * scale / 2.0, area.height * scale / 2.0);
        let (middle_x, middle_y) = (
            area.x.mul_add(scale, half_width),
            area.y.mul_add(scale, half_height),
        );
        let radius = radius * scale;
        for y in (area.y * scale) as u32..((area.y + area.height) * scale).ceil() as u32 {
            for x in (area.x * scale) as u32..((area.x + area.width) * scale).ceil() as u32 {
                let across = (x as f32 + 0.5 - middle_x).abs() - half_width + radius;
                let down = (y as f32 + 0.5 - middle_y).abs() - half_height + radius;
                let outside = across.max(0.0).hypot(down.max(0.0)) + across.max(down).min(0.0);
                self.blend(x, y, color, 0.5 - (outside - radius));
            }
        }
    }

    fn write(&mut self, text: &str, x: f32, base: f32, weight: Weight, size: f32, color: Color) {
        let face = Face::new(weight, size * self.scale);
        let mut pen = x * self.scale;
        for letter in text.chars() {
            let glyph = face.glyph(letter);
            let path = face.outline(glyph, Vector::new(pen, base * self.scale));
            pen += face.advance(glyph);
            if path.is_empty() {
                continue;
            }
            let (coverage, place) = Mask::new(&path).render();
            for (row, y) in coverage.chunks_exact(place.width as usize).zip(place.top..) {
                for (covered, x) in row.iter().zip(place.left..) {
                    if let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) {
                        self.blend(x, y, color, f32::from(*covered) / 255.0);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/compositor/paint.rs"]
mod tests;
