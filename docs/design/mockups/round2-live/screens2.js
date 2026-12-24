/* Iteration 2 screens: dense Home, Sessions (night x Target), Targets, Calibration, Project mixes,
   stacked overlays (Import pipeline, New project, Save rig, Duplicates). One shared overlay stack. */
import { FILTERS, RIGS, TARGETS, SESSIONS, NIGHTS, mins, fmtMin } from './data.js';
import { evValues, EVN, ic, sm, esc, fl, ball, btn, tname, evi, evLegendBtn, kw, cal3, shell, legend, folderPicker, evVerdict } from './app.js';
import * as A from './screens3a.js';
import * as A4 from './screens4a.js';
import * as NP from './newproject9.js';
import { tgtOptions, comboAttrs } from './tgtbox.js';

/* ================= night strips, calendar, tonight ================= */
const X0 = 17, SPAN = 14, W = 240, H = 28;
const hx = (h) => ((h - X0) / SPAN) * W;
const hh = (h) => { const m = Math.round((h % 24) * 60); return String(Math.floor(m / 60)).padStart(2, '0') + ':' + String(m % 60).padStart(2, '0'); };
const DARK = { Astronomical: [19, 29.63], Nautical: [18.33, 30.3], Civil: [17.6, 31] };
const TGT = [
  { id: 'm1', n: 'M 1', long: 'Crab Nebula', type: 'Supernova remnant', con: 'Tau', size: '7′×5′', T: 24.5, peak: 88, Hh: 8.5, sep: 16, cat: 'Messier' },
  { id: 'm33', n: 'M 33', long: 'Triangulum Galaxy', type: 'Galaxy', con: 'Tri', size: '71′×42′', T: 18.7, peak: 83, Hh: 6, sep: 42, cat: 'Messier' },
  { id: 'n7000', n: 'NGC 7000', long: 'North America Nebula', type: 'Emission nebula', con: 'Cyg', size: '120′×100′', T: 17.5, peak: 47, Hh: 5, sep: 88, cat: 'NGC' },
  { id: 'n7293', n: 'NGC 7293', long: 'Helix Nebula', type: 'Planetary nebula', con: 'Aqr', size: '25′×25′', T: 17.2, peak: 41, Hh: 4.5, sep: 103, cat: 'NGC' },
  { id: 'n1499', n: 'NGC 1499', long: 'California Nebula', type: 'Emission nebula', con: 'Per', size: '160′×40′', T: 21.2, peak: 71, Hh: 7, sep: 64, cat: 'NGC' },
  { id: 'm42', n: 'M 42', long: 'Orion Nebula', type: 'Emission nebula', con: 'Ori', size: '85′×60′', T: 24.0, peak: 55, Hh: 7.5, sep: 31, cat: 'Messier' },
  { id: 'm31', n: 'M 31', long: 'Andromeda Galaxy', type: 'Galaxy', con: 'And', size: '190′×60′', T: 19.9, peak: 90, Hh: 7, sep: 55, cat: 'Messier' },
  { id: 'ic434', n: 'IC 434', long: 'Horsehead region', type: 'Dark nebula', con: 'Ori', size: '60′×10′', T: 24.6, peak: 53, Hh: 7, sep: 29, cat: 'IC' },
  { id: 'c14', n: 'C 14', long: 'Double Cluster', type: 'Open cluster', con: 'Per', size: '60′', T: 20.5, peak: 86, Hh: 8, sep: 71, cat: 'Caldwell' },
  { id: 'n6334', n: 'NGC 6334', long: 'Cat’s Paw Nebula', type: 'Emission nebula', con: 'Sco', size: '40′', T: 11, peak: 22, Hh: 4, sep: 120, cat: 'NGC' },
];
const alt = (t, h) => { const d = Math.abs(h - t.T) / t.Hh; return d >= 1 ? 0 : t.peak * Math.cos(d * Math.PI / 2); };
function window_(t, minAlt, dark) {
  const [d0, d1] = DARK[dark] || DARK.Astronomical; let a = null, b = null;
  for (let h = d0; h <= d1 + 1e-6; h += 1 / 60) if (alt(t, h) >= minAlt) { if (a === null) a = h; b = h; }
  return a === null ? null : [a, b];
}
function strip(t, minAlt = 30, dark = 'Astronomical') {
  const [d0, d1] = DARK[dark] || DARK.Astronomical, win = window_(t, minAlt, dark), pts = [];
  for (let h = X0; h <= X0 + SPAN + 1e-6; h += 0.35) pts.push([h, alt(t, h)]);
  const y = (a) => (H - 2 - (Math.min(90, a) / 90) * (H - 4)).toFixed(1);
  const path = (arr) => arr.map(([h, a], i) => (i ? 'L' : 'M') + hx(h).toFixed(1) + ' ' + y(a)).join(' ');
  const wp = win ? [...[win[0]], ...pts.filter(([h]) => h > win[0] && h < win[1]).map(([h]) => h), win[1]].map((h) => [h, alt(t, h)]) : [];
  const moonEnd = 29.03;
  return `<svg class="nightstrip" viewBox="0 0 ${W} ${H}" preserveAspectRatio="none" role="img" aria-label="${t.n} above ${minAlt}° ${win ? hh(win[0]) + ' to ' + hh(win[1]) : 'never in the dark'}"><rect class="ns-day" x="0" y="0" width="${hx(d0 - 0.67)}" height="${H}"/><rect class="ns-twilight" x="${hx(d0 - 0.67)}" y="0" width="${hx(d0) - hx(d0 - 0.67)}" height="${H}"/><rect class="ns-dark" x="${hx(d0)}" y="0" width="${hx(d1) - hx(d0)}" height="${H}"/><rect class="ns-twilight" x="${hx(d1)}" y="0" width="${hx(d1 + 0.67) - hx(d1)}" height="${H}"/><rect class="ns-day" x="${hx(d1 + 0.67)}" y="0" width="${W - hx(d1 + 0.67)}" height="${H}"/><rect class="ns-moon" x="0" y="0" width="${hx(moonEnd)}" height="3"/><path class="ns-alt" vector-effect="non-scaling-stroke" d="${path(pts)}"/>${win ? `<path class="ns-window" vector-effect="non-scaling-stroke" d="${path(wp)}"/>` : ''}</svg>`;
}
const winTxt = (t, a, d) => { const w = window_(t, a, d); return w ? `${hh(w[0])}–${hh(w[1])}` : 'not above ' + a + '°'; };
const winMin = (t, a, d) => { const w = window_(t, a, d); return w ? Math.round((w[1] - w[0]) * 60) : 0; };
const moon = (k) => `<svg class="moon" viewBox="0 0 12 12" aria-hidden="true"><circle class="unlit" cx="6" cy="6" r="5.5"/>${k === 'full' ? '<circle class="lit" cx="6" cy="6" r="5.5"/>' : k === 'q' ? '<path class="lit" d="M6 0.5 A5.5 5.5 0 0 0 6 11.5 Z"/>' : k === 'fq' ? '<path class="lit" d="M6 0.5 A5.5 5.5 0 0 1 6 11.5 Z"/>' : ''}</svg>`;
const CAL = [1.3, 0.6, 0.0, 0.2, 1.0, 1.9, 2.7, 3.5, 4.3, 5.1, 6.0, 6.8, 7.6, 8.4, 9.2, 10.1, 10.6, 10.6, 10.6, 10.0, 9.2, 8.3, 7.5, 6.7, 5.9, 5.1, 4.2, 3.4, 2.6, 1.8, 1.0, 0.1, 0.0, 0.6, 1.4];
const MOONS = { 2: 'full', 9: 'q', 16: 'new', 24: 'fq', 32: 'full' };
const PLAN = new Set([18, 19]);
function calendar(P) {
  const names = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
  const lab = (i) => { const d = 21 + i; return d > 31 ? (d - 31 === 1 ? '1 Jan' : d - 31) : d; };
  return `<div class="cal" role="grid" aria-label="Moonless darkness per night, 21 December to 24 January">${names.map((n) => `<div class="cal-h" role="columnheader">${n}</div>`).join('')}${CAL.map((h, i) => `<div class="cal-d${i === 1 ? ' is-today' : ''}" role="gridcell" aria-label="${lab(i)}: ${h.toFixed(1)} h moonless${PLAN.has(i) ? ', planned' : ''}"><span class="cal-top"><span class="cal-n">${lab(i)}</span>${MOONS[i] ? moon(MOONS[i]) : ''}</span><span class="cal-hours">${h.toFixed(1)} h</span><span class="cal-bar" style="width:${Math.round((h / 12) * 100)}%"></span>${PLAN.has(i) ? '<span class="cal-plan" title="Planned"></span>' : ''}</div>`).join('')}</div>`;
}

