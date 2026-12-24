/* Iteration 3B core: shared state, small components, charts, popovers and the DOM wiring that lets
   screens3.js take over the Home, Targets, Planner and Calibration routes without touching app.js. */
import { ic, sm, esc, fl, ball, btn, kw, shell } from './app.js';
import * as K from './sky3.js';

export const S = {
  date: K.TODAY, siteId: 'home', calYm: '2026-12',
  crit: { alt: 30, dark: 'Astronomical', moon: 'Per-band rules', min: 60, moonless: false },
  favs: new Set(['m1', 'n7000', 'm42']), projects: { ...K.PROJECT_OF },
  pop: null, dlg: null, toast: '',
};
export const H = {};          // click handlers: name -> (arg, el, ev)
export const HC = {};         // change/input handlers: name -> (value, el, ev)
export const VIEW = {};       // 'home' | 'targets' | 'planner' | 'calibration' -> (P, v) => html
export const POP = {};        // popover kinds -> (pop) => html
export const DLG = {};        // dialog kinds -> (dlg) => html
export const LAYERS = [];     // extra overlay renderers: () => html
export const ESC = [];        // () => true when Escape closed something
export const site = () => K.SITES.find((s) => s.id === S.siteId);
export const tcol = (t) => `var(--tc${t.col})`;
export const tdot = (t) => `<i class="tdot" style="--c:${tcol(t)}"></i>`;

/* ---------- small components ---------- */
/* D / F / B squares: one neutral shape, coloured by STATUS only (never by filter). */
export const KSTAT = { ok: 'Master available', no: 'Missing', stale: 'Stale or mismatched', pending: 'Raw set, to stack', na: 'Not needed' };
export const kd = (k, st = '', tip = '') => `<span class="kd kd-${k.toLowerCase()}${st ? ' ' + st : ''}" data-tip="${K.KIND[k]}${st ? ', ' + KSTAT[st].toLowerCase() : ''}${tip ? ': ' + esc(tip) : ''}" aria-label="${K.KIND[k]}${st ? ', ' + KSTAT[st].toLowerCase() : ''}">${k}</span>`;
export const kdLegend = () => `<div class="helppop kdleg"><div class="menu-label">Status</div>${['ok', 'no', 'stale', 'pending', 'na'].map((s) => `<div class="row3">${kd('D', s)}<span>${KSTAT[s]}</span></div>`).join('')}<div class="t-meta">D dark · F flat · B bias</div></div>`;
POP.kdleg = kdLegend;
H.kdleg = (a, el) => openPop('kdleg', el, {}, 220);

