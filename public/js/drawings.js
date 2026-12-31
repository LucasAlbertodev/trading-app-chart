// Drawing tools, implemented as a Lightweight Charts series primitive.
// Points are stored as { time, price } so drawings survive zooming, scrolling,
// history loading and chart-type changes. Saved per symbol in localStorage.

import { t } from './i18n.js';
import { fixed } from './util.js';
import {
  DASHES, TEXT_TOOLS, templates, magnetPrice, GANN_LEVELS, gannLabel, distToPath, atmRatio, stopFor, targetFor, defaultLevels, clampLevels, defaultStopDistance, pickHandle, clampEntry, posUnit, resolveUnit, toUnits, formatDistance, layoutChipColumn, formatMoney, levelsValid,
} from './draw-tools.js';

/** How many candles wide a one-click position starts out. */
const POSITION_BARS = 20;

const FIB_LEVELS = [
  [0, '#8E8A82'], [0.236, '#EC5246'], [0.382, '#FF9800'], [0.5, '#4CAF50'],
  [0.618, '#34B886'], [0.786, '#00BCD4'], [1, '#8E8A82'],
];

export const TOOLS = {
  cursor: { label: t('draw.tool.cursor'), points: 0 },
  trend: { label: t('draw.tool.trend'), points: 2, color: '#4FA3F7' },
  ray: { label: t('draw.tool.ray'), points: 2, color: '#4FA3F7' },
  extended: { label: t('draw.tool.extended'), points: 2, color: '#4FA3F7' },
  arrow: { label: t('draw.tool.arrow'), points: 2, color: '#EC5246' },
  hline: { label: t('draw.tool.hline'), points: 1, color: '#FF9800' },
  hray: { label: t('draw.tool.hray'), points: 1, color: '#FF9800' },
  vline: { label: t('draw.tool.vline'), points: 1, color: '#8E8A82' },
  rect: { label: t('draw.tool.rect'), points: 2, color: '#9C27B0' },
  channel: { label: t('draw.tool.channel'), points: 3, color: '#4FA3F7' },
  text: { label: t('draw.tool.text'), points: 1, color: '#D9D5CD' },
  fib: { label: t('draw.tool.fib'), points: 2, color: '#8E8A82' },
  measure: { label: t('draw.tool.measure'), points: 2, color: '#4FA3F7' },
  long: { label: t('draw.tool.long'), points: 2, color: '#34B886' },
  short: { label: t('draw.tool.short'), points: 2, color: '#EC5246' },
  // Added in AlbertosCharts
  path: { label: t('draw.tool.path'), points: 'multi', color: '#4FA3F7' },
  gann: { label: t('draw.tool.gann'), points: 2, color: '#FF9800' },
  note: { label: t('draw.tool.note'), points: 1, color: '#4FA3F7' },
  pricenote: { label: t('draw.tool.pricenote'), points: 2, color: '#4FA3F7' },
  pricelevel: { label: t('draw.tool.pricelevel'), points: 1, color: '#E040FB' },
};

export const DRAW_COLORS = ['#4FA3F7', '#00BCD4', '#34B886', '#FFEB3B', '#FF9800', '#EC5246', '#E040FB', '#D9D5CD'];

const HIT_PX = 6;
const HANDLE_PX = 8;

function rgba(hex, a) {
  if (!hex?.startsWith('#')) return hex;
  const n = parseInt(hex.slice(1), 16);
  return `rgba(${(n >> 16) & 255},${(n >> 8) & 255},${n & 255},${a})`;
}

function distToSegment(px, py, x1, y1, x2, y2) {
  const dx = x2 - x1, dy = y2 - y1;
  const len2 = dx * dx + dy * dy;
  const t = len2 ? Math.max(0, Math.min(1, ((px - x1) * dx + (py - y1) * dy) / len2)) : 0;
  return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
}

/** Extends the segment p1→p2 far past p2 (and past p1 when both is true); the canvas clips it. */
function extend(x1, y1, x2, y2, both) {
  const len = Math.hypot(x2 - x1, y2 - y1) || 1;
  const k = 5000 / len;
  const ex = [x2 + (x2 - x1) * k, y2 + (y2 - y1) * k];
  const sx = both ? [x1 - (x2 - x1) * k, y1 - (y2 - y1) * k] : [x1, y1];
  return [sx[0], sx[1], ex[0], ex[1]];
}

const store = {
  load(key) {
    try { return JSON.parse(localStorage.getItem(`wickline.drawings.${key}`)) || []; } catch { return []; }
  },
  save(key, items) {
    try { localStorage.setItem(`wickline.drawings.${key}`, JSON.stringify(items)); } catch { /* ignore */ }
  },
};

const clone = (o) => JSON.parse(JSON.stringify(o));

// Visibilidad por temporalidad (como en TradingView): cada dibujo puede verse en minutos, horas,
// días, semanas y/o meses. Sin `vis` = en todas. Grupo de una temporalidad: su unidad.
export const VIS_GROUPS = ['m', 'h', 'D', 'W', 'M'];
export const visGroupOf = (unit) => (VIS_GROUPS.includes(unit) ? unit : 'm');
export const isVisibleIn = (d, group) => !d.vis || d.vis[group] !== false;
/** Preferencia para dibujos nuevos: 'all' (todas las temporalidades) o 'current' (solo la actual). */
export const newDrawingVis = {
  get() { try { return localStorage.getItem('wickline.drawVisDefault') === '"current"' ? 'current' : 'all'; } catch { return 'all'; } },
  set(v) { try { localStorage.setItem('wickline.drawVisDefault', JSON.stringify(v === 'current' ? 'current' : 'all')); } catch { /* ignore */ } },
};
const visOnlyIn = (group) => Object.fromEntries(VIS_GROUPS.map((g) => [g, g === group]));
const POINT_KEYS = ['p1', 'p2', 'p3'];

