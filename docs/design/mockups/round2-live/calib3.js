/* Iteration 9C: Calibration. Library (masters and raw sets, stacking wizard) and Coverage (sessions x masters).
   Calibration kinds are dark, flat and bias (D-W93, CAL-AC-25). Stacking starts only from the Library. Coverage only selects masters.
   Uses the shared menu (shared-menu.js) and the shared filter bar (shared-filter.js) from 9A. */
import { emptyState, S, H, HC, VIEW, DLG, POP, LAYERS, ESC, K, sm, esc, fl, kw, shell3, seg, help, openPop, toast, repaintAll } from './core3.js';
import { SESSIONS } from './data.js';
import { LOCS } from './data.js';
import { defineMenu, openMenu } from './shared-menu.js';
import { filterBar, fbMatch, fbOn } from './shared-filter.js';
import { regAct } from './shared-core.js';

let rid = 0;
const R = (kind, cam, gain, offset, temp, exp, filter, frames, date) => ({ id: 'rs' + ++rid, kind, cam, gain, offset, temp, exp, bin: 1, filter: filter || '', frames, date, state: 'raw', soft: '' });
/* More raw sets than 3B had, so that grouping has something to merge (nights, temperature, exposure). */
const freshRaws = () => [
  ...K.RAW0.map((m) => ({ ...m })),
  R('D', 'ASI2600MM', 100, 50, -10, 300, '', 30, '2026-12-15'), R('D', 'ASI2600MM', 100, 50, -9, 300, '', 25, '2026-12-16'),
  R('B', 'ASI2600MM', 100, 50, -10, 0.001, '', 50, '2026-12-15'),
  R('F', 'ASI2600MM', 100, 50, -10, 1.5, 'L', 20, '2026-12-17'), R('F', 'ASI2600MM', 100, 50, -10, 1.9, 'R', 20, '2026-12-17'), R('F', 'ASI2600MM', 100, 50, -10, 4.0, 'Ha', 20, '2026-12-17'),
];
const C = (S.cal = {
  tab: 'library', masters: K.MASTERS.map((m) => ({ ...m })), raws: freshRaws(), show: 'masters', kinds: new Set(), groups: ['camera'], sel: new Set(), hidden: new Set(), showHidden: false,
  gcov: 'night', asel: new Set(), chosen: {}, newIds: new Set(), wb: null,
});
const KINDS = ['D', 'F', 'B'], CAMLIST = Object.values(K.CAMS), KN = (k) => K.KIND[k];
const PROJECTS = () => [...new Set(Object.values(S.projects).filter(Boolean))];
const allSets = () => [...C.masters, ...C.raws];
const lights = () => SESSIONS.filter((s) => s.state !== 'stack');
const days = (a, b) => Math.round((Date.parse(a) - Date.parse(b)) / 864e5);
const age = (m) => days(K.TODAY, m.date);
const isOld = (m) => m.state === 'master' && (m.kind === 'D' || m.kind === 'B') && age(m) > 90; // CAL-FR-15: flats exempt
const fx = (v) => (v < 0.01 ? '0.001 s' : v >= 10 ? Math.round(v) + ' s' : v + ' s');
const dl = (d) => K.dlabel(d, { nodow: true, year: true });

/* ---------- kind chips: one shape and hue per kind, never recoloured by status ---------- */
const ck = (k, tip = '') => `<span class="ck ck-${k.toLowerCase()}" data-tip="${KN(k)}${tip ? ': ' + esc(tip) : ''}" aria-label="${KN(k)}">${k}</span>`;
const stIcon = { ok: 'check', warn: 'warning', no: 'x', none: 'minus', na: 'minus' };
const stWord = { ok: 'Consistent', warn: 'Check', no: 'Missing', none: 'None', na: 'Not needed' };
POP.calleg = () => `<div class="helppop calleg"><div class="menu-label">Kind</div>${KINDS.map((k) => `<div class="row3">${ck(k)}<span>${KN(k)}${k === 'F' ? ' · per filter, rotation matters' : ''}</span></div>`).join('')}<div class="menu-label">State</div>
  <div class="row3"><span class="status">${sm('check')}Master</span><span>Stacked, in the library</span></div><div class="row3"><span class="status status-raw">${sm('files')}Raw set</span><span>Frames waiting to be stacked</span></div><div class="row3"><span class="status status-warn">${sm('clock')}Old · n d</span><span>Dark or bias older than 90 days</span></div>
  <div class="menu-label">Coverage</div>${['ok', 'warn', 'no', 'none'].map((s) => `<div class="row3"><span class="cst st-${s}">${sm(stIcon[s])}</span><span>${s === 'ok' ? 'Master matches every check' : s === 'warn' ? 'Master assigned, a check differs' : s === 'no' ? 'No matching master' : 'Chosen: none'}</span></div>`).join('')}</div>`;
H.calleg = (a, el) => openPop('calleg', el, {}, 300);

/* ---------- matching lights to masters (Coverage) ---------- */
const near = (a, b, t = 3) => Math.abs(a - b) <= t;
function matches(s, i, m, loose) {
  const L = K.lightMeta(s);
  if (m.cam !== L.cam) return false;
  if (i === 0) return m.kind === 'D' && m.exp === s.exp && m.gain === L.gain && near(m.temp, L.temp);
  if (i === 1) return m.kind === 'F' && m.filter === s.f && m.gain === L.gain && (loose || m.date === K.isoNight(s.night));
  return m.kind === 'B' && m.gain === L.gain;
}
const KI = ['D', 'F', 'B'];
const cands = (s, i) => C.masters.filter((m) => !C.hidden.has(m.id) && m.kind === KI[i] && m.cam === K.lightMeta(s).cam && (i !== 1 || m.filter === s.f)).sort((a, b) => Math.abs(days(a.date, K.isoNight(s.night))) - Math.abs(days(b.date, K.isoNight(s.night))));
const rotLight = (s) => (s.rig === 'c' ? 10 : null);
const rotOf = (m) => (m.cam === 'ASI2600MM' ? (m.filter === 'Ha' && m.date === '2026-12-15' ? 15 : 10) : null);
function issuesOf(s, i, m) {
  const L = K.lightMeta(s), o = [];
  if (i === 0) { if (m.exp !== s.exp) o.push(`Exposure ${fx(m.exp)}, light ${s.exp} s`); if (m.gain !== L.gain) o.push(`Gain ${m.gain}, light ${L.gain}`); if (m.offset !== L.offset) o.push(`Offset ${m.offset}, light ${L.offset}`); if (!near(m.temp, L.temp)) o.push(`${m.temp} °C, light ${L.temp} °C`); }
  if (i === 1) { if (m.gain !== L.gain) o.push(`Gain ${m.gain}, light ${L.gain}`); const lr = rotLight(s); if (lr != null) { const mr = rotOf(m); if (mr == null) o.push('Rotator angle unknown'); else if (Math.abs(lr - mr) > 2) o.push(`Rotator ${Math.abs(lr - mr)}° off`); } }
  if (i === 2) { if (m.gain !== L.gain) o.push(`Gain ${m.gain}, light ${L.gain}`); if (m.offset !== L.offset) o.push(`Offset ${m.offset}, light ${L.offset}`); }
  return o;
}
/* st: ok only when every check passes; warn when a master is assigned but a check differs; no when nothing is assigned; none when the user chose none. */
function cellInfo(s, i) {
  const ch = C.chosen[s.id + ':' + i], all = cands(s, i);
  if (ch === 'none') return { st: 'none', all };
  if (s.cal[i] === 'na' && !ch) return { st: 'na', all };
  let m = ch ? C.masters.find((x) => x.id === ch) : C.masters.find((x) => !C.hidden.has(x.id) && matches(s, i, x));
  if (!m && !ch && s.cal[i] === 'ok') m = all[0];
  if (!m) return { st: 'no', all };
  const issues = issuesOf(s, i, m);
  return { st: issues.length ? 'warn' : 'ok', m, issues, all, manual: !!ch };
}
const sessGap = (s) => [0, 1, 2].some((i) => ['no', 'warn'].includes(cellInfo(s, i).st));

