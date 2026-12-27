import { statusbar, fixture, newMatchOn } from './status6.js';
import { FILTERS, RIGS, TARGETS, SESSIONS, LOCS, FS, NIGHTS, fsMeta, fx, mins, fmtMin } from './data.js';
import * as X from './screens2.js';
import * as A from './screens3a.js';
import * as A4 from './screens4a.js';
import * as A5 from './screens5.js';
import { openProjects, recentActive, prjById } from './projects7.js';
import { tgtOptions, comboAttrs } from './tgtbox.js';
import { projectPage } from './project9.js';
import { projectsList } from './projlist9.js';
import './newproject9.js';
import * as SH from './shared-core.js'; /* 9A: hooks for the shared menu, Target selector and filter bar */
import * as PK from './pick9.js'; /* 9E: folder picker */
import * as L9 from './lib9.js'; /* 9E: Library, Settings, Activity */
import * as M12 from './moon12.js'; /* 12: Moon penalty, sites, filter editor */
import './goto12.js'; /* 12: Ctrl+G go-to leader and keyboard help */

/* ---------- registry: screens and variations ---------- */
const SCREENS = {
  home: { label: 'Home', vars: { alt3b: 'Home (by Project, iteration 6)', dense: 'Dense (a)', '1a': 'Quiet (b, round 2)', alt1: 'Alt 1 · by stage', alt2: 'Alt 2 · by time', alt3: 'Alt 3 · by Project', alt4: 'Alt 4 · by attention', compare: 'Compare alts' } },
  sessions: { label: 'Sessions', vars: { night: 'Night × Target', '1c': 'By Target (1C)', flat: 'Flat', loading: 'Loading', empty: 'Empty library', error: 'Error' } },
  session: { label: 'Session', vars: { condensed: 'Condensed', needs: 'Needs a Target', duplicates: 'Duplicates overlay' } },
  projects: { label: 'Projects', vars: { list: 'All Projects' } },
  project: { label: 'Project', vars: { tabs: 'Overview' } },
  targets: { label: 'Targets', vars: { catalogue: 'Catalogue', project: 'From a Project', planner: 'Planner tab' } },
  calibration: { label: 'Calibration', vars: { split: 'a · row per session', camnight: 'c · row per camera × night' } },
  pipeline: { label: 'Import overlay', vars: { source: '1 Source', scanning: 'Scanning', scanfail: 'Scan failed', review: '2 Review', empty: 'Nothing new', import: '3 Plan', importing: '3 Running', done: '3 Results', project: '4 Project', rig: 'Save rig', filters: 'Filters' } },
  newproject: { label: 'New project', vars: { form: 'Empty form', target: 'Target set' } },
  location: { label: 'Add library folder', vars: { card: 'R2 card', field: 'R2 field' } },
  addsessions: { label: 'Add sessions', vars: { d: 'Add sessions', compare: 'Decision record' } },
  chips: { label: 'Chips', vars: { compare: 'Light, dark, dark tuned' } },
  editproject: { label: 'Edit Project', vars: { form: 'Form', draft: 'Draft restored', errors: 'Errors' } },
  picker: { label: 'Folder picker', vars: { compare: 'Compare alternatives', gallery: 'All states' } },
  library: { label: 'Library', vars: { folders: 'Folders' } },
  settings: { label: 'Settings', vars: { library: 'Library folders', naming: 'Naming', planning: 'Planning', appearance: 'Appearance', updates: 'Updates', sites: 'Sites', sitenew: 'Site editor · nothing set', sitedd: 'Site editor · dropdown open', siteset: 'Site editor · Bortle set', sitefilled: 'Site editor · SQM override', siteerr: 'Site editor · error', moon: 'Moon', moonerr: 'Moon · error', equipment: 'Equipment', fempty: 'Filter · empty', fstd: 'Filter · standard', fcustom: 'Filter · custom row', fedges: 'Filter · min and max', ferr: 'Filter · errors', ferredge: 'Filter · edge errors', foverlap: 'Filter · overlap' } },
  moon: { label: 'Moon penalty', vars: { strip: 'Strip, two nights', assumed: 'Assumed and set', notpossible: 'Not possible', loading: 'Loading', empty: 'Empty', error: 'Error', where: 'Targets, Planner, Home' } },
  activity: { label: 'Activity', vars: { log: 'Log' } },
};
const QS = new URLSearchParams(location.search);
let pal = QS.get('pal') || localStorage.getItem('pv-pal') || 'gold';
let ico = QS.get('ico') || localStorage.getItem('pv-ico') || '2';
let evm = QS.get('evm') || localStorage.getItem('pv-evm') || 'a';

/* ---------- helpers ---------- */
const ic = (n, c = '') => `<svg class="i ${c}" aria-hidden="true"><use href="assets/icons.svg#i-${n}"/></svg>`;
const sm = (n) => ic(n, 'i-sm');
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const fl = (f) => `<span class="fl fl-${FILTERS[f]}" data-tip="${f}">${f}</span>`;
const ball = (f) => `<span class="ball fl-${FILTERS[f]}"></span>`;
const btn = (label, a, o = {}) => `<button class="btn ${o.k || ''}" data-a="${a}" ${o.arg ? `data-arg="${esc(o.arg)}"` : ''} ${o.tip ? `data-tip="${esc(o.tip)}"` : ''} ${o.dis ? 'aria-disabled="true"' : ''}>${o.i ? sm(o.i) : ''}${label}</button>`;
const tname = (id) => TARGETS[id].name;
const EVT = { p: 'Pointing', f: 'Field', s: 'Plate solve', o: 'Object name' };
/* Two icon sets for pointing, field, plate solve, object. Set 1: crosshair, frame corners, star with ring, tag.
   Set 2: compass needle, field grid, constellation, pin. All 16 px line icons, 1.5 stroke. */
