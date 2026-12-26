/* Iteration 3A: Sessions (functional), Import, New project, Save rig, Filter definitions, Project helpers.
   Owned by worker 3A. State lives in module-level objects, so it persists across routes until the page reloads. */
import { FILTERS, RIGS, TARGETS, SESSIONS, LOCS, mins, fmtMin, fsMeta } from './data.js';
import { sm, esc, fl, ball, btn, tname, evi, evLegendBtn, kw, cal3, shell, legend, folderPicker, evVerdict, paint } from './app.js';
import { tgtOptions, comboAttrs, favIds, twarn } from './tgtbox.js';
import { pushOv, popOv, lastBack, frame, skeleton } from './screens4a.js';
import { defineMenu, hotkeysFor, keysHelpBtn, kbd } from './shared-menu.js';
import { targetPanel, tsOn, tsClear } from './shared-target.js';
import { filterBar, fbMatch, fbClear } from './shared-filter.js';
import { refocus } from './shared-core.js';
import { previewPane, PREV_MIN } from './frames10.js';

/* ================= shared state ================= */
export const PROJECTS = ['Crab LRGB', 'North America mosaic', 'NGC 6334 Dwarf'];
/* A session needs a confirmed Target before it can be in a Project (PRJ-FR-09, LIB-FR-20), so the ones already in Crab LRGB are confirmed. */
SESSIONS.forEach((s) => { if (s.proj) { s.pn = 'Crab LRGB'; s.conf = true; } else if (s.t === 'n7000') s.pn = 'North America mosaic'; });
export const ST = { saved: new Set(['c', 'h']), seq: 100 };
const ALL4 = { p: 1, f: 1, s: 1, o: 1 };
const CAT = [
  { id: 'm31', name: 'M 31', long: 'Andromeda Galaxy' }, { id: 'm42', name: 'M 42', long: 'Orion Nebula' }, { id: 'm45', name: 'M 45', long: 'Pleiades' },
  { id: 'm51', name: 'M 51', long: 'Whirlpool Galaxy' }, { id: 'n1499', name: 'NGC 1499', long: 'California Nebula' }, { id: 'n2244', name: 'NGC 2244', long: 'Rosette Nebula' },
  { id: 'ic434', name: 'IC 434', long: 'Horsehead Nebula' }, { id: 'ic1396', name: 'IC 1396', long: 'Elephant’s Trunk Nebula' }, { id: 'n6992', name: 'NGC 6992', long: 'Veil Nebula' },
  { id: 'ic5070', name: 'IC 5070', long: 'Pelican Nebula' }, { id: 'c14', name: 'C 14', long: 'Double Cluster' }, { id: 'n6357', name: 'NGC 6357', long: 'War and Peace Nebula' },
];
const norm = (x) => String(x).toLowerCase().replace(/[^a-z0-9]/g, '');
export function tsearch(q) {
  const n = norm(q), fav = favIds();
  const all = [...Object.values(TARGETS).map((t) => ({ ...t, lib: true })), ...CAT.filter((c) => !TARGETS[c.id]).map((c) => ({ ...c, lib: false }))];
  /* empty search: library Targets plus the favourites (favourites and recent are ranked first by tgtOptions) */
  return n ? all.filter((t) => norm(t.name + t.long).includes(n)) : all.filter((t) => t.lib || fav.includes(t.id));
}
export function ensureTarget(id) {
  if (!TARGETS[id]) { const c = CAT.find((x) => x.id === id); if (c) TARGETS[id] = { id: c.id, name: c.name, long: c.long }; }
  return id;
}
export const help = (text) => `<button class="btn btn-quiet btn-icon btn-sm help" data-a="s3help" data-arg="${esc(text)}" aria-label="Help">${sm('circle-help')}</button>`;
const cnt = (icon, n, label, cls = '') => `<span class="cn3a ${cls}">${sm(icon)}<b>${n}</b> ${label}</span>`;
const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + 's'}`;
const isNew = (s) => s.night === '14 Dec 2026' || s.night === '15 Dec 2026' || s.t === 'n6334';
export const newRows = () => SESSIONS.filter(isNew);

/* ================= Target state of a session ================= */
/* Needs a Target = no confirmed Target (LIB-FR-17, D-W124): the pointing agrees and nothing disagrees means the Target is associated and counts as
   confirmed, so a 4 of 4 session can never need one. Disagreeing evidence, or a folder name alone, leaves it unconfirmed until the user confirms or sets it. */
const mism = (s) => Object.values(s.ev).includes(-1) || s.src === 'folder';
export const needsTarget = (s) => s.state === 'review' && !s.conf && !s.manual && mism(s);
const needs = (P, s) => needsTarget(s);
const tstate = (P, s) => (s.state === 'stack' ? 'stack' : needs(P, s) ? 'needs' : s.conf || s.manual ? 'conf' : 'auto');
/* where the Target came from: manual (the user set or confirmed it), folder (folder name only), header (OBJECT header, pointing not solved), auto (pointing agrees) */
export const tsrc = (s) => (s.manual || s.conf ? ['user', 'Set by you'] : s.src === 'folder' ? ['folder', 'From the folder name'] : s.ev.p === 1 ? ['sparkles', 'Automatic: pointing agrees'] : ['tag', 'From the OBJECT header']);
export const whyNeeds = (s) => { const n = { p: 'Pointing', f: 'Field', s: 'Plate solve', o: 'Object name' }; const bad = Object.keys(n).filter((k) => s.ev[k] === -1).map((k) => n[k]); return s.src === 'folder' ? 'Folder name only, no pointing' : bad.length ? bad.join(', ') + ' disagree' + (bad.length === 1 ? 's' : '') : 'No evidence'; };
const hasCalGap = (s) => s.cal.includes('no');
const VIEWS = {
  All: (P, s) => true,
  'Needs a Target': (P, s) => needs(P, s),
  'To calibrate': (P, s) => !s.rej && hasCalGap(s),
  Ready: (P, s) => !s.rej && s.state !== 'stack' && !needs(P, s) && !hasCalGap(s) && !s.pn,
  'In a project': (P, s) => !!s.pn,
  Bad: (P, s) => s.q === 'bad',
};
/* Retired sessions stay out of every view unless Show retired is on; Filter chips switch whole filters off. */
const visible = (P, s) => (P.showRet || !s.ret) && !(P.ffOff && P.ffOff.has(s.f));
export function setTarget(ids, tid) {
  ensureTarget(tid);
  SESSIONS.filter((s) => ids.includes(s.id)).forEach((s) => { s.t = tid; s.ev = { ...ALL4 }; delete s.src; s.manual = true; s.conf = true; s.unconf = false; });
}
const rigName = (s, P) => RIGS[s.rig];
const q4 = (s) => (s.ret ? `<span class="row-flex" style="gap:6px"><span class="status status-quiet">${sm('archive')}Retired</span><button class="btn btn-sm" data-a="s3restore" data-arg="${s.id}">${sm('undo')}Restore</button></span>` : s.q === 'good' ? `<span class="status" data-tip="Marked good">${sm('check')}Good</span>` : s.q === 'bad' ? `<span class="status status-warn" data-tip="Marked bad: its frames do not count toward goals">${sm('x')}Bad</span>` : '<span class="t-3" data-tip="Not reviewed">' + sm('minus') + '</span>');

/* ================= Sessions page ================= */
function rowHtml(P, s, ind) {
  P.vis.push(s.id);
  const ts = tstate(P, s), sel = P.sel.has(s.id);
  const [sic, stip] = tsrc(s);
  const tcell = ts === 'stack' ? '<span class="t-3">Stacked output</span>' : `<span class="tcell"><button class="tlink" data-a="s3menu" data-arg="${s.id}:target" data-tip="Set Target">${esc(tname(s.t))}${s.fr ? ` <span class="t-3">· ${esc(s.fr)}</span>` : ''}</button><span class="src-ico${ts === 'needs' ? ' warn' : ''}" role="img" aria-label="${ts === 'needs' ? 'Needs a Target: ' + esc(whyNeeds(s)) : esc(stip)}" data-tip="${ts === 'needs' ? 'Needs a Target: ' + esc(whyNeeds(s)) : esc(stip)}">${sm(ts === 'needs' ? 'warning' : sic)}</span></span>`;
  const rg = ST.saved.has(s.rig) ? '' : `<span data-tip="Not a saved rig">${sm('warning')}</span>`;
  return `<tr title="Rig: ${esc(RIGS[s.rig])}" class="srow${sel ? ' is-selected' : ''}${s.rej || s.ret ? ' is-muted' : ''}" data-a="s3row" data-arg="${s.id}" data-dbl="s3open"><td class="c-check"><label class="check"><input type="checkbox" data-chg="s3sel" data-arg="${s.id}" aria-label="Select session" ${sel ? 'checked' : ''}></label></td>
  <td${ind ? ' style="padding-left:32px"' : ''}>${fl(s.f)} <span class="t-3">${s.exp} s${s.fr ? ' · ' + s.fr : ''}</span></td>${ST.grp === 'night' ? '' : `<td>${s.night}</td>`}<td class="num">${s.frames}</td>${ST.narrow ? '' : `<td class="num">${fmtMin(mins(s))}</td>`}<td>${tcell}</td>
  <td class="trunc" title="${s.pn ? esc(s.pn) : ''}">${s.pn ? esc(s.pn) : ''}</td>${ST.narrow ? '' : `<td class="trunc" title="${esc(RIGS[s.rig])}">${rg}${esc(RIGS[s.rig])}</td>`}<td class="c-ico"${s.note ? ` data-tip="${esc(s.note)}"` : ''}>${cal3(s.cal)}</td><td class="c-ico">${q4(s)}</td><td class="c-ev">${ts === 'stack' ? '' : evi(s.ev, s.src, null, s.id)}</td>
  <td class="c-menu"><button class="btn btn-quiet btn-icon btn-sm" data-a="s3menu" data-arg="${s.id}" aria-label="Row menu">${sm('more')}</button></td></tr>`;
}
function gcheck(P, key, ids) {
  P.gmap[key] = ids;
  const n = ids.filter((i) => P.sel.has(i)).length;
  return `<label class="check"><input type="checkbox" data-chg="s3grp" data-arg="${esc(key)}" aria-label="Select all in group" ${n === ids.length && n ? 'checked' : ''} ${n && n < ids.length ? 'data-ind="1"' : ''}></label>`;
}
function tgtLine(P, g, tid, key, open, depth) {
  const fr = g.reduce((a, s) => a + s.frames, 0), mm = g.reduce((a, s) => a + mins(s), 0);
  const need = g.filter((s) => tstate(P, s) === 'needs');
  const T = TARGETS[tid];
  /* the warning lives here, in the Target grouping: icon + count, then Use <this Target> or search for another one (same picker as the row menu) */
  const action = need.length
    ? `<span class="row-flex" style="gap:6px"><span class="gwarn" data-tip="${need.length} session${need.length === 1 ? '' : 's'} without a confirmed Target: ${esc([...new Set(need.map(whyNeeds))].join('; '))}">${sm('warning')}${need.length}</span>${btn(`Use ${T.name}`, 's3grpuse', { arg: key + '|' + tid, k: 'btn-sm btn-primary' })}<button class="btn btn-sm" data-a="s3menu" data-arg="grp:${esc(key)}:target" data-tip="Search for another Target">${sm('search')}Other${sm('chevron-down')}</button></span>`
    : '';
  return `<tr class="group"><td colspan="${ST.nc}"><div class="group-line"${depth ? ' style="padding-left:24px"' : ''}>${gcheck(P, 'g:' + key, g.map((s) => s.id))}<button class="btn btn-quiet btn-icon btn-sm" data-a="collapse" data-arg="${key}" aria-label="${open ? 'Collapse' : 'Expand'}">${sm(open ? 'chevron-down' : 'chevron-right')}</button><span class="group-title">${esc(T.name)} <span class="t-3" style="font-weight:400">${esc(T.long)}</span></span><span class="group-meta">${g.length} sessions · ${fr} frames · ${fmtMin(mm)} · ${[...new Set(g.map((s) => s.f))].map(ball).join(' ')}</span><span class="group-action">${action}</span></div></td></tr>`;
}
export function sessions3(P) {
  P.sel ||= new Set(); P.vis = []; P.gmap = {};
  [...P.sel].forEach((id) => { if (!SESSIONS.some((s) => s.id === id)) P.sel.delete(id); });
  const bk = lastBack(); if (bk && !P.restored && SESSIONS.some((s) => s.id === bk.id)) { P.restored = true; P.sel = new Set([bk.id]); P.anchor = P.cursor = bk.id; }
  const STATE = ['loading', 'empty', 'error'].includes(P.v) ? P.v : '';
  const grp = (P.g3 ||= STATE ? 'night' : P.v); ST.grp = grp;
  /* Below 1150 px the table drops Integr. and Rig (the Rig is in the row's hover) and, grouped by night, Night, so Target keeps room. */
  const pv = !['loading', 'empty', 'error'].includes(P.v) && !!P.prevOn && window.innerWidth >= PREV_MIN;
  ST.narrow = window.innerWidth <= 1150 || pv; ST.nc = 12 - (grp === 'night' ? 1 : 0) - (ST.narrow ? 2 : 0);
  const test = VIEWS[P.status] || VIEWS.All;
  P.ffOff ||= new Set();
  const rows = SESSIONS.filter((s) => visible(P, s) && test(P, s) && fbMatch(P, 'sessions', SPEC, s));
  const hasFilter = !!(P.fb && P.fb.sessions && (P.fb.sessions.tokens.length || P.fb.sessions.text));
  const cols = `<thead><tr><th class="c-check"><label class="check"><input type="checkbox" data-chg="s3all" aria-label="Select all visible" ${rows.length && rows.every((s) => P.sel.has(s.id)) ? 'checked' : ''} ${rows.some((s) => P.sel.has(s.id)) && !rows.every((s) => P.sel.has(s.id)) ? 'data-ind="1"' : ''}></label></th><th style="width:120px">Session</th>${grp === 'night' ? '' : '<th style="width:90px">Night</th>'}<th class="num" style="width:54px">Frames</th>${ST.narrow ? '' : '<th class="num" style="width:64px">Integr.</th>'}<th>Target</th><th style="width:100px">Project</th>${ST.narrow ? '' : '<th style="width:112px">Rig</th>'}<th class="c-ico" style="width:104px">Calibration</th><th class="c-ico" style="width:76px">Review</th><th style="width:92px">Target match</th><th style="width:34px"></th></tr></thead>`;
  let tb = '';
  if (grp === 'flat') tb = rows.map((s) => rowHtml(P, s)).join('');
  else if (grp === '1c') for (const tid of Object.keys(TARGETS)) {
    const g = rows.filter((s) => s.t === tid); if (!g.length) continue;
    const open = !P.collapsed.has(tid);
    tb += tgtLine(P, g, tid, tid, open, 0) + (open ? g.map((s) => rowHtml(P, s)).join('') : '');
  } else for (const night of [...new Set(rows.map((s) => s.night))]) {
    const gn = rows.filter((s) => s.night === night), nk = 'n:' + night, nopen = !P.collapsed.has(nk);
    tb += `<tr class="group"><td colspan="${ST.nc}"><div class="group-line">${gcheck(P, nk, gn.map((s) => s.id))}<button class="btn btn-quiet btn-icon btn-sm" data-a="collapse" data-arg="${nk}" aria-label="${nopen ? 'Collapse' : 'Expand'}">${sm(nopen ? 'chevron-down' : 'chevron-right')}</button><span class="group-title">${night}</span><span class="group-meta">${gn.length} sessions · ${gn.reduce((a, s) => a + s.frames, 0)} frames · ${fmtMin(gn.reduce((a, s) => a + mins(s), 0))} · ${[...new Set(gn.map((s) => tname(s.t)))].join(', ')}</span></div></td></tr>`;
    if (!nopen) continue;
    for (const tid of Object.keys(TARGETS)) {
      const g = gn.filter((s) => s.t === tid); if (!g.length) continue;
      const k = 't:' + night + tid, open = !P.collapsed.has(k);
      tb += tgtLine(P, g, tid, k, open, 1) + (open ? g.map((s) => rowHtml(P, s, 1)).join('') : '');
    }
  }
  const cnt_ = (t) => SESSIONS.filter((s) => visible(P, s) && VIEWS[t](P, s)).length, nRet = SESSIONS.filter((s) => s.ret).length;
  const tabs = `<div class="tabs" role="tablist">${Object.keys(VIEWS).map((t) => `<button class="tab" role="tab" data-a="status" data-arg="${t}" aria-selected="${P.status === t}">${t} <span class="count">${cnt_(t)}</span></button>`).join('')}</div>`;
  const sel = SESSIONS.filter((s) => P.sel.has(s.id)), n = sel.length, one = n === 1;
  const b = (label, a, icon, o = {}) => btn(label, a, { k: 'btn-sm', dis: o.dis ?? !n, tip: (o.dis ?? !n) ? o.why || 'Select sessions first' : '', arg: o.arg });
  const bulk = `<div class="bulkbar s3bulk" role="toolbar" aria-label="Session actions"><span class="count">${n} selected</span><span class="size">${n ? `${sel.reduce((a, s) => a + s.frames, 0)} frames · ${fmtMin(sel.reduce((a, s) => a + mins(s), 0))}` : '0 frames'}</span>
  ${b('Open', 's3openone', 'arrow', { dis: !one, why: 'Select one session' })}<span class="sep"></span>${b('Set Target', 's3bulk', 'targets', { arg: 'target' })}${b('Set rig', 's3bulk', 'telescope', { arg: 'rig' })}${b('Add to project', 's3bulk', 'projects', { arg: 'project' })}${b('Remove from project', 's3dosel', 'x', { arg: 'rmproj', dis: !sel.some((s) => s.pn), why: n ? 'None of the selected sessions is in a project' : 'Select sessions first' })}<span class="sep"></span>${n && sel.every((s) => s.q === 'good') ? b('Remove mark', 's3dosel', 'undo', { arg: 'unmark' }) : b('Mark good', 's3dosel', 'check', { arg: 'good' })}${n && sel.every((s) => s.q === 'bad') ? b('Remove mark', 's3dosel', 'undo', { arg: 'unmark' }) : b('Mark bad', 's3dosel', 'x', { arg: 'bad' })}${sel.some((s) => s.ret) ? b('Restore', 's3dosel', 'undo', { arg: 'unretire' }) : ''}${b('Rescan', 's3dosel', 'refresh', { arg: 'rescan' })}${b('More', 's3bulk', 'more', { arg: 'more' })}<span style="flex:1"></span>${btn('Add sessions…', 'opendlg', { arg: 'addsessions', k: 'btn-sm' })}${btn('Clear', 'clearsel', { k: 'btn-sm btn-quiet', dis: !n })}</div>`;
  const groupSel = `<label class="row-flex" style="gap:6px"><span class="t-meta">Group by</span><select class="input" style="height:28px;width:150px" data-chg="s3group" aria-label="Group by">${[['night', 'Night × Target'], ['1c', 'Target'], ['flat', 'None']].map(([v, l]) => `<option value="${v}" ${grp === v ? 'selected' : ''}>${l}</option>`).join('')}</select></label>`;
  const body = `<div class="s3wrap${pv ? ' s3p' : ''}">${filterBar(P, 'sessions', SPEC, { right: `${groupSel}<label class="check showret"><input type="checkbox" data-chg="s3showret" ${P.showRet ? 'checked' : ''}><span>Show retired${nRet ? ` <span class="t-meta">${nRet}</span>` : ''}</span></label><span class="grow"></span>${keysHelpBtn('session')}${evLegendBtn()}<button class="btn btn-sm${P.prevOn && window.innerWidth >= PREV_MIN ? ' btn-primary' : ''}" data-a="s3prev" aria-pressed="${pv}" ${window.innerWidth >= PREV_MIN ? '' : 'aria-disabled="true" data-tip="Needs 1280 px"'}>${sm('film')}Details</button>` })}
  <div class="filterbar ffrow" role="group" aria-label="Filters shown"><span class="t-meta">Filters</span>${Object.keys(FILTERS).map((f) => { const on = !P.ffOff.has(f); return `<button class="fl fl-${FILTERS[f]} ffchip${on ? '' : ' off'}" data-a="s3ff" data-arg="${esc(f)}" aria-pressed="${on}" data-tip="${esc(f)}: ${on ? 'shown. Click to hide' : 'hidden. Click to show'}">${esc(f)}</button>`; }).join('')}<button class="btn btn-sm btn-quiet" data-a="s3ffall" data-arg="on">Enable all</button><button class="btn btn-sm btn-quiet" data-a="s3ffall" data-arg="off">Disable all</button></div>
  <div class="table-wrap"><table class="tbl dense" id="sess">${cols}<tbody>${tb || `<tr><td colspan="${ST.nc}">${frame('empty', 'search', 'Nothing in this view', hasFilter ? 'No session matches the filters.' : '', btn(hasFilter || P.status !== 'All' ? 'Clear filters' : 'Import…', hasFilter || P.status !== 'All' ? 's3clearfilters' : 'push', { arg: hasFilter || P.status !== 'All' ? '' : 'pipeline', k: 'btn-sm' }))}</td></tr>`}</tbody></table></div>${bulk}${pv ? previewPane(P, one ? { ...sel[0], tn: tname(sel[0].t) } : null, n) : ''}</div>`;
  if (STATE) {
    const off = (l, i) => `<span class="btn btn-sm" aria-disabled="true">${i ? sm(i) : ''}${l}</span>`;
    const inner = STATE === 'loading' ? skeleton(9, 8) : STATE === 'empty'
      ? frame('empty', 'sessions', 'No sessions yet', '', btn('Import…', 'push', { arg: 'pipeline', i: 'import', k: 'btn-sm btn-primary' }) + btn('Add library folder…', 'opendlg', { arg: 'location', i: 'folder-plus', k: 'btn-sm' }) + help('Sessions appear after you import frames or add a library folder with captures.'))
      : frame('error', 'alert', 'The library could not be read', 'Astro-T7 is not mounted. Sessions on it are hidden until it is back.', btn('Retry', 's4retry', { k: 'btn-sm btn-primary', i: 'refresh' }) + btn('Library folders', 'goto', { arg: '#/location/card', k: 'btn-sm' }));
    const tabs0 = `<div class="tabs" role="tablist">${Object.keys(VIEWS).map((t) => `<button class="tab" role="tab" aria-selected="${t === 'All'}" aria-disabled="true">${t}</button>`).join('')}</div>`;
    return shell(P, 'sessions', 'Sessions', '', `<div class="s3wrap"><div class="filterbar">${off('Search', 'search')}${off('Filters', 'list-filter')}</div><div class="table-wrap">${inner}</div></div>`, { tabs: tabs0 });
  }
  return shell(P, 'sessions', `Sessions <span class="t-meta">${rows.length} of ${SESSIONS.length} sessions</span>`, '', body, { tabs });
}

/* ================= menus ================= */
const posStyle = (M) => (M.b != null ? `left:${M.x}px;bottom:${M.b}px` : `left:${M.x}px;top:${M.y}px`);
const mi = (label, a, arg, icon, o = {}) => `<button class="menu-item${o.danger ? ' danger' : ''}" data-a="${a}" data-arg="${esc(arg ?? '')}" ${o.dis ? 'aria-disabled="true"' : ''}>${icon ? sm(icon) : ''}${label}${o.meta ? `<span class="meta">${o.meta}</span>` : ''}</button>`;
const targetResults = (q, act, key, selected = '', extra = null) => tgtOptions(tsearch(q), { act, key, selected, extra });
export function menu(P, M) {
  const st = posStyle(M);
  if (M.kind === 's3help') return `<div class="popover abs" style="${st};width:300px" data-a="noop"><div class="t-meta" style="color:var(--color-text)">${esc(M.text)}</div></div>`;
  const ids = M.ids || [], n = ids.length, who = n === 1 ? '1 session' : n + ' sessions';
  const ss = SESSIONS.filter((s) => ids.includes(s.id));
  let inner = '';
  if (M.what === 'target' && M.warn) {
    const w = M.warn, inP = ss.filter((s) => s.pn && s.t !== w.t), prj = [...new Set(inP.map((s) => s.pn))].join(', ');
    inner = `<div class="menu-label">Set Target · ${who}</div>` + twarn({ abs: false, title: `${plural(inP.length, 'session')} in ${esc(prj)} ${inP.length === 1 ? 'is' : 'are'} not ${esc(tname(w.t))}`, sub: 'Choose what happens to them. Nothing is deleted. Undo is available right after.', choices: [['out', 'Move out of the Project'], ['keep', `Set Target to ${tname(w.t)}, keep in the Project`]], act: 's3twmove', cur: w.move,
      foot: `<button class="btn btn-sm" data-a="s3twcancel">Back</button><button class="btn btn-sm btn-primary" data-a="s3settgt" data-arg="${w.t}">Set Target</button>` });
  } else if (M.what === 'target') inner = `<div class="menu-label">Set Target · ${who}</div><label class="input" style="margin:2px 4px 6px">${sm('search')}<input data-live="s3tq" ${comboAttrs('s3tq')} value="${esc(M.q || '')}" placeholder="Search Targets and catalogues" aria-label="Search Targets" autocomplete="off"></label><div class="tres-list">${targetResults(M.q || '', 's3settgt', 's3tq')}</div>`;
  else if (M.what === 'rig') inner = `<div class="menu-label">Set rig · ${who}</div>${[...ST.saved].map((r) => mi(esc(RIGS[r]), 's3setrig', r, 'telescope', { meta: ss.every((s) => s.rig === r) ? sm('check') : '' })).join('')}<div class="menu-sep"></div>${mi('New rig from headers…', 's3newrig', '', 'plus')}`;
  else if (M.what === 'project') inner = `<div class="menu-label">Add to project · ${who}</div>${PROJECTS.map((p) => mi(esc(p), 's3setproj', p, 'projects', { meta: ss.length && ss.every((s) => s.pn === p) ? sm('check') : '' })).join('')}<div class="menu-sep"></div>${mi('New project…', 's3newproj', '', 'plus')}`;
  else if (M.what === 'more') inner = `<div class="menu-label">More · ${who}</div>${mi('Retire', 's3do', 'retire', 'archive', { meta: 'Hide, keep the record' })}${mi('Move to Trash…', 's3do', 'trash', 'trash', { danger: 1 })}${mi('Remove from library…', 's3do', 'remove', 'x', { danger: 1 })}`;
  else {
    const s = ss[0], one = n === 1;
    inner = `<div class="menu-label">${one ? `${esc(tname(s.t))} · ${s.night}` : who}</div>${mi('Open', 's3do', 'open', 'arrow', { dis: !one })}<div class="menu-sep"></div>${mi('Set Target…', 's3sub', 'target', 'targets')}${mi('Set rig…', 's3sub', 'rig', 'telescope')}${mi('Add to project…', 's3sub', 'project', 'projects')}${mi('Remove from project', 's3do', 'rmproj', 'x', { dis: !ss.some((x) => x.pn) })}<div class="menu-sep"></div>${ss.every((x) => x.q === 'good') ? mi('Remove mark', 's3do', 'unmark', 'undo', { meta: 'Good' }) : mi('Mark good', 's3do', 'good', 'check')}${ss.every((x) => x.q === 'bad') ? mi('Remove mark', 's3do', 'unmark', 'undo', { meta: 'Bad' }) : mi('Mark bad', 's3do', 'bad', 'x', { meta: 'Frames stop counting' })}${mi('Rescan', 's3do', 'rescan', 'refresh')}<div class="menu-sep"></div>${ss.every((x) => x.ret) ? mi('Restore', 's3do', 'unretire', 'undo') : mi('Retire', 's3do', 'retire', 'archive')}${mi('Move to Trash…', 's3do', 'trash', 'trash', { danger: 1 })}${mi('Remove from library…', 's3do', 'remove', 'x', { danger: 1 })}`;
  }
  return `<div class="menu abs s3menu" style="${st};min-width:260px;max-width:340px" data-a="noop">${inner}</div>`;
}

/* ================= shared pieces: filter bar spec, menu set, hotkeys ================= */
const SPEC = {
  placeholder: 'Search or filter sessions',
  fields: {
    target: { label: 'Target', ops: ['is', 'is not'], fav: true, vals: () => Object.values(TARGETS).map((t) => t.name), get: (s) => tname(s.t) },
    filter: { label: 'Filter', ops: ['is', 'is not'], vals: () => Object.keys(FILTERS), get: (s) => s.f },
    night: { label: 'Night', ops: ['is', 'is not'], vals: () => [...new Set(SESSIONS.map((s) => s.night))], get: (s) => s.night },
    rig: { label: 'Rig', ops: ['is', 'is not'], vals: () => Object.values(RIGS), get: (s) => RIGS[s.rig] },
    project: { label: 'Project', ops: ['is', 'is not'], vals: () => ['None', ...PROJECTS], get: (s) => s.pn || 'None' },
    review: { label: 'Review', ops: ['is', 'is not'], vals: () => ['Good', 'Bad', 'Not reviewed'], get: (s) => (s.q === 'good' ? 'Good' : s.q === 'bad' ? 'Bad' : 'Not reviewed') },
    calibration: { label: 'Calibration', ops: ['is'], vals: () => ['Complete', 'Missing flats', 'Missing darks'], get: (s) => (s.cal.includes('no') ? (s.cal[1] === 'no' ? 'Missing flats' : 'Missing darks') : 'Complete') },
  },
  text: (s) => tname(s.t) + ' ' + s.f + ' ' + s.night + ' ' + RIGS[s.rig] + ' ' + (s.pn || ''),
};
const selOf = (ids) => SESSIONS.filter((s) => ids.includes(s.id));
const allQ = (ss, q) => ss.length && ss.every((x) => x.q === q);
const markItem = (id, key, q, label, icon, meta) => ({ id, key, icon, label: (c) => (allQ(selOf(c.ids), q) ? 'Remove mark' : label), meta: () => meta || '', run: (c) => doVerb(c.el, c.P, allQ(selOf(c.ids), q) ? 'unmark' : id, c.ids, c.toast) });
const projBlock = (ids) => selOf(ids).filter((s) => needsTarget(s)).length;
defineMenu('session', {
  title: (c) => { const ss = selOf(c.ids); return ss.length === 1 ? `${esc(tname(ss[0].t))} · ${ss[0].night}` : `${ss.length} sessions`; },
  items: [
    { id: 'open', icon: 'arrow', label: 'Open', dis: (c) => c.ids.length !== 1, run: (c) => doVerb(c.el, c.P, 'open', c.ids, c.toast) },
    { id: 'target', key: 't', sub: 'target', icon: 'targets', label: 'Set Target…', sep: true },
    { id: 'rig', key: 'r', sub: 'rig', icon: 'telescope', label: 'Set rig…' },
    { id: 'project', key: 'a', sub: 'project', icon: 'projects', label: 'Add to Project…' },
    { id: 'rmproj', key: 'o', icon: 'x', label: 'Remove from Project', dis: (c) => !selOf(c.ids).some((x) => x.pn), run: (c) => doVerb(c.el, c.P, 'rmproj', c.ids, c.toast) },
    { ...markItem('good', 'g', 'good', 'Mark good', 'check'), key: 'g', sep: true, icon: 'check' },
    { ...markItem('bad', 'b', 'bad', 'Mark bad', 'x', 'Frames stop counting'), key: 'b', icon: 'x' },
    { id: 'unmark', key: 'u', icon: 'undo', label: 'Remove mark', hide: (c) => !selOf(c.ids).some((x) => x.q), run: (c) => doVerb(c.el, c.P, 'unmark', c.ids, c.toast) },
    { id: 'rescan', key: 's', icon: 'refresh', label: 'Rescan', run: (c) => doVerb(c.el, c.P, 'rescan', c.ids, c.toast) },
    { id: 'retire', key: 'h', sep: true, icon: 'archive', label: (c) => (selOf(c.ids).every((x) => x.ret) ? 'Restore' : 'Retire'), meta: () => 'Hide, keep the record', run: (c) => doVerb(c.el, c.P, selOf(c.ids).every((x) => x.ret) ? 'unretire' : 'retire', c.ids, c.toast) },
    { id: 'trash', key: 'Delete', danger: true, icon: 'trash', label: 'Move to Trash…', run: (c) => doVerb(c.el, c.P, 'trash', c.ids, c.toast) },
    { id: 'remove', danger: true, icon: 'x', label: 'Remove from library…', run: (c) => doVerb(c.el, c.P, 'remove', c.ids, c.toast) },
  ],
  subs: {
    target: { title: 'Set Target', render: (c) => {
      const M = c.M;
      if (M.warn) {
        const w = M.warn, inP = selOf(c.ids).filter((s) => s.pn && s.t !== w.t), prj = [...new Set(inP.map((s) => s.pn))].join(', ');
        return twarn({ abs: false, title: `${plural(inP.length, 'session')} in ${esc(prj)} ${inP.length === 1 ? 'is' : 'are'} not ${esc(tname(w.t))}`, sub: 'Nothing is deleted. Undo is available right after.', choices: [['out', 'Move out of the Project'], ['keep', `Set Target to ${tname(w.t)}, keep in the Project`]], act: 's3twmove', cur: w.move, foot: `<button class="btn btn-sm" data-a="s3twcancel">Back</button><button class="btn btn-sm btn-primary" data-a="s3settgt" data-arg="${w.t}">Set Target</button>` });
      }
      const q = (c.P.ts && c.P.ts.smenu && c.P.ts.smenu.q) || '';
      return `<label class="input" style="margin:2px 4px 6px">${sm('search')}<input data-live="tsq" data-arg="smenu" data-tsin="smenu" ${comboAttrs('ts-smenu')} value="${esc(q)}" placeholder="Search Targets and catalogues" aria-label="Search Targets" autocomplete="off"></label>${targetPanel(c.P, 'smenu', { inProject: [...new Set(SESSIONS.filter((s) => s.pn).map((s) => s.t))] })}`;
    } },
    rig: { title: 'Set rig', render: (c) => [...ST.saved].map((r) => mi(esc(RIGS[r]), 's3setrig', r, 'telescope', { meta: selOf(c.ids).every((s) => s.rig === r) ? sm('check') : '' })).join('') + `<div class="menu-sep"></div>${mi('New rig from headers…', 's3newrig', '', 'plus')}` },
    project: { title: 'Add to Project', render: (c) => { const b = projBlock(c.ids); return (b ? `<div class="t-meta" style="padding:2px 8px 6px">${sm('warning')} ${b} without a confirmed Target will be skipped</div>` : '') + PROJECTS.map((p) => mi(esc(p), 's3setproj', p, 'projects', { meta: selOf(c.ids).length && selOf(c.ids).every((s) => s.pn === p) ? sm('check') : '' })).join('') + `<div class="menu-sep"></div>${mi('New Project…', 's3newproj', '', 'plus')}`; } },
  },
});
tsOn('smenu', (P, sel, { el, toast }) => {
  const M = P.menu, tid = sel[0]; if (!M || !tid) return;
  const inP = SESSIONS.filter((s) => M.ids.includes(s.id) && s.pn && s.t !== tid);
  tsClear(P, 'smenu');
  if (inP.length) { M.warn = { t: tid, move: 'out' }; return; }
  setTarget(M.ids, tid); P.menu = null; toast(el, `Target set to ${tname(tid)} for ${plural(M.ids.length, 'session')}`);
});
hotkeysFor('session', {
  applies: (P) => (P.screen === 'sessions' && !['loading', 'empty', 'error'].includes(P.v)) || P.screen === 'session',
  ids: (P) => (P.screen === 'session' ? [P.id] : P.sel.size ? [...P.sel] : P.cursor ? [P.cursor] : []),
});

/* ================= actions ================= */
const place = (el, t, w = 300) => {
  const r = t.getBoundingClientRect(), q = el.getBoundingClientRect(), x = Math.max(8, Math.min(r.left - q.left, q.width - w - 8));
  return r.top - q.top > q.height * 0.55 ? { x, b: q.bottom - r.top + 4 } : { x, y: r.bottom - q.top + 4 };
};
const idsFor = (P, arg) => {
  if (arg.startsWith('grp:')) return (P.gmap['g:' + arg.split(':').slice(1, -1).join(':')] || []).filter((i) => { const s = SESSIONS.find((x) => x.id === i); return s && needs(P, s); });
  const id = arg.split(':')[0];
  return P.sel.has(id) ? [...P.sel] : [id];
};
export function doVerb(el, P, verb, ids, toast) {
  const ss = SESSIONS.filter((s) => ids.includes(s.id)), n = ss.length, w = plural(n, 'session');
  switch (verb) {
    case 'open': location.hash = '#/session/condensed/' + ids[0]; return;
    case 'good': ss.forEach((s) => { s.q = 'good'; s.rej = false; }); toast(el, `${w} marked good`); break;
    case 'bad': ss.forEach((s) => { s.q = 'bad'; s.rej = true; }); toast(el, `${w} marked bad: the frames no longer count toward goals`); break;
    case 'reject': ss.forEach((s) => { s.q = 'bad'; s.rej = true; }); toast(el, `${w} marked bad: the frames no longer count toward goals`); break; /* kept for Session detail, same as Mark bad */
    case 'unreject': case 'unmark': ss.forEach((s) => { delete s.q; s.rej = false; }); toast(el, `Mark removed from ${w}`); break;
    case 'rescan': ss.forEach((s) => { s.scanned = true; }); toast(el, `Rescanned ${w}: no changes found`); break;
    case 'rmproj': ss.forEach((s) => { s.pn = null; }); toast(el, `${w} removed from their project`); break;
    case 'retire': ss.forEach((s) => { s.ret = true; }); P.sel.clear(); toast(el, `${w} retired. Show retired lists them again`); break;
    case 'unretire': ss.forEach((s) => { s.ret = false; }); toast(el, `${w} restored`); break;
    case 'trash': case 'remove': P.cf = { verb, ids }; pushOv(P, 'confirm3a'); break;
  }
  P.menu = null;
}
export function act(el, P, a, arg, t, ev, toast) {
  const dis = t && t.getAttribute && t.getAttribute('aria-disabled') === 'true';
  switch (a) {
    case 's3help': { P.menu = P.menu && P.menu.kind === 's3help' && P.menu.text === arg ? null : { kind: 's3help', text: arg, ...place(el, t, 300) }; return true; }
    case 's3row': {
      if (ev.target.closest('button, a, label, input')) return false;
      const id = arg, vis = P.vis || [];
      if (ev.shiftKey && P.anchor && vis.includes(P.anchor)) { const [i, j] = [vis.indexOf(P.anchor), vis.indexOf(id)].sort((x, y) => x - y); if (!ev.ctrlKey && !ev.metaKey) P.sel.clear(); vis.slice(i, j + 1).forEach((x) => P.sel.add(x)); }
      else if (ev.ctrlKey || ev.metaKey) { P.sel.has(id) ? P.sel.delete(id) : P.sel.add(id); P.anchor = id; }
      else { if (P.sel.size === 1 && P.sel.has(id) && !P.menu) return false; P.sel = new Set([id]); P.anchor = id; }
      P.menu = null; return true;
    }
    case 's3open': location.hash = '#/session/condensed/' + arg; return false;
    case 's3openone': if (dis || P.sel.size !== 1) return false; location.hash = '#/session/condensed/' + [...P.sel][0]; return false;
    case 's3menu': {
      const sub = arg.endsWith(':target') ? 'target' : null, ids = idsFor(P, arg);
      if (P.menu && P.menu.kind === 'shm' && P.menu.src === arg) { P.menu = null; return true; }
      tsClear(P, 'smenu'); P.menu = { kind: 'shm', set: 'session', ids, src: arg, sub, ...place(el, t, 340) }; if (sub) refocus(el, '.shmenu input'); return true;
    }
    case 's3bulk': {
      if (dis) return false;
      if (P.menu && P.menu.kind === 'shm' && P.menu.src === 'bulk:' + arg) { P.menu = null; return true; }
      const sub = ['target', 'rig', 'project'].includes(arg) ? arg : null;
      tsClear(P, 'smenu'); P.menu = { kind: 'shm', set: 'session', ids: [...P.sel], src: 'bulk:' + arg, sub, ...place(el, t, 300) }; if (sub === 'target') refocus(el, '.shmenu input'); return true;
    }
    case 's3clearfilters': fbClear(P, 'sessions'); P.status = 'All'; return true;
    case 's3dosel': if (dis) return false; doVerb(el, P, arg, [...P.sel], toast); return true;
    case 's3do': doVerb(el, P, arg, P.menu.ids, toast); return true;
    case 's3twmove': P.menu.warn.move = arg; return true;
    case 's3twcancel': P.menu.warn = null; return true;
    case 's3settgt': { const ids = P.menu.ids, inP = SESSIONS.filter((s) => ids.includes(s.id) && s.pn && s.t !== arg);
      if (inP.length && !P.menu.warn) { ensureTarget(arg); P.menu.warn = { t: arg, move: 'out' }; return true; }
      if (inP.length && P.menu.warn.move === 'out') inP.forEach((s) => { s.pn = null; });
      setTarget(ids, arg); P.menu = null; toast(el, `Target set to ${tname(arg)} for ${plural(ids.length, 'session')}`); return true; }
    case 's3setrig': { const ids = P.menu.ids; SESSIONS.filter((s) => ids.includes(s.id)).forEach((s) => { s.rig = arg; }); P.menu = null; toast(el, `Rig set for ${plural(ids.length, 'session')}`); return true; }
    case 's3setproj': { const ids = P.menu.ids, ok = SESSIONS.filter((s) => ids.includes(s.id) && !needsTarget(s)), skip = ids.length - ok.length; ok.forEach((s) => { s.pn = arg; }); P.menu = null; toast(el, ok.length ? `${plural(ok.length, 'session')} added to ${arg}${skip ? `, ${skip} skipped: no confirmed Target` : ''}` : `Nothing added: ${plural(skip, 'session')} without a confirmed Target`); return true; }
    case 's3newrig': P.menu = null; pushOv(P, 'saverig'); return true;
    case 's3newproj': { const ids = P.menu.ids, ts = [...new Set(SESSIONS.filter((s) => ids.includes(s.id)).map((s) => s.t))]; P.menu = null; P.np = { name: '', target: ts.length === 1 ? ts[0] : '', tq: '', rigs: new Set(), tried: false, open: false, ses: new Set(ids) }; pushOv(P, 'newproject'); return true; }
    case 's3grpuse': { const [key, tid] = arg.split('|'); (P.gmap['g:' + key] || []).forEach((id) => { const s = SESSIONS.find((x) => x.id === id); if (s && needs(P, s)) { setTarget([id], tid); } }); toast(el, `Target confirmed as ${tname(tid)}`); return true; }
    case 's3confirm': { const { verb, ids } = P.cf; const n = ids.length; if (verb === 'trash' || verb === 'remove') { for (let i = SESSIONS.length - 1; i >= 0; i--) if (ids.includes(SESSIONS[i].id)) SESSIONS.splice(i, 1); } P.sel.clear(); P.stack.pop(); P.cf = null; toast(el, verb === 'trash' ? `Moved the files of ${plural(n, 'session')} to the Trash` : `${plural(n, 'session')} removed from the library`); return true; }
    case 's3ff': { P.ffOff ||= new Set(); P.ffOff.has(arg) ? P.ffOff.delete(arg) : P.ffOff.add(arg); return true; }
    case 's3ffall': P.ffOff = arg === 'off' ? new Set(Object.keys(FILTERS)) : new Set(); return true;
    case 's3restore': doVerb(el, P, 'unretire', [arg], toast); return true;
    case 'clearsel': if (dis) return false; P.sel.clear(); return true;
    /* Import */
    case 'plmode': P.pl.mode = arg; return true;
    case 'plpdd': P.pl.pdd = P.pl.pdd === arg ? null : arg; P.pl.pq = ''; return true;
    case 'plpset': { const [k, v] = arg.split('|'); P.pl.pmap[k] = v; P.pl.pdd = null; return true; }
    case 'plpgroup': P.pl.pgroup = arg; P.pl.pdd = null; return true;
    case 'plsettgt': { const ids = P.pl.tgtIds; setTarget(ids, arg); P.pl.tq = null; P.pl.tgtIds = null; return true; }
    case 'plopentgt': P.pl.tgtIds = arg.split(','); P.pl.tq = ''; return true;
    case 'plclosetgt': P.pl.tq = null; return true;
    case 'plgo': { const pl = P.pl, inc = importRows(P); pl.running = true; setTimeout(() => { inc.forEach((s) => { s.rig = rigOf(P, s); }); pl.running = false; pl.done = true; toast(el, 'Imported'); paint(el); }, 900); return true; }
    case 'plscan': { if (dis) return true; const pl = P.pl; pl.scan = 'run'; setTimeout(() => { if (pl.scan === 'run') { pl.scan = null; pl.step = 'review'; paint(el); } }, 800); return true; }
    case 'plcancelscan': P.pl.scan = null; P.pl.empty = false; P.pl.step = 'source'; return true;
    case 'plopens': P.stack = []; P.held = []; location.hash = '#/sessions/night'; return true;
    case 'plcreate': {
      const pl = P.pl, inc = importRows(P), made = {}; let n = 0, np = 0;
      inc.forEach((x) => {
        const v = pval(pl, inc, pl.pgroup === 'session' ? x.id : x.t, x.t);
        if (v === 'skip') return;
        let name = v.slice(2);
        if (v === 'new') { name = made[x.t]; if (!name) { name = tname(x.t); if (PROJECTS.includes(name)) name += ' 2'; PROJECTS.push(name); made[x.t] = name; np++; } }
        x.pn = name; n++;
      });
      P.stack = []; toast(el, n ? `${plural(n, 'session')} added to ${plural(Object.keys(made).length + new Set(inc.filter((x) => x.pn).map((x) => x.pn)).size - Object.keys(made).length, 'Project')}${np ? `, ${np} new` : ''}` : 'No sessions added to a Project'); return true;
    }
    case 'rigok': { const imp = [...P.stack, ...(P.held || []).map((h) => h.id)].includes('pipeline') && P.pl && P.pl.step === 'review'; P.rigSaved = P.rigSaved2 = true; if (imp) { ST.saved.add('d'); P.pl.rig = 'd'; P.pl.created = true; } else { RIGS.a = 'APO 120 + ASI2600MM Pro'; ST.saved.add('a'); } popOv(P); toast(el, 'Rig saved'); return true; }
    case 'pmode': P.pmode = arg; return true;
    case 'projrm': { const s = SESSIONS.find((x) => x.id === arg); if (s) s.pn = null; toast(el, 'Session removed from Crab LRGB'); return true; }
    case 'plstep': if (P.pl) { P.pl.tq = null; P.pl.pdd = null; } return undefined;
    case 'fcolor': { const [name, color] = arg.split('|'); setFilter(name, { color }); return true; }
    case 'falias': { const [name, al] = arg.split('|'); const f = FILT[name]; f.aliases = f.aliases.filter((x) => x !== al); return true; }
    case 'fmap': { const [from, to] = arg.split('|'); FILT[to].aliases.push(from); delete UNMAPPED[from]; return true; }
    case 'fnew': { delete UNMAPPED[arg]; defFilter(arg); return true; }
    /* New project */
  }
  return undefined;
}
export function chg(el, P, a, arg, t) {
  const refocus = (sel) => setTimeout(() => { const n = el.querySelector(sel); if (n) { n.focus(); n.setSelectionRange(n.value.length, n.value.length); } }, 0);
  switch (a) {
    case 's3sel': t.checked ? P.sel.add(arg) : P.sel.delete(arg); P.anchor = arg; return true;
    case 's3grp': (P.gmap[arg] || []).forEach((i) => (t.checked ? P.sel.add(i) : P.sel.delete(i))); return true;
    case 's3showret': P.showRet = t.checked; return true;
    case 's3all': (P.vis || []).forEach((i) => (t.checked ? P.sel.add(i) : P.sel.delete(i))); return true;
    case 's3group': P.g3 = t.value; return true;
    case 's3tq': if (P.menu) P.menu.q = t.value; refocus('[data-live=s3tq]'); return true;
    case 'pltq': P.pl.tq = t.value; refocus('[data-live=pltq]'); return true;
    case 'plinc': t.checked ? P.pl.inc.add(arg) : P.pl.inc.delete(arg); return true;
    case 'plall': newRows().forEach((s) => (t.checked ? P.pl.inc.add(s.id) : P.pl.inc.delete(s.id))); return true;
    case 'plrigrow': if (t.value === 'new') pushOv(P, 'saverig'); else P.pl.rigs[arg] = t.value; return true;
    case 'plpq': P.pl.pq = t.value; refocus('[data-live=plpq]'); return true;
    case 'rigcam': RIGD.cam = t.value; return true;
    case 'rigtel': RIGD.tel = t.value; return true;
    case 'rigcamtxt': RIGD.camTxt = t.value; refocus('[data-live=rigcamtxt]'); return true;
    case 'rigteltxt': RIGD.telTxt = t.value; refocus('[data-live=rigteltxt]'); return true;
    case 'rigname': RIGD.name = t.value; refocus('[data-live=rigname]'); return true;
    case 'frigf': t.checked ? RIGD.flt.add(arg) : RIGD.flt.delete(arg); return true;
    case 'fhex': setFilter(arg, { color: t.value }); return true;
    case 'falias': { const v = t.value.trim(); if (v) FILT[arg].aliases.push(v); return true; }
    case 'fmapsel': if (t.value) { FILT[t.value].aliases.push(arg); delete UNMAPPED[arg]; } return true;
  }
  return false;
}
export function enter(panes) {
  for (const p of panes) {
    const P = p._p;
    if (P.screen === 'sessions' && P.sel && P.sel.size === 1 && !P.stack.length && !P.dlg) { location.hash = '#/session/condensed/' + [...P.sel][0]; return true; }
  }
  return false;
}

/* ================= Import overlay ================= */
const importRows = (P) => newRows().filter((s) => P.pl.inc.has(s.id));
export const initPl = (step = 'source') => ({ step, src: 'folder', done: false, inc: new Set(newRows().map((s) => s.id)), rig: null, rigs: {}, created: false, mode: 'copy', pgroup: 'target', pmap: {}, pdd: null, pq: '', tq: null });
const rigOf = (P, s) => (P.pl.rigs && P.pl.rigs[s.id]) || s.rig;
/* Names of the masters matched to a session. Invented, like the rest of the fixture. */
const calNames = (s) => [
  s.cal[0] === 'ok' ? [`Dark ${s.exp} s`, `Master dark ${s.exp} s, −10 °C, gain 100 (8 Dec 2026)`, 'ok'] : s.cal[0] === 'no' ? ['No dark', `No master dark for ${s.exp} s at gain 125`, 'no'] : ['Dark n/a', 'Not needed', 'na'],
  s.cal[1] === 'ok' ? [`Flat ${s.f}`, `Master flat ${s.f}, ${s.night}`, 'ok'] : s.cal[1] === 'no' ? ['No flat', `No master flat for ${s.f} on ${s.night}`, 'no'] : ['Flat n/a', 'Not needed', 'na'],
  s.cal[2] === 'ok' ? ['Bias', 'Master bias, gain 100 (8 Dec 2026)', 'ok'] : s.cal[2] === 'no' ? ['No bias', 'No master bias', 'no'] : ['Bias n/a', 'Not needed', 'na'],
];
const calChips = (s) => `<span class="calchips">${calNames(s).map(([l, tip, st]) => `<span class="cchip ${st}" data-tip="${esc(tip)}">${sm(st === 'ok' ? 'check' : st === 'no' ? 'x' : 'minus')}${esc(l)}</span>`).join('')}</span>`;
const defProj = (inc, t) => { const o = SESSIONS.find((x) => x.t === t && x.pn); return o ? o.pn : PROJECTS.find((n) => n.includes(tname(t))) || null; };
const pval = (pl, inc, key, t) => pl.pmap[key] ?? (defProj(inc, t) ? 'p:' + defProj(inc, t) : 'skip');
const pLabel = (v, t) => (v === 'skip' ? 'Skip (no Project)' : v === 'new' ? `New Project: ${tname(t)}` : v.slice(2));
function tgtSearchBlock(P, key, q, actPick, ids) {
  if (q == null) return '';
  return `<div class="tsearch"><label class="input">${sm('search')}<input data-live="${key}" ${comboAttrs(key)} value="${esc(q)}" placeholder="Search Targets and catalogues" aria-label="Search Targets" autocomplete="off"></label><div class="tres-list">${targetResults(q, actPick, key)}</div></div>`;
}
export function pipelineDlg3(P, parent, child, dlg, stepper) {
  const pl = (P.pl ||= initPl(P.screen !== 'pipeline' ? 'source' : ['source', 'review', 'import', 'project'].includes(P.v) ? P.v : ({ scanning: 'source', scanfail: 'source', importing: 'import', done: 'import' }[P.v] || 'review')));
  if (P.screen === 'pipeline' && !P.stInit) {
    P.stInit = 1;
    if (P.v === 'scanning' || P.v === 'scanfail') { P.fp.plfolder = { path: '/Volumes/Astro-T7/Captures/Crab Nebula' }; pl.scan = P.v === 'scanning' ? 'run' : 'fail'; }
    if (P.v === 'empty') pl.empty = true;
    if (P.v === 'importing') pl.running = true;
  }
  if (P.screen === 'pipeline' && P.v === 'done' && !P.doneInit) { pl.done = true; P.doneInit = 1; }
  P.fp.plfolder ||= { path: '' };
  const rows = newRows(), inc = importRows(P), frames = inc.reduce((a, s) => a + s.frames, 0);
  let body = '', foot = '';
  if (pl.step === 'source') {
    const fm = fsMeta(P.fp.plfolder.path), ok = fm && !fm.err && fm.fits >= 1;
    body = `${folderPicker(P, 'plfolder', { label: 'Folder to import', hint: '', pick: true, check: (mm) => (mm.fits < 1 ? 'No FITS or XISF files in this folder.' : '') })}
    <div class="field"><span class="field-label">Where the frames go ${help('Import copies or moves the frames into your library folders and names them with the templates in Settings, Naming. Change the folders in Settings, Library folders.')}</span><div class="imp-dest"><div class="row-flex">${sm('folder')}<b>Lights</b><span class="t-data trunc">${esc(LOCS[0].path)}/{Target}/{Filter}/{Night}/light/</span></div><div class="row-flex">${sm('calibration')}<b>Flats, darks, bias</b><span class="t-data trunc">${esc(LOCS[1].path)}/{type}/…</span></div></div></div>`;
    foot = `<span class="summary"></span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="plscan" ${ok ? '' : 'aria-disabled="true" data-tip="Choose a folder first"'}>Scan</button>`;
    if (pl.scan === 'run') {
      body = `<div class="row-flex" style="gap:8px">${sm('folder-open')}<b class="trunc">${esc(P.fp.plfolder.path)}</b></div><div class="prog3a" role="progressbar" aria-label="Scanning" aria-valuenow="64" aria-valuemin="0" aria-valuemax="100"><i style="width:64%"></i></div><div class="kw">${kw([['ok', '142 of 221 files'], ['ok', '3 sessions found']])}</div>`;
      foot = `<span class="summary"></span><button class="btn" data-a="plcancelscan">Stop</button><button class="btn btn-primary" aria-disabled="true">Scanning…</button>`;
    } else if (pl.scan === 'fail') {
      body = frame('error', 'alert', 'The scan stopped at 142 of 221 files', 'Astro-T7 was disconnected. Nothing was imported.', btn('Retry', 'plscan', { k: 'btn-sm btn-primary', i: 'refresh' }) + btn('Choose another folder', 'plcancelscan', { k: 'btn-sm' }));
      foot = `<span class="summary"></span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" aria-disabled="true">Scan</button>`;
    }
  } else if (pl.step === 'review') {
    const need = rows.filter((s) => tstate(P, s) === 'needs'), tg = new Set(rows.map((s) => s.t));
    const rigBad = inc.some((s) => !ST.saved.has(rigOf(P, s)));
    const allOn = rows.every((s) => pl.inc.has(s.id));
    const rigSel = (s, on) => { const cur = rigOf(P, s), bad = on && !ST.saved.has(cur); return `<select class="input" data-chg="plrigrow" data-arg="${s.id}" aria-label="Rig for this session" ${bad ? 'aria-invalid="true"' : ''}>${ST.saved.has(cur) ? '' : `<option value="${cur}" selected>${esc(RIGS[cur])} (not saved)</option>`}${[...ST.saved].map((r) => `<option value="${r}" ${cur === r ? 'selected' : ''}>${esc(RIGS[r])}</option>`).join('')}<option value="new">New rig from the headers…</option></select>`; };
    const rowsHtml = rows.map((s) => { const ts = tstate(P, s), on = pl.inc.has(s.id); return `<tr class="${on ? '' : 'is-muted'}"><td class="c-check"><label class="check"><input type="checkbox" data-chg="plinc" data-arg="${s.id}" aria-label="Include session" ${on ? 'checked' : ''}></label></td><td>${fl(s.f)} <span class="t-3">${s.exp} s${s.fr ? ' · ' + esc(s.fr) : ''}</span></td><td>${s.night}</td><td><span class="row-flex" style="gap:6px;flex-wrap:wrap"><button class="tlink" data-a="plopentgt" data-arg="${s.id}" data-tip="Choose a Target">${esc(tname(s.t))}</button>${ts === 'needs' ? `<span class="status status-warn">${sm('warning')}Needs a Target</span>` : ts === 'auto' ? '<span class="tag-auto">Auto</span>' : ''}</span></td><td>${calChips(s)}</td><td class="num">${s.frames}</td><td>${rigSel(s, on)}</td></tr>`; }).join('');
    body = `<div class="cnts">${cnt('sessions', rows.length, 'sessions')}${cnt('images', rows.reduce((a, s) => a + s.frames, 0), 'frames')}${cnt('targets', tg.size, 'Targets')}${cnt('ok', rows.length - need.length, 'automatic')}${need.length ? cnt('warning', need.length, 'need a Target', 'warn') : ''}</div>
    ${pl.tq != null ? `<div class="stack-note"><div class="row-flex"><b>Set Target for ${plural(pl.tgtIds.length, 'session')}</b><span style="flex:1"></span>${btn('Close', 'plclosetgt', { k: 'btn-sm btn-quiet' })}</div>${tgtSearchBlock(P, 'pltq', pl.tq, 'plsettgt')}</div>` : ''}
    <div class="table-wrap imp-tbl" style="max-height:290px;overflow:auto;border:1px solid var(--color-line);border-radius:6px"><table class="tbl dense"><thead><tr><th class="c-check"><label class="check"><input type="checkbox" data-chg="plall" aria-label="Include all sessions" ${allOn ? 'checked' : ''} ${!allOn && pl.inc.size ? 'data-ind="1"' : ''}></label></th><th style="width:112px">Session</th><th style="width:100px">Night</th><th style="width:150px">Target</th><th style="width:232px">Matched calibration</th><th class="num" style="width:52px">Frames</th><th>Rig</th></tr></thead><tbody>${rowsHtml}</tbody></table></div>
    ${rigBad ? `<div class="field is-invalid"><span class="field-msg">${sm('alert')}Choose a rig for the sessions marked “not saved”, or save one from the headers.</span></div>` : ''}`;
    if (pl.empty) body = frame('empty', 'files', 'No new frames in this folder', 'All 52 FITS files are already in the library.', btn('Choose another folder', 'plcancelscan', { k: 'btn-sm' }));
    foot = `<span class="summary">${pl.empty ? kw([['na', 'Nothing to import']]) : rigBad ? kw([['no', 'Choose a rig']]) : kw([['ok', `${inc.length} of ${rows.length} sessions included`]])}</span><button class="btn" data-a="plstep" data-arg="source">Back</button><button class="btn btn-primary" data-a="plstep" data-arg="import" ${pl.empty || rigBad || !inc.length ? `aria-disabled="true" data-tip="${pl.empty ? 'Nothing to import' : inc.length ? 'Choose a rig first' : 'Include at least one session'}"` : ''}>Next</button>`;
  } else if (pl.step === 'project') {
    const tgs = [...new Set(inc.map((s) => s.t))], bySes = pl.pgroup === 'session';
    const items = bySes ? inc.map((s) => ({ key: s.id, t: s.t, ss: [s] })) : tgs.map((t) => ({ key: t, t, ss: inc.filter((s) => s.t === t) }));
    const q = (pl.pq || '').toLowerCase();
    const combo = (it) => {
      const v = pval(pl, inc, it.key, it.t), open = pl.pdd === it.key, def = defProj(inc, it.t);
      const opt = (val, label, meta, icon) => `<button class="menu-item" role="option" aria-selected="${v === val}" data-a="plpset" data-arg="${esc(it.key)}|${esc(val)}">${sm(icon)}${esc(label)}${meta ? `<span class="meta">${meta}</span>` : v === val ? `<span class="meta">${sm('check')}</span>` : ''}</button>`;
      const list = PROJECTS.filter((n) => !q || n.toLowerCase().includes(q)).map((n) => opt('p:' + n, n, n === def ? 'Target’s Project' + (v === 'p:' + n ? ' ✓' : '') : '', 'projects')).join('');
      return `<div class="combo"><button class="combo-btn" data-a="plpdd" data-arg="${esc(it.key)}" aria-haspopup="listbox" aria-expanded="${open}" aria-label="Project for ${esc(bySes ? tname(it.t) + ' ' + it.ss[0].f + ' ' + it.ss[0].night : tname(it.t))}"><span class="trunc">${esc(pLabel(v, it.t))}</span>${sm('chevrons-up-down')}</button>${open ? `<div class="combo-list" role="listbox"><label class="input">${sm('search')}<input data-live="plpq" value="${esc(pl.pq || '')}" placeholder="Search Projects" aria-label="Search Projects" autocomplete="off"></label>${list || '<div class="t-3" style="padding:6px 8px">No Project matches.</div>'}<div class="menu-sep"></div>${opt('new', 'New Project', '', 'plus')}${opt('skip', 'Skip (no Project)', '', 'minus')}</div>` : ''}</div>`;
    };
    const rowsP = items.map((it) => `<tr><td>${bySes ? `${fl(it.ss[0].f)} <span class="t-3">${it.ss[0].exp} s${it.ss[0].fr ? ' · ' + esc(it.ss[0].fr) : ''} · ${it.ss[0].night}</span>` : `<b>${esc(tname(it.t))}</b> <span class="t-3">${esc(TARGETS[it.t].long)}</span>`}</td>${bySes ? `<td>${esc(tname(it.t))}</td>` : ''}<td class="num">${it.ss.length}</td><td class="num">${it.ss.reduce((a, x) => a + x.frames, 0)}</td><td style="width:260px">${combo(it)}</td></tr>`).join('');
    const nIn = items.reduce((a, it) => (pval(pl, inc, it.key, it.t) === 'skip' ? a : a + it.ss.length), 0);
    body = `<div class="row-flex" style="gap:10px;margin-bottom:8px"><span class="t-meta">One row per</span><span class="seg seg-sm"><button data-a="plpgroup" data-arg="target" aria-pressed="${!bySes}">Target</button><button data-a="plpgroup" data-arg="session" aria-pressed="${bySes}">Session</button></span><span class="grow"></span><span class="t-meta">Sessions can go to different Projects.</span></div>
    <div class="plproj-wrap"><div class="table-wrap imp-tbl" style="border:1px solid var(--color-line);border-radius:6px;overflow:visible"><table class="tbl dense"><thead><tr><th>${bySes ? 'Session' : 'Target'}</th>${bySes ? '<th style="width:110px">Target</th>' : ''}<th class="num" style="width:70px">Sessions</th><th class="num" style="width:60px">Frames</th><th style="width:260px">Project</th></tr></thead><tbody>${rowsP}</tbody></table></div></div>`;
    foot = `<span class="summary">${kw([[nIn ? 'ok' : 'na', `${plural(nIn, 'session')} into Projects`]])}</span><button class="btn" data-a="plstep" data-arg="import">Back</button><button class="btn btn-primary" data-a="plcreate">Finish</button>`;
  } else {
    const nights = new Set(inc.map((s) => s.night)).size, tg = [...new Set(inc.filter((s) => tstate(P, s) !== 'needs').map((s) => s.t))];
    const needN = inc.filter((s) => tstate(P, s) === 'needs').length, rigC = {};
    inc.forEach((s) => { const n = RIGS[rigOf(P, s)]; rigC[n] = (rigC[n] || 0) + 1; });
    const cal = [0, 1, 2].map((i) => inc.filter((s) => s.cal[i] === 'ok').length), gb = (frames * 0.057).toFixed(1);
    const planRow = (icon, label, val, det) => `<tr><td style="width:28px">${sm(icon)}</td><td style="width:150px" class="t-label">${label}</td><td><b>${val}</b></td><td class="t-3">${det}</td></tr>`;
    if (pl.running) body = `<div class="cnts big">${cnt('sessions', Math.max(1, Math.round(inc.length * 0.4)), `of ${inc.length} sessions`)}${cnt('images', Math.round(frames * 0.4), `of ${frames} frames`)}</div><div class="prog3a" role="progressbar" aria-label="Importing" aria-valuenow="40" aria-valuemin="0" aria-valuemax="100"><i style="width:40%"></i></div>`;
    else if (pl.done) body = `<div class="cnts big">${cnt('sessions', inc.length, 'sessions imported')}${cnt('images', frames, 'frames')}${cnt('ok', tg.length, 'Targets matched')}${needN ? cnt('warning', needN, 'need a Target', 'warn') : ''}</div>
      <div class="table-wrap" style="max-height:250px;overflow:auto;border:1px solid var(--color-line);border-radius:6px"><table class="tbl dense"><thead><tr><th style="width:130px">Session</th><th style="width:100px">Night</th><th>Target</th><th class="num" style="width:56px">Frames</th><th style="width:150px">Result</th></tr></thead><tbody>${inc.map((s) => { const ts = tstate(P, s); return `<tr><td>${fl(s.f)} <span class="t-3">${s.exp} s${s.fr ? ' · ' + esc(s.fr) : ''}</span></td><td>${s.night}</td><td>${esc(tname(s.t))}</td><td class="num">${s.frames}</td><td>${ts === 'needs' ? `<span class="status status-warn">${sm('warning')}Needs a Target</span>` : `<span class="status">${sm('check')}Imported</span>`}</td></tr>`; }).join('')}</tbody></table></div>`;
    else body = `<table class="tbl dense tbl-plain plan"><tbody>
      ${planRow('sessions', 'Sessions', `Create ${plural(inc.length, 'session')}`, `${plural(nights, 'night')}`)}
      ${planRow('targets', 'Targets', `Match ${plural(tg.length, 'Target')}`, `${tg.map((t) => tname(t)).join(', ')}${needN ? ` · ${plural(needN, 'session')} without a Target wait under Needs a Target in Sessions` : ''}`)}
      ${planRow('telescope', 'Rig', Object.entries(rigC).map(([n, c]) => `${esc(n)} × ${c}`).join(' · '), '')}
      ${planRow(pl.mode === 'move' ? 'arrow' : 'copy', pl.mode === 'move' ? 'Frames to move' : 'Frames to copy', plural(frames, 'frame'), `<span class="row-flex" style="gap:8px"><span class="seg seg-sm"><button data-a="plmode" data-arg="copy" aria-pressed="${pl.mode === 'copy'}">Copy</button><button data-a="plmode" data-arg="move" aria-pressed="${pl.mode === 'move'}">Move</button></span><span class="chip3a">${sm(pl.mode === 'move' ? 'arrow' : 'copy')}${pl.mode === 'move' ? 'No extra space' : gb + ' GB'}</span>${help(pl.mode === 'move' ? 'Move writes each frame to the library, checks it, then sends the original to the system Trash.' : 'Copy writes the frames to the library and leaves the originals where they are. It needs ' + gb + ' GB.')}</span>`)}
      ${planRow('folder', 'Destination', `${esc(LOCS[0].name)} · ${esc(LOCS[0].path)}`, `Calibration frames go to ${esc(LOCS[1].path)}`)}
      ${planRow('calibration', 'Calibration', kw([[cal[0] === inc.length ? 'ok' : 'no', `Dark ${cal[0]}/${inc.length}`], [cal[1] === inc.length ? 'ok' : 'no', `Flat ${cal[1]}/${inc.length}`], [cal[2] === inc.length ? 'ok' : 'no', `Bias ${cal[2]}/${inc.length}`]]), 'sessions with a matching master')}</tbody></table>`;
    foot = `<span class="summary"></span>${pl.running ? '<button class="btn" aria-disabled="true">Back</button><button class="btn btn-primary" aria-disabled="true">Importing…</button>' : pl.done ? '<button class="btn btn-quiet" data-a="pop">Finish</button><button class="btn" data-a="plopens">Open in Sessions</button><button class="btn btn-primary" data-a="plstep" data-arg="project">Next</button>' : `<button class="btn" data-a="plstep" data-arg="review">Back</button><button class="btn btn-primary" data-a="plgo">Import ${plural(inc.length, 'session')}</button>`}`;
  }
  return dlg({ id: 'pipeline', size: 'l', title: 'Import', pre: stepper(pl.step), body, foot, parent, child, back: P.stack.length > 1 && P.stack.indexOf('pipeline') > 0 ? 'New project' : '' });
}
function evValuesLite(s) {
  const T = TARGETS[s.t], ok = { p: `0.8′ from ${T.name} centre`, s: 'Solved, 1.1″/px', o: `OBJECT “${T.long}”` }, names = { p: 'Pointing', s: 'Plate solve', o: 'Object name' };
  const svg = (k) => `<svg viewBox="0 0 16 16" aria-hidden="true">${EVI2[k]}</svg>`;
  return ['o', 'p', 's'].map((k) => ({ k, st: s.ev[k], name: names[k], svg: svg(k), text: s.ev[k] === 1 ? ok[k] : s.ev[k] === -1 ? 'disagrees' : 'no data' }));
}
const EVI2 = { p: '<path d="M8 1.5l3.5 12.5L8 11.5 4.5 14z"/>', s: '<circle cx="3.5" cy="4" r="1.2"/><circle cx="8.5" cy="7" r="1.2"/><circle cx="12.5" cy="3.5" r="1.2"/><circle cx="10" cy="12.5" r="1.2"/><path d="M4.6 4.5l2.8 2M9.6 6.5l2.2-2.2M8.9 8.1l.8 3.2"/>', o: '<path d="M8 14.5s4.5-4.2 4.5-8a4.5 4.5 0 0 0-9 0c0 3.8 4.5 8 4.5 8z"/><circle cx="8" cy="6.5" r="1.6"/>' };

