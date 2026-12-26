/* Iteration 3B + 9D2: the Planner, a full page of its own. Registers VIEW.planner.
   Views: Day (timeline), Week (a line per Target, drag to place, shorten from the edges), Month, 3 Months and Year (heat calendars), List.
   Conflicts show on the timelines. Per Target, a filter toggle adds thin per-filter lines with the best time for each filter. */
import { S, H, HC, VIEW, POP, DLG, K, sm, esc, fl, kw, shell3, chart, chartKey, dateBar, seg, openPop, toast, tdot, tcol, moonSvg, emptyState, help, repaintAll } from './core3.js';
import { FILTERS, TARGETS } from './data.js';
import { TB, topBar, crit as tbCrit } from './shared-topbar.js';
import { targetSelect, tsSet, tsOn } from './shared-target.js';

S.pl = { ids: new Set(['m1', 'm42', 'n7293', 'n7000']), from: K.TODAY, to: K.addDays(K.TODAY, 29), night: K.TODAY, ym: '2026-12', mode: 'good', moonless: false, q: '', pf: new Set(), showNA: false, addq: '', addproj: false, prev: null };
S.plan = { '2026-12-28': ['m1', 'm42'], '2026-12-27': ['n7000'], '2027-01-05': ['m1'], '2027-01-08': ['m42'] };
S.pw = S.pw || {};      /* planned windows the user shaped: 'id:date' -> [start, end] in night hours */
S.fgoal = S.fgoal || {}; /* goals made in the Planner: id -> { filter: hours } */
Object.defineProperty(S, 'night', { get: () => S.pl.night, set: (v) => { S.pl.night = v; } });
const crit = () => ({ ...tbCrit(), min: 0 });
const siteN = () => K.SITES.find((s) => s.id === S.siteId);
const SKC = new Map();
/* Window of a Target: with Moon-free only on, the longest of its filters' windows, each under that filter's Moon curve (sky3.js CURVE). */
const skyF = (id, d, f, mf) => { const k = [id, d, f, mf, S.siteId, TB.alt, TB.dark].join('|'); let v = SKC.get(k); if (!v) { v = K.sky(K.TBY[id], d, siteN(), { ...crit(), moonless: mf, band: f }); SKC.set(k, v); } return v; };
const skyOf = (id, d) => (TB.moonFree ? [...new Set(filtersOf(id).map(curveOf))].map((f) => skyF(id, d, f, true)).reduce((a, b) => (b.longest > a.longest ? b : a)) : skyF(id, d, 'L', false));
const nightsIn = (a, b) => { const o = []; for (let d = a; d <= b && o.length < 400; d = K.addDays(d, 1)) o.push(d); return o; };
const planned = (d) => S.plan[d] || [];
const isPlanned = (id, d) => planned(d).includes(id);
const pk = (id, d) => `${id}:${d}`;
const winOf = (id, d) => S.pw[pk(id, d)] || skyOf(id, d).win;
const darkOf = (d) => K.night(d, siteN()).dark.Astronomical || [19, 29];
export function addPlan(id, d, w) { (S.plan[d] ||= []); if (!S.plan[d].includes(id)) S.plan[d].push(id); S.pl.ids.add(id); if (w) S.pw[pk(id, d)] = w; }
const unplan = (id, d) => { S.plan[d] = planned(d).filter((x) => x !== id); if (!S.plan[d].length) delete S.plan[d]; delete S.pw[pk(id, d)]; };
export const planHours = (id) => Object.entries(S.plan).reduce((a, [d, ids]) => { if (!ids.includes(id)) return a; const w = winOf(id, d); return a + (w ? w[1] - w[0] : 0); }, 0);
const ovl = (a, b) => { if (!a || !b) return null; const s = Math.max(a[0], b[0]), e = Math.min(a[1], b[1]); return e > s ? [s, e] : null; };
const len = (o) => (o ? o[1] - o[0] : 0);
const lbl = (id) => K.TBY[id].n;
const tm = (w) => `${K.hhmm(w[0])}–${K.hhmm(w[1])}`;
const hm = (h) => { const m = Math.round(h * 60); return m >= 60 ? `${Math.floor(m / 60)} h${m % 60 ? ' ' + String(m % 60).padStart(2, '0') : ''}` : `${m} min`; };
function conflicts() {
  const out = [];
  Object.keys(S.plan).sort().forEach((d) => {
    const ids = planned(d);
    for (let i = 0; i < ids.length; i++) {
      for (let j = i + 1; j < ids.length; j++) { const o = ovl(winOf(ids[i], d), winOf(ids[j], d)); if (o && len(o) >= 0.5) out.push({ d, a: ids[i], b: ids[j], o: len(o), w: o, kind: 'overlap' }); }
      const sk = skyOf(ids[i], d);
      if (!sk.win || sk.longest < 1) out.push({ d, a: ids[i], kind: 'weak' });
    }
  });
  return out;
}
const inConflict = (cs, id, d) => cs.some((c) => c.d === d && (c.a === id || c.b === id));
/* planned windows of the other Targets that night, overlapped with a window */
const overlapsFor = (id, d, w) => (w ? planned(d).filter((o) => o !== id).map((o) => ovl(w, winOf(o, d))).filter((o) => o && len(o) >= 0.05) : []);
function nextFree(id, d) {
  for (let i = 1; i < 120; i++) { const n = K.addDays(d, i), s = skyOf(id, n); if (s.longest >= 3 && !planned(n).some((o) => ovl(s.win, winOf(o, n)) && len(ovl(s.win, winOf(o, n))) >= 0.5)) return n; }
  return null;
}
/* ---------- filters of a Target and the best time for each (Moon rule per band from sky3.js CURVE) ---------- */
const filtersOf = (id) => {
  const pg = K.PROJECT_GOALS[id]; if (pg) return Object.keys(pg);
  const by = Object.keys(K.captured(id).by); if (by.length) return by;
  return /nebula/i.test(K.TBY[id].type) ? ['L', 'Ha', 'OIII', 'SII'] : ['L', 'R', 'G', 'B'];
};
const curveOf = (f) => (K.CURVE[f] ? f : f === 'Duo-Band' ? 'Ha' : 'L');
const fwin = (id, d, f) => skyF(id, d, curveOf(f), true).win;
const flTip = (id, d, f) => { const sk = skyOf(id, d), w = fwin(id, d, f); return `${f}: ${w ? `${tm(w)} · ${K.hrs(len(w))}` : 'no time'}\nneeds ${K.minSep(sk.N, curveOf(f))}° from the Moon, ${Math.round(sk.sep)}° away`; };
/* why a Target has no window that night (short) */
const whyNone = (id, d) => { const sk = skyOf(id, d); return sk.peak < TB.alt ? `Below ${TB.alt}°` : TB.moonFree ? 'Moon' : 'Not dark'; };
const neverIn = (id, ds) => ds.every((d) => !skyOf(id, d).win);

