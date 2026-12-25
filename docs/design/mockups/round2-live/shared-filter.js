/* Iteration 9A: ONE filter bar: a free-form search field where you type text or pick filter tokens.
   Used on Sessions, Projects, Targets and Edit criteria (same look as the Add sessions token bar, plus type-ahead).

   const spec = { fields: { target: { label:'Target', ops:['is','is not'], vals:()=>[names], get:(item)=>value, num?:true, fav?:true } },
                  text: (item) => 'string searched by free text', placeholder: 'Search or filter' };
   filterBar(P, 'sessions', spec, { right: '<html>' })  -> html
   fbMatch(P, 'sessions', spec, item) -> bool           (all tokens and the free text must match)
   fbTokens(P, id) / fbText(P, id) / fbClear(P, id) / fbAdd(P, id, {f,op,v})
   fbOn(id, (P, ctx) => void)                           called after every change (clear a selection, repaint counts ...)
   Typing: "ha" lists Filter: Ha and the fields starting with "ha"; "target:" or Enter on a field lists its values; Enter on free text keeps it as text;
   Backspace on an empty field removes the last token; a token click flips is / is not (or cycles at least / at most). Esc closes. */
import { sm, esc, paint } from './app.js';
import { TARGETS } from './data.js';
import { regAct, regChg, regCloser, refocus } from './shared-core.js';
import { RECENT, favIds } from './tgtbox.js';

const ON = {}, SPECS = {};
export const fbOn = (id, fn) => { ON[id] = fn; };
const S = (P, id) => ((P.fb ||= {})[id] ||= { tokens: [], q: '', text: '', open: false, pend: null });
export const fbTokens = (P, id) => S(P, id).tokens;
export const fbText = (P, id) => S(P, id).text;
export const fbClear = (P, id) => { Object.assign(S(P, id), { tokens: [], q: '', text: '', open: false, pend: null }); };
export const fbAdd = (P, id, tk) => { S(P, id).tokens.push(tk); };
const norm = (x) => String(x).toLowerCase().replace(/[^a-z0-9]/g, '');

export function fbMatch(P, id, spec, item) {
  const s = S(P, id);
  for (const t of s.tokens) {
    const F = spec.fields[t.f], v = F.get(item);
    if (F.num) { const n = Number(t.v); if (!(t.op === 'is' ? v === n : t.op === 'at least' ? v >= n : v <= n)) return false; }
    else { const hit = Array.isArray(v) ? v.map(String).includes(t.v) : String(v) === t.v; if (t.op === 'is not' ? hit : !hit) return false; }
  }
  return !s.text || norm(spec.text(item)).includes(norm(s.text));
}
const valRank = (F, v) => { if (!F.fav) return 50; const a = favIds().map((i) => TARGETS[i] && TARGETS[i].name), r = RECENT.map((i) => TARGETS[i] && TARGETS[i].name); return a.includes(v) ? a.indexOf(v) : r.includes(v) ? 10 + r.indexOf(v) : 50; };

function suggestions(s, spec) {
  const q = norm(s.q), out = [];
  if (s.pend) {
    const F = spec.fields[s.pend];
    if (F.num) return [{ k: 'num', f: s.pend, label: s.q ? `${F.label} ${F.ops[0]} ${s.q}` : `Type a number for ${F.label}`, v: s.q, dis: !s.q }];
    return F.vals().map(String).filter((v) => !q || norm(v).includes(q)).sort((a, b) => valRank(F, a) - valRank(F, b)).slice(0, 9).map((v) => ({ k: 'val', f: s.pend, v, label: v, tag: F.fav && valRank(F, v) < 10 ? '★' : '' }));
  }
  for (const [k, F] of Object.entries(spec.fields)) if (!q || norm(F.label).startsWith(q)) out.push({ k: 'field', f: k, label: F.label, tag: 'Filter by' });
  if (q) for (const [k, F] of Object.entries(spec.fields)) if (!F.num) for (const v of F.vals().map(String).filter((v) => norm(v).includes(q)).sort((a, b) => valRank(F, a) - valRank(F, b)).slice(0, 4)) out.push({ k: 'val', f: k, v, label: v, tag: F.label });
  if (s.q) out.unshift({ k: 'text', label: `Search “${s.q}”`, v: s.q, tag: 'Text' });
  /* the first row is the active one: a typed word is text unless it names a value */
  if (s.q && out.length > 1) { const i = out.findIndex((o) => o.k === 'val' && norm(o.v) === q); if (i > 0) out.unshift(...out.splice(i, 1)); }
  return out.slice(0, 11);
}
const sugKey = (o) => [o.k, o.f || '', o.v ?? ''].join('\u241f');

