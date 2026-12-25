pub(crate) mod view;

use super::SizeHint;
use crate::ui::media::source::MediaSource;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ImageCompare {
    before: Side,
    after: Side,
    #[serde(flatten)]
    hint: SizeHint,
}
#[derive(Clone, Debug, Deserialize)]
struct Side {
    src: MediaSource,
    #[serde(default)]
    label: Option<String>,
}

impl Side {
    fn label_or(&self, default: &str) -> String {
        self.label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(default)
            .to_owned()
    }
}