/* ---------- empty, loading and error states (shown from the State group in the top bar) ---------- */
export const emptyState = (icon, title, actions = '') => `<div class="empty3">${sm(icon)}<b>${title}</b>${actions ? `<div class="row3">${actions}</div>` : ''}</div>`;
export const skeleton = (n = 6) => `<div class="skel3" role="status" aria-label="Loading">${Array.from({ length: n }, (_, i) => `<div class="skr"><i style="width:${24 + ((i * 17) % 30)}%"></i><i style="width:${12 + ((i * 11) % 18)}%"></i><i style="width:${30 + ((i * 7) % 25)}%"></i></div>`).join('')}</div>`;
export const errorState = (title, actions) => `<div class="empty3 err3" role="alert">${sm('warning')}<b>${title}</b><div class="row3">${actions}</div></div>`;
S.demo = 'normal';
const STATES = {
  targets: { icon: 'targets', empty: ['No Targets yet', '<button class="btn btn-sm btn-primary" data-x="addtgt">Add Target…</button>'], err: ['No observing site', '<button class="btn btn-sm btn-primary" data-x="demo" data-arg="normal">Add a site…</button>'] },
  planner: { icon: 'calendar', empty: ['Nothing planned', '<button class="btn btn-sm btn-primary" data-x="demo" data-arg="normal">Add Targets</button>'], err: ['No observing site', '<button class="btn btn-sm btn-primary" data-x="demo" data-arg="normal">Add a site…</button>'] },
  calibration: { icon: 'calibration', empty: ['No calibration frames', '<a class="btn btn-sm btn-primary" href="#/import/source">Import…</a>'], err: ['Could not read the masters', '<button class="btn btn-sm" data-x="demo" data-arg="normal">Retry</button>'] },
  home: { icon: 'home', empty: ['Library is empty', '<a class="btn btn-sm btn-primary" href="#/import/source">Import…</a>'], err: ['Scan failed', '<button class="btn btn-sm" data-x="demo" data-arg="normal">Retry</button>'] },
};
H.demo = (a) => { S.demo = a; };
function stateView(key, P, orig) {
  const st = STATES[key], t = { home: 'Home', targets: 'Targets', planner: 'Planner', calibration: 'Calibration' }[key];
  const body = S.demo === 'loading' ? skeleton(8) : S.demo === 'empty' ? emptyState(st.icon, ...st.empty) : errorState(...st.err);
  return shell3(P, key, t, '', `<div class="state3">${body}</div>`);
}
export const fav = (id) => `<button class="btn btn-quiet btn-icon btn-sm star${S.favs.has(id) ? ' on' : ''}" data-x="fav" data-arg="${id}" aria-pressed="${S.favs.has(id)}" aria-label="Favourite" data-tip="${S.favs.has(id) ? 'Remove from favourites' : 'Favourite'}">${sm('star')}</button>`;
export function moonSvg(illum, waxing = true, cls = 'moon') {
  const r = 5.5, rx = (r * Math.abs(1 - 2 * illum)).toFixed(2), sw = illum > 0.5 ? 1 : 0;
  const lit = illum > 0.97 ? `<circle class="lit" cx="6" cy="6" r="5.5"/>` : illum < 0.03 ? '' : `<path class="lit" ${waxing ? '' : 'transform="translate(12 0) scale(-1 1)"'} d="M6 .5A5.5 5.5 0 0 1 6 11.5A${rx} 5.5 0 0 ${sw} 6 .5Z"/>`;
  return `<svg class="${cls}" viewBox="0 0 12 12" aria-hidden="true"><circle class="unlit" cx="6" cy="6" r="5.5"/>${lit}</svg>`;
}
export const moonOf = (date) => { const m = K.moonInfo(date); return moonSvg(m.illum, m.waxing); };
export const seg = (items, cur, x) => `<span class="seg seg-sm">${items.map(([k, l, i]) => `<button data-x="${x}" data-arg="${k}" aria-pressed="${cur === k}">${i ? sm(i) : ''}${l}</button>`).join('')}</span>`;
export const chip = (label, x, arg, on, extra = '') => `<button class="chip3${on ? ' on' : ''}" data-x="${x}" data-arg="${esc(arg)}" aria-pressed="${!!on}">${label}${extra}</button>`;
export const sec = (icon, title, count, action, body, cls = '') => `<section class="card3 ${cls}"><header class="card3-h">${icon ? sm(icon) : ''}<h2>${title}</h2>${count !== '' && count != null ? `<span class="cnt3">${count}</span>` : ''}<span class="grow3"></span>${action || ''}</header><div class="card3-b">${body}</div></section>`;
export const help = (text) => `<button class="btn btn-quiet btn-icon btn-sm" data-x="help" data-arg="${esc(text)}" aria-label="Help" data-tip="Help">${sm('circle-help')}</button>`;

