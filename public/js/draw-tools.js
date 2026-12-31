// Drawing helpers with no chart or DOM: styles, templates, the magnet, Gann levels, path
// geometry and position risk:reward ("ATM") maths. Unit-tested in test/draw-tools.test.mjs.

// --- styles --------------------------------------------------------------------
/** The style properties a drawing (and a template) can have. */
export const STYLE_KEYS = ['color', 'width', 'dash', 'textSize', 'bg'];
export const WIDTHS = [1, 2, 3, 4];
export const DASHES = { solid: [], dashed: [6, 4], dotted: [2, 3] };
export const TEXT_SIZES = [11, 13, 14, 16, 20, 24];
/** Tools that show text, and so have a text size (and background for text and notes). */
export const TEXT_TOOLS = new Set(['text', 'note', 'pricenote', 'pricelevel']);

/** Only valid style values: anything else is dropped. */
export function cleanStyle(s = {}) {
  const out = {};
  if (typeof s.color === 'string' && /^#[0-9a-f]{6}$/i.test(s.color)) out.color = s.color;
  if (WIDTHS.includes(Number(s.width))) out.width = Number(s.width);
  if (Object.hasOwn(DASHES, s.dash)) out.dash = s.dash;
  if (TEXT_SIZES.includes(Number(s.textSize))) out.textSize = Number(s.textSize);
  if (typeof s.bg === 'boolean') out.bg = s.bg;
  return out;
}

/** The style part of a drawing. */
export const styleOf = (d) => cleanStyle(Object.fromEntries(STYLE_KEYS.map((k) => [k, d[k]])));

// --- templates -------------------------------------------------------------------
// Saved per tool type: { list: { [type]: [{ name, style }] }, defaults: { [type]: name } }.
const TPL_KEY = 'wickline.drawTemplates';
const ls = () => (typeof localStorage !== 'undefined' ? localStorage : null);

function readTemplates() {
  try {
    const raw = JSON.parse(ls()?.getItem(TPL_KEY) || 'null');
    if (raw && typeof raw === 'object') return { list: raw.list || {}, defaults: raw.defaults || {} };
  } catch { /* fresh */ }
  return { list: {}, defaults: {} };
}
function writeTemplates(t) { try { ls()?.setItem(TPL_KEY, JSON.stringify(t)); } catch { /* full */ } }

export const templates = {
  /** [{ name, style }] saved for a tool type. */
  list(type) { return readTemplates().list[type] || []; },
  /** Saves (or replaces) a template from a drawing's style. Returns its cleaned name, or null. */
  save(type, name, style) {
    const n = String(name || '').trim().slice(0, 40);
    if (!n) return null;
    const t = readTemplates();
    const list = (t.list[type] || []).filter((x) => x.name !== n);
    list.push({ name: n, style: cleanStyle(style) });
    t.list[type] = list.sort((a, b) => a.name.localeCompare(b.name));
    writeTemplates(t);
    return n;
  },
  remove(type, name) {
    const t = readTemplates();
    t.list[type] = (t.list[type] || []).filter((x) => x.name !== name);
    if (t.defaults[type] === name) delete t.defaults[type];
    writeTemplates(t);
  },
  get(type, name) { return this.list(type).find((x) => x.name === name)?.style || null; },
  /** The template new drawings of this type start with (null = the tool's own look). */
  setDefault(type, name) {
    const t = readTemplates();
    if (name && (t.list[type] || []).some((x) => x.name === name)) t.defaults[type] = name;
    else delete t.defaults[type];
    writeTemplates(t);
  },
  defaultName(type) { return readTemplates().defaults[type] || null; },
  defaultStyle(type) { const n = this.defaultName(type); return n ? this.get(type, n) : null; },
};

// --- magnet ---------------------------------------------------------------------
export const MAGNET_MODES = ['off', 'weak', 'strong'];
/** px within which the weak magnet snaps. */
export const MAGNET_PX = 14;

/**
 * Price a drawing point snaps to: the bar's open, high, low or close nearest to the pointer.
 * weak: only when that price is within MAGNET_PX pixels of the pointer; strong: always.
 * toY(price) → pixel y. Returns the original price when nothing snaps.
 */
export function magnetPrice(bar, price, y, toY, mode) {
  if (!bar || mode === 'off' || !mode) return price;
  let best = null, bestD = Infinity;
  for (const p of [bar.open, bar.high, bar.low, bar.close]) {
    const py = toY(p);
    if (py == null || !Number.isFinite(p)) continue;
    const d = Math.abs(py - y);
    if (d < bestD) { best = p; bestD = d; }
  }
  if (best == null) return price;
  return mode === 'strong' || bestD <= MAGNET_PX ? best : price;
}

// --- Gann box --------------------------------------------------------------------
/** Divisions of a Gann box, on both price and time. */
export const GANN_LEVELS = [0, 0.25, 1 / 3, 0.5, 2 / 3, 0.75, 1];
export const gannLabel = (l) => ({ 0: '0', 0.25: '1/4', 0.5: '1/2', 0.75: '3/4', 1: '1' })[l] ?? (l < 0.5 ? '1/3' : '2/3');

// --- geometry ---------------------------------------------------------------------
export function distToSegment(px, py, x1, y1, x2, y2) {
  const dx = x2 - x1, dy = y2 - y1;
  const len2 = dx * dx + dy * dy;
  const t = len2 ? Math.max(0, Math.min(1, ((px - x1) * dx + (py - y1) * dy) / len2)) : 0;
  return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
}

/** Distance from (x, y) to a polyline [[x, y], …] (null points are skipped). */
export function distToPath(pts, x, y) {
  const ok = pts.filter(([a, b]) => a != null && b != null);
  if (ok.length === 1) return Math.hypot(x - ok[0][0], y - ok[0][1]);
  let m = Infinity;
  for (let i = 1; i < ok.length; i++) m = Math.min(m, distToSegment(x, y, ok[i - 1][0], ok[i - 1][1], ok[i][0], ok[i][1]));
  return m;
}

// --- positions: risk:reward ("ATM") --------------------------------------------------
export const RR_PRESETS = [1, 1.5, 2, 3];
const RR_KEY = 'wickline.atmRatio';

/** The risk:reward new long/short positions start with (1 = 1:1). */
export const atmRatio = {
  get() { const v = Number(ls()?.getItem(RR_KEY)); return v >= 0.1 && v <= 20 ? v : 1; },
  set(v) { const n = Number(v); if (n >= 0.1 && n <= 20) ls()?.setItem(RR_KEY, String(n)); },
};

/** Stop price for an entry and target at a given reward:risk ratio (the stop is on the other side). */
export function stopFor(entry, target, ratio) {
  const r = Number(ratio) > 0 ? Number(ratio) : 1;
  return entry - (target - entry) / r;
}

// --- positions: units, default levels, valid levels and label spacing --------------------
export const POS_UNITS = ['auto', 'pts', 'pips', 'ticks', 'pct'];
const UNIT_KEY = 'wickline.posUnit';
/** The unit position labels use, shared by every chart and kept between sessions. */
export const posUnit = {
  get() { const v = ls()?.getItem(UNIT_KEY); return POS_UNITS.includes(v) ? v : 'auto'; },
  set(v) { if (POS_UNITS.includes(v)) ls()?.setItem(UNIT_KEY, v); },
};
const FX_CODES = new Set(['EUR', 'USD', 'GBP', 'JPY', 'CHF', 'AUD', 'NZD', 'CAD', 'SEK', 'NOK', 'DKK', 'PLN', 'CZK', 'HUF',
  'MXN', 'ZAR', 'TRY', 'SGD', 'HKD', 'CNH', 'CNY', 'ILS']);
const cleanNum = (v) => Math.round(v * 1e8) / 1e8; // 0.7 minus float noise
const tickOf = (precision) => 1 / 10 ** (Number.isInteger(precision) && precision >= 0 ? precision : 2);

/** "CAPITAL:EURUSD", "OANDA:EUR_USD" and "LOCAL:EURUSD" → the pair's two codes, or null if it is not forex. */
function fxPair(symbol) {
  const code = String(symbol || '').split(':').pop().replace(/[^A-Za-z]/g, '').toUpperCase();
  if (code.length !== 6) return null;
  const [base, quote] = [code.slice(0, 3), code.slice(3)];
  return FX_CODES.has(base) && FX_CODES.has(quote) ? [base, quote] : null;
}

/**
 * The unit an instrument is measured in when the preference is "auto": pips for forex (0.0001,
 * or 0.01 when the quote currency is JPY) and points (1.0 of price) for everything else.
 */
export function unitFor(symbol) {
  const fx = fxPair(symbol);
  if (!fx) return { id: 'pts', size: 1 };
  return { id: 'pips', size: fx[1] === 'JPY' ? 0.01 : 0.0001 };
}

/**
 * The unit to show for a preference ('auto' | 'pts' | 'pips' | 'ticks' | 'pct') and an instrument:
 * { id, size } with size in price. A pip on an instrument that is not forex is 10 ticks.
 */
export function resolveUnit(pref, symbol, precision) {
  const tick = tickOf(precision);
  if (pref === 'pts') return { id: 'pts', size: 1 };
  if (pref === 'ticks') return { id: 'ticks', size: tick };
  if (pref === 'pct') return { id: 'pct', size: null };
  if (pref === 'pips') return fxPair(symbol) ? unitFor(symbol) : { id: 'pips', size: tick * 10 };
  return unitFor(symbol);
}

/** A price distance in a unit (see resolveUnit); percent is of the entry price. Always positive. */
export function toUnits(distance, unit, { entry } = {}) {
  const d = Math.abs(Number(distance));
  if (!Number.isFinite(d)) return null;
  if (unit.id === 'pct') return entry > 0 ? cleanNum((d / entry) * 100) : null;
  return unit.size > 0 ? cleanNum(d / unit.size) : null;
}

/** "7.0 pts", "12.4 pips", "7 ticks", "0.25%"; "—" when there is no value. */
export function formatDistance(value, unitId) {
  if (value == null || !Number.isFinite(value)) return '—';
  if (unitId === 'pct') return `${value.toFixed(2)}%`;
  if (unitId === 'ticks') { const n = Math.round(value); return `${n} ${n === 1 ? 'tick' : 'ticks'}`; }
  // One decimal, two under 1 so a few ticks never read as "0.0"; rounded half up on the shown digits
  // (toFixed would turn 0.85 into 0.8 because of how 0.85 is stored).
  const digits = value < 1 ? 2 : 1;
  const shown = Math.round((value + Number.EPSILON) * 10 ** digits) / 10 ** digits;
  const txt = shown.toFixed(digits);
  return `${digits === 2 && txt.endsWith('0') ? txt.slice(0, -1) : txt} ${unitId}`; // 0.70 → 0.7, 0.03 stays
}

/**
 * What a move of `distance` is worth in account currency at `qty` (the same distance x quantity the
 * paper account uses): "+$24.65" for a gain, "-$99.87" for a loss; "" when the size is not known.
 */
export function formatMoney(distance, qty) {
  if (!(qty > 0) || !Number.isFinite(distance)) return '';
  const v = Math.round(Math.abs(distance) * qty * 100) / 100;
  return `${distance < 0 ? '-' : '+'}$${v.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

/** Target and stop for a one-click position: stop `pct` % of the entry away, target at the reward:risk ratio. */
export function defaultLevels(type, entry, ratio, pct = 0.25) {
  const r = Number(ratio) > 0 ? Number(ratio) : 1;
  const risk = Math.abs(entry) * (pct / 100);
  return type === 'short' ? { target: entry - risk * r, stop: entry + risk } : { target: entry + risk * r, stop: entry - risk };
}

/**
 * Levels that make sense: the target beyond the entry and the stop behind it (a long's target
 * above and stop below, a short's the other way), each at least one tick away from the entry.
 */
export function clampLevels(type, { entry, target, stop }, tick) {
  const t = tick > 0 ? tick : 0;
  if (type === 'short') return { entry, target: Math.min(target, entry - t), stop: Math.max(stop, entry + t) };
  return { entry, target: Math.max(target, entry + t), stop: Math.min(stop, entry - t) };
}

/** Whether a position's levels are on the right sides of the entry (a saved position can predate the checks). */
export function levelsValid(type, { entry, target, stop }) {
  return type === 'short' ? target < entry && stop > entry : target > entry && stop < entry;
}

/**
 * Where the Entry / Target / Stop chip column goes: just right of the box (`boxRight`), or against
 * the chart's right edge when it would not fit. `widths` are the chips' widths in order and
 * `levelYs` the pixel heights of their levels; the chips keep their order top to bottom and sit
 * over the levels' vertical span, at least `gap` apart and inside [top, bottom].
 */
export function layoutChipColumn({ boxRight, chartWidth, widths, levelYs, anchorY, gap, top, bottom, pad = 8 }) {
  const colW = Math.max(0, ...widths);
  let left = boxRight + pad;
  if (left + colW > chartWidth - 4) left = Math.max(4, chartWidth - 4 - colW);
  if (Number.isFinite(anchorY)) return { left, ys: anchoredColumn(widths.length, anchorY, gap, top, bottom) };
  const wanted = [...levelYs].sort((a, b) => a - b); // (older layout: spanning the levels)
  return { left, ys: spreadChips(wanted, gap, top, bottom) };
}

/**
 * `n` chips in one column, `gap` apart, centered on `anchorY` and kept inside [top, bottom]; if they
 * cannot all fit they are stacked from `top`. With three chips the middle one sits on the anchor.
 */
export function anchoredColumn(n, anchorY, gap, top, bottom) {
  const span = (n - 1) * gap;
  let start = anchorY - span / 2;
  if (start + span > bottom) start = bottom - span;
  if (start < top) start = top;
  return Array.from({ length: n }, (_, i) => start + i * gap);
}

/**
 * The distance (in price) between the entry and the stop of a new one-click position: `pct` % of the
 * entry, kept between `minPx` and the size that makes the whole box (target + stop) at most `maxFrac`
 * of the pane. `pxPerPrice` is screen pixels per 1.0 of price and `paneHeightPx` the pane's height;
 * with either unknown it is just `pct` %. If the bounds clash (a huge ratio on a small pane) the minimum wins.
 */
export function defaultStopDistance({ entry, ratio, pct = 0.25, pxPerPrice, paneHeightPx, minPx = 14, maxFrac = 0.5 }) {
  const base = Math.abs(entry) * (pct / 100);
  if (!(pxPerPrice > 0) || !(paneHeightPx > 0)) return base;
  const r = Number(ratio) > 0 ? Number(ratio) : 1;
  const maxPx = Math.max(minPx, (maxFrac * paneHeightPx) / (1 + r));
  const px = Math.min(Math.max(base * pxPerPrice, minPx), maxPx);
  return px / pxPerPrice;
}

/**
 * The handle a press at (x, y) grabs, from [[name, hx, hy], ...]: the closest one within `radius`.
 * When more than one is within `preferWithin` of the press (a thin box), the stop or target is
 * preferred over the entry, since the entry can still be moved by dragging the box. null if none.
 */
export function pickHandle(handles, x, y, radius = 8, preferWithin = 6) {
  const near = handles.map(([name, hx, hy]) => ({ name, d: Math.hypot(hx - x, hy - y) })).filter((h) => h.d <= radius);
  if (!near.length) return null;
  const byDistance = (a, b) => a.d - b.d;
  const close = near.filter((h) => h.d <= preferWithin);
  if (close.length > 1) {
    const levels = close.filter((h) => h.name !== 'p1');
    if (levels.length) return levels.sort(byDistance)[0].name;
  }
  return near.sort(byDistance)[0].name;
}

/** The entry kept one tick inside the stop and the target, so dragging it can't make the position invalid. */
export function clampEntry(type, { entry, target, stop }, tick) {
  const t = tick > 0 ? tick : 0;
  const lo = (type === 'short' ? target : stop) + t;
  const hi = (type === 'short' ? stop : target) - t;
  if (lo > hi) return entry; // the stop and target are closer than two ticks: nothing sensible to clamp to
  return Math.min(Math.max(entry, lo), hi);
}

/**
 * Vertical positions for chips that want to sit at `ys` (in pixels, one per chip, any order):
 * at least `minGap` apart and inside [top, bottom], keeping their top-to-bottom order (ties keep
 * the chips' own order). If they cannot all fit, they are stacked from `top` with `minGap` between.
 */
export function spreadChips(ys, minGap, top, bottom) {
  const n = ys.length;
  const order = [...ys.keys()].sort((a, b) => (ys[a] - ys[b]) || (a - b));
  const out = new Array(n);
  let prev = -Infinity;
  for (const i of order) { prev = Math.max(Math.min(Math.max(ys[i], top), bottom), prev + minGap); out[i] = prev; }
  for (let k = n - 1, next = bottom + minGap; k >= 0; k--) { const i = order[k]; out[i] = Math.min(out[i], next - minGap); next = out[i]; }
  for (let k = 0, prevY = -Infinity; k < n; k++) { const i = order[k]; out[i] = Math.max(out[i], top, prevY + minGap); prevY = out[i]; }
  return out;
}

/** Target price for an entry and stop at a given reward:risk ratio. */
export function targetFor(entry, stop, ratio) {
  const r = Number(ratio) > 0 ? Number(ratio) : 1;
  return entry + (entry - stop) * r;
}

/** Reward:risk of a position drawing (p1 entry, p2 target, p3 stop). */
export function ratioOf(d) {
  const risk = Math.abs(d.p3.price - d.p1.price);
  return risk ? Math.abs(d.p2.price - d.p1.price) / risk : 0;
}

/**
 * Paper order for a long/short drawing at the current price: a market order when the entry is
 * within half a tick-ish of the market, else a limit (better price) or stop (worse price).
 */
export function orderForPosition(d, marketPrice) {
  const side = d.type === 'long' ? 'buy' : 'sell';
  const entry = d.p1.price;
  let type = 'market';
  if (Number.isFinite(marketPrice) && Math.abs(entry - marketPrice) > Math.abs(marketPrice) * 1e-6) {
    const better = side === 'buy' ? entry < marketPrice : entry > marketPrice;
    type = better ? 'limit' : 'stop';
  }
  return { side, type, price: type === 'market' ? null : entry, sl: d.p3.price, tp: d.p2.price };
}

/** Order type for a buy/sell at a clicked price (from the chart's right-click menu). */
export function orderTypeAt(side, price, marketPrice) {
  const better = side === 'buy' ? price < marketPrice : price > marketPrice;
  return better ? 'limit' : 'stop';
}
