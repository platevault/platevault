/* Iteration 9A: ONE row / context menu with hotkeys. Used by Sessions, Session detail, Projects, Targets, Calibration frames.
   A screen defines a menu SET once; the same set drives the "..." button, the right-click/row menu, the bulk bar and the hotkeys.

   defineMenu('session', {
     title: (c) => 'M 1 · 14 Dec',                 // optional heading, c = ctx
     items: [ { id, label|(c)=>label, icon, key:'g', danger, dis:(c)=>false|true|'reason', hide:(c)=>bool, meta:(c)=>html,
                sub:'target', run:(c)=>{...}, sep:true } ],     // sep:true draws a separator BEFORE the item
     subs:  { target: { title:'Set Target', render:(c)=>html } },   // optional second level (Target picker, rigs, Projects)
   });
   ctx c = { el, P, ids, toast, set, M }  (ids = the rows the action applies to)
   Open:     openMenu(el, P, 'session', ids, triggerEl)           -> call from an act handler; returns true
   Hotkeys:  hotkeysFor('session', { applies:(P)=>bool, ids:(P)=>[...] })  keys fire on the selected or focused rows
   Help:     keysHelpBtn('session')                               -> (?) button that opens the key list
   Items with `key` show the key in the menu and fire it with one key press (no modifiers, not while typing). */
import { sm, esc, paint } from './app.js';
import { regAct, regMenu, regKey, regCloser, place, posStyle, refocus, toast } from './shared-core.js';

const SETS = {};
export const defineMenu = (id, spec) => { SETS[id] = { id, ...spec }; };
export const getSet = (id) => SETS[id];
const ctxOf = (el, P, set, ids, toast, M) => ({ el, P, ids, toast, set, M });
const vis = (it, c) => !(it.hide && it.hide(c));
const dis = (it, c) => (it.dis ? it.dis(c) : false);
const lab = (it, c) => (typeof it.label === 'function' ? it.label(c) : it.label);
const KEYLABEL = { Delete: 'Del', Backspace: '⌫', Enter: '↵', ArrowLeft: '←', ArrowRight: '→' };
export const kbd = (k) => `<kbd class="shk">${esc(KEYLABEL[k] || (k.length === 1 ? k.toUpperCase() : k))}</kbd>`;

export function openMenu(el, P, set, ids, t, opts = {}) {
  const same = P.menu && P.menu.kind === 'shm' && P.menu.set === set && P.menu.src === (opts.src || '');
  P.menu = same ? null : { kind: 'shm', set, ids, src: opts.src || '', sub: null, ...place(el, t, opts.w || 300) };
  return true;
}
export function openMenuAt(P, set, ids, x, y) { P.menu = { kind: 'shm', set, ids, src: 'ctx', sub: null, x, y }; return true; }

function itemHtml(it, c, set) {
  if (!vis(it, c)) return '';
  const d = dis(it, c), sep = it.sep ? '<div class="menu-sep"></div>' : '';
  const meta = it.meta ? it.meta(c) : '';
  return `${sep}<button class="menu-item${it.danger ? ' danger' : ''}${it.checked && it.checked(c) ? ' is-on' : ''}" role="menuitem" data-a="shm" data-arg="${set.id}|${it.id}" ${d ? `aria-disabled="true"${typeof d === 'string' ? ` data-tip="${esc(d)}"` : ''}` : ''}>${it.icon ? sm(it.icon) : ''}<span class="lbl">${lab(it, c)}</span>${meta ? `<span class="meta">${meta}</span>` : ''}${it.key || it.sub ? `<span class="meta">${it.key ? kbd(it.key) : ''}${it.sub ? sm('chevron-right') : ''}</span>` : ''}</button>`;
}
regMenu('shm', (P, M) => {
  const set = SETS[M.set], c = ctxOf(null, P, set, M.ids, null, M), st = posStyle(M);
  if (M.sub) { const s = set.subs[M.sub]; return `<div class="menu abs shmenu s3menu" role="menu" style="${st};min-width:280px;max-width:360px" data-a="noop"><div class="menu-label"><button class="btn btn-quiet btn-icon btn-sm" data-a="shback" aria-label="Back">${sm('arrow-left')}</button>${esc(s.title)} · ${M.ids.length === 1 ? '1 row' : M.ids.length + ' rows'}</div>${s.render(c)}</div>`; }
  const title = set.title ? set.title(c) : '';
  return `<div class="menu abs shmenu s3menu" role="menu" style="${st};min-width:250px;max-width:340px" data-a="noop">${title ? `<div class="menu-label">${title}</div>` : ''}${set.items.map((it) => itemHtml(it, c, set)).join('')}</div>`;
});
regAct('shback', ({ P }) => { P.menu.sub = null; return true; });
regAct('shm', ({ el, P, arg, t, toast }) => {
  if (t.getAttribute('aria-disabled') === 'true') return false;
  const [sid, iid] = arg.split('|'), set = SETS[sid], it = set.items.find((x) => x.id === iid), M = P.menu;
  if (it.sub) { M.sub = it.sub; return true; }
  const keep = it.run(ctxOf(el, P, set, M.ids, toast, M));
  if (keep !== 'keep') P.menu = null;
  return true;
});

