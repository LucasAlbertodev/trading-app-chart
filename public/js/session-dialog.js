// "Create a session" (like FX Replay) when Replay is pressed: name, balance, strategy, asset and
// its data source, timeframe, and a start and end date. Plus the "Historical data" manager:
// import CSV files (Dukascopy exports and others) and see or delete what was imported.

import { lang, locale } from './i18n.js';
import { esc } from './util.js';
import { historyDatasets } from './datafeed.js';

const TXT = {
  es: {
    title: 'Crear sesión', backtesting: 'Backtesting', name: 'Nombre de la sesión', namePh: 'Ponle nombre a tu sesión',
    balance: 'Balance de la cuenta', custom: 'Personalizado', strategy: 'Estrategia', newStrategy: '+ Nueva estrategia…', newStrategyPh: 'Nombre de la nueva estrategia',
    asset: 'Activo', imported: 'Datos importados (Dukascopy / CSV)', capital: 'Capital.com (en vivo, historial limitado)', current: 'Gráfico actual',
    timeframe: 'Temporalidad', start: 'Fecha de inicio', end: 'Fecha de fin', endHint: 'La sesión se detiene en esta fecha.',
    importBtn: 'Importar CSV…', manage: 'Datos históricos', cancel: 'Cancelar', create: 'Crear sesión', quick: 'Replay rápido: elegir una vela en el gráfico',
    available: 'Datos disponibles: {from} → {to} ({tf})', capitalHint: 'Capital.com guarda poco historial en temporalidades pequeñas. Para años de datos de 1 a 15 minutos, importa los CSV de Dukascopy.',
    noData: 'No hay datos importados de este activo para esas fechas: empezará en la primera fecha disponible.', needName: 'Ponle un nombre a la sesión.', needStart: 'Elige la fecha de inicio.', badRange: 'La fecha de fin debe ser posterior a la de inicio.',
    histTitle: 'Datos históricos', histIntro: 'Importa velas de 1 minuto (o de cualquier temporalidad) en CSV. Se guardan en este ordenador y sirven para replay y backtesting en cualquier temporalidad, sin conexión.',
    histHow: 'Cómo obtenerlos de Dukascopy: en dukascopy.com → Historical Data Feed elige el instrumento (EUR/USD, USA500.IDX/USD, USATECH.IDX/USD, XAU/USD), velas de 1 minuto, precio BID, el rango de fechas, y descarga el CSV. Repite por año si el rango es grande.',
    histEmpty: 'Todavía no hay datos importados.', histSymbol: 'Instrumento (opcional, se detecta del nombre del archivo)', histImport: 'Importar archivos CSV…', histDelete: 'Borrar',
    histConfirm: '¿Borrar los datos importados de {sym}? No se puede deshacer.', histDone: 'Importado {file}: {n} velas de {sym} ({from} → {to}).', histFail: 'No se pudo importar {file}: {e}',
    histProgress: 'Importando {file} ({i}/{n})… {rows} filas', desktopOnly: 'La importación de CSV está disponible en la app de escritorio.', bars: 'velas', min: 'min',
  },
  en: {
    title: 'Create a session', backtesting: 'Backtesting', name: 'Session name', namePh: 'Name your session',
    balance: 'Account balance', custom: 'Custom', strategy: 'Strategy', newStrategy: '+ New strategy…', newStrategyPh: 'New strategy name',
    asset: 'Asset', imported: 'Imported data (Dukascopy / CSV)', capital: 'Capital.com (live, limited history)', current: 'Current chart',
    timeframe: 'Timeframe', start: 'Start date', end: 'End date', endHint: 'The session stops at this date.',
    importBtn: 'Import CSV…', manage: 'Historical data', cancel: 'Cancel', create: 'Create session', quick: 'Quick replay: pick a candle on the chart',
    available: 'Data available: {from} → {to} ({tf})', capitalHint: 'Capital.com keeps little history on small timeframes. For years of 1- to 15-minute data, import Dukascopy CSV files.',
    noData: 'No imported data for this asset on those dates: it will start at the first date available.', needName: 'Name the session.', needStart: 'Pick the start date.', badRange: 'The end date must be after the start date.',
    histTitle: 'Historical data', histIntro: 'Import 1-minute (or any timeframe) candles as CSV. They are stored on this computer and work for replay and backtesting at any timeframe, offline.',
    histHow: 'Getting them from Dukascopy: on dukascopy.com → Historical Data Feed, pick the instrument (EUR/USD, USA500.IDX/USD, USATECH.IDX/USD, XAU/USD), 1-minute candles, BID price and the date range, and download the CSV. Repeat per year for long ranges.',
    histEmpty: 'No imported data yet.', histSymbol: 'Instrument (optional, detected from the file name)', histImport: 'Import CSV files…', histDelete: 'Delete',
    histConfirm: 'Delete the imported {sym} data? This cannot be undone.', histDone: 'Imported {file}: {n} {sym} candles ({from} → {to}).', histFail: 'Could not import {file}: {e}',
    histProgress: 'Importing {file} ({i}/{n})… {rows} rows', desktopOnly: 'CSV import is available in the desktop app.', bars: 'candles', min: 'min',
  },
};
const L = (k, vars = {}) => String((TXT[lang] || TXT[String(lang).startsWith('es') ? 'es' : 'en'] || TXT.en)[k] ?? TXT.en[k] ?? k)
  .replace(/\{(\w+)\}/g, (_, v) => (vars[v] ?? ''));

