/* Iteration 9B: New Project dialog. Multi-Target selector (shared), name generated from the Targets and filters and editable,
   Project folder (any folder, chosen with the shared picker, guarded, remembered as the default) with what gets created, Link or Copy
   (preselected from the volume probe), rigs, sessions. 9F: the Results library type is gone.
   Owned by worker 9B. */
import { FILTERS, RIGS, TARGETS, SESSIONS, mins, fmtMin, fsMeta } from './data.js';
import { projGuard, linkProbe } from './pick9.js';
import { sm, esc, fl, btn, folderPicker } from './app.js';
import { PROJECTS, ST } from './screens3a.js';
import { PRJ_DATA } from './projects7.js';
import { targetSelect, tsGet, tsSet, tsClear, tsOn } from './shared-target.js';
import { regAct, regChg, regCloser } from './shared-core.js';

const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + 's'}`;
const APO = 'APO 120 + ASI2600MM Pro';
const BANDS = ['L', 'R', 'G', 'B', 'Ha', 'OIII', 'SII'];
/* "Project folder default": the last parent folder used, kept in P.fp.pfdef (Settings > Library shows it). Reset when its drive is gone. */
export function pfDefault(P) {
  const ls = (k, v) => { try { return v === undefined ? localStorage.getItem(k) : localStorage.setItem(k, v); } catch (e) { return null; } };
  const d = (P.fp.pfdef ||= JSON.parse(ls('pv-pfdef') || '{"path":"/Volumes/Astro-T7/Projects"}')); /* kept across the pane rebuild that a fixture toggle causes */
  const m = d.path && fsMeta(d.path);
  if (d.path && (!m || m.err)) { d.path = ''; d.reset = true; } else if (d.path) d.reset = false;
  ls('pv-pfdef', JSON.stringify({ path: d.path, reset: d.reset }));
  return d;
}
/* The folder state of the New Project dialog: path, guard word, probe and the chosen mode (auto = what the probe preselects). */
const npFolder = (P, np) => {
  const path = (P.fp.npfolder || {}).path || '', m = path ? fsMeta(path) : null, guard = m && !m.err ? projGuard(P)(m) : '';
  const pr = m && !m.err && !guard ? linkProbe(P, path) : null;
  const mode = pr && !pr.links ? 'copy' : np.mode || (pr ? pr.pref : 'link');
  return { path, m, guard, pr, mode, okf: !!pr };
};

/* Auto name: Targets, then the filters of the sessions (LRGB when all four are present). */
export function autoName(tg, ses) {
  if (!tg.length) return '';
  const names = tg.map((t) => (TARGETS[t] ? TARGETS[t].name : t));
  const head = names.length <= 2 ? names.join(' + ') : `${names[0]} + ${names.length - 1} more`;
  const fs = BANDS.filter((f) => ses.some((s) => s.f === f)), lrgb = ['L', 'R', 'G', 'B'].every((f) => fs.includes(f));
  const rest = lrgb ? ['LRGB', ...fs.filter((f) => !'LRGB'.includes(f))] : fs;
  return [head, ...rest].join(' ');
}
const pool = (tg) => (tg.length ? SESSIONS.filter((s) => tg.includes(s.t) && !s.pn && !s.ret && s.state !== 'stack') : []);
export const freshNp = (target = '') => ({ name: '', target, rigs: new Set(), tried: false, open: false, ses: new Set(), touched: false, });

tsOn('np', (P) => { const np = P.np; if (np) { np.ses = new Set(); } });

export function newProjectDlg(P, parent, child, dlg) {
  const np = (P.np ||= freshNp(P.screen === 'newproject' && P.v === 'target' ? 'm1' : ''));
  np.ses ||= new Set(); np.rigs ||= new Set();
  if (!np.tsInit) { np.tsInit = 1; if (np.target) tsSet(P, 'np', [np.target]); }
  const tg = tsGet(P, 'np'), pl = pool(tg), chosen = pl.filter((s) => np.ses.has(s.id));
  if (!np.touched) np.name = autoName(tg, chosen.length ? chosen : pl);
  const allRigs = [...[...ST.saved].map((r) => RIGS[r]), ...(ST.saved.has('a') ? [] : [APO])];
  const unsaved = np.rigs.has(APO) && !ST.saved.has('a');
  const nm = np.name.trim(), dup = nm && PROJECTS.includes(nm), nameBad = (np.tried && !nm) || dup;
  if (!np.fInit) { np.fInit = 1; P.fp.npfolder = { path: pfDefault(P).path }; }
  const F = npFolder(P, np);
  const noTg = np.tried && !tg.length;
  const nSel = np.ses.size, fr = chosen.reduce((a, s) => a + s.frames, 0), mm = chosen.reduce((a, s) => a + mins(s), 0);
  const pm = F.mode;
  const path = F.path ? `${F.path}/${nm || '…'}` : '';

  const nameField = `<div class="field ${nameBad ? 'is-invalid' : ''}"><span class="field-label">Name</span><label class="input"><input data-chg="npname" value="${esc(np.name)}" aria-label="Name" ${nameBad ? 'aria-invalid="true"' : ''}>${np.touched && tg.length ? `<button class="btn btn-quiet btn-icon btn-sm" data-a="npnamereset" aria-label="Use the generated name" data-tip="Generated name">${sm('refresh')}</button>` : ''}</label><span class="field-msg">${dup ? sm('alert') + 'Taken' : nameBad ? sm('alert') + 'Required' : ''}</span></div>`;
  const tgtField = `<div class="field ${noTg ? 'is-invalid' : ''}"><span class="field-label">Targets</span>${targetSelect(P, 'np', { multi: true, label: 'Targets' })}<span class="field-msg">${noTg ? sm('alert') + 'Required' : ''}</span></div>`;
  const locField = `${folderPicker(P, 'npfolder', { label: 'Project folder', check: projGuard(P), hint: np.tried && !F.path ? sm('alert') + 'Required' : '', extra: (m) => (F.okf ? `<div class="fp-rel"><span class="fp-chip">${sm('drive')}${F.pr.vol[0]}</span><span class="fp-chip">${sm('drive')}${esc(F.pr.vol[1])}</span></div>` : '') })}${F.okf ? `<span class="np-made">${['View', 'Processing', 'Output'].map((f) => `<span class="chip3a">${sm('folder')}${f}</span>`).join('')}</span>` : ''}`;
  const modeField = `<div class="field"><span class="field-label">Files</span><span class="row-flex"><span class="seg seg-sm" role="group" aria-label="Place files"><button data-a="npmode" data-arg="link" aria-pressed="${pm === 'link'}" ${F.pr && !F.pr.links ? 'aria-disabled="true"' : ''}>${sm('link')}Link</button><button data-a="npmode" data-arg="copy" aria-pressed="${pm === 'copy'}">${sm('copy')}Copy</button></span><span class="t-meta">${pm === 'link' ? '0 B' : (fr * 0.11).toFixed(1) + ' GB'}</span>${F.pr && F.pr.why ? `<span class="fp-chip ${F.pr.links ? 'warm' : 'bad'}" data-tip="Why Copy is preselected">${sm(F.pr.links ? 'info' : 'alert')}${F.pr.why}</span>` : ''}${F.pr && F.pr.note && pm === 'link' ? `<span class="fp-chip warm" data-tip="Linked as folder junctions">${sm('link')}${F.pr.note}</span>` : ''}</span></div>`;
  const rigField = `<div class="fld-row"><div class="field ${unsaved ? 'is-invalid' : ''}"><span class="field-label">Rigs</span><button class="input select" data-a="npms" aria-expanded="${np.open}"><span class="value">${np.rigs.size ? [...np.rigs].map((r) => `<span class="pill">${esc(r)}</span>`).join(' ') : '<span class="placeholder">Choose rigs</span>'}</span>${sm('chevrons-up-down')}</button>${np.open ? `<div class="ms-list">${allRigs.map((r) => `<label><input type="checkbox" data-chg="nprig" data-arg="${esc(r)}" ${np.rigs.has(r) ? 'checked' : ''}> <span class="trunc">${esc(r)}</span>${r === APO && !ST.saved.has('a') ? ' <span class="t-3">· not saved</span>' : ''}</label>`).join('')}</div>` : ''}<span class="field-msg">${unsaved ? sm('alert') + 'Not saved' : ''}</span></div>${unsaved ? btn('Save rig…', 'push', { arg: 'saverig', k: 'fix' }) : ''}</div>`;
  const sessField = `<div class="field"><span class="field-label">Sessions</span>${tg.length ? (pl.length ? `<div class="np-ses"><div class="np-ses-h"><label class="check"><input type="checkbox" data-chg="npsall" aria-label="Select all sessions" ${nSel === pl.length ? 'checked' : ''} ${nSel && nSel < pl.length ? 'data-ind="1"' : ''}></label><span class="t-meta">${plural(pl.length, 'session')} in the library</span></div>${pl.map((s) => `<label class="np-row"><span class="check"><input type="checkbox" data-chg="npses" data-arg="${s.id}" ${np.ses.has(s.id) ? 'checked' : ''}></span>${fl(s.f)}<span>${s.night}</span><span class="t-3">${s.frames} frames · ${fmtMin(mins(s))}</span><span class="trunc t-3">${esc(RIGS[s.rig])}</span></label>`).join('')}</div>` : '<div class="t-3 np-empty">None</div>') : '<div class="t-3 np-empty">Pick a Target</div>'}<div class="row-flex"><span class="t-meta">${nSel ? `${plural(nSel, 'session')} · ${fr} frames · ${fmtMin(mm)}` : ''}</span><span style="flex:1"></span>${btn('Import…', 'push', { arg: 'pipeline', i: 'import', k: 'btn-sm btn-quiet' })}</div></div>`;
  const body = `${np.restored ? `<div class="draft">${sm('undo')}Draft restored<button class="btn btn-quiet btn-sm" data-a="npdiscard">Discard</button></div>` : ''}${tgtField}${nameField}${locField}${modeField}${rigField}${sessField}`;
  const foot = `<span class="summary"></span><button class="btn" data-a="pop">Cancel</button><button class="btn btn-primary" data-a="npcreate">Create</button>`;
  return dlg({ id: 'newproject', size: 'm', title: 'New Project', body, foot, parent, child });
}

regChg('npname', ({ P, t }) => { P.np.name = t.value; P.np.touched = !!t.value.trim(); return true; });
regChg('nprig', ({ P, arg, t }) => { t.checked ? P.np.rigs.add(arg) : P.np.rigs.delete(arg); return true; });
regChg('npsall', ({ P, t }) => { const l = pool(tsGet(P, 'np')); P.np.ses = t.checked ? new Set(l.map((s) => s.id)) : new Set(); return true; });
regChg('npses', ({ P, arg, t }) => { t.checked ? P.np.ses.add(arg) : P.np.ses.delete(arg); return true; });
regAct('npms', ({ P }) => { P.np.open = !P.np.open; return true; });
regAct('npnamereset', ({ P }) => { P.np.touched = false; return true; });
regAct('npmode', ({ P, arg, t }) => { if (t.closest('button')?.getAttribute('aria-disabled') === 'true') return false; P.np.mode = arg; return true; });
regAct('npdiscard', ({ P }) => { P.npDraft = null; P.np = freshNp(); tsClear(P, 'np'); return true; });
/* clicking outside the Rigs dropdown closes it */
regCloser((P, e) => { if (P.np && P.np.open && !e.target.closest('.ms-list, [data-a="npms"]')) { P.np.open = false; return true; } return false; });
regAct('npcreate', ({ el, P, toast }) => {
  const np = P.np, tg = tsGet(P, 'np'), nm = np.name.trim(), F = npFolder(P, np);
  np.tried = true;
  if (!nm || PROJECTS.includes(nm) || !tg.length || !F.okf || (np.rigs.has(APO) && !ST.saved.has('a'))) return true;
  PROJECTS.push(nm); SESSIONS.filter((s) => np.ses.has(s.id)).forEach((s) => { s.pn = nm; });
  const chosen = SESSIONS.filter((s) => s.pn === nm), rig = [...np.rigs][0] || RIGS.c;
  PRJ_DATA.unshift({ id: 'np' + PRJ_DATA.length, t: tg[0], name: nm, rig, state: 'Open', last: 'today', days: 0, goals: [], rule: 4, next: chosen.length ? 'Open folder' : 'Add sessions', why: chosen.length ? 'Folder exists, nothing pending' : 'No sessions yet', match: [], sub: `${TARGETS[tg[0]].name} · ${rig}`, nb: null });
  P.fp.pfdef = { path: F.path }; pfDefault(P); /* remembered as the Project folder default */
  P.stack = []; P.npDraft = null; P.np = freshNp(); tsClear(P, 'np');
  toast(el, `Created${np.ses.size ? ` · ${plural(np.ses.size, 'session')} ${F.mode === 'link' ? 'linked' : 'copied'}` : ''}`);
  return true;
});