/* ================= Home ================= */
const PROJ = [
  { name: 'Crab LRGB', sub: 'M 1 · C925 + ASI2600MM', last: 'today 18:02', goals: [['L', 0, 25, 360], ['R', 25, 25, 120], ['G', 20, 25, 120], ['B', 25, 25, 120]], next: 'Next: choose a processing folder', nb: 'Choose folder…', act: 'goto', arg: '#/project/tabs' },
  { name: 'North America mosaic', sub: 'NGC 7000 · 2 panels · C925 HS + Poseidon-C PRO', last: 'yesterday', goals: [['L', 16, 16, 240, 'Panel 1'], ['L', 16, 16, 240, 'Panel 2']], next: 'Next: up 19:00–20:18 tonight', nb: 'Plan tonight', act: 'goto', arg: '#/targets/planner' },
  { name: 'NGC 6334 Dwarf', sub: 'NGC 6334 · Dwarf 3', last: '3 days ago', goals: [['Astro', 1, 1, 60], ['Duo-Band', 1, 1, 60]], next: 'Next: process in Siril', nb: 'Open in Siril', act: 'noop', arg: '' },
];
const bandCls = (f) => 'band-' + FILTERS[f];
const goalBar = (g) => { const [f, a, u, goal, panel] = g, p = (m) => Math.min(100, (m / goal) * 100).toFixed(1); return `<span class="g1"><span class="band ${bandCls(f)}">${f}${panel ? ` <span class="t-3">${panel.replace('Panel ', 'P')}</span>` : ''}</span><span class="goal ${bandCls(f)}"><span class="goal-track"><span class="goal-unreviewed" style="width:${p(u)}%"></span><span class="goal-in" style="width:${p(a)}%"></span><span class="goal-tick" style="left:calc(100% - 2px)"></span></span></span><span class="nowrap">${a}${u > a ? `<span class="t-3">+${u - a}</span>` : ''} <span class="unit">min</span> of ${goal / 60} <span class="unit">h</span></span></span>`; };
const stage = (n, name, sub, count) => `<div class="stage-d${count ? '' : ' empty'}"><span class="cnt${count ? '' : ' zero'}">${count}</span>${name}<span class="t-meta">${sub}</span></div>`;
const todoRow = (icon, title, sub, b, warn) => `<li class="${warn ? 'is-warn' : ''}">${ic(icon)}<div style="min-width:0"><div class="row-title">${title}</div><div class="row-sub">${sub}</div></div>${b}</li>`;