const EV_ICONS = {
  1: {
    p: '<circle cx="8" cy="8" r="4"/><path d="M8 1.5v3M8 11.5v3M1.5 8h3M11.5 8h3"/>',
    f: '<path d="M2 5V2h3M11 2h3v3M14 11v3h-3M5 14H2v-3"/><rect x="5" y="5" width="6" height="6" rx="1"/>',
    s: '<circle cx="8" cy="8" r="5.5"/><path d="M8 4.6l1 2.2 2.4.3-1.8 1.6.5 2.3L8 9.8l-2.1 1.2.5-2.3-1.8-1.6 2.4-.3z"/>',
    o: '<path d="M2 8.2V3a1 1 0 0 1 1-1h5.2a1 1 0 0 1 .7.3l5 5a1 1 0 0 1 0 1.4l-4.2 4.2a1 1 0 0 1-1.4 0l-5-5a1 1 0 0 1-.3-.7z"/><circle cx="5.2" cy="5.2" r="1"/>',
  },
  2: {
    p: '<path d="M8 1.5l3.5 12.5L8 11.5 4.5 14z"/>',
    f: '<rect x="2" y="3.5" width="12" height="9" rx="1"/><path d="M6 3.5v9M10 3.5v9M2 8h12"/>',
    s: '<circle cx="3.5" cy="4" r="1.2"/><circle cx="8.5" cy="7" r="1.2"/><circle cx="12.5" cy="3.5" r="1.2"/><circle cx="10" cy="12.5" r="1.2"/><path d="M4.6 4.5l2.8 2M9.6 6.5l2.2-2.2M8.9 8.1l.8 3.2"/>',
    o: '<path d="M8 14.5s4.5-4.2 4.5-8a4.5 4.5 0 0 0-9 0c0 3.8 4.5 8 4.5 8z"/><circle cx="8" cy="6.5" r="1.6"/>',
  },
};
const EVN = { p: 'Pointing', f: 'Field', s: 'Plate solve', o: 'Object name' };
const evSvg = (k) => `<svg viewBox="0 0 16 16" aria-hidden="true">${EV_ICONS[ico][k]}</svg>`;
const EVST = (v) => (v === 1 ? 'agrees' : v === -1 ? 'disagrees' : 'no data');
/* Values behind each indicator, for the popover and Session detail. Invented from the session record. */
function evValues(s) {
  const T = TARGETS[s.t], sw = s.ev;
  const mis = { p: `${s.note && /Pointing/.test(s.note) ? '1.1°' : '0.9°'} from ${T.name} centre, limit 0.4°`, f: `${s.note || 'Frame rotation differs'}; ${T.name} not centred in this field`, s: 'Solved centre is outside the Target', o: 'OBJECT names another Target' };
  const ok = { p: `0.8′ from ${T.name} centre`, f: `${T.name} fits the 34.4′ × 23.0′ field`, s: 'Solved 05h 34m +22° 00′, 1.1″/px', o: `OBJECT “${T.long}”` };
  const none = { p: 'No pointing in the headers', f: 'No field size without a solve', s: 'Not plate solved', o: s.src === 'folder' ? `Folder name only: “${T.name}”` : 'No OBJECT header' };
  return Object.keys(EVN).map((k) => ({ k, st: sw[k], name: EVN[k], text: sw[k] === 1 ? ok[k] : sw[k] === -1 ? mis[k] : none[k] }));
}
const evNeeds = (s) => Object.values(s.ev).includes(-1) || s.src === 'folder';
function evi(ev, src, only, sid) {
  const cls = (v) => (v === 1 ? 'ok' : v === -1 ? 'bad' : 'na');
  const b = (k, sz) => `<b role="img" class="${cls(ev[k])}${sz ? ' sz' : ''}" aria-label="${EVN[k]}: ${EVST(ev[k])}" data-tip="${EVN[k]}: ${EVST(ev[k])}${src === 'folder' && k === 'o' ? ' (folder name)' : ''}">${evSvg(k)}</b>`;
  if (only) return `<span class="evi">${b(only)}</span>`;
  const n = Object.values(ev).filter((v) => v === 1).length, all = n === 4, open = sid ? `data-a="evpop" data-arg="${sid}"` : '';
  const names = (st) => Object.keys(EVN).filter((k) => ev[k] === st).map((k) => EVN[k]).join(', ');
  const summary = `Target match: ${n} of 4 agree${names(-1) ? `. Disagrees: ${names(-1)}` : ''}${names(0) ? `. No data: ${names(0)}` : ''}`;
  /* iteration 7: always the n/4 count plus mini glyphs for what does not agree; the tooltip lists what disagrees */
  return `<button class="evs${all ? ' all' : ''}" ${open} aria-label="${summary}" data-tip="${summary}">${all ? sm('check') : ''}<span class="cnt">${n}/4</span>${all ? '' : Object.keys(EVN).filter((k) => ev[k] !== 1).map((k) => b(k, 1)).join('')}</button>`;
}
function evTable(s) {
  const v = evValues(s);
  return `<table class="tbl dense tbl-plain" style="margin-top:6px"><tbody>${v.map((r) => `<tr><td style="width:150px"><span class="row-flex" style="gap:8px"><span class="evi"><b role="img" class="${r.st === 1 ? 'ok' : r.st === -1 ? 'bad' : 'na'}" aria-label="${r.name}: ${EVST(r.st)}">${evSvg(r.k)}</b></span>${r.name}</span></td><td style="width:110px"><span class="status ${r.st === -1 ? 'status-warn' : r.st === 0 ? 'status-quiet' : ''}">${sm(r.st === 1 ? 'check' : r.st === -1 ? 'x' : 'minus')}${r.st === 1 ? 'Match' : r.st === -1 ? 'Mismatch' : 'Unknown'}</span></td><td class="t-3">${r.text}</td></tr>`).join('')}</tbody></table>`;
}
const evLegendBtn = () => `<button class="btn btn-sm btn-quiet" data-a="legend" aria-label="Icon legend" data-tip="What the Target icons mean">${sm('circle-help')}Icon legend</button>`;
const evVerdict = (s) => (Object.values(s.ev).includes(-1) ? ['bad', 'Needs a Target'] : s.src === 'folder' ? ['na', 'Needs a Target'] : ['ok', 'Auto']);
function cal3(c) {
  const names = ['D', 'F', 'B'], full = ['Dark', 'Flat', 'Bias'];
  return `<span class="cal3">${c.map((v, i) => `<span class="${v}" data-tip="${full[i]}: ${v === 'ok' ? 'matched' : v === 'no' ? 'missing' : 'not needed'}">${v === 'ok' ? sm('check') : v === 'no' ? sm('x') : sm('minus')}${names[i]}</span>`).join('')}</span>`;
}
const kw = (items) => `<span class="kw">${items.map(([s, t]) => `<span class="${s}">${sm(s === 'ok' ? 'check' : s === 'no' ? 'x' : 'minus')}${t}</span>`).join('')}</span>`;
const tgtLabel = (s) => `${tname(s.t)}${s.fr ? ` <span class="t-3">· ${s.fr}</span>` : ''}`;

