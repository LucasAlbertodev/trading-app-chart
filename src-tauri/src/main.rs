// Hides the console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use albertoscharts::capital_settings::CapitalSettings;
use albertoscharts::gpu::{self, Gpu};
use albertoscharts::history::History;
use albertoscharts::journal::JournalStore;
use albertoscharts::proxy::{self, ProxyService};
use albertoscharts::paths::AppPaths;
use albertoscharts::secrets::SystemStore;
use albertoscharts::server::{self, AppState};
use albertoscharts::commands;
use std::sync::Arc;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![commands::capital_get, commands::capital_set, commands::history_import, commands::history_delete, commands::proxy_get, commands::proxy_set, commands::journal_load, commands::journal_save, commands::gpu_get, commands::gpu_set])
        .setup(|app| {
            // The page is served by the embedded server, so its origin is http://127.0.0.1:<port>
            // (41573 when free, as in the Electron app) and localStorage keeps working.
            let listener = tauri::async_runtime::block_on(server::bind(server::PREFERRED_PORT))?;
            let port = listener.local_addr()?.port();
            let paths = AppPaths::default();
            let history = Arc::new(History::new(Some(paths.root())));
            let state = tauri::async_runtime::block_on(async { AppState::new(history.clone()) });
            app.manage(history);

            let capital = Arc::new(CapitalSettings::new(state.capital.clone(), paths.capital_file(), Arc::new(SystemStore::default())));
            capital.load();
            app.manage(capital);

            let proxy = Arc::new(ProxyService::new(paths.proxy_file(), state.yahoo.clone(), state.capital.clone()));
            proxy.load();
            app.manage(proxy);
            app.manage(Arc::new(JournalStore::new(paths.root())));
            let gpu = Arc::new(Gpu::new(paths.gpu_file()));
            app.manage(gpu.clone());

            tauri::async_runtime::spawn(server::serve_with(listener, state));

            // WebView2 reads its proxy and GPU settings from launch arguments, so they apply at start.
            // Passing arguments replaces wry's defaults, which are kept here.
            let mut args = vec!["--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".to_string()];
            args.extend(proxy::webview_args(&ProxyService::read_saved(&paths.proxy_file())));
            args.extend(gpu::webview_args(&gpu.effective()));

            let url: tauri::Url = format!("http://127.0.0.1:{port}/").parse()?;
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .initialization_script(albertoscharts::bridge::SCRIPT)
                .additional_browser_args(&args.join(" "))
                .title("AlbertosCharts")
                .inner_size(1400.0, 900.0)
                .min_inner_size(900.0, 600.0)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running AlbertosCharts");
}