export function homeDense(P) {
  const tn = TGT.slice(0, 4);
  const body = `<div class="hd"><div class="hd-top"><div style="flex:1;min-width:220px"><div class="t-page-title">Tuesday 22 December</div><div class="t-meta">Backyard · dark 19:00–05:38 · Moon 96 % until 05:02 · last scan 18:02</div></div>
  <div class="kpis"><div><div class="n">20<small>sessions</small></div><div class="l">light, 5 Targets</div></div><div class="warn"><div class="n">11<small>to do</small></div><div class="l">need action</div></div><div><div class="n">3<small>open</small></div><div class="l">Projects</div></div><div><div class="n">1 h 10<small>min</small></div><div class="l">in Projects</div></div><div><div class="n">1.2<small>TB</small></div><div class="l">free · 1 low</div></div></div>
  ${btn('Import…', 'push', { arg: 'pipeline', i: 'import', k: 'btn-primary' })}${btn('New project…', 'push', { arg: 'newproject', i: 'plus' })}</div>
  <div class="main-col">
  <section class="section"><div class="section-head"><h2>To do</h2><span class="t-meta">In pipeline order · 7 items</span></div>
  ${stage(1, 'Import', 'one card connected', 1)}<ul class="todo-d">${todoRow('sd-card', 'DWARF 3 card <span class="t-3">· 52 FITS files not yet imported · connected 18:31</span>', 'last import 1 Sep 2025 · FITS and XISF only', btn('Review import…', 'pipe', { arg: 'review', k: 'btn-sm' }))}</ul>
  ${stage(2, 'Sort', '11 sessions need a rig · 1 Target automatic', 2)}<ul class="todo-d">${todoRow('telescope', 'APO 120 + ASI2600MM Pro is not saved <span class="t-3">· 11 sessions of M 33 and NGC 7293</span>', 'read from INSTRUME, TELESCOP, FOCALLEN, XPIXSZ · saving also creates camera and telescope', btn('Save rig', 'push', { arg: 'saverig', k: 'btn-sm btn-primary' }), 1)}${todoRow('sessions', 'M 1 confirmed automatically <span class="t-3">· 1 session · 14 Dec 2026</span>', `${fl('L')} 5 frames · 25 min · pointing 0.8′–1.8′ from M 1`, btn('Undo', 'noop', { k: 'btn-sm btn-quiet' }))}</ul>
  ${stage(3, 'Calibrate', '1 without flats · 11 flat sets', 2)}<ul class="todo-d">${todoRow('calibration', 'NGC 7293 · SII · 8 Dec 2024 <span class="t-3">· no SII flats that night</span>', 'Ha and OIII flats exist · choose other flats or go without', btn('Choose flats…', 'goto', { arg: '#/calibration/split', k: 'btn-sm' }), 1)}${todoRow('calibration', '11 raw flat sets are ready to stack <span class="t-3">· 60 raw flats</span>', 'ASI2600MM 8 · Poseidon-C PRO 2 · Dwarf 3 1 · stacked with Siril', btn('Stack…', 'noop', { k: 'btn-sm' }))}</ul>
  ${stage(4, 'Project', '2 sessions suggested', 1)}<ul class="todo-d">${todoRow('projects', '2 sessions of 14 Dec 2026 match Crab LRGB', `${fl('L')} 5 fr · 25 min ${fl('G')} <span class="t-3">framing 2</span> 1 fr · 5 min · M 1 on C925 + ASI2600MM`, btn('Add to Crab LRGB…', 'goto', { arg: '#/addsessions/d', k: 'btn-sm' }))}</ul>
  ${stage(5, 'Process', 'nothing to build', 0)}${stage(6, 'Archive', 'nothing waiting', 0)}</section>
  <section class="section"><div class="section-head"><h2>Open Projects</h2><span class="t-meta">By last activity · time in the Project against each goal</span>${btn('All Projects', 'goto', { arg: '#/project/1b', k: 'btn-sm btn-quiet' })}</div>
  ${PROJ.map((p) => `<div class="pj"><div class="pmain"><div class="row-title"><a href="#/project/tabs" style="color:inherit">${p.name}</a></div><div class="row-sub t-meta">${p.sub}</div><div class="t-meta t-3">Active ${p.last}</div></div><div class="goalsd">${p.goals.map(goalBar).join('')}</div><div class="nx"><span class="row-next">${p.next}</span>${btn(p.nb, p.act, { arg: p.arg, k: 'btn-sm' })}</div></div>`).join('')}
  <div class="goal-legend" style="margin-top:6px"><span><i class="ball" style="--fb:var(--color-text)"></i>usable</span><span>lighter: unreviewed (+n)</span><span>rejected never counts</span><span>tick: goal</span>${legend()}</div></section>
  <section class="section"><div class="section-head"><h2>Recent activity</h2><span class="t-meta">Last 24 h</span>${btn('Activity', 'noop', { k: 'btn-sm btn-quiet' })}</div><ul class="act-d rows" style="--x:0">${[['18:02', 'scan', 'Scan finished · 221 files, 20 light sessions, 38 masters, 60 raw flats; 25 other files skipped', ''], ['17:58', 'check', 'M 1 confirmed automatically · 14 Dec 2026', 'Undo'], ['17:41', 'projects', '2 sessions added to North America mosaic', 'Undo'], ['yest.', 'calibration', 'Master flat stacked · ASI2600MM · L', ''], ['yest.', 'folder', 'View built for NGC 6334 Dwarf · 0 B (links)', ''], ['Sun', 'sd-card', 'DWARF 3 card imported · 48 files', '']].map(([t, i, s, u]) => `<li><span class="tm">${t}</span>${i === 'scan' ? sm('refresh') : sm(i)}<span class="trunc">${s}</span>${u ? btn(u, 'noop', { k: 'btn-sm btn-quiet' }) : '<span></span>'}</li>`).join('')}</ul></section></div>
  <div class="side">
  <section class="section"><div class="section-head"><h2>Tonight</h2><span class="t-meta">Backyard · 23.6° N 54.7° E</span>${btn('Plan', 'goto', { arg: '#/targets/planner', k: 'btn-sm btn-quiet' })}</div>
  <div class="tonight-lead">${moon('full')}<div><div class="t-strong">Moon 96 %, sets 05:02</div><div class="t-meta">Dark 19:00–05:38 · 36 min without the Moon</div></div></div>
  <div class="ns-legend"><span><i class="dark"></i>Dark sky</span><span><i></i>Moon up</span><span><i class="win"></i>Above 30°</span></div>
  <div class="tn"><span></span><div class="ns-axis"><span>17:00</span><span>21:00</span><span>01:00</span><span>05:00</span></div><span class="t-meta win">Above 30° · Moon</span>${tn.map((t) => `<span class="name">${t.n}</span>${strip(t)}<span class="win ${t.sep < 60 ? 'is-warn' : ''}" data-tip="${t.sep < 60 ? 'Crab LRGB asks for 60° from the Moon' : 'Moon separation fine'}">${winTxt(t, 30, 'Astronomical')}<small>${t.sep}° from Moon</small></span>`).join('')}</div></section>
  <section class="section"><div class="section-head"><h2>Calendar</h2><span class="t-meta">Moonless darkness per night</span></div>${calendar(P)}<div class="t-meta" style="margin-top:4px;display:flex;gap:12px">${moon('full')} full ${moon('q')} last quarter ${moon('new')} new <span class="row-flex" style="gap:4px"><i class="cal-plan" style="display:inline-block"></i>planned</span></div></section>
  <section class="section"><div class="section-head"><h2>Library</h2><span class="t-meta">3 library folders online</span>${btn('Manage', 'goto', { arg: '#/location/card', k: 'btn-sm btn-quiet' })}</div>
  <div class="disk">${[['folder', 'Captures', 'Astro-T7 · 73 lights', 38, 0, '1.2 TB free of 2 TB'], ['calibration', 'Calibration', 'Astro-T7 · 131 frames, 38 masters', 6, 0, 'same volume'], ['folder', 'Archive 2025', 'Backup · 61 sessions', 22, 0, '3.1 TB free · read-only']].map(([i, n, s, pct, low, f]) => `${sm(i)}<span class="nm">${n} <span>· ${s}</span></span><span class="dbar${low ? ' low' : ''}"><i style="width:${pct}%"></i></span><span class="sub">${low ? sm('warning') : ''} ${f}</span>`).join('')}</div>
  <div class="kw" style="margin-top:4px;gap:4px 14px">${kw([['ok', 'Nothing running'], ['ok', '221 files'], ['na', '25 skipped (not FITS or XISF)']])}</div></section>
  <section class="section"><div class="section-head"><h2>Equipment and calibration</h2><span class="t-meta">Masters per camera</span>${btn('Calibration', 'goto', { arg: '#/calibration/split', k: 'btn-sm btn-quiet' })}</div>
  ${[['Rigs', [['ok', '3 saved'], ['no', '1 not saved']]], ['ASI2600MM', [['ok', 'darks'], ['no', '1 flat missing'], ['ok', 'bias']]], ['Poseidon-C', [['ok', 'darks'], ['ok', 'flats'], ['na', 'bias n/a']]], ['Dwarf 3', [['ok', 'darks'], ['na', '1 flat set to stack']]], ['Masters', [['ok', '38 total'], ['no', '1 gain mismatch']]]].map(([n, k]) => `<div class="eqrow"><b>${n}</b>${kw(k)}</div>`).join('')}</section></div></div>`;
  return shell(P, 'home', 'Home', '', body);
}

