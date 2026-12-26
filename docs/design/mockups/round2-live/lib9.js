/* Iteration 9E: Library page, Settings (5 sections) and Activity. State lives at module level so it survives route changes
   (the pane state P is rebuilt on every route). Menus use 9A's shared menu, Activity filters use 9A's filter bar. */
import { LOCS, fsMeta } from './data.js';
import { shell, sm, esc, paint, folderPicker } from './app.js';
import { pfDefault } from './newproject9.js';
import { regAct, regChg } from './shared-core.js';
import { defineMenu, openMenu } from './shared-menu.js';
import { filterBar, fbMatch, fbOn } from './shared-filter.js';
import { libOf, projGuard } from './pick9.js';

const hlp = (text) => `<button class="btn btn-quiet btn-icon btn-sm help" data-a="s3help" data-arg="${esc(text)}" aria-label="Help">${sm('circle-help')}</button>`;
const plural = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;
const num = (n) => n.toLocaleString('en-GB');

/* ====================== module state ====================== */
const S = {
  def: '/Volumes/Astro-T7/Captures', retired: new Set(), scanning: new Map(), scanned: {}, names: {}, types: {}, edit: null,
  log: [], seq: 100,
  tpl: {}, sample: 'full',
  plan: { alt: 30, dark: 'Astronomical', min: 60, moon: { L: [120, 14], Ha: [60, 7], OIII: [110, 10], SII: [60, 7] } },
  lang: 'English (UK)', clock: '24 h',
  upd: { channel: 'Stable', auto: true, checked: 'Today 08:00', found: false },
};
const PLAN0 = JSON.parse(JSON.stringify(S.plan));

/* ====================== library info (invented) ====================== */
const INFO = {
  '/Volumes/Astro-T7/Captures': { vol: 'Astro-T7', kind: 'External SSD', size: 2000, free: 1228, files: 1284, n: 21, last: 'Today 12:31', dur: '42 s', warn: ['2 scan errors'], access: 'Read and write' },
  '/Volumes/Astro-T7/Calibration': { vol: 'Astro-T7', kind: 'External SSD', size: 2000, free: 1228, files: 612, n: 14, last: 'Today 12:31', dur: '18 s', warn: [], access: 'Read and write' },
  '/Volumes/Backup/2025': { vol: 'Backup', kind: 'Network share', size: 4000, free: 3100, files: 4210, n: 61, last: '3 Nov 2026', dur: '6 min', warn: ['Read-only'], access: 'Read only' },
};
const UNIT = { Captures: ['sessions', 'session'], Calibration: ['sets', 'set'] };
const gb = (n) => (n >= 1000 ? (n / 1000).toFixed(n % 1000 ? 1 : 0).replace(/\.0$/, '') + ' TB' : n + ' GB');
function info(l) {
  const base = INFO[l.path];
  if (base) return base;
  const m = fsMeta(l.path) || {};
  return { vol: m.vol || '–', kind: m.vol === 'Macintosh HD' ? 'Internal' : 'External drive', size: 1000, free: parseFloat(m.free || '500') * (/TB/.test(m.free || '') ? 1000 : 1), files: m.files || 0, n: Math.round((m.fits || 0) / 12), last: 'Not scanned', dur: '', warn: m.writable === false ? ['Read-only'] : [], access: m.writable === false ? 'Read only' : 'Read and write' };
}
const roleOf = (l) => S.types[l.path] || l.role;
const nameOf = (l) => S.names[l.path] || l.name;
const lastOf = (l) => S.scanned[l.path] || info(l).last;
function statusOf(l) {
  if (l.online === false) return ['warn', 'Offline', 'warning'];
  if (S.scanning.has(l.path)) return ['act', 'Scanning', 'refresh'];
  if (S.retired.has(l.path)) return ['quiet', 'Retired', 'archive'];
  return ['', 'Online', 'ok'];
}

