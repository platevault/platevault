/* Iteration 4A: Session detail, Add sessions (XL, on the overlay stack), Edit Project (L, draft restored), Add library folder (on the stack),
   overlay depth rule (at most two layers), state frames (loading, empty, error) and the Sessions keyboard.
   Owned by worker 4A. Module-level state persists across routes until the page reloads. */
import { FILTERS, RIGS, TARGETS, SESSIONS, NIGHTS, mins, fmtMin, fsMeta } from './data.js';
import { sm, esc, fl, ball, btn, tname, evi, evLegendBtn, kw, cal3, shell, folderPicker, paint } from './app.js';
import { PROJECTS, ST, help, setTarget, doVerb, initPl, tsearch, ensureTarget } from './screens3a.js';
import { tgtOptions, comboAttrs, twarn } from './tgtbox.js';
import { sessionDetail9 } from './session9.js';

const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + 's'}`;

/* ================= the Project being edited (single mock Project) ================= */
export const PRJ = { name: 'Crab LRGB', target: 'm1', goals: { L: 10, R: 10, G: 10, B: 10 }, folder: '/Users/sjors/Projects/Crab LRGB', rig: 'c', state: 'Open' };
const S4 = { epDraft: null, back: null };
export const lastBack = () => { const b = S4.back; S4.back = null; return b; };

/* ================= state frames: loading, empty, error ================= */
export const frame = (kind, icon, title, detail, actions = '') => `<div class="state-frame is-${kind}" role="${kind === 'error' ? 'alert' : 'status'}">${sm(icon)}<div class="t-strong">${title}</div>${detail ? `<div class="t-meta">${detail}</div>` : ''}${actions ? `<div class="row-flex" style="gap:8px;justify-content:center">${actions}</div>` : ''}</div>`;
export const skeleton = (rows = 8, cols = 7) => `<div class="skel" aria-busy="true" aria-label="Loading"><div class="skel-row head">${'<i></i>'.repeat(cols)}</div>${Array.from({ length: rows }, (_, r) => `<div class="skel-row">${Array.from({ length: cols }, (_, c) => `<i style="width:${40 + ((r * 13 + c * 29) % 50)}%"></i>`).join('')}</div>`).join('')}</div>`;

/* ================= overlay stack with a depth of two ================= */
/* A third layer replaces the middle one. It is held and comes back when the new layer closes. */
export function pushOv(P, id) {
  P.held ||= [];
  if (P.stack.length >= 2) P.held.push({ child: id, id: P.stack.pop() });
  P.stack.push(id);
}
export function popOv(P) {
  const top = P.stack.pop(), h = (P.held || []).at(-1);
  if (h && h.child === top) { P.held.pop(); P.stack.push(h.id); }
  return top;
}
const locDirty = (P) => !!(P.fp.loc?.path || P.loc.name);
const asDirty = (P) => !!(P.asSel || P.asTarget || P.search);
/* Close the top layer. A form with changes asks first; New project and Edit Project keep a draft instead. */
export function closeTop(P) {
  const top = P.stack.at(-1);
  if (top === 'location' && locDirty(P)) { pushOv(P, 'discard'); return; }
  if (top === 'addsessions' && asDirty(P)) { pushOv(P, 'discard'); return; }
  if (top === 'editproject') { const d = epDirty(P); S4.epDraft = d ? { ...P.ep, goals: { ...P.ep.goals }, folder: P.fp.ep?.path ?? P.ep.folder, restored: false } : null; }
  if (top === 'newproject' && P.np && (P.np.name || P.np.rigs.size || P.np.target || (P.ts && P.ts.np && P.ts.np.sel.length))) P.npDraft = P.np;
  P.menu = null;
  popOv(P);
}
export function discardOk(P) {
  const under = P.stack.at(-2);
  P.stack.pop();
  if (under === 'location') { P.fp.loc = { path: '' }; P.loc = { role: 'Captures', name: '', touched: false }; }
  if (under === 'addsessions') { P.asPend = null; P.asSel = null; P.asTarget = null; P.search = ''; P.asGroupSet = false; P.tokens = defaultTokens(); }
  P.stack.pop(); P.held = []; P.menu = null;
}

/* ================= Session detail ================= */
const evShort = (s) => {
  const T = TARGETS[s.t], v = s.ev, note = s.note || '';
  return {
    p: v.p === 1 ? ['ok', '0.8′ from the centre'] : v.p === -1 ? ['no', `${/Pointing/.test(note) ? '1.1°' : '0.9°'} from the centre, limit 0.4°`] : ['na', 'no pointing'],
    f: v.f === 1 ? ['ok', `fits ${'34.4′ × 23.0′'}`] : v.f === -1 ? ['no', note || 'rotation differs'] : ['na', 'no field without a solve'],
    s: v.s === 1 ? ['ok', '1.1″/px'] : v.s === -1 ? ['no', 'solved centre outside the Target'] : ['na', 'not solved'],
    o: v.o === 1 ? ['ok', `“${T.long}”`] : v.o === -1 ? ['no', 'names another Target'] : ['na', s.src === 'folder' ? `folder name “${T.name}”` : 'no OBJECT'],
  };
};
const EVNAME = { p: 'Pointing', f: 'Field', s: 'Plate solve', o: 'Object' };
const calText = (s) => ['Dark', 'Flat', 'Bias'].map((n, i) => [s.cal[i], s.cal[i] === 'ok' ? `<b>${n}</b> ${['master 2026-12-01 · 100 · −10°', 'master 2026-12-12', 'master 2026-11-20'][i]}` : s.cal[i] === 'no' ? `<b>${n}</b> missing` : `<b>${n}</b> not needed`]);
const visibleIds = () => SESSIONS.filter((s) => !s.ret).map((s) => s.id);
/* Frames of a session. s.fx holds the owner's per-frame choices (1 usable, 0 unusable) over the generated default. */
export const frameList = (s) => Array.from({ length: s.frames }, (_, i) => ({ i, n: `${s.f}_${s.exp}s_${String(i + 1).padStart(3, '0')}.fit`, t: `${21 + Math.floor(i / 6)}:${String((10 + i * 6) % 60).padStart(2, '0')}`, hfr: (2.1 + ((i * 7) % 5) / 10).toFixed(1), ok: s.fx && s.fx[i] !== undefined ? s.fx[i] : s.frames > 3 && i === 2 ? 0 : 1 }));
/* Iteration 9A: Session detail moved to session9.js (stepper, frame viewer, calibration picker). The old body stays below, unused. */
export const setBack = (id) => { S4.back = { id }; };
export function sessionDetail4(P) { return sessionDetail9(P); }
export function sessionDetailOld(P) {
  const s = SESSIONS.find((x) => x.id === P.id);
  const back = `<nav class="crumbs"><a href="#/sessions/${ST.grp || 'night'}">Sessions</a>${sm('chevron-right')}</nav>`;
  if (!s) return shell(P, 'sessions', `${back} Session`, '', `<div class="page">${frame('empty', 'info', 'This session is not in the library', 'It was removed or the link is old.', btn('Back to Sessions', 'goto', { arg: '#/sessions/night', k: 'btn-primary btn-sm' }))}</div>`);
  S4.back = { id: s.id };
  const confirmed = P.confirmed.has(s.id) || s.conf, mis = Object.values(s.ev).includes(-1) || s.src === 'folder';
  const needs = s.state === 'review' && !confirmed && (mis || s.unconf);
  const E = evShort(s), keys = Object.keys(E).sort((a, b) => (E[a][0] === 'no' ? 0 : E[a][0] === 'na' ? 1 : 2) - (E[b][0] === 'no' ? 0 : E[b][0] === 'na' ? 1 : 2));
  const n = keys.filter((k) => E[k][0] === 'ok').length;
  const frames = frameList(s);
  if (P.fselId !== s.id) { P.fselId = s.id; P.fsel = new Set(); }
  const fsel = (P.fsel ||= new Set());
  const bad = frames.filter((f) => !f.ok).length;
  const ids = visibleIds(), ix = ids.indexOf(s.id);
  const rigSaved = ST.saved.has(s.rig);
  const strip = `<div class="dstrip"><span class="row-flex">${fl(s.f)}<b>${s.exp} s</b></span><span>${s.night}</span><span>${plural(s.frames, 'frame')} · ${fmtMin(mins(s))}</span><span class="trunc">${rigSaved ? '' : sm('warning')}${esc(RIGS[s.rig])}</span>${s.pn ? `<a class="tlink" href="#/project/tabs">${sm('projects')}${esc(s.pn)}</a>` : '<span class="t-3">No Project</span>'}${s.q === 'good' ? '<span class="status">' + sm('check') + 'Good</span>' : s.q === 'bad' ? '<span class="status status-warn">' + sm('x') + 'Bad</span>' : ''}${s.rej ? '<span class="status status-quiet">' + sm('ban') + 'Rejected</span>' : ''}${s.ret ? '<span class="status status-quiet">' + sm('archive') + 'Retired</span>' : ''}<span class="grow"></span><span class="t-meta">${ix + 1} of ${ids.length}</span>${btn('', 'sprev4', { k: 'btn-sm btn-quiet btn-icon', i: 'chevron-left', tip: 'Previous session' })}${btn('', 'snext4', { k: 'btn-sm btn-quiet btn-icon', i: 'chevron-right', tip: 'Next session' })}</div>`;
  const evLine = `<span class="kw dkw">${keys.map((k) => `<span class="${E[k][0]}" data-tip="${esc(EVNAME[k])}: ${E[k][0] === 'ok' ? 'agrees' : E[k][0] === 'no' ? 'disagrees' : 'no data'}">${sm(E[k][0] === 'ok' ? 'check' : E[k][0] === 'no' ? 'x' : 'minus')}<b>${EVNAME[k]}</b> ${esc(E[k][1])}</span>`).join('')}</span>`;
  const verdict = s.state === 'stack' ? '<span class="t-meta">Stacked output</span>' : needs ? `<span class="status status-warn">${sm('warning')}Needs a Target</span>` : confirmed ? '<span class="t-meta">Confirmed</span>' : '<span class="tag-auto">Auto</span>';
  const target = `<section class="section dsec"><div class="row-flex dhead"><h2>Target</h2><b>${esc(tname(s.t))}</b><span class="t-3">${esc(TARGETS[s.t].long)}</span>${verdict}<span class="t-meta">${n} of 4 agree</span>${help('Pointing, field, plate solve and object name are checked against the Target. A Target is confirmed automatically when all four agree.')}<span class="grow"></span>${needs ? btn('Use ' + tname(s.t), 'confirmone', { arg: s.id, k: 'btn-sm btn-primary', i: 'check' }) : ''}${!needs && s.state !== 'stack' && !s.manual && !confirmed ? btn('Undo', 's4undo', { arg: s.id, k: 'btn-sm btn-quiet', i: 'undo' }) : ''}</div>${evLine}</section>`;
  const rigCal = `<section class="section dsec"><div class="row-flex dhead"><h2>Rig and calibration</h2>${rigSaved ? '' : btn('Save rig…', 'push', { arg: 'saverig', k: 'btn-sm' })}</div><span class="kw dkw"><span class="${rigSaved ? 'ok' : 'no'}">${sm(rigSaved ? 'check' : 'x')}<b>Rig</b> ${esc(RIGS[s.rig])}${rigSaved ? '' : ' (not saved)'}</span>${calText(s).map(([st, t]) => `<span class="${st}">${sm(st === 'ok' ? 'check' : st === 'no' ? 'x' : 'minus')}${t}</span>`).join('')}</span>${s.note ? `<div class="t-meta" style="margin-top:4px">${esc(s.note)}</div>` : ''}</section>`;
  const after = `<section class="section dsec"><div class="row-flex dhead"><h2>After the Target</h2><span class="kw dkw">${kw([[needs ? 'no' : 'ok', 'Target'], [bad ? 'no' : 'ok', 'Review frames'], [s.cal[1] === 'no' ? 'no' : 'ok', 'Calibrate'], [s.pn ? 'ok' : 'na', 'Project'], ['na', 'Process']])}</span></div></section>`;
  const nsel = fsel.size, allSel = frames.length && fsel.size === frames.length;
  const fbar = `<div class="row-flex fbar" role="toolbar" aria-label="Frame actions"><span class="t-meta">${nsel ? plural(nsel, 'frame') + ' selected' : 'Select frames to mark them'}</span>${btn('Mark unusable', 'fmark', { arg: 'bad', k: 'btn-sm', i: 'x', dis: !nsel, tip: nsel ? '' : 'Select frames first' })}${btn('Mark usable', 'fmark', { arg: 'good', k: 'btn-sm', i: 'check', dis: !nsel, tip: nsel ? '' : 'Select frames first' })}${nsel ? btn('Clear', 'fclear', { k: 'btn-sm btn-quiet' }) : ''}</div>`;
  const frameSec = `<section class="section dsec"><div class="row-flex dhead"><h2>Frames</h2><span class="kw dkw">${kw([['ok', `${s.frames - bad} usable`], ...(bad ? [['no', `${bad} unusable`]] : [])])}</span>${s.id === 's1' ? btn('Duplicates (2)', 'push', { arg: 'dups', i: 'copy', k: 'btn-sm' }) : ''}</div>${fbar}<div class="table-wrap dframes"><table class="tbl dense tbl-plain"><thead><tr><th class="c-check"><label class="check"><input type="checkbox" data-chg="fall" aria-label="Select all frames" ${allSel ? 'checked' : ''}></label></th><th>File</th><th style="width:70px">Time</th><th class="num" style="width:60px">HFR</th><th style="width:100px">Usable</th><th style="width:130px"></th></tr></thead><tbody>${frames.map((f) => `<tr class="${fsel.has(f.i) ? 'is-selected' : ''}"><td class="c-check"><label class="check"><input type="checkbox" data-chg="fsel" data-arg="${f.i}" aria-label="Select ${f.n}" ${fsel.has(f.i) ? 'checked' : ''}></label></td><td class="t-data">${f.n}</td><td>${f.t}</td><td class="num">${f.hfr}</td><td>${f.ok ? '<span class="status">' + sm('check') + 'Yes</span>' : '<span class="status status-warn">' + sm('x') + 'No</span>'}</td><td>${btn(f.ok ? 'Mark unusable' : 'Mark usable', 'fmark', { arg: (f.ok ? 'bad:' : 'good:') + f.i, k: 'btn-sm btn-quiet' })}</td></tr>`).join('')}</tbody></table></div></section>`;
  const frameSecOld = `<section class="section dsec"><div class="row-flex dhead"><h2>Frames</h2><span class="kw dkw">${kw([['ok', `${s.frames - bad} usable`], ...(bad ? [['no', `${bad} blurred`]] : [])])}</span>${s.id === 's1' ? btn('Duplicates (2)', 'push', { arg: 'dups', i: 'copy', k: 'btn-sm' }) : ''}</div><div class="table-wrap dframes"><table class="tbl dense tbl-plain"><thead><tr><th>File</th><th style="width:70px">Time</th><th class="num" style="width:60px">HFR</th><th style="width:90px">Usable</th></tr></thead><tbody>${frames.map((f) => `<tr><td class="t-data">${f.n}</td><td>${f.t}</td><td class="num">${f.hfr}</td><td>${f.ok ? '<span class="status">' + sm('check') + 'Yes</span>' : '<span class="status status-warn">' + sm('x') + 'Blurred</span>'}</td></tr>`).join('')}</tbody></table></div></section>`;
  const hdr = `<aside class="panel dside"><div class="t-label">Header</div><dl class="kv t-data" style="font-size:12px">${[['OBJECT', s.src === 'folder' ? '—' : tname(s.t)], ['TELESCOP', 'C925'], ['INSTRUME', s.rig === 'd' ? 'Dwarf 3' : 'ASI2600MM'], ['FILTER', s.f], ['EXPTIME', s.exp], ['GAIN', 100], ['SET-TEMP', '−10'], ['DATE-OBS', s.night]].map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join('')}</dl></aside>`;
  const acts = `${s.pn ? btn('Open in project', 'goto', { arg: '#/project/tabs', k: 'btn-sm', i: 'projects' }) : btn('Open in project', 'noop', { k: 'btn-sm', i: 'projects', dis: true, tip: 'Not in a Project' })}${btn('Set Target', 's3menu', { arg: s.id + ':target', k: 'btn-sm', i: 'targets' })}${s.rej ? btn('Restore', 's4verb', { arg: 'unreject:' + s.id, k: 'btn-sm', i: 'undo' }) : btn('Reject', 's4verb', { arg: 'reject:' + s.id, k: 'btn-sm', i: 'ban' })}${s.ret ? btn('Restore', 's4verb', { arg: 'unretire:' + s.id, k: 'btn-sm', i: 'undo' }) : btn('Retire', 's4verb', { arg: 'retire:' + s.id, k: 'btn-sm', i: 'archive' })}<button class="btn btn-quiet btn-icon btn-sm" data-a="s3menu" data-arg="${s.id}" aria-label="More actions" data-tip="More">${sm('more')}</button>`;
  const body = `${strip}<div class="dgrid"><div class="dmain">${target}${rigCal}${after}${frameSec}</div>${hdr}</div>`;
  return shell(P, 'sessions', `${back} ${esc(tname(s.t))} ${fl(s.f)} <span class="t-meta">${s.night}</span>`, acts, body);
}

/* ================= Add sessions (XL) ================= */
export const FIELDS = {
  target: { label: 'Target', ops: ['is', 'is not'], vals: () => Object.values(TARGETS).map((t) => t.name), get: (s) => tname(s.t) },
  filter: { label: 'Filter', ops: ['is', 'is not'], vals: () => Object.keys(FILTERS), get: (s) => s.f },
  night: { label: 'Night', ops: ['is', 'is not'], vals: () => NIGHTS, get: (s) => s.night },
  rig: { label: 'Rig', ops: ['is', 'is not'], vals: () => Object.values(RIGS), get: (s) => RIGS[s.rig] },
  exposure: { label: 'Exposure (s)', ops: ['is', 'at least', 'at most'], num: true, vals: () => [], get: (s) => s.exp },
  frames: { label: 'Frames', ops: ['at least', 'at most'], num: true, vals: () => [], get: (s) => s.frames },
  calibration: { label: 'Calibration', ops: ['is'], vals: () => ['Complete', 'Missing flats', 'Missing darks'], get: (s) => (s.cal.includes('no') ? (s.cal[1] === 'no' ? 'Missing flats' : 'Missing darks') : 'Complete') },
};
export const defaultTokens = () => [{ f: 'target', op: 'is', v: tname(PRJ.target) }, { f: 'rig', op: 'is', v: RIGS[PRJ.rig] }];
export const tokDefault = (f) => ({ f, op: FIELDS[f].ops[0], v: FIELDS[f].num ? '' : FIELDS[f].vals()[0] });
function tokMatch(t, s) {
  const F = FIELDS[t.f], v = F.get(s);
  if (F.num) { const n = Number(t.v); return t.op === 'is' ? v === n : t.op === 'at least' ? v >= n : v <= n; }
  return t.op === 'is not' ? String(v) !== t.v : String(v) === t.v;
}
const pool = () => SESSIONS.filter((s) => !s.pn && !s.ret && !s.rej && s.state !== 'stack');
export function asResults(P) {
  let r = pool();
  r = r.filter((s) => P.tokens.every((t) => tokMatch(t, s)));
  if (P.search) r = r.filter((s) => (tname(s.t) + s.f + s.night).toLowerCase().includes(P.search.toLowerCase()));
  return r;
}
/* Group by is remembered across openings (localStorage pv-as-group); the old variants B and C only differed by its starting value. */
const LASTG = () => { try { const v = localStorage.getItem('pv-as-group'); return v === 'night' ? 'night' : 'none'; } catch (e) { return 'none'; } };
const asGroup = (P) => (P.asGroupSet ? P.asGroup : LASTG());
const asSelected = (P, r) => (P.asSel ? r.filter((s) => P.asSel.has(s.id)) : r);
function asTable(P, r) {
  const sel = P.asSel || new Set(r.map((s) => s.id)), g = asGroup(P);
  const row = (s) => `<tr class="${sel.has(s.id) ? 'is-selected' : ''}"><td class="c-check"><label class="check"><input type="checkbox" data-chg="assel" data-arg="${s.id}" aria-label="Select session" ${sel.has(s.id) ? 'checked' : ''}></label></td><td>${s.night}</td><td>${fl(s.f)} <span class="t-3">${s.exp} s${s.fr ? ' · ' + s.fr : ''}</span></td><td class="num">${s.frames}</td><td class="num">${fmtMin(mins(s))}</td><td>${P.asTarget ? esc(TARGETS[P.asTarget].name) : tname(s.t)} ${evi(s.ev, s.src, null, s.id)}</td><td class="trunc">${esc(RIGS[s.rig])}</td><td>${cal3(s.cal)}</td></tr>`;
  let tb = '';
  if (g !== 'none') {
    const key = (s) => s.night;
    for (const k of [...new Set(r.map(key))]) { const gr = r.filter((s) => key(s) === k); tb += `<tr class="group"><td colspan="8"><div class="group-line"><span class="group-title">${esc(k)}</span><span class="group-meta">${plural(gr.length, 'session')} · ${gr.reduce((a, s) => a + s.frames, 0)} frames · ${[...new Set(gr.map((s) => s.f))].map(ball).join(' ')}</span></div></td></tr>` + gr.map(row).join(''); }
  } else tb = r.map(row).join('');
  const all = r.length && r.every((s) => sel.has(s.id)), some = r.some((s) => sel.has(s.id));
  const empty = `<tr><td colspan="8">${frame('empty', 'search', 'No sessions match', 'Remove a filter or search for something else.', btn('Reset filters', 'resettok', { k: 'btn-sm', i: 'refresh' }))}</td></tr>`;
  return `<div class="table-wrap" style="flex:1;min-height:0"><table class="tbl dense"><thead><tr><th class="c-check"><label class="check"><input type="checkbox" data-chg="assall" aria-label="Select all" ${all ? 'checked' : ''} ${some && !all ? 'data-ind="1"' : ''}></label></th><th style="width:100px">Night</th><th style="width:124px">Session</th><th class="num" style="width:68px">Frames</th><th class="num" style="width:72px">Integr.</th><th style="width:170px">Target</th><th style="width:150px">Rig</th><th>Calibration</th></tr></thead><tbody>${tb || empty}</tbody></table></div>`;
}
function tokBar(P) {
  return `<div class="tokbar">${P.tokens.map((t, i) => `<span class="tok" data-a="edittok" data-arg="${i}">${FIELDS[t.f].label}<span class="op">${t.op}</span>${esc(t.v)}<button data-a="rmtok" data-arg="${i}" aria-label="Remove filter">${sm('x')}</button></span>`).join('')}<button class="btn btn-sm btn-quiet" data-a="addtok">${sm('plus')}Add filter${sm('chevron-down')}</button><input class="free" data-chg="search" value="${esc(P.search)}" placeholder="Search" aria-label="Search"><button class="btn btn-sm btn-quiet" data-a="resettok">${sm('refresh')}Reset</button></div>`;
}
/* Picking one Target for sessions of other Targets asks first, in a fold-out panel under the Target bar. */
export function asPick(P, arg) {
  if (arg) ensureTarget(arg);
  const others = asSelected(P, asResults(P)).filter((s) => s.t !== arg);
  if (!arg || !others.length) { P.asTarget = arg || null; P.asPend = null; } else P.asPend = { t: arg };
}
function asPendHtml(P, sel) {
  const t = P.asPend.t, others = sel.filter((s) => s.t !== t), by = {};
  others.forEach((s) => { by[tname(s.t)] = (by[tname(s.t)] || 0) + 1; });
  return twarn({ title: `${plural(others.length, 'selected session')} ${others.length === 1 ? 'is' : 'are'} not ${esc(tname(t))} (${Object.entries(by).map(([k, n]) => `${n} of ${esc(k)}`).join(', ')})`, sub: 'Replaces their Target match with a manual choice. Undo available.',
    foot: `<button class="btn btn-sm" data-a="aspend" data-arg="cancel">Cancel</button><button class="btn btn-sm btn-primary" data-a="aspend" data-arg="set">Set all to ${esc(tname(t))}</button>` });
}
function tgtBar(P, sel, tg) {
  const pend = P.asPend ? asPendHtml(P, sel) : '';
  /* the full Target match of the selection, with larger glyphs: pointing, field, plate solve, object name */
  const evbar = sel.length ? `<span class="evbig" role="group" aria-label="Target match of the selected sessions">${Object.keys(EVNAME).map((k) => { const ag = sel.filter((s) => s.ev[k] === 1).length, bd = sel.filter((s) => s.ev[k] === -1).length; return `<span class="evk">${evi({ [k]: bd ? -1 : ag === sel.length ? 1 : 0 }, '', k)}<span class="evt">${EVNAME[k]} <b>${ag}/${sel.length}</b></span></span>`; }).join('')}</span>` : '';
  const mixed = !P.asTarget && tg.length > 1;
  const state = !sel.length ? '<span class="t-3">None selected</span>' : mixed ? `<span class="val">${sm('warning')}${tg.length} Targets <span class="t-3" style="font-weight:400">${esc(tg.join(', '))}</span></span>` : '';
  const T = tname(PRJ.target);
  /* a plain two-way toggle: no menu inside the dialog */
  const tog = `<span class="seg seg-sm" role="group" aria-label="Target for added sessions"><button data-a="astoggle" data-arg="keep" aria-pressed="${!P.asTarget}">Keep each</button><button data-a="astoggle" data-arg="set" aria-pressed="${!!P.asTarget}">Set all to ${esc(T)}</button></span>`;
  return `<div class="tgtbar${mixed ? ' mixed' : ''}"><span class="lbl">Target</span>${tog}${state}<span style="flex:1"></span>${evbar}${pend}</div>`;
}
function effect(P, sel) {
  const goal = PRJ.goals, have = (f) => SESSIONS.filter((s) => s.pn === PRJ.name && s.f === f && !s.rej).reduce((a, s) => a + mins(s), 0);
  const add = (f) => sel.filter((s) => s.f === f).reduce((a, s) => a + mins(s), 0);
  const bands = Object.keys(goal).map((f) => [f, have(f), add(f), goal[f] * 60]);
  const extra = [...new Set(sel.map((s) => s.f))].filter((f) => !(f in goal));
  const gaps = sel.filter((s) => s.cal.includes('no')).length;
  return `<aside class="aseffect" aria-label="Effect on the Project"><div class="t-label">Effect on ${esc(PRJ.name)} ${help('Hours counted toward each filter goal. Rejected frames never count.')}</div>
  ${bands.map(([f, h, a, g]) => `<div class="eff-row">${fl(f)}<span class="eff-bar fl-${FILTERS[f]}"><i style="width:${Math.min(100, (h / g) * 100)}%"></i><i class="add" style="left:${Math.min(100, (h / g) * 100)}%;width:${Math.min(100 - Math.min(100, (h / g) * 100), (a / g) * 100)}%"></i></span><span class="t-meta eff-n">${a ? '+' + fmtMin(a) : '—'}</span></div>`).join('')}
  ${extra.length ? `<div class="kw dkw">${kw([['na', `${extra.map((f) => f).join(', ')} has no goal`]])}</div>` : ''}
  <div class="kw dkw" style="flex-direction:column;align-items:flex-start">${kw([[sel.length ? 'ok' : 'na', plural(sel.length, 'session')], [gaps ? 'no' : sel.length ? 'ok' : 'na', gaps ? `${plural(gaps, 'session')} without calibration` : 'Calibration complete']])}</div></aside>`;
}
export function asDialog4(P, parent, child, dlg) {
  const r = asResults(P), sel = asSelected(P, r), tg = [...new Set(sel.map((s) => tname(s.t)))];
  const g = asGroup(P);
  const groupSel = `<span class="row-flex as-group" role="group" aria-label="Group by"><span class="t-meta">Group by</span><span class="seg seg-sm">${[['none', 'None'], ['night', 'Night']].map(([v, l]) => `<button data-a="asgroupset" data-arg="${v}" aria-pressed="${g === v}">${l}</button>`).join('')}</span></span>`;
  const control = tokBar(P);
  const bar = `<div class="row-flex as-tools"><div class="grow" style="min-width:0">${control}</div>${groupSel}<span class="t-meta">${plural(r.length, 'match', 'matches')}</span>${evLegendBtn()}</div>`;
  const fr = sel.reduce((a, s) => a + s.frames, 0);
  const pm = P.pmode || 'link', gb = (sel.reduce((x, y) => x + y.frames, 0) * 0.11).toFixed(1);
  const dest = `<div class="tgtbar destbar"><span class="lbl">Folder</span><span class="fchip" data-tip="Fixed after creation">${sm('folder')}<span class="trunc t-data">${esc(PRJ.folder)}</span></span><span class="seg seg-sm" role="group" aria-label="Place files"><button data-a="pmode" data-arg="link" aria-pressed="${pm === 'link'}">${sm('link')}Link</button><button data-a="pmode" data-arg="copy" aria-pressed="${pm === 'copy'}">${sm('copy')}Copy</button></span><span class="t-meta">${pm === 'link' ? '0 B' : gb + ' GB'}</span></div>`;
  const body = `${bar}${tgtBar(P, sel, tg)}${dest}<div class="as-main">${asTable(P, r)}${effect(P, sel)}</div>`;
  const foot = `<span class="summary">${kw([['ok', plural(sel.length, 'session')], ['ok', `${fr} frames`], ['ok', fmtMin(sel.reduce((a, s) => a + mins(s), 0))]])}</span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="addsess" ${sel.length ? '' : 'aria-disabled="true" data-tip="Select sessions first"'}>Add ${plural(sel.length, 'session')}</button>`;
  return dlg({ id: 'addsessions', size: 'xl', title: `Add sessions to ${esc(PRJ.name)}`, body, foot, parent, child });
}

/* ================= Add library folder (on the stack) ================= */
export function locDlg4(P, parent, child, dlg) {
  const st = (P.fp.loc ||= { path: '' });
  const m = fsMeta(st.path), ok = m && !m.err;
  const check = (mm) => { const hit = P.locs.find((l) => mm.path === l.path || mm.path.startsWith(l.path + '/')); return hit ? `This folder is inside ${hit.name}. Choose a folder outside your library folders.` : ''; };
  const picker = folderPicker(P, 'loc', { layout: P.v === 'field' ? 'field' : 'card', check, label: 'Folder' });
  const err = ok && check(m);
  if (ok && !P.loc.touched) P.loc.name = m.name;
  const can = ok && !err && P.loc.name.trim();
  const body = `${picker}<div class="field"><span class="field-label">Role</span><div class="seg">${['Captures', 'Calibration'].map((r) => `<button data-a="role" data-arg="${r}" aria-pressed="${P.loc.role === r}">${r}</button>`).join('')}</div></div>
  <div class="field"><span class="field-label">Display name</span><label class="input ${ok ? '' : 'is-disabled'}"><input data-chg="locname" value="${esc(P.loc.name)}" ${ok ? '' : 'disabled'} placeholder="${ok ? '' : 'Choose a folder first'}"></label></div>`;
  const foot = `<span class="summary">${ok && !err ? kw([['ok', P.loc.role], [m.writable ? 'ok' : 'no', m.writable ? 'Writable' : 'Read-only']]) : ''}</span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="addloc" ${can ? '' : 'aria-disabled="true"'}>Add</button>`;
  return dlg({ id: 'location', size: 's', title: 'Add library folder', body, foot, parent, child });
}

/* ================= Edit Project (L) ================= */
const GOAL_FILTERS = ['L', 'R', 'G', 'B', 'Ha', 'OIII', 'SII'];
const epFresh = () => ({ name: PRJ.name, target: PRJ.target, goals: { ...PRJ.goals }, folder: PRJ.folder, rig: PRJ.rig, state: PRJ.state, tried: false, restored: false });
function epDiff(P) {
  const e = P.ep, d = [];
  if (e.name.trim() !== PRJ.name) d.push(['Name', PRJ.name, e.name.trim() || '—']);
  if (e.target !== PRJ.target) d.push(['Target', tname(PRJ.target), tname(e.target)]);
  const mm = epMismatch(P).length;
  if (mm) d.push(['Sessions', plural(mm, 'session') + ' of another Target', (e.move || 'out') === 'out' ? 'move out of the Project' : 'Target set to ' + tname(e.target)]);
  if (e.rig !== PRJ.rig) d.push(['Rig', RIGS[PRJ.rig], RIGS[e.rig]]);
  if (e.state !== PRJ.state) d.push(['State', PRJ.state, e.state]);
  for (const f of new Set([...Object.keys(PRJ.goals), ...Object.keys(e.goals)])) {
    const a = PRJ.goals[f], b = e.goals[f];
    if (a !== b) d.push([`Goal ${f}`, a == null ? 'none' : a + ' h', b == null ? 'removed' : b === '' ? '—' : b + ' h']);
  }
  return d;
}
/* Sessions in this Project whose Target is not the one chosen in the form. */
export const epMismatch = (P) => (P.ep ? SESSIONS.filter((s) => s.pn === PRJ.name && s.t !== P.ep.target) : []);
function epMismatchHtml(P) {
  const m = epMismatch(P), e = P.ep;
  if (!m.length) return '';
  const by = {};
  m.forEach((s) => { by[tname(s.t)] = (by[tname(s.t)] || 0) + 1; });
  const from = Object.entries(by).map(([k, n]) => `${n} of ${esc(k)}`).join(', '), to = esc(tname(e.target));
  const chip = `<button class="btn btn-sm btn-quiet twchip" data-a="epwtoggle" aria-expanded="${e.wopen !== false}">${sm('warning')}${plural(m.length, 'session')} of another Target</button>`;
  if (e.wopen === false) return chip;
  return chip + twarn({ title: `${plural(m.length, 'session')} in this Project ${m.length === 1 ? 'is' : 'are'} not ${to} (${from})`, sub: `Choose what happens to ${m.length === 1 ? 'it' : 'them'} when you save. Nothing is deleted. Undo is available right after.`,
    choices: [['out', 'Move out of the Project'], ['retarget', `Set their Target to ${tname(e.target)}`]], act: 'epmove', cur: e.move || 'out',
    note: (e.move || 'out') === 'out' ? `They go back to the library as unassigned sessions and keep their Target (${esc(Object.keys(by).join(', '))}). Goal hours from them stop counting here.` : `Their Target becomes ${to} and they stay in the Project. Their Target match is replaced by a manual choice, and can be undone from the session.`,
    foot: '<button class="btn btn-sm" data-a="epwtoggle">Done</button>' });
}
const epDirty = (P) => !!P.ep && epDiff(P).length > 0;
function epErrors(P) {
  const e = P.ep, er = {}, nm = e.name.trim();
  if (!nm) er.name = 'Name the Project.';
  else if (nm !== PRJ.name && PROJECTS.includes(nm)) er.name = 'A Project with this name exists.';
  for (const [f, v] of Object.entries(e.goals)) if (v === '' || !(Number(v) >= 0) || Number(v) > 999) er['goal' + f] = 'Enter hours from 0 to 999.';
  return er;
}
export function editProjectDlg(P, parent, child, dlg) {
  if (P.screen === 'editproject' && !P.epInit) {
    P.epInit = 1;
    if (P.v === 'draft') { P.ep = { ...epFresh(), name: 'Crab LRGB 2026', goals: { ...PRJ.goals, L: 12 }, restored: true }; P.fp.ep = { path: PRJ.folder }; }
    if (P.v === 'errors') { P.ep = { ...epFresh(), name: '', tried: true, goals: { ...PRJ.goals, R: '' } }; P.fp.ep = { path: '/nowhere/Crab' }; }
  }
  const e = (P.ep ||= epFresh());
  P.fp.ep ||= { path: e.folder };
  const er = epErrors(P), show = (k) => e.tried && er[k], diff = epDiff(P), n = Object.keys(er).length;
  const have = (f) => SESSIONS.filter((s) => s.pn === PRJ.name && s.f === f && !s.rej).reduce((a, s) => a + mins(s), 0);
  const saved = [...ST.saved];
  const goalRow = (f) => `<div class="goal-row ${show('goal' + f) ? 'is-invalid' : ''}">${fl(f)}<label class="input input-num"><input type="number" min="0" max="999" step="0.5" data-chg="epgoal" data-arg="${f}" value="${esc(e.goals[f])}" aria-label="Goal for ${f} in hours"><span class="unit">h</span></label><span class="t-meta">${fmtMin(have(f))} counted</span><button class="btn btn-quiet btn-icon btn-sm" data-a="epgoalrm" data-arg="${f}" aria-label="Remove goal for ${f}">${sm('x')}</button></div>`;
  const addable = GOAL_FILTERS.filter((f) => !(f in e.goals));
  const body = `${e.restored ? `<div class="draft">${sm('undo')}Draft restored<button class="btn btn-quiet btn-sm" data-a="epdiscard">Discard</button></div>` : ''}
  <div class="ep-grid"><div class="ep-form">
  <div class="fld-row"><div class="field ${show('name') ? 'is-invalid' : ''}"><span class="field-label">Name</span><label class="input"><input data-chg="epname" value="${esc(e.name)}" aria-label="Name"></label><span class="field-msg">${show('name') ? sm('alert') + er.name : ''}</span></div>
  <div class="tcw"><div class="field tcb"><span class="field-label" id="eptlbl">Target</span><label class="input">${sm('search')}<input data-live="eptq" ${comboAttrs('eptq', true)} aria-labelledby="eptlbl" value="${esc(e.tq ?? `${tname(e.target)} · ${TARGETS[e.target]?.long || ''}`)}" placeholder="Search Targets" autocomplete="off"></label><div class="tres-list tcb-pop">${tgtOptions(tsearch(e.tq || ''), { act: 'epsettgt', key: 'eptq', selected: e.target })}</div></div>${epMismatchHtml(P)}</div></div>
  <div class="fld-row"><div class="field"><span class="field-label">Rig</span><select class="input" data-chg="eprig" aria-label="Rig">${saved.map((r) => `<option value="${r}" ${e.rig === r ? 'selected' : ''}>${esc(RIGS[r])}</option>`).join('')}</select></div>
  <div class="field"><span class="field-label">State ${help('Open: in use. Closed: finished, still listed. Archived: hidden from the Project list, kept on disk. Trashed: waits in the trash until you empty it.')}</span><div class="seg">${['Open', 'Closed', 'Archived', 'Trashed'].map((v) => `<button data-a="epstate" data-arg="${v}" aria-pressed="${e.state === v}">${v}</button>`).join('')}</div></div></div>
  <div class="field"><span class="field-label">Folder</span><span class="fchip" data-tip="Fixed after creation">${sm('folder')}<span class="trunc t-data">${esc(PRJ.folder)}</span></span></div>
  <div class="field"><span class="field-label">Goals per filter ${help('Hours of usable frames wanted per filter. Rejected frames never count.')}</span><div class="goal-grid">${Object.keys(e.goals).map(goalRow).join('')}</div>${addable.length ? `<div class="row-flex" style="margin-top:4px"><select class="input" style="height:28px;width:150px" data-chg="epgoaladd" aria-label="Add a filter goal"><option value="">Add filter goal…</option>${addable.map((f) => `<option>${f}</option>`).join('')}</select></div>` : ''}<span class="field-msg">${Object.keys(er).some((k) => k.startsWith('goal')) && e.tried ? sm('alert') + 'Enter hours from 0 to 999.' : ''}</span></div>
  </div><aside class="ep-side"><div class="t-label">Changes</div>${diff.length ? `<ul class="ep-diff">${diff.map(([k, a, b]) => `<li><b>${esc(k)}</b><span class="t-3">${esc(a)}</span><span aria-hidden="true">→</span><span>${esc(b)}</span></li>`).join('')}</ul>` : `<div class="t-3">None</div>`}</aside></div>`;
  const foot = `<span class="summary">${n && e.tried ? kw([['no', plural(n, 'field') + ' to fix']]) : diff.length ? kw([['ok', plural(diff.length, 'change')]]) : ''}</span>${diff.length ? btn('Discard changes', 'epdiscard', { k: 'btn-quiet' }) : ''}<button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="epsave" ${diff.length ? '' : 'aria-disabled="true" data-tip="No changes to save"'}>Save</button>`;
  return dlg({ id: 'editproject', size: 'l', title: 'Edit Project', body, foot, parent, child });
}

/* ================= actions ================= */
export function act4(el, P, a, arg, t, ev, toast) {
  const dis = t && t.getAttribute && t.getAttribute('aria-disabled') === 'true';
  switch (a) {
    case 'push': {
      if (dis) return true;
      pushOv(P, arg);
      if (arg === 'pipeline') P.pl = initPl();
      if (arg === 'newproject') P.np = P.npDraft ? { ...P.npDraft, restored: true } : { name: '', target: '', tq: '', rigs: new Set(), tried: false, open: false, ses: new Set() };
      return true;
    }
    case 'opendlg': {
      if (arg === 'editproject') { P.ep = S4.epDraft ? { ...S4.epDraft, goals: { ...S4.epDraft.goals }, restored: true } : epFresh(); P.fp.ep = { path: P.ep.folder }; }
      pushOv(P, arg); return true;
    }
    case 'pop': closeTop(P); return true;
    case 'closedlg': closeTop(P); return true;
    case 'discardok': discardOk(P); return true;
    case 'filters': pushOv(P, 'filters3a'); return true;
    case 'filtok': popOv(P); toast(el, 'Filters saved'); return true;
    case 'sprev4': case 'snext4': { const ids = visibleIds(), i = ids.indexOf(P.id); P.id = ids[(i + (a === 'snext4' ? 1 : -1) + ids.length) % ids.length]; return true; }
    case 's4verb': { const [verb, id] = arg.split(':'); doVerb(el, P, verb, [id], toast); return true; }
    case 's4undo': { const s = SESSIONS.find((x) => x.id === arg); if (s) s.unconf = true; toast(el, 'Automatic confirmation undone'); return true; }
    case 's4retry': P.v = 'night'; P.g3 = 'night'; return true;
    case 's4clearfilters': P.search = ''; P.status = 'All'; return true;
    /* Add sessions */
    case 'addsess': {
      if (dis) return true;
      const r = asResults(P), sel = asSelected(P, r);
      if (P.asTarget) setTarget(sel.map((s) => s.id), P.asTarget);
      sel.forEach((s) => { s.pn = PRJ.name; });
      P.asSel = null; P.asTarget = null; P.search = ''; P.asGroupSet = false; P.stack = []; P.held = [];
      toast(el, `${plural(sel.length, 'session')} added · ${(P.pmode || 'link') === 'link' ? 'linked' : 'copied'}`); return true;
    }
    /* Edit Project */
    case 'epstate': P.ep.state = arg; return true;
    case 'epsettgt': P.ep.target = ensureTarget(arg); P.ep.tq = null; P.ep.wopen = true; return true;
    case 'epwtoggle': P.ep.wopen = P.ep.wopen === false; return true;
    case 'aspend': { const t = P.asPend && P.asPend.t; P.asPend = null; if (arg === 'set') P.asTarget = t; else if (arg === 'keep') P.asTarget = null; return true; }
    case 'epmove': P.ep.move = arg; return true;
    case 'astoggle': if (arg === 'keep') { P.asTarget = null; P.asPend = null; } else asPick(P, PRJ.target); return true;
    case 'asgroupset': P.asGroup = arg; P.asGroupSet = true; try { localStorage.setItem('pv-as-group', arg); } catch (e) { /* private mode */ } return true;
    /* Session detail, frame level */
    case 'fmark': {
      const s = SESSIONS.find((x) => x.id === P.id); if (!s) return true;
      const [v, i] = arg.split(':'), idx = i !== undefined ? [Number(i)] : [...(P.fsel || [])];
      if (!idx.length) return true;
      s.fx ||= {}; idx.forEach((k) => { s.fx[k] = v === 'good' ? 1 : 0; });
      s.usable = s.frames - frameList(s).filter((f) => !f.ok).length;
      P.fsel = new Set();
      toast(el, `${plural(idx.length, 'frame')} marked ${v === 'good' ? 'usable' : 'unusable'}`); return true;
    }
    case 'fclear': P.fsel = new Set(); return true;
    case 'epgoalrm': delete P.ep.goals[arg]; return true;
    case 'epdiscard': P.ep = epFresh(); P.fp.ep = { path: P.ep.folder }; S4.epDraft = null; return true;
    case 'epsave': {
      if (dis) return true;
      P.ep.folder = P.fp.ep?.path ?? P.ep.folder;
      const er = epErrors(P);
      if (Object.keys(er).length) { P.ep.tried = true; return true; }
      const e = P.ep, nm = e.name.trim(), old = PRJ.name;
      const mm = epMismatch(P);
      if (mm.length) { if ((e.move || 'out') === 'out') mm.forEach((s) => { s.pn = null; }); else setTarget(mm.map((s) => s.id), e.target); }
      if (nm !== old) { const i = PROJECTS.indexOf(old); if (i >= 0) PROJECTS[i] = nm; SESSIONS.forEach((s) => { if (s.pn === old) s.pn = nm; }); }
      Object.assign(PRJ, { name: nm, target: e.target, goals: Object.fromEntries(Object.entries(e.goals).map(([k, v]) => [k, Number(v)])), folder: e.folder.trim(), rig: e.rig, state: e.state });
      S4.epDraft = null; P.ep = null; P.stack = []; P.held = [];
      toast(el, `${nm} saved${mm.length ? ` · ${plural(mm.length, 'session')} ${(e.move || 'out') === 'out' ? 'moved out of the Project' : 'set to ' + tname(e.target)}` : ''}`); return true;
    }
  }
  return undefined;
}
export function chg4(el, P, a, arg, t) {
  switch (a) {
    case 'assall': { const r = asResults(P); P.asSel = new Set(t.checked ? r.map((s) => s.id) : []); return true; }
    case 'fsel': { P.fsel ||= new Set(); const k = Number(arg); t.checked ? P.fsel.add(k) : P.fsel.delete(k); return true; }
    case 'fall': { const s = SESSIONS.find((x) => x.id === P.id); P.fsel = new Set(t.checked && s ? frameList(s).map((f) => f.i) : []); return true; }
    case 'epname': P.ep.name = t.value; return true;
    case 'eptq': P.ep.tq = t.value; setTimeout(() => { const n = el.querySelector('[data-live=eptq]'); if (n) { n.focus(); n.setSelectionRange(n.value.length, n.value.length); } }, 0); return true;
    case 'eprig': P.ep.rig = t.value; return true;
    case 'epgoal': P.ep.goals[arg] = t.value === '' ? '' : Number(t.value); return true;
    case 'epgoaladd': if (t.value) P.ep.goals[t.value] = 10; return true;
  }
  return undefined;
}
/* Keep the folder field of Edit Project and the draft in step with the picker. */
export const syncEp = (P) => { if (P.ep && P.fp.ep) P.ep.folder = P.fp.ep.path; };

/* ================= Sessions keyboard: arrows move, space toggles, Enter opens, Esc clears ================= */
export function keys4(e, panes) {
  for (const p of panes) {
    const P = p._p;
    if (P.screen !== 'sessions' || P.stack.length || P.menu || !P.vis) continue;
    const vis = P.vis, cur = P.cursor && vis.includes(P.cursor) ? P.cursor : [...P.sel].find((i) => vis.includes(i));
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      if (!vis.length) return false;
      const i = cur ? vis.indexOf(cur) + (e.key === 'ArrowDown' ? 1 : -1) : 0, id = vis[Math.max(0, Math.min(vis.length - 1, i))];
      if (e.shiftKey) { P.anchor ||= cur || id; const [x, y] = [vis.indexOf(P.anchor), vis.indexOf(id)].sort((m, n) => m - n); P.sel = new Set(vis.slice(x, y + 1)); }
      else { P.sel = new Set([id]); P.anchor = id; }
      P.cursor = id; paint(p); p.querySelector('tr.srow.is-selected')?.scrollIntoView({ block: 'nearest' });
      return true;
    }
    if (e.key === ' ' && cur) { P.sel.has(cur) ? P.sel.delete(cur) : P.sel.add(cur); P.cursor = cur; P.anchor = cur; paint(p); return true; }
    if (e.key === 'Escape' && P.sel.size) { P.sel.clear(); paint(p); return true; }
  }
  return false;
}