/* ================= Sessions: night x Target, Target, flat ================= */
const CATS = ['All', 'Messier', 'NGC', 'IC', 'Caldwell'];
const LIB = { alt: 30, dark: 'Astronomical', moon: 'Per-band rules', min: 60 };
const PRJ = { alt: 40, dark: 'Astronomical', moon: 'Per-band rules', min: 120 };
export function targets(P) {
  const proj = P.v === 'project';
  const c = (P.crit ||= { ...(proj ? PRJ : LIB) });
  const list = TGT.filter((t) => (P.cat === 'All' || !P.cat || t.cat === P.cat) && (!P.search || (t.n + t.long + t.con).toLowerCase().includes(P.search.toLowerCase())) && winMin(t, c.alt, c.dark) >= c.min);
  const hidden = TGT.length - list.length;
  const fld = (k, label, input) => `<div class="field"><span class="field-label">${label}${proj && c[k] !== LIB[k] ? ` <span class="opt">library ${LIB[k]}${k === 'alt' ? '°' : k === 'min' ? ' min' : ''} <button class="btn btn-quiet btn-sm" style="height:18px;padding:0 4px" data-a="critreset" data-arg="${k}">${sm('undo')}Reset</button></span>` : ''}</span>${input}</div>`;
  const crit = `<div class="crit">${fld('alt', 'Minimum altitude', `<label class="input input-num"><input type="number" data-chg="crit" data-arg="alt" value="${c.alt}"><span class="suffix">°</span></label>`)}${fld('dark', 'Darkness', `<select class="input" data-chg="crit" data-arg="dark">${Object.keys(DARK).map((d) => `<option ${d === c.dark ? 'selected' : ''}>${d}</option>`).join('')}</select>`)}${fld('moon', 'Moon', `<select class="input" data-chg="crit" data-arg="moon">${['Per-band rules', 'Ignore', 'At least 60°'].map((d) => `<option ${d === c.moon ? 'selected' : ''}>${d}</option>`).join('')}</select>`)}${fld('min', 'Minimum time', `<label class="input input-num"><input type="number" data-chg="crit" data-arg="min" value="${c.min}"><span class="suffix">min</span></label>`)}<span class="src">${proj ? `${sm('projects')}Opened from Crab LRGB: its values, 2 differ from the library defaults` : `${sm('settings')}Library defaults · change them in Settings`}</span></div>`;
  const body = `<div class="filterbar"><label class="input search">${sm('search')}<input data-chg="search" value="${esc(P.search)}" placeholder="Search name, designation, constellation"></label><span class="seg seg-sm">${CATS.map((k) => `<button data-a="cat" data-arg="${k}" aria-pressed="${(P.cat || 'All') === k}">${k}</button>`).join('')}</span><span class="grow"></span><span class="t-meta">${list.length} shown${hidden ? ` · ${hidden} hidden by the criteria` : ''}</span></div>${crit}
  <div class="table-wrap"><table class="tbl dense"><thead><tr><th style="width:190px">Target</th><th style="width:130px">Type</th><th style="width:40px">Con.</th><th style="width:80px">Size</th><th style="width:260px">Tonight</th><th style="width:110px">Window</th><th class="num" style="width:70px">Moon</th><th class="num" style="width:80px">Captured</th><th>Project</th></tr></thead><tbody>${list.map((t) => { const cap = SESSIONS.filter((s) => s.t === t.id).reduce((a, s) => a + mins(s), 0); const pr = { m1: 'Crab LRGB', n7000: 'North America mosaic', n6334: 'NGC 6334 Dwarf' }[t.id]; return `<tr><td><b>${t.n}</b> <span class="t-3">${t.long}</span></td><td class="t-3">${t.type}</td><td>${t.con}</td><td>${t.size}</td><td>${strip(t, c.alt, c.dark)}</td><td>${winTxt(t, c.alt, c.dark)}</td><td class="num ${t.sep < 60 ? 'status-warn' : ''}">${t.sep}°</td><td class="num">${cap ? fmtMin(cap) : '<span class="t-3">none</span>'}</td><td>${pr ? `<span class="status">${sm('projects')}${pr}</span>` : btn('New project…', 'push', { arg: 'newproject', k: 'btn-sm btn-quiet' })}</td></tr>`; }).join('') || '<tr><td colspan="9" class="t-3" style="padding:16px">No Target meets the criteria. Lower the minimum altitude or time.</td></tr>'}</tbody></table></div>`;
  return shell(P, 'targets', 'Targets', btn('Add Target…', 'noop', { i: 'plus', k: 'btn-sm' }), body, { tabs: targetTabs(P) });
}
const targetTabs = (P) => `<div class="tabs" role="tablist">${[['catalogue', 'Catalogue'], ['planner', 'Planner']].map(([v, l]) => `<button class="tab" role="tab" data-a="goto" data-arg="#/targets/${v}" aria-selected="${P.v !== 'planner' ? v === 'catalogue' : v === 'planner'}">${l}</button>`).join('')}</div>`;
export function planner(P) {
  const nights = [['Tonight', '22 Dec'], ['Wed', '23 Dec'], ['Thu', '24 Dec']];
  const body = `<div class="filterbar"><span class="seg seg-sm"><button aria-pressed="true" data-a="noop">Planned nights</button><button aria-pressed="false" data-a="noop">Captured nights</button></span><span class="grow"></span><span class="t-meta">Library defaults: 30°, astronomical darkness, 60 min</span></div>
  <div class="table-wrap"><table class="tbl dense"><thead><tr><th style="width:190px">Target</th><th style="width:260px">Tonight 17:00–07:00</th><th style="width:110px">Window</th><th>Best nights ahead (moonless)</th><th style="width:130px"></th></tr></thead><tbody>${TGT.slice(0, 6).map((t, i) => `<tr><td><b>${t.n}</b> <span class="t-3">${t.long}</span></td><td>${strip(t)}</td><td>${winTxt(t, 30, 'Astronomical')}</td><td>${[['4–10 Jan', 'ok'], ['2–3 Feb', 'ok'], ['22 Dec', t.sep < 60 ? 'no' : 'ok']].map(([d, s]) => `<span class="status ${s === 'no' ? 'status-warn' : ''}" style="margin-right:14px">${sm(s === 'ok' ? 'check' : 'x')}${d}</span>`).join('')}</td><td>${PLAN.has(18 + (i % 2)) && i < 2 ? `<span class="status status-quiet">${sm('calendar')}Planned 8 Jan</span>` : btn('Plan a night', 'noop', { k: 'btn-sm' })}</td></tr>`).join('')}</tbody></table></div>`;
  return shell(P, 'targets', 'Targets', '', body, { tabs: targetTabs(P) });
}

