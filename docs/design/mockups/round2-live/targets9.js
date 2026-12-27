/* Iteration 9D1: Targets (catalogue, From a Project) and Best nights (was Simulator, now under the Planner).
   Loaded after targets3.js and planner3.js: it replaces VIEW.targets and wraps VIEW.planner for the 'best' view.
   Imaging-time model (see the report): per filter, the minutes a night allows under that filter's own Moon curve (sky3.js CURVE);
   the total is the union of those minutes, divided between the filters so that no minute is counted twice. */
import { S, H, HC, VIEW, POP, DLG, K, sm, esc, fl, ball, btn, kw, shell3, chart, chartKey, dateBar, fav, chip, help, openPop, newProject, toast, tdot, tcol, moonSvg, moonOf, emptyState, ESC } from './core3.js';
import { addPlan } from './planner3.js';
import { TB, TBP, topBar, crit, bandCrit, sig } from './shared-topbar.js';
import { filterBar, fbMatch, fbClear, fbOn, fbTokens, fbText } from './shared-filter.js';
import { targetSelect, tsGet, tsSet, tsOn } from './shared-target.js';
import { ensureTarget } from './screens3a.js';

const STEP = 1 / 6;
const siteOf = () => K.SITES.find((s) => s.id === S.siteId) || K.SITES[0];
const scopeOf = (v) => (v === 'project' ? 'prj' : 'lib');
const tbOf = (s) => (s === 'prj' ? TBP : TB);
const NOWH = () => (S.hour == null ? K.nowHour(siteOf()) : S.hour);
const NOWL = () => `${K.hhmm(NOWH())}${S.hour == null && S.date === K.TODAY ? ' now' : ''}`;
const timeBar = () => `<span class="timebar"><label class="input input-time" data-tip="Time of day for the altitude column"><input type="time" step="600" data-xc="tgtime" value="${K.hhmm(NOWH())}" aria-label="Time"></label>${S.hour == null ? '' : `<button class="btn btn-sm btn-quiet" data-x="tgnow">Now</button>`}</span>`;
const inPlan = (id, d) => (S.plan[d] || []).includes(id);
const planBtn = (id, d, k = 'btn-sm') => (inPlan(id, d)
  ? `<a class="btn ${k}" href="#/planner/timeline" data-x="plnfor" data-arg="${id}" data-tip="Already planned for ${K.dlabel(d, { nodow: true })}">${sm('check')}View plan</a>`
  : `<button class="btn ${k}" data-x="plantg" data-arg="${id}">${sm('calendar')}Add to plan</button>`);

/* ---------- the per-filter night model ---------- */
const memo = new Map();
function maskOf(sk, c, f) {
  const N = sk.N, dk = N.dark[c.dark] || N.dark.Astronomical, need = K.minSep(N, f), m = new Array(N.ts.length).fill(false);
  for (let i = 0; i < m.length; i++) m[i] = !!dk && N.ts[i] >= dk[0] && N.ts[i] <= dk[1] && sk.a[i] >= c.alt && (!c.moonless || N.moonA[i] < 0 || sk.sep >= need);
  const minN = Math.ceil(c.min / 10); /* runs shorter than the minimum time do not count (planning criteria) */
  for (let i = 0; i < m.length;) { if (!m[i]) { i++; continue; } let j = i; while (j < m.length && m[j]) j++; if (j - i < minN) for (let k = i; k < j; k++) m[k] = false; i = j; }
  return m;
}
const spanOf = (N, m) => { const a = m.indexOf(true); if (a < 0) return null; return [N.ts[a], N.ts[m.lastIndexOf(true)]]; };
/* One Target on one night: all seven filters, then the selected ones summed up. */
export function an(t, date, scope = 'lib') {
  const key = [t.id, date, sig(scope), [...tbOf(scope).filters].join()].join('#');
  if (memo.has(key)) return memo.get(key);
  const site = siteOf(), c = crit(scope), base = K.sky(t, date, site, c), N = base.N;
  const per = K.BANDS.map((f) => {
    const sk = K.sky(t, date, site, { ...c, band: f }), m = maskOf(sk, c, f), need = K.minSep(N, f), n = m.filter(Boolean).length;
    return { f, need, sep: sk.sep, mask: m, hours: n * STEP, win: spanOf(N, m), ok: n > 0, sel: tbOf(scope).filters.has(f), moonDown: !c.moonless ? null : null };
  });
  const sel = per.filter((p) => p.sel), U = N.ts.map((_, i) => sel.some((p) => p.mask[i])), uh = U.filter(Boolean).length * STEP;
  const darkSpan = N.dark[c.dark] || N.dark.Astronomical, dark = darkSpan ? darkSpan[1] - darkSpan[0] : 0;
  const moonFreeH = darkSpan ? N.ts.filter((h, i) => h >= darkSpan[0] && h <= darkSpan[1] && N.moonA[i] < 0).length * STEP : 0;
  const r = { t, date, c, sk: base, N, per, sel, U, uhours: uh, uwin: spanOf(N, U), dark, moonFreeH, good: uh * 60 >= c.min && uh > 0 };
  memo.set(key, r); return r;
}
/* Optimal division of one night between filters (and Targets): every feasible minute is used once. Items = {tid, f, mask}.
   Stays on the same Target, then the same filter, while it is under its share; otherwise takes the largest deficit. */