const BALANCES = [10000, 50000, 100000, 250000];
const TFS = ['1m', '5m', '15m', '30m', '1h', '4h', '1D'];
const CAPITAL = [['CAPITAL:US100', 'US Tech 100'], ['CAPITAL:US500', 'US 500'], ['CAPITAL:US30', 'Wall Street 30'], ['CAPITAL:DE40', 'Germany 40'], ['CAPITAL:GOLD', 'Gold'], ['CAPITAL:EURUSD', 'EUR/USD']];
const day = (t) => new Date(t * 1000).toISOString().slice(0, 10);
const utcOf = (dateStr, end = false) => (dateStr ? Date.parse(`${dateStr}T00:00:00Z`) / 1000 + (end ? 86399 : 0) : null);
const money = (v) => `$${Number(v).toLocaleString(locale, { maximumFractionDigits: 0 })}`;
const resLabel = (res) => (res % 86400 === 0 ? `${res / 86400}D` : res % 3600 === 0 ? `${res / 3600}h` : `${res / 60} ${L('min')}`);

/** Session dialog: returns a promise of { symbol, tf, fromUtc, toUtc, name, balance, strategyId } or null. */
export class SessionDialog {
  constructor({ journal, toast = () => {} }) {
    this.getJournal = journal; // () => Journal (the backtesting panel's, loaded asynchronously)
    this.toast = toast;
    this.datasets = [];
    this.build();
  }

