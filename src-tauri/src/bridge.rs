//! The `window.wicklineDesktop` bridge the page uses (same method names as `desktop/preload.cjs`).

/// Injected into the page before its own scripts (see `bridge.js`).
pub const SCRIPT: &str = include_str!("bridge.js");

/// The app commands the page may call. `build.rs` turns these into permissions and
/// `capabilities/bridge.json` grants them to the app's own local address only.
pub const COMMANDS: &[&str] = &[
    "capital_get", "capital_set", "history_import", "history_delete", "proxy_get", "proxy_set", "journal_load", "journal_save", "gpu_get", "gpu_set",
];