/* ================= Calibration split view ================= */
export function calibration(P) {
  const all = SESSIONS.filter((s) => s.state !== 'stack');
  const gap = (s) => s.cal.includes('no');
  const cell = (v, tip, txt = '') => `<span class="cell ${v}" data-tip="${tip}">${sm(v === 'ok' ? 'check' : v === 'no' ? 'x' : 'minus')}${txt}</span>`;
  let head, rows, label;
  if (P.v === 'camnight') {
    const keys = [...new Set(all.map((s) => RIGS[s.rig] + '|' + s.night))];
    const grp = keys.map((k) => { const g = all.filter((s) => RIGS[s.rig] + '|' + s.night === k); return { cam: RIGS[g[0].rig], night: g[0].night, n: g.length, c: [0, 1, 2].map((i) => { const need = g.filter((s) => s[`cal`][i] !== 'na'), ok = need.filter((s) => s.cal[i] === 'ok').length; return { need: need.length, ok }; }), tg: [...new Set(g.map((s) => tname(s.t)))].join(', ') }; });
    grp.sort((a, b) => b.c.filter((x) => x.need && x.ok < x.need).length - a.c.filter((x) => x.need && x.ok < x.need).length);
    const shown = P.gaps ? grp.filter((r) => r.c.some((x) => x.need && x.ok < x.need)) : grp;
    label = `${grp.filter((r) => r.c.some((x) => x.need && x.ok < x.need)).length} of ${grp.length} camera nights have a gap`;
    head = '<th style="width:170px">Camera</th><th style="width:110px">Night</th><th style="width:60px">Sessions</th><th style="width:150px">Targets</th><th style="width:80px">Dark</th><th style="width:80px">Flat</th><th style="width:80px">Bias</th><th>Why</th>';
    rows = shown.map((r) => `<tr><td class="trunc">${r.cam}</td><td>${r.night}</td><td>${r.n}</td><td class="trunc">${r.tg}</td>${r.c.map((x, i) => `<td>${!x.need ? cell('na', 'Not needed') : cell(x.ok === x.need ? 'ok' : x.ok ? 'no' : 'no', `${['Dark', 'Flat', 'Bias'][i]}: ${x.ok} of ${x.need} sessions matched`, x.ok === x.need ? '' : ` ${x.ok}/${x.need}`)}</td>`).join('')}<td class="t-3 trunc" style="text-align:left">${all.filter((s) => RIGS[s.rig] === r.cam && s.night === r.night && s.note).map((s) => s.note)[0] || ''}</td></tr>`).join('');
  } else {
    const sorted = [...all].sort((a, b) => Number(gap(b)) - Number(gap(a)));
    const shown = P.gaps ? sorted.filter(gap) : sorted;
    label = `${all.filter(gap).length} of ${all.length} sessions miss a master`;
    head = '<th style="width:150px">Session</th><th style="width:110px">Night</th><th style="width:130px">Target</th><th style="width:150px">Rig</th><th style="width:70px">Dark</th><th style="width:70px">Flat</th><th style="width:70px">Bias</th><th>Why</th>';
    rows = shown.map((s) => `<tr><td>${fl(s.f)} <span class="t-3">${s.exp} s${s.fr ? ' · ' + s.fr : ''}</span></td><td>${s.night}</td><td>${tname(s.t)}</td><td class="trunc">${RIGS[s.rig]}</td>${['Dark', 'Flat', 'Bias'].map((n, i) => `<td>${cell(s.cal[i], `${n}: ${s.cal[i] === 'ok' ? 'matched' : s.cal[i] === 'no' ? 'missing' : 'not needed'}`)}</td>`).join('')}<td class="t-3 trunc" style="text-align:left">${s.note}</td></tr>`).join('');
  }
  const sw = `<span class="seg seg-sm" style="margin-left:auto"><button data-a="calview" data-arg="all" aria-pressed="${!P.gaps}">All</button><button data-a="calview" data-arg="gaps" aria-pressed="${!!P.gaps}">Gaps only</button></span>`;
  const matrix = `<section><h2>Coverage <span class="t-meta">${P.v === 'camnight' ? 'Camera × night' : 'Light sessions'} × master types · gaps first · ${label}</span><span class="seg-lbl" style="margin-left:auto">Show</span>${sw.replace(' style="margin-left:auto"', '')}</h2><table class="tbl dense mx"><thead><tr>${head}</tr></thead><tbody>${rows || '<tr><td colspan="8" class="t-3" style="padding:16px;text-align:left">No gaps.</td></tr>'}</tbody></table></section>`;
  const lib = [['ASI2600MM', [['Darks', '300 s · −10 °C · gain 100', 4, 'matched'], ['Flats', 'L R G B Ha · 8 sets raw', 5, '8 sets to stack'], ['Bias', 'gain 100 · offset 20', 1, 'matched']]], ['Poseidon-C PRO', [['Darks', '120 s · gain 125', 2, 'gain mismatch on NGC 7000 (lights gain 0)'], ['Flats', 'L · 2 sets raw', 1, '2 sets to stack'], ['Bias', 'n/a', 0, 'not needed']]], ['Dwarf 3', [['Darks', '60 s · built-in', 2, 'matched'], ['Flats', 'Astro, Duo-Band · 1 set raw', 0, '1 set to stack'], ['Bias', 'n/a', 0, 'not needed']]]];
  const library = `<section><h2>Library <span class="t-meta">By camera, then kind · 38 masters</span></h2><div class="todostrip"><span class="t-label">To do</span>${kw([['no', '11 raw flat sets to stack'], ['no', '1 gain mismatch'], ['na', '71 candidates · fits and xisf twins merged']])}<span style="flex:1"></span>${btn('Stack flats…', 'noop', { k: 'btn-sm btn-primary' })}${btn('Choose flats…', 'noop', { k: 'btn-sm' })}</div><table class="tbl dense"><thead><tr><th style="width:190px">Kind</th><th style="width:230px">Settings</th><th class="num" style="width:80px">Masters</th><th>Status</th></tr></thead><tbody>${lib.map(([cam, ks]) => `<tr class="group"><td colspan="4"><div class="group-line">${sm('camera')}<span class="group-title">${cam}</span><span class="group-meta">${ks.reduce((a, k) => a + k[2], 0)} masters</span></div></td></tr>` + ks.map(([k, s, n, st]) => `<tr><td style="padding-left:40px">${k}</td><td class="t-3">${s}</td><td class="num">${n}</td><td><span class="status ${/matched|not needed/.test(st) ? 'status-quiet' : 'status-warn'}">${sm(/matched/.test(st) ? 'check' : /not needed/.test(st) ? 'minus' : 'warning')}${st}</span></td></tr>`).join('')).join('')}</tbody></table></section>`;
  return shell(P, 'calibration', 'Calibration', btn('Open Calibration settings', 'noop', { k: 'btn-sm' }), `<div class="split">${matrix}${library}</div>`);
}