/* ====================== activity log ====================== */
const KINDS = { Import: 'import', Scan: 'refresh', Stack: 'calibration', Archive: 'archive', Change: 'sliders' };
const A = (id, when, day, kind, what, detail, res, o = {}) => ({ id, when, day, kind, what, detail, res, ...o });
const FIX = [
  A(1, '12:40', 'Today', 'Scan', 'Captures', 'Reading headers', 'Running', { folder: 'Captures', pct: 62 }),
  A(2, '12:31', 'Today', 'Scan', 'Captures', '1,284 files · 3 new sessions · 2 errors', 'Done', { folder: 'Captures' }),
  A(3, '12:29', 'Today', 'Import', '52 files from Dwarf 3', 'To Captures · copied', 'Done', { folder: 'Captures', target: 'NGC 6334', undo: true }),
  A(4, '11:58', 'Today', 'Stack', 'Master flat · Ha', '12 sets · ASI2600MM', 'Done', { folder: 'Calibration' }),
  A(5, '11:40', 'Today', 'Change', 'Target set to M 1', '3 sessions', 'Done', { target: 'M 1', undo: true }),
  A(6, '11:02', 'Today', 'Scan', 'Archive 2025', 'Read-only volume', 'Failed', { folder: 'Archive 2025' }),
  A(7, '22:14', 'Yesterday', 'Import', '118 files from ASIAIR', 'To Captures · moved', 'Done', { folder: 'Captures', target: 'M 1', project: 'Crab LRGB', undo: true }),
  A(8, '21:50', 'Yesterday', 'Change', 'Added to Crab LRGB', '5 sessions', 'Done', { project: 'Crab LRGB', target: 'M 1', undo: true }),
  A(9, '20:12', 'Yesterday', 'Stack', 'Master dark · 300 s', '20 frames', 'Done', { folder: 'Calibration' }),
  A(10, '19:03', 'Yesterday', 'Archive', 'Crab LRGB 2024', '61 files to Archive 2025', 'Done', { project: 'Crab LRGB', folder: 'Archive 2025', target: 'M 1' }),
  A(11, '18:02', 'Yesterday', 'Scan', 'Calibration', '612 files', 'Done', { folder: 'Calibration' }),
  A(12, '20:41', '20 Dec', 'Change', 'Retired NGC 7000 · L', '1 session', 'Done', { target: 'NGC 7000', undo: true }),
  A(13, '20:12', '20 Dec', 'Import', '34 files from Dwarf 3', 'Destination full', 'Failed', { folder: 'Captures' }),
  A(14, '19:20', '19 Dec', 'Change', 'Library folder added', 'Archive 2025 · Captures', 'Done', { folder: 'Archive 2025', undo: true }),
  A(15, '18:55', '19 Dec', 'Stack', 'Master flat · SII', 'No flats for 8 Dec', 'Failed', { target: 'NGC 7293' }),
  A(16, '10:31', '18 Dec', 'Change', 'Naming template changed', 'Light', 'Done', { undo: true }),
];
S.log = FIX.map((x) => ({ ...x }));
function logAdd(e) { S.log.unshift({ id: ++S.seq, when: '13:' + String(10 + (S.seq % 40)).padStart(2, '0'), day: 'Today', res: 'Done', ...e }); }

