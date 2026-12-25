/* Round-2 mock, Home alternatives: #/home/alt1 (by stage), alt2 (by time), alt3 (by Project), alt4 (by attention), compare.
   Same fixture data as Dense and Quiet (home3.js); only the structure differs. Wraps VIEW.home, touches no other route. */
import { S, VIEW, K, sm, ic, btn, shell3, chart, moonSvg, sec as csec } from './core3.js';
import { goHash, act, goalBar } from './home3.js';
import { ALTS, DENSE } from './home5notes.js';

if (!document.getElementById('home5css')) { const l = document.createElement('link'); l.id = 'home5css'; l.rel = 'stylesheet'; l.href = 'home5.css'; document.head.appendChild(l); }

const sec = (i, t, c, a, b) => csec(i, t, c, a, b, 'flat3 h5sec');
const stg = (s) => `<span class="stg">${s}</span>`;
const quiet = (label, h) => goHash(label, h, { k: 'btn-quiet' });

/* ---- the fixture items (same facts as home3 TODO and PROJ), each with a stable id ---- */
const ITEM = {
  import: { stage: 'Import', i: 'sd-card', t: 'DWARF 3 card', s: '52 FITS files not yet imported · connected 18:31', b: (p) => act('Review import…', 'pipe', 'review', { k: p ? 'btn-primary' : '' }) },
  rig: { stage: 'Sort', i: 'telescope', t: 'Save rig APO 120 + ASI2600MM Pro', s: 'Blocks Target confirmation for 11 sessions of M 33 and NGC 7293', warn: 1, b: (p) => act('Save rig', 'push', 'saverig', { k: p ? 'btn-primary' : '' }) },
  flats: { stage: 'Calibrate', i: 'calibration', t: 'NGC 7293 · SII · 8 Dec 2024 has no flats', s: 'Ha and OIII flats exist', warn: 1, b: () => goHash('Choose flats…', '#/calibration/split') },
  stack: { stage: 'Calibrate', i: 'calibration', t: '11 raw flat sets to stack', s: 'ASI2600MM 8 · Poseidon-C PRO 2 · Dwarf 3 1', b: () => `<button class="btn btn-sm" data-x="wbhome">${sm('files')}Stack…</button>` },
  add: { stage: 'Project', i: 'projects', t: '2 sessions of 14 Dec 2026 match Crab LRGB', s: 'M 1 · L 5 fr · G 1 fr', b: () => goHash('Add to Crab LRGB…', '#/addsessions/d') },
  disk: { stage: 'Library', i: 'drive', t: 'Archive 2025 is read-only', s: 'Archive cannot write there · 61 sessions', warn: 1, b: () => goHash('Manage…', '#/location/card') },
};
const PRJ = [
  { id: 'm1', name: 'Crab LRGB', sub: 'M 1 · C925 + ASI2600MM', last: 'today 18:02', goals: [['L', 0, 25, 360], ['R', 25, 25, 120], ['G', 20, 25, 120], ['B', 25, 25, 120]], next: 'Choose a processing folder', nb: () => goHash('Choose folder…', '#/project/tabs') },
  { id: 'n7000', name: 'North America mosaic', sub: 'NGC 7000 · 2 panels', last: 'yesterday', goals: [['L', 16, 16, 240, 'P1'], ['L', 16, 16, 240, 'P2']], next: 'Plan tonight', nb: () => goHash('Plan tonight', '#/planner/timeline') },
  { id: 'n6334', name: 'NGC 6334 Dwarf', sub: 'NGC 6334 · Dwarf 3', last: '3 days ago', goals: [['Astro', 1, 1, 60], ['Duo-Band', 1, 1, 60]], next: 'Process in Siril', nb: () => btn('Open in Siril', 'noop', { k: 'btn-sm' }) },
];

const row = (it, primary = false, tag = true) => `<li class="${it.warn ? 'is-warn' : ''}">${tag ? stg(it.stage) : ''}${ic(it.i)}<div class="rm"><div class="row-title">${it.t}</div><div class="row-sub">${it.s}</div></div>${it.b(primary)}</li>`;
const list = (items, primaryId, tag = true) => `<ul class="rows3 h5rows ${tag ? '' : 'notag'}">${items.map((k) => row(ITEM[k], k === primaryId, tag)).join('')}</ul>`;

