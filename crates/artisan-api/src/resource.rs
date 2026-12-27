use serde::{Deserialize, Serialize};

pub const RESOURCE_RANGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceVersion {
    pub size: u64,
    pub revision: u64,
}

#[derive(Serialize, Deserialize)]
pub struct ResourceRange {
    pub version: ResourceVersion,
    pub start: u64,
    #[serde(with = "payload")]
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for ResourceRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResourceRange")
            .field("version", &self.version)
            .field("start", &self.start)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

mod payload {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use serde::{Deserialize, Deserializer, Serializer};
    use std::borrow::Cow;

    #[derive(Deserialize)]
    #[serde(transparent)]
    struct Encoded<'a>(#[serde(borrow)] Cow<'a, str>);

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&base64::display::Base64Display::new(
            bytes,
            &URL_SAFE_NO_PAD,
        ))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        let Encoded(encoded) = Encoded::deserialize(deserializer)?;
        URL_SAFE_NO_PAD
            .decode(encoded.as_bytes())
            .map_err(serde::de::Error::custom)
    }
}