const RES = { Done: ['', 'check'], Failed: ['danger', 'x'], Running: ['act', 'refresh'], Undone: ['quiet', 'undo'] };
const fval = (k) => () => [...new Set(S.log.map((e) => e[k]).filter(Boolean))];
const SPEC = {
  placeholder: 'Search or filter',
  text: (e) => `${e.kind} ${e.what} ${e.detail} ${e.res}`,
  fields: {
    kind: { label: 'Kind', ops: ['is', 'is not'], vals: () => Object.keys(KINDS), get: (e) => e.kind },
    result: { label: 'Result', ops: ['is', 'is not'], vals: () => ['Done', 'Failed', 'Running', 'Undone'], get: (e) => e.res },
    folder: { label: 'Folder', ops: ['is', 'is not'], vals: fval('folder'), get: (e) => e.folder },
    project: { label: 'Project', ops: ['is', 'is not'], vals: fval('project'), get: (e) => e.project },
    target: { label: 'Target', ops: ['is', 'is not'], vals: fval('target'), get: (e) => e.target },
  },
};
const CAP = 12;
export function activity(P) {
  const rows = S.log.filter((e) => fbMatch(P, 'activity', SPEC, e));
  const e9 = (P.e9 ||= {});
  const shown = e9.all ? rows : rows.slice(0, CAP);
  let day = '';
  const body = shown.map((e) => {
    const head = e.day !== day ? `<tr class="group"><td colspan="5"><span class="t-strong">${esc(e.day)}</span></td></tr>` : '';
    day = e.day;
    const [cls, ico] = RES[e.res], run = e.res === 'Running';
    return `${head}<tr><td class="t-data" style="width:64px">${esc(e.when)}</td><td style="width:100px"><span class="row-flex" style="gap:6px">${sm(KINDS[e.kind])}${e.kind}</span></td><td><div class="trunc t-strong">${esc(e.what)}</div><div class="t-meta trunc">${esc(e.detail)}${e.target || e.project || e.folder ? ' ' + [e.folder, e.project, e.target].filter(Boolean).map((x) => `<span class="tag">${esc(x)}</span>`).join(' ') : ''}</div></td>
    <td style="width:130px"><span class="status ${cls ? 'status-' + cls : ''}">${sm(ico)}${e.res}${run ? ` ${e.pct} %` : ''}</span></td><td style="width:90px;text-align:right">${e.undo && e.res === 'Done' ? `<button class="btn btn-sm" data-a="e9undo" data-arg="${e.id}">${sm('undo')}Undo</button>` : ''}</td></tr>`;
  }).join('');
  const more = rows.length > CAP && !e9.all ? `<div class="row-flex" style="justify-content:center;padding:8px"><button class="btn btn-sm btn-quiet" data-a="e9more">Show ${rows.length - CAP} more</button></div>` : '';
  const bar = filterBar(P, 'activity', SPEC, { right: `<span class="t-meta">${plural(rows.length, 'entry').replace('entrys', 'entries')}</span>` });
  const table = rows.length ? `<div class="table-wrap"><table class="tbl dense"><thead><tr><th>Time</th><th>Kind</th><th>What</th><th>Result</th><th></th></tr></thead><tbody>${body}</tbody></table></div>${more}` : `<div class="empty">${sm('search')}No entries</div>`;
  return shell(P, 'a', 'Activity', '', `<div class="s3wrap act9">${bar}${table}</div>`);
}
fbOn('activity', (P) => { (P.e9 ||= {}).all = false; });
regAct('e9more', ({ P }) => { (P.e9 ||= {}).all = true; return true; });
regAct('e9undo', ({ P, arg, toast, el }) => {
  const e = S.log.find((x) => x.id === +arg); if (!e || e.res !== 'Done') return false;
  e.res = 'Undone'; if (e.onUndo) e.onUndo(P); toast(el, `Undone: ${e.what}`); return true;
});