export function schedule(items, N) {
  const tids = [...new Set(items.map((x) => x.tid))], feas = (x) => x.mask.filter(Boolean).length;
  const U = N.ts.map((_, i) => items.some((x) => x.mask[i])), total = U.filter(Boolean).length;
  const tshare = Object.fromEntries(tids.map((t) => [t, total / tids.length]));
  const fcount = Object.fromEntries(tids.map((t) => [t, items.filter((x) => x.tid === t && feas(x) > 0).length || 1]));
  const got = {}, gotT = Object.fromEntries(tids.map((t) => [t, 0])); items.forEach((x) => { got[x.tid + '|' + x.f] = 0; });
  const slots = []; let cur = null, run = 0; const BLOCK = 6; /* shortcut: at least one hour on a filter before switching, to keep filter changes few */
  const deficit = (x) => (tshare[x.tid] - gotT[x.tid]) * 1000 + (tshare[x.tid] / fcount[x.tid] - got[x.tid + '|' + x.f]);
  for (let i = 0; i < N.ts.length; i++) {
    const cand = items.filter((x) => x.mask[i]);
    if (!cand.length) { slots.push(null); cur = null; run = 0; continue; }
    if (!(cur && cur.mask[i] && (run < BLOCK || (gotT[cur.tid] < tshare[cur.tid] && got[cur.tid + '|' + cur.f] < tshare[cur.tid] / fcount[cur.tid])))) {
      const nxt = cand.slice().sort((a, b) => deficit(b) - deficit(a))[0]; if (nxt !== cur) run = 0; cur = nxt;
    }
    run++; slots.push(cur); gotT[cur.tid]++; got[cur.tid + '|' + cur.f]++;
  }
  const segs = []; slots.forEach((x, i) => { const k = x ? x.tid + '|' + x.f : ''; const last = segs[segs.length - 1]; if (x && last && last.k === k && last.b === i) last.b = i + 1; else if (x) segs.push({ k, tid: x.tid, f: x.f, a: i, b: i + 1 }); });
  return { slots, segs: segs.map((s) => ({ ...s, h0: N.ts[s.a], h1: N.ts[s.b - 1] + STEP, h: (s.b - s.a) * STEP })), got: Object.fromEntries(Object.entries(got).map(([k, v]) => [k, v * STEP])), gotT: Object.fromEntries(Object.entries(gotT).map(([k, v]) => [k, v * STEP])), total: total * STEP };
}
const itemsOf = (a) => a.sel.map((p) => ({ tid: a.t.id, f: p.f, mask: p.mask }));
const hh = (w) => (w ? `${K.hhmm(w[0])}–${K.hhmm(w[1])}` : '–');
const h1 = (h) => (h <= 0 ? '0 h' : K.hrs(h));

/* Labelled rows: filter, what its Moon curve needs, how far the Moon is, window, max time. Used in hover cards and the sheet. */
function winTable(a, o = {}) {
  const rows = (o.all ? a.per : a.sel), sc = schedule(itemsOf(a), a.N);
  const body = rows.map((p) => `<tr class="${p.ok ? '' : 'no'}"><td>${fl(p.f)}</td><td class="num">${p.need}°</td><td class="num ${p.sep < p.need ? 'badm' : 'okm'}">${Math.round(p.sep)}°</td><td>${hh(p.win)}</td><td class="num">${p.ok ? `<b>${h1(p.hours)}</b>` : '–'}</td>${o.split ? `<td class="num">${p.sel && p.ok ? h1(sc.got[a.t.id + '|' + p.f] || 0) : '–'}</td>` : ''}</tr>`).join('');
  return `<table class="wt9"><thead><tr><th>Filter</th><th class="num">Moon needs</th><th class="num">Moon away</th><th>Window</th><th class="num">Max</th>${o.split ? '<th class="num">Share</th>' : ''}</tr></thead><tbody>${body}</tbody><tfoot><tr><td>Total</td><td colspan="${o.split ? 3 : 2}" class="t-3">${a.uwin ? hh(a.uwin) : ''}</td><td class="num"></td><td class="num">${h1(a.uhours)}</td></tr></tfoot></table>`;
}
const hv = (inner, cls = '') => `<span class="hv9 ${cls}" tabindex="0" data-hv>${inner}`;
const tpl = (html) => `<template class="hvt">${html}</template>`;
const dayRows = (a) => `<div class="rd"><b>${esc(a.t.n)}</b><span class="t-3">${K.dlabel(a.date)} · Moon ${Math.round(a.N.illum * 100)} % · ${K.moonAge(a.N).toFixed(1)} d from full</span></div>`;
const imgChips = (a) => `<span class="ib9">${a.sel.filter((p) => p.ok).map((p) => `<span class="sb">${ball(p.f)}${K.hrs(p.hours)}</span>`).join('')}</span>`;