/* ---------- state ---------- */
let panes = [];
let theme = localStorage.getItem('pv-theme') === 'dark' ? 'dark' : 'light';
function newState(screen, v, id) {
  return {
    screen, v, av: screen === 'addsessions' && v !== 'compare' ? v : 'd', stack: screen === 'pipeline' ? (v === 'rig' ? ['pipeline', 'saverig'] : v === 'filters' ? ['pipeline', 'filters3a'] : ['pipeline']) : screen === 'newproject' ? ['newproject'] : screen === 'session' && v === 'duplicates' ? ['dups'] : screen === 'location' ? ['location'] : screen === 'addsessions' && v !== 'compare' ? ['addsessions'] : screen === 'editproject' ? ['editproject'] : [], held: screen === 'pipeline' && v === 'filters' ? [{ child: 'filters3a', id: 'saverig' }] : [], asTarget: null, cat: 'All', id: id || (screen === 'session' && v === 'needs' ? 's12' : 's1'),
    fp: {}, locs: [...LOCS], loc: { role: 'Captures', name: '', touched: false }, native: null, menu: null, toast: '',
    sel: new Set(), collapsed: new Set(), tab: 'Overview', inProj: new Set(SESSIONS.filter((s) => s.proj).map((s) => s.id)),
    tokens: A4.defaultTokens(), asSel: null, search: '', status: 'All', group: 'target', confirmed: new Set(),
  };
}

/* ---------- shared FolderPicker (the only folder control) ---------- */
function fpState(P, id, init) { return (P.fp[id] ||= { path: init || '' }); }
const folderPicker = (P, id, o) => PK.folderPicker(P, id, o);
const nativePicker = (P) => PK.nativePicker(P);

/* ---------- shell ---------- */
let navCol = false; /* sidebar Projects section collapsed */
const NAVCAP = 10; /* the last 10 active Projects, no "Show more" (the Projects page lists them all) */
function nav(P, cur0) {
  const m1 = prjById('m1'); if (m1) { m1.name = A4.PRJ.name; m1.state = A4.PRJ.state; } /* Edit Project saves to A4.PRJ (Crab LRGB) */
  const pid = cur0 === 'project' ? (prjById(P.id) ? P.id : 'm1') : null;
  const cur = cur0 === 'project' ? 'projects' : cur0, subs = recentActive(NAVCAP);
  const it = (k, l, i, href, extra = '') => `<a class="nav-item${extra}" href="${href}" ${cur === k && !(k === 'projects' && pid) ? 'aria-current="page"' : ''}>${ic(i)}<span class="trunc">${l}</span></a>`;
  const projs = `<div class="nav-group">${it('projects', 'Projects', 'projects', '#/projects/list')}<button class="nav-fold" data-a="navcol" aria-expanded="${!navCol}" aria-label="${navCol ? 'Expand' : 'Collapse'} Projects">${sm(navCol ? 'chevron-right' : 'chevron-down')}</button></div>`
    + (navCol ? '' : subs.map((p) => `<a class="nav-item nav-sub" href="#/project/tabs/${p.id}" ${p.id === pid ? 'aria-current="page"' : ''} data-tip="${esc(p.sub)}"><span class="trunc">${esc(p.name)}</span></a>`).join(''));
  return `<aside class="sidebar"><div class="sidebar-head"><img class="app-icon" src="assets/app-mark.svg" alt=""><div class="name">PlateVault</div></div>
  <button class="sidebar-jump">${sm('search')}<span>Jump to…</span><kbd>⌘K</kbd></button><button class="nav-item" data-a="push" data-arg="pipeline">${ic('import')}<span>Import…</span></button>
  <nav class="nav">${it('home', 'Home', 'home', '#/home/alt3b')}${it('sessions', 'Sessions', 'sessions', '#/sessions/night')}${projs}${it('targets', 'Targets', 'targets', '#/targets/catalogue')}${it('calibration', 'Calibration', 'calibration', '#/calibration/split')}</nav>
  <nav class="nav nav-foot">${it('a', 'Activity', 'activity', '#/activity/log')}${it('settings', 'Settings', 'settings', '#/settings/library')}</nav></aside>`;
}
function shell(P, cur, title, actions, body, o = {}) {
  return `<div class="app${panes.length > 1 ? ' compact' : ''}">${nav(P, cur)}<div class="main"><header class="toolbar"><div class="history"><button class="btn btn-quiet btn-icon btn-sm" data-a="back">${sm('chevron-left')}</button></div><div class="toolbar-title">${title}</div><div class="toolbar-actions">${actions || ''}</div></header>${o.tabs || ''}<div class="content">${body}</div></div>
  ${statusbar(P, sm)}</div>`;
}
const legend = () => `<span class="legend">${Object.keys(FILTERS).map((f) => fl(f)).join('')}</span>`;