/* New project dialog: newproject9.js */
/* ================= Save rig + Filter definitions ================= */
const PALETTE = ['#d6d2ca', '#b82a2a', '#25803a', '#2f5fd0', '#c9a227', '#e0742c', '#2fb3c9', '#8a5ad0', '#d65a9b', '#6b7280'];
export const FILT = { L: { aliases: ['Lum', 'Luminance'] }, R: { aliases: ['Red'] }, G: { aliases: ['Green'] }, B: { aliases: ['Blue'] }, Ha: { aliases: ['H-alpha', 'Hydrogen alpha', 'Halpha'] }, OIII: { aliases: ['O3', 'Oxygen III'] }, SII: { aliases: ['S2', 'Sulphur II'] } };
const UNMAPPED = { 'UV/IR Cut': 1 };
const autoColors = ['#8a5ad0', '#d65a9b', '#6b7280', '#2fb3c9'];
['Astro', 'Duo-Band'].forEach((n, i) => { FILT[n] = { aliases: [], auto: true }; });
const css3 = () => { let el = document.getElementById('filt3a'); if (!el) { el = document.createElement('style'); el.id = 'filt3a'; document.head.appendChild(el); } return el; };
const ink = (hex) => { const n = parseInt(hex.slice(1), 16), l = (0.299 * (n >> 16) + 0.587 * ((n >> 8) & 255) + 0.114 * (n & 255)) / 255; return l > 0.6 ? '#1d1a16' : '#fff'; };
function defFilter(name, color) {
  if (!FILTERS[name]) FILTERS[name] = 'u' + (++ST.seq);
  FILT[name] ||= { aliases: [] };
  if (!FILT[name].color) { FILT[name].auto = !color; FILT[name].color = color || autoColors[ST.seq % autoColors.length]; }
  applyFilterStyles();
}
function setFilter(name, o) { FILT[name] ||= { aliases: [] }; Object.assign(FILT[name], o, { auto: false }); applyFilterStyles(); }
function applyFilterStyles() {
  css3().textContent = Object.entries(FILT).filter(([n, f]) => f.color && FILTERS[n]).map(([n, f]) => `.fl-${FILTERS[n]}{--fb:${f.color};--fi:${ink(f.color)}}`).join('\n');
}
const swatchOf = (name) => FILT[name] && FILT[name].color;
/* The rig draft: camera, telescope and filters. Camera and telescope come from the library's equipment, or are new (from the headers, or typed). */
const CAMERAS = ['ZWO ASI2600MM Pro', 'ZWO ASI294MC Pro', 'ZWO ASI120MM Mini', 'Poseidon-C PRO'];
const TELESCOPES = ['Celestron C925', 'Celestron C925 HS', 'APO 120', 'Askar 71F'];
const RIGD = { key: '', cam: 'ZWO ASI2600MM Pro', tel: 'hdr', camTxt: '', telTxt: '', flt: new Set(), name: '' };
const DEFAULT_FILTERS = ['L', 'R', 'G', 'B', 'Ha', 'OIII', 'SII'];
export function saveRigDlg3(P, parent, child, dlg) {
  const imp = [...P.stack, ...(P.held || []).map((h) => h.id)].includes('pipeline') && P.pl && P.pl.step === 'review';
  const key = imp ? 'imp' : 'new';
  if (RIGD.key !== key) Object.assign(RIGD, imp ? { key, cam: 'hdr', tel: 'hdr', camTxt: '', telTxt: '', flt: new Set(['Astro', 'Duo-Band']), name: 'Dwarf 3' } : { key, cam: 'ZWO ASI2600MM Pro', tel: 'hdr', camTxt: '', telTxt: '', flt: new Set(DEFAULT_FILTERS), name: 'APO 120 + ASI2600MM Pro' });
  const hdrCam = imp ? 'Dwarf 3 tele' : 'ZWO ASI2600MM Pro', hdrTel = imp ? 'Dwarf 3' : 'APO 120';
  const hdr = imp ? [['INSTRUME', 'Dwarf 3 tele'], ['TELESCOP', 'Dwarf 3'], ['FOCALLEN', '150'], ['XPIXSZ', '2.0']] : [['INSTRUME', 'ZWO ASI2600MM Pro'], ['TELESCOP', 'APO 120'], ['FOCALLEN', '840'], ['XPIXSZ', '3.76']];
  const sel = (what, list, cur, hdrName, txt) => {
    const inLib = list.includes(hdrName);
    const opts = list.map((n) => `<option value="${esc(n)}" ${cur === n ? 'selected' : ''}>${esc(n)}</option>`).join('');
    return `<select class="input" data-chg="rig${what}" aria-label="${what === 'cam' ? 'Camera' : 'Telescope'}"><optgroup label="In your equipment">${opts}</optgroup><optgroup label="New">${inLib ? '' : `<option value="hdr" ${cur === 'hdr' ? 'selected' : ''}>${esc(hdrName)} (from the headers)</option>`}<option value="custom" ${cur === 'custom' ? 'selected' : ''}>Add another…</option></optgroup></select>${cur === 'custom' ? `<label class="input" style="margin-top:4px"><input data-live="rig${what}txt" value="${esc(txt)}" placeholder="Name of the ${what === 'cam' ? 'camera' : 'telescope'}" aria-label="New ${what === 'cam' ? 'camera' : 'telescope'} name" autocomplete="off"></label>` : ''}`;
  };
  const isNewCam = RIGD.cam === 'hdr' || RIGD.cam === 'custom', isNewTel = RIGD.tel === 'hdr' || RIGD.tel === 'custom';
  const body = `<dl class="kv t-data" style="font-size:12px">${hdr.map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join('')}</dl>
  <div class="field"><span class="field-label">Rig name</span><label class="input"><input data-live="rigname" value="${esc(RIGD.name)}" aria-label="Rig name"></label><span class="field-msg"></span></div>
  <div class="field"><span class="field-label">The rig is</span><div class="rigbox"><span class="t-meta">Camera</span><div>${sel('cam', CAMERAS, RIGD.cam, hdrCam, RIGD.camTxt)}${isNewCam ? '<span class="t-meta">New: added to your equipment</span>' : ''}</div><span class="t-meta">Telescope</span><div>${sel('tel', TELESCOPES, RIGD.tel, hdrTel, RIGD.telTxt)}${isNewTel ? '<span class="t-meta">New: added to your equipment</span>' : ''}</div><span class="t-meta">Filters</span><div class="row-flex" style="gap:6px;flex-wrap:wrap">${[...RIGD.flt].map((f) => fl(f)).join('') || '<span class="t-3">None</span>'}<span style="flex:1"></span>${btn('Edit filters…', 'filters', { k: 'btn-sm', i: 'sliders' })}</div></div></div>`;
  return dlg({ id: 'saverig', size: 's', title: 'Save rig', sub: '', body, foot: `<span class="summary"></span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="rigok">Save rig</button>`, parent, child, back: P.stack.length > 1 ? 'Back' : '' });
}
export function filtersDlg(P, parent, child, dlg) {
  const names = Object.keys(FILT), onRig = [...P.stack, ...(P.held || []).map((h) => h.id)].includes('saverig');
  const row = (n) => {
    const f = FILT[n], cur = swatchOf(n), kind = f.auto ? 'Automatic colour' : FILTERS[n] && DEFAULT_FILTERS.includes(n) ? 'Default' : 'Yours';
    return `<tr>${onRig ? `<td class="c-check"><label class="check"><input type="checkbox" data-chg="frigf" data-arg="${esc(n)}" aria-label="${esc(n)} is on this rig" ${RIGD.flt.has(n) ? 'checked' : ''}></label></td>` : ''}<td><span class="fl ${FILTERS[n] ? 'fl-' + FILTERS[n] : ''}">${esc(n)}</span><div class="t-meta">${kind}</div></td><td><span class="swatches">${PALETTE.map((c) => `<button class="sw3a${cur && cur.toLowerCase() === c ? ' on' : ''}" style="background:${c}" data-a="fcolor" data-arg="${esc(n)}|${c}" aria-label="Colour ${c}"></button>`).join('')}<input type="color" class="hex" value="${cur || '#cccccc'}" data-chg="fhex" data-arg="${esc(n)}" aria-label="Custom colour for ${esc(n)}"></span></td><td><span class="row-flex" style="gap:4px;flex-wrap:wrap">${f.aliases.map((a) => `<span class="pill">${esc(a)}<button data-a="falias" data-arg="${esc(n)}|${esc(a)}" aria-label="Remove alias">${sm('x')}</button></span>`).join('')}<input class="alias-in" data-chg="falias" data-arg="${esc(n)}" placeholder="Add alias" aria-label="Add alias for ${esc(n)}"></span></td></tr>`;
  };
  const un = Object.keys(UNMAPPED);
  const detected = un.length ? `<div class="detected"><h3>Detected filters</h3><div class="t-meta" style="margin-bottom:6px">Found in your files, and not matched to any filter yet. Add each as an alias of a filter, or as a new filter.</div>${un.map((u) => `<div class="row-flex" style="gap:8px;margin-top:4px"><span class="pill">${esc(u)}</span><select class="input" style="height:26px;width:200px" data-chg="fmapsel" data-arg="${esc(u)}" aria-label="Add ${esc(u)} as an alias of"><option value="">Add as alias of…</option>${names.map((n) => `<option>${esc(n)}</option>`).join('')}</select>${btn('Add as new filter', 'fnew', { arg: u, k: 'btn-sm' })}</div>`).join('')}</div>` : '';
  const body = `${detected}<table class="tbl dense ftbl"><colgroup>${onRig ? '<col style="width:44px">' : ''}<col style="width:140px"><col style="width:40%"><col></colgroup><thead><tr>${onRig ? '<th class="c-check" aria-label="On this rig"></th>' : ''}<th>Filter</th><th>Colour</th><th>Aliases</th></tr></thead><tbody>${names.map(row).join('')}</tbody></table>`;
  return dlg({ id: 'filters3a', size: 'l', title: onRig ? 'Filters on this rig' : 'Filters', body, foot: `<span class="summary">${kw([['ok', onRig ? `${RIGD.flt.size} of ${names.length} filters on this rig` : `${names.length} filters`]])}</span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="filtok">${onRig ? 'Done' : 'Save filters'}</button>`, parent, child, back: 'Save rig' });
}
export function confirmDlg(P, parent, child, dlg) {
  const c = P.cf || { verb: 'trash', ids: [] }, n = c.ids.length, w = plural(n, 'session');
  const trash = c.verb === 'trash';
  return dlg({ id: 'confirm3a', size: 's', title: trash ? `Move ${w} to the Trash?` : `Remove ${w} from the library?`, body: `<p>${trash ? 'The frames move to the system Trash. Projects lose these sessions.' : 'The sessions leave the library and your files are not touched. A later scan of a library folder that still holds the files adds them back. To keep them out of the library for good, retire them instead.'}</p>`, foot: `<span class="summary"></span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary${trash ? ' btn-danger' : ''}" data-a="s3confirm">${trash ? 'Move to Trash' : 'Remove'}</button>`, parent, child });
}

/* ================= global entry for New project ================= */
window.PV_newProject = (targetId) => {
  const el = document.querySelector('.pane');
  if (!el || !el._p) return false;
  const P = el._p;
  P.menu = null; P.np = { name: '', target: ensureTarget(targetId) || '', tq: '', rigs: new Set(), tried: false, open: false, ses: new Set() };
  P.stack = P.stack.filter((x) => x !== 'newproject'); pushOv(P, 'newproject');
  paint(el);
  return true;
};
export function afterPaint(el) { el.querySelectorAll('input[data-ind]').forEach((i) => { i.indeterminate = true; }); }
applyFilterStyles();