/* ---------- Library ---------- */
const GK = { camera: ['Camera', (m) => m.cam], kind: ['Kind', (m) => KN(m.kind)], filter: ['Filter', (m) => m.filter || 'No filter'], gain: ['Gain · offset', (m) => `Gain ${m.gain} · offset ${m.offset}`], temp: ['Temperature', (m) => `${m.temp} °C`], date: ['Date', (m) => dl(m.date)] };
const LSPEC = {
  fields: {
    kind: { label: 'Kind', ops: ['is', 'is not'], vals: () => KINDS.map(KN), get: (m) => KN(m.kind) },
    camera: { label: 'Camera', ops: ['is', 'is not'], vals: () => CAMLIST, get: (m) => m.cam },
    filter: { label: 'Filter', ops: ['is', 'is not'], vals: () => [...new Set(allSets().map((m) => m.filter).filter(Boolean))], get: (m) => m.filter },
    state: { label: 'State', ops: ['is', 'is not'], vals: () => ['Old', 'Hidden'], get: (m) => [isOld(m) ? 'Old' : '', C.hidden.has(m.id) ? 'Hidden' : ''].filter(Boolean) },
    gain: { label: 'Gain', ops: ['at least', 'at most', 'is'], num: true, vals: () => [], get: (m) => m.gain },
    temp: { label: 'Temperature', ops: ['at least', 'at most', 'is'], num: true, vals: () => [], get: (m) => m.temp },
  },
  text: (m) => `${KN(m.kind)} ${m.cam} ${m.filter} ${m.exp} ${m.date}`, placeholder: 'Search or filter',
};
fbOn('calib', () => { C.sel.clear(); });
function filtered(P) {
  return allSets().filter((m) => {
    if ((C.show === 'masters') !== (m.state === 'master')) return false;
    if (C.hidden.has(m.id) && !C.showHidden) return false;
    if (C.kinds.size && !C.kinds.has(m.kind)) return false;
    return fbMatch(P, 'calib', LSPEC, m);
  });
}
const stateTag = (m) => (C.hidden.has(m.id) ? `<span class="status status-quiet">${sm('eye')}Hidden</span>` : m.state === 'raw' ? `<span class="status status-raw">${sm('files')}Raw set</span>` : isOld(m) ? `<span class="status status-warn">${sm('clock')}Old · ${age(m)} d</span>` : `<span class="status">${sm('check')}Master${C.newIds.has(m.id) ? ' · new' : ''}</span>`);
function usedChips(m) {
  if (m.state === 'raw') return '<span class="t-3">After stacking</span>';
  const idx = KI.indexOf(m.kind), ls = lights().filter((s) => matches(s, idx, m, Object.entries(C.chosen).some(([k, v]) => v === m.id && k.startsWith(s.id + ':'))));
  if (!ls.length) return '<span class="t-3">No lights</span>';
  const by = {};
  ls.forEach((s) => { const k = S.projects[s.t] || '·' + K.TBY[s.t].n; (by[k] ||= []).push(s); });
  return Object.entries(by).map(([k, l]) => { const tip = l.map((s) => `${K.TBY[s.t].n} ${s.f} ${s.night}`).join('\n'); return k[0] === '·' ? `<span class="ac" data-tip="${esc(tip)}">${sm('sessions')}${esc(k.slice(1))} <b>${l.length}</b></span>` : `<a class="ac proj" href="#/project/tabs" data-tip="${esc(tip)}">${sm('projects')}${esc(k)} <b>${l.length}</b></a>`; }).join('');
}
function mrow(m) {
  const sel = C.sel.has(m.id), hid = C.hidden.has(m.id);
  const fr = m.state === 'master' ? `<span class="frn" data-tip="Stacked from ${m.frames} frames (header STACKCNT)">${sm('files')}${m.frames}</span>` : `<span class="frn" data-tip="${m.frames} frames on disk">${m.frames}</span>`;
  return `<tr class="${sel ? 'is-selected' : ''}${C.newIds.has(m.id) ? ' is-new' : ''}${hid ? ' is-muted' : ''}"><td class="c-check"><label class="check"><input type="checkbox" data-xc="calsel" data-arg="${m.id}" ${sel ? 'checked' : ''} aria-label="Select"></label></td><td class="c-st">${ck(m.kind)}</td>${C.groups[0] === 'camera' ? '' : `<td>${m.cam}</td>`}<td>${m.filter ? fl(m.filter) : '<span class="t-3">·</span>'}</td><td class="num">${m.gain} · ${m.offset}</td><td class="num">${m.temp} °C</td><td class="num">${fx(m.exp)}</td><td class="num">${fr}</td><td>${dl(m.date)}</td>
  <td>${stateTag(m)}</td><td><div class="acs">${usedChips(m)}</div></td><td class="c-menu"><button class="btn btn-quiet btn-icon btn-sm" data-a="calmenu" data-arg="${m.id}" aria-label="Row menu">${sm('more')}</button></td></tr>`;
}
function selBar() {
  const l = [...C.sel].map((id) => allSets().find((m) => m.id === id)).filter(Boolean); if (!l.length) return '';
  const raw = l[0].state === 'raw', fr = l.reduce((a, m) => a + m.frames, 0);
  return `<div class="selbar3"><b>${l.length}</b><span class="t-meta">${raw ? 'raw sets' : 'masters'} · ${fr} frames</span>${raw ? `<button class="btn btn-sm btn-primary" data-x="wbsel">${sm('files')}Stack…</button>` : `<button class="btn btn-sm btn-primary" data-x="calassignsel">${sm('link')}Assign…</button>`}<button class="btn btn-sm" data-a="calbulk">${sm('more')}More</button><span class="grow3"></span><button class="btn btn-quiet btn-icon btn-sm" data-x="calselclear" aria-label="Clear selection">${sm('x')}</button></div>`;
}
function library(P) {
  const rs = filtered(P), cols = 12, keyOf = (m) => C.groups.map((g) => GK[g][1](m)).join(' · ');
  let tb = '';
  if (!C.groups.length) tb = rs.map(mrow).join('');
  else [...new Set(rs.map(keyOf))].sort().forEach((g) => { const l = rs.filter((m) => keyOf(m) === g); tb += `<tr class="group"><td colspan="${cols}"><div class="group-line">${C.groups[0] === 'camera' ? sm('camera') : ''}<span class="group-title">${esc(g)}</span><span class="group-meta">${l.length} · ${KINDS.filter((k) => l.some((m) => m.kind === k)).map((k) => ck(k)).join('')}</span></div></td></tr>` + l.map(mrow).join(''); });
  const counts = Object.fromEntries(KINDS.map((k) => [k, allSets().filter((m) => m.kind === k && (C.show === 'masters') === (m.state === 'master')).length]));
  const kindBtns = KINDS.map((k) => `<button class="kdc sm${C.kinds.has(k) ? ' on' : ''}" data-x="calkind" data-arg="${k}" aria-pressed="${C.kinds.has(k)}">${ck(k)}<b>${counts[k]}</b></button>`).join('');
  const grp = Object.entries(GK).map(([k, [l]]) => { const i = C.groups.indexOf(k); return `<button class="flb${i >= 0 ? ' on' : ''}" data-x="calgroup" data-arg="${k}" aria-pressed="${i >= 0}">${i >= 0 && C.groups.length > 1 ? `<i class="gno">${i + 1}</i>` : ''}${l}</button>`; }).join('');
  const bar = `<div class="fbar3">${filterBar(P, 'calib', LSPEC)}${seg([['masters', 'Masters'], ['raw', 'Raw sets']], C.show, 'calshow')}<label class="check row3"><input type="checkbox" data-xc="calhid" ${C.showHidden ? 'checked' : ''}><span>Hidden</span></label></div>
  <div class="fbar3 sub">${kindBtns}<span class="grow3"></span><span class="seg-lbl">Group by</span><span class="flbs">${grp}</span>${C.groups.length ? `<button class="btn btn-quiet btn-sm" data-x="calgroup" data-arg="none">Clear</button>` : ''}</div>`;
  const vis = rs.length && rs.every((m) => C.sel.has(m.id));
  return `${bar}<div class="table-wrap scr3"><table class="tbl dense cal3t"><thead><tr><th class="c-check"><label class="check"><input type="checkbox" data-xc="calselall" ${vis ? 'checked' : ''} aria-label="Select all"></label></th><th class="c-st" style="width:48px">Kind</th>${C.groups[0] === 'camera' ? '' : '<th style="width:130px">Camera</th>'}<th style="width:70px">Filter</th><th class="num" style="width:92px">Gain · offset</th><th class="num" style="width:66px">Temp</th><th class="num" style="width:76px">Exposure</th><th class="num" style="width:74px">Frames <span class="th-h">${help('Master: frames stacked into it, read from the header (STACKCNT). Raw set: frames on disk.')}</span></th><th style="width:100px">Date</th><th style="width:110px">State</th><th>Used by lights</th><th class="c-menu"></th></tr></thead><tbody>${tb || `<tr><td colspan="${cols}">${emptyState('search', 'No calibration frames match')}</td></tr>`}</tbody></table></div>${selBar()}`;
}

