// Desktop: import historical CSV files (Dukascopy exports and others) into lib/history.mjs.
// The page asks; the main process shows the file picker, reads the files (any size, streamed)
// and reports progress. Only the app's own pages may ask.

import path from 'node:path';
import { importCsv, deleteDataset, setHistoryDir } from '../lib/history.mjs';

export function setupHistory({ ipcMain, dialog, dir, isAppUrl, getWindow }) {
  setHistoryDir(dir);
  const fromApp = (e) => isAppUrl(e.senderFrame?.url || '');

  ipcMain.handle('history:import', async (e, opts = {}) => {
    if (!fromApp(e)) return { ok: false };
    let files = Array.isArray(opts.files) ? opts.files.filter((f) => typeof f === 'string') : null;
    if (!files?.length) {
      const pick = await dialog.showOpenDialog(getWindow?.() || undefined, {
        title: 'Import historical data (CSV)',
        properties: ['openFile', 'multiSelections'],
        filters: [{ name: 'CSV', extensions: ['csv', 'txt'] }],
      });
      if (pick.canceled || !pick.filePaths.length) return { ok: true, results: [] };
      files = pick.filePaths;
    }
    const symbol = typeof opts.symbol === 'string' && opts.symbol.trim() ? opts.symbol.trim().toUpperCase() : null;
    const results = [];
    for (const [i, file] of files.entries()) {
      try {
        const r = await importCsv(file, {
          symbol, keepFlat: !!opts.keepFlat,
          onProgress: (p) => e.sender.send('history:progress', { file: path.basename(file), index: i, files: files.length, ...p }),
        });
        results.push({ file: path.basename(file), ok: true, ...r });
      } catch (err) {
        results.push({ file: path.basename(file), ok: false, error: err.message });
      }
    }
    return { ok: true, results };
  });

  ipcMain.handle('history:delete', async (e, { symbol, res } = {}) => {
    if (!fromApp(e)) return { ok: false };
    try { await deleteDataset(String(symbol), Number(res)); return { ok: true }; } catch (err) { return { ok: false, error: err.message }; }
  });
}
