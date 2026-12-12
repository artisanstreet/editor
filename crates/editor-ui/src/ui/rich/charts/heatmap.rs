use super::scale::f32_of;
use serde::Deserialize;
use std::sync::Arc;

mod view;
pub(crate) use view::{EnvelopeTextFactory, HeatmapState, TextFactory, TextRole, envelope};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Scale {
    #[default]
    Sequential,
    Diverging,
}

#[derive(Debug, Deserialize)]
struct HeatmapSpec {
    #[serde(default)]
    x: Vec<String>,
    #[serde(default)]
    y: Vec<String>,
    values: Vec<Vec<Option<f64>>>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    scale: Scale,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "HeatmapSpec")]
pub(crate) struct Heatmap(Arc<HeatmapData>);
#[derive(Debug, PartialEq)]
pub(crate) struct HeatmapData {
    x: Vec<String>,
    y: Vec<String>,
    values: Vec<Vec<Option<f64>>>,
    unit: Option<String>,
    rows: usize,
    columns: usize,
    ramp: Option<Ramp>,
}
impl std::ops::Deref for Heatmap {
    type Target = HeatmapData;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Heatmap {
    pub(crate) fn resident_bytes(&self) -> usize {
        use crate::ui::rich::kit::{retained_optional, retained_strings, retained_vec};
        size_of::<Self>()
            + size_of::<HeatmapData>()
            + retained_strings(&self.x)
            + retained_strings(&self.y)
            + retained_vec(&self.values)
            + self.values.iter().map(retained_vec).sum::<usize>()
            + retained_optional(self.unit.as_ref())
    }
}
impl TryFrom<HeatmapSpec> for Heatmap {
    type Error = String;
    fn try_from(spec: HeatmapSpec) -> Result<Self, String> {
        let finite = || {
            spec.values
                .iter()
                .flatten()
                .filter_map(|value| *value)
                .filter(|value| value.is_finite())
        };
        let rows = spec.values.len().max(spec.y.len());
        let columns = spec
            .values
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(spec.x.len());
        let mut values = finite();
        let ramp = if let Some(first) = values.next() {
            let (lo, hi) = values.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)));
            if !(hi - lo).is_finite() {
                return Err("heatmap range exceeds the finite preview domain".to_owned());
            }
            Some(match spec.scale {
                Scale::Sequential => Ramp::Sequential { lo, hi },
                Scale::Diverging => Ramp::Diverging {
                    reach: lo.abs().max(hi.abs()),
                },
            })
        } else {
            None
        };
        Ok(Self(Arc::new(HeatmapData {
            x: spec.x,
            y: spec.y,
            values: spec.values,
            unit: spec.unit,
            rows,
            columns,
            ramp,
        })))
    }
}

impl Heatmap {
    fn rows(&self) -> usize {
        self.0.rows
    }
    fn columns(&self) -> usize {
        self.0.columns
    }

    fn cell(&self, row: usize, column: usize) -> Option<f64> {
        self.values
            .get(row)
            .and_then(|cells| cells.get(column).copied().flatten())
            .filter(|value| value.is_finite())
    }

    fn label(labels: &[String], index: usize) -> String {
        labels
            .get(index)
            .cloned()
            .unwrap_or_else(|| (index + 1).to_string())
    }

    fn x_label(&self, column: usize) -> String {
        Self::label(&self.x, column)
    }

    fn y_label(&self, row: usize) -> String {
        Self::label(&self.y, row)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ramp {
    Sequential { lo: f64, hi: f64 },
    Diverging { reach: f64 },
}

impl Ramp {
    fn position(self, value: f64) -> f32 {
        match self {
            Self::Sequential { lo, hi } if hi > lo => {
                f32_of((value - lo) / (hi - lo)).clamp(0.0, 1.0)
            }
            Self::Sequential { .. } => 0.5,
            Self::Diverging { reach } if reach > 0.0 => f32_of(value / reach).clamp(-1.0, 1.0),
            Self::Diverging { .. } => 0.0,
        }
    }
}