/* ---------- Coverage: sessions x masters. Masters only; stacking lives in the Library. ---------- */
const CSPEC = {
  fields: {
    target: { label: 'Target', ops: ['is', 'is not'], vals: () => [...new Set(lights().map((s) => K.TBY[s.t].n))], get: (s) => K.TBY[s.t].n },
    camera: { label: 'Camera', ops: ['is', 'is not'], vals: () => CAMLIST, get: (s) => K.CAMS[s.rig] },
    filter: { label: 'Filter', ops: ['is', 'is not'], vals: () => [...new Set(lights().map((s) => s.f))], get: (s) => s.f },
    night: { label: 'Night', ops: ['is', 'is not'], vals: () => [...new Set(lights().map((s) => s.night))], get: (s) => s.night },
    status: { label: 'Status', ops: ['is', 'is not'], vals: () => ['Consistent', 'Check', 'Missing', 'None'], get: (s) => [0, 1, 2].map((i) => stWord[cellInfo(s, i).st]) },
  },
  text: (s) => `${K.TBY[s.t].n} ${s.f} ${s.night} ${K.CAMS[s.rig]}`, placeholder: 'Search or filter',
};
fbOn('cover', () => { C.asel.clear(); });
function cell(s, i) {
  const c = cellInfo(s, i), k = KI[i];
  const tip = c.m ? `${dl(c.m.date)} · ${c.m.frames} frames${c.issues && c.issues.length ? '\n' + c.issues.join('\n') : ''}` : c.st === 'no' ? (c.all.length ? 'No match, choose a master' : 'No master in the library') : stWord[c.st];
  const inner = `${ck(k)}<span class="cst st-${c.st}">${sm(stIcon[c.st])}</span>`;
  if (c.st === 'no' && !c.all.length) return `<span class="kcell dis" data-tip="${esc(tip)}">${inner}</span>`;
  return `<button class="kcell" data-x="calcell" data-arg="${s.id}:${i}" data-tip="${esc(tip)}" aria-label="${KN(k)}: ${stWord[c.st]}">${inner}</button>`;
}
function notes(s) {
  const o = [0, 1, 2].flatMap((i) => (cellInfo(s, i).issues || []).map((t) => `<span class="nt">${ck(KI[i])}${esc(t)}</span>`));
  return o.length ? `<div class="nts">${o.join('')}</div>` : '';
}
function srow(s, P, hide) {
  const sel = C.asel.has(s.id);
  return `<tr class="${sel ? 'is-selected' : ''}"><td class="c-check"><label class="check"><input type="checkbox" data-xc="calasel" data-arg="${s.id}" ${sel ? 'checked' : ''} aria-label="Select session"></label></td><td>${fl(s.f)} <span class="t-3">${s.exp} s${s.fr ? ' · ' + s.fr : ''}</span></td>${hide === 'night' ? '' : `<td>${s.night}</td>`}${hide === 'target' || hide === 'night' ? '' : `<td>${esc(K.TBY[s.t].n)}</td>`}<td class="trunc">${K.CAMS[s.rig]}</td><td class="c-st">${cell(s, 0)}</td><td class="c-st">${cell(s, 1)}</td><td class="c-st">${cell(s, 2)}</td><td class="notes">${notes(s)}</td></tr>`;
}
function coverage(P, v) {
  const all = lights().filter((s) => fbMatch(P, 'cover', CSPEC, s)), g = C.gcov;
  const nGap = lights().filter(sessGap).length;
  let rows = '';
  const grow = (title, meta, ids) => `<tr class="group"><td colspan="9"><div class="group-line"><span class="group-title">${title}</span><span class="group-meta">${meta}</span></div></td></tr>`;
  if (v === 'camnight') {
    const keys = [...new Set(all.map((s) => K.CAMS[s.rig] + '|' + s.night))];
    rows = keys.map((k) => { const l = all.filter((s) => K.CAMS[s.rig] + '|' + s.night === k); return `<tr><td></td><td>${l[0].night}</td><td>${K.CAMS[l[0].rig]}</td><td class="num">${l.length}</td>${[0, 1, 2].map((i) => { const ok = l.filter((s) => cellInfo(s, i).st === 'ok' || cellInfo(s, i).st === 'na' || cellInfo(s, i).st === 'none').length, st = ok === l.length ? 'ok' : 'warn'; return `<td class="c-st"><span class="kcell">${ck(KI[i])}<span class="cst st-${st}" data-tip="${ok} of ${l.length} sessions">${sm(stIcon[st])}</span></span></td>`; }).join('')}<td class="notes"></td></tr>`; }).join('');
    return `${covBar(P, nGap)}<div class="table-wrap scr3"><table class="tbl dense mx cov"><thead><tr><th class="c-check"></th><th style="width:110px">Night</th><th style="width:140px">Camera</th><th class="num" style="width:76px">Sessions</th>${['Dark', 'Flat', 'Bias'].map((x) => `<th class="c-st" style="width:84px">${x}</th>`).join('')}<th>Notes</th></tr></thead><tbody>${rows || '<tr><td colspan="8"></td></tr>'}</tbody></table></div>`;
  }
  if (g === 'night') [...new Set(all.map((s) => s.night))].forEach((n) => { const l = all.filter((s) => s.night === n); rows += grow(n, `${l.length}`) + l.map((s) => srow(s, P, 'night')).join(''); });
  else if (g === 'target') [...new Set(all.map((s) => s.t))].forEach((t) => { const l = all.filter((s) => s.t === t); rows += grow(esc(K.TBY[t].n), `${l.length}`) + l.map((s) => srow(s, P, 'target')).join(''); });
  else rows = all.map((s) => srow(s, P, '')).join('');
  const th = `<th class="c-check"></th><th style="width:150px">Session</th>${g === 'night' ? '' : '<th style="width:110px">Night</th>'}${g === 'night' || g === 'target' ? '' : '<th style="width:110px">Target</th>'}<th style="width:140px">Camera</th>${['Dark', 'Flat', 'Bias'].map((x) => `<th class="c-st" style="width:84px">${x}</th>`).join('')}<th>Notes</th>`;
  const asel = C.asel.size ? `<div class="selbar3"><b>${C.asel.size}</b><span class="t-meta">sessions</span><button class="btn btn-sm btn-primary" data-x="calassignsess">${sm('link')}Assign masters…</button><span class="grow3"></span><button class="btn btn-quiet btn-icon btn-sm" data-x="calaclear" aria-label="Clear selection">${sm('x')}</button></div>` : '';
  return `${covBar(P, nGap)}<div class="table-wrap scr3"><table class="tbl dense mx cov"><thead><tr>${th}</tr></thead><tbody>${rows || `<tr><td colspan="9">${emptyState('search', 'No sessions match')}</td></tr>`}</tbody></table></div>${asel}`;
}
function covBar(P, nGap) {
  return `<div class="fbar3">${filterBar(P, 'cover', CSPEC)}<label class="row-flex" style="gap:6px"><span class="t-meta">Group by</span><select class="input" style="height:28px;width:150px" data-xc="covgroup" aria-label="Group by">${[['night', 'Night'], ['target', 'Target'], ['none', 'None']].map(([k, l]) => `<option value="${k}" ${C.gcov === k ? 'selected' : ''}>${l}</option>`).join('')}</select></label><span class="kw"><span class="${nGap ? 'no' : 'ok'}">${sm(nGap ? 'warning' : 'check')}${nGap}</span></span></div>`;
}

VIEW.calibration = (P, v) => {
  if (window.PV_ASSIGN) { const a = window.PV_ASSIGN; window.PV_ASSIGN = null; C.tab = 'coverage'; if (a.sessions && a.sessions.length) openAssign(a.sessions); } /* contract with 9B: Project > Assign calibration… */
  const raw = C.raws.length, gaps = lights().filter(sessGap).length;
  const tabs = `<div class="tabs" role="tablist">${[['library', 'Library', allSets().length], ['coverage', 'Coverage', gaps]].map(([k, l, n]) => `<button class="tab" role="tab" data-x="caltab" data-arg="${k}" aria-selected="${C.tab === k}">${l} <span class="count">${n}</span></button>`).join('')}</div>`;
  const acts = C.tab === 'library' ? `<button class="btn btn-quiet btn-icon btn-sm" data-x="calleg" aria-label="Legend" data-tip="Legend">${sm('circle-help')}</button><a class="btn btn-sm" href="#/pipeline/source">${sm('import')}Import…</a><button class="btn btn-sm btn-primary" data-x="wbopen">${sm('files')}Stack…${raw ? ` <span class="cnt3">${raw}</span>` : ''}</button>` : `<button class="btn btn-quiet btn-icon btn-sm" data-x="calleg" aria-label="Legend" data-tip="Legend">${sm('circle-help')}</button>`;
  return shell3(P, 'calibration', 'Calibration', acts, `<div class="cal3p">${C.tab === 'library' ? library(P) : coverage(P, v)}</div>`, { tabs });
};

