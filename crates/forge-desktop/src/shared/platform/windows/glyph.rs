pub(super) enum Masks<'a> {
    Monochrome {
        stacked: &'a [[u8; 4]],
    },
    Color {
        mask: &'a [[u8; 4]],
        color: &'a [[u8; 4]],
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Drawn(pub(super) Vec<[u8; 4]>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dot {
    Clear,
    Solid([u8; 4]),
    Inverting,
}

const CLEAR: [u8; 4] = [0; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: [u8; 4] = [255; 4];

fn dot(keeps_screen: bool, [blue, green, red, _]: [u8; 4]) -> Dot {
    match (keeps_screen, [blue, green, red] == [0; 3]) {
        (true, true) => Dot::Clear,
        (true, false) => Dot::Inverting,
        (false, _) => Dot::Solid([red, green, blue, 255]),
    }
}

fn outline(dots: &[Dot], width: usize) -> Vec<[u8; 4]> {
    let height = dots.len() / width;
    let inverts = |x: usize, y: usize| dots[y * width + x] == Dot::Inverting;
    dots.iter()
        .enumerate()
        .map(|(index, dot)| match dot {
            Dot::Solid(color) => *color,
            Dot::Inverting => BLACK,
            Dot::Clear => {
                let (x, y) = (index % width, index / width);
                let beside = (y.saturating_sub(1)..=(y + 1).min(height - 1))
                    .any(|y| (x.saturating_sub(1)..=(x + 1).min(width - 1)).any(|x| inverts(x, y)));
                if beside { WHITE } else { CLEAR }
            }
        })
        .collect()
}

pub(super) fn draw(masks: &Masks<'_>, width: u32) -> Drawn {
    let kept = |pixel: &[u8; 4]| pixel[0] != 0;
    let dots: Vec<Dot> = match masks {
        Masks::Monochrome { stacked } => {
            let (screen, invert) = stacked.split_at(stacked.len() / 2);
            screen
                .iter()
                .zip(invert)
                .map(|(screen, invert)| dot(kept(screen), *invert))
                .collect()
        }
        Masks::Color { color, .. } if color.iter().any(|pixel| pixel[3] != 0) => {
            return Drawn(
                color
                    .iter()
                    .map(|[blue, green, red, alpha]| [*red, *green, *blue, *alpha])
                    .collect(),
            );
        }
        Masks::Color { mask, color } => mask
            .iter()
            .zip(*color)
            .map(|(screen, color)| dot(kept(screen), *color))
            .collect(),
    };
    Drawn(outline(&dots, width as usize))
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/windows/glyph.rs"]
mod tests;