/* ---------- Home 1A ---------- */
function strip(seed) {
  const w = 220, h = 26; let d = '';
  for (let i = 0; i <= 28; i++) { const x = (i / 28) * w, a = Math.sin(((i / 28) * Math.PI * (0.55 + seed * 0.1)) + seed) * 0.8; const y = h - 3 - Math.max(0, a) * (h - 6); d += (i ? 'L' : 'M') + x.toFixed(1) + ' ' + y.toFixed(1); }
  return `<svg class="nightstrip" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none" style="width:100%;height:${h}px"><rect class="ns-twilight" x="0" y="0" width="30" height="${h}"/><rect class="ns-dark" x="30" y="0" width="${w - 60}" height="${h}"/><rect class="ns-twilight" x="${w - 30}" y="0" width="30" height="${h}"/><path class="ns-alt" vector-effect="non-scaling-stroke" d="${d}"/></svg>`;
}
function home1a(P) {
  const tonight = [['M 1', 'Crab Nebula', '19:42–03:10', '78°', '38°', 'm1', 1], ['NGC 1499', 'California Nebula', '18:20–00:05', '71°', '64°', '', 2], ['M 33', 'Triangulum Galaxy', '18:00–23:10', '84°', '71°', 'm33', 3]];
  const todos = [['sessions', 'Confirm 3 sessions as NGC 7293', 'Name from headers, no disagreement', 'Confirm', '#/sessions/1c'], ['calibration', '12 flat sets to stack', 'Dark and bias matched', 'Stack…', '#'], ['telescope', 'Save rig C925 HS + Poseidon-C PRO', '2 nights use it', 'Save rig', '#'], ['projects', 'Crab LRGB: 2 new nights match', 'M 1 · 15 Dec · L, Ha', 'Add sessions…', 'addsessions']];
  const body = `<div class="page"><div class="row-flex" style="margin-bottom:16px"><div style="flex:1"><div class="t-page-title">Good evening</div><div class="t-meta">Tue 22 Dec · dark 18:41–05:27 · Moon 98 % until 05:02</div></div>${btn('Import…', 'push', { arg: 'pipeline', i: 'import' })}</div>
  <section class="section"><div class="section-head"><h2>Tonight</h2><span class="t-meta">above 30° in darkness</span></div><table class="tbl dense"><thead><tr><th>Target</th><th style="width:110px">Window</th><th class="num" style="width:60px">Peak</th><th class="num" style="width:90px">Moon sep.</th><th style="width:240px">Night</th></tr></thead><tbody>${tonight.map((r) => `<tr><td>${r[0]} <span class="t-3">${r[1]}</span></td><td>${r[2]}</td><td class="num">${r[3]}</td><td class="num">${r[4]}</td><td>${strip(r[6])}</td></tr>`).join('')}</tbody></table></section>
  <section class="section"><div class="section-head"><h2>To do</h2><span class="t-meta">${todos.length}</span></div><ul class="rows todo">${todos.map((t) => `<li>${ic(t[0])}<div class="row-main"><div class="row-title">${t[1]}</div><div class="row-sub">${t[2]}</div></div>${btn(t[3], t[4] === 'addsessions' ? 'goto' : 'noop', { arg: t[4] === 'addsessions' ? '#/addsessions/d' : '', k: 'btn-sm' })}</li>`).join('')}</ul></section>
  <section class="section"><div class="section-head"><h2>Library</h2><span class="t-meta">3 folders online</span></div><div class="kw" style="gap:6px 22px">${kw([['ok', '25 sessions'], ['ok', '14 Targets auto'], ['no', '8 to review'], ['na', '3 name only'], ['ok', '221 files'], ['na', '2 non-FITS skipped']])}</div></section></div>`;
  return shell(P, 'home', 'Home', '', body);
}
/* ---------- Sessions 1C ---------- */
/* ---------- Project: one Overview page, see project9.js ---------- */
/* ---------- Settings backdrop + Add location ---------- */
function settingsLocs(P) {
  const body = `<div class="page"><div class="section-head"><h2>Library folders</h2>${btn('Add library folder…', 'opendlg', { arg: 'location', k: 'btn-primary btn-sm', i: 'folder-plus' })}</div>
  <table class="tbl dense"><thead><tr><th style="width:150px">Name</th><th style="width:110px">Role</th><th>Folder</th><th style="width:90px">Status</th></tr></thead><tbody>${P.locs.map((l) => `<tr><td>${esc(l.name)}</td><td>${l.role}</td><td class="t-data trunc">${esc(l.path)}</td><td><span class="status">${sm('ok')}Online</span></td></tr>`).join('')}</tbody></table></div>`;
  return shell(P, 'settings', 'Settings › Library folders', '', body);
}
/* ---------- Add sessions ---------- */
const { FIELDS, tokDefault, asResults } = A4;
/* Target token value: the same favourites-first search picker as everywhere else, plus a note when it is not the Project's Target. */
function tokTarget(M) {
  const cur = Object.values(TARGETS).find((t) => t.name === M.v), other = cur && cur.id !== A4.PRJ.target;
  const items = A.tsearch(M.q || '').filter((t) => TARGETS[t.id]);
  return `<label class="input">${sm('search')}<input data-live="tokq" ${comboAttrs('tokq')} value="${esc(M.q ?? '')}" placeholder="${esc(M.v || 'Search Targets')}" aria-label="Search Targets" autocomplete="off"></label><div class="tres-list">${tgtOptions(items, { act: 'tokpick', key: 'tokq', selected: cur ? cur.id : '' })}</div>${other ? `<div class="ep-warn twarn" role="alert">${sm('warning')}<div><div class="t-strong">${esc(M.v)} is not this Project’s Target (${esc(tname(A4.PRJ.target))})</div><div class="t-meta">Sessions of ${esc(M.v)} added to ${esc(A4.PRJ.name)} ask you to set their Target to ${esc(tname(A4.PRJ.target))} or keep their own.</div></div></div>` : ''}`;
}
function menuHtml(P) {
  const M = P.menu; if (!M) return '';
  const pos = `left:${M.x}px;top:${M.y}px`;
  if (SH.hasMenu(M.kind)) return SH.menu(P, M);
  if (M.kind.startsWith('s3')) return A.menu(P, M);
  if (M.kind === 'legend') return X.legendPop(M);
  if (M.kind === 'ev') return X.evPop(M);
  if (M.kind === 'fields') return `<div class="menu abs" style="${pos}" data-a="noop"><div class="menu-label">Filter by</div>${Object.entries(FIELDS).map(([k, f]) => `<button class="menu-item" data-a="pickfield" data-arg="${k}">${f.label}</button>`).join('')}</div>`;
  const F = FIELDS[M.f];
  return `<div class="popover abs" style="${pos};width:280px" data-a="noop"><div class="t-strong" style="margin-bottom:8px">${F.label}</div><div class="form-grid" style="display:grid;gap:8px"><div class="seg seg-sm">${F.ops.map((o) => `<button data-a="tokop" data-arg="${o}" aria-pressed="${M.op === o}">${o}</button>`).join('')}</div>${F.num ? `<label class="input"><input type="number" data-chg="tokval" value="${esc(M.v)}" placeholder="Value"></label>` : M.f === 'target' ? tokTarget(M) : `<select class="input" data-chg="tokval">${F.vals().map((v) => `<option ${v === M.v ? 'selected' : ''}>${esc(v)}</option>`).join('')}</select>`}<div class="btn-row" style="justify-content:flex-end"><button class="btn btn-sm" data-a="closemenu">Cancel</button><button class="btn btn-sm btn-primary" data-a="savetok">${M.idx != null ? 'Update' : 'Add'}</button></div></div></div>`;
}