/* ---------- time axis ---------- */
function axisFor(ds, pad = 1.5) {
  let a = 99, b = 0; ds.forEach((d) => { const ad = darkOf(d); a = Math.min(a, ad[0]); b = Math.max(b, ad[1]); });
  const x0 = pad < 1 ? Math.floor(a * 2) / 2 : Math.floor(a - pad), x1 = pad < 1 ? Math.ceil(b * 2) / 2 : Math.ceil(b + pad), P = (h) => `${(((h - x0) / (x1 - x0)) * 100).toFixed(2)}%`, W = (s, e) => `${(((e - s) / (x1 - x0)) * 100).toFixed(2)}%`;
  const ticks = []; for (let h = Math.ceil(x0 / 2) * 2; h <= x1; h += 2) ticks.push(h);
  return { x0, x1, P, W, ticks };
}
const band = (cls, P, W, a, b, ax) => `<i class="${cls}" style="left:${P(Math.max(a, ax.x0))};width:${W(Math.max(a, ax.x0), Math.min(b, ax.x1))}"></i>`;
const ovlBands = (list, ax) => list.map((o) => `<i class="p9-ovl" style="left:${ax.P(o[0])};width:${ax.W(o[0], o[1])}" data-tip="Overlap ${hm(len(o))}"></i>`).join('');
function planBar(id, d, ax, compact, cf) {
  const w = winOf(id, d); if (!w) return '';
  const t = K.TBY[id], txt = compact ? K.hrs(len(w)) : `${tm(w)} · ${K.hrs(len(w))}`;
  return `<div class="tl-bar on${cf ? ' cf' : ''}" data-pbar="${id}|${d}"${compact ? ` data-x="pledit" data-arg="${id}|${d}" role="button" tabindex="0" aria-label="${t.n}, ${tm(w)}. Edit window"` : ''} style="--c:${tcol(t)};left:${ax.P(w[0])};width:${ax.W(w[0], w[1])}"><span class="rh rh-l" data-rh="l"></span><button class="tb-t" ${compact ? 'tabindex="-1"' : ''} data-x="pledit" data-arg="${id}|${d}" aria-label="${t.n}, ${tm(w)}. Edit window" data-tip="${t.n} ${tm(w)}. Drag to move, drag an edge to shorten">${cf ? sm('warning') : ''}${txt}</button><button class="tb-x" data-x="plunplan" data-arg="${id}:${d}" aria-label="Remove ${t.n} from ${K.dlabel(d, { nodow: true })}">${sm('x')}</button><span class="rh rh-r" data-rh="r"></span></div>`;
}
const ghostBar = (id, d, ax, compact) => {
  const sk = skyOf(id, d), t = K.TBY[id]; if (!sk.win) return '';
  return `<button class="tl-bar ghost" style="--c:${tcol(t)};left:${ax.P(sk.win[0])};width:${ax.W(sk.win[0], sk.win[1])}" data-x="plantoggle" data-arg="${id}:${d}" data-tip="Plan ${t.n}, ${tm(sk.win)}" aria-label="Plan ${t.n} on ${K.dlabel(d, { nodow: true })}, ${tm(sk.win)}">${compact ? `<span>${K.hrs(sk.longest)}</span>` : `${sm('plus')}${tm(sk.win)} · ${K.hrs(sk.longest)}`}</button>`;
};
/* the thin per-filter line of one Target on one night, with its overlap with the other planned Targets */
function filterTrack(id, d, f, ax) {
  const w = fwin(id, d, f), fc = `fl-${FILTERS[f] || 'l'}`;
  const o = w ? overlapsFor(id, d, w) : [];
  return `<span class="${fc}" style="display:contents" data-tip="${esc(flTip(id, d, f))}">${w ? `<i class="fb" style="left:${ax.P(w[0])};width:${ax.W(w[0], w[1])}"></i>` : ''}${ovlBands(o, ax)}</span>`;
}

/* ---------- controls: Targets, then the labelled top bar ---------- */
function controls(P, v) {
  S.pl.ids.forEach((id) => { if (!TARGETS[id]) { const t = K.TBY[id]; TARGETS[id] = { id, name: t.n, long: t.long }; } });
  tsSet(P, 'pl', [...S.pl.ids]);
  return `<div class="plctl"><div class="p9-row"><span class="seg-lbl">Targets</span><div style="min-width:300px;flex:1;max-width:560px">${targetSelect(P, 'pl', { multi: true, label: 'Add targets', placeholder: 'Add targets', inProject: Object.keys(S.projects) })}</div>${S.pl.ids.size ? `<button class="btn btn-quiet btn-sm" data-x="plclear">Clear</button>` : ''}</div>
  <div class="p9-tb">${rangeNav(v)}<span class="grow3"></span></div>${topBar()}</div>`;
}
tsOn('pl', (P, ids) => { S.pl.ids = new Set(ids.filter((i) => K.TBY[i])); });
const lblRange = (a, b) => { const x = K.dparts(a), y = K.dparts(b); return `${x.d} ${x.m === y.m ? '' : K.MONTHS[x.m - 1] + ' '}– ${y.d} ${K.MONTHS[y.m - 1]} ${y.y}`; };
function rangeNav(v) {
  const prev = (a) => `<button class="btn btn-sm btn-icon" data-x="plnav" data-arg="${a}" aria-label="${a < 0 ? 'Earlier' : 'Later'}">${sm(a < 0 ? 'chevron-left' : 'chevron-right')}</button>`;
  const [y, m] = S.pl.ym.split('-').map(Number);
  let label;
  if (v === 'timeline') return `<span class="row3">${dateBar('night')}</span>`;
  if (v === 'week') label = lblRange(S.pl.from, K.addDays(S.pl.from, 6));
  else if (v === 'calendar') label = `${K.MONTHS[m - 1]} ${y}`;
  else if (v === 'quarter') label = `${K.MONTHS[m - 1]} – ${K.MONTHS[(m + 1) % 12]} ${m + 2 > 12 ? y + 1 : y}`;
  else if (v === 'year') { const e = new Date(Date.UTC(y, m - 1 + 11, 1)); label = `${K.MONTHS[m - 1]} ${y} – ${K.MONTHS[e.getUTCMonth()]} ${e.getUTCFullYear()}`; }
  else label = lblRange(S.pl.from, S.pl.to);
  return `<span class="row3">${prev(-1)}<b class="calm-t" style="min-width:130px;text-align:center">${label}</b>${prev(1)}<button class="btn btn-sm btn-quiet" data-x="plnav" data-arg="0">Today</button></span>`;
}
/* ---------- conflicts: one per line, Remove and Move for each Target ---------- */
function conflictBar() {
  const cs = conflicts();
  if (!cs.length) return `<div class="p9-cfl ok">${sm('check')}No conflicts</div>`;
  const acts = (id, d) => `<span>${tdot(K.TBY[id])}<b>${lbl(id)}</b><button class="btn btn-sm" data-x="plmoveopen" data-arg="${id}:${d}">${sm('arrow')}Move</button><button class="btn btn-sm btn-quiet" data-x="plunplan" data-arg="${id}:${d}">${sm('x')}Remove</button></span>`;
  return `<div class="p9-cfl" role="list" aria-label="Conflicts"><div class="p9-cfh">${sm('warning')}${cs.length} conflict${cs.length > 1 ? 's' : ''}</div>${cs.map((c) => `<div class="ci" role="listitem">${sm('warning')}<button class="btn btn-quiet btn-sm" data-x="plshow" data-arg="${c.d}" data-tip="Show on the timeline">${K.dlabel(c.d, { nodow: true })}</button>${c.kind === 'overlap' ? `<span>${lbl(c.a)} and ${lbl(c.b)} · ${tm(c.w)} · ${hm(c.o)} overlap</span><span class="acts">${acts(c.a, c.d)}${acts(c.b, c.d)}</span>` : `<span>${lbl(c.a)} · no usable window</span><span class="acts">${acts(c.a, c.d)}</span>`}</div>`).join('')}</div>`;
}
/* ---------- goals, per Target and per filter ---------- */
const FDEF = { L: 6, R: 2, G: 2, B: 2, Ha: 4, OIII: 4, SII: 4 };
function goals() {
  const ids = [...S.pl.ids];
  const rows = ids.map((id) => {
    const t = K.TBY[id], pj = S.projects[id] && K.PROJECT_GOALS[id], own = S.fgoal[id], g = pj || own;
    const cap = K.captured(id), pl = planHours(id);
    const head = `<div class="row3">${tdot(t)}<b>${t.n}</b><span class="grow3"></span>${pj ? `<a class="status" href="#/project/tabs" data-tip="Goals come from the Project">${sm('projects')}${esc(S.projects[id])}</a>` : own ? `<button class="btn btn-quiet btn-icon btn-sm" data-x="fgdel" data-arg="${id}" aria-label="Remove goal for ${t.n}" data-tip="Remove goal">${sm('trash')}</button>` : `<button class="btn btn-sm" data-x="fgcreate" data-arg="${id}">${sm('plus')}Create goal</button>`}</div>`;
    if (!g) return `<div class="p9-gl">${head}<div class="t-meta">${K.hrs(cap.total / 60)} captured · ${K.hrs(pl)} planned</div></div>`;
    const by = cap.by, lack = Object.fromEntries(Object.entries(g).map(([f, h]) => [f, Math.max(0, h - (by[f] || 0) / 60)])), lt = Object.values(lack).reduce((a, b) => a + b, 0) || 1;
    const chips = !pj ? `<div class="p9-chips" role="group" aria-label="Filters with a goal">${filtersOf(id).map((f) => `<button class="chip3${f in g ? ' on' : ''}" data-x="fgtoggle" data-arg="${id}:${f}" aria-pressed="${f in g}">${f}</button>`).join('')}</div>` : '';
    const fr = Object.entries(g).map(([f, h]) => {
      const c = (by[f] || 0) / 60, p = Math.min(pl * (lack[f] / lt), lack[f]), mx = Math.max(h, c + p, 0.1);
      const inp = pj ? `<span class="t-meta nowrap">${K.hrs(c)}${p > 0.05 ? ` + ${K.hrs(p)}` : ''} of ${h} h</span>` : `<span class="row3 nowrap"><span class="t-meta">${K.hrs(c)}${p > 0.05 ? ` + ${K.hrs(p)}` : ''} of</span><label class="input input-num sm3"><input type="number" min="0" data-live="1" data-xc="fgoal" data-arg="${id}:${f}" value="${h}" aria-label="Goal hours for ${f}"><span class="suffix">h</span></label></span>`;
      return `<div class="gf9">${fl(f)}<div class="gbar3" style="--c:${tcol(t)}"><i class="cap" style="width:${(c / mx) * 100}%"></i><i class="pl" style="left:${(c / mx) * 100}%;width:${(p / mx) * 100}%"></i><i class="tick" style="left:calc(${(h / mx) * 100}% - 1px)"></i></div>${inp}</div>`;
    }).join('');
    return `<div class="p9-gl">${head}${chips}${fr}</div>`;
  }).join('') || '<div class="t-3">No Targets</div>';
  const all = ids.map((id) => ({ g: (S.projects[id] && K.PROJECT_GOALS[id]) || S.fgoal[id], id })), tg = all.reduce((a, x) => a + (x.g ? Object.values(x.g).reduce((p, q) => p + q, 0) : 0), 0);
  const tc = ids.reduce((a, id) => a + K.captured(id).total / 60, 0), tp = ids.reduce((a, id) => a + planHours(id), 0);
  return `<aside class="goals3" aria-label="Goals"><div class="card3-h">${sm('activity')}<h2>Goals</h2>${help('Hours per filter. Solid green: captured. Hatched blue: planned. Vertical line: the goal for that filter. Create goal sets a goal for one Target, per filter.')}</div><div class="goals-sum">${kw([['ok', `${K.hrs(tc)} captured`], ['na', `${K.hrs(tp)} planned`], ['na', `${K.hrs(tg)} goal`]])}</div>${rows}<div class="p9-legend"><span><i class="p9-sw cap"></i>Captured</span><span><i class="p9-sw pl"></i>Planned</span><span><i class="p9-sw goal"></i>Goal</span></div></aside>`;
}

