pub mod chart;
pub(crate) mod finish;
pub(crate) mod frame;
pub(crate) mod heatmap;
pub(crate) mod hierarchy;
pub(crate) mod keyboard;
pub mod scale;
pub mod scene;
pub(crate) mod spans;

#[derive(Debug)]
pub(crate) enum Prepared {
    Chart(
        std::sync::Arc<chart::ChartStyle>,
        std::sync::Arc<chart::model::Model>,
    ),
    Heatmap(heatmap::Heatmap),
    Hierarchy(hierarchy::Prepared),
    Spans(std::sync::Arc<spans::Layout>),
}
impl Prepared {
    pub(crate) fn resident_bytes(&self) -> usize {
        match self {
            Self::Chart(style, model) => style.resident_bytes() + model.resident_bytes(),
            Self::Heatmap(value) => value.resident_bytes(),
            Self::Hierarchy(value) => value.resident_bytes(),
            Self::Spans(value) => value.resident_bytes(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Chart,
    Heatmap,
    Hierarchy,
    Spans,
}

pub(super) fn prepare(kind: Kind, value: &serde_json::Value) -> Result<Prepared, String> {
    use serde::Deserialize;

    Ok(match kind {
        Kind::Chart => {
            let (style, model) = chart::prepare(value)?;
            Prepared::Chart(std::sync::Arc::new(style), std::sync::Arc::new(model))
        }
        Kind::Heatmap => Prepared::Heatmap(
            heatmap::Heatmap::deserialize(value).map_err(|error| error.to_string())?,
        ),
        Kind::Hierarchy => Prepared::Hierarchy(hierarchy::prepare(value)?),
        Kind::Spans => Prepared::Spans(std::sync::Arc::new(spans::prepare(value)?)),
    })
}