/* ---------- Folder picker gallery ---------- */
function pickerGallery(P) {
  const ex = (id, o) => `<div class="card"><h3>${o.t}</h3>${folderPicker(P, id, o)}</div>`;
  P.fp.g3 ||= { path: '/nowhere/Captures' }; P.fp.g4 ||= { path: '/Volumes/Astro-T7/Captures/NGC 7000' };
  const body = `<div class="page"><div class="t-meta" style="margin-bottom:12px">One component. Every folder field in the app uses it: library folders, project folders, imports, exports. Type or paste a path, or Browse. The card and field layouts are the same component with a layout flag.</div><div class="grid2">
  ${ex('g1', { t: 'Empty', layout: 'card' })}${ex('g2', { t: 'Picked (card)', init: '/Volumes/Astro-T7/Captures', layout: 'card' })}${ex('g3', { t: 'Error', layout: 'card' })}${ex('g4', { t: 'Field layout', layout: 'field' })}${ex('g5', { t: 'Project folder', init: '/Users/sjors/Projects/Crab LRGB', label: 'Processing folder', layout: 'card' })}${ex('g6', { t: 'Read-only volume', init: '/Volumes/Backup/2026', layout: 'field' })}</div></div>`;
  return shell(P, 'settings', 'Folder picker', '', body);
}

/* ---------- compose a pane ---------- */
function screenHtml(P) {
  switch (P.screen) {
    case 'home': return P.v === '1a' ? home1a(P) : X.homeDense(P);
    case 'pipeline': case 'newproject': return X.homeDense(P);
    case 'sessions': return A.sessions3(P);
    case 'targets': return P.v === 'planner' ? X.planner(P) : X.targets(P);
    case 'calibration': return X.calibration(P);
    case 'session': return A4.sessionDetail4(P);
    case 'addsessions': if (P.v === 'compare') return A5.addCompare(P); return projectPage(P);
    case 'projects': return projectsList(P);
    case 'chips': return A5.chipsCompare(P);
    case 'project': case 'editproject': return projectPage(P);
    case 'location': return settingsLocs(P);
    case 'picker': return P.v === 'compare' ? PK.pickerCompare(P, shell) : pickerGallery(P);
    case 'library': return L9.library(P);
    case 'settings': return L9.settings(P);
    case 'moon': return M12.moonScreen(P);
    case 'activity': return L9.activity(P);
  }
}
function paint(el) {
  const P = el._p;
  P.inProj = new Set(SESSIONS.filter((s) => s.pn === A4.PRJ.name).map((s) => s.id));
  const sc = el.querySelectorAll('.content, .dialog-body, .table-wrap'), pos = [...sc].map((x) => x.scrollTop);
  const label = panes.length > 1 ? `<div class="pane-label">${SCREENS[P.screen].vars[P.v]}</div>` : '';
  let ov = '';
  ov += X.overlays(P);
  ov += M12.overlays(P);
  ov += menuHtml(P);
  if (P.native) ov += nativePicker(P);
  if (P.toast) ov += `<div class="toastbox"><div class="toast">${sm('check')}${esc(P.toast)}${P.toastUndo ? '<button class="btn btn-sm btn-quiet toast-undo" data-a="undo5">Undo</button>' : ''}</div></div>`;
  el.innerHTML = label + screenHtml(P) + ov;
  el.querySelectorAll('.content, .dialog-body, .table-wrap').forEach((x, i) => { if (pos[i]) x.scrollTop = pos[i]; });
  A.afterPaint(el);
  A5.after5(el);
}