/* ---- Tonight, from the same sky model as home3 ---- */
function nightData() {
  const st = K.SITES[0], d = K.TODAY, N = K.night(d, st), ad = N.dark.Astronomical, crit = { alt: 30, dark: 'Astronomical', min: 60, moonless: false };
  const rs = K.TG.map((t) => ({ t, sk: K.sky(t, d, st, crit) })).filter((r) => r.sk.win).sort((a, b) => b.sk.longest - a.sk.longest);
  return { st, d, N, ad, crit, rs };
}
const lead = ({ st, N, ad }) => `<div class="tonight-lead">${moonSvg(N.illum, N.waxing)}<div><div class="t-strong">Moon ${Math.round(N.illum * 100)} %${N.moonUp.length ? `, up ${K.hhmm(N.moonUp[0][0])}–${K.hhmm(N.moonUp[N.moonUp.length - 1][1])}` : ''}</div><div class="t-meta">Dark ${K.hhmm(ad[0])}–${K.hhmm(ad[1])} · ${st.name} ${st.co}</div></div></div>`;
const winTxt = (sk) => `${K.hhmm(sk.win[0])}–${K.hhmm(sk.win[1])}`;
const tonightFull = (n, tagProject) => { const D = nightData(); return sec('moon', 'Tonight', K.dlabel(D.d, { nodow: true }), quiet('Planner', '#/planner/timeline'), `${lead(D)}<div class="tn3">${D.rs.slice(0, n).map(({ t, sk }) => `<span class="name">${t.n}${tagProject && S.projects[t.id] ? `<small class="ptag">${S.projects[t.id]}</small>` : ''}</span><div class="chwrap">${chart(t, D.d, { mini: true, sk, crit: D.crit })}</div><span class="win ${sk.sep < 60 ? 'warn3' : ''}">${winTxt(sk)}<small>${Math.round(sk.sep)}° from Moon</small></span>`).join('')}</div>`); };
const tonightRail = (n) => { const D = nightData(); return sec('moon', 'Tonight', '', quiet('Planner', '#/planner/timeline'), `${lead(D)}<ul class="h5mini">${D.rs.slice(0, n).map(({ t, sk }) => `<li><span class="trunc">${t.n}</span><span class="win ${sk.sep < 60 ? 'warn3' : ''}">${winTxt(sk)}</span></li>`).join('')}</ul>`); };
function weekStrip() {
  const st = K.SITES[0];
  return `<div class="h5week">${Array.from({ length: 7 }, (_, i) => {
    const d = K.addDays(K.TODAY, i), N = K.night(d, st), ad = N.dark.Astronomical; let h = 0;
    N.ts.forEach((t, j) => { if (ad && t >= ad[0] && t <= ad[1] && N.moonA[j] < 0) h += 1 / 6; });
    return `<div class="wk${i === 0 ? ' is-today' : ''}"><span class="t-meta">${K.dlabel(d, { nodow: false }).split(' ')[0]} ${K.dparts(d).d}</span>${moonSvg(N.illum, N.waxing)}<b>${h.toFixed(1)} h</b><span class="cal-bar" style="width:${Math.round((h / 12) * 100)}%"></span>${S.plan[d] ? '<span class="cal-plan" title="Planned"></span>' : ''}</div>`;
  }).join('')}</div>`;
}

const head = (sub, primaryLabel, primaryAct) => `<div class="hd-top h5head"><div style="flex:1;min-width:200px"><div class="t-page-title">Tuesday 22 December</div><div class="t-meta">${sub}</div></div>${quiet('Library', '#/location/card')}${btn('New project…', 'push', { arg: 'newproject', i: 'plus' })}</div>`;
const links = (items) => `<div class="h5links t-meta">${items.map(([l, h, n]) => `<a href="${h}">${l}</a>${n ? `<span> ${n}</span>` : ''}`).join('<span class="sep">·</span>')}</div>`;
const LINKS = [['Projects', '#/project/1b', '3 open'], ['Calibration', '#/calibration/split'], ['Activity', '#/activity', 'last scan 18:02'], ['Library', '#/location/card', '3 folders']];