/* ====================== Library page ====================== */
defineMenu('libfolder', {
  title: (c) => esc(nameOf(locOf(c.P, c.ids[0]))),
  items: [
    { id: 'scan', label: 'Scan now', icon: 'refresh', dis: (c) => (S.scanning.has(c.ids[0]) ? 'A scan is running' : locOf(c.P, c.ids[0]).online === false ? 'Offline' : false), run: (c) => scan(c.el, c.P, c.ids[0]) },
    { id: 'open', label: 'Show in file manager', icon: 'external', dis: (c) => (locOf(c.P, c.ids[0]).online === false ? 'Offline' : false), run: (c) => c.toast(c.el, 'Opened in file manager') },
    { id: 'rename', label: 'Rename…', icon: 'sliders', run: (c) => { (c.P.e9 ||= {}).edit = c.ids[0]; } },
    { id: 'def', label: 'Make default archive', icon: 'archive', sep: true, hide: (c) => roleOf(locOf(c.P, c.ids[0])) !== 'Captures', dis: (c) => (S.def === c.ids[0] ? 'Already the default' : S.retired.has(c.ids[0]) ? 'Retired' : info(locOf(c.P, c.ids[0])).access === 'Read only' ? 'Read-only' : false), run: (c) => { const old = S.def; S.def = c.ids[0]; logAdd({ kind: 'Change', what: 'Default archive set', detail: nameOf(locOf(c.P, c.ids[0])), folder: nameOf(locOf(c.P, c.ids[0])), undo: true, onUndo: () => { S.def = old; } }); c.toast(c.el, 'Default archive set'); } },
    { id: 'retire', label: (c) => (S.retired.has(c.ids[0]) ? 'Restore' : 'Retire'), icon: 'archive', run: (c) => { const p = c.ids[0], was = S.retired.has(p), l = locOf(c.P, p); was ? S.retired.delete(p) : S.retired.add(p); logAdd({ kind: 'Change', what: was ? 'Library folder restored' : 'Library folder retired', detail: nameOf(l), folder: nameOf(l), undo: true, onUndo: () => { was ? S.retired.add(p) : S.retired.delete(p); } }); c.toast(c.el, was ? 'Restored' : 'Retired'); } },
    { id: 'remove', label: 'Remove from library…', icon: 'x', danger: true, sep: true, dis: (c) => (S.def === c.ids[0] ? 'This is the default archive' : false), run: (c) => remove(c) },
  ],
});
const locOf = (P, path) => P.locs.find((l) => l.path === path) || { path, name: path, role: 'Captures' };
function scan(el, P, path) {
  const l = locOf(P, path); S.scanning.set(path, 0);
  setTimeout(() => { S.scanning.delete(path); S.scanned[path] = 'Today 13:' + String(10 + (S.seq % 40)).padStart(2, '0'); logAdd({ kind: 'Scan', what: nameOf(l), detail: `${num(info(l).files)} files · no changes`, folder: nameOf(l) }); paint(el); }, 1800);
}
function remove(c) {
  const { P } = c, p = c.ids[0], i = P.locs.findIndex((l) => l.path === p), l = P.locs[i];
  P.locs.splice(i, 1);
  logAdd({ kind: 'Change', what: 'Library folder removed', detail: `${nameOf(l)}. Files stay on disk`, folder: nameOf(l), undo: true, onUndo: (P2) => { if (!P2.locs.some((x) => x.path === p)) P2.locs.splice(Math.min(i, P2.locs.length), 0, l); } });
  c.toast(c.el, 'Removed from library');
}
const fact = (k, v) => `<div class="lf"><span class="k">${k}</span><span class="v">${v}</span></div>`;
function libCard(P, l) {
  const I = info(l), role = roleOf(l), [cls, st, sico] = statusOf(l), u = I.unit ? [I.unit.toLowerCase()] : UNIT[role] || UNIT.Captures;
  const used = Math.max(2, Math.min(100, 100 - (I.free / I.size) * 100)), low = I.free / I.size < 0.1 || I.free < 50;
  const warns = [...I.warn.filter((w) => !(w === 'Read-only' && I.access === 'Read only' && false)), ...(l.online === false ? ['Not mounted'] : [])];
  const e9 = P.e9 || {};
  const nm = e9.edit === l.path ? `<input class="input lf-edit" data-chg="e9name" data-arg="${esc(l.path)}" value="${esc(nameOf(l))}" aria-label="Name" autofocus>` : `<h3 class="trunc">${esc(nameOf(l))}</h3>`;
  const sc = S.scanning.has(l.path);
  return `<article class="lib-card${S.retired.has(l.path) ? ' retired' : ''}" data-path="${esc(l.path)}"><header><span class="tile">${sm(role === 'Captures' ? 'telescope' : role === 'Calibration' ? 'calibration' : 'images')}</span>${nm}<span class="status ${cls ? 'status-' + cls : ''}">${sm(sico)}${st}</span>${S.def === l.path ? `<span class="tag" data-tip="Archive steps offer this folder first">${sm('archive')}Default archive</span>` : ''}<span class="sp"></span><button class="btn btn-sm" data-a="e9scan" data-arg="${esc(l.path)}" ${sc || l.online === false ? 'aria-disabled="true"' : ''}>${sm('refresh')}Scan now</button><button class="btn btn-quiet btn-icon btn-sm" data-a="e9lm" data-arg="${esc(l.path)}" aria-label="Folder menu">${sm('more')}</button></header>
  <div class="lf-path t-data trunc" title="${esc(l.path)}">${esc(l.path)}</div>
  <div class="lf-grid">${fact('Volume', `${esc(I.vol)} <span class="t-3">· ${I.kind}</span>`)}${fact('Free', `<span class="lf-bar${low ? ' low' : ''}" aria-hidden="true"><i style="width:${used}%"></i></span>${gb(I.free)} <span class="t-3">of ${gb(I.size)}</span>`)}${fact('Files', num(I.files))}${fact(u[0][0].toUpperCase() + u[0].slice(1), num(I.n))}${fact('Last scan', sc ? `<span class="status status-act">${sm('refresh')}Running</span>` : `${esc(lastOf(l))}${I.dur && !S.scanned[l.path] ? ` <span class="t-3">· ${I.dur}</span>` : ''}`)}${fact('Access', I.access)}</div>
  ${warns.length ? `<div class="lf-warn">${warns.map((w) => `<span class="status status-warn">${sm('warning')}${esc(w)}${w === 'Low space' ? ` · ${gb(I.free)} free` : ''}</span>`).join('')}</div>` : ''}</article>`;
}
export function library(P) {
  const groups = ['Captures', 'Calibration'];
  const all = P.locs, tot = all.reduce((a, l) => a + info(l).files, 0), nWarn = all.filter((l) => info(l).warn.length || l.online === false).length;
  const sec = (r) => {
    const ls = all.filter((l) => roleOf(l) === r);
    return `<section class="section"><div class="section-head"><h2>${r}</h2><span class="t-meta">${ls.length}</span>${r === 'Calibration' ? hlp('Darks, flats, bias and masters. Calibration frames from Import go here.') : hlp('Light frames. Import and Archive write here.')}</div>${ls.length ? `<div class="lib-list">${ls.map((l) => libCard(P, l)).join('')}</div>` : `<button class="lib-empty" data-a="opendlg" data-arg="location">${sm('folder-plus')}Add a ${r} folder<span class="tag">${r === 'Captures' ? 'Required' : 'Optional'}</span></button>`}</section>`;
  };
  const head = `<div class="row-flex lib-head"><span class="kw"><span class="ok">${sm('folder')}${plural(all.length, 'folder')}</span><span class="ok">${sm('files')}${num(tot)} files</span>${nWarn ? `<span class="no">${sm('warning')}${plural(nWarn, 'warning')}</span>` : ''}</span><span class="sp"></span><button class="btn btn-sm" data-a="e9scanall">${sm('refresh')}Scan all</button><button class="btn btn-sm btn-primary" data-a="opendlg" data-arg="location">${sm('folder-plus')}Add library folder…</button></div>`;
  return shell(P, 'library', 'Library', '', `<div class="page lib9">${head}${groups.map(sec).join('')}</div>`);
}
regAct('e9lm', ({ el, P, arg, t }) => openMenu(el, P, 'libfolder', [arg], t));
regAct('e9scan', ({ el, P, arg, t }) => { if (t.getAttribute('aria-disabled') === 'true') return false; scan(el, P, arg); return true; });
regAct('e9scanall', ({ el, P, toast }) => { P.locs.filter((l) => l.online !== false && !S.scanning.has(l.path)).forEach((l) => scan(el, P, l.path)); toast(el, 'Scanning all folders'); return true; });
regChg('e9name', ({ P, arg, t }) => { const v = t.value.trim(); if (v) S.names[arg] = v; return false; });
document.addEventListener('keydown', (e) => { const i = e.target.closest && e.target.closest('.lf-edit'); if (!i || !['Enter', 'Escape'].includes(e.key)) return; const el = i.closest('.pane'); if (e.key === 'Enter') { const v = i.value.trim(), p = el._p.e9.edit, l = locOf(el._p, p); if (v && v !== l.name) { logAdd({ kind: 'Change', what: 'Library folder renamed', detail: `${l.name} to ${v}`, folder: v }); S.names[p] = v; } } el._p.e9.edit = null; paint(el); }, true);