/* ---------- Day: the timeline ---------- */
function ribbon() {
  const ns = nightsIn(S.pl.from, K.addDays(S.pl.from, 29));
  return `<div class="ribbon scr3">${ns.map((d) => { const mi = K.moonInfo(d), pn = planned(d).length; return `<button class="rb${d === S.pl.night ? ' sel' : ''}${d === K.TODAY ? ' today' : ''}" data-drop="${d}" data-x="plnight" data-arg="${d}" aria-label="${K.dlabel(d, { year: true })}"><small>${K.dlabel(d).split(' ')[0]}</small><b>${K.dparts(d).d}</b>${moonSvg(mi.illum, mi.waxing)}<i class="${pn ? 'on' : ''}">${pn || ''}</i></button>`; }).join('')}</div>`;
}
function timeline() {
  const d = S.pl.night, N = K.night(d, siteN()), ad = N.dark.Astronomical, ax = axisFor([d]), { P, W } = ax, cs = conflicts();
  const grid = ax.ticks.map((h) => `<i class="tl-g" style="left:${P(h)}"></i>`).join('');
  const dk = (k, c) => (N.dark[k] ? band(c, P, W, N.dark[k][0], N.dark[k][1], ax) : '');
  const ids = [...S.pl.ids].sort((a, b) => (skyOf(a, d).win ? 0 : 1) - (skyOf(b, d).win ? 0 : 1));
  const cf = cs.filter((c) => c.d === d && c.kind === 'overlap');
  const rowsT = ids.map((id) => {
    const t = K.TBY[id], sk = skyOf(id, d), pl = isPlanned(id, d), w = winOf(id, d), c1 = pl && inConflict(cs, id, d), pf = S.pl.pf.has(id);
    const none = !sk.win;
    const shaped = pl && sk.win && w && (Math.abs(sk.win[0] - w[0]) > 0.01 || Math.abs(sk.win[1] - w[1]) > 0.01);
    const prev = S.pl.prev && S.pl.prev.id === id && S.pl.prev.to === d ? `<i class="p9-prev" style="left:${P(S.pl.prev.w[0])};width:${W(S.pl.prev.w[0], S.pl.prev.w[1])}"></i>` : '';
    const trk = `<div class="tl-track" data-cell="${id}|${d}" data-x0="${ax.x0}" data-x1="${ax.x1}">${chart(t, d, { mini: true, w: 400, h: 34, sk, crit: crit(), colour: tcol(t) })}${shaped ? `<i class="tl-ghost" style="--c:${tcol(t)};left:${P(sk.win[0])};width:${W(sk.win[0], sk.win[1])}"></i>` : ''}${pl ? planBar(id, d, ax, false, c1) : ghostBar(id, d, ax, false)}${pl ? ovlBands(overlapsFor(id, d, w), ax) : ''}${prev}${none ? `<span class="p9-reason">${sm('ban')}${whyNone(id, d)}</span>` : ''}</div>`;
    const main = `<div class="tl-row${none ? ' p9-dim' : ''}"><div class="tl-name">${tdot(t)}<b>${t.n}</b>${c1 ? `<span class="status status-warn" data-tip="Conflict">${sm('warning')}</span>` : ''}<button class="btn btn-quiet btn-icon btn-sm p9-fb" data-x="plfilt" data-arg="${id}" aria-pressed="${pf}" aria-label="Per-filter times for ${t.n}" data-tip="Per-filter times">${sm('list-filter')}</button></div>${trk}<div class="tl-end t-meta" data-tip="${esc(K.moonTip(sk.N, sk.sep))}">${sk.win ? `Moon ${Math.round(sk.sep)}° · peak ${Math.round(sk.peak)}°` : ''}</div></div>`;
    const lines = pf ? filtersOf(id).map((f) => { const fw = fwin(id, d, f); return `<div class="p9-fl"><div class="tl-name">${fl(f)}</div><div class="tl-track" style="--c:${tcol(t)}" data-x0="${ax.x0}" data-x1="${ax.x1}">${grid}${filterTrack(id, d, f, ax)}</div><div class="tl-end t-meta">${fw ? `${tm(fw)} · ${K.hrs(len(fw))}` : 'no time'}</div></div>`; }).join('') : '';
    return main + lines;
  }).join('') || emptyState('targets', 'No Targets', '');
  const mu = N.moonUp.map(([a, b]) => band('tl-moon', P, W, a, b, ax)).join('');
  const cfrow = cf.length ? `<div class="tl-row p9-cfrow"><div class="tl-name">${sm('warning')}<b>Conflicts</b></div><div class="tl-track sky">${cf.map((c) => `<i class="p9-ovl" style="left:${P(c.w[0])};width:${W(c.w[0], c.w[1])}" data-tip="${lbl(c.a)} and ${lbl(c.b)} overlap ${hm(c.o)}"></i>`).join('')}${grid}</div><div class="tl-end t-meta">${cf.map((c) => hm(c.o)).join(', ')}</div></div>` : '';
  return `${ribbon()}<div class="tl3"><div class="tl-head"><span class="t-meta">${moonSvg(N.illum, N.waxing)} Moon ${Math.round(N.illum * 100)} % · dark ${ad ? K.hhmm(ad[0]) + '–' + K.hhmm(ad[1]) : 'none'} · ${siteN().name}</span>${chartKey()}</div>
  <div class="tl-row tl-axis"><div></div><div class="tl-track ax">${grid}${ax.ticks.map((h) => `<span class="tl-t" style="left:${P(h)}">${K.hhmm(h)}</span>`).join('')}</div><div></div></div>
  <div class="tl-row"><div class="tl-name">${sm('sun')}<b>Sky</b></div><div class="tl-track sky">${dk('Civil', 'tl-civ')}${dk('Nautical', 'tl-nau')}${dk('Astronomical', 'tl-ast')}${grid}</div><div class="tl-end t-meta">${ad ? K.hrs(ad[1] - ad[0]) + ' dark' : ''}</div></div>
  <div class="tl-row"><div class="tl-name">${sm('moon')}<b>Moon</b></div><div class="tl-track sky mo">${mu}${grid}</div><div class="tl-end t-meta">${N.moonUp.length ? 'up ' + N.moonUp.map(([a, b]) => K.hhmm(a) + '–' + K.hhmm(b)).join(', ') : 'down all night'}</div></div>${cfrow}${rowsT}</div>`;
}

