//! AlbertosCharts for Windows: the Rust backend behind the unchanged `public/` web UI.
//! See specs/03-windows-tauri-core.md.

pub mod bars;
pub mod bridge;
pub mod capital;
pub mod capital_settings;
pub mod capital_stream;
pub mod commands;
pub mod error;
pub mod gpu;
pub mod history;
pub mod journal;
pub mod paths;
pub mod proxy;
pub mod secrets;
pub mod server;
pub mod stream;
pub mod timeframes;
pub mod yahoo;