/* ====================== Settings ====================== */
import * as M12 from './moon12.js'; /* 12 */
const SECTIONS = { library: ['Library folders', 'folder'], naming: ['Naming', 'files'], planning: ['Planning', 'targets'], sites: ['Sites', 'map'], moon: ['Moon', 'moon'], equipment: ['Equipment', 'telescope'], appearance: ['Appearance', 'sun'], updates: ['Updates', 'refresh'] };
const TOKENS = [['target', 'M31'], ['filter', 'Ha'], ['date', '2026-10-04'], ['frame_type', 'light'], ['camera', 'ASI2600MM'], ['exposure', '300s'], ['gain', '100'], ['binning', '1x1'], ['set_temp', '-10']];
const TPL0 = { Light: '{target}/{filter}/{date}/light/', Flat: 'flats/{filter}/{date}/', Dark: 'darks/{exposure}/', Bias: 'bias/', 'Master flat': 'masters/flats/{filter}/', 'Master dark': 'masters/darks/{exposure}/', 'Master bias': 'masters/bias/' };
function resolve(tpl, sample) {
  const bad = [...tpl.matchAll(/\{([a-z_]*)\}/g)].map((m) => m[1]).find((k) => !TOKENS.some((t) => t[0] === k));
  if (bad !== undefined) return { err: `Unknown token {${bad}}` };
  if (/\.\./.test(tpl)) return { err: 'Contains ..' };
  const out = tpl.split('/').map((seg) => {
    TOKENS.forEach(([k, v]) => {
      const miss = sample === 'nofilter' && k === 'filter', tk = `{${k}}`;
      if (!seg.includes(tk)) return;
      seg = miss ? (new RegExp(`[-_ ]?\\{${k}\\}`).test(seg) ? seg.replace(new RegExp(`[-_ ]?\\{${k}\\}`), '') : seg.replace(new RegExp(`\\{${k}\\}[-_ ]?`), '')) : seg.split(tk).join(v);
    });
    return seg.trim();
  }).filter(Boolean);
  return { path: out.join('/') + (tpl.endsWith('/') ? '/' : '') };
}
const field = (label, inner, help) => `<div class="set-row"><span class="field-label">${label}${help ? hlp(help) : ''}</span><div>${inner}</div></div>`;
const seg = (act, cur, opts) => `<div class="seg seg-sm" role="group">${opts.map((o) => `<button data-a="${act}" data-arg="${esc(o)}" aria-pressed="${cur === o}">${esc(o)}</button>`).join('')}</div>`;

