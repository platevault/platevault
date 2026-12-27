/* Iteration 9D1: ONE labelled top bar for Targets, Best nights and the Planner (v3 screens: core3.js state S, handlers H / HC).
   Shows only: Site, Min altitude, Darkness, Moon-free only, and (optional) the per-filter selector.
   State is shared, so a change on one screen holds on the others:  TB = { alt, dark, moonFree, min, filters:Set }  and  S.siteId.
   A second scope 'prj' (TBP) carries a Project's own values (Targets > From a Project); a changed field shows a reset button.
   API
     import { TB, topBar, crit, bandCrit } from './shared-topbar.js';
     topBar({ filters: true, scope: 'lib'|'prj', extra: '<html appended on the right>' })   -> html, place once at the top of the screen body
     crit(scope)       -> { alt, dark, min, moonless }     what K.sky / K.monthHours take (moonless = "Moon-free only")
     bandCrit(f, scope)-> crit() plus band:f               the same with the Moon curve of filter f (sky3.js CURVE)
     TB.filters        -> Set of the filters shot (L R G B Ha OIII SII); window / imaging time use these
   Handlers are registered here; the screen needs no wiring.
   Min altitude: text field, digits only, 0 to 90. While typing a bad value (empty, 300) only the field turns red and shows "0–90",
   nothing is re-rendered, so the caret stays; on blur or Enter the value is clamped to 0..90. */
import { S, H, HC, K, sm, esc, fl, help } from './core3.js';

export const TB = { alt: 30, dark: 'Astronomical', moonFree: true, min: 60, filters: new Set(K.BANDS) };
export const TBP = { alt: 40, dark: 'Astronomical', moonFree: true, min: 120, filters: new Set(['L', 'R', 'G', 'B']) };
const sc = (s) => (s === 'prj' ? TBP : TB);
export const crit = (s = 'lib') => { const t = sc(s); return { alt: t.alt, dark: t.dark, min: t.min, moonless: t.moonFree }; };
export const bandCrit = (f, s = 'lib') => ({ ...crit(s), band: f });
export const sig = (s = 'lib') => { const t = sc(s); return [S.siteId, t.alt, t.dark, t.moonFree, t.min].join('|'); };

export const filterChips = (s = 'lib') => `<span class="flbs" role="group" aria-label="Filters">${K.BANDS.map((b) => `<button class="flb${sc(s).filters.has(b) ? ' on' : ''}" data-x="tbf" data-arg="${s}|${b}" aria-pressed="${sc(s).filters.has(b)}" data-tip="${b}">${fl(b)}</button>`).join('')}</span>`;

export function topBar(o = {}) {
  const s = o.scope || 'lib', t = sc(s);
  const rs = (k, show) => (s === 'prj' && t[k] !== TB[k] ? `<button class="btn btn-quiet btn-sm rs" data-x="tbreset" data-arg="${k}" data-tip="Reset to ${esc(String(TB[k]))}">${sm('undo')}${show}</button>` : '');
  const f = (label, input) => `<div class="field f3 tbf"><span class="field-label">${label}</span><div class="row3">${input}</div></div>`;
  return `<div class="crit3 tb9" role="group" aria-label="Planning properties">${s === 'prj' ? `<span class="pill">${sm('projects')}Crab LRGB</span>` : ''}
  ${f('Site', `<select class="input" data-xc="tbsite" aria-label="Site">${K.SITES.map((x) => `<option value="${x.id}" ${x.id === S.siteId ? 'selected' : ''}>${esc(x.name)}</option>`).join('')}</select>`)}
  ${f('Min altitude', `<label class="input input-num tb-alt"><input type="text" inputmode="numeric" maxlength="3" autocomplete="off" data-xc="tbalt" data-arg="${s}" value="${t.alt}" aria-label="Minimum altitude, 0 to 90 degrees"><span class="suffix">°</span><span class="tb-hint">0–90</span></label>${rs('alt', TB.alt + '°')}`)}
  ${f('Darkness', `<select class="input" data-xc="tbdark" data-arg="${s}" aria-label="Darkness">${Object.keys(K.DARKS).map((d) => `<option ${d === t.dark ? 'selected' : ''}>${d}</option>`).join('')}</select>${rs('dark', TB.dark)}`)}
  ${f('Moon', `<button class="chip3${t.moonFree ? ' on' : ''}" data-x="tbmoon" data-arg="${s}" aria-pressed="${t.moonFree}">${sm('moon')}Moon-free only</button>${help('Count only the time each filter’s Moon rule allows. Every filter has its own curve.')}`)}
  ${o.filters ? f('Filters', filterChips(s)) : ''}
  ${o.extra ? `<span class="grow3"></span>${o.extra}` : ''}</div>`;
}

HC.tbsite = (v) => { S.siteId = v; };
HC.tbdark = (v, el, s) => { sc(s).dark = v; };
H.tbmoon = (s) => { sc(s).moonFree = !sc(s).moonFree; };
H.tbf = (a) => { const [s, b] = a.split('|'), set = sc(s).filters; set.has(b) ? (set.size > 1 && set.delete(b)) : set.add(b); };
H.tbreset = (k) => { TBP[k] = TB[k]; };
HC.tbalt = (v, el, s) => {
  const typing = (window.event || {}).type === 'input', box = el.closest('label'), x = String(v).trim(), n = /^\d{1,3}$/.test(x) ? +x : NaN;
  if (typing) {
    if (!(n >= 0 && n <= 90)) { box.classList.add('is-bad'); return 'quiet'; } /* no re-render: the caret stays */
    box.classList.remove('is-bad'); sc(s).alt = n; return;
  }
  sc(s).alt = Number.isNaN(n) ? sc(s).alt : Math.max(0, Math.min(90, n)); /* blur / Enter: clamp */
};
