//! Commands the page calls through the `window.wicklineDesktop` bridge (step 7 of the spec wires
//! the bridge and the capability that lets the page use them).

use crate::capital_settings::CapitalSettings;
use crate::gpu::Gpu;
use crate::history::{import_files, History, ImportOptions};
use crate::journal::JournalStore;
use crate::proxy::ProxyService;
use serde_json::{json, Value};
use std::sync::Arc;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// The event the import reports progress on (`onHistoryProgress` listens to it).
pub const HISTORY_PROGRESS: &str = "history:progress";

/// `getCapital`: the saved environment and identifier, and whether an API key and password exist.
#[tauri::command]
pub fn capital_get(settings: State<'_, Arc<CapitalSettings>>) -> Value {
    settings.get()
}

/// `setCapital`: checks the credentials log in, then saves them to the Credential Manager.
#[tauri::command]
pub async fn capital_set(settings: State<'_, Arc<CapitalSettings>>, input: Value) -> Result<Value, ()> {
    Ok(settings.set(&input).await)
}

/// `importHistory`: asks for CSV files with the system file picker, then imports them one by one,
/// sending `history:progress` events. The page can name an instrument and keep flat bars; it cannot
/// pick the files itself, so it can't make the app read arbitrary paths.
#[tauri::command]
pub async fn history_import(window: WebviewWindow, history: State<'_, Arc<History>>, opts: Value) -> Result<Value, ()> {
    let app = window.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog().file().set_parent(&app).set_title("Import historical data (CSV)").add_filter("CSV", &["csv", "txt"]).blocking_pick_files()
    })
    .await
    .map_err(|_| ())?;
    let files: Vec<PathBuf> = picked.unwrap_or_default().into_iter().filter_map(|f| f.into_path().ok()).collect();
    if files.is_empty() {
        return Ok(json!({ "ok": true, "results": [] }));
    }
    let symbol = opts.get("symbol").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_uppercase);
    let options = ImportOptions { symbol, keep_flat: opts.get("keepFlat").and_then(Value::as_bool).unwrap_or(false) };
    let history = history.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        import_files(&history, &files, &options, &mut |p| {
            let _ = window.emit(HISTORY_PROGRESS, p);
        })
    })
    .await
    .map_err(|_| ())
}

/// `deleteHistory`: removes one imported dataset.
#[tauri::command]
pub async fn history_delete(history: State<'_, Arc<History>>, symbol: String, res: f64) -> Result<Value, ()> {
    let history = history.inner().clone();
    let done = tauri::async_runtime::spawn_blocking(move || history.delete(&symbol, res)).await.map_err(|_| ())?;
    Ok(match done {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e.message }),
    })
}

/// `getProxy`: the saved network proxy setting and the proxy in use.
#[tauri::command]
pub fn proxy_get(proxy: State<'_, Arc<ProxyService>>) -> Value {
    proxy.get()
}

/// `setProxy`: checks, saves and applies the setting to the app's own requests at once; the window
/// itself picks it up at the next start.
#[tauri::command]
pub fn proxy_set(proxy: State<'_, Arc<ProxyService>>, input: Value) -> Value {
    proxy.set(&input)
}

/// `loadJournal`: the saved journal text, from the backup when the main file is damaged.
#[tauri::command]
pub async fn journal_load(journal: State<'_, Arc<JournalStore>>) -> Result<Option<String>, ()> {
    let journal = journal.inner().clone();
    tauri::async_runtime::spawn_blocking(move || journal.load()).await.map_err(|_| ())
}

/// `saveJournal`: true when the text was valid and saved.
#[tauri::command]
pub async fn journal_save(journal: State<'_, Arc<JournalStore>>, text: String) -> Result<bool, ()> {
    let journal = journal.inner().clone();
    tauri::async_runtime::spawn_blocking(move || journal.save(&text)).await.map_err(|_| ())
}

/// `getGpu`: the backend chosen, the ones on offer and the one in use.
#[tauri::command]
pub fn gpu_get(gpu: State<'_, Arc<Gpu>>) -> Value {
    gpu.state()
}

/// `setGpu`: saves the backend and restarts the app so WebView2 starts with it.
#[tauri::command]
pub fn gpu_set(app: AppHandle, gpu: State<'_, Arc<Gpu>>, backend: String) -> bool {
    let saved = gpu.set(&backend);
    if saved {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await; // lets the answer reach the page
            app.restart();
        });
    }
    saved
}