/* ---------- the date bar: previous, calendar popover, next, today ---------- */
export const dateBar = (key = 'date') => `<span class="datebar"><button class="btn btn-sm btn-icon" data-x="dshift" data-arg="${key}:-1" aria-label="Previous day">${sm('chevron-left')}</button><button class="btn btn-sm" data-x="dcal" data-arg="${key}" aria-label="Choose a date">${sm('calendar')}${K.dlabel(S[key], { year: true })}</button><button class="btn btn-sm btn-icon" data-x="dshift" data-arg="${key}:1" aria-label="Next day">${sm('chevron-right')}</button><button class="btn btn-sm btn-quiet" data-x="dshift" data-arg="${key}:0" ${S[key] === K.TODAY ? 'aria-disabled="true"' : ''}>Today</button></span>`;
POP.cal = (p) => {
  const [y, m] = S.calYm.split('-').map(Number), first = `${y}-${String(m).padStart(2, '0')}-01`, off = K.dow(first), n = K.daysInMonth(y, m), sel = S[p.key];
  let cells = '';
  for (let i = 0; i < off; i++) cells += '<span></span>';
  for (let d = 1; d <= n; d++) { const ds = `${y}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`, mi = K.moonInfo(ds); cells += `<button class="cd${ds === sel ? ' sel' : ''}${ds === K.TODAY ? ' today' : ''}" data-x="dpick" data-arg="${p.key}:${ds}" aria-label="${K.dlabel(ds, { year: true })}"><b>${d}</b>${moonSvg(mi.illum, mi.waxing)}</button>`; }
  return `<div class="calpop"><div class="row3"><button class="btn btn-sm btn-icon btn-quiet" data-x="calm" data-arg="-1" aria-label="Previous month">${sm('chevron-left')}</button><b class="grow3 ctr">${K.MONTHS[m - 1]} ${y}</b><button class="btn btn-sm btn-icon btn-quiet" data-x="calm" data-arg="1" aria-label="Next month">${sm('chevron-right')}</button></div><div class="calg">${['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'].map((d) => `<i>${d[0]}</i>`).join('')}${cells}</div></div>`;
};
H.dshift = (a) => { const [k, n] = a.split(':'); S[k] = +n === 0 ? K.TODAY : K.addDays(S[k], +n); };
H.dcal = (a, el) => { S.calYm = S[a].slice(0, 7); openPop('cal', el, { key: a }, 236); };
H.dpick = (a) => { const [k, d] = a.split(':'); S[k] = d; S.pop = null; };
H.calm = (a) => { const [y, m] = S.calYm.split('-').map(Number), d = new Date(Date.UTC(y, m - 1 + +a, 1)); S.calYm = d.toISOString().slice(0, 7); };
H.help = (a, el) => openPop('help', el, { text: a }, 280);
POP.help = (p) => `<div class="helppop">${p.text}</div>`;

/* ---------- popovers: one at a time, anchored to the clicked element ---------- */
export function openPop(kind, el, extra = {}, w = 260) {
  const root = el.closest('.app.v3'), rr = root.getBoundingClientRect(), r = el.getBoundingClientRect();
  if (S.pop && S.pop.kind === kind && S.pop.anchor === (extra.anchor || el.dataset.arg) && !extra.keep) { S.pop = null; return; }
  S.pop = { kind, x: Math.max(8, Math.min(r.left - rr.left, rr.width - w - 12)), y: Math.min(r.bottom - rr.top + 4, rr.height - 220), w, anchor: extra.anchor || el.dataset.arg, ...extra };
}
const popHtml = () => (S.pop && POP[S.pop.kind] ? `<div class="pop3" style="left:${S.pop.x}px;top:${S.pop.y}px;width:${S.pop.w}px" role="dialog">${POP[S.pop.kind](S.pop)}</div>` : '');
export function toast(t) { S.toast = t; clearTimeout(toast.h); toast.h = setTimeout(() => { S.toast = ''; repaintAll(); }, 2400); }