/* ---- Alt 1: by pipeline stage ---- */
function alt1() {
  const stages = [['Import', ['import']], ['Sort', ['rig']], ['Calibrate', ['flats', 'stack']], ['Project', ['add']]];
  const pipe = stages.map(([s, ks]) => `<div class="h5stage"><h3 class="h5stg">${s}<span class="cnt3">${ks.length}</span></h3>${list(ks, 'rig', false)}${s === 'Project' ? `<div class="h5pj">${PRJ.map((p) => `<div class="h5pjrow"><a href="#/project/tabs" class="row-title">${p.name}</a><span class="t-meta">${p.goals.map((g) => `${g[0]}${g[4] ? ' ' + g[4] : ''} ${g[1]}/${g[3] / 60} h`).join(' · ')}</span><span class="row-next">${p.next}</span></div>`).join('')}</div>` : ''}</div>`).join('');
  return shell3(S.P5, 'home', 'Home', '', `<div class="h5 h5a1">${head('Backyard · last scan 18:02')}<div class="h5grid"><div>${sec('check', 'Pipeline', '5 to do', quiet('All sessions', '#/sessions/night'), pipe)}</div><div>${tonightRail(3)}</div></div>${links(LINKS)}</div>`);
}
/* ---- Alt 2: by time ---- */
function alt2() {
  return shell3(S.P5, 'home', 'Home', '', `<div class="h5 h5a2">${head('Backyard · last scan 18:02')}${tonightFull(4, true)}${sec('calendar', 'Next 7 nights', 'moonless dark hours', quiet('Planner', '#/planner/calendar'), weekStrip())}${sec('check', 'To do', '5', quiet('All sessions', '#/sessions/night'), list(['rig', 'flats', 'import', 'stack', 'add'], 'rig'))}${links(LINKS)}</div>`);
}
/* ---- Alt 3: by Project ---- */
function alt3() {
  const D = nightData(), up = Object.fromEntries(D.rs.map((r) => [r.t.id, r.sk]));
  const strip = `<div class="h5strip">${sm('moon')}<span class="t-strong">Tonight</span><span class="t-meta">Moon ${Math.round(D.N.illum * 100)} % · dark ${K.hhmm(D.ad[0])}–${K.hhmm(D.ad[1])} · ${D.rs.slice(0, 3).map((r) => `${r.t.n} ${winTxt(r.sk)}`).join(' · ')}</span><span class="grow3"></span>${quiet('Planner', '#/planner/timeline')}</div>`;
  const prj = PRJ.map((p) => `<div class="pj h5pjc"><div class="pmain"><div class="row-title"><a href="#/project/tabs" style="color:inherit">${p.name}</a></div><div class="row-sub t-meta">${p.sub} · ${p.last}</div></div><div class="goalsd">${p.goals.map(goalBar).join('')}</div><div class="nx"><span class="row-next">${up[p.id] ? `Up ${winTxt(up[p.id])} tonight` : p.next}</span>${p.nb()}</div>${p.id === 'm1' ? `<div class="h5sub">${sm('projects')}<span class="trunc">${ITEM.add.t}</span>${ITEM.add.b()}</div>` : ''}</div>`).join('');
  return shell3(S.P5, 'home', 'Home', '', `<div class="h5 h5a3">${head('Backyard · last scan 18:02')}${strip}${sec('projects', 'Projects', '3 open', quiet('All projects', '#/project/1b'), prj)}${sec('folder', 'Not in any Project', '4', quiet('All sessions', '#/sessions/night'), list(['import', 'rig', 'flats', 'stack'], 'rig'))}${links(LINKS.slice(1))}</div>`);
}
/* ---- Alt 4: by attention needed ---- */
function alt4() {
  return shell3(S.P5, 'home', 'Home', '', `<div class="h5 h5a4">${head('Backyard · last scan 18:02')}<div class="h5grid">${`<div>${sec('warning', 'Needs you', '3', '', list(['rig', 'flats', 'disk'], 'rig', false))}${sec('check', 'Ready when you are', '4', '', `<ul class="rows3 h5rows notag">${row(ITEM.import, false, false)}${row(ITEM.stack, false, false)}${row(ITEM.add, false, false)}<li>${ic('folder')}<div class="rm"><div class="row-title">Crab LRGB: choose a processing folder</div><div class="row-sub">Needed before the next View</div></div>${goHash('Choose folder…', '#/project/tabs')}</li></ul>`)}</div><div>${tonightRail(3)}</div>`}</div>${links(LINKS)}</div>`);
}
/* ---- Compare ---- */
function compare() {
  const cards = Object.entries(ALTS).map(([k, a]) => `<section class="h5cmp"><h2><a href="#/home/${k}">${k.replace('alt', 'Alt ')} · ${a.name}</a></h2><p>${a.line}</p><p class="t-meta"><b>Regions:</b> ${a.regions}</p><p class="t-meta"><b>Drops vs Dense:</b> ${a.drops}</p></section>`).join('');
  return shell3(S.P5, 'home', 'Home', '', `<div class="h5 h5cmpwrap"><div class="t-page-title">Home: four structures, same data</div><p class="t-meta">Every layout shows the same fixture facts. Only the grouping differs. Reference: ${DENSE}</p>${cards}</div>`);
}
const ALT = { alt1, alt2, alt3, alt4, compare };
const orig = VIEW.home;
VIEW.home = (P, v) => { if (!ALT[v]) return orig(P, v); S.P5 = P; return ALT[v](); };
