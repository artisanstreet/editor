use super::exchange::Host;
use serde::{Deserialize, Serialize, de::IgnoredAny};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Wire")]
pub enum Place {
    #[default]
    Unreported,
    Here(Host),
    OnWindows {
        computer: String,
    },
    Newer,
}

impl Place {
    #[must_use]
    pub const fn unreported(&self) -> bool {
        matches!(self, Self::Unreported)
    }
}

#[derive(Deserialize)]
enum Known {
    Unreported,
    Here(Host),
    OnWindows { computer: String },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Wire {
    Known(Known),
    Newer(IgnoredAny),
}

impl From<Wire> for Place {
    fn from(wire: Wire) -> Self {
        match wire {
            Wire::Known(Known::Unreported) => Self::Unreported,
            Wire::Known(Known::Here(host)) => Self::Here(host),
            Wire::Known(Known::OnWindows { computer }) => Self::OnWindows { computer },
            Wire::Newer(IgnoredAny) => Self::Newer,
        }
    }
}
