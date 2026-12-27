/* Iteration 3B: Home. Five sections with one card header pattern: Do next, Open projects, Tonight, Library health, Recent activity.
   (a) dense: two columns. (b) quiet: one column, fewer rows. Registers VIEW.home. */
import { S, H, VIEW, K, sm, ic, esc, fl, ball, btn, kw, shell3, chart, dateBar, sec as csec, tdot, tcol, moonSvg, kd, toast } from './core3.js';
const sec = (i, t, c, a, b, cls = '') => csec(i, t, c, a, b, 'flat3 ' + cls);
import { FILTERS } from './data.js';

export const act = (label, a, arg, o = {}) => btn(label, a, { arg, k: 'btn-sm ' + (o.k || ''), i: o.i });
export const goHash = (label, h, o = {}) => btn(label, 'goto', { arg: h, k: 'btn-sm ' + (o.k || ''), i: o.i });
export const TODO = [
  ['Import', 'sd-card', 'DWARF 3 card', '52 FITS files not yet imported · connected 18:31', act('Review import…', 'pipe', 'review')],
  ['Sort', 'telescope', 'Save rig APO 120 + ASI2600MM Pro', '11 sessions of M 33 and NGC 7293', act('Save rig', 'push', 'saverig', { k: 'btn-primary' }), 1],
  ['Calibrate', 'calibration', 'NGC 7293 · SII · 8 Dec 2024 has no flats', 'Ha and OIII flats exist', goHash('Choose flats…', '#/calibration/split')],
  ['Calibrate', 'calibration', '11 raw flat sets to stack', 'ASI2600MM 8 · Poseidon-C PRO 2 · Dwarf 3 1', `<button class="btn btn-sm" data-x="wbhome">${sm('files')}Stack…</button>`],
  ['Project', 'projects', '2 sessions of 14 Dec 2026 match Crab LRGB', 'M 1 · L 5 fr · G 1 fr', goHash('Add to Crab LRGB…', '#/addsessions/d')],
];
export const PROJ = [
  { name: 'Crab LRGB', sub: 'M 1 · C925 + ASI2600MM', last: 'today 18:02', goals: [['L', 0, 25, 360], ['R', 25, 25, 120], ['G', 20, 25, 120], ['B', 25, 25, 120]], next: 'Choose a processing folder', nb: goHash('Choose folder…', '#/project/tabs') },
  { name: 'North America mosaic', sub: 'NGC 7000 · 2 panels', last: 'yesterday', goals: [['L', 16, 16, 240, 'P1'], ['L', 16, 16, 240, 'P2']], next: 'Up 19:00–20:18 tonight', nb: goHash('Plan tonight', '#/planner/timeline') },
  { name: 'NGC 6334 Dwarf', sub: 'NGC 6334 · Dwarf 3', last: '3 days ago', goals: [['Astro', 1, 1, 60], ['Duo-Band', 1, 1, 60]], next: 'Process in Siril', nb: btn('Open in Siril', 'noop', { k: 'btn-sm' }) },
];
const band = (f) => 'band-' + FILTERS[f];
export const goalBar = ([f, a, u, goal, panel]) => { const p = (m) => Math.min(100, (m / goal) * 100).toFixed(1); return `<span class="g1"><span class="band ${band(f)}">${f}${panel ? ` <span class="t-3">${panel}</span>` : ''}</span><span class="goal ${band(f)}"><span class="goal-track"><span class="goal-unreviewed" style="width:${p(u)}%"></span><span class="goal-in" style="width:${p(a)}%"></span><span class="goal-tick" style="left:calc(100% - 2px)"></span></span></span><span class="nowrap">${a}${u > a ? `<span class="t-3">+${u - a}</span>` : ''} <span class="unit">min</span> of ${goal / 60} <span class="unit">h</span></span></span>`; };
export const stageTag = (s) => `<span class="stg">${s}</span>`;
export const ACT = [['18:02', 'refresh', 'Scan finished · 221 files, 20 light sessions, 38 masters', ''], ['17:58', 'check', 'M 1 confirmed automatically · 14 Dec 2026', 'Undo'], ['17:41', 'projects', '2 sessions added to North America mosaic', 'Undo'], ['yest.', 'calibration', 'Master flat stacked · ASI2600MM · L', ''], ['yest.', 'folder', 'View built for NGC 6334 Dwarf · 0 B (links)', ''], ['Sun', 'sd-card', 'DWARF 3 card imported · 48 files', '']];

