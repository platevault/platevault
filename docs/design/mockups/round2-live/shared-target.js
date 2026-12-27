/* Iteration 9A: ONE Target selector for the whole mock (Edit Project, Add sessions, Sessions, Import, Simulator, Planner).
   A search field (combobox) with a floating list: Favourites, Recent, In this Project, then everything else.
   Single mode: choosing replaces the value and closes the list. Multi mode: choosing adds a removable pill and keeps the list open.

   targetSelect(P, id, { multi, placeholder, label, inProject:[ids], only:(t)=>bool, extra:{label,arg}, disabled })  -> html
   targetPanel(P, id, opts)    -> the same list without the field, for menus and dialogs (the caller owns the input)
   tsGet(P, id) -> [targetIds]   tsSet(P, id, [ids])   tsClear(P, id)
   tsOn(id, (P, ids, ctx) => void)   called after every pick or removal; ctx = { el, toast, picked, removed }
   State lives in P.ts[id] = { q, open, sel }. Keyboard: Down/Up move, Enter picks, Esc closes, Backspace in an empty multi field removes the last pill. */
import { sm, esc, paint } from './app.js';
import { TARGETS } from './data.js';
import { tsearch, ensureTarget } from './screens3a.js';
import { RECENT, favIds, comboAttrs } from './tgtbox.js';
import { regAct, regChg, regCloser, refocus } from './shared-core.js';

const ON = {};
export const tsOn = (id, fn) => { ON[id] = fn; };
const st = (P, id) => ((P.ts ||= {})[id] ||= { q: '', open: false, sel: [] });
export const tsGet = (P, id) => st(P, id).sel;
export const tsSet = (P, id, ids) => { st(P, id).sel = [...ids]; };
export const tsClear = (P, id) => { Object.assign(st(P, id), { q: '', open: false, sel: [] }); };

const GL = ['Favourites', 'Recent', 'In this Project', 'All Targets'];
function groupOf(id, inProject) { const f = favIds(); return f.includes(id) ? 0 : RECENT.includes(id) ? 1 : inProject.includes(id) ? 2 : 3; }
function rank(id, g, inProject) { return g * 100 + (g === 0 ? favIds().indexOf(id) : g === 1 ? RECENT.indexOf(id) : g === 2 ? inProject.indexOf(id) : 50); }

export function targetPanel(P, id, o = {}) { (P.tsOpts ||= {})[id] = o; return `<div data-tsl="${esc(id)}">${panelInner(P, id, o)}</div>`; }
function panelInner(P, id, o) {
  const S = st(P, id), inProject = o.inProject || [], key = 'ts-' + id;
  let items = tsearch(S.q || '');
  if (o.only) items = items.filter(o.only);
  const rows = items.map((t) => ({ t, g: groupOf(t.id, inProject) })).sort((a, b) => rank(a.t.id, a.g, inProject) - rank(b.t.id, b.g, inProject)).slice(0, o.limit || 9);
  let last = -1, n = 0, html = '';
  const opt = (oid, inner, arg, on) => { const first = n++ === 0; return `<button type="button" class="tres${first ? ' active' : ''}" role="option" tabindex="-1" id="${key}-o-${oid || 'x'}" aria-selected="${first}" data-a="tspick" data-arg="${esc(id + '|' + arg)}" ${on ? 'data-current="1"' : ''}>${inner}</button>`; };
  if (o.extra) html += opt('', `<b>${esc(o.extra.label)}</b><span class="t-3 trunc"></span><span class="tag"></span>`, o.extra.arg, false);
  for (const { t, g } of rows) {
    if (g !== last) { html += `<div class="tres-grp" role="presentation">${GL[g]}</div>`; last = g; }
    const on = S.sel.includes(t.id);
    html += opt(t.id, `<b>${esc(t.name)}</b><span class="t-3 trunc">${esc(t.long)}</span><span class="tag">${on ? sm('check') : g === 0 ? '★' : t.lib ? 'In library' : 'Catalogue'}</span>`, t.id, on);
  }
  if (!rows.length && !o.extra) html = '<div class="t-3" style="padding:8px" role="presentation">No Target matches.</div>';
  return `<div class="tres-list" role="listbox" id="${key}-lb" aria-label="Targets, favourites first">${html}</div><span class="sr-only" role="status" aria-live="polite">${rows.length} Targets</span>`;
}