/* ---------- handlers ---------- */
H.caltab = (t) => { C.tab = t; };
H.calkind = (k) => { C.kinds.has(k) ? C.kinds.delete(k) : C.kinds.add(k); };
H.calshow = (v) => { C.show = v; C.sel.clear(); };
H.calgroup = (k) => { if (k === 'none') C.groups = []; else C.groups.includes(k) ? C.groups.splice(C.groups.indexOf(k), 1) : C.groups.push(k); };
H.calselclear = () => C.sel.clear();
H.calaclear = () => C.asel.clear();
HC.calhid = (v) => { C.showHidden = v; };
HC.covgroup = (v) => { C.gcov = v; };
/* A selection never mixes masters and raw sets. */
HC.calsel = (v, el, id) => { const m = allSets().find((x) => x.id === id); if (v) { [...C.sel].forEach((x) => { const o = allSets().find((y) => y.id === x); if (!o || o.state !== m.state) C.sel.delete(x); }); C.sel.add(id); } else C.sel.delete(id); };
HC.calselall = (v) => { if (!v) { C.sel.clear(); return; } C.sel.clear(); const P = document.querySelector('#stage .pane')._p; filtered(P).forEach((m) => C.sel.add(m.id)); };
HC.calasel = (v, el, id) => { v ? C.asel.add(id) : C.asel.delete(id); };

/* ---------- shared menu: same menu set shape as Sessions ---------- */
const setsOf = (ids) => ids.map((id) => allSets().find((m) => m.id === id)).filter(Boolean);
const one = (c) => c.ids.length === 1;
defineMenu('calib', {
  title: (c) => { const l = setsOf(c.ids); return l.length === 1 ? `${KN(l[0].kind)} · ${l[0].cam}` : `${l.length} sets`; },
  items: [
    { id: 'open', label: 'Open', icon: 'arrow', key: 'o', dis: (c) => !one(c), run: (c) => c.toast(c.el, 'Details') },
    { id: 'stack', label: 'Stack…', icon: 'files', key: 's', sep: true, hide: (c) => !setsOf(c.ids).every((m) => m.state === 'raw'), run: (c) => { C.wb = freshWb(c.ids); } },
    { id: 'assign', label: 'Assign to sessions…', icon: 'link', key: 'a', hide: (c) => !setsOf(c.ids).every((m) => m.state === 'master'), run: (c) => { openAssign(null, c.ids); } },
    { id: 'camera', label: 'Set camera…', icon: 'camera', sep: true, sub: 'camera' },
    { id: 'project', label: 'Add to project…', icon: 'projects', sub: 'project', hide: (c) => !setsOf(c.ids).every((m) => m.state === 'master') },
    { id: 'good', label: 'Mark good', icon: 'check', sep: true, hide: (c) => setsOf(c.ids).every((m) => m.q === 'good'), run: (c) => { setsOf(c.ids).forEach((m) => { m.q = 'good'; }); c.toast(c.el, 'Marked good'); } },
    { id: 'bad', label: 'Mark bad', icon: 'x', meta: () => 'Frames stop counting', hide: (c) => setsOf(c.ids).every((m) => m.q === 'bad'), run: (c) => { setsOf(c.ids).forEach((m) => { m.q = 'bad'; }); c.toast(c.el, 'Marked bad'); } },
    { id: 'unmark', label: 'Remove mark', icon: 'undo', hide: (c) => !setsOf(c.ids).every((m) => m.q), run: (c) => { setsOf(c.ids).forEach((m) => { delete m.q; }); } },
    { id: 'rescan', label: 'Rescan', icon: 'refresh', key: 'r', run: (c) => c.toast(c.el, 'Rescanning') },
    { id: 'hide', label: 'Hide', icon: 'eye', sep: true, meta: () => 'Out of matching, keep the record', hide: (c) => c.ids.every((id) => C.hidden.has(id)), run: (c) => { c.ids.forEach((id) => C.hidden.add(id)); C.sel.clear(); } },
    { id: 'restore', label: 'Restore', icon: 'undo', hide: (c) => !c.ids.every((id) => C.hidden.has(id)), run: (c) => { c.ids.forEach((id) => C.hidden.delete(id)); } },
    { id: 'trash', label: 'Move to Trash…', icon: 'trash', danger: 1, key: 'Delete', run: (c) => { S.dlg = { kind: 'calconfirm', verb: 'trash', ids: c.ids }; } },
    { id: 'remove', label: 'Remove from library…', icon: 'x', danger: 1, run: (c) => { S.dlg = { kind: 'calconfirm', verb: 'remove', ids: c.ids }; } },
  ],
  subs: {
    camera: { title: 'Set camera', render: (c) => CAMLIST.map((cam) => `<button class="menu-item" data-a="calsub" data-arg="cam|${esc(cam)}|${c.ids.join(',')}">${sm('camera')}${esc(cam)}</button>`).join('') },
    project: { title: 'Add to project', render: (c) => PROJECTS().map((p) => `<button class="menu-item" data-a="calsub" data-arg="proj|${esc(p)}|${c.ids.join(',')}">${sm('projects')}${esc(p)}</button>`).join('') },
  },
});
regAct('calmenu', ({ el, P, arg, t }) => openMenu(el, P, 'calib', C.sel.has(arg) && C.sel.size > 1 ? [...C.sel] : [arg], t));
regAct('calbulk', ({ el, P, t }) => openMenu(el, P, 'calib', [...C.sel], t, { src: 'bulk' }));
regAct('calsub', ({ P, arg, toast, el }) => {
  const [k, v, ids] = arg.split('|'), l = setsOf(ids.split(','));
  if (k === 'cam') { l.forEach((m) => { m.cam = v; }); toast(el, `Camera set to ${v}`); } else toast(el, `Assigned to ${v}`);
  P.menu = null; return true;
});
DLG.calconfirm = (d) => { const l = setsOf(d.ids), tr = d.verb === 'trash'; return `<div class="scrim"><div class="dialog dialog-s" role="dialog" aria-modal="true" aria-label="${tr ? 'Move to Trash' : 'Remove from library'}"><div class="dialog-head"><div class="titles"><h2>${tr ? 'Move to Trash' : 'Remove from library'}</h2></div><button class="btn btn-quiet btn-icon btn-sm" data-x="dlgx" aria-label="Close">${sm('x')}</button></div>
  <div class="dialog-body"><ul class="cfl">${l.map((m) => `<li>${ck(m.kind)} ${esc(m.cam)} ${m.filter ? fl(m.filter) : ''} <span class="t-3">${fx(m.exp)} · ${dl(m.date)} · ${m.frames} frames</span></li>`).join('')}</ul></div>
  <div class="dialog-foot"><span style="flex:1"></span><button class="btn" data-x="dlgx">Cancel</button><button class="btn btn-danger" data-x="calconfirm" data-arg="${d.verb}">${sm('trash')}${tr ? 'Move to Trash' : 'Remove'}</button></div></div></div>`; };
H.calconfirm = (verb) => { const ids = S.dlg.ids; C.masters = C.masters.filter((m) => !ids.includes(m.id)); C.raws = C.raws.filter((m) => !ids.includes(m.id)); ids.forEach((id) => C.sel.delete(id)); S.dlg = null; toast(verb === 'trash' ? 'Moved to Trash' : 'Removed from library'); };

/* ---------- Coverage: pick a master for one cell (masters only; always editable, set or unset) ---------- */
H.calcell = (a, el) => openPop('calcell', el, { cell: a, anchor: a }, 330);
POP.calcell = (p) => {
  const [sid, i] = p.cell.split(':'), s = SESSIONS.find((x) => x.id === sid), c = cellInfo(s, +i), k = KI[+i];
  return `<div class="calpick"><div class="menu-label">${ck(k)} ${KN(k)} · ${esc(K.TBY[s.t].n)} ${s.f} · ${s.night}</div>${c.all.map((m) => { const is = issuesOf(s, +i, m); return `<button class="menu-item" data-x="calsetm" data-arg="${sid}:${i}:${m.id}"><span class="cst st-${is.length ? 'warn' : 'ok'}">${sm(is.length ? 'warning' : 'check')}</span>${dl(m.date)} · ${m.frames} fr · ${fx(m.exp)}${is.length ? `<span class="meta">${esc(is[0])}</span>` : (c.m && c.m.id === m.id ? `<span class="meta">${sm('check')}</span>` : '')}</button>`; }).join('')}<div class="menu-sep"></div><button class="menu-item" data-x="calsetm" data-arg="${sid}:${i}:none">${sm('minus')}None</button>${C.chosen[sid + ':' + i] ? `<button class="menu-item" data-x="calsetm" data-arg="${sid}:${i}:auto">${sm('undo')}Best match</button>` : ''}</div>`;
};
H.calsetm = (a) => { const [sid, i, mid] = a.split(':'); if (mid === 'auto') delete C.chosen[sid + ':' + i]; else C.chosen[sid + ':' + i] = mid; };