/* ---------- Week: a line per Target, a column per night ---------- */
function week() {
  const ds = nightsIn(S.pl.from, K.addDays(S.pl.from, 6)), ax = axisFor(ds, 0), cs = conflicts();
  const ids = [...S.pl.ids], avail = ids.filter((id) => !neverIn(id, ds)), gone = ids.filter((id) => neverIn(id, ds));
  const show = S.pl.showNA ? [...avail, ...gone] : avail;
  const head = `<div class="p9-wh" style="cursor:default;border-left:0"></div>${ds.map((d) => { const mi = K.moonInfo(d), c = cs.some((x) => x.d === d); return `<button class="p9-wh${d === K.TODAY ? ' today' : ''}${c ? ' cf' : ''}" data-x="plshow" data-arg="${d}" aria-label="${K.dlabel(d, { year: true })}${c ? ', conflict' : ''}" data-drop="${d}"><small>${K.dlabel(d).split(' ')[0]}</small><b>${K.dparts(d).d}</b>${moonSvg(mi.illum, mi.waxing)}<span>${Math.round(mi.illum * 100)} %${c ? ' ' : ''}${c ? sm('warning') : ''}</span></button>`; }).join('')}`;
  const cell = (id, d, f) => {
    const sub = !!f, N = K.night(d, siteN()), ad = N.dark.Astronomical, sk = skyOf(id, d), pl = isPlanned(id, d), t = K.TBY[id], w = winOf(id, d);
    const trkIn = `${ad ? band('', ax.P, ax.W, ad[0], ad[1], ax).replace('<i class=""', '<i class="ds"') : ''}`;
    const pv = S.pl.prev && S.pl.prev.id === id && S.pl.prev.to === d;
    const drop = pv ? ' drop-on' : '';
    if (sub) { const fw = fwin(id, d, f); return `<div class="p9-wc sub${d === K.TODAY ? ' today' : ''}"><div class="p9-wt" style="--c:${tcol(t)}" data-x0="${ax.x0}" data-x1="${ax.x1}">${filterTrack(id, d, f, ax)}</div></div>`; }
    const c1 = pl && inConflict(cs, id, d), shaped = pl && sk.win && w && (Math.abs(sk.win[0] - w[0]) > 0.01 || Math.abs(sk.win[1] - w[1]) > 0.01);
    const mo = N.moonUp.map(([a, b]) => band('tl-moon', ax.P, ax.W, a, b, ax)).join('');
    return `<div class="p9-wc${d === K.TODAY ? ' today' : ''}${drop}" data-cell="${id}|${d}" data-drop="${d}"><div class="p9-wt" data-x0="${ax.x0}" data-x1="${ax.x1}" style="--c:${tcol(t)}">${trkIn}${mo}${shaped ? `<i class="tl-ghost" style="--c:${tcol(t)};left:${ax.P(sk.win[0])};width:${ax.W(sk.win[0], sk.win[1])}"></i>` : ''}${pl ? planBar(id, d, ax, true, c1) : ghostBar(id, d, ax, true)}${pl ? ovlBands(overlapsFor(id, d, w), ax) : ''}${pv ? `<i class="p9-prev" style="left:${ax.P(S.pl.prev.w[0])};width:${ax.W(S.pl.prev.w[0], S.pl.prev.w[1])}"></i>` : ''}${sk.win ? '' : `<span class="p9-nowin" data-tip="${whyNone(id, d)}">${sm('ban')}</span>`}</div></div>`;
  };
  const rows = show.map((id) => {
    const t = K.TBY[id], pf = S.pl.pf.has(id), na = gone.includes(id);
    const main = `<div class="p9-wn${na ? ' p9-na' : ''}">${tdot(t)}<b>${t.n}</b>${na ? `<span class="t-meta">${sm('ban')}Never up</span>` : ''}<button class="btn btn-quiet btn-icon btn-sm p9-fb" data-x="plfilt" data-arg="${id}" aria-pressed="${pf}" aria-label="Per-filter times for ${t.n}" data-tip="Per-filter times">${sm('list-filter')}</button></div>${ds.map((d) => cell(id, d)).join('')}`;
    const subs = pf ? filtersOf(id).map((f) => `<div class="p9-wn sub">${fl(f)}</div>${ds.map((d) => cell(id, d, f)).join('')}`).join('') : '';
    return main + subs;
  }).join('');
  const hid = gone.length ? `<div class="p9-hid"><button class="btn btn-quiet btn-sm" data-x="plna" aria-pressed="${S.pl.showNA}">${sm(S.pl.showNA ? 'chevron-up' : 'chevron-down')}${gone.length} never up this week</button></div>` : '';
  const axis = `<div class="p9-wn" style="border-top:0"></div>${ds.map(() => `<div class="p9-axis" style="grid-column:auto"><span>${K.hhmm(ax.x0).slice(0, 2)}</span><span>${K.hhmm((ax.x0 + ax.x1) / 2).slice(0, 2)}</span><span>${K.hhmm(ax.x1).slice(0, 2)}</span></div>`).join('')}`;
  return `<div class="p9-wk" role="grid" aria-label="Week plan">${head}${axis}${rows}${hid}</div><div class="p9-key" style="margin-top:6px"><span>${sm('clock')}Drag a window to move it, drag an edge to shorten it. Drop in another column for another night.</span></div>`;
}

