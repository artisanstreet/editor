use std::fmt;

pub const MAX_MESSAGE_IMAGES: usize = 128;

const BUCKETS: [u32; 8] = [128, 256, 384, 512, 768, 1024, 1536, 2048];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Edge(u32);

impl Edge {
    pub const SMALLEST: Self = Self(BUCKETS[0]);
    const LARGEST: Self = Self(BUCKETS[BUCKETS.len() - 1]);

    #[must_use]
    pub const fn fit(pixels: u32) -> Self {
        let mut index = 0;
        while index < BUCKETS.len() {
            if BUCKETS[index] >= pixels {
                return Self(BUCKETS[index]);
            }
            index += 1;
        }
        Self::LARGEST
    }

    #[must_use]
    pub fn covering(logical: f32, scale: f32) -> Self {
        let physical = (f64::from(logical) * f64::from(scale)).ceil();
        if physical.is_nan() || physical <= 0.0 {
            Self::SMALLEST
        } else if physical >= f64::from(Self::LARGEST.0) {
            Self::LARGEST
        } else {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the value is a positive whole number below the largest bucket"
            )]
            Self::fit(physical as u32)
        }
    }

    #[must_use]
    pub const fn pixels(self) -> u32 {
        self.0
    }
}

impl fmt::Display for Edge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageSize {
    Original,
    Fit(Edge),
}

impl ImageSize {
    #[must_use]
    pub fn requested(edge: Option<u32>) -> Self {
        edge.map_or(Self::Original, |edge| Self::Fit(Edge::fit(edge)))
    }

    #[must_use]
    pub const fn edge(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::Fit(edge) => Some(edge.pixels()),
        }
    }

    #[must_use]
    pub fn covers(self, wanted: Self) -> bool {
        match (self, wanted) {
            (Self::Original, _) => true,
            (Self::Fit(_), Self::Original) => false,
            (Self::Fit(have), Self::Fit(want)) => have >= want,
        }
    }
}

impl fmt::Display for ImageSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Original => f.write_str("original"),
            Self::Fit(edge) => write!(f, "fit {edge}px"),
        }
    }
}

#[cfg(test)]
#[path = "../tests/image/unit.rs"]
mod tests;
