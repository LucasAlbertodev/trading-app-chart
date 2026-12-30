// Frontend unit tests for the drawing tools v2 (public/js/draw-tools.js, drawings.js) and alert
// repeat (alerts.js): styles, templates, magnet, Gann box, path, notes, price levels, lock/hide,
// position risk:reward ("ATM") and visual paper orders. The chart is simulated (no browser).
// Run: node test/draw-tools.test.mjs
import assert from 'node:assert/strict';

// --- a tiny browser for the modules -------------------------------------------------
const mem = {};
globalThis.localStorage = {
  getItem: (k) => (k in mem ? mem[k] : null),
  setItem: (k, v) => { mem[k] = String(v); },
  removeItem: (k) => { delete mem[k]; },
  clear: () => { for (const k of Object.keys(mem)) delete mem[k]; },
};
globalThis.window = globalThis.window || { addEventListener() {} };

const tools = await import('../public/js/draw-tools.js');
const { DrawingLayer, TOOLS } = await import('../public/js/drawings.js');
const { fireDecision, REPEAT_COOLDOWN_MS } = await import('../public/js/alerts.js');

let failed = 0;
const test = (name, fn) => {
  try { fn(); console.log(`  ok   ${name}`); } catch (e) { failed++; console.log(`  FAIL ${name}\n       ${e.stack.split('\n').slice(0, 3).join('\n       ')}`); }
};
const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} ≈ ${b}`);

// A chart where bar i is at x = 100 + 10·i and price p is at y = p (no flips, easy to reason about).
const T0 = 1_700_000_000;
const BARS = Array.from({ length: 50 }, (_, i) => ({ time: T0 + i * 60, open: 100 + i, high: 110 + i, low: 90 + i, close: 105 + i }));
function layer(key = 'X') {
  const L = new DrawingLayer({ formatPrice: (p) => p.toFixed(2), onToolChange: () => {} });
  L.chart = {
    timeScale: () => ({
      logicalToCoordinate: (l) => (Number.isInteger(l) ? 100 + l * 10 : 0),
      coordinateToLogical: (x) => (x - 100) / 10,
      width: () => 600,
    }),
  };
  L.series = { priceToCoordinate: (p) => p, coordinateToPrice: (y) => y };
  L.setContext(key, 60, 'm', 0);
  L.setBars(BARS);
  return L;
}
const click = (L, x, y) => L.handleClick({ point: { x, y } });

console.log('Styles and templates');
test('only valid style values are kept', () => {
  assert.deepEqual(tools.cleanStyle({ color: '#00BCD4', width: 3, dash: 'dotted', textSize: 16, bg: true, evil: '<x>' }),
    { color: '#00BCD4', width: 3, dash: 'dotted', textSize: 16, bg: true });
  assert.deepEqual(tools.cleanStyle({ color: 'red', width: 9, dash: 'wavy', textSize: 99, bg: 'yes' }), {});
});

test('templates: save, list, default, remove', () => {
  localStorage.clear();
  assert.deepEqual(tools.templates.list('trend'), []);
  assert.equal(tools.templates.save('trend', '  Support  ', { color: '#34B886', width: 3 }), 'Support');
  assert.equal(tools.templates.save('trend', '', { width: 1 }), null, 'a name is required');
  tools.templates.save('trend', 'Resistance', { color: '#EC5246', width: 2, dash: 'dashed' });
  assert.deepEqual(tools.templates.list('trend').map((x) => x.name), ['Resistance', 'Support']);
  tools.templates.setDefault('trend', 'Support');
  assert.deepEqual(tools.templates.defaultStyle('trend'), { color: '#34B886', width: 3 });
  tools.templates.setDefault('trend', 'missing');
  assert.equal(tools.templates.defaultName('trend'), null, 'unknown name clears the default');
  tools.templates.setDefault('trend', 'Support');
  tools.templates.remove('trend', 'Support');
  assert.equal(tools.templates.defaultName('trend'), null, 'removing the default clears it');
  assert.deepEqual(tools.templates.list('rect'), [], 'templates are per tool');
});

test('a new drawing starts with its tool\'s default template', () => {
  localStorage.clear();
  tools.templates.save('gann', 'Cyan', { color: '#00BCD4', width: 3 });
  tools.templates.setDefault('gann', 'Cyan');
  const L = layer();
  L.setTool('gann');
  click(L, 120, 150); click(L, 200, 120);
  assert.equal(L.items.length, 1);
  assert.deepEqual([L.items[0].type, L.items[0].color, L.items[0].width], ['gann', '#00BCD4', 3]);
  L.applyStyle({ color: '#FF9800', dash: 'dotted' });
  assert.deepEqual([L.items[0].color, L.items[0].dash, L.items[0].width], ['#FF9800', 'dotted', 3]);
});

console.log('Magnet');
test('weak magnet snaps near open/high/low/close only; strong always', () => {
  const bar = { open: 100, high: 110, low: 90, close: 105 };
  const id = (p) => p;
  assert.equal(tools.magnetPrice(bar, 108, 108, id, 'weak'), 110);
  assert.equal(tools.magnetPrice(bar, 140, 140, id, 'weak'), 140, 'too far: no snap');
  assert.equal(tools.magnetPrice(bar, 140, 140, id, 'strong'), 110);
  assert.equal(tools.magnetPrice(bar, 108, 108, id, 'off'), 108);
  assert.equal(tools.magnetPrice(null, 108, 108, id, 'strong'), 108);
});

test('drawing points snap with the magnet on, not off', () => {
  localStorage.clear();
  const L = layer();
  L.setMagnet('strong');
  L.setTool('hline');
  click(L, 130, 113); // bar 3: high 113
  assert.equal(L.items[0].p1.price, 113);
  L.setMagnet('off');
  L.setTool('hline');
  click(L, 130, 108.5);
  assert.equal(L.items[1].p1.price, 108.5);
});

console.log('New tools');
test('Gann box: levels, labels and hit inside', () => {
  assert.deepEqual(tools.GANN_LEVELS.map(tools.gannLabel), ['0', '1/4', '1/3', '1/2', '2/3', '3/4', '1']);
  localStorage.clear();
  const L = layer();
  L.setTool('gann');
  click(L, 120, 100); click(L, 220, 160);
  const id = L.items[0].id;
  assert.equal(L.hitTest(170, 130), id);
  assert.equal(L.hitTest(300, 130), null);
});

test('path: clicks add points, a click on the last point finishes it', () => {
  localStorage.clear();
  const L = layer();
  L.setTool('path');
  click(L, 100, 100); click(L, 150, 140); click(L, 200, 110);
  assert.equal(L.items.length, 0, 'still drawing');
  click(L, 200, 110); // double-click: same point again
  assert.equal(L.items.length, 1);
  const d = L.items[0];
  assert.equal(d.pts.length, 3);
  assert.deepEqual([d.p1.price, d.p2.price], [100, 110]);
  assert.equal(L.tool, 'cursor');
  assert.equal(L.hitTest(125, 120), d.id, 'on the first segment');
  assert.equal(L.hitTest(125, 160), null);
});

test('path: Enter finishes, Escape keeps 2+ points, a single point is discarded', () => {
  localStorage.clear();
  const L = layer();
  L.setTool('path');
  click(L, 100, 100); click(L, 150, 140);
  assert.equal(L.finish(), true);
  assert.equal(L.items[0].pts.length, 2);
  L.setTool('path');
  click(L, 100, 100); click(L, 150, 140);
  assert.equal(L.cancel(), true);
  assert.equal(L.items.length, 2, 'Escape keeps it');
  L.setTool('path');
  click(L, 100, 100);
  L.finish();
  assert.equal(L.items.length, 2, 'one point is not a path');
});

test('path: dragging a point or the whole path', () => {
  localStorage.clear();
  const L = layer();
  L.setTool('path');
  click(L, 100, 100); click(L, 150, 140); click(L, 200, 110); L.finish();
  const d = L.items[0];
  assert.equal(L.beginDrag(150, 140), true, 'drag the middle point');
  L.dragMove(160, 150); L.endDrag();
  assert.deepEqual([d.pts[1].price, L.logicalFromTime(d.pts[1].time)], [150, 6]);
  assert.equal(L.beginDrag(125, 120), true, 'drag the body');
  L.dragMove(135, 125); L.endDrag();
  assert.equal(d.pts[0].price, 105);
  assert.equal(L.logicalFromTime(d.pts[0].time), 1);
});

test('text note, price note and price level', () => {
  localStorage.clear();
  const L = layer();
  L.setTool('note');
  click(L, 200, 150);
  const note = L.items[0];
  assert.equal(note.type, 'note');
  assert.ok(note.text);
  assert.ok(note.p2.price < note.p1.price && L.logicalFromTime(note.p2.time) > L.logicalFromTime(note.p1.time), 'box up and to the right');
  L.setTool('pricenote');
  click(L, 150, 120); click(L, 220, 90);
  assert.deepEqual([L.items[1].type, L.items[1].p1.price, L.items[1].p2.price], ['pricenote', 120, 90]);
  L.setTool('pricelevel');
  click(L, 300, 133);
  assert.equal(L.items[2].type, 'pricelevel');
  assert.equal(L._axisViews.length, 1, 'price level shows its price on the axis');
  assert.equal(L.hitTest(500, 133), L.items[2].id);
  for (const t of ['path', 'gann', 'note', 'pricenote', 'pricelevel']) assert.ok(TOOLS[t].label, `${t} has a label`);
});

console.log('Lock and hide');
test('a locked drawing can be selected but not moved; lock all too', () => {
  localStorage.clear();
  const L = layer();
  L.setTool('trend');
  click(L, 100, 100); click(L, 200, 100);
  const d = L.items[0];
  d.locked = true;
  assert.equal(L.beginDrag(150, 100), false);
  assert.equal(L.selectedId, d.id, 'selected');
  d.locked = false;
  L.setLockAll(true);
  assert.equal(L.isLocked(d), true);
  assert.equal(L.beginDrag(150, 100), false);
  L.setLockAll(false);
  assert.equal(L.beginDrag(150, 100), true);
  L.endDrag();
});

test('hide all: nothing shown or clickable, nothing deleted', () => {
  localStorage.clear();
  const L = layer();
  L.setTool('hline');
  click(L, 120, 100);
  L.setHideAll(true);
  assert.equal(L.shown.length, 0);
  assert.equal(L.hitTest(120, 100), null);
  assert.equal(L.items.length, 1);
  L.setHideAll(false);
  assert.equal(L.shown.length, 1);
});

console.log('Positions (ATM) and visual orders');
test('risk:reward maths', () => {
  assert.equal(tools.stopFor(100, 110, 2), 95);
  assert.equal(tools.stopFor(100, 90, 2), 105, 'short: stop above');
  assert.equal(tools.targetFor(100, 95, 3), 115);
  assert.equal(tools.ratioOf({ p1: { price: 100 }, p2: { price: 115 }, p3: { price: 95 } }), 3);
  localStorage.clear();
  assert.equal(tools.atmRatio.get(), 1, 'default 1:1');
  tools.atmRatio.set(2.5);
  assert.equal(tools.atmRatio.get(), 2.5);
  tools.atmRatio.set(999);
  assert.equal(tools.atmRatio.get(), 2.5, 'out of range is ignored');
});

test('one click places a position: 0.25% stop, target at the chosen ratio, mirrored for a short', () => {
  localStorage.clear();
  const L = layer();
  L.setTool('long');
  click(L, 150, 200); // entry 200 at bar 5
  assert.equal(L.items.length, 1, 'one click is enough');
  assert.equal(L.pending, null, 'nothing waits for a second click');
  const d = L.items[0];
  assert.equal(d.type, 'long');
  assert.equal(d.p1.price, 200);
  near(d.p3.price, 199.5);
  near(d.p2.price, 200.5, 1e-9);
  assert.equal(d.p3.time, d.p1.time, 'the stop sits under the entry');
  assert.ok(d.p2.time > d.p1.time, 'the box has a width to the right');
  assert.equal(L.tool, 'cursor', 'the tool is released after drawing');
  assert.equal(L.selectedId, d.id, 'and the new position is selected');
  L.setTool('short');
  click(L, 150, 200);
  const s = L.items[1];
  near(s.p2.price, 199.5);
  near(s.p3.price, 200.5);
});

test('new positions use the chosen ratio; presets move the target', () => {
  localStorage.clear();
  tools.atmRatio.set(2);
  const L = layer();
  L.setTool('long');
  click(L, 150, 200);
  const d = L.items[0];
  near(d.p3.price, 199.5);
  near(d.p2.price, 201, 1e-9);
  near(tools.ratioOf(d), 2);
  L.setSelectedRatio(3);
  near(tools.ratioOf(d), 3);
  near(d.p3.price, 199.5);
  assert.equal(d.p3.price, 199.5, 'the stop stays');
});

test('dragging the stop or target past the entry stops one tick from it', () => {
  localStorage.clear();
  const wide = (type) => {
    localStorage.clear(); // layers share one storage key: start from an empty chart
    const L = layer();
    L.getTick = () => 0.5;
    L.setTool(type);
    click(L, 150, 200); // entry 200 at bar 5
    const d = L.items[0];
    // A wide box so the handles are far apart: target and stop 20 away on their own sides.
    const up = type === 'long';
    d.p2 = { ...d.p2, price: up ? 220 : 180 };
    d.p3 = { ...d.p3, price: up ? 180 : 220 };
    return { L, d, x2: 100 + 10 * Math.round(L.logicalFromTime(d.p2.time)) };
  };
  // Long: the stop dragged above the entry.
  let x2;
  let { L, d } = wide('long');
  assert.equal(L.beginDrag(150, 180), true, 'grab the stop');
  L.dragMove(150, 230); L.endDrag();
  assert.equal(d.p3.price, 199.5, 'stop clamped just below the entry');
  assert.equal(d.p3.time, d.p1.time);
  assert.equal(d.p2.price, 220, 'the target did not move');
  // Long: the target dragged below the entry.
  ({ L, d, x2 } = wide('long'));
  assert.equal(L.beginDrag(x2, 220), true, 'grab the target');
  L.dragMove(x2, 150); L.endDrag();
  assert.equal(d.p2.price, 200.5, 'target clamped just above the entry');
  assert.equal(d.p3.price, 180);
  // Valid drags are free.
  ({ L, d, x2 } = wide('long'));
  L.beginDrag(x2, 220); L.dragMove(x2, 260); L.endDrag();
  assert.equal(d.p2.price, 260, 'a valid target moves freely');
  L.beginDrag(150, 180); L.dragMove(150, 170); L.endDrag();
  assert.equal(d.p3.price, 170, 'a valid stop moves freely');
  // Short: mirrored.
  ({ L, d, x2 } = wide('short'));
  L.beginDrag(150, 220); L.dragMove(150, 150); L.endDrag();
  assert.equal(d.p3.price, 200.5, 'short: stop clamped just above the entry');
  L.beginDrag(x2, 180); L.dragMove(x2, 250); L.endDrag();
  assert.equal(d.p2.price, 199.5, 'short: target clamped just below the entry');
  // The ratio presets keep working on a clamped position.
  L.setSelectedRatio(2);
  assert.ok(tools.levelsValid('short', { entry: d.p1.price, target: d.p2.price, stop: d.p3.price }));
});

test('a position becomes a market, limit or stop paper order', () => {
  const long = { type: 'long', p1: { price: 100 }, p2: { price: 110 }, p3: { price: 95 } };
  assert.deepEqual(tools.orderForPosition(long, 105), { side: 'buy', type: 'limit', price: 100, sl: 95, tp: 110 });
  assert.equal(tools.orderForPosition(long, 98).type, 'stop');
  assert.deepEqual(tools.orderForPosition(long, 100), { side: 'buy', type: 'market', price: null, sl: 95, tp: 110 });
  const short = { type: 'short', p1: { price: 100 }, p2: { price: 90 }, p3: { price: 105 } };
  assert.equal(tools.orderForPosition(short, 98).type, 'limit');
  assert.equal(tools.orderTypeAt('buy', 95, 100), 'limit');
  assert.equal(tools.orderTypeAt('buy', 105, 100), 'stop');
  assert.equal(tools.orderTypeAt('sell', 105, 100), 'limit');
  assert.equal(tools.orderTypeAt('sell', 95, 100), 'stop');
});

console.log('Alert repeat');
test('once stops; every waits a minute; daily once per day', () => {
  const now = Date.parse('2026-11-28T15:00:00');
  assert.deepEqual(fireDecision({ repeat: 'once' }, now), { fire: true, keep: false });
  assert.deepEqual(fireDecision({}, now), { fire: true, keep: false }, 'old alerts behave as before');
  assert.deepEqual(fireDecision({ repeat: 'every' }, now), { fire: true, keep: true });
  assert.equal(fireDecision({ repeat: 'every', triggeredAt: now - 10_000 }, now).fire, false);
  assert.equal(fireDecision({ repeat: 'every', triggeredAt: now - REPEAT_COOLDOWN_MS }, now).fire, true);
  assert.equal(fireDecision({ repeat: 'daily', triggeredAt: now - 3_600_000 }, now).fire, false);
  assert.equal(fireDecision({ repeat: 'daily', triggeredAt: now - 86_400_000 }, now).fire, true);
});

console.log('Position units, default levels, valid levels and label spacing');
test('unitFor: pips for forex (JPY pairs 0.01), points for the rest', () => {
  assert.deepEqual(tools.unitFor('CAPITAL:EURUSD'), { id: 'pips', size: 0.0001 });
  assert.deepEqual(tools.unitFor('OANDA:EUR_USD'), { id: 'pips', size: 0.0001 });
  assert.deepEqual(tools.unitFor('LOCAL:EURUSD'), { id: 'pips', size: 0.0001 });
  assert.deepEqual(tools.unitFor('CAPITAL:USDJPY'), { id: 'pips', size: 0.01 });
  assert.deepEqual(tools.unitFor('OANDA:GBP_JPY'), { id: 'pips', size: 0.01 });
  for (const s of ['CAPITAL:US100', 'OANDA:NAS100_USD', 'LOCAL:USATECHIDXUSD', 'CAPITAL:GOLD', 'LOCAL:XAUUSD', 'OANDA:XAU_USD', 'CAPITAL:BTCUSD', 'NASDAQ:AAPL', '', undefined]) {
    assert.deepEqual(tools.unitFor(s), { id: 'pts', size: 1 }, String(s));
  }
});

test('resolveUnit: auto follows the instrument, the others are explicit', () => {
  assert.equal(tools.resolveUnit('auto', 'CAPITAL:US100', 1).id, 'pts');
  assert.equal(tools.resolveUnit('auto', 'CAPITAL:EURUSD', 5).id, 'pips');
  assert.equal(tools.resolveUnit(undefined, 'CAPITAL:EURUSD', 5).id, 'pips', 'no preference is auto');
  assert.deepEqual(tools.resolveUnit('pts', 'CAPITAL:EURUSD', 5), { id: 'pts', size: 1 });
  assert.deepEqual(tools.resolveUnit('ticks', 'CAPITAL:US100', 1), { id: 'ticks', size: 0.1 });
  assert.deepEqual(tools.resolveUnit('pct', 'CAPITAL:US100', 1), { id: 'pct', size: null });
  assert.deepEqual(tools.resolveUnit('pips', 'CAPITAL:USDJPY', 3), { id: 'pips', size: 0.01 });
  assert.equal(tools.resolveUnit('pips', 'CAPITAL:US100', 1).size, 1, 'a pip is 10 ticks outside forex (10 x 0.1)');
});

test('toUnits and formatDistance: the Nasdaq and EUR/USD examples', () => {
  const nas = { precision: 1, entry: 27531.2 };
  const pts = tools.resolveUnit('auto', 'CAPITAL:US100', 1);
  assert.equal(tools.toUnits(27531.2 - 27530.5, pts, nas), 0.7, 'float noise removed');
  assert.equal(tools.formatDistance(0.7, 'pts'), '0.7 pts');
  assert.equal(tools.formatDistance(tools.toUnits(33.29, pts, nas), 'pts'), '33.3 pts');
  const fx = tools.resolveUnit('auto', 'CAPITAL:EURUSD', 5);
  assert.equal(tools.formatDistance(tools.toUnits(1.15124 - 1.15, fx, { entry: 1.15 }), 'pips'), '12.4 pips');
  const jpy = tools.resolveUnit('auto', 'CAPITAL:USDJPY', 3);
  assert.equal(tools.toUnits(0.25, jpy, { entry: 150 }), 25, 'USD/JPY pips are 0.01');
  const ticks = tools.resolveUnit('ticks', 'CAPITAL:US100', 1);
  assert.equal(tools.formatDistance(tools.toUnits(0.7, ticks, nas), 'ticks'), '7 ticks');
  assert.equal(tools.formatDistance(1, 'ticks'), '1 tick');
  const pct = tools.resolveUnit('pct', 'CAPITAL:US100', 1);
  assert.equal(tools.formatDistance(tools.toUnits(68.8, pct, { entry: 27520 }), 'pct'), '0.25%');
  assert.equal(tools.toUnits(-5, pts, nas), 5, 'distances are unsigned');
  assert.equal(tools.toUnits(5, pct, { entry: 0 }), null);
  assert.equal(tools.toUnits(NaN, pts, nas), null);
  assert.equal(tools.formatDistance(null, 'pts'), '—');
  assert.equal(tools.formatDistance(0.03, 'pts'), '0.03 pts', 'a few ticks never read as 0.0');
  assert.equal(tools.formatDistance(0.85, 'pts'), '0.85 pts', 'under 1: two decimals');
  assert.equal(tools.formatDistance(1.85, 'pts'), '1.9 pts', 'half rounds up, not down to 1.8');
  assert.equal(tools.formatDistance(7, 'pts'), '7.0 pts', 'the spec example is unchanged');
  assert.equal(tools.formatDistance(0.5, 'pips'), '0.5 pips', 'a trailing zero under 1 is dropped');
});

test('posUnit: defaults to auto, keeps a valid choice, ignores junk', () => {
  localStorage.clear();
  assert.equal(tools.posUnit.get(), 'auto');
  tools.posUnit.set('pips');
  assert.equal(tools.posUnit.get(), 'pips');
  tools.posUnit.set('furlongs');
  assert.equal(tools.posUnit.get(), 'pips', 'an unknown unit is ignored');
  localStorage.setItem('wickline.posUnit', 'bogus');
  assert.equal(tools.posUnit.get(), 'auto', 'a corrupt saved value falls back to auto');
  localStorage.clear();
});

test('formatMoney: distance x size, signed, "" when the size is unknown', () => {
  assert.equal(tools.formatMoney(-33.29, 3), '-$99.87', 'the spec example: quantity 3, stop 33.29 away');
  assert.equal(tools.formatMoney(8.2167, 3), '+$24.65');
  assert.equal(tools.formatMoney(1500, 10), '+$15,000.00');
  assert.equal(tools.formatMoney(0.03, 0.1), '+$0.00');
  assert.equal(tools.formatMoney(5, 0), '');
  assert.equal(tools.formatMoney(5, undefined), '');
  assert.equal(tools.formatMoney(NaN, 2), '');
});

test('defaultLevels: 0.25% stop and the ATM ratio for the target, mirrored for a short', () => {
  const l = tools.defaultLevels('long', 20000, 1);
  assert.deepEqual([l.stop, l.target], [19950, 20050]);
  const l2 = tools.defaultLevels('long', 20000, 2);
  assert.deepEqual([l2.stop, l2.target], [19950, 20100]);
  const s = tools.defaultLevels('short', 20000, 3);
  assert.deepEqual([s.stop, s.target], [20050, 19850]);
  assert.deepEqual(tools.defaultLevels('long', 100, 0), tools.defaultLevels('long', 100, 1), 'a bad ratio falls back to 1:1');
  const c = tools.defaultLevels('long', 20000, 1, 1);
  assert.deepEqual([c.stop, c.target], [19800, 20200]);
});

test('clampLevels: stop and target stay on their sides, one tick from the entry', () => {
  const at = (type, target, stop) => tools.clampLevels(type, { entry: 100, target, stop }, 0.5);
  assert.deepEqual(at('long', 110, 95), { entry: 100, target: 110, stop: 95 }, 'valid levels are untouched');
  assert.deepEqual(at('long', 110, 103), { entry: 100, target: 110, stop: 99.5 }, 'stop above the entry');
  assert.deepEqual(at('long', 90, 95), { entry: 100, target: 100.5, stop: 95 }, 'target below the entry');
  assert.deepEqual(at('long', 100, 100), { entry: 100, target: 100.5, stop: 99.5 }, 'on the entry');
  assert.deepEqual(at('short', 90, 105), { entry: 100, target: 90, stop: 105 });
  assert.deepEqual(at('short', 90, 97), { entry: 100, target: 90, stop: 100.5 }, 'short: stop below the entry');
  assert.deepEqual(at('short', 120, 105), { entry: 100, target: 99.5, stop: 105 }, 'short: target above the entry');
  assert.deepEqual(tools.clampLevels('long', { entry: 100, target: 90, stop: 110 }, 0), { entry: 100, target: 100, stop: 100 }, 'no tick known');
});

test('levelsValid: flags a saved position with its levels on the wrong side', () => {
  assert.equal(tools.levelsValid('long', { entry: 100, target: 110, stop: 95 }), true);
  assert.equal(tools.levelsValid('short', { entry: 100, target: 90, stop: 105 }), true);
  assert.equal(tools.levelsValid('long', { entry: 27531.2, target: 27530.5, stop: 27531.4 }), false, 'the screenshot case');
  assert.equal(tools.levelsValid('short', { entry: 100, target: 110, stop: 95 }), false);
  assert.equal(tools.levelsValid('long', { entry: 100, target: 100, stop: 95 }), false, 'target on the entry');
});

test('spreadChips: never closer than the gap, inside the chart, same chips in the same order', () => {
  const gap = 20;
  assert.deepEqual(tools.spreadChips([100, 50, 150], gap, 0, 400), [100, 50, 150], 'far apart: unchanged');
  const close = tools.spreadChips([100, 98, 101], gap, 0, 400); // entry, target, stop at almost the same y
  const sorted = [...close].sort((a, b) => a - b);
  for (let i = 1; i < 3; i++) assert.ok(sorted[i] - sorted[i - 1] >= gap - 1e-9, `gap ${close}`);
  assert.ok(close[1] < close[0] && close[0] < close[2], `keeps their vertical order ${close}`);
  const equal = tools.spreadChips([100, 100, 100], gap, 0, 400);
  assert.ok(equal[0] < equal[1] && equal[1] < equal[2], `ties keep entry, target, stop ${equal}`);
  const low = tools.spreadChips([390, 395, 399], gap, 10, 400);
  assert.ok(Math.max(...low) <= 400 && Math.min(...low) >= 10, `inside the bottom edge ${low}`);
  assert.ok(low[1] - low[0] >= gap && low[2] - low[1] >= gap, `still spaced at the bottom ${low}`);
  const high = tools.spreadChips([0, 2, 4], gap, 10, 400);
  assert.ok(Math.min(...high) >= 10 && Math.max(...high) - Math.min(...high) >= 2 * gap - 1e-9, `inside the top edge ${high}`);
  const tight = tools.spreadChips([5, 6, 7], gap, 0, 30); // 3 chips do not fit in 30px with a 20px gap
  assert.equal(tight[0], 0, 'stacked from the top');
  assert.ok(tight[1] - tight[0] >= gap && tight[2] - tight[1] >= gap, `still spaced ${tight}`);
  assert.deepEqual(tools.spreadChips([], gap, 0, 100), []);
  assert.deepEqual(tools.spreadChips([50], gap, 0, 100), [50]);
});

test('layoutChipColumn: one column right of the box, in order, spaced, inside the chart', () => {
  const base = { chartWidth: 800, widths: [120, 140, 130], gap: 24, top: 12, bottom: 400 };
  // A long on a small box: target above the entry, stop below, 3px apart. Slots are still top to bottom.
  const a = tools.layoutChipColumn({ ...base, boxRight: 300, levelYs: [200, 197, 203] });
  assert.equal(a.left, 308, 'just right of the box');
  assert.ok(a.ys[1] - a.ys[0] >= 24 && a.ys[2] - a.ys[1] >= 24, `spaced ${a.ys}`);
  assert.ok(a.ys[0] < a.ys[1] && a.ys[1] < a.ys[2], 'always Entry, Target, Stop from top to bottom');
  // Far apart levels: the column follows their vertical span.
  const b = tools.layoutChipColumn({ ...base, boxRight: 300, levelYs: [200, 100, 300] });
  assert.deepEqual(b.ys, [100, 200, 300]);
  // The box reaches the right edge: the column is pulled back inside the chart.
  const c = tools.layoutChipColumn({ ...base, boxRight: 780, levelYs: [200, 100, 300] });
  assert.equal(c.left, 800 - 4 - 140);
  // Levels near the bottom edge stay inside it.
  const d = tools.layoutChipColumn({ ...base, boxRight: 300, levelYs: [395, 399, 405] });
  assert.ok(Math.max(...d.ys) <= 400 && d.ys[1] - d.ys[0] >= 24, `inside ${d.ys}`);
});

console.log(failed ? `\n${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
