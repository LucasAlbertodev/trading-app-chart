// Runs src/bridge.js against a fake Tauri and checks that every method of the Electron preload exists
// and calls the Rust command with the arguments Rust expects. Run: node src-tauri/tests/bridge.test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), '../..');
const script = readFileSync(path.join(root, 'src-tauri/src/bridge.js'), 'utf8');
const preload = readFileSync(path.join(root, 'desktop/preload.cjs'), 'utf8');

const calls = [];
const listeners = new Map();
const window = {
  __TAURI__: {
    core: { invoke: async (cmd, args) => { calls.push([cmd, args]); return { cmd }; } },
    event: { listen: async (name, fn) => { listeners.set(name, fn); return () => listeners.delete(name); } },
  },
};
vm.runInNewContext(script, { window });
const api = window.wicklineDesktop;

// Same method names as the Electron preload, minus OANDA (SPEC 04): the page hides what's missing.
const electron = [...preload.matchAll(/^\s+(\w+): /gm)].map((m) => m[1]).filter((n) => !/Oanda$/.test(n));
assert.deepEqual(Object.keys(api).sort(), electron.sort());
assert.ok(Object.isFrozen(api));

await api.getProxy();
await api.setProxy({ mode: 'manual', server: '127.0.0.1:1', extra: 'dropped' });
await api.getCapital();
await api.setCapital({ env: 'demo', identifier: 'a@b.c', apiKey: 'k', password: 'p', extra: 1 });
await api.loadJournal();
await api.saveJournal({ toString: () => '{"a":1}' });
await api.importHistory({ symbol: 'EURUSD', keepFlat: 1, files: ['C:/secret.csv'] });
await api.deleteHistory('EURUSD', '300');
await api.getGpu();
await api.setGpu('d3d11');
assert.deepEqual(JSON.parse(JSON.stringify(calls)), [
  ['proxy_get', null],
  ['proxy_set', { input: { mode: 'manual', server: '127.0.0.1:1' } }],
  ['capital_get', null],
  ['capital_set', { input: { env: 'demo', identifier: 'a@b.c', apiKey: 'k', password: 'p' } }],
  ['journal_load', null],
  ['journal_save', { text: '{"a":1}' }],
  ['history_import', { opts: { symbol: 'EURUSD', keepFlat: true } }],
  ['history_delete', { symbol: 'EURUSD', res: 300 }],
  ['gpu_get', null],
  ['gpu_set', { backend: 'd3d11' }],
], 'the page can not pass file paths or extra fields');

const got = [];
const off = api.onHistoryProgress((p) => got.push(p));
await new Promise((r) => setTimeout(r, 0));
listeners.get('history:progress')({ payload: { rows: 5 } });
assert.deepEqual(JSON.parse(JSON.stringify(got)), [{ rows: 5 }]);
off();
await new Promise((r) => setTimeout(r, 0));
assert.equal(listeners.has('history:progress'), false, 'the unsubscribe function removes the listener');

// Outside Tauri (a normal browser) nothing is added, so the page runs as in `npm start`.
const plain = {};
vm.runInNewContext(script, { window: plain });
assert.equal(plain.wicklineDesktop, undefined);
console.log('bridge ok');