const todoCard = (n) => sec('check', 'Do next', TODO.length, goHash('All', '#/sessions/night', { k: 'btn-quiet' }), `<ul class="rows3">${TODO.slice(0, n).map(([s, i, t, sub, b, warn]) => `<li class="${warn ? 'is-warn' : ''}">${stageTag(s)}${ic(i)}<div class="rm"><div class="row-title">${t}</div><div class="row-sub">${sub}</div></div>${b}</li>`).join('')}</ul>${n < TODO.length ? `<div class="t-meta more3">${TODO.length - n} more</div>` : ''}`);
const projCard = (n) => sec('projects', 'Open projects', 3, goHash('All projects', '#/project/1b', { k: 'btn-quiet' }), PROJ.slice(0, n).map((p) => `<div class="pj"><div class="pmain"><div class="row-title"><a href="#/project/tabs" style="color:inherit">${p.name}</a></div><div class="row-sub t-meta">${p.sub} · ${p.last}</div></div><div class="goalsd">${p.goals.map(goalBar).join('')}</div><div class="nx"><span class="row-next">${p.next}</span>${p.nb}</div></div>`).join(''));
const actCard = (n) => sec('activity', 'Recent activity', ACT.length, btn('Activity', 'noop', { k: 'btn-sm btn-quiet' }), `<ul class="act-d rows">${ACT.slice(0, n).map(([t, i, s, u]) => `<li><span class="tm">${t}</span>${sm(i)}<span class="trunc">${s}</span>${u ? btn(u, 'noop', { k: 'btn-sm btn-quiet' }) : '<span></span>'}</li>`).join('')}</ul>`);

