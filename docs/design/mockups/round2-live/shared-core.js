/* Iteration 9A: registry that the three shared components (shared-menu.js, shared-target.js, shared-filter.js) plug into.
   app.js calls four hooks and nothing else: SH.act, SH.chg, SH.menu, and this file's own keydown listener.
   Components register: actions (data-a names), live/change handlers (data-live / data-chg names), popover renderers (P.menu.kind)
   and hotkey handlers. All state lives on the pane state P, so it resets per route like the rest of the mock. */
import { paint } from './app.js';
import * as A5 from './screens5.js';
/* the app's toast, with Undo when the action changed state (same as app.js toast) */
export function toast(el, t) {
  const P = el._p, u = A5.offer(P, t), id = (P.toastId = (P.toastId || 0) + 1);
  P.toast = t; P.toastUndo = u;
  setTimeout(() => { if (P.toastId !== id) return; P.toast = ''; P.toastUndo = false; paint(el); }, u ? 7000 : 2200);
}

const ACTS = {}, CHGS = {}, MENUS = {}, KEYS = [], CLOSERS = [];
export const regAct = (names, fn) => [].concat(names).forEach((n) => { ACTS[n] = fn; });
export const regChg = (names, fn) => [].concat(names).forEach((n) => { CHGS[n] = fn; });
export const regMenu = (kind, fn) => { MENUS[kind] = fn; };
export const regKey = (fn, first = false) => (first ? KEYS.unshift(fn) : KEYS.push(fn)); /* first: a page's own keys win over the shared row keys */
/* closers run on an outside click: (P, event) => true when they closed something */
export const regCloser = (fn) => CLOSERS.push(fn);

/* hooks used by app.js */
export function act(el, P, a, arg, t, ev, toast) { const f = ACTS[a]; return f ? f({ el, P, arg, t, ev, toast }) : undefined; }
export function chg(el, P, a, arg, t) { const f = CHGS[a]; return f ? f({ el, P, arg, t }) : undefined; }
export const menu = (P, M) => (MENUS[M.kind] ? MENUS[M.kind](P, M) : undefined);
export const hasChg = (a) => !!CHGS[a];
export const hasMenu = (kind) => !!MENUS[kind];

/* Popover position next to a trigger (same maths as the Sessions menus): below it, or above when the trigger sits low. */
export function place(el, t, w = 300) {
  const r = t.getBoundingClientRect(), q = el.getBoundingClientRect(), x = Math.max(8, Math.min(r.left - q.left, q.width - w - 8));
  return r.top - q.top > q.height * 0.55 ? { x, b: q.bottom - r.top + 4 } : { x, y: r.bottom - q.top + 4 };
}
export const posStyle = (M) => (M.b != null ? `left:${M.x}px;bottom:${M.b}px` : `left:${M.x}px;top:${M.y}px`);
export const paneOf = (node) => node.closest('.pane');
export const panes = () => [...document.querySelectorAll('.pane')];

/* Put the caret back in a field after the pane repainted (every state change repaints the whole pane). */
export function refocus(el, sel, end = true) {
  setTimeout(() => { const i = el.querySelector(sel); if (i) { i.focus(); if (end && i.setSelectionRange) { try { i.setSelectionRange(i.value.length, i.value.length); } catch (e) { /* number inputs */ } } } }, 0);
}

/* Hotkeys: single keys, no modifiers, not while typing, not under a dialog or an open menu. */
const typing = () => /INPUT|SELECT|TEXTAREA/.test(document.activeElement && document.activeElement.tagName);
document.addEventListener('keydown', (e) => {
  if (e.metaKey || e.ctrlKey || e.altKey || typing()) return;
  for (const el of panes()) {
    const P = el._p; if (!P || P.stack.length || P.native) continue;
    A5.arm(P); /* hotkeys are undoable like clicks: the snapshot is taken before the key acts */
    for (const k of KEYS) { if (k(e, el, P)) { e.preventDefault(); e.stopImmediatePropagation(); paint(el); return; } }
  }
});
/* Backspace in an empty token field removes the last token; Escape closes the field's list. Registered by shared-filter via regKey-like hook. */
document.addEventListener('click', (e) => {
  const el = e.target.closest && e.target.closest('.pane'); if (!el) return;
  let did = false; for (const c of CLOSERS) did = c(el._p, e) || did;
  /* when the click lands on an action, that action repaints; repainting here first would detach its element and lose the click */
  if (did && !e.target.closest('[data-a]:not([data-a=noop]), input, select, label')) paint(el);
}, true);