/* ---------- Targets ---------- */
const TYPES = [...new Set(K.TG.map((t) => t.type))], CONS = [...new Set(K.TG.map((t) => t.con))].sort();
S.tg = { search: '', bands: new Set(), f: {}, sel: null, hideMiss: true };
const spec = () => ({
  placeholder: 'Search or filter Targets',
  text: (r) => r.t.n + ' ' + r.t.long + ' ' + r.t.con + ' ' + r.t.type,
  fields: {
    type: { label: 'Type', ops: ['is', 'is not'], vals: () => TYPES, get: (r) => r.t.type },
    con: { label: 'Constellation', ops: ['is', 'is not'], vals: () => CONS, get: (r) => r.t.con },
    mag: { label: 'Magnitude', ops: ['at most', 'at least'], num: true, get: (r) => r.t.mag },
    size: { label: 'Size ′', ops: ['at least', 'at most'], num: true, get: (r) => r.t.size },
    alt: { label: 'Altitude now', ops: ['at least', 'at most'], num: true, get: (r) => Math.round(r.altNow) },
    season: { label: 'Season', ops: ['is', 'is not'], vals: () => ['Spring', 'Summer', 'Autumn', 'Winter'], get: (r) => r.season },
    filter: { label: 'Good for', ops: ['is', 'is not'], vals: () => K.BANDS, get: (r) => r.a.per.filter((p) => p.ok).map((p) => p.f) },
    project: { label: 'Project', ops: ['is', 'is not'], vals: () => ['In a project', 'No project'], get: (r) => (r.proj ? 'In a project' : 'No project') },
    data: { label: 'Data', ops: ['is', 'is not'], vals: () => ['Has data', 'No data'], get: (r) => (r.cap.total ? 'Has data' : 'No data') },
    fav: { label: 'Favourite', ops: ['is', 'is not'], vals: () => ['Yes', 'No'], get: (r) => (r.fav ? 'Yes' : 'No') },
  },
});
function rows(P, v) {
  const sc = scopeOf(v), y = K.dparts(S.date).y, sp = spec();
  return K.TG.map((t) => {
    const a = an(t, S.date, sc), op = K.opposition(t, y, siteOf());
    return { t, a, sk: a.sk, cap: K.captured(t.id), op, altNow: K.altAtHour(a.sk, NOWH()), season: K.season(op.date), proj: S.projects[t.id], fav: S.favs.has(t.id) };
  }).filter((r) => fbMatch(P, 'targets', sp, r) && !(S.tg.hideMiss && !r.a.good));
}
const goodSq = (r) => `<span class="gfs">${K.BANDS.map((b) => { const p = r.a.per.find((x) => x.f === b); return `${hv(`<span class="gf fl fl-${{ L: 'l', R: 'r', G: 'g', B: 'b', Ha: 'ha', OIII: 'oiii', SII: 'sii' }[b]}${p.ok ? '' : ' off'}">${b}</span>`)}${tpl(`<h4>${fl(b)} ${p.ok ? 'suits tonight' : 'does not suit'}</h4>${winTable({ ...r.a, per: [p], sel: [p] }, { all: true })}<div class="t-meta">Needs ${p.need}° = ${K.CURVE[b][0]}° / (1 + (${K.moonAge(r.a.N).toFixed(1)} d / ${K.CURVE[b][1]} d)²)</div>`)}</span>`; }).join('')}</span>`;

function row(r, v) {
  const t = r.t, a = r.a, sk = a.sk, sel = S.tg.sel === t.id, c = a.c, lp = a.per.find((p) => p.f === 'L') || a.per[0], moonBad = a.sel.length && a.sel.every((p) => p.sep < p.need);
  return `<tr class="${sel ? 'is-selected' : ''}" data-x="tsel" data-arg="${t.id}" aria-selected="${sel}"><td class="c-star">${fav(t.id)}</td>
  <td><div class="tn3"><a class="tlink" href="#/targets/t-${t.id}" data-tip="Open Target page"><b>${t.n}</b></a> <span class="t-3">${t.long}</span></div><div class="t-meta">${t.type} · ${t.con} · mag ${t.mag.toFixed(1)} · ${t.size}′</div></td>
  <td>${goodSq(r)}</td><td><div class="chwrap">${chh(t, S.date, chart(t, S.date, { mini: true, crit: c, sk, at: NOWH() }))}</div></td>
  <td>${hv(`${a.uwin ? `<b>${hh(a.uwin)}</b> <span class="t-3">${h1(a.uhours)}</span>` : `<span class="t-3">not above ${c.alt}°</span>`}<div class="t-meta ${moonBad ? 'warn3' : ''}">${moonBad ? sm('warning') : moonOf(S.date)}Moon ${Math.round(sk.sep)}° · ${Math.round(sk.N.illum * 100)} %</div>`, 'blk')}${tpl(`${dayRows(a)}${winTable(a, { all: true })}`)}</span></td>
  <td class="num"><b>${Math.round(r.altNow)}°</b></td>
  <td>${a.good ? hv(`<div class="im9"><b>${h1(a.uhours)}</b>${imgChips(a)}</div>`, 'blk') + tpl(`${dayRows(a)}${winTable(a, { split: true })}<div class="t-meta">Max per filter; Share = optimal division, no minute counted twice</div>`) + '</span>' : '<span class="t-3">none</span>'}</td>
  <td>${r.cap.total ? `<div class="imgd"><b>${K.fmtM(r.cap.total)}</b><span class="split3b">${Object.entries(r.cap.by).map(([f, m]) => `<span class="sb" data-tip="${f}: ${K.fmtM(m)}">${ball(f)}${m}</span>`).join('')}</span></div>` : '<span class="t-3">–</span>'}</td>
  <td><b>${K.dlabel(r.op.date, { nodow: true })}</b><div class="t-meta">${r.season} · max ${r.op.maxAlt}°</div></td>
  <td>${r.proj ? `<a class="status" href="#/project/tabs">${sm('projects')}${esc(r.proj)}</a>` : `<button class="btn btn-sm btn-quiet" data-x="np" data-arg="${t.id}">${sm('plus')}New project…</button>`}</td>
  <td class="c-more"><button class="btn btn-quiet btn-icon btn-sm" data-x="rowmenu" data-arg="${t.id}" aria-label="Row actions">${sm('more')}</button></td></tr>`;
}
/* hv() opens a hover host span (callers close it after the tpl()); the card shows the template's html. */