export class DrawingLayer {
  constructor({ formatPrice, onToolChange, onSelect, theme, getTick, getInstrument, getQty }) {
    this.formatPrice = formatPrice;
    this.getInstrument = getInstrument || (() => ({ symbol: '', precision: 2 })); // for the position chips' units
    this.getQty = getQty || (() => null); // the size a paper order would use (for the $ on the chips)
    this.getTick = getTick || (() => 0); // the instrument's smallest price step (positions keep this far from the entry)
    this.onToolChange = onToolChange;
    this.onSelect = onSelect;
    this.theme = theme || { bg: '#0F1012', text: '#D9D5CD' };
    this.items = [];
    this.pending = null;
    this.selectedId = null;
    this.tool = 'cursor';
    this.key = null;
    this.bars = [];
    this.tfSec = 3600;
    this.group = 'h'; // grupo de visibilidad de la temporalidad actual
    this.magnet = 'off'; // 'off' | 'weak' | 'strong' (draw-tools.js)
    this.lockAll = false; // no drawing can be moved
    this.hideAll = false; // drawings hidden (not deleted)
    this.chart = null;
    this.series = null;
    this.drag = null;
    this._request = null;
    this._paneViews = [{ zOrder: () => 'top', renderer: () => ({ draw: (t) => this._draw(t) }) }];
    this._axisViews = [];
  }

  // --- ISeriesPrimitive -----------------------------------------------------
  attached({ chart, series, requestUpdate }) {
    this.chart = chart;
    this.series = series;
    this._request = requestUpdate;
  }
  detached() { this.series = null; this._request = null; }
  updateAllViews() {}
  paneViews() { return this._paneViews; }
  priceAxisViews() { return this._axisViews; }

  // --- context ----------------------------------------------------------------
  /**
   * symbolKey: where the drawings are saved. tz: seconds the chart adds to UTC (meta.tzOffset), or
   * null when unknown (the chart failed to load). Drawings are saved in UTC (`u: 1`), so they stay
   * put across timeframes (daily charts use another offset than intraday ones) and time zones.
   */
  setContext(symbolKey, tfSec, unit = null, tz = null) {
    this.key = symbolKey;
    this.tfSec = tfSec;
    this.tz = Number.isFinite(tz) ? tz : 0;
    this.group = visGroupOf(unit || (tfSec >= 2419200 ? 'M' : tfSec >= 604800 ? 'W' : tfSec >= 86400 ? 'D' : tfSec >= 3600 ? 'h' : 'm'));
    this.items = store.load(symbolKey).filter((d) => TOOLS[d.type]);
    // Older drawings were saved in this chart's time: convert them once to UTC.
    let migrated = false;
    if (Number.isFinite(tz)) {
      for (const d of this.items) {
        if (d.u) continue;
        for (const k of POINT_KEYS) if (d[k] && Number.isFinite(d[k].time)) d[k].time -= tz;
        for (const q of d.pts || []) if (Number.isFinite(q.time)) q.time -= tz;
        d.u = 1;
        migrated = true;
      }
    }
    this.pending = null;
    this.select(null);
    this._changed(migrated);
  }

  setBars(bars) { this.bars = bars; this._request?.(); }
  setTheme(theme) { this.theme = theme; this._request?.(); }

  setTool(tool) {
    this.tool = tool;
    this.pending = null;
    if (tool !== 'cursor') this.select(null);
    this._request?.();
  }

  get selected() { return this.items.find((d) => d.id === this.selectedId) || null; }

  /** Los dibujos que se ven en la temporalidad actual. */
  get shown() { return this.hideAll ? [] : this.items.filter((d) => isVisibleIn(d, this.group)); }

  setMagnet(mode) { this.magnet = mode; }
  setLockAll(on) { this.lockAll = !!on; this._request?.(); }
  setHideAll(on) { this.hideAll = !!on; if (on) this.select(null); this._changed(false); }

  /** A drawing that can't be moved: locked on its own, or all drawings locked. */
  isLocked(d) { return !!(d && (d.locked || this.lockAll)); }

  /** Long/short: move the target so the position has this reward:risk (the stop stays). */
  setSelectedRatio(ratio) {
    const d = this.selected;
    if (!d || (d.type !== 'long' && d.type !== 'short') || !(ratio > 0)) return;
    d.p2 = { ...d.p2, price: targetFor(d.p1.price, d.p3.price, ratio) };
    this._changed(true);
    this.onSelect?.(d);
  }

  /** Applies a style (a template) to the selected drawing. */
  applyStyle(style) {
    const d = this.selected;
    if (!d || !style) return;
    Object.assign(d, style);
    this._changed(true);
    this.onSelect?.(d);
  }

  /** Cambia en qué temporalidades se ve el dibujo seleccionado. vis: { m, h, D, W, M }. */
  setSelectedVis(vis) {
    const d = this.selected;
    if (!d) return;
    const all = VIS_GROUPS.every((g) => vis[g] !== false);
    if (all) delete d.vis; else d.vis = Object.fromEntries(VIS_GROUPS.map((g) => [g, vis[g] !== false]));
    this._changed(true);
    if (!isVisibleIn(d, this.group)) this.select(null); // ya no se ve aquí
    else this.onSelect?.(d);
  }

  /** Visibilidad inicial de un dibujo nuevo, según la preferencia. */
  _newVis() { return newDrawingVis.get() === 'current' ? visOnlyIn(this.group) : undefined; }

  select(id) {
    if (id === this.selectedId) return;
    this.selectedId = id;
    this._request?.();
    this.onSelect?.(this.selected);
  }

  updateSelected(patch) {
    const d = this.selected;
    if (!d) return;
    Object.assign(d, patch);
    this._changed(true);
    this.onSelect?.(d);
  }

  cancel() {
    if (this.pending?.type === 'path' && this.pending.pts.length > 2) return this.finish();
    if (this.pending) { this.pending = null; this._finishTool(); return true; }
    if (this.selectedId) { this.select(null); return true; }
    return false;
  }

  deleteSelected() {
    if (!this.selectedId) return false;
    this.items = this.items.filter((d) => d.id !== this.selectedId);
    this.select(null);
    this._changed(true);
    return true;
  }

