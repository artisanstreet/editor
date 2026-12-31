use serde::{Deserialize, Serialize};

const ML_DSA_PIN: &str = "ml-dsa-65:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ForgePin {
    Classical(String),
    MlDsa(String),
}

impl ForgePin {
    #[must_use]
    pub fn digest(&self) -> &str {
        match self {
            Self::Classical(digest) | Self::MlDsa(digest) => digest,
        }
    }
}

impl From<String> for ForgePin {
    fn from(written: String) -> Self {
        match written.strip_prefix(ML_DSA_PIN) {
            Some(digest) => Self::MlDsa(digest.to_ascii_lowercase()),
            None => Self::Classical(written.to_ascii_lowercase()),
        }
    }
}

impl From<&str> for ForgePin {
    fn from(written: &str) -> Self {
        Self::from(written.to_owned())
    }
}

impl From<&String> for ForgePin {
    fn from(written: &String) -> Self {
        Self::from(written.to_owned())
    }
}

impl From<&Self> for ForgePin {
    fn from(pin: &Self) -> Self {
        pin.clone()
    }
}

impl From<ForgePin> for String {
    fn from(pin: ForgePin) -> Self {
        pin.to_string()
    }
}

impl std::fmt::Display for ForgePin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Classical(digest) => f.write_str(digest),
            Self::MlDsa(digest) => write!(f, "{ML_DSA_PIN}{digest}"),
        }
    }
}