/* ---- hotkeys ---- */
const HK = {};
export function hotkeysFor(setId, o) { HK[setId] = o; }
export function runKey(setId, key, el, P, toast) {
  const set = SETS[setId], it = set.items.find((x) => x.key && x.key.toLowerCase() === key.toLowerCase() && !x.sub);
  if (!it) return false;
  const ids = HK[setId].ids(P); if (!ids.length) return false;
  const c = ctxOf(el, P, set, ids, toast, null);
  if (!vis(it, c) || dis(it, c)) return true;
  it.run(c); P.menu = null; return true;
}
const subKeys = (set) => set.items.filter((x) => x.sub && x.key);
regKey((e, el, P) => {
  if (P.menu || e.key.length > 1 && !KEYLABEL[e.key]) return false;
  for (const [sid, h] of Object.entries(HK)) {
    if (!h.applies(P)) continue;
    const set = SETS[sid], key = e.key;
    /* single-key actions, then keys that open a sub menu (Set Target, Set rig, Add to Project) */
    const sk = subKeys(set).find((x) => x.key.toLowerCase() === key.toLowerCase());
    if (sk) { const ids = h.ids(P); if (!ids.length) return false; const t = el.querySelector(`tr.is-selected, tr[data-arg="${ids[0]}"]`) || el.querySelector('.content') || el; P.menu = { kind: 'shm', set: sid, ids, src: 'key', sub: sk.sub, ...place(el, t, 300) }; if (P.ts && P.ts.smenu) P.ts.smenu.q = ''; refocus(el, '.shmenu input'); return true; }
    if (runKey(sid, key, el, P, toast)) return true;
  }
  return false;
});
regCloser((P, e) => { if (P.menu && P.menu.kind === 'shm' && !e.target.closest('.menu, [data-a]')) { P.menu = null; return true; } return false; });

/* ---- (?) key list ---- */
export const keysHelpBtn = (setId) => `<button class="btn btn-quiet btn-icon btn-sm help" data-a="shkeys" data-arg="${setId}" aria-label="Keyboard shortcuts">${sm('keyboard')}</button>`;
regAct('shkeys', ({ el, P, arg, t }) => { P.menu = P.menu && P.menu.kind === 'shkeys' ? null : { kind: 'shkeys', set: arg, ...place(el, t, 300) }; return true; });
regMenu('shkeys', (P, M) => {
  const set = SETS[M.set], rows = set.items.filter((x) => x.key && vis(x, ctxOf(null, P, set, [], null, M)));
  return `<div class="popover abs shkeys" style="${posStyle(M)};width:280px" data-a="noop"><div class="t-strong" style="margin-bottom:6px">Keys on the selected rows</div><dl class="shkl">${rows.map((x) => `<dt>${kbd(x.key)}</dt><dd>${lab(x, ctxOf(null, P, set, [], null, M)).replace(/…$/, '')}</dd>`).join('')}</dl><div class="t-meta" style="margin-top:6px">↑ ↓ move · Space select · Esc clear</div></div>`;
});
