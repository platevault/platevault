/* Iteration 5: Add sessions comparison (#/addsessions/compare), status chip comparison (#/chips/compare),
   a real Undo stack (toast button and Ctrl/Cmd+Z), and resizable columns on Sessions. Static mock, no backend. */
import { FILTERS, SESSIONS } from './data.js';
import { sm, esc, fl, btn, shell } from './app.js';
import { PRJ } from './screens4a.js';
import { PROJECTS } from './screens3a.js';
import { PRJ_DATA } from './projects7.js'; /* 9B: Project states join the Undo snapshot */

/* ================= real Undo ================= */
const UNDO = [];
let pending = null;
const snapshot = (P) => JSON.stringify({ s: SESSIONS, prj: PRJ, pr: PROJECTS, pd: PRJ_DATA.map((p) => p.state), c: [...(P.confirmed || [])] });
/* Called before every action. If the action changes the data and shows a toast, the toast offers Undo. */
export const arm = (P) => { pending = snapshot(P); };
export function offer(P, label) {
  if (!pending || pending === snapshot(P)) { pending = null; return false; }
  UNDO.push({ label, snap: pending }); if (UNDO.length > 20) UNDO.shift();
  pending = null; return true;
}
export function undo(P) {
  const u = UNDO.pop(); if (!u) return null;
  const d = JSON.parse(u.snap);
  d.s.forEach((o) => { const t = SESSIONS.find((x) => x.id === o.id); if (t) { Object.keys(t).forEach((k) => delete t[k]); Object.assign(t, o); } });
  Object.keys(PRJ).forEach((k) => delete PRJ[k]); Object.assign(PRJ, d.prj);
  PROJECTS.splice(0, PROJECTS.length, ...d.pr);
  if (d.pd && d.pd.length === PRJ_DATA.length) PRJ_DATA.forEach((p, i) => { p.state = d.pd[i]; });
  P.confirmed = new Set(d.c); pending = null;
  return u.label;
}
export const canUndo = () => UNDO.length > 0;

/* ================= Add sessions: record of the decision (iteration 7) ================= */
export function addCompare(P) {
  const body = `<div class="page cmppage"><h2 class="t-section">Add sessions: settled on D</h2>
  <p class="t-meta cmplead">Owner ruling, 23 Dec 2026: Add sessions is filter tokens plus a free search and the Group by dropdown. Variants A (search), B (search, grouped by night) and C (search, grouped by Target) are removed from the mock. The old routes #/addsessions/a, /b and /c redirect to #/addsessions/d.</p>
  <ul class="cmplist"><li><b>Kept.</b> Tokens (Target, Filter, Night, Rig, Exposure, Frames, Calibration), search, Group by, the Target bar and the effect panel.</li>
  <li><b>Group by is remembered.</b> The last choice (None, Night or Target) is stored and used the next time the dialog opens. It replaces the starting values B and C had.</li>
  <li><b>Starts filtered</b> to this Project’s Target and rig, as D did.</li></ul>
  <p>${btn('Open Add sessions', 'goto', { arg: '#/addsessions/d', k: 'btn-sm', i: 'arrow' })}</p></div>`;
  return shell(P, 'project', 'Add sessions: decision', '', body);
}