function tonight(n, calendar) {
  const st = K.SITES[0], d = K.TODAY, N = K.night(d, st), ad = N.dark.Astronomical, crit = { alt: 30, dark: 'Astronomical', min: 60, moonless: false };
  const rs = K.TG.map((t) => ({ t, sk: K.sky(t, d, st, crit) })).filter((r) => r.sk.win).sort((a, b) => b.sk.longest - a.sk.longest).slice(0, n);
  const body = `<div class="tonight-lead">${moonSvg(N.illum, N.waxing)}<div><div class="t-strong">Moon ${Math.round(N.illum * 100)} %${N.moonUp.length ? `, up ${K.hhmm(N.moonUp[0][0])}–${K.hhmm(N.moonUp[N.moonUp.length - 1][1])}` : ''}</div><div class="t-meta">Dark ${K.hhmm(ad[0])}–${K.hhmm(ad[1])} · ${st.name} ${st.co}</div></div></div>
  <div class="tn3">${rs.map(({ t, sk }) => `<span class="name">${t.n}</span><div class="chwrap">${chart(t, d, { mini: true, sk, crit })}</div><span class="win ${sk.sep < 60 ? 'warn3' : ''}">${K.hhmm(sk.win[0])}–${K.hhmm(sk.win[1])}<small>${Math.round(sk.sep)}° from Moon</small></span>`).join('')}</div>${calendar ? `<h3 class="sub3">Next 5 weeks · moonless dark hours</h3>${cal()}` : ''}`;
  return sec('moon', 'Tonight', K.dlabel(d, { nodow: true }), goHash('Planner', '#/planner/timeline', { k: 'btn-quiet' }), body);
}
export function cal() {
  const st = K.SITES[0], start = K.addDays(K.TODAY, -K.dow(K.TODAY));
  const cells = Array.from({ length: 35 }, (_, i) => {
    const d = K.addDays(start, i), N = K.night(d, st), ad = N.dark.Astronomical; let h = 0;
    N.ts.forEach((t, j) => { if (ad && t >= ad[0] && t <= ad[1] && N.moonA[j] < 0) h += 1 / 6; });
    return `<div class="cal-d${d === K.TODAY ? ' is-today' : ''}${d < K.TODAY ? ' past3' : ''}"><span class="cal-top"><span class="cal-n">${K.dparts(d).d}</span>${moonSvg(N.illum, N.waxing)}</span><span class="cal-hours">${h.toFixed(1)} h</span><span class="cal-bar" style="width:${Math.round((h / 12) * 100)}%"></span>${S.plan[d] ? '<span class="cal-plan" title="Planned"></span>' : ''}</div>`;
  }).join('');
  return `<div class="cal" role="grid">${['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'].map((n) => `<div class="cal-h">${n}</div>`).join('')}${cells}</div>`;
}
export const libCard = () => sec('drive', 'Library health', '3 folders', goHash('Manage', '#/location/card', { k: 'btn-quiet' }), `<div class="disk">${[['folder', 'Captures', '73 lights', 38, 0, '1.2 TB free'], ['calibration', 'Calibration', '38 masters', 6, 0, 'same volume'], ['folder', 'Archive 2025', '61 sessions', 22, 0, 'read-only']].map(([i, n, s, pct, low, f]) => `${sm(i)}<span class="nm">${n} <span>· ${s}</span></span><span class="dbar${low ? ' low' : ''}"><i style="width:${pct}%"></i></span><span class="sub">${low ? sm('warning') : ''} ${f}</span>`).join('')}</div>
  <div class="eq3">${[['ASI2600MM', [['D', 'ok'], ['F', 'no'], ['B', 'ok']], '1 flat set missing'], ['Poseidon-C PRO', [['D', 'stale'], ['F', 'ok'], ['B', 'na']], 'gain mismatch'], ['Dwarf 3', [['D', 'ok'], ['F', 'pending']], '1 flat set to stack']].map(([n, ks, s]) => `<div class="eqr"><b>${n}</b><span class="kdrow">${ks.map(([k, st]) => `${kd(k, st)}`).join('')}</span><span class="t-meta ${/missing|mismatch/.test(s) ? 'warn3' : ''}">${s}</span></div>`).join('')}</div>
  <div class="kw" style="margin-top:6px">${kw([['ok', 'Nothing running'], ['ok', '221 files'], ['na', '25 skipped']])}</div>`);

VIEW.home = (P, v) => {
  const dense = v !== '1a';
  const kpis = `<div class="kpis">${[['20', 'sessions'], ['11', 'to do', 1], ['3', 'open projects'], ['1 h 10', 'in projects'], ['1.2 TB', 'free']].map(([n, l, w]) => `<div class="${w ? 'warn' : ''}"><div class="n">${n}</div><div class="l">${l}</div></div>`).join('')}</div>`;
  const head = `<div class="hd-top"><div style="flex:1;min-width:220px"><div class="t-page-title">Tuesday 22 December</div><div class="t-meta">Backyard · last scan 18:02</div></div>${dense ? kpis : ''}${btn('Import…', 'push', { arg: 'pipeline', i: 'import', k: 'btn-primary' })}${btn('New project…', 'push', { arg: 'newproject', i: 'plus' })}</div>`;
  const body = dense
    ? `<div class="hd h3">${head}<div class="main-col">${todoCard(5)}${projCard(3)}${actCard(6)}</div><div class="side">${tonight(4, true)}${libCard()}</div></div>`
    : `<div class="hq3">${head}${todoCard(3)}${tonight(3, false)}${projCard(2)}${libCard()}${actCard(4)}</div>`;
  return shell3(P, 'home', 'Home', '', body);
};
