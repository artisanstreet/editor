pub mod extensions;
pub mod form_dialog;
pub mod prompt;
pub mod sign_in;

pub mod about;
pub mod account_view;
pub mod archive;
pub mod archive_view;
mod browser_view;
mod computers_view;
pub mod controller;
pub mod daemon;
pub mod desktops;
pub mod display;
#[cfg(not(target_arch = "wasm32"))]
mod downloads;
mod engine_view;
pub mod engines;
pub mod management;
mod mcp_view;
pub mod memory;
mod memory_view;
#[cfg(not(target_arch = "wasm32"))]
mod microphone;
pub mod model_options;
pub mod preferences;
pub mod search;
#[cfg(not(target_arch = "wasm32"))]
mod speech_view;
pub mod ui;
pub mod view;