/* ================= Overlay stack (one shared pattern) ================= */
const DUPS = [
  { id: 'g1', title: 'L_300s_002.fit', frames: [['L_300s_002.fit', '/Captures/Crab Nebula/2026-12-14/', '22:01', '57 MB', 'a91c'], ['L_300s_002 (1).fit', '/Captures/Crab Nebula/2026-12-14/copy/', '22:01', '57 MB', 'a91c']] },
  { id: 'g2', title: 'L_300s_004.fit', frames: [['L_300s_004.fit', '/Captures/Crab Nebula/2026-12-14/', '22:13', '57 MB', '7be0'], ['L_300s_004.fit', '/Backup/2026-12-14/', '22:13', '57 MB', '7be0'], ['L_300s_004.xisf', '/Captures/Crab Nebula/2026-12-14/xisf/', '22:13', '58 MB', '7be0']] },
];
function dlg(o) {
  const cls = `dialog dialog-${o.size} ${o.parent ? 'stack-parent' : ''} ${o.child ? 'is-child' : ''}`;
  return `<div class="${cls}" role="dialog" aria-modal="true" aria-label="${esc(o.title)}"${o.parent ? ' aria-hidden="true"' : ''}><div class="dialog-head"><div class="titles">${o.back ? `<button class="dialog-back" data-a="pop">${sm('arrow-left')}${o.back}</button>` : ''}<h2>${o.title}</h2>${o.sub ? `<p class="t-meta">${o.sub}</p>` : ''}</div><button class="btn btn-quiet btn-icon btn-sm" data-a="pop" aria-label="Close">${sm('x')}</button></div>${o.pre || ''}<div class="dialog-body" style="display:flex;flex-direction:column;gap:12px;padding-bottom:12px">${o.body}</div><div class="dialog-foot">${o.foot}</div>${o.parent ? '<div class="stack-scrim"></div>' : ''}</div>`;
}
const stepper = (cur) => `<div class="stepper" aria-label="Import steps">${[['source', 'Source'], ['review', 'Review'], ['import', 'Import'], ['project', 'Project (optional)']].map(([k, l], i) => { const ix = ['source', 'review', 'import', 'project'].indexOf(cur); const st = i < ix ? 'done' : i === ix ? 'now' : ''; return `${i ? '<span class="bar"></span>' : ''}<span class="st ${st}"><span class="n">${st === 'done' ? sm('check') : i + 1}</span>${l}</span>`; }).join('')}</div>`;
function dupsDlg(P, parent, child) {
  const d = (P.dup ||= { g1: 0, g2: 0 });
  const body = `<div class="kw">${kw([['no', '2 groups of identical frames'], ['ok', 'Compared by header hash and size'], ['na', 'Nothing is deleted. The rest is set aside in the library']])}</div>${DUPS.map((g) => `<section><div class="section-head"><h2>${g.title}</h2><span class="t-meta">${g.frames.length} copies · pick the one to keep</span></div><table class="tbl dense"><thead><tr><th class="c-check">Keep</th><th style="width:210px">File</th><th>Where</th><th style="width:70px">Time</th><th style="width:70px">Size</th><th style="width:80px">Hash</th></tr></thead><tbody>${g.frames.map((f, i) => `<tr class="${d[g.id] === i ? 'is-selected' : ''}"><td class="c-check"><label class="check"><input type="radio" name="${g.id}" data-chg="dup" data-arg="${g.id}:${i}" ${d[g.id] === i ? 'checked' : ''}></label></td><td class="t-data">${f[0]}</td><td class="t-3 trunc">${f[1]}</td><td>${f[2]}</td><td>${f[3]}</td><td class="t-data">${f[4]}</td></tr>`).join('')}</tbody></table></section>`).join('')}`;
  return dlg({ id: 'dups', size: 'xl', title: 'Duplicates · M 1 · 14 Dec 2026 · L', sub: 'Review identical frames before they count twice in the session', body, foot: `<span class="summary">${kw([['ok', 'Keep 2'], ['na', 'Set aside 3']])}</span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="dupok">Keep selected, set the rest aside</button>`, parent, child });
}
function applyReviewDlg(P, parent, child) {
  const body = `<p class="t-meta">Applying changes the folder on disk. Additions apply straight away; this review opens only because a file is replaced.</p><table class="tbl dense"><thead><tr><th style="width:90px">Change</th><th>File</th><th>Why</th></tr></thead><tbody>${[['Replace', 'View/L_300s_004.fit', 'The library has a newer copy (same frame, re-measured)'], ['Add', 'View/L_300s_005.fit', 'New session frame'], ['Add', '4 more files', 'New session frames']].map(([a, f, w]) => `<tr><td><span class="status ${a === 'Replace' ? 'status-warn' : ''}">${sm(a === 'Replace' ? 'warning' : 'plus')}${a}</span></td><td class="t-data">${f}</td><td class="t-3">${w}</td></tr>`).join('')}</tbody></table>`;
  return dlg({ id: 'applyreview', size: 'm', title: 'Review before applying', body, foot: `<span class="summary">${kw([['ok', '5 additions'], ['no', '1 replaced']])}</span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="applyok">Apply</button>`, parent, child });
}
function discardDlg(P, parent, child) {
  return dlg({ id: 'discard', size: 's', title: 'Discard changes?', body: '<p>You typed in this form. Closing it throws the input away.</p>', foot: `<span class="summary"></span><button class="btn" data-a="pop">Keep editing</button><button class="btn btn-primary" data-a="discardok">Discard</button>`, parent, child });
}
const BUILD = { applyreview: applyReviewDlg, discard: discardDlg, addsessions: (P, pa, ch) => A4.asDialog4(P, pa, ch, dlg), location: (P, pa, ch) => A4.locDlg4(P, pa, ch, dlg), editproject: (P, pa, ch) => A4.editProjectDlg(P, pa, ch, dlg), pipeline: (P, pa, ch) => A.pipelineDlg3(P, pa, ch, dlg, stepper), newproject: (P, pa, ch) => NP.newProjectDlg(P, pa, ch, dlg), saverig: (P, pa, ch) => A.saveRigDlg3(P, pa, ch, dlg), filters3a: (P, pa, ch) => A.filtersDlg(P, pa, ch, dlg), confirm3a: (P, pa, ch) => A.confirmDlg(P, pa, ch, dlg), dups: dupsDlg };
export function overlays(P) {
  if (!P.stack.length) return '';
  return `<div class="ostack">${P.stack.map((id, i) => BUILD[id](P, i < P.stack.length - 1, i > 0)).join('')}</div>`;
}