/* ================= status chips: light, dark as is, dark tuned ================= */
const COLS = [['theme-light', '', 'Light'], ['theme-dark', ' legacy', 'Dark, light colours kept (old)'], ['theme-dark', ' tuned', 'Dark, tuned for dark (chosen, now the dark theme)']];
const SQ = (c, t, bgs = '') => `<span class="kd ${c}" data-m ${bgs ? `data-bgs="${bgs}"` : ''}>${t}</span>`;
const rowsDef = () => [
  ['Filter chips', ...Object.keys(FILTERS).map((f) => [f === 'Astro' ? 'Astro (OSC)' : f, f === 'Duo-Band' ? fl(f).replace('class="fl', 'data-m data-bgs="var(--pb-ha)|var(--pb-oiii)" class="fl') : fl(f).replace('class="fl', 'data-m class="fl'), 'filter'])],
  ['Status tags', ['Auto (neutral)', '<span class="tag-auto" data-m>Auto</span>'], ['Suggested (dashed)', '<span class="tag tag-suggested" data-m>Suggested</span>'], ['Warning (amber)', '<span class="tag tag-warn" data-m>Needs a Target</span>'], ['Danger (red)', '<span class="tag tag-danger" data-m>Failed</span>']],
  ['Calibration squares', ['Master available (green)', SQ('ok', 'D')], ['Missing (amber outline)', SQ('no', 'F')], ['Stale (amber dashed)', SQ('stale', 'B')], ['Pending (blue stripes)', SQ('pending', 'F', 'light-dark(#d6e4f8,#243651)|light-dark(#e9f1fc,#2e4466)')], ['Not needed (faint)', SQ('na', 'D')]],
  ['Target match', ['Agrees (ink)', '<span class="evi"><b class="ok" data-m>P</b></span>'], ['Disagrees (amber)', '<span class="evi"><b class="bad" data-m>F</b></span>'], ['No data (neutral)', '<span class="evi"><b class="na" data-m>S</b></span>']],
];
export function chipsCompare(P) {
  const ROWS = rowsDef();
  const head = `<tr><th style="width:190px">Chip</th>${COLS.map((c) => `<th>${c[2]}</th>`).join('')}</tr>`;
  const rows = ROWS.map(([grp, ...items]) => `<tr class="group"><td colspan="4"><div class="group-line"><span class="group-title">${grp}</span></div></td></tr>` + items.map(([name, html, kind]) => `<tr><td>${name}</td>${COLS.map(([th, extra]) => `<td><div class="cpanel ${th}${extra}" ${kind === 'filter' ? 'data-edge="1"' : ''}>${html}<span class="cr t-meta" aria-live="off"></span>${kind !== 'filter' && extra ? '<span class="t-3 csame">same as dark: uses theme tokens</span>' : ''}</div></td>`).join('')}</tr>`).join('')).join('');
  const body = `<div class="page chpage"><p class="t-meta cmplead">Only the filter chips differ. Every other chip already has a light and a dark colour in the theme tokens. The numbers are measured from the rendered chips: <b>text</b> is the chip text against its own fill (WCAG AA needs 4.5:1), <b>edge</b> is the chip fill against the panel behind it (3:1 is the usual bar for a shape you must see). It is measured for filter chips only, because the other chips are tints whose meaning is carried by their text and icon. The panel is the real page colour of each theme. The third column is the chosen one and is now the dark theme everywhere.</p>
  <table class="tbl dense chtbl"><thead>${head}</thead><tbody>${rows}</tbody></table>
  <p class="t-meta" id="chsum"></p></div>`;
  return shell(P, 'settings', 'Status chips: light and dark', '', body);
}

const cv = document.createElement('canvas'); cv.width = cv.height = 1;
const cx = cv.getContext('2d', { willReadFrequently: true });
const rgba = (c) => { cx.clearRect(0, 0, 1, 1); cx.fillStyle = '#000'; cx.fillStyle = c; cx.fillRect(0, 0, 1, 1); const d = cx.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255]; };
const lum = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
const over = (fg, bg) => [0, 1, 2].map((i) => fg[i] * fg[3] + bg[i] * (1 - fg[3]));
function resolve(ctx, css) { const s = document.createElement('span'); s.style.color = css; ctx.appendChild(s); const c = getComputedStyle(s).color; s.remove(); return rgba(c); }