/* ---------- Month ---------- */
function calendar() {
  const [y, m] = S.pl.ym.split('-').map(Number), first = `${y}-${String(m).padStart(2, '0')}-01`, off = K.dow(first), n = K.daysInMonth(y, m), cs = conflicts();
  let cells = '';
  for (let i = 0; i < off; i++) cells += '<div class="cc void"></div>';
  for (let d = 1; d <= n; d++) {
    const ds = `${y}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`, N = K.night(ds, siteN()), ad = N.dark.Astronomical, pn = planned(ds), cf = cs.some((c) => c.d === ds);
    const good = [...S.pl.ids].filter((id) => skyOf(id, ds).longest >= 3).length;
    cells += `<div class="cc${ds === K.TODAY ? ' today' : ''}${cf ? ' cf' : ''}" data-drop="${ds}" data-x="cellpop" data-arg="${ds}" role="button" tabindex="0"><div class="cc-t"><b>${d}</b>${moonSvg(N.illum, N.waxing)}<span class="t-meta">${ad ? K.hrs(ad[1] - ad[0]) : ''}</span>${cf ? sm('warning') : ''}</div><div class="cc-p">${pn.map((id) => `<span class="cp" draggable="true" data-drag="${id}:${ds}" data-tip="Drag to another night" style="--c:${tcol(K.TBY[id])}">${lbl(id)}</span>`).join('')}</div>${good && !pn.length ? `<div class="t-meta cc-g">${good} good</div>` : ''}</div>`;
  }
  return `<div class="calm"><div class="calgrid">${['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'].map((x) => `<div class="cal-h">${x}</div>`).join('')}${cells}</div></div>`;
}
/* ---------- 3 Months and Year: heat calendars, not the day or week layout ---------- */
const heat = (ds) => { const ids = [...S.pl.ids]; const g = ids.filter((id) => skyOf(id, ds).longest >= 3).length; return ids.length ? Math.ceil((3 * g) / ids.length) : 0; };
const heatKey = () => `<span class="p9-key"><span><i style="--g:transparent"></i>None</span><span><i style="--g:color-mix(in oklab, var(--color-text) 12%, transparent)"></i>Some</span><span><i style="--g:color-mix(in oklab, var(--color-text) 26%, transparent)"></i>Most</span><span><i style="--g:color-mix(in oklab, var(--color-text) 42%, transparent)"></i>All</span>Targets with 3 h or more${help('Shade: how many of the Targets have 3 h or more in the dark above the minimum altitude. Blue number: Targets planned that night. Red outline: conflict.')}</span>`;
const dayBtn = (ds, cs, o = {}) => { const pn = planned(ds).length, N = K.night(ds, siteN()); return `<button class="p9-d l${heat(ds)}${ds === K.TODAY ? ' today' : ''}${cs.some((c) => c.d === ds) ? ' cf' : ''}" data-x="plshow" data-arg="${ds}" aria-label="${K.dlabel(ds, { year: true })}, ${heat(ds)} of 3 shade${pn ? `, ${pn} planned` : ''}" data-tip="${K.dlabel(ds, { year: true })} · Moon ${Math.round(N.illum * 100)} %${pn ? ' · ' + pn + ' planned' : ''}">${o.num ? `<b>${K.dparts(ds).d}</b>` : ''}${o.moon ? `<span class="mo">${moonSvg(N.illum, N.waxing)}</span>` : ''}${pn ? `<span class="pn">${pn}</span>` : ''}</button>`; };
function quarter() {
  const [y, m] = S.pl.ym.split('-').map(Number), cs = conflicts();
  const months = [0, 1, 2].map((i) => { const mm = m - 1 + i, yy = y + Math.floor(mm / 12), mo = (mm % 12) + 1; return { y: yy, m: mo }; });
  return `<div class="p9-q">${months.map(({ y: yy, m: mo }) => { const first = `${yy}-${String(mo).padStart(2, '0')}-01`, off = K.dow(first), n = K.daysInMonth(yy, mo); let c = ''; for (let i = 0; i < off; i++) c += '<span class="p9-d void"></span>'; for (let d = 1; d <= n; d++) c += dayBtn(`${yy}-${String(mo).padStart(2, '0')}-${String(d).padStart(2, '0')}`, cs, { num: 1 }); return `<section class="p9-qm" aria-label="${K.MONTHS[mo - 1]} ${yy}"><h3>${K.MONTHS[mo - 1]} ${yy}</h3><div class="p9-qg">${['M', 'T', 'W', 'T', 'F', 'S', 'S'].map((x) => `<span class="h">${x}</span>`).join('')}${c}</div></section>`; }).join('')}</div><div style="margin-top:8px">${heatKey()}</div>`;
}
function year() {
  /* rolling 12 months from the shown month */
  const [y0, m0] = S.pl.ym.split('-').map(Number), cs = conflicts();
  const rows = Array.from({ length: 12 }, (_, i) => { const mm = m0 - 1 + i, y = y0 + Math.floor(mm / 12), m = (mm % 12) + 1, n = K.daysInMonth(y, m); let c = ''; for (let d = 1; d <= 31; d++) c += d <= n ? dayBtn(`${y}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`, cs) : '<span></span>'; return `<span class="m">${K.MONTHS[m - 1]}${m === 1 || i === 0 ? ` <span class="t-3">${String(y).slice(2)}</span>` : ''}</span>${c}`; }).join('');
  return `<div class="p9-yr" role="group" aria-label="12 months from ${K.MONTHS[m0 - 1]} ${y0}"><span></span>${Array.from({ length: 31 }, (_, i) => `<span class="p9-yh">${i + 1}</span>`).join('')}${rows}</div><div style="margin:8px 0 10px">${heatKey()}</div>${monthly()}`;
}
const mhOf = (id) => { const y0 = +S.pl.ym.slice(0, 4), c = crit(), st = siteN(); return [...K.monthHours(K.TBY[id], y0, st, c), ...K.monthHours(K.TBY[id], y0 + 1, st, c)]; };
function monthly() {
  const m0 = +S.pl.ym.slice(5, 7) - 1, cols = Array.from({ length: 12 }, (_, i) => m0 + i), ids = [...S.pl.ids], y0 = +S.pl.ym.slice(0, 4);
  const data = Object.fromEntries(ids.map((id) => [id, mhOf(id)]));
  const mx = Math.max(10, ...ids.flatMap((id) => cols.map((c) => data[id][c].h)));
  const plannedIn = (c) => Object.entries(S.plan).reduce((a, [d, l]) => { const p = K.dparts(d), idx = (p.y - y0) * 12 + p.m - 1; return a + (idx === c ? l.filter((i) => S.pl.ids.has(i)).reduce((s, i) => s + (winOf(i, d) ? len(winOf(i, d)) : 0), 0) : 0); }, 0);
  return `<div class="mo3 scr3"><table class="tbl dense mx3"><thead><tr><th style="width:190px">Target</th>${cols.map((c) => `<th class="num">${K.MONTHS[c % 12]}${c % 12 === 0 && c ? `<div class="t-3" style="font-weight:400">${y0 + Math.floor(c / 12)}</div>` : ""}</th>`).join('')}<th class="num">Year</th></tr></thead><tbody>${ids.map((id) => { const t = K.TBY[id], row = cols.map((c) => data[id][c].h), best = Math.max(...row), none = best <= 0; return `<tr class="${none ? 'p9-na' : ''}"><td>${tdot(t)}<b>${t.n}</b> <span class="t-3">${t.long}</span></td>${cols.map((c, i) => `<td class="num"><button class="hm${row[i] === best && best > 0 ? ' best' : ''}" style="--c:${tcol(t)};--a:${Math.round((row[i] / mx) * 100)}%" data-x="plmonth" data-arg="${y0 + Math.floor(c / 12)}-${String((c % 12) + 1).padStart(2, '0')}" data-tip="${t.n}, ${K.MONTHS[c % 12]}: ${Math.round(row[i])} h above ${TB.alt}° in the dark">${row[i] === best && best > 0 ? sm('star') : ''}${Math.round(row[i])}</button></td>`).join('')}<td class="num"><b>${Math.round(row.reduce((a, b) => a + b, 0))} h</b></td></tr>`; }).join('') || `<tr><td colspan="14" class="t-3" style="padding:16px">No Targets</td></tr>`}</tbody><tfoot><tr><td class="t-3">Planned</td>${cols.map((c) => `<td class="num t-meta">${plannedIn(c) ? K.hrs(plannedIn(c)) : ''}</td>`).join('')}<td class="num t-meta"><b>${K.hrs(ids.reduce((a, id) => a + planHours(id), 0))}</b></td></tr></tfoot></table></div>`;
}
function list() {
  const p = S.pl, ns = nightsIn(p.from, p.to), cs = conflicts();
  let rs = [];
  ns.forEach((d) => [...p.ids].forEach((id) => { const sk = skyOf(id, d), pl = isPlanned(id, d); rs.push({ d, id, sk, pl, cf: pl && inConflict(cs, id, d), ok: sk.longest >= 3 }); }));
  const all = rs.length;
  rs = rs.filter((r) => (p.mode === 'planned' ? r.pl : p.mode === 'good' ? r.ok : true) && (!p.q || (K.TBY[r.id].n + K.TBY[r.id].long).toLowerCase().includes(p.q.toLowerCase())));
  return `<div class="row3 wrap3" style="margin-bottom:8px">${seg([['planned', 'Planned'], ['good', 'Good nights'], ['all', 'All nights']], p.mode, 'plmode')}<label class="input search">${sm('search')}<input data-live="1" data-xc="plq" value="${esc(p.q)}" placeholder="Filter Targets" aria-label="Filter Targets"></label><span class="t-meta">${rs.length} of ${all}${rs.length > 300 ? ' · first 300' : ''}</span></div>
  <div class="table-wrap scr3"><table class="tbl dense"><thead><tr><th style="width:130px">Night</th><th style="width:90px">Moon</th><th style="width:190px">Target</th><th style="width:130px">Window</th><th class="num" style="width:70px">Hours</th><th class="num" style="width:90px">Moon sep.</th><th style="width:130px">Status</th><th style="width:100px"></th></tr></thead><tbody>${rs.slice(0, 300).map((r) => { const t = K.TBY[r.id], N = r.sk.N; return `<tr class="${r.pl ? 'is-selected' : ''}${r.sk.win ? '' : ' p9-na'}"><td>${K.dlabel(r.d, { year: false })}</td><td>${moonSvg(N.illum, N.waxing)} <span class="t-3">${Math.round(N.illum * 100)} %</span></td><td>${tdot(t)}<b>${t.n}</b></td><td>${r.sk.win ? tm(r.sk.win) : '<span class="t-3">none</span>'}</td><td class="num">${K.hrs(r.sk.longest)}</td><td class="num">${Math.round(r.sk.sep)}°</td><td>${r.cf ? `<span class="status status-warn">${sm('warning')}Conflict</span>` : r.pl ? `<span class="status">${sm('calendar')}Planned</span>` : r.ok ? `<span class="status status-quiet">${sm('check')}Good</span>` : '<span class="status status-quiet">Poor</span>'}</td><td>${r.sk.win || r.pl ? `<button class="btn btn-sm${r.pl ? '' : ' btn-quiet'}" data-x="plantoggle" data-arg="${r.id}:${r.d}">${r.pl ? 'Unplan' : 'Plan'}</button>` : ''}</td></tr>`; }).join('') || '<tr><td colspan="8" class="t-3" style="padding:16px">Nothing to show</td></tr>'}</tbody></table></div>`;
}
const VIEWS = [['timeline', 'Day', 'clock'], ['week', 'Week', 'layout-grid'], ['calendar', 'Month', 'calendar'], ['quarter', '3 Months', 'calendar'], ['year', 'Year', 'calendar'], ['list', 'List', 'list']];
VIEW.planner = (P, v) => {
  if (v === 'monthly') v = 'year';
  const view = { timeline, week, calendar, quarter, year, list }[v]();
  const sw = `<span class="seg seg-sm" role="group" aria-label="Layout">${VIEWS.map(([k, l, i]) => `<button data-x="plview" data-arg="${k}" aria-pressed="${v === k}">${sm(i)}${l}</button>`).join('')}</span><a class="btn btn-sm btn-quiet" href="#/planner/best">${sm('telescope')}Best nights</a>`;
  const body = `<div class="pl3 p9">${controls(P, v)}${conflictBar()}<div class="pl-main"><div class="pl-view scr3">${view}</div>${goals()}</div></div>`;
  return shell3(P, 'planner', 'Planner', sw, body);
};