function setLibrary(P) {
  const d = pfDefault(P);
  const rows = P.locs.map((l) => { const [cls, st, ico] = statusOf(l); return `<tr><td>${esc(nameOf(l))}</td><td><select class="input" data-chg="e9type" data-arg="${esc(l.path)}" aria-label="Type of ${esc(nameOf(l))}">${['Captures', 'Calibration'].map((r) => `<option ${roleOf(l) === r ? 'selected' : ''}>${r}</option>`).join('')}</select></td><td class="t-data trunc" title="${esc(l.path)}">${esc(l.path)}</td><td><span class="status ${cls ? 'status-' + cls : ''}">${sm(ico)}${st}</span></td></tr>`; }).join('');
  return `<div class="section-head"><h2>Library folders</h2>${hlp('Captures: lights, Import and Archive destination. Calibration: darks, flats, bias, masters. Project folders are not library folders.')}<span class="sp"></span><a class="btn btn-sm" href="#/library/folders">${sm('folder')}Open Library</a><button class="btn btn-sm btn-primary" data-a="opendlg" data-arg="location">${sm('folder-plus')}Add library folder…</button></div>
  <table class="tbl dense set-tbl"><thead><tr><th style="width:150px">Name</th><th style="width:140px">Type</th><th>Folder</th><th style="width:100px">Status</th></tr></thead><tbody>${rows}</tbody></table>
  <div class="section-head" style="margin-top:20px"><h2>Project folder default</h2>${hlp('Any folder outside your library. New Project starts here. It follows the last folder you used and clears when its drive is not connected.')}<span class="sp"></span>${d.path ? `<button class="btn btn-sm btn-quiet" data-a="e9pfclear">Clear</button>` : ''}</div>
  <div class="set-pf">${folderPicker(P, 'pfdef', { label: 'Folder', check: projGuard(P), hint: d.path ? '' : d.reset ? sm('info') + 'Cleared, drive not connected' : 'None, New Project asks' })}</div>`;
}
regAct('e9pfclear', ({ P }) => { P.fp.pfdef = { path: '' }; return true; });
function setNaming(P) {
  const rows = Object.entries(TPL0).map(([k, d]) => {
    const v = S.tpl[k] ?? d, r = resolve(v, S.sample), over = v !== d;
    return `<tr><td>${k}</td><td><div class="field${r.err ? ' is-invalid' : ''}"><input class="input t-data" data-live="e9tpl" data-arg="${k}" value="${esc(v)}" aria-label="${k} template" spellcheck="false"></div></td><td class="t-data trunc" title="${esc(r.path || '')}">${r.err ? `<span class="status status-danger">${sm('alert')}${esc(r.err)}</span>` : esc(r.path || '(empty)')}</td><td>${over ? `<button class="btn btn-quiet btn-icon btn-sm" data-a="e9tplrst" data-arg="${k}" aria-label="Reset ${k}" data-tip="Reset">${sm('undo')}</button>` : ''}</td></tr>`;
  }).join('');
  return `<div class="section-head"><h2>Naming</h2>${hlp('Import and Archive build the destination path from these templates. A token with no value is left out with one separator.')}<span class="sp"></span>${seg('e9sample', S.sample === 'full' ? 'Full sample' : 'No filter', ['Full sample', 'No filter'])}<button class="btn btn-sm" data-a="e9tplall">Restore defaults</button></div>
  <table class="tbl dense set-tbl"><thead><tr><th style="width:110px">Type</th><th style="width:46%">Template</th><th>Preview</th><th style="width:36px"></th></tr></thead><tbody>${rows}</tbody></table>
  <div class="section-head" style="margin-top:16px"><h2>Tokens</h2></div><div class="tokens9">${TOKENS.map(([k, v]) => `<span class="tag t-data" data-tip="${esc(v)}">{${k}}<i>${esc(v)}</i></span>`).join('')}</div>`;
}
function setPlanning() {
  const p = S.plan, d = PLAN0, rst = (k) => (JSON.stringify(p[k]) !== JSON.stringify(d[k]) ? `<button class="btn btn-quiet btn-icon btn-sm" data-a="e9plrst" data-arg="${k}" aria-label="Reset" data-tip="Reset">${sm('undo')}</button>` : '');
  const nin = (k, v, sfx, w = 70) => `<label class="input" style="width:${w}px"><input type="number" data-chg="e9pl" data-arg="${k}" value="${v}" aria-label="${k}"><span class="t-3">${sfx}</span></label>`;
  return `<div class="section-head"><h2>Planning</h2>${hlp('Defaults for every Project. A Project can override each field.')}<span class="sp"></span><button class="btn btn-sm" data-a="e9plall">Restore defaults</button></div>
  ${field('Min altitude', nin('alt', p.alt, '°') + rst('alt'))}${field('Darkness', seg('e9dark', p.dark, ['Civil', 'Nautical', 'Astronomical']) + rst('dark'), 'Sun below 6°, 12° or 18°.')}${field('Min time', nin('min', p.min, 'min', 90) + rst('min'))}
  <div class="section-head" style="margin-top:12px"><h2>Moon</h2></div>${field('Moon', `<span>The Moon cost, its limits and any per-band curve are in</span> <a class="mp-link" href="#/settings/moon">Settings › Moon</a>`)}`;
}
function setAppearance() {
  const dark = document.documentElement.dataset.theme === 'dark' || localStorage.getItem('pv-theme') === 'dark';
  return `<div class="section-head"><h2>Appearance</h2></div>${field('Theme', seg('e9theme', dark ? 'Dark' : 'Light', ['Light', 'Dark']))}${field('Language', `<select class="input" data-chg="e9lang" aria-label="Language" style="width:220px">${['English (UK)', 'Português (Brasil)'].map((l) => `<option ${S.lang === l ? 'selected' : ''}>${l}</option>`).join('')}</select>`)}${field('Time', seg('e9clock', S.clock, ['24 h', '12 h']))}${field('Single-key shortcuts', `<label class="switch-row"><input type="checkbox" class="switch" data-chg="m12keys" aria-label="Single-key shortcuts" ${localStorage.getItem('pv-single-keys') === 'off' ? '' : 'checked'}><span>${localStorage.getItem('pv-single-keys') === 'off' ? 'Off' : 'On'}</span></label><span class="t-meta">Includes the go-to sequence, Ctrl+G then a letter.</span>`)}`;
}
function setUpdates() {
  const u = S.upd;
  return `<div class="section-head"><h2>Updates</h2></div>${field('Version', `<span class="t-data">PlateVault 0.31.2</span> ${u.found ? `<span class="status status-act">${sm('arrow')}0.32.0 available</span>` : `<span class="status">${sm('check')}Up to date</span>`}`)}${field('Channel', seg('e9chan', u.channel, ['Stable', 'Beta']))}${field('Check automatically', `<label class="switch-row"><input type="checkbox" class="switch" data-chg="e9auto" ${u.auto ? 'checked' : ''} aria-label="Check automatically"></label>`)}${field('Last checked', `${esc(u.checked)} <button class="btn btn-sm" data-a="e9check">${sm('refresh')}Check now</button>${u.found ? ` <button class="btn btn-sm btn-primary" data-a="e9install">${sm('arrow')}Install and restart</button>` : ''}`)}`;
}
export function settings(P) {
  const key = M12.sectionOf(P.v) || P.v, sec = SECTIONS[key] ? key : 'library';
  const nav = `<nav class="set-nav" aria-label="Settings sections">${Object.entries(SECTIONS).map(([k, [l, i]]) => `<a class="nav-item" href="#/settings/${k}" ${k === sec ? 'aria-current="page"' : ''}>${sm(i)}${l}</a>`).join('')}</nav>`;
  const page = { library: setLibrary, naming: setNaming, planning: setPlanning, sites: M12.settingsSites, moon: M12.settingsMoon, equipment: M12.settingsEquipment, appearance: setAppearance, updates: setUpdates }[sec](P);
  return shell(P, 'settings', 'Settings', '', `<div class="set9">${nav}<div class="set-body">${page}</div></div>`);
}
regChg('e9type', ({ P, arg, t }) => { const l = locOf(P, arg), old = roleOf(l); S.types[arg] = t.value; l.role = t.value; logAdd({ kind: 'Change', what: 'Library folder type changed', detail: `${nameOf(l)}: ${old} to ${t.value}`, folder: nameOf(l), undo: true, onUndo: (P2) => { S.types[arg] = old; const x = P2.locs.find((q) => q.path === arg); if (x) x.role = old; } }); return true; });
regChg('e9tpl', ({ el, arg, t }) => { S.tpl[arg] = t.value; setTimeout(() => { const i = el.querySelector(`[data-arg="${arg}"][data-live=e9tpl]`); if (i) { i.focus(); i.setSelectionRange(i.value.length, i.value.length); } }, 0); return true; });
regAct('e9tplrst', ({ arg }) => { delete S.tpl[arg]; return true; });
regAct('e9tplall', () => { S.tpl = {}; return true; });
regAct('e9sample', ({ arg }) => { S.sample = arg === 'No filter' ? 'nofilter' : 'full'; return true; });
regChg('e9pl', ({ arg, t }) => {
  const v = Math.max(0, Math.min(arg === 'alt' ? 90 : 999, Number(t.value) || 0));
  if (arg.startsWith('moon:')) { const [, b, i] = arg.split(':'); S.plan.moon[b][+i] = v; } else S.plan[arg] = v;
  return true;
});
regAct('e9dark', ({ arg }) => { S.plan.dark = arg; return true; });
regAct('e9plrst', ({ arg }) => { S.plan[arg] = JSON.parse(JSON.stringify(PLAN0[arg])); return true; });
regAct('e9plall', () => { S.plan = JSON.parse(JSON.stringify(PLAN0)); return true; });
regAct('e9theme', ({ arg }) => { const b = document.querySelector(`[data-theme="${arg.toLowerCase()}"]`); if (b) b.click(); else { localStorage.setItem('pv-theme', arg.toLowerCase()); } return true; });
regChg('e9lang', ({ t }) => { S.lang = t.value; return true; });
regAct('e9clock', ({ arg }) => { S.clock = arg; return true; });
regAct('e9chan', ({ arg }) => { S.upd.channel = arg; S.upd.found = false; return true; });
regChg('e9auto', ({ t }) => { S.upd.auto = t.checked; return true; });
regAct('e9check', ({ el, toast }) => { S.upd.checked = 'Just now'; S.upd.found = S.upd.channel === 'Beta'; toast(el, S.upd.found ? 'Update available' : 'Up to date'); return true; });
regAct('e9install', ({ el, toast }) => { S.upd.found = false; toast(el, 'Installing…'); return true; });
export { libOf };