/* ---------- Target chart: one altitude curve, darkness band, window shading, Moon marker ---------- */
export function chart(t, date, o = {}) {
  const mini = !!o.mini, w = o.w || (mini ? 200 : 640), h = o.h || (mini ? 36 : 230), crit = o.crit || S.crit, st = site();
  const sk = o.sk || K.sky(t, date, st, crit), N = sk.N, ad = N.dark.Astronomical;
  const x0 = Math.floor((ad ? ad[0] : 19) - 1.5), x1 = Math.ceil((ad ? ad[1] : 29) + 1.5);
  const L = mini ? 0 : 34, Rr = mini ? 0 : 10, Tp = mini ? 0 : 24, B = mini ? 0 : 24;
  const X = (hh) => L + ((hh - x0) / (x1 - x0)) * (w - L - Rr), Y = (a) => Tp + (1 - Math.max(0, Math.min(90, a)) / 90) * (h - Tp - B);
  let bands = '', i0 = 0;
  const kindAt = (a) => (a > -0.8 ? 'day' : a > -18 ? 'tw' : 'dk');
  for (let i = 1; i <= K.night(date, st).ts.length; i++) {
    if (i === N.ts.length || kindAt(N.sunA[i]) !== kindAt(N.sunA[i0])) { const a = Math.max(N.ts[i0], x0), b = Math.min(N.ts[Math.min(i, N.ts.length - 1)], x1); if (b > a) bands += `<rect class="c3-${kindAt(N.sunA[i0])}" x="${X(a).toFixed(1)}" y="${Tp}" width="${(X(b) - X(a)).toFixed(1)}" height="${h - Tp - B}"/>`; i0 = i; }
  }
  const pts = N.ts.map((hh, i) => [hh, sk.a[i]]).filter(([hh]) => hh >= x0 && hh <= x1);
  const path = pts.map(([hh, a], i) => (i ? 'L' : 'M') + X(hh).toFixed(1) + ' ' + Y(a).toFixed(1)).join('');
  let win = '';
  if (sk.win) { const wp = pts.filter(([hh]) => hh >= sk.win[0] && hh <= sk.win[1]); win = `<path class="c3-win" d="M${X(sk.win[0]).toFixed(1)} ${Y(0)}${wp.map(([hh, a]) => `L${X(hh).toFixed(1)} ${Y(a).toFixed(1)}`).join('')}L${X(sk.win[1]).toFixed(1)} ${Y(0)}Z"/>`; }
  const moonBand = N.moonUp.map(([a, b]) => `<rect class="c3-moonup" x="${X(Math.max(a, x0)).toFixed(1)}" y="${Tp}" width="${Math.max(0, X(Math.min(b, x1)) - X(Math.max(a, x0))).toFixed(1)}" height="${mini ? 3 : 4}"/>`).join('');
  const colour = o.colour ? `style="--c:${o.colour}"` : '';
  const atL = o.at != null && o.at >= x0 && o.at <= x1 ? `<path class="c3-at" vector-effect="non-scaling-stroke" d="M${X(o.at).toFixed(1)} ${Tp}V${h - B}"/>` : "";
  const aria = `${t.n} on ${K.dlabel(date)}: ${sk.win ? 'above ' + crit.alt + '° from ' + K.hhmm(sk.win[0]) + ' to ' + K.hhmm(sk.win[1]) : 'never above ' + crit.alt + '° in the dark'}`;
  if (mini) return `<svg class="c3 c3-mini" ${colour} viewBox="0 0 ${w} ${h}" preserveAspectRatio="none" role="img" aria-label="${esc(aria)}">${bands}${win}${moonBand}${atL}<path class="c3-min" d="M0 ${Y(crit.alt).toFixed(1)}H${w}"/><path class="c3-curve" vector-effect="non-scaling-stroke" d="${path}"/></svg>`;
  let grid = '', ax = '';
  [0, 30, 60, 90].forEach((a) => { grid += `<path class="c3-grid" d="M${L} ${Y(a).toFixed(1)}H${w - Rr}"/>`; ax += `<text class="c3-ax" x="${L - 6}" y="${(Y(a) + 4).toFixed(1)}" text-anchor="end">${a}°</text>`; });
  for (let hh = Math.ceil(x0 / 2) * 2; hh <= x1; hh += 2) ax += `<path class="c3-tick" d="M${X(hh).toFixed(1)} ${h - B}v4"/><text class="c3-ax" x="${X(hh).toFixed(1)}" y="${h - 7}" text-anchor="middle">${K.hhmm(hh)}</text>`;
  const mx = N.moonA.reduce((b, v, i) => (v > N.moonA[b] ? i : b), 0);
  let moonMark = '';
  if (N.moonA[mx] > 0 && N.ts[mx] >= x0 && N.ts[mx] <= x1) moonMark = `<g transform="translate(${(X(N.ts[mx]) - 7).toFixed(1)} ${Tp - 20}) scale(1.15)">${moonSvg(N.illum, N.waxing, 'moon').replace('<svg ', '<svg width="14" height="14" style="width:14px;height:14px;max-width:14px;max-height:14px" ')}</g><text class="c3-ax" x="${(X(N.ts[mx]) + 10).toFixed(1)}" y="${Tp - 10}">Moon ${Math.round(N.illum * 100)} % · ${Math.round(sk.sep)}° away</text>`;
  const pk = pts.reduce((b, p) => (p[1] > b[1] ? p : b), pts[0]);
  const mark = `<circle class="c3-peak" cx="${X(pk[0]).toFixed(1)}" cy="${Y(pk[1]).toFixed(1)}" r="3.5"/><text class="c3-ax c3-pk" x="${X(pk[0]).toFixed(1)}" y="${(Y(pk[1]) - 8).toFixed(1)}" text-anchor="middle">${Math.round(pk[1])}°</text>`;
  return `<svg class="c3 c3-big" ${colour} viewBox="0 0 ${w} ${h}" role="img" aria-label="${esc(aria)}">${bands}${grid}${win}${moonBand}${atL}<path class="c3-min" d="M${L} ${Y(crit.alt).toFixed(1)}H${w - Rr}"/><text class="c3-ax c3-minl" x="${w - Rr - 3}" y="${(Y(crit.alt) - 4).toFixed(1)}" text-anchor="end">min ${crit.alt}°</text><path class="c3-curve" d="${path}"/>${mark}${ax}${moonMark}</svg>`;
}
export const chartKey = () => `<span class="ckey"><span><i class="sw sw-dk"></i>Dark</span><span><i class="sw sw-tw"></i>Twilight</span><span><i class="sw sw-win"></i>Window above minimum</span><span><i class="sw sw-moon"></i>Moon up</span></span>`;