export function evPop(M) {
  const s = SESSIONS.find((x) => x.id === M.sid); if (!s) return '';
  const v = evValues(s), n = v.filter((r) => r.st === 1).length;
  return `<div class="popover abs" style="left:${M.x}px;top:${M.y}px;width:390px" data-a="noop"><div class="t-strong" style="margin-bottom:6px">Target match · ${tname(s.t)} <span class="t-3" style="font-weight:400">${n} of 4 agree</span></div><table class="tbl dense tbl-plain"><tbody>${v.map((r) => `<tr><td style="width:120px"><span class="row-flex" style="gap:6px"><span class="evi"><b class="${r.st === 1 ? 'ok' : r.st === -1 ? 'bad' : 'na'}">${evSvg2(r.k)}</b></span>${r.name}</span></td><td style="width:24px">${sm(r.st === 1 ? 'check' : r.st === -1 ? 'x' : 'minus')}</td><td class="t-3" style="white-space:normal;height:auto;padding:3px 4px">${r.text}</td></tr>`).join('')}</tbody></table>${n < 4 ? `<div class="t-meta" style="margin-top:6px">Best match: <b>${tname(s.t)}</b>. The session stays in Needs a Target until you confirm.</div>` : '<div class="t-meta" style="margin-top:6px">All four agree: confirmed automatically.</div>'}</div>`;
}
const evSvg2 = (k) => evi({ p: 0, f: 0, s: 0, o: 0 }, '', k).replace(/^<span class="evi"><b[^>]*>/, '').replace(/<\/b><\/span>$/, '');