/* ---------- handlers ---------- */
const curView = () => { const v = location.hash.split('/')[2]?.split('+')[0]; return v === 'monthly' ? 'year' : VIEWS.some((x) => x[0] === v) ? v : 'timeline'; };
H.pview = H.plview = (k) => {
  if (k === 'week') { S.pl.to = K.addDays(S.pl.from, 6); } else if (k === 'timeline' || k === 'list') { S.pl.to = K.addDays(S.pl.from, 29); }
  location.hash = '#/planner/' + k;
};
H.plclear = () => { S.pl.ids.clear(); };
H.plnav = (a) => {
  const v = curView(), n = +a;
  if (n === 0) { S.pl.from = K.TODAY; S.pl.night = K.TODAY; S.pl.ym = K.TODAY.slice(0, 7); S.pl.to = K.addDays(K.TODAY, 29); return; }
  const mv = (k) => { const [y, m] = S.pl.ym.split('-').map(Number); S.pl.ym = new Date(Date.UTC(y, m - 1 + n * k, 1)).toISOString().slice(0, 7); };
  if (v === 'week') { S.pl.from = K.addDays(S.pl.from, 7 * n); S.pl.night = S.pl.from; S.pl.ym = S.pl.from.slice(0, 7); } else if (v === 'calendar') mv(1); else if (v === 'quarter') mv(3); else if (v === 'year') mv(12);
  else { const k = nightsIn(S.pl.from, S.pl.to).length * n; S.pl.from = K.addDays(S.pl.from, k); S.pl.to = K.addDays(S.pl.to, k); S.pl.night = S.pl.from; S.pl.ym = S.pl.from.slice(0, 7); }
};
H.plshow = (d) => { S.pl.night = d; if (d < S.pl.from || d > K.addDays(S.pl.from, 29)) { S.pl.from = d; S.pl.to = K.addDays(d, 29); } location.hash = '#/planner/timeline'; };
H.plnight = (d) => { S.pl.night = d; };
H.plym = (a) => { const [y, m] = S.pl.ym.split('-').map(Number); S.pl.ym = new Date(Date.UTC(y, m - 1 + +a, 1)).toISOString().slice(0, 7); };
H.plmonth = (ym) => { S.pl.ym = ym; location.hash = '#/planner/calendar'; };
H.plmode = (m) => { S.pl.mode = m; };
H.plfilt = (id) => { S.pl.pf.has(id) ? S.pl.pf.delete(id) : S.pl.pf.add(id); };
H.plna = () => { S.pl.showNA = !S.pl.showNA; };
H.plantoggle = (a) => { const [id, d] = a.split(':'); isPlanned(id, d) ? unplan(id, d) : addPlan(id, d); };
H.pldrop = (a) => { const [from, to] = a.split('>'), [id, d] = from.split(':'); if (d === to) return; if (isPlanned(id, to)) { toast(`${lbl(id)} is already planned on ${K.dlabel(to, { nodow: true })}`); return; } unplan(id, d); addPlan(id, to); toast(`${lbl(id)} moved to ${K.dlabel(to, { nodow: true })}`); };
H.plunplan = (a) => { const [id, d] = a.split(':'); unplan(id, d); S.pop = null; };
HC.plq = (v) => { S.pl.q = v; };

