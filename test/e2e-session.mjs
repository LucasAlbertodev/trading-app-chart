// End-to-end test of backtesting sessions on imported (Dukascopy-format) data in the real app
// (Electron), offline: the "Create session" dialog, replay from the start date, loading forward
// as it plays, stopping at the end date, timeframe changes mid-replay, the history manager.
// Run: npm run test:e2e:session
import { app, BrowserWindow, ipcMain, session } from 'electron';
import os from 'node:os';
import path from 'node:path';
import { rmSync, mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { startServer } from '../server.mjs';
import { setupProxy } from '../desktop/proxy.mjs';
import { setHistoryDir, importCsv } from '../lib/history.mjs';

const profile = path.join(os.tmpdir(), `albertoscharts-e2e-session-${process.pid}`);
rmSync(profile, { recursive: true, force: true });
mkdirSync(profile, { recursive: true });
app.setPath('userData', profile);
app.commandLine.appendSwitch('lang', 'en-US');
// The chart shows local time: run it in UTC so dates in this test read the same everywhere.
process.env.TZ = 'UTC';

let failed = 0;
const check = (name, ok, detail = '') => {
  if (!ok) failed++;
  console.log(`  ${ok ? 'ok  ' : 'FAIL'} ${name}${detail && !ok ? ` - ${detail}` : ''}`);
};
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const utc = (s) => Date.parse(`${s}Z`) / 1000;

/** Two months of synthetic 1-minute EUR/USD in Dukascopy's export format (test data, not real prices). */
function makeCsv(file) {
  const pad = (n) => String(n).padStart(2, '0');
  const f = (s) => { const d = new Date(s * 1000); return `${pad(d.getUTCDate())}.${pad(d.getUTCMonth() + 1)}.${d.getUTCFullYear()} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}:00.000`; };
  const rows = ['Gmt time,Open,High,Low,Close,Volume'];
  let t = utc('2019-01-01T00:00:00'), p = 1.145;
  for (let i = 0; i < 59 * 1440; i++, t += 60) {
    const d = new Date(t * 1000), wd = d.getUTCDay();
    if (wd === 6 || (wd === 0 && d.getUTCHours() < 22) || (wd === 5 && d.getUTCHours() >= 22)) { rows.push(`${f(t)},${p},${p},${p},${p},0`); continue; }
    const o = p; p = +(p + Math.sin(i / 50) * 0.00008).toFixed(5);
    rows.push(`${f(t)},${o},${(Math.max(o, p) + 0.00003).toFixed(5)},${(Math.min(o, p) - 0.00003).toFixed(5)},${p},${100 + (i % 40)}`);
  }
  writeFileSync(file, rows.join('\r\n'));
}

app.whenReady().then(async () => {
  setHistoryDir(profile);
  const csv = path.join(profile, 'EURUSD_Candlestick_1_M_BID_01.01.2019-28.02.2019.csv');
  makeCsv(csv);
  const imp = await importCsv(csv);
  check('the Dukascopy-format CSV imports (1-minute candles)', imp.symbol === 'EURUSD' && imp.res === 60 && imp.added > 40000, JSON.stringify(imp));

  const { server, port } = await startServer({ port: 0, host: '127.0.0.1' });
  const origin = `http://127.0.0.1:${port}`;
  await setupProxy({ ses: session.defaultSession, ipcMain, dir: profile, isAppUrl: (u) => { try { return new URL(u).origin === origin; } catch { return false; } } }).ready;
  // The journal file handlers of the desktop app (desktop/main.mjs), kept in memory here.
  let journalText = null;
  ipcMain.handle('journal:load', () => journalText);
  ipcMain.handle('journal:save', (_, text) => { journalText = String(text); return true; });
  const preload = fileURLToPath(new URL('../desktop/preload.cjs', import.meta.url));
  const win = new BrowserWindow({ width: 1400, height: 860, show: false, webPreferences: { backgroundThrottling: false, preload } });
  const errors = [];
  win.webContents.on('console-message', (e, level, message) => {
    const lvl = e?.level ?? level, msg = String(e?.message ?? message);
    if ((lvl === 'error' || lvl === 3) && !/Failed to load resource|ERR_CONNECTION|ERR_ABORTED/.test(msg)) errors.push(msg.slice(0, 200));
  });
  const run = async (js) => {
    const out = await Promise.race([win.webContents.executeJavaScript(`(async () => { try { return { v: await (${js}) }; } catch (e) { return { err: String(e && e.stack || e) }; } })()`),
      wait(60000).then(() => { throw new Error(`no answer: ${js.slice(0, 80)}`); })]);
    if (out.err) throw new Error(`${out.err}\n    in: ${js.slice(0, 120)}`);
    return out.v;
  };
  const V = 'window.__wickline.views()[0]';

  try {
    await win.loadURL(`${origin}/?e2e#s=${encodeURIComponent('LOCAL:EURUSD')}&tf=1h`);
    for (let i = 0; i < 40; i++) { await wait(400); if (await run(`!!window.__wickline && ${V}.bars.length > 50`)) break; }
    const latest = await run(`({ n: ${V}.bars.length, last: ${V}.utcAt(${V}.lastBar.time), status: document.querySelector('#status-text').textContent })`);
    check('imported data charts offline, with a "historical data" status', latest.n > 50 && latest.last >= utc('2019-02-28T00:00:00') && /Historical/.test(latest.status), JSON.stringify(latest));

    // 1. Replay opens "Create a session".
    await run(`document.querySelector('#rp-btn').click()`);
    await wait(600);
    const dlg = await run(`(() => { const m = document.querySelector('.sd-modal:not([hidden])'); const f = m?.querySelector('form');
      return m && { assets: [...f.asset.options].map((o) => o.value), chips: [...m.querySelectorAll('[data-bal]')].map((b) => b.dataset.bal), avail: m.querySelector('.sd-avail').textContent }; })()`);
    check('Replay opens "Create a session" with balances, assets and the data range', dlg && dlg.assets.includes('LOCAL:EURUSD') && dlg.assets.includes('CAPITAL:US100')
      && dlg.chips.join() === '10000,50000,100000,250000,custom' && /2019-01-01 → 2019-02-28/.test(dlg.avail), JSON.stringify(dlg));

    // 2. Validation, then create: EUR/USD 5m, 50K, 15 → 18 Jan 2019.
    await run(`document.querySelector('.sd-modal:not([hidden]) form').requestSubmit()`);
    const err = await run(`document.querySelector('.sd-modal:not([hidden]) .sd-status').textContent`);
    check('a session needs a name', /Name the session/.test(err), err);
    await run(`(() => { const m = document.querySelector('.sd-modal:not([hidden])'); const f = m.querySelector('form');
      f.name.value = 'E2E EURUSD'; m.querySelector('[data-bal="50000"]').click();
      f.asset.value = 'LOCAL:EURUSD'; f.asset.dispatchEvent(new Event('change'));
      f.tf.value = '5m'; f.from.value = '2019-01-15'; f.to.value = '2019-01-18'; f.requestSubmit(); })()`);
    for (let i = 0; i < 60; i++) { await wait(250); if (await run(`!!${V}.replay`)) break; }
    const start = await run(`(() => { const v = ${V}; return { tf: v.state.tf, sym: v.state.symbol, clock: v.replay?.clock, end: v.replay?.end,
      bal: v.replayAccount?.settings.balance ?? null, all: v.replay?.all.length }; })()`);
    check('the session replays EUR/USD 5m from 15 Jan 2019 with a 50,000 account', start.sym === 'LOCAL:EURUSD' && start.tf === '5m'
      && Math.abs(start.clock - utc('2019-01-15T00:05:00')) <= 300 && start.end === utc('2019-01-18T23:59:59'), JSON.stringify(start));
    await wait(800); // the journal saves 400 ms after a change
    const saved = journalText ? JSON.parse(journalText) : null;
    const last = saved?.sessions?.at(-1);
    const acct = last && { name: last.name, bal: last.startBalance, end: last.replayEnd };
    check('the journal records the session name, balance and end date', acct && acct.name === 'E2E EURUSD' && acct.bal === 50000 && acct.end === utc('2019-01-18T23:59:59'), JSON.stringify(acct));

    // 3. Change timeframe mid-replay: same moment, 15m candles.
    await run(`${V}.setTimeframe('15m')`);
    for (let i = 0; i < 40; i++) { await wait(250); if (await run(`!!${V}.replay && ${V}.state.tf === '15m' && ${V}.q('.overlay.loading').hidden`)) break; }
    const moved = await run(`({ tf: ${V}.state.tf, clock: ${V}.replay?.clock })`);
    check('switching to 15m during the replay keeps the same moment', moved.tf === '15m' && Math.abs(moved.clock - start.clock) <= 900, JSON.stringify(moved));

    // 4. Play to the end date: more candles load on the way; the replay stops at 18 Jan.
    const initial = await run(`${V}.replay.all.length`);
    const result = await run(`(async () => { const v = ${V}; let steps = 0;
      for (; steps < 20000; steps++) { if (!v.replayStep()) break; if (steps % 50 === 0) await new Promise((r) => setTimeout(r, 30)); }
      return { steps, clock: v.replay?.clock, all: v.replay?.all.length, playing: v.replay?.playing }; })()`);
    const toast = await run(`document.querySelector('#toast').innerText`);
    check('the replay stops at the session end date and says so', result.clock >= utc('2019-01-18T23:59:59') && result.clock <= utc('2019-01-19T00:15:00') + 2 * 86400 && /End date of the session/.test(toast), `${JSON.stringify(result)} | ${toast}`);
    check('candles are loaded around the start date (not paged back from the last data)', initial < 4000, String(initial));

    // 5. Loading forward: a session longer than what is loaded at first.
    await run(`${V}.stopReplay()`);
    await run(`${V}.setTimeframe('1m')`);
    for (let i = 0; i < 40; i++) { await wait(250); if (await run(`${V}.state.tf === '1m' && !!${V}.feed && ${V}.q('.overlay.loading').hidden`)) break; }
    await run(`${V}.startSessionReplay(${utc('2019-01-08T00:00:00')}, ${utc('2019-01-12T00:00:00')})`);
    const first = await run(`${V}.replay.all.length`);
    const far = await run(`(async () => { const v = ${V}; for (let s = 0; s < 20000; s++) { if (!v.replayStep()) break; if (s % 50 === 0) await new Promise((r) => setTimeout(r, 30)); }
      return { clock: v.replay?.clock, all: v.replay?.all.length }; })()`);
    check('1m replay loads more candles as it plays, and reaches its end date', far.all > first && far.clock >= utc('2019-01-11T21:00:00'), `${first} → ${JSON.stringify(far)}`);
    await run(`${V}.stopReplay()`);

    // 5b. Skip to, risk sizing, the account chip and the richer closed-positions table.
    for (let i = 0; i < 40; i++) { await wait(250); if (await run(`!${V}.replay && !!${V}.feed && ${V}.q('.overlay.loading').hidden`)) break; } // stopReplay reloads the live chart
    await run(`${V}.startSessionReplay(${utc('2019-01-08T10:25:00')}, ${utc('2019-01-12T00:00:00')})`);
    const hour = await run(`(async () => { const v = ${V}; await v.replayJump('hour'); return v.replay.clock; })()`);
    check('"Skip to → Next hour" plays on to the hour (11:00)', hour === utc('2019-01-08T11:00:00'), String(hour));
    const day = await run(`(async () => { const v = ${V}; await v.replayJump('day'); return { clock: v.replay.clock, playing: v.replay.playing, batch: v.replay.batch }; })()`);
    check('"Next day" reaches midnight, paused, batch flag cleared', day.clock === utc('2019-01-09T00:00:00') && !day.playing && !day.batch, JSON.stringify(day));
    await run(`document.querySelector('#tr-btn').click()`);
    await wait(700);
    const risk = await run(`(async () => {
      const v = ${V}, f = document.querySelector('#tr-ticket');
      document.querySelector('#tr-ticket [data-side="buy"]').click();
      document.querySelector('#tr-ticket [data-risk="1"]').click();
      await new Promise((r) => setTimeout(r, 400));
      const px = v.lastBar.close, sl = Number(f.elements.sl.value), bal = v.replayAccount.settings.balance;
      return { px, sl, bal, qty: Number(f.elements.qty.value), useSl: f.elements.useSl.checked, on: document.querySelector('#tr-ticket [data-risk="1"]').classList.contains('on'),
        loss: document.querySelector('#tr-ticket .tr-est-loss').textContent, presets: [...document.querySelectorAll('#tr-ticket [data-risk]')].map((b) => b.dataset.risk).join() };
    })()`);
    const want = (risk.bal * 0.01) / Math.abs(risk.px - risk.sl);
    const lossNum = Number(String(risk.loss).replace('−', '-').replace(/,/g, ''));
    check('risk presets 0.5 / 1 / 1.5 / 3 / 5 % are in the ticket', risk.presets === '0.5,1,1.5,3,5', risk.presets);
    check('1% risk turns the stop loss on and sizes the trade to lose 1% of the balance there',
      risk.useSl && risk.on && Math.abs(risk.qty - want) <= Math.max(1, want * 0.01) && Math.abs(lossNum + risk.bal * 0.01) <= risk.bal * 0.0005, JSON.stringify({ ...risk, want }));
    await run(`document.querySelector('#tr-ticket').requestSubmit()`);
    await wait(300);
    for (let i = 0; i < 3; i++) await run(`${V}.replayStep()`);
    if (process.env.E2E_SHOT) { await wait(400); writeFileSync(process.env.E2E_SHOT, (await win.webContents.capturePage()).toPNG()); } // optional screenshot for a look
    const chip = await run(`(() => { const e = ${V}.q('.rp-bal'); return { hidden: e.hidden, text: e.innerText }; })()`);
    check('the replay bar shows the practice account (equity and open P&L)', !chip.hidden && /\d/.test(chip.text), JSON.stringify(chip));
    await run(`(() => { const v = ${V}; v.replayAccount.closePosition(v.state.symbol, { price: v.lastBar.close, time: v.utcAt(v.lastBar.time) }); })()`);
    await run(`document.querySelector('#tr-btn').click()`); // closed and reopened: forces a redraw
    await run(`document.querySelector('#tr-btn').click()`);
    await wait(500);
    await run(`document.querySelector('[data-tr-tab="history"]').click()`);
    await wait(300);
    const table = await run(`(() => { const t = document.querySelector('#tr-content table'); return t && { head: [...t.querySelectorAll('th')].map((h) => h.textContent.trim()), row: [...t.querySelectorAll('tbody tr')[0].children].map((c) => c.textContent.trim()) }; })()`);
    check('closed positions show opened/closed time, initial SL, max TP and max R', table && ['Opened', 'Closed', 'Initial SL', 'Max TP', 'Max R'].every((h) => table.head.includes(h))
      && /R$/.test(table.row[table.head.indexOf('Max R')]) && table.row[table.head.indexOf('Initial SL')] !== '—', JSON.stringify({ table, acct: await run(`(({ positions, orders, trades, settings }) => ({ positions, orders: orders.length, trades: trades.length, lev: settings.leverage }))(${V}.replayAccount)`).catch(() => 'no replay account') }));
    await run(`${V}.stopReplay()`);

    // 6. Quick replay is still there; Historical data lists the import.
    await run(`document.querySelector('#rp-btn').click()`);
    await wait(500);
    await run(`document.querySelector('.sd-modal:not([hidden]) .sd-hist').click()`);
    await wait(800);
    const hist = await run(`[...document.querySelectorAll('.sd-modal:not([hidden]) .hm-list tr')].map((r) => r.innerText.replace(/\\s+/g, ' ').trim())`);
    check('"Historical data" lists the imported dataset', hist.some((r) => /EURUSD/.test(r) && /2019-01-01 → 2019-02-28/.test(r)), JSON.stringify(hist));
    await run(`[...document.querySelectorAll('.sd-modal:not([hidden]) .close')].forEach((b) => b.click())`);
    await wait(300);
    await run(`document.querySelector('#rp-btn').click()`);
    await wait(500);
    await run(`document.querySelector('.sd-modal:not([hidden]) .sd-quick').click()`);
    await wait(300);
    check('"Quick replay" still lets you pick a candle on the chart', await run(`${V}.replayPick === true`));

    check('no errors in the console', errors.length === 0, errors.slice(0, 3).join(' | '));
  } catch (e) {
    check('test run', false, e.stack);
  }
  console.log(failed ? `\n${failed} failed` : '\nall passed');
  server.close();
  rmSync(profile, { recursive: true, force: true });
  app.exit(failed ? 1 : 0);
});
