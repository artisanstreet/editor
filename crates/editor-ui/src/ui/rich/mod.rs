pub mod actions;
pub mod charts;
pub(crate) mod data;
mod kit;
pub(crate) mod narrative;

#[derive(Debug)]
pub(crate) enum Prepared {
    Chart(charts::Prepared),
    Callout(narrative::callout::Callout),
    Stats(data::stats::Stats),
    ImageCompare(media::image_compare::ImageCompare),
    Audio(media::audio::AudioBlock),
    Model(media::model::ModelBlock),
}

impl Prepared {
    fn resident_bytes(&self) -> usize {
        match self {
            Self::Chart(value) => value.resident_bytes(),
            Self::Callout(value) => value.resident_bytes(),
            Self::Stats(value) => value.resident_bytes(),
            Self::ImageCompare(value) => value.resident_bytes(),
            Self::Audio(value) => value.resident_bytes(),
            Self::Model(value) => value.resident_bytes(),
        }
    }
}

enum Kind {
    Chart(charts::Kind),
    Callout,
    Stats,
    ImageCompare,
    Audio,
    Model,
}

impl Kind {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "chart" => Self::Chart(charts::Kind::Chart),
            "heatmap" => Self::Chart(charts::Kind::Heatmap),
            "hierarchy" => Self::Chart(charts::Kind::Hierarchy),
            "spans" => Self::Chart(charts::Kind::Spans),
            "callout" => Self::Callout,
            "stats" => Self::Stats,
            "image-compare" => Self::ImageCompare,
            "audio" => Self::Audio,
            "model" => Self::Model,
            _ => return None,
        })
    }

    fn prepare(self, value: &serde_json::Value) -> Result<Prepared, String> {
        use serde::Deserialize;
        match self {
            Self::Chart(kind) => charts::prepare(kind, value).map(Prepared::Chart),
            Self::Callout => narrative::callout::Callout::deserialize(value)
                .map(Prepared::Callout)
                .map_err(|error| error.to_string()),
            Self::Stats => data::stats::Stats::deserialize(value)
                .map(Prepared::Stats)
                .map_err(|error| error.to_string()),
            Self::ImageCompare => media::image_compare::ImageCompare::deserialize(value)
                .map(Prepared::ImageCompare)
                .map_err(|error| error.to_string()),
            Self::Audio => media::audio::AudioBlock::deserialize(value)
                .map(Prepared::Audio)
                .map_err(|error| error.to_string()),
            Self::Model => media::model::ModelBlock::deserialize(value)
                .map(Prepared::Model)
                .map_err(|error| error.to_string()),
        }
    }
}

#[derive(Debug)]
pub(crate) enum RichFence {
    Pending { kind: String },
    Ready(Box<Envelope>),
    Invalid { note: editor_core::Problem },
}

#[derive(Debug)]
pub(crate) struct Envelope {
    pub(crate) block: Prepared,
    pub(crate) title: Option<String>,
    pub(crate) subtitle: Option<String>,
    pub(crate) caption: Option<String>,
}

impl RichFence {
    pub(crate) fn resident_bytes(&self) -> usize {
        match self {
            Self::Pending { kind } => kind.capacity(),
            Self::Invalid { note } => editor_core::ResidentBytes::resident_bytes(note),
            Self::Ready(envelope) => {
                envelope.block.resident_bytes()
                    + envelope.title.as_ref().map_or(0, String::capacity)
                    + envelope.subtitle.as_ref().map_or(0, String::capacity)
                    + envelope.caption.as_ref().map_or(0, String::capacity)
            }
        }
    }
}

pub(crate) fn prepare(language: Option<&str>, source: &str, closed: bool) -> Option<RichFence> {
    let kind = language?.strip_prefix("artisan-")?;
    let block = Kind::parse(kind)?;
    if !closed {
        return Some(RichFence::Pending {
            kind: kind.replace('-', " "),
        });
    }
    let parsed = if source.len() > crate::ui::markdown::MAX_MARKDOWN_SOURCE_BYTES {
        Err(format!(
            "the spec is larger than {} KiB",
            crate::ui::markdown::MAX_MARKDOWN_SOURCE_BYTES / 1024
        ))
    } else {
        serde_json::from_str::<serde_json::Value>(source)
            .map_err(|error| format!("the JSON does not parse: {error}"))
            .and_then(|value| prepare_value(block, &value))
    };
    Some(match parsed {
        Ok(prepared) => RichFence::Ready(Box::new(prepared)),
        Err(error) => RichFence::Invalid {
            note: editor_core::Problem::detailed(
                format!("Couldn't draw this artisan-{kind} block."),
                error,
            ),
        },
    })
}

fn prepare_value(kind: Kind, value: &serde_json::Value) -> Result<Envelope, String> {
    if !value.is_object() {
        return Err("the spec must be a JSON object".to_owned());
    }
    validate_value_budget(value)?;
    let block = kind.prepare(value)?;
    let field = |name: &str| {
        value
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let (subtitle, caption) = if matches!(block, Prepared::Chart(_) | Prepared::Stats(_)) {
        (None, None)
    } else {
        (field("subtitle"), field("caption"))
    };
    Ok(Envelope {
        block,
        title: field("title"),
        subtitle,
        caption,
    })
}

fn validate_value_budget(root: &serde_json::Value) -> Result<(), String> {
    const VALUES: usize = 32768;
    const DEPTH: usize = 32;
    let mut pending = vec![(root, 0usize)];
    let mut visited = 0;
    while let Some((value, depth)) = pending.pop() {
        visited += 1;
        if visited > VALUES || depth > DEPTH {
            return Err("rich preview exceeds 32768 JSON values or 32 nesting levels".into());
        }
        let count = match value {
            serde_json::Value::Array(values) => values.len(),
            serde_json::Value::Object(values) => values.len(),
            serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::String(_) => 0,
        };
        if pending.len().saturating_add(count) > VALUES - visited {
            return Err("rich preview exceeds 32768 JSON values".into());
        }
        match value {
            serde_json::Value::Array(values) => {
                pending.extend(values.iter().map(|value| (value, depth + 1)));
            }
            serde_json::Value::Object(values) => {
                pending.extend(values.values().map(|value| (value, depth + 1)));
            }
            serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::String(_) => {}
        }
    }
    Ok(())
}
pub(crate) mod code;
pub(crate) mod media;