  clearAll() {
    this.items = [];
    this.pending = null;
    this.select(null);
    this._changed(true);
  }

  _changed(save) {
    if (save && this.key) store.save(this.key, this.items);
    this._axisViews = this.shown.filter((d) => d.type === 'hline' || d.type === 'hray' || d.type === 'pricelevel').map((d) => ({
      coordinate: () => this.series?.priceToCoordinate(d.p1.price) ?? -1000,
      text: () => this.formatPrice(d.p1.price),
      textColor: () => '#FFFFFF',
      backColor: () => d.color,
      visible: () => true,
      tickVisible: () => true,
    }));
    this._request?.();
  }

  _finishTool() {
    this.tool = 'cursor';
    this.onToolChange?.('cursor');
    this._request?.();
  }

  // --- time <-> logical index (works between bars and beyond the last bar) ---
  // Drawing times are UTC; the chart's bars are in chart time (UTC + tz).
  /** Average seconds between loaded bars (counts nights and weekends), for times before the data. */
  _backSpacing() {
    const b = this.bars, n = b.length;
    return n > 1 ? Math.max(this.tfSec, (b[n - 1].time - b[0].time) / (n - 1)) : this.tfSec;
  }

  logicalFromTime(utc) {
    const t = utc + (this.tz || 0);
    const b = this.bars, n = b.length;
    if (!n) return 0;
    if (t <= b[0].time) return (t - b[0].time) / this._backSpacing();
    if (t >= b[n - 1].time) return n - 1 + (t - b[n - 1].time) / this.tfSec;
    let lo = 0, hi = n - 1;
    while (hi - lo > 1) {
      const mid = (lo + hi) >> 1;
      if (b[mid].time <= t) lo = mid; else hi = mid;
    }
    return lo + (t - b[lo].time) / (b[hi].time - b[lo].time);
  }

  timeFromLogical(l) {
    const b = this.bars, n = b.length;
    if (!n) return 0;
    let t;
    if (l <= 0) t = b[0].time + l * this._backSpacing();
    else if (l >= n - 1) t = b[n - 1].time + (l - (n - 1)) * this.tfSec;
    else {
      const i = Math.floor(l), f = l - i;
      t = b[i].time + f * (b[i + 1].time - b[i].time);
    }
    return Math.round(t) - (this.tz || 0);
  }

  /**
   * Pixel x of a (possibly fractional) logical index. The chart library only converts whole bar
   * indexes (a fraction comes back as 0, the left edge), and a point drawn on another timeframe
   * usually falls between two bars here: interpolate between the bars around it.
   */
  _xOfLogical(l) {
    const ts = this.chart.timeScale();
    const i = Math.floor(l), f = l - i;
    const x0 = ts.logicalToCoordinate(i);
    if (!f || x0 == null) return x0;
    const x1 = ts.logicalToCoordinate(i + 1);
    return x1 == null ? x0 : x0 + (x1 - x0) * f;
  }

  _x(time) { return this._xOfLogical(this.logicalFromTime(time)); }
  _y(price) { return this.series.priceToCoordinate(price); }

  /** Chart position under (x, y) in the price pane, with time snapped to a bar. */
  _point(x, y, snap = true, magnet = false) {
    if (!this.series || !this.chart) return null;
    const logical = this.chart.timeScale().coordinateToLogical(x);
    let price = this.series.coordinateToPrice(y);
    if (logical == null || price == null) return null;
    if (magnet && this.magnet !== 'off') {
      // Snap to the open, high, low or close of the bar under the pointer.
      const bar = this.bars[Math.round(logical)];
      price = magnetPrice(bar, price, y, (p) => this.series.priceToCoordinate(p), this.magnet);
    }
    return { logical, time: this.timeFromLogical(snap ? Math.round(logical) : logical), price };
  }

  /** Price on the line p1→p2 at a given time (for parallel channels). */
  _linePriceAt(p1, p2, time) {
    const l1 = this.logicalFromTime(p1.time), l2 = this.logicalFromTime(p2.time), l = this.logicalFromTime(time);
    if (l2 === l1) return p1.price;
    return p1.price + ((p2.price - p1.price) * (l - l1)) / (l2 - l1);
  }

  /**
   * The stop of a one-click position as a % of its entry: 0.25%, kept between about 14 px and the size
   * that keeps the whole box inside the pane (see defaultStopDistance). Plain 0.25% when the chart can't say.
   */
  _defaultStopPct(price, ratio) {
    const pct = 0.25;
    try {
      const d = Math.abs(price) * (pct / 100);
      const y1 = this.series.priceToCoordinate(price), y2 = this.series.priceToCoordinate(price + d);
      const paneHeightPx = this.series.getPane?.().getHeight?.();
      if (!(d > 0) || y1 == null || y2 == null || !(paneHeightPx > 0)) return pct;
      const dist = defaultStopDistance({ entry: price, ratio, pct, pxPerPrice: Math.abs(y2 - y1) / d, paneHeightPx });
      return (dist / Math.abs(price)) * 100;
    } catch { return pct; }
  }

  // --- creating drawings ----------------------------------------------------------
  /** A new drawing of the current tool at p, with the tool's default template applied. */
  _newItem(p) {
    const spec = TOOLS[this.tool];
    const item = { id: crypto.randomUUID(), type: this.tool, p1: p, p2: { ...p }, color: spec.color, u: 1 };
    Object.assign(item, templates.defaultStyle(this.tool) || {});
    const vis = this._newVis();
    if (vis) item.vis = vis;
    if (this.tool === 'text') item.text = t('draw.tool.text');
    if (this.tool === 'note') item.text = t('draw.noteDefault');
    return item;
  }

  _commit(item) {
    this.items.push(item);
    this.pending = null;
    this._changed(true);
    this._finishTool();
    this.select(item.id);
  }