/* ---------- Assign dialog: sessions x masters table, same for Coverage, Sessions (9A) and Projects (9B) ---------- */
function openAssign(sids, mids) {
  let rows = sids;
  if (!rows) { const ms = setsOf(mids); rows = lights().filter((s) => ms.some((m) => m.cam === K.lightMeta(s).cam)).map((s) => s.id); }
  const val = {};
  rows.forEach((sid) => { const s = SESSIONS.find((x) => x.id === sid); KI.forEach((k, i) => { val[sid + ':' + i] = C.chosen[sid + ':' + i] || ''; if (mids) setsOf(mids).forEach((m) => { if (m.kind === k && m.cam === K.lightMeta(s).cam && (i !== 1 || m.filter === s.f) && (i !== 0 || m.exp === s.exp)) val[sid + ':' + i] = m.id; }); }); });
  S.dlg = { kind: 'calassign', rows, val, only: mids ? new Set(rows.filter((sid) => KI.some((k, i) => val[sid + ':' + i] && val[sid + ':' + i] !== (C.chosen[sid + ':' + i] || '')))) : null };
}
H.calassign = (a) => openAssign(a.split(','));
H.calassignsess = () => openAssign([...C.asel]);
H.calassignsel = () => openAssign(null, [...C.sel]);
DLG.calassign = (d) => {
  const rows = d.rows.map((sid) => SESSIONS.find((x) => x.id === sid)).filter(Boolean);
  const body = rows.map((s) => `<tr><td>${fl(s.f)} <span class="t-3">${s.exp} s</span></td><td>${s.night}</td><td>${esc(K.TBY[s.t].n)}</td>${KI.map((k, i) => { const all = cands(s, i), v = d.val[s.id + ':' + i]; return `<td>${all.length ? `<select class="input" data-xc="calasv" data-arg="${s.id}:${i}" aria-label="${KN(k)}"><option value="" ${v === '' ? 'selected' : ''}>Best match</option>${all.map((m) => `<option value="${m.id}" ${v === m.id ? 'selected' : ''}>${dl(m.date)} · ${m.frames} fr · ${fx(m.exp)}${issuesOf(s, i, m).length ? ' · check' : ''}</option>`).join('')}<option value="none" ${v === 'none' ? 'selected' : ''}>None</option></select>` : `<span class="kcell dis">${ck(k)}<span class="cst st-no">${sm('x')}</span></span>`}</td>`; }).join('')}</tr>`).join('');
  return `<div class="scrim"><div class="dialog dialog-xl wb3" role="dialog" aria-modal="true" aria-label="Assign masters"><div class="dialog-head"><div class="titles"><h2>Assign masters</h2></div><button class="btn btn-quiet btn-icon btn-sm" data-x="dlgx" aria-label="Close">${sm('x')}</button></div>
  <div class="dialog-body"><div class="table-wrap scr3"><table class="tbl dense"><thead><tr><th>Session</th><th>Night</th><th>Target</th>${KI.map((k) => `<th>${ck(k)} ${KN(k)}</th>`).join('')}</tr></thead><tbody>${body}</tbody></table></div></div>
  <div class="dialog-foot"><span style="flex:1"></span><button class="btn" data-x="dlgx">Cancel</button><button class="btn btn-primary" data-x="calassapply">${sm('check')}Assign</button></div></div></div>`;
};
HC.calasv = (v, el, a) => { S.dlg.val[a] = v; };
H.calassapply = () => { Object.entries(S.dlg.val).forEach(([k, v]) => { if (v === '') delete C.chosen[k]; else C.chosen[k] = v; }); const n = S.dlg.rows.length; S.dlg = null; toast(`Assigned to ${n} session${n === 1 ? '' : 's'}`); };

/* ================= Stacking wizard (opened from the Library only) =================
   Steps follow WBPP: add frames, group by keys, match to lights, integration per master type, output. */
const STEPS = [['frames', 'Frames', 'files'], ['group', 'Grouping', 'layout-grid'], ['match', 'Matching', 'link'], ['integrate', 'Integration', 'sliders'], ['output', 'Output', 'archive']];
const REJ = ['Winsorized Sigma Clipping', 'Sigma Clipping', 'Linear Fit Clipping', 'Percentile Clipping', 'Generalized ESD', 'Min/Max', 'No rejection'];
const NORM = ['None', 'Additive', 'Multiplicative', 'Additive with scaling'];
const WG = ['Don’t care', 'Noise evaluation'];
const KEYS = [['bin', 'Binning', 'DFB'], ['exp', 'Exposure', 'DFB'], ['gain', 'Gain', 'DFB'], ['offset', 'Offset', 'DFB'], ['temp', 'Temperature', 'DFB'], ['filter', 'Filter', 'F'], ['night', 'Night', 'DFB']];
const PRESET = (k) => ({ rej: REJ[0], lo: k === 'F' ? 3 : 4, hi: 3, norm: k === 'F' ? 'Multiplicative' : 'None', w: WG[0], comb: 'Average' });
const CALVOLS = [...LOCS.filter((l) => l.role === 'Calibration').map((l) => ({ name: l.name, path: l.path, free: '1.2 TB free' })), { name: 'Calibration (NAS)', path: '/Volumes/Backup/Calibration', free: '3.4 TB free' }];
const ARCHVOLS = [{ name: 'Backup archive', path: '/Volumes/Backup/Archive', free: '3.4 TB free' }];
const TOKENS = [['frame_type', 'D F B'], ['camera', ''], ['filter', 'flats'], ['exposure', ''], ['gain', ''], ['offset', ''], ['binning', ''], ['set_temp', ''], ['date', '']];
const freshWb = (sel) => ({
  step: 'frames', sel: new Set(sel), kf: new Set(),
  keys: { D: { bin: 1, exp: 1, gain: 1, offset: 1, temp: 1, night: 0 }, F: { bin: 1, exp: 0, gain: 1, offset: 1, temp: 0, filter: 1, night: 1 }, B: { bin: 1, exp: 0, gain: 1, offset: 1, temp: 1, night: 0 } }, tol: { exp: 1, temp: 1 },
  match: { dexp: 5, dtemp: 3, dgain: true, doff: true, fwin: 'Same or next night', frot: 2, fcal: 'Bias', btemp: 3, bgain: true, boff: true },
  integ: { B: PRESET('B'), D: PRESET('D'), F: PRESET('F') },
  out: { engine: 'PlateVault (built-in)', fmt: 'XISF 32-bit float', vol: CALVOLS[0].name, pattern: '{frame_type}_{camera}_{filter}_g{gain}_{exposure}s_{date}', replace: false, assign: true, raws: 'keep', avol: ARCHVOLS[0].name }, run: null,
});
H.wbopen = () => { S.dlg = null; C.wb = freshWb(C.raws.map((m) => m.id)); };
H.wbsel = () => { C.wb = freshWb([...C.sel].filter((id) => C.raws.find((m) => m.id === id))); };
H.wbhome = () => { C.wb = freshWb(C.raws.filter((m) => m.kind === 'F').map((m) => m.id)); C.tab = 'library'; C.show = 'raw'; location.hash = '#/calibration/split'; };
H.wbclose = () => { if (C.wb && C.wb.run && C.wb.run.state === 'running') return; C.wb = null; };
H.wbstep = (s) => { C.wb.step = s; };
const si = () => STEPS.findIndex((x) => x[0] === C.wb.step);
H.wbnext = () => { C.wb.step = STEPS[Math.min(STEPS.length - 1, si() + 1)][0]; };
H.wbback = () => { C.wb.step = STEPS[Math.max(0, si() - 1)][0]; };
H.wbkf = (k) => { const w = C.wb; w.kf.has(k) ? w.kf.delete(k) : w.kf.add(k); };
H.wbselall = (k) => { const w = C.wb; C.raws.filter((m) => k === 'all' || m.kind === k || m.date === k).forEach((m) => w.sel.add(m.id)); };
H.wbselnone = () => C.wb.sel.clear();
H.wbtok = (t) => { C.wb.out.pattern += `{${t}}`; };
HC.wbset = (v, el, id) => { v ? C.wb.sel.add(id) : C.wb.sel.delete(id); };
HC.wbkey = (v, el, a) => { const [k, p] = a.split('.'); C.wb.keys[k][p] = v ? 1 : 0; };
HC.wbtol = (v, el, k) => { C.wb.tol[k] = Math.max(0, +v || 0); };
HC.wbmatch = (v, el, k) => { C.wb.match[k] = el.type === 'checkbox' ? v : el.type === 'number' ? Math.max(0, +v || 0) : v; };
HC.wbinteg = (v, el, a) => { const [k, f] = a.split('.'); C.wb.integ[k][f] = el.type === 'number' ? +v : v; };
HC.wbout = (v, el, k) => { C.wb.out[k] = v; };