  build() {
    const el = document.createElement('div');
    el.className = 'modal sd-modal';
    el.hidden = true;
    el.innerHTML = `<div class="modal-card sd-card" role="dialog" aria-label="${esc(L('title'))}">
      <div class="modal-head"><span>${esc(L('title'))} <small class="sd-kind">${esc(L('backtesting'))}</small></span><button type="button" class="close" aria-label="${esc(L('cancel'))}">×</button></div>
      <form class="form sd-form" novalidate>
        <label class="sd-col"><span>${esc(L('name'))} *</span><input name="name" class="field" maxlength="120" placeholder="${esc(L('namePh'))}" required></label>
        <div class="sd-col"><span class="sd-label">${esc(L('balance'))} *</span>
          <div class="sd-chips">${BALANCES.map((b) => `<button type="button" class="sd-chip" data-bal="${b}">${money(b)}</button>`).join('')}
            <button type="button" class="sd-chip" data-bal="custom">${esc(L('custom'))}</button>
            <input name="balance" class="field sd-custom" type="number" min="100" step="100" hidden aria-label="${esc(L('custom'))}"></div></div>
        <label class="sd-col"><span>${esc(L('strategy'))}</span><select name="strategy" class="field"></select></label>
        <input name="newStrategy" class="field" maxlength="80" placeholder="${esc(L('newStrategyPh'))}" hidden>
        <div class="sd-row">
          <label class="sd-col sd-grow"><span>${esc(L('asset'))} *</span><select name="asset" class="field"></select></label>
          <label class="sd-col"><span>${esc(L('timeframe'))}</span><select name="tf" class="field">${TFS.map((t) => `<option value="${t}">${t}</option>`).join('')}</select></label>
        </div>
        <p class="form-note sd-avail"></p>
        <div class="sd-row">
          <label class="sd-col sd-grow"><span>${esc(L('start'))} *</span><input name="from" class="field" type="date" required></label>
          <label class="sd-col sd-grow"><span>${esc(L('end'))}</span><input name="to" class="field" type="date"></label>
        </div>
        <p class="form-note">${esc(L('endHint'))}</p>
        <p class="form-note set-status sd-status"></p>
        <div class="pop-actions sd-actions">
          <button type="button" class="link-btn sd-quick">${esc(L('quick'))}</button>
          <span class="spacer"></span>
          <button type="button" class="btn-ghost sd-hist">${esc(L('manage'))}</button>
          <button type="button" class="btn-ghost sd-cancel">${esc(L('cancel'))}</button>
          <button type="submit" class="btn-primary">${esc(L('create'))}</button>
        </div>
      </form></div>`;
    document.body.appendChild(el);
    this.el = el;
    this.form = el.querySelector('form');
    const f = this.form;
    el.addEventListener('keydown', (e) => { e.stopPropagation(); if (e.key === 'Escape') this.close(null); });
    el.addEventListener('mousedown', (e) => { if (e.target === el) this.close(null); });
    el.querySelector('.close').addEventListener('click', () => this.close(null));
    el.querySelector('.sd-cancel').addEventListener('click', () => this.close(null));
    el.querySelector('.sd-quick').addEventListener('click', () => this.close('quick'));
    el.querySelector('.sd-hist').addEventListener('click', () => this.history.open(() => this.refreshAssets()));
    el.querySelector('.sd-chips').addEventListener('click', (e) => {
      const b = e.target.closest('[data-bal]');
      if (b) this.setBalance(b.dataset.bal);
    });
    f.strategy.addEventListener('change', () => { f.newStrategy.hidden = f.strategy.value !== '__new'; if (!f.newStrategy.hidden) f.newStrategy.focus(); });
    f.asset.addEventListener('change', () => this.syncAvail());
    f.tf.addEventListener('change', () => this.syncAvail());
    f.addEventListener('submit', (e) => { e.preventDefault(); this.submit(); });
    this.history = new HistoryManager({ toast: this.toast });
  }

  setBalance(v) {
    this.balance = v;
    this.el.querySelectorAll('[data-bal]').forEach((b) => b.classList.toggle('on', b.dataset.bal === String(v)));
    const custom = this.form.balance;
    custom.hidden = v !== 'custom';
    if (v === 'custom') custom.focus();
  }

  async refreshAssets(keep = null) {
    this.datasets = await historyDatasets().catch(() => []);
    const f = this.form;
    const cur = keep || f.asset.value;
    const uniq = [...new Map(this.datasets.map((d) => [d.symbol, d])).values()];
    const opt = (v, label) => `<option value="${esc(v)}">${esc(label)}</option>`;
    f.asset.innerHTML = (uniq.length ? `<optgroup label="${esc(L('imported'))}">${uniq.map((d) => opt(`LOCAL:${d.symbol}`, `${d.name} · ${day(d.first).slice(0, 4)}–${day(d.last).slice(0, 4)}`)).join('')}</optgroup>` : '')
      + `<optgroup label="${esc(L('capital'))}">${CAPITAL.map(([v, n]) => opt(v, n)).join('')}</optgroup>`
      + (this.current && ![...uniq.map((d) => `LOCAL:${d.symbol}`), ...CAPITAL.map(([v]) => v)].includes(this.current)
        ? `<optgroup label="${esc(L('current'))}">${opt(this.current, this.current.split(':').pop())}</optgroup>` : '');
    const values = [...f.asset.options].map((o) => o.value);
    f.asset.value = values.includes(cur) ? cur : values.includes(this.current) ? this.current : values[0];
    this.syncAvail();
  }