  /** Returns true when the click was used by the drawing layer. */
  handleClick(param) {
    if (this.tool === 'cursor') {
      if (!param.point) return false;
      const hit = this.hitTest(param.point.x, param.point.y);
      this.select(hit);
      return !!hit;
    }
    if (!param.point) return false;
    const pt = this._point(param.point.x, param.point.y, true, true);
    if (!pt) return false;
    const p = { time: pt.time, price: pt.price };
    const spec = TOOLS[this.tool];

    // Path: every click adds a point; a click on the last point (or a double-click) finishes it.
    if (spec.points === 'multi') {
      if (!this.pending) {
        this.pending = { ...this._newItem(p), pts: [p, { ...p }] };
        this._request?.();
        return true;
      }
      const pts = this.pending.pts;
      const last = pts[pts.length - 2];
      const lx = this._x(last.time), ly = this._y(last.price);
      if (pts.length > 2 && lx != null && Math.hypot(lx - param.point.x, ly - param.point.y) <= HANDLE_PX) return this.finish();
      pts[pts.length - 1] = p;
      pts.push({ ...p });
      this._request?.();
      return true;
    }

    if (spec.points === 1) {
      const item = this._newItem(p);
      if (this.tool === 'note') {
        // The note's box starts up and to the right of the point it refers to.
        const box = this._point(param.point.x + 36, param.point.y - 56, false);
        if (box) item.p2 = { time: box.time, price: box.price };
      }
      this._commit(item);
      return true;
    }
    // Long/short: one click places the whole position (entry, target and stop); handles adjust it.
    if (this.tool === 'long' || this.tool === 'short') {
      const item = this._newItem(p);
      const ratio = atmRatio.get();
      const lv = defaultLevels(item.type, p.price, ratio, this._defaultStopPct(p.price, ratio));
      item.p2 = { time: this.timeFromLogical(Math.round(pt.logical) + POSITION_BARS), price: lv.target };
      item.p3 = { time: p.time, price: lv.stop };
      this._commit(item);
      return true;
    }
    if (!this.pending) {
      this.pending = { ...this._newItem(p), step: 1 };
      if (this.tool === 'channel') this.pending.p3 = { ...p };
      this._request?.();
      return true;
    }
    if (this.pending.type === 'channel' && this.pending.step === 1) {
      this.pending.p2 = p;
      this.pending.p3 = { ...p };
      this.pending.step = 2;
      this._request?.();
      return true;
    }
    if (this.pending.type === 'channel') this.pending.p3 = p;
    else this.pending.p2 = p;
    const item = this.pending;
    delete item.step;
    if (item.type === 'long' || item.type === 'short') {
      // The stop goes on the other side, at the risk:reward chosen for new positions (1:1 by default).
      item.p3 = { time: item.p1.time, price: stopFor(item.p1.price, item.p2.price, atmRatio.get()) };
    }
    this._commit(item);
    return true;
  }

  /** Finishes a path being drawn (Enter, double-click or a click on its last point). */
  finish() {
    const d = this.pending;
    if (!d || d.type !== 'path') return false;
    const pts = d.pts.slice(0, -1); // the last one follows the pointer
    if (pts.length < 2) { this.pending = null; this._finishTool(); return true; }
    d.pts = pts;
    d.p1 = { ...pts[0] };
    d.p2 = { ...pts[pts.length - 1] };
    this._commit(d);
    return true;
  }

  handleMove(param) {
    if (!this.pending || !param.point) return;
    const pt = this._point(param.point.x, param.point.y, true, true);
    if (!pt) return;
    const p = { time: pt.time, price: pt.price };
    if (this.pending.type === 'path') this.pending.pts[this.pending.pts.length - 1] = p;
    else if (this.pending.type === 'channel' && this.pending.step === 2) this.pending.p3 = p;
    else this.pending.p2 = p;
    this._request?.();
  }

  // --- editing: drag a drawing or one of its handles --------------------------------
  _handles(d) {
    const pts = [];
    const x1 = this._x(d.p1.time), y1 = this._y(d.p1.price);
    switch (d.type) {
      case 'hline': pts.push(['p1', this.chart.timeScale().width() / 2, y1]); break;
      case 'pricelevel': pts.push(['p1', 70, y1]); break;
      case 'hray': case 'text': pts.push(['p1', x1, y1]); break;
      case 'vline': pts.push(['p1', x1, 40]); break;
      case 'path': (d.pts || []).forEach((q, i) => pts.push([`pts.${i}`, this._x(q.time), this._y(q.price)])); break;
      case 'long': case 'short':
        pts.push(['p1', x1, y1], ['p2', this._x(d.p2.time), this._y(d.p2.price)], ['p3', x1, this._y(d.p3.price)]);
        break;
      case 'channel': {
        const off = d.p3.price - this._linePriceAt(d.p1, d.p2, d.p3.time);
        pts.push(['p1', x1, y1], ['p2', this._x(d.p2.time), this._y(d.p2.price)],
          ['p3', (x1 + this._x(d.p2.time)) / 2, this._y((d.p1.price + d.p2.price) / 2 + off)]);
        break;
      }
      default: pts.push(['p1', x1, y1], ['p2', this._x(d.p2.time), this._y(d.p2.price)]);
    }
    return pts.filter(([, x, y]) => x != null && y != null);
  }

  /**
   * Starts dragging when (x, y) is on the selected drawing's handle or on any drawing.
   * Locked drawings (one by one, or all) can be selected but not moved.
   */
  beginDrag(x, y) {
    if (this.tool !== 'cursor' || !this.series) return false;
    const sel = this.selected;
    if (sel && !this.isLocked(sel)) {
      // The closest handle wins. On a position, the stop or target beats the entry when they overlap
      // (a thin box); the entry can still be moved by dragging the box.
      const isPos = sel.type === 'long' || sel.type === 'short';
      const handle = pickHandle(this._handles(sel), x, y, HANDLE_PX, isPos ? 6 : 0);
      if (handle) { this.drag = { item: sel, handle, start: this._point(x, y, false), orig: clone(sel) }; return !!this.drag.start; }
    }
    const id = this.hitTest(x, y);
    if (!id) return false;
    this.select(id);
    const item = this.selected;
    if (this.isLocked(item)) return false;
    this.drag = { item, handle: 'body', start: this._point(x, y, false), orig: clone(item) };
    return !!this.drag.start;
  }