/* ================= legend popover for the P F S O icons ================= */
export function legendPop(M) {
  const rows = [['p', 'Pointing', 'Where the mount pointed, against the Target’s position'], ['f', 'Field', 'The Target fits inside the camera’s field of view'], ['s', 'Plate solve', 'The solved image agrees with the Target'], ['o', 'Object name', 'The OBJECT header or folder name matches']];
  return `<div class="popover abs" style="left:${M.x}px;top:${M.y}px;width:340px" data-a="noop"><div class="t-strong" style="margin-bottom:8px">What the icons mean</div><div class="evi-leg">${rows.map(([k, n, d]) => `${evi({ p: 0, f: 0, s: 0, o: 0, [k]: 1 }, '', k)}<div><b>${n}</b> <span class="t-meta">${d}</span></div>`).join('')}</div><div class="st" style="margin-top:10px"><span class="row-flex" style="gap:4px"><span class="evi"><b class="ok">${sm('check')}</b></span>agrees</span><span class="row-flex" style="gap:4px"><span class="evi"><b class="bad">${sm('x')}</b></span>disagrees</span><span class="row-flex" style="gap:4px"><span class="evi"><b class="na">${sm('minus')}</b></span>no data</span></div></div>`;
}

/* ================= actions ================= */
export function act(el, P, a, arg, t, ev, toast) {
  const r3 = A.act(el, P, a, arg, t, ev, toast);
  if (r3 !== undefined) return r3;
  switch (a) {
    case 'pipe': A4.pushOv(P, 'pipeline'); P.pl = A.initPl(arg); break;
    case 'plsrc': P.pl.src = arg; break;
    case 'plstep': if (t.getAttribute('aria-disabled') === 'true') return true; P.pl.step = arg; break;
    case 'dupok': A4.popOv(P); toast(el, 'Duplicates set aside'); break;
    case 'cat': P.cat = arg; break;
    case 'evpop': { const r = t.getBoundingClientRect(), q = el.getBoundingClientRect(); P.menu = P.menu && P.menu.kind === 'ev' && P.menu.sid === arg ? null : { kind: 'ev', sid: arg, x: Math.max(8, Math.min(r.left - q.left, q.width - 400)), y: r.bottom - q.top + 4 }; break; }
    case 'calview': P.gaps = arg === 'gaps'; break;
    case 'applyok': P.applied = true; A4.popOv(P); toast(el, 'Applied: 5 added, 1 replaced'); break;
    case 'critreset': P.crit[arg] = LIB[arg]; break;
    case 'legend': { const r = t.getBoundingClientRect(), q = el.getBoundingClientRect(); P.menu = P.menu && P.menu.kind === 'legend' ? null : { kind: 'legend', x: Math.min(r.left - q.left, q.width - 360), y: r.bottom - q.top + 4 }; break; }
    default: return false;
  }
  return true;
}
export function chg(P, a, arg, t) {
  switch (a) {
    case 'nptarget': P.np.target = t.value; return true;
    case 'pickt': P.confirmed.add(arg); return true;
    case 'grppick': return true;
    case 'crit': P.crit[arg] = t.type === 'number' ? Number(t.value) : t.value; return true;
    case 'dup': { const [g, i] = arg.split(':'); P.dup[g] = +i; return true; }
  }
  return false;
}