/* goals */
H.fgcreate = (id) => { S.fgoal[id] = Object.fromEntries(filtersOf(id).map((f) => [f, FDEF[f] || 2])); };
H.fgdel = (id) => { delete S.fgoal[id]; };
H.fgtoggle = (a) => { const [id, f] = a.split(':'), g = S.fgoal[id]; if (!g) return; if (f in g) { if (Object.keys(g).length > 1) delete g[f]; } else g[f] = FDEF[f] || 2; };
HC.fgoal = (v, el, a) => { const [id, f] = a.split(':'); if (S.fgoal[id]) S.fgoal[id][f] = Math.max(0, +v || 0); };

H.cellpop = (d, el) => openPop('cellpop', el, { d, anchor: d, keep: false }, 260);
POP.cellpop = (p) => { const ids = [...S.pl.ids]; return `<div class="addtg"><div class="menu-label">${K.dlabel(p.d, { year: true })} · Moon ${Math.round(K.night(p.d, siteN()).illum * 100)} %</div>${ids.map((id) => { const sk = skyOf(id, p.d), t = K.TBY[id]; return `<label class="check row3 ar"><input type="checkbox" data-xc="celltg" data-arg="${id}:${p.d}" ${isPlanned(id, p.d) ? 'checked' : ''}><span>${tdot(t)}${t.n}</span><span class="t-meta">${sk.win ? tm(sk.win) + ' · ' + K.hrs(sk.longest) : 'no window'}</span></label>`; }).join('') || '<div class="t-3">No Targets</div>'}</div>`; };
HC.celltg = (v, el, a) => { const [id, d] = a.split(':'); v ? addPlan(id, d) : unplan(id, d); };

/* edit a planned window: start and end */
H.pledit = (a, el) => { const [id, d] = a.split('|'); openPop('pledit', el, { id, d, anchor: a }, 250); };
POP.pledit = (p) => { const w = winOf(p.id, p.d) || [0, 0], t = K.TBY[p.id], tf = (h) => K.hhmm(h); return `<div class="p9-pe"><div class="menu-label">${tdot(t)}${t.n} · ${K.dlabel(p.d, { nodow: true })}</div><div class="row3"><label class="tb"><span class="t-meta">Start</span><input class="input" type="time" step="900" data-xc="plws" data-arg="${p.id}|${p.d}" value="${tf(w[0])}" aria-label="Start"></label><label class="tb"><span class="t-meta">End</span><input class="input" type="time" step="900" data-xc="plwe" data-arg="${p.id}|${p.d}" value="${tf(w[1])}" aria-label="End"></label><span class="t-meta">${K.hrs(len(w))}</span></div><div class="row3"><button class="btn btn-sm" data-x="plwreset" data-arg="${p.id}|${p.d}">Best window</button><button class="btn btn-sm" data-x="plmoveopen" data-arg="${p.id}:${p.d}">${sm('arrow')}Move</button><button class="btn btn-sm btn-quiet" data-x="plunplan" data-arg="${p.id}:${p.d}">${sm('x')}Remove</button></div></div>`; };
const setWin = (a, i, v) => { const [id, d] = a.split('|'), w = [...(winOf(id, d) || [0, 0])], dk = darkOf(d); w[i] = Math.max(dk[0], Math.min(dk[1], K.parseHM(v))); if (w[1] - w[0] < 0.25) { toast('At least 15 min'); return; } S.pw[pk(id, d)] = w; };
HC.plws = (v, el, a) => setWin(a, 0, v);
HC.plwe = (v, el, a) => setWin(a, 1, v);
H.plwreset = (a) => { const [id, d] = a.split('|'); delete S.pw[pk(id, d)]; };