  /** The data range of the chosen asset (imported data), or a hint about Capital.com's depth. */
  syncAvail() {
    const f = this.form;
    const note = this.el.querySelector('.sd-avail');
    const sym = f.asset.value;
    if (sym.startsWith('LOCAL:')) {
      const ds = this.datasets.filter((d) => d.symbol === sym.slice(6));
      const first = Math.min(...ds.map((d) => d.first)), last = Math.max(...ds.map((d) => d.last));
      note.textContent = L('available', { from: day(first), to: day(last), tf: ds.map((d) => resLabel(d.res)).join(', ') });
      f.from.min = day(first); f.from.max = day(last); f.to.min = day(first); f.to.max = day(last);
      this.range = { first, last };
    } else {
      note.textContent = sym.startsWith('CAPITAL:') ? L('capitalHint') : '';
      for (const k of ['min', 'max']) { f.from[k] = ''; f.to[k] = ''; }
      f.from.max = day(Date.now() / 1000); f.to.max = day(Date.now() / 1000);
      this.range = null;
    }
  }

  /** Opens the dialog for the active chart. Resolves with the choices, 'quick', or null. */
  async open({ symbol, tf }) {
    const j = this.getJournal();
    this.current = symbol;
    const f = this.form;
    f.reset();
    f.newStrategy.hidden = true;
    const st = this.el.querySelector('.sd-status');
    st.textContent = '';
    st.className = 'form-note set-status sd-status';
    f.strategy.innerHTML = j.strategiesOf().map((s) => `<option value="${esc(s.id)}">${esc(s.name)}</option>`).join('')
      + `<option value="__new">${esc(L('newStrategy'))}</option>`;
    f.strategy.value = j.data.activeStrategyId;
    this.setBalance(100000);
    f.tf.value = TFS.includes(tf) ? tf : '5m';
    await this.refreshAssets(symbol);
    this.el.hidden = false;
    f.name.focus();
    return new Promise((resolve) => { this.resolve = resolve; });
  }

  close(result) {
    this.el.hidden = true;
    const r = this.resolve;
    this.resolve = null;
    r?.(result);
  }

  submit() {
    const f = this.form;
    const status = this.el.querySelector('.sd-status');
    const fail = (msg, field) => { status.textContent = msg; status.className = 'form-note set-status sd-status bad'; field?.focus(); };
    const name = f.name.value.trim();
    if (!name) return fail(L('needName'), f.name);
    if (!f.from.value) return fail(L('needStart'), f.from);
    const fromUtc = utcOf(f.from.value), toUtc = utcOf(f.to.value, true);
    if (toUtc != null && toUtc <= fromUtc) return fail(L('badRange'), f.to);
    const balance = this.balance === 'custom' ? Number(f.balance.value) : Number(this.balance);
    if (!(balance >= 100)) return fail(L('custom'), f.balance);
    let strategyId = f.strategy.value;
    if (strategyId === '__new') {
      const n = f.newStrategy.value.trim();
      if (!n) return fail(L('newStrategyPh'), f.newStrategy);
      strategyId = this.getJournal().addStrategy(n).id;
    }
    if (this.range && (fromUtc > this.range.last || (toUtc != null && toUtc < this.range.first))) this.toast(L('noData'));
    this.close({ symbol: f.asset.value, tf: f.tf.value, fromUtc, toUtc, name, balance, strategyId });
  }
}