  dragMove(x, y) {
    const d = this.drag;
    if (!d) return;
    const { item, orig } = d;
    if (d.handle === 'body') {
      const pt = this._point(x, y, false);
      if (!pt) return;
      const dl = Math.round(pt.logical - d.start.logical);
      const dp = pt.price - d.start.price;
      const move = (q) => ({ time: this.timeFromLogical(this.logicalFromTime(q.time) + dl), price: q.price + dp });
      for (const k of POINT_KEYS) if (orig[k]) item[k] = move(orig[k]);
      if (orig.pts) item.pts = orig.pts.map(move);
      this._changed(false);
      return;
    }
    const pt = this._point(x, y, false, true); // handles snap with the magnet
    if (!pt) return;
    const p = { time: this.timeFromLogical(Math.round(pt.logical)), price: pt.price };
    if ((d.handle === 'p3' || d.handle === 'p2') && (item.type === 'long' || item.type === 'short')) {
      // The stop and the target stay on their own side of the entry, at least one tick away.
      const lv = { entry: item.p1.price, target: item.p2.price, stop: item.p3.price };
      if (d.handle === 'p3') lv.stop = pt.price; else lv.target = pt.price;
      const c = clampLevels(item.type, lv, this.getTick());
      if (d.handle === 'p3') item.p3 = { time: item.p1.time, price: c.stop };
      else item.p2 = { time: p.time, price: c.target };
    } else if (d.handle === 'p1' && (item.type === 'long' || item.type === 'short')) {
      // The entry stays one tick inside the stop and the target, so dragging it can't make the position invalid.
      const price = clampEntry(item.type, { entry: pt.price, target: item.p2.price, stop: item.p3.price }, this.getTick());
      item.p1 = { time: p.time, price };
    } else if (d.handle.startsWith('pts.')) {
      const i = Number(d.handle.slice(4));
      item.pts[i] = p;
      item.p1 = { ...item.pts[0] };
      item.p2 = { ...item.pts[item.pts.length - 1] };
    } else {
      item[d.handle] = p;
    }
    this._changed(false);
  }

  endDrag() {
    if (!this.drag) return;
    this.drag = null;
    this._changed(true);
    this.onSelect?.(this.selected);
  }

  hitTest(x, y) {
    if (!this.series || !this.chart) return null;
    let best = null, bestD = HIT_PX;
    for (const d of this.shown) {
      const dist = this._distance(d, x, y);
      if (dist != null && dist <= bestD) { best = d.id; bestD = dist; }
    }
    return best;
  }

  _distance(d, x, y) {
    const x1 = this._x(d.p1.time), y1 = this._y(d.p1.price);
    const x2 = this._x(d.p2.time), y2 = this._y(d.p2.price);
    if (y1 == null) return null;
    const inBox = (ax, ay, bx, by) => x >= Math.min(ax, bx) && x <= Math.max(ax, bx) && y >= Math.min(ay, by) && y <= Math.max(ay, by);
    const inRect = (r) => r && x >= r.x - 2 && x <= r.x + r.w + 2 && y >= r.y - 2 && y <= r.y + r.h + 2;
    switch (d.type) {
      case 'hline': return Math.abs(y - y1);
      case 'pricelevel': return inRect(d._box) ? 0 : Math.abs(y - y1);
      case 'hray': return x1 != null && x >= x1 - HIT_PX ? Math.abs(y - y1) : null;
      case 'vline': return x1 == null ? null : Math.abs(x - x1);
      case 'text': return inRect(d._box) ? 0 : null;
      case 'note': return inRect(d._box) ? 0 : x1 != null && Math.hypot(x - x1, y - y1) <= HIT_PX ? 0 : null;
      case 'pricenote':
        if (inRect(d._box)) return 0;
        return x1 == null || x2 == null || y2 == null ? null : distToSegment(x, y, x1, y1, x2, y2);
      case 'path':
        return distToPath((d.pts || []).map((q) => [this._x(q.time), this._y(q.price)]), x, y);
      case 'trend': case 'arrow':
        return x1 == null || x2 == null || y2 == null ? null : distToSegment(x, y, x1, y1, x2, y2);
      case 'ray': case 'extended': {
        if (x1 == null || x2 == null || y2 == null) return null;
        const [a, b, c, e] = extend(x1, y1, x2, y2, d.type === 'extended');
        return distToSegment(x, y, a, b, c, e);
      }
      case 'rect': case 'measure': case 'gann':
        return x1 == null || x2 == null || y2 == null ? null : inBox(x1, y1, x2, y2) ? 0 : null;
      case 'long': case 'short': {
        const y3 = this._y(d.p3.price);
        return x1 == null || x2 == null || y2 == null || y3 == null ? null
          : (inBox(x1, y1, x2, y2) || inBox(x1, y1, x2, y3)) ? 0 : null;
      }
      case 'channel': {
        if (x1 == null || x2 == null || y2 == null) return null;
        const off = d.p3.price - this._linePriceAt(d.p1, d.p2, d.p3.time);
        const ya = this._y(d.p1.price + off), yb = this._y(d.p2.price + off);
        if (ya == null || yb == null) return null;
        const minX = Math.min(x1, x2), maxX = Math.max(x1, x2);
        if (x < minX - HIT_PX || x > maxX + HIT_PX) return null;
        const t = maxX === minX ? 0 : (x - x1) / (x2 - x1);
        const yl1 = y1 + (y2 - y1) * t, yl2 = ya + (yb - ya) * t;
        return y >= Math.min(yl1, yl2) - HIT_PX && y <= Math.max(yl1, yl2) + HIT_PX ? 0 : null;
      }
      case 'fib': {
        if (x1 == null || x2 == null) return null;
        if (x < Math.min(x1, x2) - HIT_PX || x > Math.max(x1, x2) + HIT_PX) return null;
        let m = Infinity;
        for (const [lvl] of FIB_LEVELS) {
          const ly = this._y(d.p2.price + (d.p1.price - d.p2.price) * lvl);
          if (ly != null) m = Math.min(m, Math.abs(y - ly));
        }
        return m;
      }
      default: return null;
    }
  }