/* Groups: raw sets that share every checked key (per kind) are integrated into one master. */
function groupsOf(w) {
  const sets = C.raws.filter((m) => w.sel.has(m.id)), out = [], bE = [], bT = [];
  const bucket = (arr, v, tol) => { for (const x of arr) if (Math.abs(x - v) <= tol) return x; arr.push(v); return v; };
  sets.forEach((m) => {
    const ky = w.keys[m.kind], k = [m.kind, m.cam, ky.bin ? m.bin : '', ky.exp ? bucket(bE, m.exp, w.tol.exp) : '', ky.gain ? m.gain : '', ky.offset ? m.offset : '', ky.temp ? bucket(bT, m.temp, w.tol.temp) : '', ky.filter ? m.filter : '', ky.night ? m.date : ''].join('|');
    let g = out.find((x) => x.k === k);
    if (!g) { g = { k, kind: m.kind, cam: m.cam, frames: 0, sets: [], v: { bin: new Set(), exp: new Set(), gain: new Set(), offset: new Set(), temp: new Set(), filter: new Set(), night: new Set() }, soft: m.soft }; out.push(g); }
    g.frames += m.frames; g.sets.push(m.id);
    [['bin', m.bin], ['exp', m.exp], ['gain', m.gain], ['offset', m.offset], ['temp', m.temp], ['filter', m.filter], ['night', m.date]].forEach(([p, x]) => g.v[p].add(x));
  });
  out.forEach((g) => { g.bin = [...g.v.bin][0]; g.exp = [...g.v.exp][0]; g.gain = [...g.v.gain][0]; g.offset = [...g.v.offset][0]; g.temp = [...g.v.temp][0]; g.filter = [...g.v.filter][0]; g.dates = [...g.v.night].sort(); g.date = g.dates[g.dates.length - 1]; g.name = fname(w.out.pattern, g); });
  return out.sort((a, b) => KINDS.indexOf(a.kind) - KINDS.indexOf(b.kind) || a.cam.localeCompare(b.cam));
}
const gval = (g, p, w) => {
  const s = [...g.v[p]].sort((a, b) => (a > b ? 1 : -1)), keyed = !!w.keys[g.kind][p];
  const f = { bin: (x) => `${x}×${x}`, exp: fx, gain: (x) => x, offset: (x) => x, temp: (x) => `${x} °C`, filter: (x) => x || '·', night: dl }[p];
  if (p === 'filter' && g.kind !== 'F') return '·';
  const t = s.length === 1 ? f(s[0]) : p === 'night' ? `${dl(s[0])} – ${dl(s[s.length - 1])}` : `${f(s[0])} – ${f(s[s.length - 1])}`;
  return `<span class="${keyed ? '' : 'unkeyed'}"${keyed ? '' : ' data-tip="Not a grouping key, values differ"'}>${t}</span>`;
};
const COLS = [['bin', 'Bin'], ['exp', 'Exposure'], ['gain', 'Gain'], ['offset', 'Offset'], ['temp', 'Temp'], ['filter', 'Filter'], ['night', 'Night']];
const gtable = (gs, w, name) => `<div class="table-wrap scr3 gtw"><table class="tbl dense tbl-plain gt"><thead><tr><th class="c-st">Kind</th><th>Camera</th>${COLS.map(([p, l]) => `<th${p === 'exp' || p === 'gain' || p === 'offset' || p === 'temp' ? ' class="num"' : ''}>${l}</th>`).join('')}<th class="num">Frames</th>${name ? '<th>Name</th>' : ''}</tr></thead><tbody>${gs.map((g) => `<tr><td class="c-st">${ck(g.kind)}</td><td>${g.cam}</td>${COLS.map(([p]) => `<td${p === 'exp' || p === 'gain' || p === 'offset' || p === 'temp' ? ' class="num"' : ''}>${gval(g, p, w)}</td>`).join('')}<td class="num" data-tip="${g.sets.length} sets">${g.frames}</td>${name ? `<td class="t-data trunc">${esc(g.name)}</td>` : ''}</tr>`).join('') || `<tr><td colspan="12" class="t-3" style="padding:10px"></td></tr>`}</tbody></table></div>`;