export function targetSelect(P, id, o = {}) {
  const S = st(P, id), key = 'ts-' + id, multi = !!o.multi; (P.tsMulti ||= {})[id] = multi; const one = !multi && S.sel[0] ? TARGETS[S.sel[0]] : null;
  const pills = multi ? S.sel.map((tid) => `<span class="tok tspill">${esc(TARGETS[tid] ? TARGETS[tid].name : tid)}<button data-a="tsrm" data-arg="${esc(id + '|' + tid)}" aria-label="Remove ${esc(TARGETS[tid] ? TARGETS[tid].name : tid)}">${sm('x')}</button></span>`).join('') : '';
  const val = S.open ? S.q : one ? one.name + (one.long ? ' · ' + one.long : '') : '';
  const ph = one || S.sel.length ? (multi ? 'Add a Target' : '') : o.placeholder || (multi ? 'Add Targets' : 'Search Targets');
  const field = `<div class="input tsel-field${o.disabled ? ' is-disabled' : ''}">${sm('search')}${pills}<input data-live="tsq" data-a="tsopen" data-arg="${esc(id)}" ${comboAttrs(key, true).replace('aria-expanded="false"', `aria-expanded="${S.open}"`)} data-tsin="${esc(id)}" value="${esc(val)}" placeholder="${esc(ph)}" aria-label="${esc(o.label || 'Target')}" autocomplete="off" ${o.disabled ? 'disabled' : ''}>${!multi && one ? `<button class="btn btn-quiet btn-icon btn-sm" data-a="tsrm" data-arg="${esc(id + '|' + one.id)}" aria-label="Clear Target">${sm('x')}</button>` : ''}</div>`;
  return `<div class="tsel" data-ts="${esc(id)}">${o.label && o.showLabel ? `<span class="field-label">${esc(o.label)}</span>` : ''}${field}${S.open ? `<div class="tsel-pop">${targetPanel(P, id, o)}</div>` : ''}</div>`;
}
/* ctx for hooks that need the opts again (inProject, only): remembered per id at render */
regAct('tsopen', ({ el, P, arg }) => { const S = st(P, arg); if (S.open) return false; S.open = true; S.q = ''; refocus(el, `[data-tsin="${arg}"]`); return true; });
regChg('tsq', ({ el, P, arg, t }) => { const S = st(P, arg); S.q = t.value;
  /* typing re-renders only the list, so fast typing keeps every key */
  const box = el.querySelector(`[data-tsl="${arg}"]`); if (box) { box.innerHTML = panelInner(P, arg, (P.tsOpts || {})[arg] || {}); t.removeAttribute('aria-activedescendant'); const f = box.querySelector('[role=option]'); if (f) t.setAttribute('aria-activedescendant', f.id); return false; }
  S.open = true; refocus(el, `[data-tsin="${arg}"]`); return true; });
regAct('tspick', ({ el, P, arg, toast }) => {
  const [id, tid] = arg.split('|'), S = st(P, id), multi = !!(P.tsMulti && P.tsMulti[id]);
  const real = tid ? ensureTarget(tid) : '';
  if (multi) { if (!S.sel.includes(real)) S.sel.push(real); S.q = ''; refocus(el, `[data-tsin="${id}"]`); }
  else { S.sel = real ? [real] : []; S.open = false; S.q = ''; }
  if (ON[id]) ON[id](P, S.sel, { el, toast, picked: real });
  return true;
});
regAct('tsrm', ({ el, P, arg, toast }) => {
  const [id, tid] = arg.split('|'), S = st(P, id);
  S.sel = S.sel.filter((x) => x !== tid);
  if (ON[id]) ON[id](P, S.sel, { el, toast, removed: tid });
  return true;
});
regCloser((P, e) => { let did = false; for (const S of Object.values(P.ts || {})) if (S.open && !e.target.closest('.tsel, .tres-list, .menu')) { S.open = false; S.q = ''; did = true; } return did; });
/* Backspace in an empty field removes the last pill; Escape closes. */
document.addEventListener('keydown', (e) => {
  const i = e.target.closest && e.target.closest('input[data-tsin]'); if (!i) return;
  const el = i.closest('.pane'), P = el._p, id = i.dataset.tsin, S = st(P, id);
  if (e.key === 'Backspace' && !i.value && S.sel.length && P.tsMulti && P.tsMulti[id]) { const r = S.sel.pop(); if (ON[id]) ON[id](P, S.sel, { el, removed: r }); paint(el); refocus(el, `[data-tsin="${id}"]`); }
  else if (e.key === 'Escape' && S.open) { S.open = false; S.q = ''; paint(el); e.stopImmediatePropagation(); }
}, true);