  // --- rendering --------------------------------------------------------------
  _draw(target) {
    if (!this.series || !this.chart) return;
    target.useMediaCoordinateSpace(({ context: ctx, mediaSize }) => {
      const shown = this.shown;
      const list = this.pending ? [...shown, this.pending] : shown;
      for (const d of list) {
        ctx.save();
        try { this._drawItem(ctx, d, mediaSize, d === this.pending || d.id === this.selectedId); } catch { /* skip */ }
        ctx.restore();
      }
    });
  }

  _label(ctx, text, x, y, bg, align = 'center', size = 11, color = '#FFFFFF') {
    ctx.font = `600 ${size}px -apple-system, "Segoe UI", Roboto, sans-serif`;
    const lines = String(text).split('\n');
    const lh = Math.round(size * 1.35);
    const w = Math.max(...lines.map((l) => ctx.measureText(l).width)) + 12;
    const h = lines.length * lh + 6;
    const left = align === 'center' ? x - w / 2 : align === 'right' ? x - w : x;
    ctx.fillStyle = bg;
    ctx.beginPath();
    if (ctx.roundRect) ctx.roundRect(left, y - h / 2, w, h, 4); else ctx.rect(left, y - h / 2, w, h);
    ctx.fill();
    ctx.fillStyle = color;
    ctx.textAlign = 'left';
    ctx.textBaseline = 'middle';
    lines.forEach((l, k) => ctx.fillText(l, left + 6, y - h / 2 + 3 + lh / 2 + k * lh));
    return { x: left, y: y - h / 2, w, h };
  }

  /** Text with an optional background, top-left at (x, y). Returns its box (for clicks). */
  _textBlock(ctx, d, text, x, y, { boxed = false } = {}) {
    const size = d.textSize ?? (d.type === 'text' ? 14 : 13);
    ctx.font = `600 ${size}px -apple-system, "Segoe UI", Roboto, sans-serif`;
    const lines = String(text).split('\n');
    const lh = Math.round(size * 1.3);
    const w = Math.max(...lines.map((l) => ctx.measureText(l).width));
    const pad = boxed || d.bg ? 6 : 0;
    const box = { x: x - pad, y: y - pad, w: w + pad * 2, h: lines.length * lh + pad * 2 };
    if (boxed) {
      ctx.fillStyle = this.theme.bg;
      ctx.strokeStyle = d.color;
      ctx.lineWidth = 1;
      ctx.beginPath();
      if (ctx.roundRect) ctx.roundRect(box.x, box.y, box.w, box.h, 6); else ctx.rect(box.x, box.y, box.w, box.h);
      ctx.fill();
      ctx.stroke();
      if (d.bg !== false) { ctx.fillStyle = rgba(d.color, 0.14); ctx.fill(); }
    } else if (d.bg) {
      ctx.fillStyle = rgba(d.color, 0.18);
      ctx.beginPath();
      if (ctx.roundRect) ctx.roundRect(box.x, box.y, box.w, box.h, 4); else ctx.rect(box.x, box.y, box.w, box.h);
      ctx.fill();
    } else {
      ctx.shadowColor = this.theme.bg;
      ctx.shadowBlur = 4;
    }
    ctx.fillStyle = boxed ? this.theme.text : d.color;
    ctx.textAlign = 'left';
    ctx.textBaseline = 'top';
    lines.forEach((l, k) => ctx.fillText(l, x, y + k * lh));
    ctx.shadowBlur = 0;
    return box;
  }