function sheet(r, v) {
  const t = r.t, a = r.a, sk = a.sk, site = siteOf(), c = a.c, mh = K.monthHours(t, K.dparts(S.date).y, site, c), mx = Math.max(...mh.map((m) => m.h), 1);
  const top = mh.map((m, i) => [i, m.h]).sort((x, y) => y[1] - x[1]).slice(0, 3).map((x) => x[0]).sort((x, y) => x - y);
  const hh0 = Math.floor(t.ra), mm = Math.round((t.ra - hh0) * 60), dd = Math.abs(t.dec), sc = schedule(itemsOf(a), a.N);
  return `<aside class="tg9sheet" role="region" aria-label="${esc(t.n)} details"><header><b>${t.n}</b><span class="t-3">${t.long}</span><span class="t-meta">${t.type} · ${t.con} · mag ${t.mag.toFixed(1)} · ${t.size}′ · ${String(hh0).padStart(2, '0')}h ${String(mm).padStart(2, '0')}m ${t.dec < 0 ? '−' : '+'}${Math.floor(dd)}° ${String(Math.round((dd % 1) * 60)).padStart(2, '0')}′</span><span class="grow3"></span>
  ${r.proj ? `<a class="btn btn-sm" href="#/project/tabs">${sm('projects')}${esc(r.proj)}</a>` : `<button class="btn btn-sm" data-x="np" data-arg="${t.id}">${sm('plus')}New project…</button>`}${planBtn(t.id, S.date)}<button class="btn btn-sm" data-x="simone" data-arg="${t.id}">${sm('sliders')}Simulate</button><button class="btn btn-quiet btn-icon btn-sm" data-x="tsel" data-arg="" aria-label="Close">${sm('x')}</button></header>
  <div class="sh-b"><div><div class="t-meta">${K.dlabel(S.date)} · ${site.name}</div>${chh(t, S.date, chart(t, S.date, { crit: c, sk, w: 380, h: 200, at: NOWH() }))}${chartKey()}<div class="kw" style="margin-top:6px">${kw([[a.uwin ? 'ok' : 'no', a.uwin ? `Window ${hh(a.uwin)} · ${h1(a.uhours)}` : 'No window'], ['na', `Dark ${K.hrs(a.dark)} · Moon-free ${K.hrs(a.moonFreeH)}`], ['na', `Peak ${Math.round(sk.peak)}° at ${K.hhmm(sk.peakH)}`]])}</div></div>
  <div><h3>Filters ${help('Max = minutes the night allows under that filter’s own Moon curve. Share = optimal division of the night between the filters, no minute counted twice. Total = the sum of the shares.')}</h3>${winTable(a, { all: true, split: true })}${schedBar(sc, a.N, [t])}
  <h3 style="margin-top:8px">Season</h3><div class="mbars">${mh.map((m, i) => `<span class="mb${top.includes(i) ? ' top' : ''}" data-tip="${K.MONTHS[i]}: ${Math.round(m.h)} h"><i style="height:${Math.round((m.h / mx) * 100)}%"></i><small>${K.MONTHS[i][0]}</small></span>`).join('')}</div><div class="t-meta">Opposition ${K.dlabel(r.op.date, { nodow: true })} · best ${top.map((i) => K.MONTHS[i]).join(', ')}</div></div>
  <div><h3>Captured</h3>${r.cap.total ? `<table class="tbl dense tbl-plain"><tbody>${Object.entries(r.cap.by).map(([f, m]) => `<tr><td style="width:60px">${fl(f)}</td><td class="num">${K.fmtM(m)}</td><td><span class="gbar"><i style="width:${Math.min(100, (m / r.cap.total) * 100)}%"></i></span></td></tr>`).join('')}<tr><td class="t-3">Total</td><td class="num"><b>${K.fmtM(r.cap.total)}</b></td><td class="t-meta">${r.cap.n} sessions</td></tr></tbody></table>` : '<span class="t-3">None</span>'}</div></div></aside>`;
}
/* Schedule bar: one lane in time order, coloured by Target, labelled Target · filter. */
function schedBar(sc, N, ts, o = {}) {
  const used = sc.segs; if (!used.length) return `<div class="t-meta" style="margin:6px 0">No imaging time that night</div>`;
  const a0 = Math.floor(Math.min(...used.map((s) => s.h0)) - 0.25), a1 = Math.ceil(Math.max(...used.map((s) => s.h1)) + 0.25), W = a1 - a0, X = (h) => (((h - a0) / W) * 100).toFixed(2);
  const col = (id) => tcol(K.TBY[id]);
  const bar = used.map((s) => `<i style="left:${X(s.h0)}%;width:${(((s.h1 - s.h0) / W) * 100).toFixed(2)}%;--c:${col(s.tid)}" data-hv tabindex="0">${(s.h1 - s.h0) >= 0.8 ? `${ts.length > 1 ? K.TBY[s.tid].n + ' · ' : ''}${s.f}` : ''}${tpl(`<h4>${esc(K.TBY[s.tid].n)} · ${fl(s.f)}</h4><div class="rd"><span>${K.hhmm(s.h0)}–${K.hhmm(s.h1)}</span><b>${h1(s.h)}</b></div>`)}</i>`).join('');
  const ticks = []; for (let h = Math.ceil(a0); h <= a1; h += W > 8 ? 2 : 1) ticks.push(`<span style="left:${X(h)}%">${K.hhmm(h)}</span>`);
  return `<div style="margin-top:8px"><h3>Optimal schedule${o.hint || ''}</h3><div class="sched9" role="img" aria-label="Schedule">${bar}</div><div class="sax9">${ticks.join('')}</div></div>`;
}
const chh = (t, date, svg) => `<div class="chh" data-ch="${t.id}|${date}">${svg}<i class="xh9"></i></div>`;

