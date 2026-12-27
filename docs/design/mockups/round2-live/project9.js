/* Iteration 9B: the Project page (ONE Overview, no tabs) and the Project menu shared by the Projects list, the bulk bar and the page header.
   Owned by worker 9B. Uses the 9A shared menu (shared-menu.js), filter bar (shared-filter.js) and the v3 moon / sky model.
   Fixture limit (shortcut): the Edit Project and Add sessions dialogs still edit the one Crab LRGB record (A4.PRJ); the page,
   header, goals, sessions and sidebar follow the selected Project. Move to a real store when the app is built. */
import { FILTERS, SESSIONS, mins, fmtMin } from './data.js';
import { sm, esc, fl, btn, tname, evi, cal3, kw, shell } from './app.js';
import { help } from './screens3a.js';
import * as A4 from './screens4a.js';
import { PRJ_DATA, prjById, prjSub } from './projects7.js';
import { S, K, moonSvg, chart } from './core3.js';
import { defineMenu, openMenu, hotkeysFor, keysHelpBtn } from './shared-menu.js';
import { filterBar, fbTokens, fbClear, fbAdd } from './shared-filter.js';
import { regAct } from './shared-core.js';

export const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + 's'}`;
export const hrs = (m) => (m / 60).toFixed(m % 60 ? 1 : 0);
export const pdOf = (P) => prjById(P.id) || PRJ_DATA[0];
export const folderOf = (p) => (p.id === 'm1' ? A4.PRJ.folder : `/Users/sjors/Projects/${p.name}`);

/* Goals per filter: [{ f, use, unrev, goal, panel }] in minutes. Crab LRGB is live from its sessions, the rest is fixture data. */
export function goalsOf(p) {
  if (p.id === 'm1') {
    const mine = SESSIONS.filter((s) => s.pn === A4.PRJ.name);
    return Object.keys(A4.PRJ.goals).map((f) => ({ f, use: mine.filter((s) => s.f === f && !s.fr && !s.rej).reduce((a, s) => a + mins(s), 0), unrev: mine.filter((s) => s.f === f && s.fr && !s.rej).reduce((a, s) => a + mins(s), 0), goal: A4.PRJ.goals[f] * 60 }));
  }
  return p.goals.map((g) => ({ f: g[0], use: g[1], unrev: g[2] - g[1], goal: g[3], panel: g[4] }));
}
export const progressOf = (p) => { const g = goalsOf(p), tot = g.reduce((a, x) => a + x.goal, 0) || 1; return Math.round((g.reduce((a, x) => a + Math.min(x.goal, x.use + x.unrev), 0) / tot) * 100); };

/* ---------- Project menu: ONE set for the list rows, the bulk bar and the page header ---------- */
const setState = (c, st, word) => { c.ids.forEach((id) => { const p = prjById(id); p.state = st; if (id === 'm1') A4.PRJ.state = st; }); c.P.psel = new Set(); c.toast(c.el, word); };
const open = (c, id) => A4.act4(c.el, c.P, 'opendlg', id, null, null, c.toast);
const one = (c) => (c.ids.length === 1 ? false : 'Select one Project');
const st = (c) => c.ids.map((i) => prjById(i).state);
defineMenu('project', {
  title: (c) => (c.ids.length === 1 ? esc(prjById(c.ids[0]).name) : plural(c.ids.length, 'Project')),
  items: [
    { id: 'open', label: 'Open', icon: 'arrow', key: 'Enter', dis: one, run: (c) => { location.hash = '#/project/tabs/' + c.ids[0]; } },
    { id: 'edit', label: 'Edit…', icon: 'pencil', key: 'e', dis: one, run: (c) => open(c, 'editproject') },
    { id: 'add', label: 'Add sessions…', icon: 'plus', key: 'a', dis: one, run: (c) => open(c, 'addsessions') },
    { id: 'plan', label: 'Plan session…', icon: 'calendar', key: 'p', dis: one, run: (c) => planSession(prjById(c.ids[0]), c.P) },
    { id: 'calib', label: 'Assign calibration…', icon: 'calibration', key: 'c', dis: one, run: (c) => assignCalibration(prjById(c.ids[0])) },
    { id: 'close', label: 'Close', icon: 'check', sep: true, hide: (c) => st(c).every((x) => x !== 'Open'), run: (c) => setState(c, 'Closed', 'Closed') },
    { id: 'reopen', label: 'Reopen', icon: 'undo', sep: true, hide: (c) => st(c).every((x) => x === 'Open'), run: (c) => setState(c, 'Open', 'Reopened') },
    { id: 'archive', label: 'Archive', icon: 'archive', hide: (c) => st(c).every((x) => x === 'Archived' || x === 'Trashed'), run: (c) => setState(c, 'Archived', 'Archived') },
    { id: 'clean', label: 'Clean up…', icon: 'refresh', dis: one, run: (c) => c.toast(c.el, 'Cleaned up') },
    { id: 'trash', label: 'Move to Trash', icon: 'trash', danger: true, key: 'Delete', hide: (c) => st(c).every((x) => x === 'Trashed'), run: (c) => setState(c, 'Trashed', 'Trashed') },
  ],
});
hotkeysFor('project', { applies: (P) => P.screen === 'projects', ids: (P) => [...(P.psel || [])] });
regAct('prjmenu', ({ el, P, arg, t }) => openMenu(el, P, 'project', arg.split(','), t, { src: arg, w: 260 }));

/* Plan session: Planner opens with the Project's Targets and criteria (the library default unless the Project overrides it). */
export function planSession(p, P) {
  S.pl.ids = new Set([p.t]);
  const c = critOf(P, p);
  S.crit = { ...S.crit, alt: c.alt, dark: c.dark, min: c.min, moonless: c.moonless };
  S.pl.fromProject = p.id;
  location.hash = '#/planner/timeline';
}
/* Assign calibration: the contract with Calibrate (9C): the Calibration screen reads window.PV_ASSIGN = { project, sessions } and shows its
   master picker for those sessions. Until 9C wires it, it only opens Calibration. */
export function assignCalibration(p, sessions) {
  window.PV_ASSIGN = { project: p.id, sessions: sessions || SESSIONS.filter((s) => s.pn === p.name).map((s) => s.id) };
  location.hash = '#/calibration/split';
}

/* ---------- criteria: the shared filter bar, tokens start at the library default ---------- */
export const LIB_CRIT = [{ f: 'alt', op: 'at least', v: '30' }, { f: 'dark', op: 'is', v: 'Astronomical' }, { f: 'moon', op: 'is', v: 'Per-band rules' }, { f: 'min', op: 'at least', v: '60' }];
const CRIT_SPEC = {
  fields: {
    alt: { label: 'Altitude °', ops: ['at least'], num: true, get: () => 0 },
    dark: { label: 'Darkness', ops: ['is'], vals: () => ['Astronomical', 'Nautical', 'Civil'], get: () => '' },
    moon: { label: 'Moon', ops: ['is'], vals: () => ['Per-band rules', 'Moon-free only'], get: () => '' },
    min: { label: 'Minimum min', ops: ['at least'], num: true, get: () => 0 },
  },
  text: () => '', placeholder: 'Criteria',
};
const critId = (p) => 'crit-' + p.id;
const critInit = (P, p) => { P.critOn ||= {}; if (!P.critOn[p.id]) { P.critOn[p.id] = 1; fbClear(P, critId(p)); LIB_CRIT.forEach((t) => fbAdd(P, critId(p), { ...t })); } };
export function critOf(P, p) {
  const tk = P.fb && P.fb[critId(p)] ? P.fb[critId(p)].tokens : LIB_CRIT, g = (f, d) => (tk.find((t) => t.f === f) || { v: d }).v;
  return { alt: Number(g('alt', 30)) || 0, dark: g('dark', 'Astronomical'), min: Number(g('min', 60)) || 0, moonless: g('moon', '') === 'Moon-free only' };
}
regAct('critreset', ({ P, arg }) => { P.critOn[arg] = 0; return true; });

/* ---------- planning: tonight, imaging time left, 3 weeks of nights ---------- */
function planning(P, p, left) {
  critInit(P, p);
  const c = critOf(P, p), T = K.TBY[p.t], site = K.SITES[0], sk = K.sky(T, K.TODAY, site, c), N = sk.N;
  const chip = (i, v, tip) => `<span class="chip3a"${tip ? ` data-tip="${esc(tip)}"` : ''}>${sm(i)}${v}</span>`;
  const win = sk.win ? `${K.hhmm(sk.win[0])}–${K.hhmm(sk.win[1])}` : 'No window';
  const longest = sk.win ? Math.round((sk.win[1] - sk.win[0]) * 60) : 0, nights = left && longest ? Math.ceil(left / longest) : 0;
  const days = Array.from({ length: 21 }, (_, i) => {
    const d = K.addDays(K.TODAY, i), n = K.night(d, site), ad = n.dark.Astronomical; let h = 0;
    n.ts.forEach((t, j) => { if (ad && t >= ad[0] && t <= ad[1] && n.moonA[j] < 0) h += 1 / 6; });
    const planned = ((S.plan || {})[d] || []).includes(p.t), dp = K.dparts(d);
    return `<div class="cal-d${i === 0 ? ' is-today' : ''}${h < 1 ? ' dim' : ''}" role="gridcell" aria-label="${K.dlabel(d)}: ${h.toFixed(1)} h moonless${planned ? ', planned' : ''}"><span class="dn">${dp.d}</span>${moonSvg(n.illum, n.waxing)}<span class="bar"><i style="height:${Math.min(100, (h / 10.6) * 100)}%"></i></span>${planned ? `<span class="plan" data-tip="Planned in Planner">${sm('star')}</span>` : ''}</div>`;
  }).join('');
  const dows = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'], off = K.dow ? K.dow(K.TODAY) : 0;
  return `<section class="section"><div class="section-head"><h2>Planning</h2><span class="t-meta">${esc(T.n)}</span>${help('Criteria start at the library default. Edit them here for this Project only. Star: planned in the Planner.')}<span style="flex:1"></span>${btn('Reset', 'critreset', { arg: p.id, k: 'btn-sm btn-quiet', i: 'undo' })}${btn('Plan session…', 'plansess', { arg: p.id, k: 'btn-sm btn-primary', i: 'calendar' })}</div>
  ${filterBar(P, critId(p), CRIT_SPEC)}
  <div class="plan-grid"><div class="plan-main"><div class="plan-tonight"><span class="t-label">Tonight</span>${chart(T, K.TODAY, { mini: true, sk, crit: c })}<div class="cnts"><span class="row-flex">${chip('clock', win)}${chip('sun', ((N.dark.Astronomical ? N.dark.Astronomical[1] - N.dark.Astronomical[0] : 0)).toFixed(1) + ' h', 'Astronomical darkness')}${chip('moon', (sk.sep == null ? '–' : Math.round(sk.sep) + '°'), 'Moon distance')}</span></div></div>
  <div class="plan-left"><span class="t-label">Left</span><div class="cnts"><span class="row-flex">${chip('clock', fmtMin(left), 'To reach the goals')}${chip('calendar', plural(nights, 'night'), 'At tonight’s window')}</span></div></div></div>
  <div class="plan-cal"><span class="t-label">Next 3 weeks</span><div class="mini-cal" role="grid" aria-label="Moonless dark hours, next 3 weeks" style="--off:${off}">${dows.map((n) => `<div class="cal-h" role="columnheader">${n}</div>`).join('')}${'<div></div>'.repeat(off)}${days}</div><div class="t-meta" style="display:flex;gap:10px;align-items:center">${sm('star')}Planned · bar: moonless dark hours</div></div></div></section>`;
}
regAct('plansess', ({ P, arg }) => { planSession(prjById(arg), P); return false; });

/* ---------- next step: where it comes from (PRJ-FR-18, crates/platevault-core/src/home.rs next_action) ---------- */
const RULES = ['Sessions to review', 'Waiting on you', 'Plan tonight', 'Apply changes · open folder · add sessions'];
export const nextHtml = (p) => (p.rule ? `<span class="nx9" data-tip="Rule ${p.rule} of 4 · ${esc(p.why)}">${sm('arrow')}${esc(p.next)}</span>` : `<span class="t-3">None</span>`);
const nextHelp = () => help('First rule that applies: ' + RULES.map((r, i) => `${i + 1} ${r}`).join(' · '));

/* ---------- the page ---------- */
const evOf = (s) => evi(s.ev, s.src, null, s.id);
regAct('prjsesmenu', ({ el, P, arg, t }) => { P.psesId = arg; return openMenu(el, P, 'prjses', [arg], t, { src: arg, w: 240 }); });
defineMenu('prjses', {
  title: (c) => { const s = SESSIONS.find((x) => x.id === c.ids[0]); return s ? `${esc(tname(s.t))} · ${s.night}` : ''; },
  items: [
    { id: 'open', label: 'Open', icon: 'arrow', run: (c) => { location.hash = '#/session/condensed/' + c.ids[0]; } },
    { id: 'calib', label: 'Assign calibration…', icon: 'calibration', run: (c) => assignCalibration(prjById(pdOf(c.P).id), c.ids) },
    { id: 'rm', label: 'Remove from Project', icon: 'x', danger: true, sep: true, run: (c) => { const s = SESSIONS.find((x) => x.id === c.ids[0]); s.pn = null; c.toast(c.el, 'Removed from ' + pdOf(c.P).name); } },
  ],
});
const sessionsSection = (P, p, mine) => `<section class="section"><div class="section-head"><h2>Sessions</h2><span class="t-meta">${mine.length}</span>${btn('Add sessions…', 'opendlg', { arg: 'addsessions', k: 'btn-primary btn-sm', i: 'plus' })}</div>${mine.length ? `<table class="tbl dense"><thead><tr><th style="width:120px">Session</th><th style="width:100px">Night</th><th class="num" style="width:60px">Frames</th><th class="num" style="width:80px">Integr.</th><th style="width:140px">Target</th><th>Calibration</th><th style="width:44px"></th></tr></thead><tbody>${mine.map((s) => `<tr data-arg="${s.id}"><td>${fl(s.f)} <span class="t-3">${s.exp} s${s.fr ? ' · ' + s.fr : ''}</span></td><td>${s.night}</td><td class="num">${s.frames}</td><td class="num">${fmtMin(mins(s))}</td><td>${evOf(s)}</td><td>${cal3(s.cal)}</td><td class="c-menu"><button class="btn btn-quiet btn-icon btn-sm" data-a="prjsesmenu" data-arg="${s.id}" aria-label="Session menu" data-tip="Menu">${sm('more')}</button></td></tr>`).join('')}</tbody></table>` : `<div class="empty3">${sm('sessions')}<b>No sessions</b></div>`}</section>`;
const calibSection = (P, p, mine) => `<section class="section" id="calibrate"><div class="section-head"><h2>Calibration</h2><span class="t-meta">${plural(mine.filter((s) => s.cal.includes('no')).length, 'session')} with a gap</span>${btn('Assign calibration…', 'assigncal', { arg: p.id, k: 'btn-sm', i: 'calibration' })}</div>${mine.length ? `<table class="tbl dense"><thead><tr><th style="width:150px">Session</th><th style="width:110px">Night</th><th>Dark · Flat · Bias</th></tr></thead><tbody>${mine.map((s) => `<tr><td>${fl(s.f)} <span class="t-3">${s.exp} s</span></td><td>${s.night}</td><td>${cal3(s.cal)}</td></tr>`).join('')}</tbody></table>` : ''}</section>`;
regAct('assigncal', ({ arg }) => { assignCalibration(prjById(arg)); return false; });

const goalsSection = (p) => {
  const g = goalsOf(p), cnt = g.reduce((a, b) => a + b.use + b.unrev, 0), goal = g.reduce((a, b) => a + b.goal, 0);
  return `<section class="section"><div class="section-head"><h2>Goals</h2>${help('Solid: usable frames. Lighter: unreviewed. Bad frames never count.')}<span class="t-meta">${hrs(cnt)} of ${hrs(goal)} h · ${progressOf(p)} %</span></div><div class="grid2" style="gap:8px 32px">${g.map((b) => { const pc = Math.min(100, Math.round(((b.use + b.unrev) / b.goal) * 100)); return `<div class="row-flex gprow" style="gap:10px">${fl(b.f)}${b.panel ? `<span class="t-meta">${b.panel}</span>` : ''}<div class="gbar fl-${FILTERS[b.f]}" style="flex:1" role="img" aria-label="${b.f}: ${pc} %"><i class="u" style="width:${Math.min(100, (b.use / b.goal) * 100)}%"></i><i class="r" style="width:${Math.min(100, ((b.use + b.unrev) / b.goal) * 100)}%"></i></div><span class="t-meta gtxt"><b>${pc} %</b> ${hrs(b.use + b.unrev)} of ${hrs(b.goal)} h${b.unrev ? ` <span class="t-3">· ${b.unrev} min unreviewed</span>` : ''}</span></div>`; }).join('')}</div></section>`;
};

export function projectPage(P) {
  const p = pdOf(P), T = K.TBY[p.t], mine = SESSIONS.filter((s) => s.pn === p.name), g = goalsOf(p);
  const left = g.reduce((a, b) => a + Math.max(0, b.goal - b.use - b.unrev), 0);
  const folder = folderOf(p);
  const head = `<div class="row-flex prjhead"><b>${esc(T.n)}</b><span class="t-3">${esc(T.long)}</span><span>${esc(p.rig)}</span><span class="status">${sm(p.state === 'Open' ? 'ok' : p.state === 'Archived' ? 'archive' : p.state === 'Trashed' ? 'trash' : 'check')}${p.state}</span><span class="fchip" data-tip="Project folder, fixed after creation">${sm('folder')}<span class="trunc t-data">${esc(folder)}</span></span><span style="flex:1"></span><span class="row-flex nxgrp"><span class="t-meta">Next</span>${nextHtml(p)}${nextHelp()}<button class="btn btn-sm btn-icon" data-a="prjmenu" data-arg="${p.id}" aria-label="Project menu" data-tip="Menu">${sm('more')}</button></span></div>`;
  return shell(P, 'project', esc(p.name) + ` <span class="t-meta">${esc(prjSub(p))}</span>`, '', head + `<div class="page" style="padding-top:12px">${goalsSection(p)}${planning(P, p, left)}${sessionsSection(P, p, mine)}${calibSection(P, p, mine)}</div>`);
}