  _drawItem(ctx, d, size, active) {
    const x1 = this._x(d.p1.time), y1 = this._y(d.p1.price);
    const x2 = this._x(d.p2.time), y2 = this._y(d.p2.price);
    if (y1 == null) return;
    const width = (def) => d.width ?? def;
    const dash = DASHES[d.dash] || [];
    ctx.lineWidth = width(2);
    ctx.setLineDash(dash);
    ctx.strokeStyle = d.color;
    ctx.fillStyle = d.color;
    ctx.font = '11px -apple-system, "Segoe UI", Roboto, sans-serif';
    const line = (ax, ay, bx, by) => { ctx.beginPath(); ctx.moveTo(ax, ay); ctx.lineTo(bx, by); ctx.stroke(); };

    switch (d.type) {
      case 'hline': line(0, y1, size.width, y1); break;
      case 'hray': if (x1 != null) line(x1, y1, size.width, y1); break;
      case 'vline': if (x1 != null) { ctx.lineWidth = width(1.5); line(x1, 0, x1, size.height); } break;
      case 'pricelevel': {
        ctx.lineWidth = width(1);
        if (!d.dash) ctx.setLineDash(DASHES.dashed);
        line(0, y1, size.width, y1);
        ctx.setLineDash([]);
        const txt = d.text ? `${d.text}  ${this.formatPrice(d.p1.price)}` : this.formatPrice(d.p1.price);
        d._box = this._label(ctx, txt, 8, y1, d.color, 'left', d.textSize ?? 11);
        break;
      }
      case 'text': {
        if (x1 == null) break;
        ctx.setLineDash([]);
        const size14 = d.textSize ?? 14;
        d._box = this._textBlock(ctx, d, d.text || t('draw.tool.text'), x1, y1 - size14);
        break;
      }
      case 'note': {
        if (x1 == null || x2 == null || y2 == null) break;
        ctx.setLineDash([]);
        ctx.lineWidth = 1;
        line(x1, y1, x2, y2);
        ctx.beginPath(); ctx.arc(x1, y1, 3.5, 0, Math.PI * 2); ctx.fill();
        d._box = this._textBlock(ctx, d, d.text || t('draw.noteDefault'), x2 + 6, y2 + 6, { boxed: true });
        break;
      }
      case 'pricenote': {
        if (x1 == null || x2 == null || y2 == null) break;
        ctx.lineWidth = width(1);
        line(x1, y1, x2, y2);
        ctx.setLineDash([]);
        ctx.beginPath(); ctx.arc(x1, y1, 3.5, 0, Math.PI * 2); ctx.fill();
        const txt = d.text ? `${d.text}\n${this.formatPrice(d.p1.price)}` : this.formatPrice(d.p1.price);
        d._box = this._label(ctx, txt, x2, y2, d.color, x2 >= x1 ? 'left' : 'right', d.textSize ?? 12);
        break;
      }
      default: break;
    }
    if (['hline', 'hray', 'vline', 'text', 'pricelevel', 'note', 'pricenote'].includes(d.type)) {
      if (active) this._handlesOf(ctx, d);
      return;
    }

    if (d.type === 'path') {
      const pts = (d.pts || []).map((q) => [this._x(q.time), this._y(q.price)]).filter(([a, b]) => a != null && b != null);
      if (pts.length > 1) {
        ctx.lineJoin = 'round';
        ctx.beginPath();
        pts.forEach(([a, b], i) => (i ? ctx.lineTo(a, b) : ctx.moveTo(a, b)));
        ctx.stroke();
      }
      if (active) this._handlesOf(ctx, d);
      return;
    }
    if (x1 == null || x2 == null || y2 == null) return;

    switch (d.type) {
      case 'trend': line(x1, y1, x2, y2); break;
      case 'ray': case 'extended': { const [a, b, c, e] = extend(x1, y1, x2, y2, d.type === 'extended'); line(a, b, c, e); break; }
      case 'arrow': {
        line(x1, y1, x2, y2);
        ctx.setLineDash([]);
        const ang = Math.atan2(y2 - y1, x2 - x1), s = 12;
        ctx.beginPath();
        ctx.moveTo(x2, y2);
        ctx.lineTo(x2 - s * Math.cos(ang - 0.45), y2 - s * Math.sin(ang - 0.45));
        ctx.lineTo(x2 - s * Math.cos(ang + 0.45), y2 - s * Math.sin(ang + 0.45));
        ctx.closePath();
        ctx.fill();
        break;
      }
      case 'rect':
        ctx.fillStyle = rgba(d.color, 0.15);
        ctx.fillRect(Math.min(x1, x2), Math.min(y1, y2), Math.abs(x2 - x1), Math.abs(y2 - y1));
        ctx.lineWidth = width(1);
        ctx.strokeRect(Math.min(x1, x2), Math.min(y1, y2), Math.abs(x2 - x1), Math.abs(y2 - y1));
        break;
      case 'gann': {
        // Gann box: divisions of price and time (0, 1/4, 1/3, 1/2, 2/3, 3/4, 1) and the two main diagonals.
        const left = Math.min(x1, x2), right = Math.max(x1, x2), top = Math.min(y1, y2), bottom = Math.max(y1, y2);
        const w = right - left, h = bottom - top;
        ctx.fillStyle = rgba(d.color, 0.06);
        ctx.fillRect(left, top, w, h);
        ctx.lineWidth = 1;
        ctx.setLineDash([]);
        ctx.font = '10px -apple-system, "Segoe UI", Roboto, sans-serif';
        for (const l of GANN_LEVELS) {
          const edge = l === 0 || l === 1;
          ctx.strokeStyle = rgba(d.color, edge ? 0.9 : 0.45);
          ctx.setLineDash(edge ? dash : [3, 3]);
          line(left + w * l, top, left + w * l, bottom);
          line(left, top + h * l, right, top + h * l);
          ctx.setLineDash([]);
          ctx.fillStyle = rgba(d.color, 0.9);
          ctx.textAlign = 'center'; ctx.textBaseline = 'top';
          if (w > 260 || edge) ctx.fillText(gannLabel(l), left + w * l, bottom + 3);
          ctx.textAlign = 'right'; ctx.textBaseline = 'middle';
          if (h > 140 || edge) ctx.fillText(gannLabel(1 - l), left - 4, top + h * l);
        }
        ctx.strokeStyle = d.color;
        ctx.lineWidth = width(1.5);
        ctx.setLineDash(dash);
        line(x1, y1, x2, y2);
        line(x1, y2, x2, y1);
        break;
      }
      case 'channel': {
        const off = d.p3.price - this._linePriceAt(d.p1, d.p2, d.p3.time);
        const ya = this._y(d.p1.price + off), yb = this._y(d.p2.price + off);
        if (ya == null || yb == null) break;
        ctx.fillStyle = rgba(d.color, 0.12);
        ctx.beginPath(); ctx.moveTo(x1, y1); ctx.lineTo(x2, y2); ctx.lineTo(x2, yb); ctx.lineTo(x1, ya); ctx.closePath(); ctx.fill();
        line(x1, y1, x2, y2);
        line(x1, ya, x2, yb);
        ctx.setLineDash([4, 4]); ctx.lineWidth = 1;
        line(x1, (y1 + ya) / 2, x2, (y2 + yb) / 2);
        ctx.setLineDash([]);
        break;
      }
      case 'fib': {
        const left = Math.min(x1, x2), right = Math.max(x1, x2);
        let prevY = null;
        ctx.setLineDash([]);
        for (const [lvl, color] of FIB_LEVELS) {
          const price = d.p2.price + (d.p1.price - d.p2.price) * lvl;
          const y = this._y(price);
          if (y == null) continue;
          if (prevY != null) {
            ctx.fillStyle = rgba(color, 0.1);
            ctx.fillRect(left, Math.min(prevY, y), right - left, Math.abs(y - prevY));
          }
          ctx.strokeStyle = color;
          ctx.lineWidth = 1;
          line(left, y, right, y);
          ctx.fillStyle = color;
          ctx.textAlign = 'right';
          ctx.textBaseline = 'middle';
          ctx.fillText(`${lvl} (${this.formatPrice(price)})`, left - 6, y);
          prevY = y;
        }
        ctx.setLineDash([4, 4]);
        ctx.strokeStyle = '#8E8A82';
        line(x1, y1, x2, y2);
        ctx.setLineDash([]);
        break;
      }
      case 'measure': {
        const up = d.p2.price >= d.p1.price;
        const col = up ? '#4FA3F7' : '#EC5246';
        ctx.setLineDash([]);
        ctx.fillStyle = rgba(col, 0.15);
        ctx.fillRect(Math.min(x1, x2), Math.min(y1, y2), Math.abs(x2 - x1), Math.abs(y2 - y1));
        ctx.strokeStyle = col;
        ctx.lineWidth = 1;
        const mx = (x1 + x2) / 2, my = (y1 + y2) / 2;
        line(mx, y1, mx, y2);
        line(x1, my, x2, my);
        const dp = d.p2.price - d.p1.price;
        const pct = d.p1.price ? (dp / d.p1.price) * 100 : 0;
        const nb = Math.round(this.logicalFromTime(d.p2.time) - this.logicalFromTime(d.p1.time));
        const secs = Math.abs(d.p2.time - d.p1.time);
        const dur = secs >= 86400 ? t('draw.durD', { n: Math.round(secs / 86400) })
          : secs >= 3600 ? t('draw.durH', { n: Math.round(secs / 3600) }) : t('draw.durM', { n: Math.round(secs / 60) });
        this._label(ctx, `${dp >= 0 ? '+' : ''}${this.formatPrice(dp)} (${pct >= 0 ? '+' : ''}${fixed(pct, 2)}%)\n${t('draw.measure', { n: nb, dur })}`,
          mx, up ? Math.min(y1, y2) - 22 : Math.max(y1, y2) + 22, col);
        break;
      }
      case 'long': case 'short': {
        const y3 = this._y(d.p3.price);
        if (y3 == null) break;
        ctx.setLineDash([]);
        const left = Math.min(x1, x2), w = Math.abs(x2 - x1);
        ctx.fillStyle = 'rgba(52, 184, 134, 0.2)';
        ctx.fillRect(left, Math.min(y1, y2), w, Math.abs(y2 - y1));
        ctx.fillStyle = 'rgba(236, 82, 70, 0.2)';
        ctx.fillRect(left, Math.min(y1, y3), w, Math.abs(y3 - y1));
        ctx.strokeStyle = '#8E8A82';
        ctx.lineWidth = 1;
        line(left, y1, left + w, y1);
        const entry = d.p1.price, target = d.p2.price, stop = d.p3.price;
        const rr = Math.abs(stop - entry) ? Math.abs(target - entry) / Math.abs(stop - entry) : 0;
        // Entry, Target and Stop chips in one column right of the box, always in that order, centered on the entry line.
        const { symbol, precision } = this.getInstrument();
        const unit = resolveUnit(posUnit.get(), symbol, precision);
        const qty = this.getQty();
        const dist = (price) => {
          const money = formatMoney(d.type === 'long' ? price - entry : entry - price, qty); // gain (+) or loss (-) at that level
          return formatDistance(toUnits(price - entry, unit, { entry }), unit.id) + (money ? ` · ${money}` : '');
        };
        const chips = [
          { text: t(d.type === 'long' ? 'draw.pos.long' : 'draw.pos.short', { price: this.formatPrice(entry), rr: fixed(rr, 2) }), bg: '#34373C', y: y1 },
          { text: t('draw.pos.target', { price: this.formatPrice(target), dist: dist(target) }), bg: '#34B886', y: y2 },
          { text: t('draw.pos.stop', { price: this.formatPrice(stop), dist: dist(stop) }), bg: '#EC5246', y: y3 },
        ];
        ctx.font = '600 11px -apple-system, "Segoe UI", Roboto, sans-serif';
        const lay = layoutChipColumn({ boxRight: left + w, chartWidth: size.width, widths: chips.map((c) => ctx.measureText(c.text).width + 12),
          anchorY: y1, gap: 24, top: 12, bottom: size.height - 12 });
        // A saved position can predate the checks and have a level on the wrong side: say so on the chart.
        if (!levelsValid(d.type, { entry, target, stop })) {
          this._label(ctx, `⚠ ${t('draw.pos.invalid')}`, lay.left, Math.max(14, Math.min(lay.ys[0], ...lay.ys) - 26), '#E0A030', 'left', 11, '#1B1305');
        }
        chips.forEach((c, i) => {
          // A leader line from the level (at the box edge) to its chip; a level off the pane gets its line at the pane edge.
          ctx.save();
          ctx.globalAlpha = 0.9;
          ctx.strokeStyle = c.bg;
          ctx.lineWidth = 1.5;
          ctx.setLineDash([4, 3]);
          line(Math.min(left + w, lay.left - 3), Math.max(0, Math.min(size.height, c.y)), lay.left - 3, lay.ys[i]);
          ctx.restore();
          this._label(ctx, c.text, lay.left, lay.ys[i], c.bg, 'left');
        });
        break;
      }
      default: break;
    }
    if (active) this._handlesOf(ctx, d);
  }

  /** Handles of a selected drawing: round to drag, square when it's locked. */
  _handlesOf(ctx, d) {
    const locked = this.isLocked(d);
    ctx.setLineDash([]);
    for (const [, hx, hy] of this._handles(d)) this._handle(ctx, hx, hy, d.color, locked);
  }

  _handle(ctx, x, y, color, square = false) {
    ctx.beginPath();
    if (square) ctx.rect(x - 4, y - 4, 8, 8); else ctx.arc(x, y, 4.5, 0, Math.PI * 2);
    ctx.fillStyle = square ? color : this.theme.bg;
    ctx.fill();
    ctx.lineWidth = 2;
    ctx.strokeStyle = square ? this.theme.bg : color;
    ctx.stroke();
  }
}