/* ---------- shell with the v3 marker and popover/dialog/toast layers ---------- */
export function shell3(P, cur, title, actions, body, o = {}) {
  let html = shell(P, cur, title, actions, body, o);
  html = html.replace('<div class="app', `<div class="app v3`);
  const dlg = S.dlg && DLG[S.dlg.kind] ? DLG[S.dlg.kind](S.dlg) : '';
  const lay = LAYERS.map((f) => f()).join('');
  const tst = S.toast ? `<div class="toastbox"><div class="toast">${sm('check')}${esc(S.toast)}</div></div>` : '';
  return html.replace(/<\/div>\s*$/, `${lay}${popHtml()}${dlg}${tst}</div>`);
}

/* ---------- New project from a Target: use 3A's PV_newProject when it exists, else a small stub ---------- */
export function newProject(id) {
  if (typeof window.PV_newProject === 'function') { window.PV_newProject(id); return; }
  S.pop = null; S.dlg = { kind: 'np', t: id, name: '', rig: 'C925 + ASI2600MM' };
}
DLG.np = (d) => {
  const t = K.TBY[d.t], nm = d.name || `${t.n} ${K.captured(t.id).total ? 'follow-up' : 'LRGB'}`;
  return `<div class="scrim"><div class="dialog dialog-s" role="dialog" aria-modal="true" aria-label="New project"><div class="dialog-head"><div class="titles"><h2>New project</h2></div><button class="btn btn-quiet btn-icon btn-sm" data-x="dlgx" aria-label="Close">${sm('x')}</button></div>
  <div class="dialog-body" style="display:flex;flex-direction:column;gap:12px"><div class="field"><span class="field-label">Target</span><span class="pill">${sm('targets')}${t.n} <span class="t-3">${t.long}</span></span></div>
  <div class="field"><span class="field-label">Name</span><label class="input"><input data-xc="npname" value="${esc(nm)}"></label></div>
  <div class="field"><span class="field-label">Rig</span><select class="input" data-xc="nprig">${['C925 + ASI2600MM', 'C925 HS + Poseidon-C PRO', 'Dwarf 3'].map((r) => `<option ${r === d.rig ? 'selected' : ''}>${r}</option>`).join('')}</select></div></div>
  <div class="dialog-foot"><button class="btn" data-x="dlgx">Cancel</button><button class="btn btn-primary" data-x="npok">Create project</button></div></div></div>`;
};
H.dlgx = () => { S.dlg = null; };
H.npok = () => { const d = S.dlg; S.projects[d.t] = d.name || `${K.TBY[d.t].n} follow-up`; S.dlg = null; toast(`Project created for ${K.TBY[d.t].n}`); };
HC.npname = (v) => { S.dlg.name = v; return 'quiet'; };
HC.nprig = (v) => { S.dlg.rig = v; };
H.fav = (id) => { S.favs.has(id) ? S.favs.delete(id) : S.favs.add(id); };

