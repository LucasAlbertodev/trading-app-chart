// window.wicklineDesktop for the Windows (Tauri) build: the same methods as desktop/preload.cjs, each
// one a call to a Rust command. Injected into the page before its own scripts run. The page can only
// ask for what these methods allow: it never names a file path, and the capability that lets it call
// the commands covers the app's own local address only.
(() => {
  const tauri = () => window.__TAURI__;
  const call = (cmd, args) => tauri().core.invoke(cmd, args);
  if (window.wicklineDesktop || !window.__TAURI__ || !window.__TAURI__.core) return;
  window.wicklineDesktop = Object.freeze({
    getProxy: () => call('proxy_get'),
    setProxy: (settings) => call('proxy_set', { input: { mode: settings?.mode, server: settings?.server } }),
    getCapital: () => call('capital_get'),
    setCapital: (c) => call('capital_set', { input: { env: c?.env, identifier: c?.identifier, apiKey: c?.apiKey, password: c?.password } }),
    loadJournal: () => call('journal_load'),
    saveJournal: (text) => call('journal_save', { text: String(text) }),
    importHistory: (opts) => call('history_import', { opts: { symbol: opts?.symbol, keepFlat: !!opts?.keepFlat } }),
    deleteHistory: (symbol, res) => call('history_delete', { symbol: String(symbol), res: Number(res) }),
    onHistoryProgress: (cb) => {
      const off = tauri().event.listen('history:progress', (e) => cb(e.payload));
      return () => { off.then((unlisten) => unlisten()).catch(() => {}); };
    },
    getGpu: () => call('gpu_get'),
    setGpu: (backend) => call('gpu_set', { backend }),
  });
})();