function measureChips(el) {
  const out = [];
  el.querySelectorAll('.cpanel').forEach((panel) => {
    const chip = panel.querySelector('[data-m]'), cr = panel.querySelector('.cr'); if (!chip || !cr) return;
    const pb = rgba(getComputedStyle(panel).backgroundColor), cs = getComputedStyle(chip);
    const bgs = chip.dataset.bgs ? chip.dataset.bgs.split('|').map((c) => resolve(panel, c)) : null;
    let fill = rgba(cs.backgroundColor); if (fill[3] < 0.05) fill = null;
    const fills = bgs || (fill ? [fill] : [pb]);
    const fg = rgba(cs.color);
    const txt = Math.min(...fills.map((f) => ratio(over(fg, over(f, pb)), over(f, pb))));
    const edgeRef = bgs || (fill ? [fill] : null);
    const edge = edgeRef && panel.dataset.edge ? Math.min(...edgeRef.map((f) => ratio(over(f, pb), pb))) : null;
    const tOk = txt >= 4.5;
    cr.innerHTML = `<span class="${tOk ? '' : 'lowc'}">${tOk ? '' : '✗ '}text ${txt.toFixed(1)}:1</span> · ${edge == null ? 'edge: not measured' : `<span class="${edge >= 3 ? '' : 'lowc'}">${edge >= 3 ? '' : '✗ '}edge ${edge.toFixed(1)}:1</span>`}`;
    out.push({ txt, edge, th: panel.className });
  });
  const sum = el.querySelector('#chsum');
  if (sum) {
    const f = (cls, fn) => out.filter((o) => o.th.includes(cls) && fn(o)).length;
    const n = (cls) => out.filter((o) => o.th.includes(cls)).length;
    const dark = out.filter((o) => o.th.includes('theme-dark') && !o.th.includes('tuned')), tuned = out.filter((o) => o.th.includes('tuned'));
    const bad = (a) => a.filter((o) => o.txt < 4.5 || (o.edge != null && o.edge < 3)).length;
    sum.textContent = `Chips below a bar: light ${bad(out.filter((o) => o.th.includes('theme-light')))} of ${n('theme-light')}, dark old ${bad(dark)} of ${dark.length}, dark tuned ${bad(tuned)} of ${tuned.length}.`;
    el.dataset.chipcounts = JSON.stringify({ light: bad(out.filter((o) => o.th.includes('theme-light'))), dark: bad(dark), tuned: bad(tuned) });
    void f;
  }
}

/* ================= resizable columns on Sessions ================= */
const COLW = {};
function resizable(el) {
  el.querySelectorAll('#sess thead th').forEach((th, i) => {
    if (i === 0) return;
    if (COLW[i]) th.style.width = COLW[i] + 'px';
    const h = document.createElement('span');
    h.className = 'rz'; h.dataset.rz = i; h.tabIndex = 0; h.setAttribute('role', 'separator'); h.setAttribute('aria-orientation', 'vertical');
    h.setAttribute('aria-label', 'Resize column ' + (th.textContent.trim() || i)); h.title = 'Drag to resize. Double-click to reset.';
    th.appendChild(h);
  });
}
let drag = null;
document.addEventListener('mousedown', (e) => {
  const h = e.target.closest?.('.rz'); if (!h) return;
  const th = h.parentElement; drag = { i: h.dataset.rz, x: e.clientX, w: th.getBoundingClientRect().width, th }; e.preventDefault();
});
document.addEventListener('mousemove', (e) => {
  if (!drag) return;
  const w = Math.max(48, Math.round(drag.w + e.clientX - drag.x)); COLW[drag.i] = w; drag.th.style.width = w + 'px';
});
document.addEventListener('mouseup', () => { drag = null; });
document.addEventListener('dblclick', (e) => {
  const h = e.target.closest?.('.rz'); if (!h) return;
  delete COLW[h.dataset.rz]; h.parentElement.style.width = ''; e.stopPropagation();
}, true);
document.addEventListener('keydown', (e) => {
  const h = document.activeElement?.classList?.contains('rz') ? document.activeElement : null; if (!h || !/^Arrow(Left|Right)$/.test(e.key)) return;
  const th = h.parentElement, w = Math.max(48, Math.round(th.getBoundingClientRect().width + (e.key === 'ArrowRight' ? 8 : -8)));
  COLW[h.dataset.rz] = w; th.style.width = w + 'px'; e.preventDefault(); e.stopImmediatePropagation();
}, true);

export function after5(el) {
  if (el._p.screen === 'chips') measureChips(el);
  if (el._p.screen === 'sessions') resizable(el);
}
