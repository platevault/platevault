/* Iteration 9B: #/projects/list. Rows select and open like Sessions (click selects, Ctrl/Cmd and Shift extend, double-click
   or Enter opens), the shared filter bar filters, the shared Project menu works on a row ("..." or right-click), on the bulk bar
   and by hotkey. One subtitle: Target · rig. Goal progress per filter. Next step with its rule on hover. */
import { esc, fl, btn, sm, shell } from './app.js';
import { K } from './core3.js';
import { PRJ_DATA } from './projects7.js';
import { goalsOf, progressOf, hrs, nextHtml, plural } from './project9.js';
import { openMenu, openMenuAt, keysHelpBtn, getSet } from './shared-menu.js';
import { paint } from './app.js';
import { filterBar, fbMatch } from './shared-filter.js';
import { regAct, regChg } from './shared-core.js';

const SPEC = {
  placeholder: 'Search or filter Projects',
  fields: {
    state: { label: 'State', ops: ['is', 'is not'], vals: () => ['Open', 'Closed', 'Archived', 'Trashed'], get: (p) => p.state },
    target: { label: 'Target', ops: ['is', 'is not'], fav: true, vals: () => [...new Set(PRJ_DATA.map((p) => K.TBY[p.t].n))], get: (p) => K.TBY[p.t].n },
    rig: { label: 'Rig', ops: ['is', 'is not'], vals: () => [...new Set(PRJ_DATA.map((p) => p.rig))], get: (p) => p.rig },
    filter: { label: 'Filter', ops: ['is', 'is not'], vals: () => ['L', 'R', 'G', 'B', 'Ha', 'OIII', 'SII', 'Astro', 'Duo-Band'], get: (p) => goalsOf(p).map((g) => g.f) },
    next: { label: 'Next', ops: ['is'], vals: () => [...new Set(PRJ_DATA.map((p) => p.next))], get: (p) => p.next },
  },
  text: (p) => `${p.name} ${K.TBY[p.t].n} ${K.TBY[p.t].long} ${p.rig}`,
};
const ico = { Open: 'ok', Closed: 'check', Archived: 'archive', Trashed: 'trash' };

