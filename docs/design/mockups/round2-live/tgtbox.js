/* Iteration 6: one Target picker for the whole mock. A search field (combobox) with a listbox:
   Favourites first (first one is the active option, so Enter takes it), Recent after, then everything else.
   Keyboard: Down/Up move the active option, Enter picks it, Escape closes a popup list. Focus stays in the field
   (aria-activedescendant). Fixture: RECENT is the Targets of the most recent imports, FAVS comes from the Targets page stars. */
export const RECENT = ['m1', 'n6334', 'n7000', 'm33', 'n7293'];
const FAV_DEFAULT = ['m1', 'n7000', 'm42'];
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
export const favIds = () => { try { return window.PV_FAVS ? window.PV_FAVS() : FAV_DEFAULT; } catch (e) { return FAV_DEFAULT; } };
export const grp = (id) => (favIds().includes(id) ? 0 : RECENT.includes(id) ? 1 : 2);
const order = (id) => { const g = grp(id); return g * 100 + (g === 0 ? favIds().indexOf(id) : g === 1 ? RECENT.indexOf(id) : 50); };
const GL = ['Favourites', 'Recent', 'All Targets'];

/* items: [{id, name, long, lib}] already filtered by the caller. extra: leading option {label, arg} (for example "Keep each session's Target"). */
export function tgtOptions(items, { act, key, selected = '', extra = null, limit = 9 }) {
  const rows = [...items].sort((a, b) => order(a.id) - order(b.id)).slice(0, limit);
  let last = -1, n = 0;
  const opt = (id, inner, arg, sel) => { const first = n++ === 0; return `<button type="button" class="tres${first ? ' active' : ''}" role="option" tabindex="-1" id="${key}-o-${id || 'keep'}" aria-selected="${first}" data-a="${act}" data-arg="${esc(arg)}" ${sel ? 'data-current="1"' : ''}>${inner}</button>`; };
  let html = extra ? opt('', `<b>${esc(extra.label)}</b><span class="t-3 trunc"></span><span class="tag"></span>`, extra.arg, selected === '') : '';
  for (const t of rows) {
    const g = grp(t.id);
    if (g !== last) { html += `<div class="tres-grp" role="presentation">${GL[g]}</div>`; last = g; }
    html += opt(t.id, `<b>${esc(t.name)}</b><span class="t-3 trunc">${esc(t.long)}</span><span class="tag">${t.id === selected ? 'Current' : g === 0 ? '★' : t.lib ? 'In library' : 'Catalogue'}</span>`, t.id, t.id === selected);
  }
  if (!rows.length && !extra) html = '<div class="t-3" style="padding:8px" role="presentation">No Target matches.</div>';
  return `<div role="listbox" id="${key}-lb" aria-label="Targets, favourites first">${html}</div><span class="sr-only" role="status" aria-live="polite">${rows.length} Targets</span>`;
}
/* attributes for the search input; the first option is the active one */
export const comboAttrs = (key, popup = false) => `role="combobox" aria-autocomplete="list" aria-controls="${key}-lb" aria-expanded="${popup ? 'false' : 'true'}" data-tgt="${key}"${popup ? ' data-tgtpop="1"' : ''}`;

/* The "sessions of another Target" warning: one panel for every place a Target is chosen. With abs it is a fold-out popover
   (positioned by the caller's relative wrapper), so it overlays the view and pushes nothing down. choices: [[value, label]]. */
export const twarn = ({ title, sub, choices = [], act = '', cur = '', note = '', foot = '', abs = true }) => `<div class="ep-warn twarn${abs ? ' abs-pop' : ''}" role="alert"><svg class="i i-sm" aria-hidden="true"><use href="assets/icons.svg#i-warning"/></svg><div><div class="t-strong">${title}</div><div class="t-meta">${sub}</div>${choices.length ? `<div class="seg" style="margin-top:6px">${choices.map(([v, l]) => `<button data-a="${act}" data-arg="${esc(v)}" aria-pressed="${cur === v}">${l}</button>`).join('')}</div>` : ''}${note ? `<div class="t-meta" style="margin-top:4px">${note}</div>` : ''}${foot ? `<div class="btn-row" style="margin-top:8px;justify-content:flex-end">${foot}</div>` : ''}</div></div>`;

const act = (inp) => { const lb = document.getElementById(inp.getAttribute('aria-controls')); return lb ? [...lb.querySelectorAll('[role=option]')] : []; };
function setActive(inp, i) {
  const o = act(inp); if (!o.length) return;
  i = (i + o.length) % o.length;
  o.forEach((x, j) => { x.classList.toggle('active', j === i); x.setAttribute('aria-selected', String(j === i)); });
  inp.setAttribute('aria-activedescendant', o[i].id); o[i].scrollIntoView({ block: 'nearest' });
}
window.addEventListener('keydown', (e) => {
  const inp = e.target.closest?.('input[data-tgt]'); if (!inp) return;
  const o = act(inp), cur = o.findIndex((x) => x.classList.contains('active'));
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { setActive(inp, cur + (e.key === 'ArrowDown' ? 1 : -1)); e.preventDefault(); e.stopImmediatePropagation(); }
  else if (e.key === 'Enter' && o[Math.max(cur, 0)]) { e.preventDefault(); e.stopImmediatePropagation(); o[Math.max(cur, 0)].click(); }
  else if (e.key === 'Escape' && inp.dataset.tgtpop && inp.getAttribute('aria-expanded') === 'true') { inp.blur(); e.stopImmediatePropagation(); }
}, true);
document.addEventListener('focusin', (e) => { const i = e.target.closest?.('input[data-tgt]'); if (!i) return; if (i.dataset.tgtpop) { i.setAttribute('aria-expanded', 'true'); i.select(); } if (!i.getAttribute('aria-activedescendant')) setActive(i, 0); });
document.addEventListener('focusout', (e) => { const i = e.target.closest?.('input[data-tgt][data-tgtpop]'); if (i && !e.relatedTarget?.closest?.('.tcb')) i.setAttribute('aria-expanded', 'false'); });
