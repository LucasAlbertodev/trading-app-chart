// End-to-end frontend test of the drawing tools v2 in the real app (Electron), with real mouse
// and keyboard events: Gann box, path, text note, price level, styles, templates, magnet,
// lock/hide, position risk:reward and paper order, right-click orders, Post on X, alert repeat.
// Needs internet (Yahoo data). Run: npm run test:e2e:drawing
import { app, BrowserWindow, ipcMain, session } from 'electron';
import os from 'node:os';
import path from 'node:path';
import { rmSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { startServer } from '../server.mjs';
import { setupProxy } from '../desktop/proxy.mjs';

const profile = path.join(os.tmpdir(), `albertoscharts-e2e-drawing-${process.pid}`);
rmSync(profile, { recursive: true, force: true });
app.setPath('userData', profile);
app.commandLine.appendSwitch('lang', 'en-US');

let failed = 0;
const check = (name, ok, detail = '') => {
  if (!ok) failed++;
  console.log(`  ${ok ? 'ok  ' : 'FAIL'} ${name}${detail && !ok ? ` - ${detail}` : ''}`);
};
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

app.whenReady().then(async () => {
  const { server, port } = await startServer({ port: 0, host: '127.0.0.1' });
  const origin = `http://127.0.0.1:${port}`;
  await setupProxy({ ses: session.defaultSession, ipcMain, dir: profile, isAppUrl: (u) => { try { return new URL(u).origin === origin; } catch { return false; } } }).ready;
  const preload = fileURLToPath(new URL('../desktop/preload.cjs', import.meta.url));
  const win = new BrowserWindow({ width: 1400, height: 860, show: false, webPreferences: { backgroundThrottling: false, preload } });
  // "Copy image & open X" must never open a real window in a test.
  win.webContents.setWindowOpenHandler(({ url }) => { opened.push(url); return { action: 'deny' }; });
  const opened = [];
  const errors = [];
  win.webContents.on('console-message', (e, level, message) => {
    const lvl = e?.level ?? level, msg = String(e?.message ?? message);
    if ((lvl === 'error' || lvl === 3) && !/Failed to load resource|ERR_CONNECTION|ERR_ABORTED/.test(msg)) errors.push(msg.slice(0, 200));
  });
  const run = (js) => Promise.race([win.webContents.executeJavaScript(js),
    wait(30000).then(() => { throw new Error(`no answer from the page: ${js.slice(0, 80)}`); })]);
  const V = 'window.__wickline.views()[0]';
  const items = () => run(`${V}.drawings.items.map((d) => ({ type: d.type, color: d.color, width: d.width, pts: d.pts?.length, locked: !!d.locked, p1: d.p1 }))`);

  // Real input events
  const mouse = (type, x, y, extra = {}) => win.webContents.sendInputEvent({ type, x: Math.round(x), y: Math.round(y), button: 'left', clickCount: 1, ...extra });
  const clickAt = async (x, y, count = 1) => {
    mouse('mouseMove', x, y); await wait(30);
    for (let c = 1; c <= count; c++) { mouse('mouseDown', x, y, { clickCount: c }); mouse('mouseUp', x, y, { clickCount: c }); await wait(40); }
    await wait(120);
  };
  const dragFrom = async (x1, y1, x2, y2) => {
    mouse('mouseMove', x1, y1); mouse('mouseDown', x1, y1);
    for (let s = 1; s <= 10; s++) { mouse('mouseMove', x1 + ((x2 - x1) * s) / 10, y1 + ((y2 - y1) * s) / 10); await wait(16); }
    mouse('mouseUp', x2, y2); await wait(200);
  };
  const key = async (keyCode, modifiers = []) => {
    win.webContents.sendInputEvent({ type: 'keyDown', keyCode, modifiers });
    win.webContents.sendInputEvent({ type: 'keyUp', keyCode, modifiers });
    await wait(120);
  };

  try {
    await win.loadURL(`${origin}/?e2e#s=${encodeURIComponent('YAHOO:AAPL')}&tf=1D`);
    for (let i = 0; i < 40; i++) {
      await wait(500);
      if (await run(`!!window.__wickline && ${V}.bars.length > 50 && ${V}.q('.overlay.loading').hidden`)) break;
    }
    check('chart loaded', await run(`${V}.bars.length > 50`));
    const box = await run(`(() => { const r = ${V}.chartEl.getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; })()`);
    const at = (fx, fy) => [box.x + box.w * fx, box.y + box.h * fy];

    // 1. Toolbar shows the new tools in their groups, and the magnet/lock/hide toggles.
    const tb = await run(`(() => { const out = {};
      for (const g of ['lines', 'levels', 'shapes', 'fib']) { document.querySelector('[data-more="' + g + '"]').click();
        out[g] = [...document.querySelectorAll('#tool-menu [data-pick]')].map((b) => b.dataset.pick); document.querySelector('#tool-menu').hidden = true; }
      out.toggles = ['#tool-magnet', '#tool-lock', '#tool-hide'].every((s) => !!document.querySelector(s));
      return out; })()`);
    check('toolbar: path, price level, notes and Gann box in their groups', tb.lines.includes('path') && tb.levels.includes('pricelevel')
      && tb.shapes.includes('note') && tb.shapes.includes('pricenote') && tb.fib.includes('gann') && tb.toggles, JSON.stringify(tb));

    // 2. Gann box with the keyboard shortcut and two clicks.
    await key('G', ['alt']);
    await clickAt(...at(0.15, 0.25));
    await clickAt(...at(0.35, 0.5));
    let list = await items();
    check('Alt+G and two clicks draw a Gann box', list.length === 1 && list[0].type === 'gann', JSON.stringify(list));
    const barShown = await run(`!${V}.q('.draw-bar').hidden && !${V}.q('[data-st="width"]').hidden`);
    check('the selected drawing shows its toolbar with line width', barShown);

    // 3. Style + template: width 3 and cyan, saved as default, used by the next Gann box.
    await run(`(() => { const bar = ${V}.q('.draw-bar'); const w = bar.querySelector('[data-st="width"]'); w.value = '3'; w.dispatchEvent(new Event('change'));
      bar.querySelector('[data-color="#00BCD4"]').click(); bar.querySelector('[data-db="tpl"]').click();
      const f = bar.querySelector('.db-tpl-save'); f.querySelector('input').value = 'E2E cyan'; f.requestSubmit();
      const d = bar.querySelector('[data-tpl-default]'); d.checked = true; d.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await key('Escape');
    await key('G', ['alt']);
    await clickAt(...at(0.45, 0.2));
    await clickAt(...at(0.6, 0.35));
    list = await items();
    check('a template set as default styles the next drawing', list.length === 2 && list[1].color === '#00BCD4' && list[1].width === 3, JSON.stringify(list[1]));
    await key('Escape');

    // 4. Path: three clicks and a double-click.
    await key('P', ['alt']);
    await clickAt(...at(0.1, 0.7));
    await clickAt(...at(0.2, 0.6));
    await clickAt(...at(0.3, 0.75));
    await clickAt(...at(0.4, 0.62), 2);
    list = await items();
    const pathItem = list.find((d) => d.type === 'path');
    check('path: clicks add points, a double-click finishes it', pathItem && pathItem.pts >= 4, JSON.stringify(pathItem));
    await key('Escape');

    // 5. Text note with two lines, then Escape in its text box deselects.
    await key('N', ['alt']);
    await clickAt(...at(0.55, 0.6));
    await run(`(() => { const t = ${V}.q('.draw-bar .db-text'); t.focus(); t.value = 'Line one\\nLine two'; t.dispatchEvent(new Event('input')); })()`);
    await key('Escape');
    const note = await run(`(() => { const d = ${V}.drawings.items.find((x) => x.type === 'note'); return { text: d?.text, selected: ${V}.drawings.selectedId }; })()`);
    check('text note keeps two lines; Escape in its text box deselects', note.text === 'Line one\nLine two' && note.selected === null, JSON.stringify(note));

    // 6. Price level.
    await key('L', ['alt']);
    await clickAt(...at(0.5, 0.15));
    check('Alt+L and a click place a price level', (await items()).some((d) => d.type === 'pricelevel'));
    await key('Escape');

    // 7. Lock all: a drag doesn't move the first Gann box; unlocked it does.
    const before = JSON.stringify((await items())[0].p1);
    await run(`document.querySelector('#tool-lock').click()`);
    await dragFrom(...at(0.25, 0.37), ...at(0.3, 0.42));
    const lockedP1 = JSON.stringify((await items())[0].p1);
    await run(`document.querySelector('#tool-lock').click()`);
    await dragFrom(...at(0.25, 0.37), ...at(0.3, 0.42));
    const unlockedP1 = JSON.stringify((await items())[0].p1);
    check('lock all: dragging does nothing; unlocked, the drawing moves', lockedP1 === before && unlockedP1 !== before, `${before} | ${lockedP1} | ${unlockedP1}`);
    await key('Escape');

    // 8. Hide all and show again; the magnet cycles off → weak → strong → off.
    await run(`document.querySelector('#tool-hide').click()`);
    const hidden = await run(`${V}.drawings.shown.length`);
    await run(`document.querySelector('#tool-hide').click()`);
    const shown = await run(`${V}.drawings.shown.length`);
    check('hide all hides every drawing without deleting them', hidden === 0 && shown === (await items()).length);
    const modes = [];
    for (let i = 0; i < 3; i++) { await run(`document.querySelector('#tool-magnet').click()`); modes.push(await run(`${V}.drawings.magnet`)); }
    check('the magnet cycles weak → strong → off', modes.join() === 'weak,strong,off', modes.join());

    // 9. Long position at 1:2, then a paper order from it.
    await run(`document.querySelector('[data-more="positions"]').click(); document.querySelector('#tool-menu [data-pick="long"]').click()`);
    const last = await run(`${V}.bars.at(-1).close`);
    const yOf = (p) => run(`${V}.main.priceToCoordinate(${p})`);
    const xR = box.x + box.w * 0.8;
    // Esc before the click cancels the tool: the click after it draws nothing.
    await key('Escape');
    const drawnBefore = await run(`${V}.drawings.items.length`);
    await clickAt(xR, box.y + (await yOf(last * 0.97)));
    check('Esc cancels the Long tool: the next click draws nothing', (await run(`${V}.drawings.items.length`)) === drawnBefore);
    await run(`document.querySelector('[data-more="positions"]').click(); document.querySelector('#tool-menu [data-pick="long"]').click()`);
    await clickAt(xR, box.y + (await yOf(last * 0.97))); // one click places the whole position
    const one = await run(`(() => { const d = ${V}.drawings.items.find((x) => x.type === 'long'); const y = (p) => ${V}.main.priceToCoordinate(p);
      return { n: ${V}.drawings.items.length, e: d.p1.price, t: d.p2.price, s: d.p3.price, tool: ${V}.drawings.tool, stopPx: y(d.p3.price) - y(d.p1.price), paneH: ${V}.main.getPane().getHeight() }; })()`);
    const atm = await run(`Number(localStorage.getItem('wickline.atmRatio')) || 1`);
    // The stop is the usual 0.25% unless that is under 14 px (raised to 14 px) or makes the box taller than half the pane.
    const capPx = (0.5 * one.paneH) / (1 + atm);
    check('one click creates the whole long: stop below, target above, stop 14px..cap from the entry, tool released',
      one.n === drawnBefore + 1 && one.s < one.e && one.t > one.e && one.tool === 'cursor' && one.stopPx >= 13.5 && one.stopPx <= Math.max(14, capPx) + 0.5, JSON.stringify({ ...one, atm, capPx }));
    await run(`${V}.q('.draw-bar [data-rr="2"]').click()`);
    const pos = await run(`(() => { const d = ${V}.drawings.items.find((x) => x.type === 'long'); return d && Math.abs(d.p2.price - d.p1.price) / Math.abs(d.p3.price - d.p1.price); })()`);
    check('long position: the 1:2 preset sets reward:risk to 2', Math.abs(pos - 2) < 0.01, String(pos));
    // Dragging the stop above the entry stops one tick from it (real mouse drag on the stop handle).
    const tick = await run(`1 / 10 ** (${V}.meta.precision ?? 2)`);
    await run(`(() => { const d = ${V}.drawings.selected; d.p3.price = d.p1.price * 0.95; d.p2.price = d.p1.price * 1.05; ${V}.drawings._changed(true); })()`); // far enough apart to grab the stop handle
    await wait(150);
    const h = await run(`(() => { const d = ${V}.drawings.selected; const hp = ${V}.drawings._handles(d).find((q) => q[0] === 'p3'); return { x: hp[1], y: hp[2], entryY: ${V}.main.priceToCoordinate(d.p1.price) }; })()`);
    await dragFrom(box.x + h.x, box.y + h.y, box.x + h.x, box.y + h.entryY - 60);
    const dragged = await run(`(() => { const d = ${V}.drawings.items.find((x) => x.type === 'long'); return { e: d.p1.price, s: d.p3.price, t: d.p2.price }; })()`);
    check('dragging a long\'s stop above the entry leaves it one tick below', dragged.s < dragged.e && Math.abs(dragged.e - dragged.s - tick) < tick / 100 && dragged.t > dragged.e, JSON.stringify({ ...dragged, tick }));
    // SPEC 02: a high ratio still fits the pane, a thin box's stop can be grabbed, and the entry can't cross the stop or target.
    const mine = () => run(`(() => { const d = ${V}.drawings.items.at(-1); return { id: d.id, e: d.p1.price, t: d.p2.price, s: d.p3.price }; })()`);
    const px = (price) => run(`${V}.main.priceToCoordinate(${price})`);
    await run(`localStorage.setItem('wickline.atmRatio', '10')`);
    await run(`document.querySelector('[data-more="positions"]').click(); document.querySelector('#tool-menu [data-pick="long"]').click()`);
    await clickAt(box.x + box.w * 0.3, box.y + (await yOf(last)));
    const hi = await mine();
    const paneH = await run(`${V}.main.getPane().getHeight()`);
    const [yT, yS, yE] = [await px(hi.t), await px(hi.s), await px(hi.e)];
    check('a 1:10 one-click long fits inside the pane (box at most half its height)',
      yT >= 0 && yS <= paneH && yS - yT <= 0.5 * paneH + 1 && hi.s < hi.e && hi.t > hi.e, JSON.stringify({ yT, yS, yE, paneH }));
    await run(`localStorage.setItem('wickline.atmRatio', '${atm}')`);
    // Thin box: the stop is 5 px under the entry. Pressing on the stop handle moves the stop, not the entry.
    await run(`(() => { const L = ${V}.drawings; const d = L.items.at(-1); d.p3.price = ${V}.main.coordinateToPrice(${yE + 5}); d.p2.price = d.p1.price + (d.p1.price - d.p3.price); L._changed(true); L.select(null); L.select(d.id); })()`);
    await wait(150);
    const thin = await run(`(() => { const d = ${V}.drawings.items.at(-1); const hp = ${V}.drawings._handles(d).find((q) => q[0] === 'p3'); return { x: hp[1], y: hp[2], s: d.p3.price, e: d.p1.price }; })()`);
    await dragFrom(box.x + thin.x, box.y + thin.y, box.x + thin.x, box.y + thin.y + 40);
    const thin2 = await mine();
    check('on a 5px box, dragging the stop handle moves the stop and leaves the entry', thin2.s < thin.s && Math.abs(thin2.e - thin.e) < 1e-9, JSON.stringify({ before: thin, after: thin2 }));
    // The entry handle dragged below the stop leaves the entry one tick above it.
    await run(`(() => { const L = ${V}.drawings; const d = L.items.at(-1); d.p3.price = d.p1.price * 0.95; d.p2.price = d.p1.price * 1.05; L._changed(true); L.select(null); L.select(d.id); })()`);
    await wait(150);
    const ent = await run(`(() => { const d = ${V}.drawings.items.at(-1); const hp = ${V}.drawings._handles(d).find((q) => q[0] === 'p1'); return { x: hp[1], y: hp[2], stopY: ${V}.main.priceToCoordinate(d.p3.price), s: d.p3.price }; })()`);
    await dragFrom(box.x + ent.x, box.y + ent.y, box.x + ent.x, box.y + ent.stopY + 60);
    const ent2 = await mine();
    check('dragging a long\'s entry below its stop leaves it one tick above the stop', ent2.e > ent2.s && Math.abs(ent2.e - ent2.s - tick) < tick / 100 && Math.abs(ent2.s - ent.s) < 1e-9, JSON.stringify({ ...ent2, tick }));
    await run(`${V}.drawings.deleteSelected()`);
    await run(`(() => { const d = ${V}.drawings.items.find((x) => x.type === 'long'); ${V}.drawings.select(d.id); })()`);
    await wait(150);
    // Put the stop back (1:2 again) so the order below is the usual one.
    await run(`(() => { const d = ${V}.drawings.items.find((x) => x.type === 'long'); d.p3.price = d.p1.price - (d.p2.price - d.p1.price) / 2; ${V}.drawings._changed(true); ${V}.drawings.select(d.id); })()`);

    // A saved position with its stop on the wrong side: "Paper order" explains and places nothing.
    const orders = () => run(`(JSON.parse(localStorage.getItem('wickline.paper') || '{}').orders || []).length`);
    const ordersBefore = await orders();
    await run(`(() => { const d = ${V}.drawings.items.find((x) => x.type === 'long'); ${V}.__goodStop = d.p3.price; d.p3.price = d.p1.price + 1; ${V}.drawings._changed(true); ${V}.showDrawBar(d); })()`); // edited in place, so refresh the bar by hand
    await wait(200);
    check('an invalid position greys out "Paper order"', await run(`${V}.q('.draw-bar [data-db="order"]').getAttribute('aria-disabled') === 'true'`));
    await run(`${V}.q('.draw-bar [data-db="order"]').click()`);
    await wait(400);
    const toastTxt = await run(`[...document.querySelectorAll('[class*=toast]')].map((e) => e.textContent).join(' ')`);
    check('…it only shows a toast and places no order', /wrong side/i.test(toastTxt) && (await orders()) === ordersBefore, `${toastTxt} / ${await orders()} vs ${ordersBefore}`);
    await run(`(() => { const d = ${V}.drawings.items.find((x) => x.type === 'long'); d.p3.price = ${V}.__goodStop; ${V}.drawings._changed(true); ${V}.showDrawBar(d); })()`);
    await wait(200);

    // The distance unit is one shared preference that survives (it is saved), and the chips follow it.
    await run(`(() => { const u = ${V}.q('.draw-bar [data-unit]'); u.value = 'ticks'; u.dispatchEvent(new Event('change')); })()`);
    check('the unit selector saves the choice for every position', await run(`localStorage.getItem('wickline.posUnit')`) === 'ticks');
    await run(`(() => { const u = ${V}.q('.draw-bar [data-unit]'); u.value = 'auto'; u.dispatchEvent(new Event('change')); })()`);

    await run(`${V}.q('.draw-bar [data-db="order"]').click()`);
    await wait(300);
    const order = await run(`(() => { const p = JSON.parse(localStorage.getItem('wickline.paper') || '{}'); return (p.orders || [])[0] || null; })()`);
    check('"Paper order" places a buy limit with the stop and target', order && order.side === 'buy' && order.type === 'limit' && order.sl != null && order.tp != null, JSON.stringify(order));
    await key('Escape');

    // 10. Right-click: paper buy/sell at the price, and Post on X.
    const [mx, my] = at(0.5, 0.1);
    win.webContents.sendInputEvent({ type: 'mouseDown', x: Math.round(mx), y: Math.round(my), button: 'right', clickCount: 1 });
    win.webContents.sendInputEvent({ type: 'mouseUp', x: Math.round(mx), y: Math.round(my), button: 'right', clickCount: 1 });
    await wait(300);
    const menu = await run(`[...document.querySelectorAll('#chart-menu [data-cm]')].map((b) => b.dataset.cm)`);
    check('right-click menu has buy/sell paper orders and Post on X', ['buy', 'sell', 'share-x'].every((k) => menu.includes(k)), menu.join());
    await run(`document.querySelector('#chart-menu [data-cm="share-x"]').click()`);
    await wait(500);
    const share = await run(`({ open: !document.querySelector('#share-modal').hidden, img: document.querySelector('#share-img').src.startsWith('data:image/png'), text: document.querySelector('#share-text').value })`);
    check('Post on X shows the chart image and a prepared text', share.open && share.img && share.text.includes('$AAPL'), JSON.stringify(share));
    await run(`document.querySelector('#share-form').requestSubmit()`);
    await wait(500);
    check('…and opens X with that text (the person posts it)', opened.some((u) => u.startsWith('https://x.com/intent/post?text=') && decodeURIComponent(u).includes('$AAPL')), opened.join());
    await run(`document.querySelector('#share-modal .close').click()`);

    // 11. Alert repeat.
    await run(`document.querySelector('#alert-btn').click()`);
    await wait(200);
    await run(`(() => { document.querySelector('#al-repeat').value = 'every'; document.querySelector('#alert-form').requestSubmit(); })()`);
    const alert = await run(`JSON.parse(localStorage.getItem('wickline.alerts') || '[]')[0]`);
    check('an alert saves its repeat option', alert?.repeat === 'every' && alert.active === true, JSON.stringify(alert));

    // 12. Drawings survive a reload.
    const n = (await items()).length;
    await win.loadURL(`${origin}/?e2e&reload=1#s=${encodeURIComponent('YAHOO:AAPL')}&tf=1D`);
    for (let i = 0; i < 40; i++) { await wait(500); if (await run(`!!window.__wickline && ${V}.bars.length > 50`)) break; }
    check('all drawings are still there after a reload', (await items()).length === n, `${n}`);

    check('no errors in the console', errors.length === 0, errors.slice(0, 3).join(' | '));
  } catch (e) {
    check('test run', false, e.stack);
  }

  console.log(failed ? `\n${failed} failed` : '\nall passed');
  server.close();
  app.exit(failed ? 1 : 0);
});
