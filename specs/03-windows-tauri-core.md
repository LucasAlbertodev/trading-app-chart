# SPEC 03 — Windows app on Tauri: shell, installer and core Rust backend

> **Status:** Implemented
> **Depends on:** none. It ports the behavior of `server.mjs`, `lib/*.mjs` and `desktop/*.mjs` as they are on `main`; it does not change `public/`. SPEC 04 (the rest of the data feeds) depends on this spec.
> **Date:** 2026-12-31
> **Objective:** Ship a Windows installer of AlbertosCharts built with Tauri, whose backend is written in Rust (no Node), that serves the unchanged `public/` UI in WebView2 and supports charts, live prices, Capital.com, history import, the journal, the proxy and the GPU setting.

## Why this spec exists

AlbertosCharts today is an Electron app (Node backend in `server.mjs` + `lib/*.mjs`, desktop shell in `desktop/*.mjs`), built for Intel Mac. The goal is a Windows version "written in Rust". The whole backend is about 5,400 lines of Node across 12+ API groups, which is too much for one spec, so the work is split:

- **SPEC 03 (this one):** the Tauri shell, the Windows installer built in CI, and the core backend. At the end there is an installable Windows app that does what the Mac app does for charts and brokers.
- **SPEC 04 (later):** the remaining feeds (screener, heatmap, options, news, calendar, community, OANDA).

The frontend does not change: it talks to the backend through `fetch('/api/...')`, one server-sent-events stream (`/api/yahoo/stream`) and the `window.wicklineDesktop` bridge (`desktop/preload.cjs`). This spec keeps exactly those two contracts and replaces what is behind them.

## Scope

**In:**

- A Tauri v2 project in `src-tauri/` of this repo, next to the Electron app. The Mac Electron build and its tests keep working untouched.
- An embedded HTTP server in Rust (axum) on `127.0.0.1:41573` (the same preferred port as Electron, falling back to the next 20 ports) that serves the `public/` files (embedded in the binary) and the `/api/*` routes below. The window loads that URL, so the page origin is the same as in the Electron app and `localStorage` (drawings, paper trades, settings) behaves the same.
- Rust ports of these routes, with the same paths, query parameters and JSON shapes as the Node server:
  - `/api/health`
  - `/api/yahoo/chart`, `/api/yahoo/quotes`, `/api/yahoo/search`, `/api/yahoo/stream` (SSE with the same `data:` ticks, `retry: 3000` and 20 s ping)
  - `/api/capital/*` (login, search, candles, quotes, ticks) from `lib/capital.mjs`
  - the history routes and the Dukascopy CSV import from `lib/history.mjs` and `lib/clean-bars.mjs`
- A `window.wicklineDesktop` bridge, injected into the page, with the same method names as `desktop/preload.cjs`, backed by Tauri commands: `getProxy`/`setProxy`, `getCapital`/`setCapital`, `loadJournal`/`saveJournal`, `importHistory`/`deleteHistory`/`onHistoryProgress`, `getGpu`/`setGpu`.
- Secrets (Capital.com identifier, API key and password) stored in the Windows Credential Manager, never in a plain file.
- The GPU setting for Windows: Direct3D 11, Vulkan, OpenGL or off, applied to WebView2 at the next launch.
- A GitHub Actions workflow on a Windows runner that runs the Rust tests and builds an NSIS `.exe` installer (per-user, no admin rights), uploaded as a build artifact.
- Rust tests: unit tests for the parsers and the CSV import, and contract tests that compare route output with JSON captured from the Node server.
- README (EN and ES) section on building and installing the Windows version.

**Out of scope (for future specs):**

- Screener, heatmap, options, news, calendar and community routes, and OANDA: SPEC 04. In this build they answer `501` with `{"error":"not_available_in_this_build"}` and the UI shows its normal error state.
- Code signing of the installer (Windows SmartScreen will warn on first run) and auto-update.
- Attaching the installer to a GitHub Release (the workflow only uploads an artifact).
- Any change to `public/` beyond what is strictly needed, and any change to the Electron app, its tests or the Mac build.
- A full native rewrite of the UI (egui/wgpu): rejected, see decisions.
- Linux and Apple Silicon builds.

## Data model

New Rust types, in `src-tauri/src/`:

- `AppPaths`: the data folder `%APPDATA%\AlbertosCharts\` and its files, same layout and file formats as the Electron profile so data is portable: `gpu.json`, `proxy.json`, `capital.json`, `journal/journal.json` and `journal/journal.bak.json`, and the history folder with `meta.json`.
- `CapitalConfig { env: "demo" | "live", has_secrets: bool }` in `capital.json`. The identifier, API key and password live in Credential Manager under the service `AlbertosCharts`, with the users `capital.identifier`, `capital.apiKey` and `capital.password`.
- `ProxyConfig { mode, server }` in `proxy.json`; `GpuConfig { backend }` in `gpu.json` (`d3d11 | vulkan | opengl | off`).
- `Tick { symbol, price, time, ... }` and the bar, quote and market types, with `serde` attributes that give the same JSON field names as the Node server.

No new persisted formats, and no change to what the frontend stores in `localStorage`.

## Implementation plan

1. **Scaffold.** Create `src-tauri/` (`Cargo.toml`, `tauri.conf.json`, `src/main.rs`, icons from `build/icon.png`), a window that opens a placeholder, and `cargo check`. Add the Windows workflow with a build-only job. Prerequisite on this Mac: `rustup default stable`.
2. **HTTP server and static files.** axum server on `127.0.0.1:41573` (+20 fallback), serving embedded `public/`, CORS headers as in `server.mjs`, `/api/health`, JSON helpers and the 501 answer for out-of-scope routes. The window loads it. Port the applicable cases of `test/server.test.mjs`.
3. **Yahoo.** Chart, quotes, search and the SSE stream, with their parsing and caching. Capture golden JSON from the Node server for each route and add contract tests.
4. **Capital.com.** Session login and refresh, search, candles, quotes and ticks from `lib/capital.mjs`, with the Credential Manager storage and the `getCapital`/`setCapital` commands. Contract tests against golden JSON and a mocked Capital.com server.
5. **History import.** CSV parsing, bar cleaning, storage and delete from `lib/history.mjs` and `lib/clean-bars.mjs`, the file picker (Tauri dialog plugin) and the progress event for `onHistoryProgress`. Port `test/history.test.mjs` and `test/clean-bars.test.mjs`.
6. **Journal, proxy and GPU.** Journal load/save with the `.bak` copy, the proxy setting applied to the Rust HTTP client and to WebView2, and the GPU setting written to `gpu.json` and applied through WebView2 launch arguments at the next start.
7. **Bridge.** The initialization script that defines `window.wicklineDesktop` with every method above (OANDA methods answer "not configured" and reject saves with a clear message), restricted to the app's own origin.
8. **CI and installer.** Extend the workflow to run `cargo test` and `tauri build` with the NSIS bundle, and upload `AlbertosCharts-Windows-<version>-setup.exe` as an artifact.
9. **Docs.** README (EN and ES) section: how to build, how to install, what SPEC 04 will add.

## Acceptance criteria

- [x] `cargo test` passes in CI on the Windows runner, and `cargo check` passes locally on this Mac.
- [ ] The workflow produces an NSIS `AlbertosCharts-Windows-<version>-setup.exe` that installs per-user without an admin prompt.
- [ ] The installed app opens a window at `http://127.0.0.1:41573`, and an AAPL chart loads with candles from Yahoo.
- [ ] Live ticks update the chart through `/api/yahoo/stream`.
- [ ] Drawings and paper trades created in one run are still there after closing and reopening the app (same origin, so `localStorage` persists).
- [ ] A Capital.com demo login works and US100 candles and live prices load.
- [ ] After saving Capital.com credentials, `capital.json` contains no identifier, API key or password, and Credential Manager has the three `AlbertosCharts` entries.
- [ ] A Dukascopy CSV imports with progress, and the imported history shows on the chart; deleting it removes it.
- [ ] Saving the journal creates `journal.json`, and a second save creates `journal.bak.json`.
- [ ] The GPU setting offers Direct3D 11, Vulkan, OpenGL and off, persists, and is applied after a restart.
- [x] Contract tests show that each ported route returns the same JSON field names and types as the Node server on the golden fixtures.
- [ ] A SPEC 04 route (for example `/api/news`) returns `501` and the UI shows its normal error state without breaking the chart.
- [ ] The installer contains no Node runtime, and the Mac Electron build and `npm test` still pass.

## Decisions taken and discarded

- **Tauri over a full native Rust rewrite (egui/wgpu).** Taken: Rust backend with the current web UI in WebView2, because the drawings, replay and backtesting UI are about 100 JS modules that would have to be rebuilt. Discarded: the full rewrite, months of work for the same features.
- **Embedded local HTTP server instead of Tauri IPC for every call.** Taken: `public/` keeps its `fetch('/api/...')` and SSE calls unchanged, and the page origin stays `http://127.0.0.1:41573`, so `localStorage` carries over. Discarded: custom protocol or IPC for all data, which would mean editing every fetch in the UI.
- **Fixed preferred port.** Taken: 41573 with fallback, like Electron. A random port would change the origin on each run and lose all `localStorage` data.
- **Credential Manager for secrets.** Taken: via the `keyring` crate, matching the Mac app's encrypted storage. Discarded: a plain JSON file.
- **Golden-fixture contract tests.** Taken: capture the Node server's JSON once and compare field names and types, so the port does not drift from what the UI expects. Discarded: relying on manual testing only.
- **Split into SPEC 03 and SPEC 04.** Taken: you chose "Everything", and the split was proposed because 5,400 lines of backend do not fit in one spec; each spec leaves a working app.
- **NSIS `.exe`, unsigned.** Taken: per-user install, no admin rights. Discarded: MSI (needs admin), and signing for now.
- **Build on a Windows runner.** Taken: GitHub Actions `windows-latest`. Discarded: cross-compiling from this Mac, which is fragile for Tauri.
- **Same repo, `src-tauri/` folder.** Taken: `public/` stays shared with the Mac app. Discarded: a new repo, where `public/` would drift.

## Identified risks

- **WebView2 runtime missing** on an older Windows 10: the Tauri NSIS installer bundles the bootstrapper, but this is only verified on your PC.
- **Yahoo and Capital.com change their APIs** or add anti-bot checks: the ports inherit the same fragility as the Node code, and contract tests only cover the captured shapes.
- **Behavior drift** between the Node and Rust parsers (rounding, time zones, session boundaries for candles): mitigated by the golden fixtures, but any case not captured is untested.
- **Port conflict** if the Electron and Tauri apps run together: the Rust server falls back to another port, which has a different `localStorage` origin, so drawings would seem to disappear in that instance.
- **GPU backends** (Vulkan, OpenGL) cannot be tried from this Mac: they are checked only on your Windows PC.
- **SmartScreen warning** on the unsigned installer on first run.
- **Rust toolchain** is not set up on this Mac (`rustup default stable` needed, about 300 MB): CI is the authoritative build, local `cargo check` is a convenience.
