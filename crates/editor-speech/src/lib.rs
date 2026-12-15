mod catalog;
mod country;
pub mod keyboard;
mod language;
mod prediction;
pub mod system;
pub mod writing;

pub use catalog::{Coverage, Lab, MODELS, Model, ModelId, ranked};
pub use country::Country;
pub use language::Language;
pub use prediction::{Confidence, Evidence, Prediction, Source, predict};

#[cfg(not(target_arch = "wasm32"))]
pub mod download;
#[cfg(not(target_arch = "wasm32"))]
pub mod input;
#[cfg(not(target_arch = "wasm32"))]
pub mod voice;