function catalogue(P, v) {
  const sc = scopeOf(v), rs = rows(P, v), site = siteOf(), all = K.TG.length, sel = rs.find((r) => r.t.id === S.tg.sel);
  const mi = K.moonInfo(S.date), night = K.night(S.date, site), ad = night.dark[crit(sc).dark] || night.dark.Astronomical;
  const toolbar = `<div class="fbar3">${filterBar(P, 'targets', spec(), { right: '' })}<span class="grow3"></span><span class="t-meta">${rs.length} of ${all}${S.tg.hideMiss && rs.length < all ? ` · ${all - rs.length} hidden` : ''}</span>${S.tg.hideMiss ? `<button class="btn btn-quiet btn-sm" data-x="showmiss">Show all</button>` : `<button class="btn btn-quiet btn-sm" data-x="showmiss">Hide misses</button>`}</div>`;
  const nightLine = `<div class="nightline">${moonSvg(mi.illum, mi.waxing)}<span><b>${K.dlabel(S.date)}</b> · Moon ${Math.round(mi.illum * 100)} %</span><span class="t-3">Dark ${ad ? K.hhmm(ad[0]) + '–' + K.hhmm(ad[1]) : 'none'}</span>${chartKey()}</div>`;
  const head = `<thead><tr><th style="width:34px"></th><th style="width:220px">Target</th><th style="width:175px">Good for</th><th style="width:160px">Night</th><th style="width:190px">Window</th><th class="num" style="width:96px">Alt. ${NOWL()}</th><th style="width:150px">Imaging time</th><th style="width:130px">Captured</th><th style="width:110px">Opposition</th><th style="width:140px">Project</th><th style="width:36px"></th></tr></thead>`;
  const body = `<div class="tg3p">${topBar({ filters: true, scope: sc })}${toolbar}${nightLine}<div class="split3"><div class="table-wrap scr3"><table class="tbl dense tg3">${head}<tbody>${rs.map((r) => row(r, v)).join('') || `<tr><td colspan="11">${emptyState('search', 'No Target matches', '<button class="btn btn-sm" data-x="tclear">Clear filters</button>')}</td></tr>`}</tbody></table></div></div>${sel ? sheet(sel, v) : ''}</div>`;
  const acts = `${dateBar('date')}${timeBar()}${btn('Add Target…', 'x', { i: 'plus', k: 'btn-sm' }).replace('data-a="x"', 'data-x="addtgt"')}`;
  return shell3(P, 'targets', 'Targets', acts, body, {});
}
fbOn('targets', () => {});

/* ---------- handlers (Targets) ---------- */
H.tclear = () => {};
H.plantg = (id) => { if (inPlan(id, S.date)) return; addPlan(id, S.date); toast(`${K.TBY[id].n} planned for ${K.dlabel(S.date, { nodow: true })}`); };
H.simone = (id) => { S.pop = null; S.dlg = { kind: 'simone', id }; };
H.simfor = H.simone;
POP.rowmenu = (p) => { const t = K.TBY[p.id], planned = inPlan(t.id, S.date); return `<div class="menu3"><div class="menu-label">${t.n}</div><button class="menu-item" data-x="np" data-arg="${t.id}">${sm('plus')}New project…</button>${planned ? `<a class="menu-item" href="#/planner/timeline" data-x="plnfor" data-arg="${t.id}">${sm('check')}View plan</a>` : `<button class="menu-item" data-x="plantg" data-arg="${t.id}">${sm('calendar')}Add to plan on ${K.dlabel(S.date, { nodow: true })}</button>`}<button class="menu-item" data-x="simone" data-arg="${t.id}">${sm('sliders')}Simulate</button><a class="menu-item" href="#/planner/timeline" data-x="plnfor" data-arg="${t.id}">${sm('targets')}Show in Planner</a><button class="menu-item" data-x="fav" data-arg="${t.id}">${sm('star')}${S.favs.has(t.id) ? 'Remove from favourites' : 'Favourite'}</button><button class="menu-item" data-x="tsel" data-arg="${t.id}">${sm('info')}Details</button></div>`; };