/** Imported datasets: list, import CSV files (desktop app), delete. */
export class HistoryManager {
  constructor({ toast }) {
    this.toast = toast;
    const el = document.createElement('div');
    el.className = 'modal sd-modal';
    el.hidden = true;
    el.innerHTML = `<div class="modal-card sd-card" role="dialog" aria-label="${esc(L('histTitle'))}">
      <div class="modal-head"><span>${esc(L('histTitle'))}</span><button type="button" class="close" aria-label="${esc(L('cancel'))}">×</button></div>
      <div class="form">
        <p class="form-note">${esc(L('histIntro'))}</p>
        <p class="form-note">${esc(L('histHow'))}</p>
        <div class="hm-list"></div>
        <label class="sd-col"><span>${esc(L('histSymbol'))}</span><input class="field hm-symbol" maxlength="24" placeholder="EURUSD, USA500IDXUSD, USATECHIDXUSD, XAUUSD"></label>
        <p class="form-note set-status hm-status"></p>
        <div class="pop-actions"><button type="button" class="btn-primary hm-import">${esc(L('histImport'))}</button></div>
      </div></div>`;
    document.body.appendChild(el);
    this.el = el;
    el.addEventListener('keydown', (e) => { e.stopPropagation(); if (e.key === 'Escape') this.close(); });
    el.addEventListener('mousedown', (e) => { if (e.target === el) this.close(); });
    el.querySelector('.close').addEventListener('click', () => this.close());
    el.querySelector('.hm-import').addEventListener('click', () => this.import());
    el.querySelector('.hm-list').addEventListener('click', (e) => this.onList(e));
    window.wicklineDesktop?.onHistoryProgress?.((p) => {
      this.status(L('histProgress', { file: p.file, i: p.index + 1, n: p.files, rows: Number(p.rows || 0).toLocaleString(locale) }));
    });
  }

  status(msg, cls = '') { const s = this.el.querySelector('.hm-status'); s.textContent = msg; s.className = `form-note set-status hm-status ${cls}`; }

  async open(onChange = null) {
    this.onChange = onChange;
    this.el.hidden = false;
    const api = window.wicklineDesktop;
    this.el.querySelector('.hm-import').disabled = !api?.importHistory;
    this.status(api?.importHistory ? '' : L('desktopOnly'));
    await this.render();
  }

  close() { this.el.hidden = true; this.onChange?.(); }

  async render() {
    const list = await historyDatasets().catch(() => []);
    this.el.querySelector('.hm-list').innerHTML = list.length ? `<table class="bt-table"><tbody>${list.map((d) => `<tr>
        <td><b>${esc(d.symbol)}</b><br><small class="muted">${esc(d.name)}</small></td><td>${esc(resLabel(d.res))}</td>
        <td>${esc(day(d.first))} → ${esc(day(d.last))}</td><td>${Number(d.count).toLocaleString(locale)} ${esc(L('bars'))}</td>
        <td>${(d.size / 1048576).toFixed(1)} MB</td>
        <td><button type="button" class="tb-btn" data-del="${esc(d.symbol)}" data-res="${d.res}">${esc(L('histDelete'))}</button></td></tr>`).join('')}</tbody></table>`
      : `<p class="muted">${esc(L('histEmpty'))}</p>`;
  }

  async onList(e) {
    const b = e.target.closest('[data-del]');
    if (!b || !confirm(L('histConfirm', { sym: b.dataset.del }))) return;
    await window.wicklineDesktop?.deleteHistory?.(b.dataset.del, b.dataset.res);
    this.render();
  }

  async import() {
    const api = window.wicklineDesktop;
    if (!api?.importHistory) return;
    const btn = this.el.querySelector('.hm-import');
    btn.disabled = true;
    this.status('…');
    try {
      const r = await api.importHistory({ symbol: this.el.querySelector('.hm-symbol').value });
      const lines = (r?.results || []).map((x) => (x.ok
        ? L('histDone', { file: x.file, n: Number(x.added).toLocaleString(locale), sym: x.symbol, from: day(x.first), to: day(x.last) })
        : L('histFail', { file: x.file, e: x.error })));
      this.status(lines.join('\n'), (r?.results || []).some((x) => !x.ok) ? 'bad' : 'ok');
    } catch (err) {
      this.status(String(err.message || err), 'bad');
    }
    btn.disabled = false;
    this.render();
  }
}