/* ---------- actions ---------- */
const toast = (el, t) => { const u = A5.offer(el._p, t), id = (el._p.toastId = (el._p.toastId || 0) + 1); el._p.toast = t; el._p.toastUndo = u; setTimeout(() => { if (el._p.toastId !== id) return; el._p.toast = ''; el._p.toastUndo = false; paint(el); }, u ? 7000 : 2200); };
function doUndo(el) { const l = A5.undo(el._p); if (l) { toast(el, `Undone: ${l}`); paint(el); } }
function act(el, a, arg, t, ev) {
  const P = el._p;
  A5.arm(P);
  if (a === 'undo5') { doUndo(el); return; }
  const rel = (n) => { const r = (n || t).getBoundingClientRect(), q = el.getBoundingClientRect(); return { x: Math.min(r.left - q.left, q.width - 300), y: r.bottom - q.top + 4 }; };
  switch (a) {
    case 'goto': location.hash = arg; return;
    case 'back': history.back(); return;
    case 'noop': return;
    case 'collapse': P.collapsed.has(arg) ? P.collapsed.delete(arg) : P.collapsed.add(arg); break;
    case 'status': P.status = arg; break;
    case 'confirm': P.confirmed.add('g' + arg); SESSIONS.filter((s) => s.t === arg).forEach((s) => P.confirmed.add(s.id)); toast(el, `Confirmed as ${tname(arg)}`); break;
    case 'confirmsel': P.sel.forEach((i) => P.confirmed.add(i)); P.sel.clear(); toast(el, 'Target confirmed'); break;
    case 'confirmone': { const s0 = SESSIONS.find((x) => x.id === arg); if (s0) A.setTarget([arg], s0.t); P.confirmed.add(arg); toast(el, 'Target confirmed'); break; }
    case 'clearsel': P.sel.clear(); break;
    case 'sprev': case 'snext': { const i = SESSIONS.findIndex((s) => s.id === P.id); P.id = SESSIONS[(i + (a === 'snext' ? 1 : -1) + SESSIONS.length) % SESSIONS.length].id; break; }
    case 'closeall': P.stack = []; P.held = []; break;
    case 'native': P.native = { fp: arg, cwd: (fsMeta(P.fp[arg]?.path) && !fsMeta(P.fp[arg].path).err && FS[P.fp[arg].path]) ? P.fp[arg].path : '/Volumes/Astro-T7', sel: null }; break;
    case 'ncd': P.native.cwd = arg; P.native.sel = null; break;
    case 'nup': P.native.cwd = P.native.cwd.split('/').slice(0, -1).join('/') || '/'; P.native.sel = null; break;
    case 'nsel': P.native.sel = arg; break;
    case 'ncancel': P.native = null; break;
    case 'navcol': navCol = !navCol; break;
    case 'nok': P.fp[P.native.fp] = { ...P.fp[P.native.fp], path: P.native.sel || P.native.cwd }; P.native = null; break;
    case 'role': P.loc.role = arg; break;
    case 'addloc': { const st = P.fp.loc, m = fsMeta(st?.path); if (!m || m.err || !P.loc.name.trim()) return; P.locs.push({ name: P.loc.name.trim(), role: P.loc.role, path: m.path, online: true }); P.stack = []; P.held = []; P.fp.loc = { path: '' }; P.loc = { role: 'Captures', name: '', touched: false }; toast(el, 'Library folder added'); break; }
    case 'addtok': { const r = rel(t.closest('button') || t); P.menu = { kind: 'fields', ...r }; break; }
    case 'pickfield': { const r = { x: P.menu.x, y: P.menu.y }; P.menu = { kind: 'cond', ...r, ...tokDefault(arg), f: arg, idx: null }; break; }
    case 'edittok': { if (ev.target.closest('button')) return; const tk = P.tokens[+arg], r = rel(t); P.menu = { kind: 'cond', ...r, f: tk.f, op: tk.op, v: tk.v, idx: +arg }; break; }
    case 'tokop': P.menu.op = arg; break;
    case 'tokpick': P.menu.v = TARGETS[arg].name; P.menu.q = undefined; break;
    case 'savetok': { const M = P.menu; if (M.v === '' || M.v == null) return; const tk = { f: M.f, op: M.op, v: M.v }; if (M.idx != null) P.tokens[M.idx] = tk; else P.tokens.push(tk); P.menu = null; P.asSel = null; break; }
    case 'closemenu': P.menu = null; break;
    case 'rmtok': P.tokens.splice(+arg, 1); P.asSel = null; break;
    case 'resettok': P.tokens = defaultTokens(); P.search = ''; P.asSel = null; break;
    default: { const r9 = SH.act(el, P, a, arg, t, ev, toast); if (r9 !== undefined) { if (!r9) return; break; } const r4 = A4.act4(el, P, a, arg, t, ev, toast); if (r4 === undefined ? !X.act(el, P, a, arg, t, ev, toast) : !r4) return; }
  }
  paint(el);
}
function chg(el, a, arg, t) {
  const P = el._p;
  if (a === 'fp') { P.fp[arg] = { path: t.value }; if (arg === 'loc') P.loc.touched = false; }
  else if (a === 'locname') { P.loc.name = t.value; P.loc.touched = true; }
  else if (a === 'search') P.search = t.value;
  else if (a === 'sel') t.checked ? P.sel.add(arg) : P.sel.delete(arg);
  else if (a === 'assel') { const r = asResults(P); P.asSel ||= new Set(r.map((s) => s.id)); t.checked ? P.asSel.add(arg) : P.asSel.delete(arg); }
  else if (SH.hasChg(a)) { if (!SH.chg(el, P, a, arg, t)) return; /* shared component (9A); false = it updated in place */ }
  else if (A4.chg4(el, P, a, arg, t)) { /* handled in screens4a */ }
  else if (a === 'tokval') { P.menu.v = t.value; return; }
  else if (a === 'tokq') { P.menu.q = t.value; paint(el); const i = el.querySelector('[data-live=tokq]'); if (i) { i.focus(); i.setSelectionRange(i.value.length, i.value.length); } return; }
  else if (A.chg(el, P, a, arg, t)) { /* handled in screens3a */ }
  else if (X.chg(P, a, arg, t)) { /* handled in screens2 */ }
  paint(el);
  if (a === 'search') { const i = el.querySelector('[data-chg=search]'); if (i) { i.focus(); i.setSelectionRange(i.value.length, i.value.length); } }
}