/* Move: pick the night and the start time, with a preview of that night */
H.plmoveopen = (a) => {
  const [id, d] = a.split(':'), w = winOf(id, d) || [20, 23], to = nextFree(id, d) || K.addDays(d, 1), sk = skyOf(id, to);
  S.pop = null; S.dlg = { kind: 'plmove', id, from: d, to, len: len(w), start: sk.win ? Math.max(sk.win[0], Math.min(w[0], sk.win[1] - len(w))) : darkOf(to)[0] };
};
const fitStart = (dlg) => { const dk = darkOf(dlg.to), sk = skyOf(dlg.id, dlg.to); const lo = sk.win ? sk.win[0] : dk[0], hi = sk.win ? sk.win[1] : dk[1]; dlg.start = Math.max(dk[0], Math.min(dlg.start, dk[1] - dlg.len)); if (sk.win && (dlg.start < lo || dlg.start + dlg.len > hi)) dlg.start = Math.max(lo, Math.min(dlg.start, hi - dlg.len)); };
H.plmvnight = (d) => { S.dlg.to = d; const sk = skyOf(S.dlg.id, d); if (sk.win) S.dlg.start = sk.win[0]; fitStart(S.dlg); };
HC.plmvdate = (v) => { if (v && v >= K.TODAY) H.plmvnight(v); };
HC.plmvstart = (v) => { S.dlg.start = K.parseHM(v); fitStart(S.dlg); };
H.plmvbest = () => { const sk = skyOf(S.dlg.id, S.dlg.to); if (sk.win) S.dlg.start = sk.win[0]; fitStart(S.dlg); };
H.plmvok = () => {
  const d = S.dlg; if (isPlanned(d.id, d.to) && d.to !== d.from) { toast(`${lbl(d.id)} is already planned that night`); return; }
  unplan(d.id, d.from); addPlan(d.id, d.to, [d.start, d.start + d.len]); S.dlg = null; toast(`${lbl(d.id)} moved to ${K.dlabel(d.to, { nodow: true })}, ${K.hhmm(d.start)}`);
};
DLG.plmove = (d) => {
  const t = K.TBY[d.id], mine = [d.start, d.start + d.len], ax = axisFor([d.to]), N = K.night(d.to, siteN()), ad = N.dark.Astronomical;
  const others = planned(d.to).filter((o) => o !== d.id), ov = others.map((o) => ({ o, x: ovl(mine, winOf(o, d.to)) })).filter((x) => x.x && len(x.x) >= 0.05);
  const cands = []; for (let i = -3; i <= 14; i++) { const n = K.addDays(d.from, i); if (n >= K.TODAY && n !== d.from) cands.push(n); }
  const st = (n) => { const sk = skyOf(d.id, n), cf = planned(n).filter((o) => o !== d.id && ovl(sk.win, winOf(o, n)) && len(ovl(sk.win, winOf(o, n))) >= 0.5); return { sk, cf, dis: !sk.win, here: isPlanned(d.id, n) }; };
  const grid = ax.ticks.map((h) => `<i class="tl-g" style="left:${ax.P(h)}"></i>`).join('');
  const pv = `<div class="p9-pv"><div class="tl-track" style="--c:${tcol(t)}" aria-label="Preview of ${K.dlabel(d.to, { nodow: true })}">${ad ? band('tl-ast', ax.P, ax.W, ad[0], ad[1], ax) : ''}${N.moonUp.map(([a, b]) => band('tl-moon', ax.P, ax.W, a, b, ax)).join('')}${grid}${others.map((o) => { const w = winOf(o, d.to); return w ? `<i class="pb" style="left:${ax.P(w[0])};width:${ax.W(w[0], w[1])}" data-tip="${lbl(o)} ${tm(w)}"></i>` : ''; }).join('')}<i class="pb mv" style="left:${ax.P(mine[0])};width:${ax.W(mine[0], mine[1])}"></i>${ov.map((x) => `<i class="p9-ovl" style="left:${ax.P(x.x[0])};width:${ax.W(x.x[0], x.x[1])}"></i>`).join('')}</div><div class="p9-axis">${ax.ticks.filter((_, i) => i % 2 === 0).map((h) => `<span>${K.hhmm(h)}</span>`).join('')}</div></div>`;
  return `<div class="scrim"><div class="dialog dialog-s" role="dialog" aria-modal="true" aria-label="Move ${t.n}" style="width:560px;max-width:96vw"><div class="dialog-head"><div class="titles"><h2>Move ${t.n}</h2><span class="t-meta">from ${K.dlabel(d.from, { nodow: true })}, ${K.hrs(d.len)}</span></div><button class="btn btn-quiet btn-icon btn-sm" data-x="dlgx" aria-label="Close">${sm('x')}</button></div>
  <div class="dialog-body p9-mv"><div class="field"><span class="field-label">Night</span><div class="p9-nights" role="radiogroup" aria-label="Night">${cands.map((n) => { const s = st(n), mi = K.moonInfo(n); return `<button role="radio" aria-checked="${d.to === n}" ${s.dis || s.here ? 'disabled' : ''} data-x="plmvnight" data-arg="${n}"><span>${K.dlabel(n, { nodow: false })}</span><span>${moonSvg(mi.illum, mi.waxing)} ${Math.round(mi.illum * 100)} %</span><span>${s.sk.win ? tm(s.sk.win) + ' · ' + K.hrs(s.sk.longest) : whyNone(d.id, n)}</span><span class="status ${s.cf.length ? 'status-warn' : 'status-quiet'}">${s.here ? 'Planned' : s.dis ? '' : s.cf.length ? sm('warning') + lbl(s.cf[0]) : sm('check') + 'Free'}</span></button>`; }).join('')}</div></div>
  <div class="row3"><label class="tb"><span class="t-meta">Date</span><input class="input" type="date" min="${K.TODAY}" data-xc="plmvdate" value="${d.to}" aria-label="Date"></label><label class="tb"><span class="t-meta">Start</span><input class="input" type="time" step="900" data-xc="plmvstart" value="${K.hhmm(d.start)}" aria-label="Start"></label><span class="t-meta">to ${K.hhmm(d.start + d.len)} · ${K.hrs(d.len)}</span><button class="btn btn-sm" data-x="plmvbest">Best window</button></div>
  <div class="field"><span class="field-label">Preview · ${K.dlabel(d.to, { nodow: false })}</span>${pv}<div class="t-meta" style="margin-top:4px">${ov.length ? `<span class="status status-warn">${sm('warning')}Overlaps ${ov.map((x) => lbl(x.o) + ' ' + hm(len(x.x))).join(', ')}</span>` : `<span class="status status-quiet">${sm('check')}No conflict</span>`}</div></div></div>
  <div class="dialog-foot"><button class="btn" data-x="dlgx">Cancel</button><button class="btn btn-primary" data-x="plmvok">Move to ${K.dlabel(d.to, { nodow: true })}, ${K.hhmm(d.start)}</button></div></div></div>`;
};

/* ---------- drag a planned window: move in time, shorten from an edge, or drop in another night (week) ---------- */
let drag = null;
const snap = (h) => Math.round(h * 4) / 4;
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const trkOf = (cell) => (cell.matches('[data-x0]') ? cell : cell.querySelector('[data-x0]'));
document.addEventListener('pointerdown', (e) => {
  const bar = e.target.closest?.('[data-pbar]'); if (!bar || e.target.closest('.tb-x') || e.button) return;
  const [id, d] = bar.dataset.pbar.split('|'), cell = bar.closest('[data-cell]'), trk = trkOf(cell), r = trk.getBoundingClientRect(), x0 = +trk.dataset.x0, x1 = +trk.dataset.x1, w0 = winOf(id, d), rh = e.target.closest('[data-rh]');
  drag = { id, d, mode: rh ? rh.dataset.rh : 'm', sx: e.clientX, w0: [...w0], grab: x0 + ((e.clientX - r.left) / r.width) * (x1 - x0) - w0[0], moved: false, to: d, nw: null };
  e.preventDefault();
});
document.addEventListener('pointermove', (e) => {
  if (!drag) return;
  if (!drag.moved && Math.abs(e.clientX - drag.sx) < 4) return;
  drag.moved = true;
  const home = document.querySelector(`[data-cell="${drag.id}|${drag.d}"]`); if (!home) return;
  let cell = home, toD = drag.d;
  if (drag.mode === 'm') { const el = document.elementsFromPoint(e.clientX, e.clientY).map((x) => x.closest('[data-cell]')).find(Boolean); if (el && el.dataset.cell.split('|')[0] === drag.id) { cell = el; toD = el.dataset.cell.split('|')[1]; } }
  const trk = trkOf(cell), r = trk.getBoundingClientRect(), x0 = +trk.dataset.x0, x1 = +trk.dataset.x1, t = x0 + ((e.clientX - r.left) / r.width) * (x1 - x0), dk = darkOf(toD), [a, b] = drag.w0, ln = b - a;
  let nw;
  if (drag.mode === 'm') { const s = clamp(snap(t - drag.grab), dk[0], Math.max(dk[0], dk[1] - ln)); nw = [s, s + ln]; } else if (drag.mode === 'l') nw = [clamp(snap(t), dk[0], b - 0.25), b]; else nw = [a, clamp(snap(t), a + 0.25, dk[1])];
  drag.to = toD; drag.nw = nw; 
  if (toD === drag.d) { S.pw[pk(drag.id, drag.d)] = nw; S.pl.prev = null; } else { S.pl.prev = { id: drag.id, to: toD, w: nw }; }
  repaintAll();
});
let eatClick = false;
document.addEventListener('click', (e) => { if (eatClick) { eatClick = false; e.stopImmediatePropagation(); e.preventDefault(); } }, true);
const endDrag = () => {
  if (!drag) return; const dr = drag; drag = null; S.pl.prev = null; if (dr.moved) { eatClick = true; setTimeout(() => { eatClick = false; }, 0); }
  if (dr.moved && dr.to !== dr.d && dr.nw) {
    if (isPlanned(dr.id, dr.to)) toast(`${lbl(dr.id)} is already planned on ${K.dlabel(dr.to, { nodow: true })}`);
    else { S.pw[pk(dr.id, dr.d)] = dr.w0; unplan(dr.id, dr.d); addPlan(dr.id, dr.to, dr.nw); toast(`${lbl(dr.id)} moved to ${K.dlabel(dr.to, { nodow: true })}, ${K.hhmm(dr.nw[0])}`); }
  }
  if (dr.moved) repaintAll();
};
document.addEventListener('pointerup', endDrag);
document.addEventListener('pointercancel', endDrag);