/* Master names: tokens as in Settings > Naming. A token with no value is left out with one separator. */
function fname(p, g) {
  const val = { frame_type: KN(g.kind).toLowerCase(), camera: g.cam.replace(/\s+/g, '-'), filter: g.kind === 'F' ? g.filter : '', exposure: g.exp < 0.01 ? '0.001' : g.exp, gain: g.gain, offset: g.offset, binning: `${g.bin}x${g.bin}`, set_temp: g.temp, date: g.date };
  return p.replace(/[-_ ]?\{([a-z_]+)\}/g, (m, t) => (t in val ? (val[t] === '' ? '' : m.replace(/\{[a-z_]+\}/, val[t])) : m)).replace(/^[-_ ]+/, '');
}
function nameError(w, gs) {
  const p = w.out.pattern.trim(); if (!p) return 'Name is empty';
  const bad = [...p.matchAll(/\{([^}]*)\}/g)].map((m) => m[1]).filter((t) => !TOKENS.some(([x]) => x === t)); if (bad.length) return `Unknown token {${bad[0]}}`;
  if ((p.match(/\{/g) || []).length !== (p.match(/\}/g) || []).length) return 'Unbalanced braces';
  if (/[\\/:*?"<>|]/.test(p)) return 'Characters not allowed: \\ / : * ? " < > |';
  const seen = new Set(); for (const g of gs) { if (seen.has(g.name)) return `Two masters would be named ${g.name}`; seen.add(g.name); }
  if (!w.out.replace) { const ex = C.masters.find((m) => gs.some((g) => g.kind === m.kind && fname(p, { ...g, ...m, date: m.date }) === g.name && g.cam === m.cam && g.gain === m.gain && g.exp === m.exp && g.filter === m.filter && g.date === m.date)); if (ex) return 'Name taken by an existing master'; }
  return '';
}

/* matching preview: how many lights each kind reaches with the rules of this run */
function fits(s, i, m, mt, dates) {
  const L = K.lightMeta(s); if (m.cam !== L.cam || m.kind !== KI[i]) return false;
  if (i === 0) return Math.abs(m.exp - s.exp) <= (s.exp * mt.dexp) / 100 && (!mt.dgain || m.gain === L.gain) && (!mt.doff || m.offset === L.offset) && Math.abs(m.temp - L.temp) <= mt.dtemp;
  if (i === 1) { const win = { 'Same night': 0, 'Same or next night': 1, '30 nights': 30, '60 nights': 60 }[mt.fwin]; return m.filter === s.f && m.gain === L.gain && dates.some((d) => Math.abs(days(d, K.isoNight(s.night))) <= win); }
  return (!mt.bgain || m.gain === L.gain) && (!mt.boff || m.offset === L.offset) && Math.abs(m.temp - L.temp) <= mt.btemp;
}
function reach(w, gs, i) {
  const need = lights().filter((s) => s.cal[i] !== 'na');
  const ok = need.filter((s) => C.masters.some((m) => fits(s, i, m, w.match, [m.date])) || gs.some((g) => fits(s, i, g, w.match, g.dates))).length;
  return { ok, n: need.length };
}
function warnings(w, gs) {
  const o = [];
  if (w.match.fcal === 'Bias') gs.filter((g) => g.kind === 'F').forEach((g) => { if (!C.masters.some((m) => m.kind === 'B' && m.cam === g.cam && m.gain === g.gain) && !gs.some((x) => x.kind === 'B' && x.cam === g.cam && x.gain === g.gain)) o.push(`${g.filter || 'Flat'} flats on ${g.cam} have no bias`); });
  gs.filter((g) => g.frames < 3).forEach((g) => o.push(`${KN(g.kind)} group of ${g.frames} frames is too small for rejection`));
  return o;
}
const wbSel = (name, val, opts, a) => `<select class="input" data-xc="${name}" data-arg="${a}">${opts.map((o) => `<option ${o === val ? 'selected' : ''}>${o}</option>`).join('')}</select>`;
const numF = (l, name, a, v, suf, extra = '') => `<label class="field f3"><span class="field-label">${l}</span><label class="input input-num"><input type="number" ${extra} data-live="1" data-xc="${name}" data-arg="${a}" value="${v}">${suf ? `<span class="suffix">${suf}</span>` : ''}</label></label>`;
const chk = (name, a, on, l) => `<label class="check row3"><input type="checkbox" data-xc="${name}" data-arg="${a}" ${on ? 'checked' : ''}><span>${l}</span></label>`;

const SRL = { 'Winsorized Sigma Clipping': 'rej w', 'Sigma Clipping': 'rej s', 'Linear Fit Clipping': 'rej l', 'Percentile Clipping': 'rej p', 'Generalized ESD': 'rej g', 'Min/Max': 'min', 'No rejection': 'sum' };
const SNM = { None: '-nonorm', Additive: '-norm=add', Multiplicative: '-norm=mul', 'Additive with scaling': '-norm=addscale' };
function sirilScript(w, gs) {
  const L = ['requires 1.2.0', 'setext fit', '# attempt folder: PlateVault <uuid> (inputs copied to PlateVault inputs/)'];
  ['B', 'D', 'F'].forEach((k) => gs.filter((g) => g.kind === k).forEach((g) => {
    const c = w.integ[k], rej = SRL[c.rej], s = rej.startsWith('rej') ? `${rej} ${c.lo} ${c.hi}` : rej, nm = k === 'B' ? 'bias' : k === 'D' ? 'dark' : 'flat';
    L.push('', `# ${KN(k)} · ${g.cam} · ${g.frames} frames${k === 'F' ? ' · ' + g.filter : ''}`, `cd "PlateVault inputs/${g.name}"`, `convert ${nm} -out=../process`, 'cd ../process');
    if (k === 'F' && w.match.fcal === 'Bias') L.push('preprocess flat -bias=bias_stacked');
    L.push(`stack ${k === 'F' && w.match.fcal === 'Bias' ? 'pp_flat' : nm} ${s} ${SNM[c.norm]} -out=../masters/${g.name}`, 'cd ..');
  }));
  return L.join('\n');
}
const RSTEPS = ['Stack', 'Detect', 'Import', 'Register', 'Raws'];

function wbStep(w, gs) {
  if (w.step === 'frames') {
    const dates = [...new Set(C.raws.map((m) => m.date))].sort().reverse(), shown = C.raws.filter((m) => !w.kf.size || w.kf.has(m.kind));
    return `<div class="row3 wrap3">${KINDS.map((k) => `<button class="kdc sm${w.kf.has(k) ? ' on' : ''}" data-x="wbkf" data-arg="${k}" aria-pressed="${w.kf.has(k)}">${ck(k)}${C.raws.filter((m) => m.kind === k).length}</button>`).join('')}<span class="grow3"></span><span class="seg-lbl">Select</span><button class="btn btn-sm" data-x="wbselall" data-arg="all">All</button>${dates.map((d) => `<button class="btn btn-sm" data-x="wbselall" data-arg="${d}">${dl(d)}</button>`).join('')}<button class="btn btn-sm btn-quiet" data-x="wbselnone">None</button><a class="btn btn-sm" href="#/pipeline/source" data-x="wbclose">${sm('import')}Import…</a></div>
    <div class="table-wrap scr3 wbt"><table class="tbl dense"><thead><tr><th class="c-check"></th><th class="c-st">Kind</th><th>Camera</th><th>Filter</th><th class="num">Gain · offset</th><th class="num">Temp</th><th class="num">Exposure</th><th class="num">Frames</th><th>Date</th></tr></thead><tbody>${shown.map((m) => `<tr class="${w.sel.has(m.id) ? 'is-selected' : ''}"><td class="c-check"><label class="check"><input type="checkbox" data-xc="wbset" data-arg="${m.id}" ${w.sel.has(m.id) ? 'checked' : ''}></label></td><td class="c-st">${ck(m.kind)}</td>${C.groups[0] === 'camera' ? '' : `<td>${m.cam}</td>`}<td>${m.filter ? fl(m.filter) : '<span class="t-3">·</span>'}</td><td class="num">${m.gain} · ${m.offset}</td><td class="num">${m.temp} °C</td><td class="num">${fx(m.exp)}</td><td class="num">${m.frames}</td><td>${dl(m.date)}</td></tr>`).join('') || `<tr><td colspan="9">${emptyState('files', 'No raw sets')}</td></tr>`}</tbody></table></div>`;
  }
  if (w.step === 'group') {
    return `<div class="wbgrid g2"><div><h3 class="sub3">Keys ${help('Raw sets that share every checked key become one master. Camera and kind always separate groups. Tolerances merge nearby values.')}</h3>
    <table class="tbl dense tbl-plain km"><thead><tr><th></th>${KINDS.map((k) => `<th class="c-st">${ck(k)}</th>`).join('')}</tr></thead><tbody>${KEYS.map(([p, l, ap]) => `<tr><td>${l}</td>${KINDS.map((k) => `<td class="c-st">${ap.includes(k) ? `<label class="check"><input type="checkbox" data-xc="wbkey" data-arg="${k}.${p}" ${w.keys[k][p] ? 'checked' : ''} aria-label="${l} for ${KN(k)}"></label>` : '<span class="t-3">·</span>'}</td>`).join('')}</tr>`).join('')}</tbody></table>
    <div class="row3" style="margin-top:8px">${numF('Exposure tolerance', 'wbtol', 'exp', w.tol.exp, 's')}${numF('Temperature tolerance', 'wbtol', 'temp', w.tol.temp, '°C')}</div></div>
    <div><h3 class="sub3">Groups <span class="cnt3">${gs.length}</span></h3>${gtable(gs, w, false)}</div></div>`;
  }
  if (w.step === 'match') {
    const m = w.match, r = [0, 1, 2].map((i) => reach(w, gs, i)), rk = (x) => `<span class="kw"><span class="${x.ok === x.n ? 'ok' : 'no'}">${sm(x.ok === x.n ? 'check' : 'warning')}${x.ok}/${x.n}</span></span>`, ws = warnings(w, gs);
    return `<div class="mcards"><div class="icard"><div class="ic-h">${ck('D')}<b>Darks</b>${rk(r[0])}</div>${numF('Exposure within', 'wbmatch', 'dexp', m.dexp, '%')}${numF('Temperature within', 'wbmatch', 'dtemp', m.dtemp, '°C')}${chk('wbmatch', 'dgain', m.dgain, 'Gain')}${chk('wbmatch', 'doff', m.doff, 'Offset')}</div>
    <div class="icard"><div class="ic-h">${ck('F')}<b>Flats</b>${rk(r[1])}</div><div class="field f3"><span class="field-label">Window</span>${wbSel('wbmatch', m.fwin, ['Same night', 'Same or next night', '30 nights', '60 nights'], 'fwin')}</div>${numF('Rotator within', 'wbmatch', 'frot', m.frot, '°')}<div class="field f3"><span class="field-label">Calibrate with ${help('Flats take a master bias, or nothing.')}</span>${wbSel('wbmatch', m.fcal, ['Bias', 'Nothing'], 'fcal')}</div></div>
    <div class="icard"><div class="ic-h">${ck('B')}<b>Bias</b>${rk(r[2])}</div>${numF('Temperature within', 'wbmatch', 'btemp', m.btemp, '°C')}${chk('wbmatch', 'bgain', m.bgain, 'Gain')}${chk('wbmatch', 'boff', m.boff, 'Offset')}</div></div>${ws.length ? `<div class="kw" style="margin-top:8px">${kw(ws.map((x) => ['no', x]))}</div>` : ''}`;
  }
  if (w.step === 'integrate') {
    return `<div class="integ3">${KINDS.map((k) => { const n = gs.filter((g) => g.kind === k).length, c = w.integ[k], a = (f) => `${k}.${f}`; return `<div class="icard${n ? '' : ' idle'}"><div class="ic-h">${ck(k)}<b>${KN(k)}</b><span class="t-meta">${n}</span></div>
      <div class="field f3"><span class="field-label">Rejection</span>${wbSel('wbinteg', c.rej, REJ, a('rej'))}</div><div class="row3">${numF('Low σ', 'wbinteg', a('lo'), c.lo, '', 'step="0.5"')}${numF('High σ', 'wbinteg', a('hi'), c.hi, '', 'step="0.5"')}</div>
      <div class="field f3"><span class="field-label">Combination</span>${wbSel('wbinteg', c.comb, ['Average', 'Median'], a('comb'))}</div><div class="field f3"><span class="field-label">Normalisation</span>${wbSel('wbinteg', c.norm, NORM, a('norm'))}</div><div class="field f3"><span class="field-label">Weights</span>${wbSel('wbinteg', c.w, WG, a('w'))}</div></div>`; }).join('')}</div>`;
  }
  const o = w.out, err = nameError(w, gs), vol = CALVOLS.find((v) => v.name === o.vol) || CALVOLS[0], siril = o.engine.startsWith('Siril'), run = w.run;
  const script = siril ? `<div class="scriptp"><div class="row3"><b class="sub3" style="margin:0">Siril script</b><span class="chip3">siril-cli -s</span><span class="grow3"></span>${run ? `<span class="status ${run.state === 'done' ? '' : 'status-raw'}">${sm(run.state === 'done' ? 'check' : 'loader')}${run.state === 'done' ? 'Finished' : 'Running'}</span>` : '<span class="status status-quiet">Not run</span>'}<button class="btn btn-sm" data-x="wbcopy">${sm('copy')}Copy</button></div><pre class="script t-data">${esc(sirilScript(w, gs))}</pre>${run && run.log.length ? `<pre class="script log t-data">${esc(run.log.join('\n'))}</pre>` : ''}</div>` : '';
  return `<div class="wbgrid"><div class="keys3"><div class="field f3"><span class="field-label">Engine</span>${wbSel('wbout', o.engine, ['PlateVault (built-in)', 'Siril (headless)', 'PixInsight (WBPP preset)'], 'engine')}</div><div class="field f3"><span class="field-label">Format</span>${wbSel('wbout', o.fmt, ['XISF 32-bit float', 'FITS 32-bit float'], 'fmt')}</div>
  <div class="field f3"><span class="field-label">Volume</span><select class="input" data-xc="wbout" data-arg="vol" aria-label="Volume">${CALVOLS.map((v) => `<option ${v.name === o.vol ? 'selected' : ''}>${v.name}</option>`).join('')}</select><span class="t-meta t-data">${vol.path} · ${vol.free}</span></div>
  <div class="field f3${err ? ' is-invalid' : ''}"><span class="field-label">Name ${help('Tokens as in Settings > Naming. A token with no value is left out with one separator.')}</span><label class="input"><input class="t-data" data-live="1" data-xc="wbout" data-arg="pattern" value="${esc(o.pattern)}" aria-invalid="${!!err}"></label><div class="toks">${TOKENS.map(([t, h]) => `<button class="tokc" data-x="wbtok" data-arg="${t}" data-tip="${h ? 'for ' + h : 'Insert'}">{${t}}</button>`).join('')}</div>${err ? `<span class="ferr">${sm('warning')}${esc(err)}</span>` : ''}</div>
  ${chk('wbout', 'replace', o.replace, 'Replace a master with the same name')}${chk('wbout', 'assign', o.assign, 'Assign to matching sessions')}
  <div class="field f3"><span class="field-label">Raw frames after stacking ${help('Default from Settings > Matching > Raw frames. Archive and Trash need the raw retirement step (bead 1dhpb).')}</span>${wbSel('wbout', o.raws === 'keep' ? 'Keep' : o.raws === 'archive' ? 'Archive' : 'Move to Trash', ['Keep', 'Archive', 'Move to Trash'], 'rawsl')}${o.raws === 'archive' ? `<select class="input" data-xc="wbout" data-arg="avol" aria-label="Archive volume">${ARCHVOLS.map((v) => `<option ${v.name === o.avol ? 'selected' : ''}>${v.name}</option>`).join('')}</select>` : ''}${o.raws === 'trash' ? `<span class="status status-warn">${sm('trash')}${gs.reduce((a, g) => a + g.frames, 0)} frames, after the masters register</span>` : ''}</div></div>
  <div><h3 class="sub3">Masters to create <span class="cnt3">${gs.length}</span></h3>${gtable(gs, w, true)}</div></div>${script}`;
}
HC.wbout = (v, el, k) => { const o = C.wb.out; if (k === 'rawsl') o.raws = { Keep: 'keep', Archive: 'archive', 'Move to Trash': 'trash' }[v]; else o[k] = v; };
H.wbcopy = () => toast('Script copied');

function wbDialog() {
  const w = C.wb; if (!w) return '';
  const gs = groupsOf(w), ws = warnings(w, gs), err = nameError(w, gs), run = w.run;
  const badge = { frames: w.sel.size, group: gs.length };
  const node = ([k, l, i]) => `<button class="gnode${w.step === k ? ' on' : ''}" data-x="wbstep" data-arg="${k}" aria-pressed="${w.step === k}">${sm(i)}<b>${l}</b>${badge[k] != null ? `<span class="cnt3">${badge[k]}</span>` : ''}</button>`;
  const graph = `<div class="graph3">${STEPS.map((s, j) => (j ? `<span class="garr">${sm('arrow')}</span>` : '') + node(s)).join('')}</div>`;
  const rsteps = run ? `<span class="rsteps">${RSTEPS.map((x, j) => { const st = run.state === 'done' || j < run.i ? 'done' : j === run.i ? 'run' : 'todo'; return `<span class="rs rs-${st}">${sm(st === 'done' ? 'check' : st === 'run' ? 'loader' : 'circle')}${x}</span>`; }).join('')}</span>` : '';
  const foot = run && run.state === 'done'
    ? `<span class="summary kw">${kw([['ok', `${run.made.length} masters`], ['ok', { keep: 'Raws kept', archive: 'Raws archived', trash: 'Raws in Trash' }[w.out.raws]]])}</span><button class="btn" data-x="wbclose">Close</button><button class="btn btn-primary" data-x="wbview">${sm('calibration')}View masters</button>`
    : run ? `<span class="summary">${rsteps}</span><button class="btn" aria-disabled="true">Stacking…</button>`
    : `<span class="summary kw">${ws.length ? kw([['no', ws.length === 1 ? ws[0] : `${ws.length} warnings`]]) : ''}</span>${w.step !== 'frames' ? `<button class="btn" data-x="wbback">${sm('chevron-left')}Back</button>` : ''}${w.step !== 'output' ? `<button class="btn btn-primary" data-x="wbnext" ${w.sel.size ? '' : 'aria-disabled="true"'}>Next${sm('chevron-right')}</button>` : `<button class="btn btn-primary" data-x="wbrun" ${gs.length && !err ? '' : 'aria-disabled="true"'}>${sm('play')}Stack</button>`}`;
  return `<div class="scrim"><div class="dialog dialog-xl wb3" role="dialog" aria-modal="true" aria-label="Stack calibration frames"><div class="dialog-head"><div class="titles"><h2>Stack</h2></div>${help('Same steps as PixInsight WBPP: add frames, group them by keys, match masters to lights, set integration per master type, write the masters to the Calibration volume.')}<button class="btn btn-quiet btn-icon btn-sm" data-x="wbclose" aria-label="Close">${sm('x')}</button></div>
  <div class="dialog-body wbbody">${graph}<div class="wbstep">${wbStep(w, gs)}</div></div><div class="dialog-foot">${foot}</div></div></div>`;
}
H.wbview = () => { C.wb = null; C.tab = 'library'; C.show = 'masters'; };
H.wbrun = () => {
  const w = C.wb, gs = groupsOf(w); if (!gs.length || nameError(w, gs) || w.run) return;
  w.run = { state: 'running', i: 0, log: [], made: [] };
  const siril = w.out.engine.startsWith('Siril');
  if (siril) w.run.log.push('siril-cli -s PlateVault.ssf', 'log: Siril 1.2 headless');
  let i = 0;
  const tick = setInterval(() => {
    i++;
    if (i < RSTEPS.length) { w.run.i = i; if (siril) w.run.log.push(`log: ${RSTEPS[i - 1]} done`); repaintAll(); return; }
    clearInterval(tick);
    const id0 = C.masters.length + 100;
    gs.forEach((g, j) => { const m = { id: 'ms' + (id0 + j), kind: g.kind, cam: g.cam, gain: g.gain, offset: g.offset, temp: g.temp, exp: g.exp, bin: g.bin, filter: g.kind === 'F' ? g.filter : '', frames: g.frames, date: g.date, state: 'master', soft: w.out.engine.split(' ')[0] }; C.masters.push(m); C.newIds.add(m.id); w.run.made.push(m); if (w.out.assign) lights().forEach((s) => KI.forEach((k, ii) => { if (k === g.kind && matches(s, ii, m, true) && (ii !== 0 || m.exp === s.exp) && !C.chosen[s.id + ':' + ii]) C.chosen[s.id + ':' + ii] = m.id; })); });
    const used = new Set(gs.flatMap((g) => g.sets)); C.raws = C.raws.filter((m) => !used.has(m.id)); used.forEach((id) => C.sel.delete(id));
    w.run.state = 'done'; w.run.i = RSTEPS.length; if (siril) w.run.log.push('log: finished'); repaintAll();
  }, 450);
};
LAYERS.push(() => wbDialog());
ESC.push(() => { if (C.wb && !(C.wb.run && C.wb.run.state === 'running')) { C.wb = null; return true; } return false; });
