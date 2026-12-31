const MARKER: &str = "[[artisan:final]]";
const CODE_INDENT: usize = 4;
const FENCE: usize = 3;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Piece {
    Words(String),
    Marker,
}

#[derive(Debug, Default)]
pub(super) struct Scanner {
    line: String,
    released: usize,
    place: Place,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Place {
    #[default]
    Prose,
    AfterMarker,
    Code {
        mark: char,
        length: usize,
    },
}

impl Scanner {
    pub(super) fn push(&mut self, chunk: &str) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut words = String::new();
        for character in chunk.chars() {
            if self.place == Place::AfterMarker {
                if character.is_whitespace() {
                    continue;
                }
                self.place = Place::Prose;
            }
            self.line.push(character);
            if self.released == 0 && self.place == Place::Prose {
                let opening = self.line.trim_start();
                if self.line.len() - opening.len() < CODE_INDENT {
                    if opening == MARKER {
                        if !words.is_empty() {
                            pieces.push(Piece::Words(std::mem::take(&mut words)));
                        }
                        pieces.push(Piece::Marker);
                        self.line.clear();
                        self.place = Place::AfterMarker;
                        continue;
                    }
                    if character != '\n' && MARKER.starts_with(opening) {
                        continue;
                    }
                }
            }
            words.push_str(self.unreleased());
            self.released = self.line.len();
            if character == '\n' {
                self.place = self.place.after(&self.line);
                self.line.clear();
                self.released = 0;
            }
        }
        if !words.is_empty() {
            pieces.push(Piece::Words(words));
        }
        pieces
    }

    fn unreleased(&self) -> &str {
        self.line.split_at(self.released).1
    }
}

impl Place {
    fn after(self, line: &str) -> Self {
        let line = line.trim();
        let Some(mark) = line.chars().next().filter(|mark| matches!(mark, '`' | '~')) else {
            return self;
        };
        let rest = line.trim_start_matches(mark);
        let run = line.len() - rest.len();
        match self {
            Self::Code { mark: open, length } if open == mark && run >= length => {
                if rest.is_empty() { Self::Prose } else { self }
            }
            Self::Prose if run >= FENCE && !(mark == '`' && rest.contains('`')) => {
                Self::Code { mark, length: run }
            }
            Self::Code { .. } | Self::Prose | Self::AfterMarker => self,
        }
    }
}

pub(super) fn split(text: &str) -> Option<(String, String)> {
    if !text.contains(MARKER) {
        return None;
    }
    let mut scanner = Scanner::default();
    let mut notes = String::new();
    let mut reply: Option<String> = None;
    let mut pieces = scanner.push(text);
    pieces.push(Piece::Words(scanner.unreleased().to_owned()));
    for piece in pieces {
        match (piece, &mut reply) {
            (Piece::Words(words), Some(reply)) => reply.push_str(&words),
            (Piece::Words(words), None) => notes.push_str(&words),
            (Piece::Marker, Some(_)) => {}
            (Piece::Marker, None) => reply = Some(String::new()),
        }
    }
    reply.map(|reply| (notes, reply))
}

pub(crate) fn without_marker(text: &str) -> String {
    match split(text) {
        None => text.to_owned(),
        Some((notes, reply)) if notes.trim().is_empty() => reply,
        Some((notes, reply)) if reply.trim().is_empty() => notes.trim_end().to_owned(),
        Some((notes, reply)) => format!("{}\n\n{reply}", notes.trim_end()),
    }
}