function goalCell(p) {
  const g = goalsOf(p);
  return `<div class="pgoals" role="list" aria-label="${progressOf(p)} % of the goal hours">${g.map((b) => { const pc = Math.min(100, Math.round(((b.use + b.unrev) / b.goal) * 100)); return `<span class="pg" role="listitem" data-tip="${esc(b.f)}${b.panel ? ' ' + b.panel : ''}: ${hrs(b.use + b.unrev)} of ${hrs(b.goal)} h">${fl(b.f)}<span class="pgb"><i style="width:${pc}%"></i></span><span class="t-meta">${pc}%</span></span>`; }).join('')}</div>`;
}
function row(P, p) {
  const T = K.TBY[p.t], sel = P.psel.has(p.id);
  return `<tr class="srow${sel ? ' is-selected' : ''}${p.state !== 'Open' ? ' is-muted' : ''}" data-a="plrow" data-arg="${p.id}" data-dbl="plopen"><td class="c-check"><label class="check"><input type="checkbox" data-chg="plsel" data-arg="${p.id}" aria-label="Select Project" ${sel ? 'checked' : ''}></label></td>
  <td><a class="row-title" href="#/project/tabs/${p.id}" style="color:inherit">${esc(p.name)}</a><div class="t-meta trunc">${esc(T.n)} · ${esc(p.rig)}</div></td>
  <td>${goalCell(p)}</td><td><span class="status">${sm(ico[p.state])}${p.state}</span></td><td>${nextHtml(p)}</td><td class="t-meta">${esc(p.last)}</td>
  <td class="c-menu"><button class="btn btn-quiet btn-icon btn-sm" data-a="prjmenu" data-arg="${p.id}" aria-label="Project menu">${sm('more')}</button></td></tr>`;
}
export function projectsList(P) {
  P.psel ||= new Set();
  const rows = PRJ_DATA.filter((p) => fbMatch(P, 'projects', SPEC, p));
  P.pvis = rows.map((p) => p.id);
  const ids = [...P.psel], n = ids.length;
  const b = (label, arg, icon, o = {}) => `<button class="btn btn-sm" data-a="plbulk" data-arg="${arg}" ${(o.dis ?? !n) ? `aria-disabled="true" data-tip="${o.why || 'Select Projects'}"` : ''}>${sm(icon)}${label}</button>`;
  const bulk = `<div class="bulkbar s3bulk" role="toolbar" aria-label="Project actions"><span class="count">${n} selected</span>${b('Open', 'open', 'arrow', { dis: n !== 1, why: 'Select one' })}${b('Plan session…', 'plan', 'calendar', { dis: n !== 1, why: 'Select one' })}<span class="sep"></span>${b('Close', 'close', 'check')}${b('Archive', 'archive', 'archive')}${b('Move to Trash', 'trash', 'trash')}${b('More', 'more', 'more')}<span style="flex:1"></span>${btn('Clear', 'plclear', { k: 'btn-sm btn-quiet', dis: !n })}</div>`;
  const body = rows.length ? `<div class="table-wrap"><table class="tbl dense plist"><thead><tr><th class="c-check"></th><th>Project</th><th style="width:290px">Goals</th><th style="width:96px">State</th><th style="width:180px">Next ${'<span class="t-3" data-tip="First rule that applies: 1 sessions to review · 2 waiting on you · 3 plan tonight · 4 apply, open folder or add sessions">' + sm('circle-help') + '</span>'}</th><th style="width:100px">Last</th><th class="c-menu"></th></tr></thead><tbody>${rows.map((p) => row(P, p)).join('')}</tbody></table></div>`
    : `<div class="empty3">${sm('projects')}<b>No Project matches</b></div>`;
  const right = `${keysHelpBtn('project')}<span class="grow"></span>${btn('New Project…', 'push', { arg: 'newproject', i: 'plus', k: 'btn-primary btn-sm' })}`;
  return shell(P, 'projects', `Projects <span class="t-meta">${rows.length}${rows.length === PRJ_DATA.length ? '' : ' of ' + PRJ_DATA.length}</span>`, '', `<div class="s3wrap">${filterBar(P, 'projects', SPEC, { right })}${body}${bulk}</div>`);
}
regAct('plrow', ({ P, arg, ev }) => {
  if (ev.target.closest('button, a, label, input')) return false;
  const vis = P.pvis || [];
  if (ev.shiftKey && P.panchor && vis.includes(P.panchor)) { const [i, j] = [vis.indexOf(P.panchor), vis.indexOf(arg)].sort((x, y) => x - y); if (!ev.ctrlKey && !ev.metaKey) P.psel.clear(); vis.slice(i, j + 1).forEach((x) => P.psel.add(x)); }
  else if (ev.ctrlKey || ev.metaKey) { P.psel.has(arg) ? P.psel.delete(arg) : P.psel.add(arg); P.panchor = arg; }
  else { if (P.psel.size === 1 && P.psel.has(arg) && !P.menu) return false; P.psel = new Set([arg]); P.panchor = arg; }
  P.menu = null; return true;
});
regAct('plopen', ({ arg }) => { location.hash = '#/project/tabs/' + arg; return false; });
regAct('plclear', ({ P }) => { P.psel = new Set(); return true; });
regChg('plsel', ({ P, arg, t }) => { t.checked ? P.psel.add(arg) : P.psel.delete(arg); P.panchor = arg; return true; });
regAct('plbulk', ({ el, P, arg, t, toast }) => {
  if (t.getAttribute('aria-disabled') === 'true') return false;
  if (arg === 'more') return openMenu(el, P, 'project', [...P.psel], t, { src: 'bulk', w: 260 });
  const set = getSet('project'), it = set.items.find((x) => x.id === arg);
  P.menu = null; it.run({ el, P, ids: [...P.psel], toast, set, M: null }); return true;
});
/* right-click a row opens the same menu at the pointer */
document.addEventListener('contextmenu', (e) => {
  const tr = e.target.closest && e.target.closest('tr[data-a="plrow"]'), el = tr && tr.closest('.pane'); if (!el) return;
  e.preventDefault(); const P = el._p, id = tr.dataset.arg, q = el.getBoundingClientRect();
  if (!P.psel.has(id)) P.psel = new Set([id]);
  openMenuAt(P, 'project', [...P.psel], Math.min(e.clientX - q.left, q.width - 270), e.clientY - q.top + 2);
  paint(el);
});
/* Enter on the list opens the one selected Project */
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Enter' || /INPUT|SELECT|TEXTAREA/.test(document.activeElement.tagName)) return;
  const el = document.querySelector('.pane'); const P = el && el._p;
  if (!P || P.screen !== 'projects' || P.stack.length || P.menu || !P.psel || P.psel.size !== 1) return;
  location.hash = '#/project/tabs/' + [...P.psel][0]; e.stopImmediatePropagation();
}, true);