/* ---------- wiring ---------- */
const stage = () => document.getElementById('stage');
function routeOf(pane) {
  const [, sc = 'home', vs = ''] = location.hash.split('/'), i = [...stage().children].indexOf(pane), v = vs.split('+')[i] || vs.split('+')[0], P = pane._p;
  if (sc === 'planner') return { key: 'planner', v: ['timeline', 'week', 'calendar', 'quarter', 'year', 'monthly', 'list', 'best'].includes(v) ? v : 'timeline' };
  if (sc === 'targets') return { key: 'targets', v: v === 'simulator' ? 'simulator' : /^t-/.test(v) ? 'page' : P.v === 'project' ? 'project' : 'catalogue' };
  if (sc === 'home' || sc === '') return { key: 'home', v: ['1a', 'alt1', 'alt2', 'alt3', 'alt3b', 'alt4', 'compare'].includes(P.v) ? P.v : 'dense' };
  if (sc === 'projects') return { key: 'projects', v: 'list' };
  if (sc === 'calibration') return { key: 'calibration', v: P.v === 'camnight' ? 'camnight' : 'split' };
  return null;
}
function swap(pane) {
  const r = routeOf(pane); if (!r || !VIEW[r.key] || !pane._p) return;
  const cur = pane.querySelector(':scope > .app'); if (!cur || cur.classList.contains('v3')) return;
  const keep = [...pane.querySelectorAll('.content')].map((x) => x.scrollTop);
  cur.outerHTML = VIEW[r.key](pane._p, r.v);
  void keep;
}
function repaint(root) {
  const pane = root.closest('.pane'), r = routeOf(pane); if (!r) return;
  const sc = [...root.querySelectorAll('.content, .scr3')].map((x) => x.scrollTop);
  const ae = document.activeElement; if (ae && ae !== document.body && root.contains(ae) && ae.matches('input')) { ae.blur(); if (!root.isConnected) return; } /* 9D1: removing a focused edited input fires change, which repainted and left root detached */
  root.outerHTML = VIEW[r.key](pane._p, r.v);
  const nr = pane.querySelector(':scope > .app.v3');
  if (nr) [...nr.querySelectorAll('.content, .scr3')].forEach((x, i) => { if (sc[i]) x.scrollTop = sc[i]; });
}
export function repaintAll() { stage().querySelectorAll('.pane > .app.v3').forEach(repaint); }
function fixNav() {
  const plan = location.hash.startsWith('#/planner');
  document.querySelectorAll('#stage .sidebar .nav:not(.nav-foot)').forEach((nav) => {
    let a = nav.querySelector('a[data-v3]');
    if (!a) { const tg = [...nav.querySelectorAll('a.nav-item')].find((x) => /#\/targets/.test(x.getAttribute('href'))); if (!tg) return; tg.insertAdjacentHTML('afterend', `<a class="nav-item" data-v3 href="#/planner/timeline">${ic('calendar')}<span class="trunc">Planner</span></a>`); a = tg.nextElementSibling; }
    if (plan) { nav.querySelectorAll('a[aria-current]').forEach((x) => x.removeAttribute('aria-current')); a.setAttribute('aria-current', 'page'); } else a.removeAttribute('aria-current');
  });
}
const PV = { timeline: 'Day', week: 'Week', calendar: 'Month', quarter: '3 Months', year: 'Year', list: 'List', best: 'Best nights' };
function patchBar() {
  const bar = document.getElementById('bar'); if (!bar) return;
  const [, sc = '', vs = ''] = location.hash.split('/'), grps = bar.querySelectorAll('.grp'); if (grps.length < 2) return;
  const g0 = grps[0], g1 = grps[1];
  if (!g0.querySelector('a[data-v3]')) { const tg = [...g0.querySelectorAll('a')].find((a) => /#\/targets/.test(a.getAttribute('href'))); if (tg) tg.insertAdjacentHTML('afterend', '<a data-v3 href="#/planner/timeline">Planner</a>'); }
  const pl = g0.querySelector('a[data-v3]'); if (pl) { if (sc === 'planner') { g0.querySelectorAll('a[aria-current]').forEach((a) => a.removeAttribute('aria-current')); pl.setAttribute('aria-current', 'page'); } else pl.removeAttribute('aria-current'); }
  const cmp = bar.querySelector('#cmp');
  if (sc === 'planner') {
    const v = vs.split('+')[0] in PV ? vs.split('+')[0] : 'timeline';
    g1.innerHTML = `<span class="lbl">Variation</span>${Object.entries(PV).map(([k, l]) => `<a href="#/planner/${k}" ${k === v ? 'aria-current="page"' : ''}>${l}</a>`).join('')}`;
    if (cmp) cmp.style.display = 'none';
  } else if (sc === 'targets') {
    const a = [...g1.querySelectorAll('a')].find((x) => /planner$/.test(x.getAttribute('href')));
    if (a) { a.setAttribute('href', '#/planner/best'); a.textContent = 'Best nights'; a.removeAttribute('aria-current'); } /* 9D1: the Simulator moved under the Planner */
  } else if (sc === 'home') { const a = [...g1.querySelectorAll('a')]; a.forEach((x) => { if (/1a$/.test(x.getAttribute('href'))) x.textContent = 'Quiet (b)'; else if (/dense$/.test(x.getAttribute('href'))) x.textContent = 'Dense (a)'; }); }
}
function sync() {
  if (location.hash.startsWith('#/targets/planner')) { location.hash = '#/planner/timeline'; return; }
  stage().querySelectorAll('.pane').forEach(swap); fixNav(); patchBar(); stateBar();
}
let busy = false;
function onMut() { if (busy) return; busy = true; try { sync(); } finally { busy = false; } }

document.addEventListener('click', (e) => {
  const root = e.target.closest('.app.v3'); if (!root) return;
  const t = e.target.closest('[data-x]');
  if (!t) { if (S.pop && !e.target.closest('.pop3')) { S.pop = null; repaint(root); } return; }
  if (t.getAttribute('aria-disabled') === 'true') return;
  if (S.pop && !e.target.closest('.pop3') && t.dataset.x !== 'dcal' && !/^(rowmenu|fpop|help|addtg|cellpop|dayadd|pickt)/.test(t.dataset.x)) S.pop = null;
  const h = H[t.dataset.x]; if (!h) return;
  h(t.dataset.arg, t, e);
  repaintAll();
});
function onInput(e) {
  const t = e.target.closest('[data-xc]'); if (!t || !t.closest('.app.v3')) return;
  if (e.type === 'input' && !(t.tagName === 'INPUT' && /text|search|number/.test(t.type || 'text'))) return;
  if (e.type === 'change' && t.tagName === 'INPUT' && /text|search|number/.test(t.type || 'text') && t.dataset.live) return;
  const h = HC[t.dataset.xc]; if (!h) return;
  const val = t.type === 'checkbox' ? t.checked : t.value, key = t.dataset.xc, pos = t.selectionStart, arg = t.dataset.arg;
  const r = h(val, t, arg);
  if (r === 'quiet') return;
  repaintAll();
  if (e.type === 'input') { const n = document.querySelector(`#stage [data-xc="${key}"]${arg ? `[data-arg="${arg}"]` : ''}`); if (n) { n.focus(); try { n.setSelectionRange(pos, pos); } catch (_) { /* number inputs */ } } }
}
document.addEventListener('input', onInput);
document.addEventListener('change', onInput);
window.addEventListener('keydown', (e) => {
  if (!document.querySelector('#stage .app.v3')) return;
  if (e.key === 'Escape' && (S.pop || S.dlg || ESC.some((f) => f()))) { if (S.pop) S.pop = null; else if (S.dlg) S.dlg = null; repaintAll(); e.stopImmediatePropagation(); return; }
  if (/INPUT|SELECT|TEXTAREA/.test(document.activeElement.tagName) || e.metaKey || e.ctrlKey) return;
  if (location.hash.startsWith('#/planner') && (e.key === 'ArrowRight' || e.key === 'ArrowLeft')) {
    const ks = Object.keys(PV), cur = ks.indexOf(location.hash.split('/')[2]?.split('+')[0]), n = ks[(Math.max(0, cur) + (e.key === 'ArrowRight' ? 1 : -1) + ks.length) % ks.length];
    location.hash = '#/planner/' + n; e.stopImmediatePropagation(); e.preventDefault();
  }
}, true);
/* ---------- State group in the top bar (review chrome): Normal, Loading, Empty, Error ---------- */
function stateBar() {
  const bar = document.getElementById('bar'), sc = location.hash.split('/')[1] || 'home';
  if (!bar) return;
  const on = STATES[sc] && !location.hash.split('/')[2]?.startsWith('t-') && !/simulator/.test(location.hash);
  let g = bar.querySelector('[data-v3state]');
  if (!on) { g?.remove(); return; }
  if (g) { g.querySelectorAll('button').forEach((b) => b.setAttribute('aria-pressed', String(b.dataset.st === S.demo))); return; }
  [...bar.querySelectorAll('.grp')].pop()?.insertAdjacentHTML('afterend', `<div class="grp" data-v3state><span class="lbl">State</span>${['normal', 'loading', 'empty', 'error'].map((k) => `<button class="barb" data-st="${k}" aria-pressed="${k === S.demo}">${k[0].toUpperCase() + k.slice(1)}</button>`).join('')}</div>`);
}
document.addEventListener('click', (e) => { const b = e.target.closest('[data-v3state] [data-st]'); if (!b) return; S.demo = b.dataset.st; repaintAll(); stateBar(); });
window.addEventListener('hashchange', () => { S.demo = 'normal'; });

/* ---------- drag a planned Target to another night (Planner calendar and night ribbon) ---------- */
let dragging = null;
document.addEventListener('dragstart', (e) => { const d = e.target.closest?.('[data-drag]'); if (!d) return; dragging = d.dataset.drag; e.dataTransfer.setData('text/plain', dragging); e.dataTransfer.effectAllowed = 'move'; });
document.addEventListener('dragover', (e) => { const t = e.target.closest?.('[data-drop]'); if (dragging && t) { e.preventDefault(); document.querySelectorAll('.drop-on').forEach((x) => x !== t && x.classList.remove('drop-on')); t.classList.add('drop-on'); } });
document.addEventListener('dragend', () => { dragging = null; document.querySelectorAll('.drop-on').forEach((x) => x.classList.remove('drop-on')); });
document.addEventListener('drop', (e) => { const t = e.target.closest?.('[data-drop]'); if (!dragging || !t) return; e.preventDefault(); const a = dragging; dragging = null; H.pldrop(`${a}>${t.dataset.drop}`); repaintAll(); });

export function start() {
  Object.keys(VIEW).forEach((k) => { const f = VIEW[k]; if (STATES[k]) VIEW[k] = (P, v) => (S.demo !== 'normal' ? stateView(k, P) : f(P, v)); });
  new MutationObserver(() => stateBar()).observe(document.getElementById('bar'), { childList: true });
  new MutationObserver(onMut).observe(document.getElementById('stage'), { childList: true, subtree: true });
  new MutationObserver(() => patchBar()).observe(document.getElementById('bar'), { childList: true });
  window.addEventListener('hashchange', () => setTimeout(sync, 0));
  sync();
}
export { K, ic, sm, esc, fl, ball, btn, kw };