/* ---------- Best nights (was Simulator), under the Planner ---------- */
const MAXT = 5, BN = { ids: ['m1', 'n7000', 'm42'], from: K.TODAY, view: 'best', more: 1 };
tsOn('bn', (P, ids, ctx) => { BN.ids = ids.filter((i) => K.TBY[i]).slice(0, MAXT); if (ids.length > MAXT && ctx.toast) ctx.toast(`At most ${MAXT} Targets`); tsSet(P, 'bn', BN.ids); S.bnDate = null; });
const bnScan = () => { /* every night of the next year: shared imaging time of the chosen Targets */
  const key = ['bn', BN.ids.join(), sig('lib'), [...TB.filters].join(), BN.from].join('#');
  if (memo.has(key)) return memo.get(key);
  const out = [];
  for (let i = 0; i < 365; i++) { const d = K.addDays(BN.from, i), as = BN.ids.map((id) => an(K.TBY[id], d, 'lib')); const N = as[0] && as[0].N; if (!N) continue; const sc = schedule(as.flatMap(itemsOf), N); if (sc.total > 0) out.push({ d, as, total: sc.total, illum: N.illum, own: Object.fromEntries(as.map((a) => [a.t.id, a.uhours])) }); }
  out.sort((x, y) => y.total - x.total || x.illum - y.illum); memo.set(key, out); return out;
};
const planNames = (d) => BN.ids.filter((id) => inPlan(id, d)).map((id) => K.TBY[id].n);
function bnTargets(P) {
  BN.ids.forEach(ensureTarget); tsSet(P, 'bn', BN.ids);
  return `<section class="card3"><header class="card3-h">${sm('targets')}<h2>Targets</h2><span class="cnt3">${BN.ids.length} / ${MAXT}</span></header><div class="card3-b">${targetSelect(P, 'bn', { multi: true, placeholder: 'Add a Target', only: (t) => !!K.TBY[t.id] })}
  <div class="tlist" style="margin-top:8px">${BN.ids.map((id) => { const t = K.TBY[id], y = K.dparts(S.date).y, op = K.opposition(t, y, siteOf()), cap = K.captured(id), ra = Math.floor(t.ra), rm = Math.round((t.ra - ra) * 60), dd = Math.abs(t.dec);
    return `<div class="tl9" style="border-left:3px solid ${tcol(t)}"><div class="grow3"><div>${tdot(t)}<b>${t.n}</b> <span class="t-3">${t.long}</span></div><div class="t-meta">${t.type} · ${t.con} · mag ${t.mag.toFixed(1)} · ${t.size}′</div><div class="t-meta">${String(ra).padStart(2, '0')}h ${String(rm).padStart(2, '0')}m ${t.dec < 0 ? '−' : '+'}${Math.floor(dd)}° ${String(Math.round((dd % 1) * 60)).padStart(2, '0')}′ · opp. ${K.dlabel(op.date, { nodow: true })} · max ${op.maxAlt}°</div><div class="t-meta">${cap.total ? `Captured ${K.fmtM(cap.total)} · ${cap.n} sessions` : 'No data'}${S.projects[id] ? ` · ${esc(S.projects[id])}` : ''}</div></div><button class="btn btn-quiet btn-icon btn-sm" data-a="tsrm" data-arg="bn|${id}" aria-label="Remove ${esc(t.n)}">${sm('x')}</button></div>`; }).join('') || '<span class="t-3">Add up to 5 Targets</span>'}</div></div></section>`;
}
function bnPlan() {
  const mine = Object.entries(S.plan).flatMap(([d, ids]) => ids.filter((id) => BN.ids.includes(id)).map((id) => ({ d, id }))).sort((a, b) => a.d.localeCompare(b.d));
  return `<section class="card3"><header class="card3-h">${sm('calendar')}<h2>My plan</h2><span class="cnt3">${mine.length}</span></header><div class="card3-b">${mine.length ? `<table class="tbl dense tbl-plain"><tbody>${mine.map(({ d, id }) => { const a = an(K.TBY[id], d, 'lib'); return `<tr><td>${K.dlabel(d, { nodow: true })}</td><td>${tdot(K.TBY[id])}${K.TBY[id].n}</td><td class="num">${h1(a.uhours)}</td></tr>`; }).join('')}</tbody></table>` : '<span class="t-3">Nothing planned for these Targets</span>'}</div></section>`;
}
function bnNight(d) {
  const as = BN.ids.map((id) => an(K.TBY[id], d, 'lib')), N = as[0].N, sc = schedule(as.flatMap(itemsOf), N), lone = as.reduce((s, a) => s + a.uhours, 0);
  const lanes = as.map((a) => { const own = sc.gotT[a.t.id] || 0; return `<div class="nm">${tdot(a.t)}<b>${a.t.n}</b></div><div>${hv(`<span class="ib9">${a.sel.filter((p) => p.ok && (sc.got[a.t.id + '|' + p.f] || 0) > 0).map((p) => `<span class="sb">${ball(p.f)}${K.hrs(sc.got[a.t.id + '|' + p.f])}</span>`).join('') || '<span class="t-3">none</span>'}</span>`, 'blk')}${tpl(`${dayRows(a)}${winTable(a, { all: true, split: true })}`)}</span></div><div class="num"><b>${h1(own)}</b> <span class="t-3">of ${h1(a.uhours)}</span></div>`; }).join('');
  return `<section class="card3"><header class="card3-h">${sm('moon')}<h2>${K.dlabel(d)}</h2><span class="t-meta">${moonOf(d)}Moon ${Math.round(N.illum * 100)} % · dark ${K.hrs(as[0].dark)} · Moon-free ${K.hrs(as[0].moonFreeH)}</span><span class="grow3"></span>${dateBar('bnDate')}</header><div class="card3-b">
  ${schedBar(sc, N, as.map((a) => a.t), { hint: ` <span class="t-3">${h1(sc.total)} in all${lone > sc.total + 0.01 ? ` · ${h1(lone - sc.total)} lost to overlap` : ''}</span>` })}
  <div class="sc9" style="margin-top:10px"><span class="t-3">Target</span><span class="t-3">Share per filter</span><span class="t-3 num">Total</span>${lanes}</div></div></section>`;
}
function bnBars(ids) {
  const w = 560, h = 110, L = 30, T = 8, B = 18, R = 4, c = crit('lib'), res = ids.map((id) => ({ t: K.TBY[id], mh: K.monthHours(K.TBY[id], K.dparts(K.TODAY).y, siteOf(), c) }));
  const mx = Math.max(10, ...res.flatMap((r) => r.mh.map((x) => x.h))), top = Math.ceil(mx / 50) * 50, gw = (w - L - R) / 12, bw = Math.min(10, (gw - 4) / Math.max(1, res.length)), Y = (v) => T + (1 - v / top) * (h - T - B);
  let g = ''; for (let v = 0; v <= top; v += top / 2) g += `<path class="c3-grid" d="M${L} ${Y(v).toFixed(1)}H${w - R}"/><text class="c3-ax" x="${L - 4}" y="${(Y(v) + 4).toFixed(1)}" text-anchor="end">${Math.round(v)}</text>`;
  const bars = res.map((r, ri) => r.mh.map((x, mi) => `<rect class="bar3" style="--c:${tcol(r.t)}" x="${(L + mi * gw + (gw - bw * res.length) / 2 + ri * bw).toFixed(1)}" y="${Y(x.h).toFixed(1)}" width="${(bw - 1).toFixed(1)}" height="${Math.max(0, h - B - Y(x.h)).toFixed(1)}"><title>${r.t.n}, ${K.MONTHS[mi]}: ${Math.round(x.h)} h</title></rect>`).join('')).join('');
  return `<svg class="c3 barchart" viewBox="0 0 ${w} ${h}" role="img" aria-label="Hours per month" style="max-height:130px">${g}${bars}${K.MONTHS.map((m, i) => `<text class="c3-ax" x="${(L + i * gw + gw / 2).toFixed(1)}" y="${h - 4}" text-anchor="middle">${m[0]}</text>`).join('')}</svg>`;
}
function bnList() {
  const scan = bnScan(), mineOnly = BN.view === 'plan', best = scan.slice(0, 5 * BN.more * 2);
  const planned = scan.filter((n) => planNames(n.d).length), rank = (d) => scan.findIndex((n) => n.d === d) + 1;
  const list = mineOnly ? planned : best;
  const tr = list.map((n) => { const pn = planNames(n.d); return `<tr class="${pn.length ? 'mine' : ''}"><td><b>${K.dlabel(n.d)}</b></td><td>${moonSvg(n.illum, K.moonInfo(n.d).waxing)} ${Math.round(n.illum * 100)} %</td><td class="num"><b>${h1(n.total)}</b></td>${BN.ids.map((id) => `<td class="num">${h1(n.own[id])}</td>`).join('')}<td class="num">#${rank(n.d)}</td><td>${pn.length ? `<span class="status">${sm('calendar')}${pn.join(', ')}</span>` : ''}</td><td><button class="btn btn-sm" data-x="bngo" data-arg="${n.d}">${sm('eye')}Night</button></td></tr>`; }).join('');
  return `<section class="card3"><header class="card3-h">${sm('sort')}<h2>Nights</h2><span class="grow3"></span><span class="seg seg-sm">${[['best', 'Best nights'], ['plan', 'My plan']].map(([k, l]) => `<button data-x="bnview" data-arg="${k}" aria-pressed="${BN.view === k}">${l}</button>`).join('')}</span></header><div class="card3-b"><table class="tbl dense bnr9"><thead><tr><th>Night</th><th>Moon</th><th class="num">Imaging</th>${BN.ids.map((id) => `<th class="num">${tdot(K.TBY[id])}${K.TBY[id].n}</th>`).join('')}<th class="num">Rank</th><th>Planned</th><th></th></tr></thead><tbody>${tr || `<tr><td colspan="${BN.ids.length + 6}"><span class="t-3">${mineOnly ? 'Nothing planned for these Targets' : 'No nights'}</span></td></tr>`}</tbody></table>${!mineOnly && scan.length > best.length ? `<button class="btn btn-quiet btn-sm" data-x="bnmore">Show more</button>` : ''}</div></section>`;
}
function bestBody(P, o = {}) {
  if (!BN.ids.length) return `<div class="state3">${emptyState('targets', 'Add a Target', '')}</div>`;
  const scan = bnScan(), d = S.bnDate || (scan[0] ? scan[0].d : K.TODAY); S.bnDate = d;
  return `${bnNight(d)}<section class="card3"><header class="card3-h">${sm('activity')}<h2>Hours per month</h2><span class="ckey">${BN.ids.map((id) => `<span>${tdot(K.TBY[id])}${K.TBY[id].n}</span>`).join('')}</span></header><div class="card3-b">${bnBars(BN.ids)}</div></section>${bnList()}`;
}
const PVTABS = [['timeline', 'Day', 'clock'], ['week', 'Week', 'calendar'], ['calendar', 'Month', 'calendar'], ['quarter', '3 Months', 'layout-grid'], ['year', 'Year', 'layout-grid'], ['list', 'List', 'list'], ['best', 'Best nights', 'sort']];
function best(P) {
  const sw = `<span class="seg seg-sm">${PVTABS.map(([k, l, i]) => `<button data-x="plview" data-arg="${k}" aria-pressed="${k === 'best'}">${sm(i)}${l}</button>`).join('')}</span>`;
  const body = `<div class="bn9">${''}<div class="res">${topBar({ filters: true })}${bestBody(P)}</div><aside>${bnTargets(P)}${bnPlan()}</aside></div>`;
  return shell3(P, 'planner', 'Planner', sw, body);
}
const wrap = VIEW.planner;
VIEW.planner = (P, v) => (v === 'best' ? best(P) : wrap(P, v));
const oldT = VIEW.targets; /* targets3's catalogue/simulator/page; the page (Target details) stays as it was */
VIEW.targets = (P, v) => (v === 'simulator' ? (location.hash = '#/planner/best', best(P)) : v === 'page' ? oldT(P, v) : catalogue(P, v));
H.bnview = (k) => { BN.view = k; };
H.bnmore = () => { BN.more++; };
H.bngo = (d) => { S.bnDate = d; };
DLG.simone = (d) => {
  const t = K.TBY[d.id], a = an(t, S.date, 'lib'), sc = schedule(itemsOf(a), a.N), scan = (() => { const out = []; for (let i = 0; i < 365; i++) { const dd = K.addDays(K.TODAY, i), b = an(t, dd, 'lib'); if (b.uhours > 0) out.push({ d: dd, b }); } return out.sort((x, y) => y.b.uhours - x.b.uhours || x.b.N.illum - y.b.N.illum); })();
  return `<div class="scrim dlg9"><div class="dialog" role="dialog" aria-modal="true" aria-label="Simulate ${esc(t.n)}"><div class="dialog-head"><div class="titles"><h2>${tdot(t)}${t.n} <span class="t-3">${t.long}</span></h2></div><button class="btn btn-quiet btn-icon btn-sm" data-x="dlgx" aria-label="Close">${sm('x')}</button></div>
  <div class="dialog-body">${topBar({ filters: true })}<div class="row3" style="margin:8px 0">${dateBar('date')}<a class="btn btn-sm" href="#/planner/best" data-x="bnonly" data-arg="${t.id}">${sm('sort')}Open in Best nights</a></div>
  <div class="grid2c" style="gap:16px;align-items:start"><div>${chh(t, S.date, chart(t, S.date, { crit: a.c, sk: a.sk, w: 440, h: 190, at: NOWH() }))}${chartKey()}${schedBar(sc, a.N, [t])}</div><div><h3>${K.dlabel(S.date)}</h3>${winTable(a, { all: true, split: true })}<div class="t-meta" style="margin-top:6px">Dark ${K.hrs(a.dark)} · Moon-free ${K.hrs(a.moonFreeH)} · Moon ${Math.round(a.N.illum * 100)} %</div></div></div>
  <h3 style="margin-top:12px">Best nights</h3><table class="tbl dense bnr9"><thead><tr><th>Night</th><th>Moon</th><th class="num">Imaging</th><th>Planned</th><th></th></tr></thead><tbody>${scan.slice(0, 6).map(({ d: dd, b }) => `<tr class="${inPlan(t.id, dd) ? 'mine' : ''}"><td><b>${K.dlabel(dd)}</b></td><td>${moonSvg(b.N.illum, K.moonInfo(dd).waxing)} ${Math.round(b.N.illum * 100)} %</td><td class="num"><b>${h1(b.uhours)}</b></td><td>${inPlan(t.id, dd) ? `<span class="status">${sm('calendar')}Planned</span>` : ''}</td><td><button class="btn btn-sm" data-x="simgo9" data-arg="${t.id}:${dd}">${sm('eye')}Night</button>${inPlan(t.id, dd) ? `<a class="btn btn-sm" href="#/planner/timeline">${sm('check')}View plan</a>` : `<button class="btn btn-sm" data-x="simplan9" data-arg="${t.id}:${dd}">${sm('plus')}Plan it</button>`}</td></tr>`).join('')}</tbody></table></div></div></div>`;
};
H.bnonly = (id) => { BN.ids = [id]; S.bnDate = null; S.dlg = null; };
H.simgo9 = (a) => { const [, d] = a.split(':'); S.date = d; };
H.simplan9 = (a) => { const [id, d] = a.split(':'); addPlan(id, d); toast(`${K.TBY[id].n} planned for ${K.dlabel(d, { nodow: true })}`); };
H.simgo = (a) => { const [id, d] = a.split(':'); S.date = d; S.tg.sel = id; S.tg.hideMiss = false; location.hash = '#/targets/catalogue'; };
if (location.hash === '#/targets/simulator') location.hash = '#/planner/best';
window.addEventListener('hashchange', () => { if (location.hash === '#/targets/simulator') location.hash = '#/planner/best'; });

