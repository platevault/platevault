/* Iteration 9A: Session detail. Stepper, Target (with Use / pick another), calibration frames you can change, frame viewer with strip, several Projects.
   Real app: LIB-FR-20 (intake flow Target > Rig > Review, then Ready), LIB-FR-23 (calibration pinned, suggested or No..., Reassign per kind),
   PIX-FR-18 / spec 067 (frame review), PRJ-FR-09 (only a Ready session joins a Project). */
import { RIGS, TARGETS, SESSIONS, mins, fmtMin } from './data.js';
import { sm, esc, fl, btn, tname, shell, evValues } from './app.js';
import { ST, help, setTarget, needsTarget, tsrc, whyNeeds } from './screens3a.js';
import { frame, frameList, setBack } from './screens4a.js';
import { keysHelpBtn } from './shared-menu.js';
import { frameViewer, frameCard } from './frames10.js';
import { graphsTab, graphsSection } from './session11.js';
import { targetSelect, tsOn, tsClear, tsSet, tsGet } from './shared-target.js';
import { regAct, regMenu, regKey, place, posStyle, toast } from './shared-core.js';

const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + 's'}`;
/* Projects a session sits in. The first is s.pn, the others are a fixture (a session can serve more than one Project). */
SESSIONS.slice(0, 5).forEach((s) => { s.pnx = ['Helix SHO'].filter(() => s.f === 'L' || s.f === 'R'); });
export const projsOf = (s) => [s.pn, ...(s.pnx || [])].filter(Boolean);

/* calibration masters the library holds, per kind. Fixture. */
const CAL = [
  ['Dark', [['d1', 'Master dark 2026-12-01', 'gain 100 · offset 30 · −10 °C · 30 frames · 300 s', true], ['d2', 'Master dark 2026-11-14', 'gain 100 · offset 30 · −10 °C · 20 frames · 300 s', true], ['d3', 'Master dark 2026-10-02', 'gain 125 · offset 30 · −10 °C · 25 frames · 120 s', false]]],
  ['Flat', [['f1', 'Master flat 2026-12-12', 'filter L · gain 100 · 40 frames · rotator 90°', true], ['f2', 'Master flat 2026-11-20', 'filter L · gain 100 · 35 frames · rotator 67°', true]]],
  ['Bias', [['b1', 'Master bias 2026-11-20', 'gain 100 · offset 30 · 100 frames', true], ['b2', 'Master bias 2026-09-04', 'gain 100 · offset 30 · 50 frames', true]]],
];
const pick = (s, i) => { s.calPick ||= s.cal.map((v, k) => (v === 'ok' ? CAL[k][1][0][0] : null)); return s.calPick[i]; };
const candOf = (i, id) => CAL[i][1].find((c) => c[0] === id);
/* the picked master does not fit this session (fixture flag on the candidate) */
const cmis = (s, i) => { const id = pick(s, i), c = id ? candOf(i, id) : null; return !!c && !c[3]; };
{ const sx = SESSIONS.find((x) => x.id === 's16'); if (sx) { pick(sx, 0); sx.calPick[0] = 'd3'; } } /* fixture: s16 has a dark of the wrong gain */

const visibleIds = () => SESSIONS.filter((s) => !s.ret).map((s) => s.id);
const mark = (s, i, v) => { s.fx ||= {}; s.fx[i] = v; s.usable = s.frames - frameList(s).filter((f) => !f.ok).length; };

/* a small generated field per frame: stars with a size from the HFR, so a bad frame looks soft */
function tile(s, f, big) {
  const seed = (s.id.charCodeAt(1) * 31 + f.i * 17) % 97, w = big ? 360 : 64, h = big ? 240 : 44, soft = parseFloat(f.hfr) > 2.3 || !f.ok, r0 = (big ? 2.4 : 1.1) * (soft ? 1.8 : 1);
  let st = '';
  let z = seed * 2654435761 + 1; const rnd = () => { z = (z ^ (z << 13)) >>> 0; z = (z ^ (z >>> 17)) >>> 0; z = (z ^ (z << 5)) >>> 0; return z / 4294967296; };
  for (let k = 0; k < (big ? 46 : 12); k++) { const x = rnd() * w, y = rnd() * h, r = r0 * (0.5 + rnd()); st += `<circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="${r.toFixed(1)}" opacity="${soft ? 0.55 : 0.9}"/>`; }
  return `<svg viewBox="0 0 ${w} ${h}" class="ftile" aria-hidden="true" preserveAspectRatio="xMidYMid slice"><rect width="${w}" height="${h}" fill="#0c1018"/><g fill="#e8eefc"${soft ? ' filter="url(#b9)"' : ''}>${st}</g></svg>`;
}
const BLUR = '<svg width="0" height="0" aria-hidden="true" style="position:absolute"><filter id="b9"><feGaussianBlur stdDeviation="0.8"/></filter></svg>';

export function sessionDetail9(P) {
  const s = SESSIONS.find((x) => x.id === P.id);
  const back = `<nav class="crumbs"><a href="#/sessions/${ST.grp || 'night'}">Sessions</a>${sm('chevron-right')}</nav>`;
  if (!s) return shell(P, 'sessions', `${back} Session`, '', `<div class="page">${frame('empty', 'info', 'This session is not in the library', 'It was removed or the link is old.', btn('Back to Sessions', 'goto', { arg: '#/sessions/night', k: 'btn-primary btn-sm' }))}</div>`);
  setBack(s.id);
  const needs = needsTarget(s), [sic, stip] = tsrc(s), E = evValues(s), nOk = E.filter((e) => e.st === 1).length;
  const frames = frameList(s), bad = frames.filter((f) => !f.ok).length, fsel = (P.fsel ||= new Set());
  if (P.fselId !== s.id) { P.fselId = s.id; P.fsel = new Set(); P.fcur = 0; P.stab = 'details'; tsClear(P, 'sd-t'); }
  if (window.__pvOpen && window.__pvOpen.sid === s.id) { P.fcur = window.__pvOpen.frame; P.stab = 'review'; window.__pvOpen = null; } /* opened from a double-click elsewhere (frames10.js openReview) */
  const tab = P.stab || 'details';
  const cur = Math.max(0, Math.min(frames.length - 1, P.fcur || 0)), cf = frames[cur];
  const ids = visibleIds(), ix = ids.indexOf(s.id), rigSaved = ST.saved.has(s.rig), pj = projsOf(s);
  const calOk = s.cal.every((c) => c !== 'no');

  const projChip = pj.length === 0 ? '<span class="t-3">No Project</span>' : pj.length === 1 ? `<a class="tlink" href="#/project/tabs">${sm('projects')}${esc(pj[0])}</a>` : `<button class="btn btn-sm btn-quiet" data-a="s9proj" data-tip="${esc(pj.join(', '))}">${sm('projects')}${esc(pj[0])} <span class="chip-n">+${pj.length - 1}</span>${sm('chevron-down')}</button>`;
  const strip = `<div class="dstrip"><span class="row-flex">${fl(s.f)}<b>${s.exp} s</b></span><span>${s.night}</span><span>${plural(s.frames, 'frame')} · ${fmtMin(mins(s))}</span><span class="trunc">${rigSaved ? '' : sm('warning')}${esc(RIGS[s.rig])}</span>${projChip}${s.q === 'good' ? `<span class="status">${sm('check')}Good</span>` : s.q === 'bad' ? `<span class="status status-warn">${sm('x')}Bad</span>` : ''}${s.ret ? `<span class="status status-quiet">${sm('archive')}Retired</span>` : ''}<span class="grow"></span><span class="t-meta">${ix + 1} of ${ids.length}</span>${btn('', 'sprev4', { k: 'btn-sm btn-quiet btn-icon', i: 'chevron-left', tip: 'Previous session' })}${btn('', 'snext4', { k: 'btn-sm btn-quiet btn-icon', i: 'chevron-right', tip: 'Next session' })}</div>`;

  /* stepper: the intake flow of LIB-FR-20 (Target, Rig, Review) plus the two things a Project needs (calibration settled, in a Project). Ready = the first four are done. */
  const steps = [
    ['target', 'Target', needs ? 'bad' : 'ok', needs ? 'Needs a Target' : tname(s.t)],
    ['rig', 'Rig', rigSaved ? 'ok' : 'bad', rigSaved ? 'Saved' : 'Not saved'],
    ['frames', 'Review', bad ? 'warn' : 'ok', bad ? `${bad} unusable` : 'All usable'],
    ['cal', 'Calibration', calOk ? 'ok' : 'bad', calOk ? 'Settled' : 'Missing ' + ['dark', 'flat', 'bias'].filter((_, i) => s.cal[i] === 'no').join(', ')],
    ['proj', 'Project', pj.length ? 'ok' : 'todo', pj.length ? (pj.length > 1 ? `${pj.length} Projects` : pj[0]) : 'None'],
  ];
  const ready = steps.slice(0, 4).every((x) => x[2] !== 'bad');
  const stepper = `<nav class="stepper9" aria-label="Steps for this session"><ol>${steps.map(([k, l, st, txt], i) => `<li class="st-${st}"><button data-a="s9go" data-arg="sec-${k}"><span class="dot">${st === 'ok' ? sm('check') : st === 'bad' ? sm('warning') : st === 'warn' ? sm('warning') : i + 1}</span><span class="lb"><b>${l}</b><span class="t-meta">${esc(txt)}</span></span></button></li>`).join('')}</ol><span class="status ${ready ? '' : 'status-quiet'}">${sm(ready ? 'check' : 'minus')}${ready ? 'Ready' : 'Not ready'}</span>${help('Ready sessions can join a Project. Target, Rig, Review and Calibration must be done first.')}</nav>`;

  const evRows = E.map((e) => `<span class="${e.st === 1 ? 'ok' : e.st === -1 ? 'no' : 'na'}" data-tip="${esc(e.text)}">${sm(e.st === 1 ? 'check' : e.st === -1 ? 'x' : 'minus')}<b>${e.name}</b> ${esc(e.text)}</span>`).join('');
  const picker = `<div class="tpick9">${targetSelect(P, 'sd-t', { label: 'Search for another Target', placeholder: 'Search for another Target', inProject: [] })}</div>`;
  const target = `<section class="section dsec" id="sec-target"><div class="row-flex dhead"><h2>Target</h2><b>${esc(tname(s.t))}</b><span class="t-3">${esc(TARGETS[s.t].long)}</span><span class="src-ico${needs ? ' warn' : ''}" data-tip="${esc(needs ? 'Needs a Target: ' + whyNeeds(s) : stip)}">${sm(needs ? 'warning' : sic)}</span><span class="t-meta">${nOk}/4</span>${help('Pointing, field, plate solve and object name are checked against the Target. When the pointing agrees and nothing disagrees, the Target counts as confirmed (D-W124). Use confirms it by hand; pick another to change it.')}<span class="grow"></span>${needs ? btn('Use ' + tname(s.t), 'confirmone', { arg: s.id, k: 'btn-sm btn-primary', i: 'check' }) : ''}</div><span class="kw dkw">${evRows}</span>${picker}</section>`;

  const calBad = [0, 1, 2].filter((i) => cmis(s, i)), calTip = calBad.map((i) => CAL[i][0] + ' does not match').join(' · ');
  const calRows = CAL.map(([kind], i) => {
    const id = pick(s, i), c = id ? candOf(i, id) : null, st = s.cal[i], mis = cmis(s, i);
    const tip = c ? `${c[1]} · ${c[2]}${mis ? ' · does not match this session' : ''}` : st === 'na' ? `No ${kind.toLowerCase()} set` : `No ${kind.toLowerCase()} found`;
    const ico = mis ? `<span class="cal-warn" data-tip="Does not match">${sm('warning')}</span>` : sm(st === 'ok' ? 'check' : st === 'no' ? 'x' : 'minus');
    return `<tr data-tip="${esc(tip)}"><td class="c-ico">${ico}</td><td>${kind}</td><td class="trunc ${st === 'no' ? 'warn-t' : ''}">${c ? esc(c[1]) : st === 'no' ? 'Not found' : `No ${kind.toLowerCase()}`}</td><td class="c-ico"><button class="btn btn-sm btn-quiet btn-icon" data-a="s9cal" data-arg="${i}" aria-label="Set ${kind.toLowerCase()}" data-tip="Set ${kind.toLowerCase()}…">${sm('calibration')}</button></td></tr>`;
  }).join('');
  const rigCal = `<section class="section dsec" id="sec-rig"><div class="row-flex dhead"><h2>Rig</h2><span class="${rigSaved ? '' : 'warn-t'}">${rigSaved ? '' : sm('warning')}${esc(RIGS[s.rig])}${rigSaved ? '' : ' (not saved)'}</span>${rigSaved ? '' : btn('Save rig…', 'push', { arg: 'saverig', k: 'btn-sm' })}</div><div id="sec-cal" class="calnarrow"><table class="tbl dense tbl-plain"><thead><tr><th class="c-ico" style="width:44px"></th><th style="width:48px">Kind</th><th>Frame</th><th class="c-ico" style="width:48px"></th></tr></thead><tbody>${calRows}</tbody></table></div>${s.note ? `<div class="t-meta" style="margin-top:4px">${esc(s.note)}</div>` : ''}</section>`;

  const viewer = frameViewer(P, s);
  const nsel = fsel.size, allSel = frames.length && fsel.size === frames.length;
  const fbar = `<div class="row-flex fbar" role="toolbar" aria-label="Frame actions"><span class="t-meta">${nsel ? plural(nsel, 'frame') + ' selected' : 'Tick frames to mark several'}</span>${btn('Unusable', 'fmark', { arg: 'bad', k: 'btn-sm', i: 'x', dis: !nsel })}${btn('Usable', 'fmark', { arg: 'good', k: 'btn-sm', i: 'check', dis: !nsel })}${nsel ? btn('Clear', 'fclear', { k: 'btn-sm btn-quiet' }) : ''}</div>`;
  const rowA = (f, inner, cls = '') => `<td class="${cls}" data-a="s9frame" data-arg="${f.i}">${inner}</td>`;
  const list = `<div class="flist9">${fbar}<div class="table-wrap dframes"><table class="tbl dense tbl-plain"><thead><tr><th class="c-check"><label class="check"><input type="checkbox" data-chg="fall" aria-label="Select all frames" ${allSel ? 'checked' : ''}></label></th><th>File</th><th style="width:70px">Time</th><th class="num" style="width:60px">HFR</th><th class="c-ico" style="width:80px">Calibration</th><th class="c-ico" style="width:80px">Usable</th></tr></thead><tbody>${frames.map((f) => `<tr class="${fsel.has(f.i) ? 'is-selected' : ''}${f.i === cur ? ' cur11' : ''}" tabindex="0" data-open="${f.i}" aria-current="${f.i === cur}"><td class="c-check"><label class="check"><input type="checkbox" data-chg="fsel" data-arg="${f.i}" aria-label="Select ${f.n}" ${fsel.has(f.i) ? 'checked' : ''}></label></td>${rowA(f, f.n, 't-data')}${rowA(f, f.t)}${rowA(f, f.hfr, 'num')}${rowA(f, calBad.length ? `<span class="cal-warn" data-tip="${esc(calTip)}">${sm('warning')}</span>` : sm('check'), 'c-ico')}${rowA(f, sm(f.ok ? 'check' : 'x'), 'c-ico')}</tr>`).join('')}</tbody></table></div></div>`;
  const frameSec = `<section class="section dsec" id="sec-frames"><div class="row-flex dhead"><h2>Frames</h2><span class="kw dkw"><span class="ok">${sm('check')}${s.frames - bad} usable</span>${bad ? `<span class="no">${sm('x')}${bad} unusable</span>` : ''}</span><span class="grow"></span></div>${list}</section>`;

  const hdr = `<aside class="panel dside"><div class="t-label">Header</div><dl class="kv t-data" style="font-size:12px">${[['OBJECT', s.src === 'folder' ? '—' : tname(s.t)], ['TELESCOP', 'C925'], ['INSTRUME', s.rig === 'd' ? 'Dwarf 3' : 'ASI2600MM'], ['FILTER', s.f], ['EXPTIME', s.exp], ['GAIN', 100], ['SET-TEMP', '−10'], ['DATE-OBS', s.night]].map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join('')}</dl></aside>`;
  const acts = `${pj.length ? btn('Open in Project', 'goto', { arg: '#/project/tabs', k: 'btn-sm', i: 'projects' }) : btn('Open in Project', 'noop', { k: 'btn-sm', i: 'projects', dis: true, tip: needs ? 'Needs a Target first' : 'Not in a Project' })}<button class="btn btn-sm" data-a="s3menu" data-arg="${s.id}" aria-label="Actions" data-tip="Actions and keys">${sm('more')}Actions</button>${keysHelpBtn('session')}`;
  const tabs = `<div class="tabs" role="tablist">${[['details', 'Details'], ['review', 'Review'], ['graphs', 'Graphs']].map(([k, l]) => `<button class="tab" role="tab" data-a="s11tab" data-arg="${k}" aria-selected="${tab === k}">${l}</button>`).join('')}</div>`;
  const body = tab === 'review' ? `<div class="fsec10">${viewer}</div>` : tab === 'graphs' ? `<div class="fsec10">${graphsTab(P, s)}</div>`
    : `${stepper}<div class="dgrid"><div class="dmain">${target}<div class="d11row">${rigCal}<section class="section dsec">${frameCard(P, s)}</section></div>${frameSec}${graphsSection(P, s)}</div>${hdr}</div>`;
  return shell(P, 'sessions', `${back} ${esc(tname(s.t))} ${fl(s.f)} <span class="t-meta">${s.night}</span>`, acts, `${BLUR}${strip}${tabs}${body}`);
}

/* ---- actions ---- */
regAct('s9go', ({ el, arg }) => { const n = el.querySelector('#' + arg); if (n) n.scrollIntoView({ block: 'start', behavior: 'auto' }); return false; });
regAct('s9flist', ({ P, ev }) => { ev.preventDefault(); P.flistOpen = !P.flistOpen; return true; });
regAct('s11tab', ({ P, arg }) => { P.stab = arg; return true; });
regAct('s9frame', ({ P, arg }) => { P.fcur = +arg; return true; });
regAct('s9fnav', ({ P, arg }) => { const s = SESSIONS.find((x) => x.id === P.id), n = s.frames; P.fcur = (((P.fcur || 0) + +arg) % n + n) % n; return true; });
regAct('s9proj', ({ el, P, t }) => { P.menu = P.menu && P.menu.kind === 'shpj' ? null : { kind: 'shpj', ...place(el, t, 260) }; return true; });
regMenu('shpj', (P, M) => { const s = SESSIONS.find((x) => x.id === P.id); return `<div class="menu abs" style="${posStyle(M)};min-width:240px" data-a="noop"><div class="menu-label">Projects with this session</div>${projsOf(s).map((p) => `<a class="menu-item" href="#/project/tabs">${sm('projects')}<span class="lbl">${esc(p)}</span></a>`).join('')}</div>`; });
regAct('s9cal', ({ el, P, arg, t }) => { P.menu = P.menu && P.menu.kind === 'shcal' && P.menu.i === +arg ? null : { kind: 'shcal', i: +arg, ...place(el, t, 340) }; return true; });
regMenu('shcal', (P, M) => {
  const s = SESSIONS.find((x) => x.id === P.id), [kind, list] = CAL[M.i], cur = pick(s, M.i), k = kind.toLowerCase();
  return `<div class="menu abs shmenu" role="menu" style="${posStyle(M)};min-width:320px;max-width:380px" data-a="noop"><div class="menu-label">${kind} for this session</div>${list.map(([id, name, det, fits]) => `<button class="menu-item" role="menuitemradio" aria-checked="${cur === id}" data-a="s9calset" data-arg="${M.i}|${id}" data-tip="${esc(name + ' · ' + det + (fits ? '' : ' · does not match this session'))}"><span class="tick">${cur === id ? sm('check') : ''}</span><span class="lbl">${esc(name)}<span class="t-3" style="display:block;font-size:11px">${esc(det)}</span></span>${fits ? '' : `<span class="meta cal-warn">${sm('warning')}</span>`}</button>`).join('')}<div class="menu-sep"></div><button class="menu-item" data-a="s9calset" data-arg="${M.i}|none"><span class="tick">${s.cal[M.i] === 'na' && !cur ? sm('check') : ''}</span><span class="lbl">No ${k}</span></button></div>`;
});
regAct('s9calset', ({ el, P, arg, toast }) => {
  const [i, id] = arg.split('|'), s = SESSIONS.find((x) => x.id === P.id); pick(s, +i);
  if (id === 'none') { s.calPick[+i] = null; s.cal[+i] = 'na'; } else { s.calPick[+i] = id; s.cal[+i] = 'ok'; }
  P.menu = null; toast(el, id === 'none' ? `No ${CAL[+i][0].toLowerCase()} set` : `${CAL[+i][0]} set to ${candOf(+i, id)[1]}`); return true;
});
/* the Target picker on Session detail sets the Target at once */
tsOn('sd-t', (P, sel, { el, toast }) => { const tid = sel[0]; if (!tid) return; const s = SESSIONS.find((x) => x.id === P.id); tsClear(P, 'sd-t'); if (s) { setTarget([s.id], tid); if (toast) toast(el, `Target set to ${tname(tid)}`); } });

/* frame hotkeys (J K P X U, zoom) live in frames10.js */