export function filterBar(P, id, spec, o = {}) {
  SPECS[id] = spec;
  const s = S(P, id), key = 'fb-' + id;
  const toks = s.tokens.map((t, i) => `<span class="tok" data-a="fbop" data-arg="${esc(id + '|' + i)}" data-tip="${spec.fields[t.f].ops.length > 1 ? 'Click to change' : ''}">${esc(spec.fields[t.f].label)}<span class="op">${t.op}</span>${esc(t.v)}<button data-a="fbrm" data-arg="${esc(id + '|' + i)}" aria-label="Remove filter">${sm('x')}</button></span>`).join('');
  const pend = s.pend ? `<span class="tok tok-pend">${esc(spec.fields[s.pend].label)}<span class="op">${spec.fields[s.pend].ops[0]}</span></span>` : '';
  const clear = s.tokens.length || s.text ? `<button class="btn btn-quiet btn-sm" data-a="fbclear" data-arg="${esc(id)}">${sm('x')}Clear</button>` : '';
  return `<div class="filterbar pvfb" data-fb="${esc(id)}"><div class="fbwrap"><div class="input fbfield">${sm('search')}${toks}${pend}${s.text && !s.open ? `<span class="tok tok-text" data-a="fbtext" data-arg="${esc(id)}">“${esc(s.text)}”<button data-a="fbtextrm" data-arg="${esc(id)}" aria-label="Remove text">${sm('x')}</button></span>` : ''}<input data-live="fbq" data-a="fbopen" data-arg="${esc(id)}" role="combobox" aria-autocomplete="list" aria-controls="${key}-lb" aria-expanded="${s.open}" data-tgt="${key}" data-tgtpop="1" data-fbin="${esc(id)}" value="${esc(s.q)}" placeholder="${s.tokens.length || s.text || s.pend ? '' : esc(spec.placeholder || 'Search or filter')}" aria-label="${esc(spec.placeholder || 'Search or filter')}" autocomplete="off"></div>${s.open ? `<div class="fbpop">${listHtml(P, id)}</div>` : ''}</div>${clear}${o.right || ''}</div>`;
}
function listHtml(P, id) {
  const s = S(P, id), spec = SPECS[id], key = 'fb-' + id;
  const sug = suggestions(s, spec);
  const list = sug.map((x, i) => `<button type="button" class="tres${i === 0 ? ' active' : ''}" role="option" tabindex="-1" id="${key}-o-${i}" aria-selected="${i === 0}" ${x.dis ? 'aria-disabled="true"' : ''} data-a="fbpick" data-arg="${esc(id + '|' + sugKey(x))}"><b>${esc(x.label)}</b><span class="t-3 trunc"></span><span class="tag">${esc(x.tag || '')}</span></button>`).join('');
  return `<div class="tres-list" role="listbox" id="${key}-lb" aria-label="Filters">${list || '<div class="t-3" style="padding:8px">Nothing to suggest. Press Enter to search.</div>'}</div>`;
}
const fire = (id, P, el, toast) => { if (ON[id]) ON[id](P, { el, toast }); };
const reopen = (el, id) => refocus(el, `[data-fbin="${id}"]`);
regAct('fbopen', ({ el, P, arg }) => { const s = S(P, arg); if (s.open) return false; s.open = true; reopen(el, arg); return true; });
regChg('fbq', ({ el, P, arg, t }) => {
  const s = S(P, arg), spec = SPECS[arg];
  s.q = t.value; s.open = true;
  const m = /^([a-z ]+):(.*)$/i.exec(s.q);   /* "target:m1" */
  if (!s.pend && m) { const k = Object.keys(spec.fields).find((f) => norm(spec.fields[f].label) === norm(m[1])); if (k) { s.pend = k; s.q = m[2].trimStart(); reopen(el, arg); return true; } }
  /* typing re-renders only the list, so fast typing keeps every key */
  const pop = el.querySelector(`[data-fb="${arg}"] .fbpop`); if (pop) { pop.innerHTML = listHtml(P, arg); const f = pop.querySelector('[role=option]'); if (f) t.setAttribute('aria-activedescendant', f.id); else t.removeAttribute('aria-activedescendant'); return false; }
  reopen(el, arg); return true;
});
regAct('fbpick', ({ el, P, arg, toast }) => {
  const [id, k, f, v] = arg.split('|').flatMap((x, i) => (i === 0 ? [x] : x.split('\u241f'))), s = S(P, id), spec = SPECS[id];
  if (k === 'field') { s.pend = f; s.q = ''; s.open = true; reopen(el, id); return true; }
  if (k === 'text') { s.text = v; s.q = ''; s.open = false; fire(id, P, el, toast); return true; }
  if (k === 'num' && !v) return false;
  s.tokens.push({ f, op: spec.fields[f].ops[0], v }); s.pend = null; s.q = ''; s.open = true; fire(id, P, el, toast); reopen(el, id); return true;
});
regAct('fbrm', ({ el, P, arg, toast }) => { const [id, i] = arg.split('|'); S(P, id).tokens.splice(+i, 1); fire(id, P, el, toast); return true; });
regAct('fbop', ({ el, P, arg, ev, toast }) => { if (ev.target.closest('button')) return undefined; const [id, i] = arg.split('|'), tk = S(P, id).tokens[+i], ops = SPECS[id].fields[tk.f].ops; tk.op = ops[(ops.indexOf(tk.op) + 1) % ops.length]; fire(id, P, el, toast); return true; });
regAct('fbclear', ({ el, P, arg, toast }) => { fbClear(P, arg); fire(arg, P, el, toast); return true; });
regAct('fbtext', ({ el, P, arg, ev }) => { if (ev.target.closest('button')) return undefined; const s = S(P, arg); s.q = s.text; s.text = ''; s.open = true; reopen(el, arg); return true; });
regAct('fbtextrm', ({ el, P, arg, toast }) => { S(P, arg).text = ''; fire(arg, P, el, toast); return true; });
regCloser((P, e) => { let did = false; for (const s of Object.values(P.fb || {})) if (s.open && !e.target.closest('.fbwrap')) { s.open = false; s.pend = null; s.q = ''; did = true; } return did; });
/* Enter on a typed word with no list match keeps it as text; Backspace on an empty field pops the pending field or the last token; Esc closes. */
document.addEventListener('keydown', (e) => {
  const i = e.target.closest && e.target.closest('input[data-fbin]'); if (!i) return;
  const el = i.closest('.pane'), P = el._p, id = i.dataset.fbin, s = S(P, id);
  if (e.key === 'Backspace' && !i.value) { if (s.pend) s.pend = null; else if (s.tokens.length) s.tokens.pop(); else return; fire(id, P, el); paint(el); reopen(el, id); e.preventDefault(); }
  else if (e.key === 'Escape' && s.open) { s.open = false; s.pend = null; s.q = ''; paint(el); e.stopImmediatePropagation(); e.preventDefault(); }
}, true);