/* ---------- hover cards and the altitude readout ---------- */
let card = null;
const hc = () => card || (card = Object.assign(document.createElement('div'), { className: 'hc9', role: 'tooltip' }), document.body.appendChild(card), card);
const placeCard = (x, y) => { const c = hc(), r = c.getBoundingClientRect(); c.style.left = Math.max(8, Math.min(x + 14, innerWidth - r.width - 8)) + 'px'; c.style.top = Math.max(8, Math.min(y + 14, innerHeight - r.height - 8)) + 'px'; };
const hide = () => { if (card) card.style.display = 'none'; document.querySelectorAll('.xh9').forEach((x) => { x.style.display = 'none'; }); };
document.addEventListener('mouseover', (e) => {
  const h = e.target.closest && e.target.closest('[data-hv]'), t = h && h.querySelector(':scope > template.hvt');
  if (!t) return; const c = hc(); c.innerHTML = t.innerHTML; c.style.display = 'block'; placeCard(e.clientX, e.clientY);
});
document.addEventListener('focusin', (e) => { const h = e.target.closest && e.target.closest('[data-hv]'), t = h && h.querySelector(':scope > template.hvt'); if (!t) return; const c = hc(), r = h.getBoundingClientRect(); c.innerHTML = t.innerHTML; c.style.display = 'block'; placeCard(r.left, r.bottom); });
document.addEventListener('focusout', hide);
document.addEventListener('mouseout', (e) => { if (e.target.closest && e.target.closest('[data-hv], .chh') && !(e.relatedTarget && e.relatedTarget.closest && e.relatedTarget.closest('[data-hv], .chh'))) hide(); });
document.addEventListener('mousemove', (e) => {
  const w = e.target.closest && e.target.closest('.chh'); if (!w) { if (!e.target.closest || !e.target.closest('[data-hv]')) return; placeCard(e.clientX, e.clientY); return; }
  const svg = w.querySelector('svg'), [id, date] = w.dataset.ch.split('|'), t = K.TBY[id]; if (!svg || !t) return;
  const sk = K.sky(t, date, siteOf(), crit('lib')), N = sk.N, ad = N.dark.Astronomical, x0 = Math.floor((ad ? ad[0] : 19) - 1.5), x1 = Math.ceil((ad ? ad[1] : 29) + 1.5);
  const vb = svg.viewBox.baseVal, r = svg.getBoundingClientRect(), mini = svg.classList.contains('c3-mini'), L = mini ? 0 : 34, Rr = mini ? 0 : 10;
  const px = ((e.clientX - r.left) / r.width) * vb.width, hr = x0 + ((px - L) / (vb.width - L - Rr)) * (x1 - x0);
  if (hr < x0 || hr > x1) { hide(); return; }
  const i = Math.max(0, Math.min(N.ts.length - 1, Math.round((hr - 15) * 6))), alt = sk.a[i], moonUp = N.moonA[i] > 0;
  const xh = w.querySelector('.xh9'); xh.style.display = 'block'; xh.style.left = e.clientX - w.getBoundingClientRect().left + 'px';
  const c = hc(); c.style.display = 'block'; c.innerHTML = `<div class="rd"><b>${K.hhmm(N.ts[i])}</b><span>${esc(t.n)}</span></div><div class="rd"><span class="t-3">Altitude</span><b>${Math.round(alt)}°</b></div><div class="rd"><span class="t-3">Moon</span><span>${moonUp ? `up, ${Math.round(N.moonA[i])}° high` : 'down'}</span></div>`; placeCard(e.clientX, e.clientY);
});
H.showmiss = () => { S.tg.hideMiss = !S.tg.hideMiss; };
ESC.push(() => false);