export { paint, evValues, evTable, evNeeds, EVN, EVST, ic, sm, esc, fl, ball, btn, tname, evi, evLegendBtn, kw, cal3, shell, legend, folderPicker, evVerdict };

/* ---------- router and top bar ---------- */
const flat = () => Object.entries(SCREENS).flatMap(([s, d]) => Object.keys(d.vars).map((v) => [s, v]));
function parse() {
  if (/^#\/addsessions\/[abc](\+|$)/.test(location.hash)) location.replace('#/addsessions/d'); /* old variants A to C: settled on D */
  const [, screen = 'home', vs = '', id] = location.hash.split('/');
  const sc = SCREENS[screen] ? screen : 'home';
  const vars = vs.split('+').filter((v) => SCREENS[sc].vars[v]);
  return { screen: sc, vars: vars.length ? vars.slice(0, 2) : [Object.keys(SCREENS[sc].vars)[0]], id };
}
const go = (sc, vars, id) => { location.hash = `#/${sc}/${vars.join('+')}${id ? '/' + id : ''}`; };
function bar(R) {
  const d = SCREENS[R.screen], vk = Object.keys(d.vars), cmp = R.vars.length > 1;
  document.getElementById('bar').innerHTML = `<b>PlateVault round 2</b><span class="grp">${Object.entries(SCREENS).map(([k, s]) => `<a href="#/${k}/${Object.keys(s.vars)[0]}" ${k === R.screen ? 'aria-current="page"' : ''}>${s.label}</a>`).join('')}</span>
  <span class="grp"><span class="lbl">Variation</span>${vk.map((v) => `<a href="#/${R.screen}/${v}${R.id ? '/' + R.id : ''}" ${R.vars.includes(v) ? 'aria-current="page"' : ''}>${d.vars[v]}</a>`).join('')}</span>
  <span class="grp"><button id="cmp" aria-pressed="${cmp}" ${vk.length < 2 ? 'disabled style="opacity:.3"' : ''}>Compare<kbd>C</kbd></button></span><span class="sp"></span><span class="lbl">← → variation · [ ] screen</span>
  <span class="grp"><span class="lbl">Passbands</span><button data-pal="gold" aria-pressed="${pal === 'gold'}"><span class="pal-sw"><i style="background:#c9a227"></i><i style="background:#2fb3c9"></i><i style="background:#e0742c"></i></span>Gold / cyan / orange</button><button data-pal="sho" aria-pressed="${pal === 'sho'}"><span class="pal-sw"><i style="background:#ff8f84"></i><i style="background:#a9e063"></i><i style="background:#6cc6ff"></i></span>Hubble SII·Ha·OIII</button></span>
  
  <span class="grp"><span class="lbl">Target icons</span><button data-ico="1" aria-pressed="${ico === '1'}">Set 1</button><button data-ico="2" aria-pressed="${ico === '2'}">Set 2</button></span>
  <span class="grp">${['light', 'dark'].map((t) => `<button data-theme="${t}" aria-pressed="${theme === t}">${t}</button>`).join('')}</span>
  <span class="grp"><span class="lbl">Footer fixture</span>${[['warn', 'Warnings'], ['run', 'Running'], ['clean', 'Clean']].map(([k, l]) => `<button data-st6="${k}" aria-pressed="${fixture() === k}">${l}</button>`).join('')}</span><span class="grp"><span class="lbl">Sessions</span><button data-new6 aria-pressed="${newMatchOn()}">New match arrives</button></span>
  <span class="grp"><span class="lbl">Platform fixture</span>${[['mac', 'macOS'], ['win', 'Windows'], ['win-junction', 'Win, junction'], ['win-nolink', 'Win, no links']].map(([k, l]) => `<button data-fx="${k}" aria-pressed="${fx()[0] === k}">${l}</button>`).join('')}<button data-fx="drive-gone" aria-pressed="${fx().includes('drive-gone')}">Scratch unplugged</button></span>`;
  document.documentElement.classList.toggle('pal-sho', pal === 'sho');
  document.documentElement.classList.toggle('theme-light', theme === 'light');
  document.documentElement.classList.toggle('theme-dark', theme === 'dark');
}
function render() {
  const R = parse();
  panes = R.vars.map((v) => ({ v }));
  const st = document.getElementById('stage');
  st.innerHTML = '';
  panes = R.vars.map((v) => { const e = document.createElement('div'); e.className = 'pane'; e._p = newState(R.screen, v, R.id); return e; });
  panes.forEach((e) => { st.appendChild(e); paint(e); });
  bar(R);
}
document.addEventListener('click', (e) => {
  const pb = e.target.closest('[data-pal]'); if (pb) { pal = pb.dataset.pal; localStorage.setItem('pv-pal', pal); render(); return; }
  const eb = e.target.closest('[data-evm]'); if (eb) { evm = eb.dataset.evm; localStorage.setItem('pv-evm', evm); render(); return; }
  const ib = e.target.closest('[data-ico]'); if (ib) { ico = ib.dataset.ico; localStorage.setItem('pv-ico', ico); render(); return; }
  const fxb = e.target.closest('[data-fx]'); if (fxb) { const k = fxb.dataset.fx, cur = fx(); const next = k === 'drive-gone' ? (cur.includes(k) ? cur.filter((x) => x !== k) : [...cur, k]) : [k, ...cur.filter((x) => x === 'drive-gone')]; try { localStorage.setItem('pv-fx', next.join(',')); } catch (er) { /* private mode */ } render(); return; }
  const s6 = e.target.closest('[data-st6]'); if (s6) { localStorage.setItem('pv-status6', s6.dataset.st6); render(); return; }
  const n6 = e.target.closest('[data-new6]'); if (n6) { localStorage.setItem('pv-home6-new', newMatchOn() ? '0' : '1'); render(); return; }
  const th = e.target.closest('[data-theme]'); if (th) { theme = th.dataset.theme; localStorage.setItem('pv-theme', theme); bar(parse()); return; }
  if (e.target.closest('#cmp')) { const R = parse(), vk = Object.keys(SCREENS[R.screen].vars); if (R.vars.length > 1) go(R.screen, [R.vars[0]], R.id); else go(R.screen, [R.vars[0], vk[(vk.indexOf(R.vars[0]) + 1) % vk.length]], R.id); return; }
  const el = e.target.closest('.pane'); if (!el) return;
  if (e.target.closest('input[type=checkbox], select, input:not([type=checkbox])') && !e.target.closest('[data-a]')) return;
  if (e.target.closest('.menu, .popover') && !e.target.closest('[data-a]')) return;
  const t = e.target.closest('[data-a]');
  if (!t) { if (el._p.menu && !e.target.closest('.menu, .popover')) { el._p.menu = null; paint(el); } return; }
  if (e.target.closest('input[type=checkbox]')) return;
  if (t.dataset.a === 'noop' && t.classList.contains('native')) return;
  const inner = e.target.closest('[data-a]:not(tr)');
  const use = t.tagName === 'TR' && inner && inner !== t ? inner : t;
  act(el, use.dataset.a, use.dataset.arg, use, e);
});
document.addEventListener('dblclick', (e) => { const t = e.target.closest('[data-dbl]'), el = e.target.closest('.pane'); if (t && el) act(el, t.dataset.dbl, t.dataset.arg, t, e); });
document.addEventListener('input', (e) => { const t = e.target.closest('[data-live]'), el = e.target.closest('.pane'); if (t && el) chg(el, t.dataset.live, t.dataset.arg, t); });
document.addEventListener('change', (e) => { const t = e.target.closest('[data-chg]'), el = e.target.closest('.pane'); if (t && el) chg(el, t.dataset.chg, t.dataset.arg, t); });
document.addEventListener('keydown', (e) => {
  const typing = /INPUT|SELECT|TEXTAREA/.test(document.activeElement.tagName);
  if (e.key === 'Enter' && typing && document.activeElement.dataset.chg) { document.activeElement.blur(); return; }
  if (e.key === 'Enter' && !typing && !e.metaKey && !e.ctrlKey && A.enter(panes)) { e.preventDefault(); return; }
  if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) { const b = document.querySelector('.ostack .dialog:last-child .dialog-foot .btn-primary'); if (b) { b.click(); e.preventDefault(); } return; }
  if ((e.metaKey || e.ctrlKey) && (e.key === 'z' || e.key === 'Z') && !typing && A5.canUndo()) { doUndo(panes[0]); e.preventDefault(); return; }
  if ((typing && e.key !== 'Escape') || e.metaKey || e.ctrlKey) return;
  if (typing) document.activeElement.blur();
  if (A4.keys4(e, panes)) { e.preventDefault(); return; }
  const R = parse(), vk = Object.keys(SCREENS[R.screen].vars);
  if (e.key === 'Escape') { panes.forEach((p) => { if (p._p.native) p._p.native = null; else if (p._p.menu) p._p.menu = null; else if (p._p.stack.length) A4.closeTop(p._p); paint(p); }); return; }
  if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') { const d = e.key === 'ArrowRight' ? 1 : -1; if (R.vars.length > 1) return; go(R.screen, [vk[(vk.indexOf(R.vars[0]) + d + vk.length) % vk.length]], R.id); e.preventDefault(); }
  if (e.key === '[' || e.key === ']') { const f = flat(), i = f.findIndex(([s]) => s === R.screen), ks = Object.keys(SCREENS), n = ks[(ks.indexOf(R.screen) + (e.key === ']' ? 1 : -1) + ks.length) % ks.length]; go(n, [Object.keys(SCREENS[n].vars)[0]]); }
  if (e.key === 'c' || e.key === 'C') document.getElementById('cmp')?.click();
});
window.addEventListener('hashchange', render);
if (!location.hash) location.hash = '#/home/alt3b'; else render();
