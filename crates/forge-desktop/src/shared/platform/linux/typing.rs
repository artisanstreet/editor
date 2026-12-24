use super::compositor::keyboard::{Chord, Keyboard};

#[derive(Clone, Copy)]
enum Then {
    Again,
    Letter(char),
}

struct Accent {
    dead: u32,
    alone: char,
    ending: Then,
    plain: &'static str,
    composed: &'static str,
}

const ACCENTS: [Accent; 9] = [
    Accent {
        dead: 0xfe50,
        alone: '`',
        ending: Then::Letter(' '),
        plain: "aeiounAEIOUN",
        composed: "àèìòùǹÀÈÌÒÙǸ",
    },
    Accent {
        dead: 0xfe51,
        alone: '´',
        ending: Then::Again,
        plain: "aeiouyclnrszAEIOUYCLNRSZ",
        composed: "áéíóúýćĺńŕśźÁÉÍÓÚÝĆĹŃŔŚŹ",
    },
    Accent {
        dead: 0xfe52,
        alone: '^',
        ending: Then::Letter(' '),
        plain: "aeiouycghjswzAEIOUYCGHJSWZ",
        composed: "âêîôûŷĉĝĥĵŝŵẑÂÊÎÔÛŶĈĜĤĴŜŴẐ",
    },
    Accent {
        dead: 0xfe53,
        alone: '~',
        ending: Then::Letter(' '),
        plain: "anoiuANOIU",
        composed: "ãñõĩũÃÑÕĨŨ",
    },
    Accent {
        dead: 0xfe54,
        alone: '¯',
        ending: Then::Letter(' '),
        plain: "aeiouAEIOU",
        composed: "āēīōūĀĒĪŌŪ",
    },
    Accent {
        dead: 0xfe57,
        alone: '¨',
        ending: Then::Again,
        plain: "aeiouyAEIOUY",
        composed: "äëïöüÿÄËÏÖÜŸ",
    },
    Accent {
        dead: 0xfe58,
        alone: '°',
        ending: Then::Letter(' '),
        plain: "auAU",
        composed: "åůÅŮ",
    },
    Accent {
        dead: 0xfe5a,
        alone: 'ˇ',
        ending: Then::Letter(' '),
        plain: "cdenrstzCDENRSTZ",
        composed: "čďěňřšťžČĎĚŇŘŠŤŽ",
    },
    Accent {
        dead: 0xfe5b,
        alone: '¸',
        ending: Then::Again,
        plain: "cstCST",
        composed: "çşţÇŞŢ",
    },
];

fn accented(letter: char) -> Option<(u32, Then)> {
    ACCENTS.iter().find_map(|accent| {
        if accent.alone == letter {
            return Some((accent.dead, accent.ending));
        }
        accent
            .composed
            .chars()
            .zip(accent.plain.chars())
            .find(|(composed, _)| *composed == letter)
            .map(|(_, plain)| (accent.dead, Then::Letter(plain)))
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stroke {
    Keys(Vec<Chord>),
    Missing(char),
}

pub(super) fn strokes(keyboard: &Keyboard, text: &str) -> Vec<Stroke> {
    let known = keyboard.letters();
    text.chars()
        .map(|letter| {
            if let Some(chord) = known.get(&letter) {
                return Stroke::Keys(vec![chord.clone()]);
            }
            accented(letter)
                .and_then(|(dead, then)| {
                    let dead = keyboard.symbol(dead)?;
                    let last = match then {
                        Then::Again => dead.clone(),
                        Then::Letter(plain) => known.get(&plain)?.clone(),
                    };
                    Some(vec![dead, last])
                })
                .map_or(Stroke::Missing(letter), Stroke::Keys)
        })
        .collect()
}

pub(super) fn chords(keyboard: &Keyboard, text: &str) -> Option<Vec<Chord>> {
    let mut chords = Vec::new();
    for stroke in strokes(keyboard, text) {
        match stroke {
            Stroke::Keys(keys) => chords.extend(keys),
            Stroke::Missing(_) => return None,
        }
    }
    Some(chords)
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/linux/typing.rs"]
mod tests;
