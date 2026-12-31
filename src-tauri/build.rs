// The commands the page may call (keep in step with `src/bridge.rs`, which this file can't import).
const COMMANDS: &[&str] = &[
    "capital_get", "capital_set", "history_import", "history_delete", "proxy_get", "proxy_set", "journal_load", "journal_save", "gpu_get", "gpu_set",
];

fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS))).expect("failed to run tauri-build");
}
