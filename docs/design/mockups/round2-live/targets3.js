/* Iteration 3B: Targets (catalogue, from a Project, simulator). Registers VIEW.targets. */
import { S, H, HC, VIEW, POP, DLG, K, sm, esc, fl, ball, btn, kw, shell3, chart, chartKey, dateBar, fav, seg, chip, help, openPop, newProject, toast, tdot, tcol, moonSvg, moonOf, emptyState } from './core3.js';
import { addPlan, planHours } from './planner3.js';
import { SESSIONS, mins } from './data.js';
import { evi } from './app.js';

const LIB = { alt: 30, dark: 'Astronomical', moon: 'Per-band rules', min: 60 };
const PRJ = { alt: 40, dark: 'Astronomical', moon: 'At least 60°', min: 120 };
S.tg = { search: '', bands: new Set(), f: { type: '', con: '', mag: '', size: '', altNow: '', season: '', proj: '', fav: false, data: '' }, sel: null, hideMiss: true, critP: { ...PRJ }, crit0: { ...LIB } };
S.sim = { ids: new Set(['m1', 'n7000', 'n7293', 'm42']), siteId: 'home', alt: 30, dark: 'Astronomical', moonAware: true, sel: null };
const critOf = (v) => { const c = v === 'project' ? S.tg.critP : S.tg.crit0; return { ...c, moonless: c.moon === 'At least 60°' }; };
const opMemo = new Map();
const oppo = (t, y) => { const k = [t.id, y, S.siteId].join(); if (!opMemo.has(k)) opMemo.set(k, K.opposition(t, y, S.siteId === 'home' ? K.SITES[0] : K.SITES.find((s) => s.id === S.siteId))); return opMemo.get(k); };
const TYPES = [...new Set(K.TG.map((t) => t.type))], CONS = [...new Set(K.TG.map((t) => t.con))].sort();
/* The time of day for "altitude now": the real local time at the site until the user picks one. */
S.hour = null;
const siteOf = () => K.SITES.find((s) => s.id === S.siteId);
const NOWH = () => (S.hour == null ? K.nowHour(siteOf()) : S.hour);
const NOWL = () => `${K.hhmm(NOWH())}${S.hour == null && S.date === K.TODAY ? ' now' : ''}`;
const timeBar = () => `<span class="timebar"><label class="input input-time" data-tip="Time of day for the altitude column and filter"><input type="time" step="600" data-xc="tgtime" value="${K.hhmm(NOWH())}" aria-label="Time"></label>${S.hour == null ? '' : `<button class="btn btn-sm btn-quiet" data-x="tgnow">Now</button>`}</span>`;
HC.tgtime = (v) => { if (v) S.hour = K.parseHM(v); };
H.tgnow = () => { S.hour = null; };

function rows(v) {
  const site = K.SITES.find((s) => s.id === S.siteId), crit = critOf(v), y = K.dparts(S.date).y, f = S.tg.f;
  return K.TG.map((t) => {
    const sk = K.sky(t, S.date, site, crit), cap = K.captured(t.id), op = oppo(t, y), good = Object.fromEntries(K.BANDS.map((b) => [b, K.goodFor(t, b, sk)]));
    const altNow = K.altAtHour(sk, NOWH());
    return { t, sk, cap, op, good, altNow, season: K.season(op.date), proj: S.projects[t.id], fav: S.favs.has(t.id) };
  }).filter((r) => {
    const t = r.t, q = S.tg.search.toLowerCase();
    if (q && !(t.n + ' ' + t.long + ' ' + t.con + ' ' + t.type).toLowerCase().includes(q)) return false;
    if (S.tg.bands.size && ![...S.tg.bands].every((b) => r.good[b].ok)) return false;
    if (S.tg.hideMiss && !r.sk.good) return false;
    if (f.type && t.type !== f.type) return false;
    if (f.con && t.con !== f.con) return false;
    if (f.mag !== '' && !(t.mag <= +f.mag)) return false;
    if (f.size !== '' && !(t.size >= +f.size)) return false;
    if (f.altNow !== '' && !(r.altNow >= +f.altNow)) return false;
    if (f.season && r.season !== f.season) return false;
    if (f.proj && (f.proj === 'yes') !== !!r.proj) return false;
    if (f.fav && !r.fav) return false;
    if (f.data && (f.data === 'yes') !== (r.cap.total > 0)) return false;
    return true;
  });
}
const activeF = () => { const f = S.tg.f, o = []; if (f.type) o.push(['type', 'Type: ' + f.type]); if (f.con) o.push(['con', 'Constellation: ' + f.con]); if (f.mag !== '') o.push(['mag', 'Magnitude ≤ ' + f.mag]); if (f.size !== '') o.push(['size', 'Size ≥ ' + f.size + '′']); if (f.altNow !== '') o.push(['altNow', `Altitude at ${K.hhmm(NOWH())} ≥ ${f.altNow}°`]); if (f.season) o.push(['season', 'Season: ' + f.season]); if (f.proj) o.push(['proj', f.proj === 'yes' ? 'In a project' : 'Not in a project']); if (f.fav) o.push(['fav', 'Favourites']); if (f.data) o.push(['data', f.data === 'yes' ? 'Has data' : 'No data']); return o; };

const goodSq = (r) => `<span class="gfs">${K.BANDS.map((b) => `<span class="gf fl fl-${{ L: 'l', R: 'r', G: 'g', B: 'b', Ha: 'ha', OIII: 'oiii', SII: 'sii' }[b]}${r.good[b].ok ? '' : ' off'}" data-tip="${esc(b + ': ' + r.good[b].why)}">${b}</span>`).join('')}</span>`;
const capChips = (c) => (c.total ? `<div class="imgd"><b>${K.fmtM(c.total)}</b><span class="split3b">${Object.entries(c.by).map(([f, m]) => `<span class="sb" data-tip="${f}: ${K.fmtM(m)}">${ball(f)}${m}</span>`).join('')}</span></div>` : '<span class="t-3">none</span>');

function row(r, v) {
  const t = r.t, sk = r.sk, need = K.minSep(sk.N, 'L'), moonBad = sk.sep < need, sel = S.tg.sel === t.id;
  return `<tr class="${sel ? 'is-selected' : ''}" data-x="tsel" data-arg="${t.id}"><td class="c-star">${fav(t.id)}</td>
  <td><div class="tn3"><a class="tlink" href="#/targets/t-${t.id}" data-tip="Open Target page"><b>${t.n}</b></a> <span class="t-3">${t.long}</span></div><div class="t-meta">${t.type} · ${t.con} · mag ${t.mag.toFixed(1)} · ${t.size}′</div></td>
  <td>${goodSq(r)}</td><td><div class="chwrap">${chart(t, S.date, { mini: true, crit: critOf(v), sk, at: NOWH() })}</div></td>
  <td>${sk.win ? `<b>${K.hhmm(sk.win[0])}–${K.hhmm(sk.win[1])}</b> <span class="t-3">${K.hrs(sk.longest)}</span>` : '<span class="t-3">not above ' + critOf(v).alt + '°</span>'}<div class="t-meta ${moonBad ? 'warn3' : ''}" data-tip="${esc(K.moonTip(sk.N, sk.sep))}">${moonBad ? sm('warning') : moonOf(S.date)}Moon ${Math.round(sk.sep)}° · ${Math.round(sk.N.illum * 100)} %</div></td>
  <td class="num"><b>${Math.round(r.altNow)}°</b></td><td>${capChips(r.cap)}</td><td><b>${K.dlabel(r.op.date, { nodow: true })}</b><div class="t-meta">${r.season} · max ${r.op.maxAlt}°</div></td>
  <td>${r.proj ? `<a class="status" data-x="noop" href="#/project/tabs">${sm('projects')}${esc(r.proj)}</a>` : `<button class="btn btn-sm btn-quiet" data-x="np" data-arg="${t.id}">${sm('plus')}New project…</button>`}</td>
  <td class="c-more"><button class="btn btn-quiet btn-icon btn-sm" data-x="rowmenu" data-arg="${t.id}" aria-label="Row actions">${sm('more')}</button></td></tr>`;
}
function critBar(v) {
  const c = v === 'project' ? S.tg.critP : S.tg.crit0, proj = v === 'project';
  const rs = (k, unit = '') => (proj && c[k] !== LIB[k] ? `<button class="btn btn-quiet btn-sm rs" data-x="critreset" data-arg="${k}" data-tip="Reset to ${LIB[k]}${unit}">${sm('undo')}${LIB[k]}${unit}</button>` : '');
  const fld = (k, label, input, unit) => `<div class="field f3"><span class="field-label">${label}</span><div class="row3">${input}${rs(k, unit)}</div></div>`;
  return `<div class="crit3">${proj ? `<span class="pill">${sm('projects')}Crab LRGB</span>` : ''}${fld('alt', 'Min altitude', `<label class="input input-num"><input type="number" data-live="1" data-xc="crit" data-arg="alt" value="${c.alt}"><span class="suffix">°</span></label>`, '°')}${fld('dark', 'Darkness', `<select class="input" data-xc="crit" data-arg="dark">${Object.keys(K.DARKS).map((d) => `<option ${d === c.dark ? 'selected' : ''}>${d}</option>`).join('')}</select>`)}${fld('moon', 'Moon', `<select class="input" data-xc="crit" data-arg="moon">${['Per-band rules', 'Ignore', 'At least 60°'].map((d) => `<option ${d === c.moon ? 'selected' : ''}>${d}</option>`).join('')}</select>`)}${fld('min', 'Min time', `<label class="input input-num"><input type="number" data-live="1" data-xc="crit" data-arg="min" value="${c.min}"><span class="suffix">min</span></label>`, ' min')}</div>`;
}
function detail(r, v) {
  const t = r.t, sk = r.sk, site = K.SITES.find((s) => s.id === S.siteId), mh = K.monthHours(t, K.dparts(S.date).y, site, critOf(v)), mx = Math.max(...mh.map((m) => m.h), 1);
  const top = mh.map((m, i) => [i, m.h]).sort((a, b) => b[1] - a[1]).slice(0, 3).map((x) => x[0]).sort((a, b) => a - b);
  const ra = t.ra, hh = Math.floor(ra), mm = Math.round((ra - hh) * 60), dd = Math.abs(t.dec);
  return `<aside class="panel3"><div class="p3-h"><div><div class="t-strong">${t.n} <span class="t-3">${t.long}</span></div><div class="t-meta">${t.type} · ${t.con} · mag ${t.mag.toFixed(1)} · ${t.size}′ · ${String(hh).padStart(2, '0')}h ${String(mm).padStart(2, '0')}m ${t.dec < 0 ? '−' : '+'}${Math.floor(dd)}° ${String(Math.round((dd % 1) * 60)).padStart(2, '0')}′</div></div><button class="btn btn-quiet btn-icon btn-sm" data-x="tsel" data-arg="" aria-label="Close">${sm('x')}</button></div>
  <div class="t-meta" style="margin:6px 0 2px">${K.dlabel(S.date)} · ${site.name}</div>${chart(t, S.date, { crit: critOf(v), sk: r.sk, w: 360, h: 210, at: NOWH() })}${chartKey()}
  <div class="kw" style="margin:6px 0">${kw([[sk.win ? 'ok' : 'no', sk.win ? `Window ${K.hhmm(sk.win[0])}–${K.hhmm(sk.win[1])} · ${K.hrs(sk.longest)}` : 'No window'], [sk.sep < K.minSep(sk.N, 'L') ? 'no' : 'ok', `Moon ${Math.round(sk.sep)}° away · ${Math.round(sk.N.illum * 100)} % · ${K.moonAge(sk.N).toFixed(1)} d from full`], ['na', `Peak ${Math.round(sk.peak)}° at ${K.hhmm(sk.peakH)}`]])}</div>
  <div class="p3-s"><h3>Season</h3><div class="mbars">${mh.map((m, i) => `<span class="mb${top.includes(i) ? ' top' : ''}" data-tip="${K.MONTHS[i]}: ${Math.round(m.h)} h"><i style="height:${Math.round((m.h / mx) * 100)}%"></i><small>${K.MONTHS[i][0]}</small></span>`).join('')}</div><div class="t-meta">Opposition ${K.dlabel(r.op.date, { nodow: true })} · best ${top.map((i) => K.MONTHS[i]).join(', ')} · ${r.season}</div></div>
  <div class="p3-s"><h3>Imaging</h3>${r.cap.total ? `<table class="tbl dense tbl-plain"><tbody>${Object.entries(r.cap.by).map(([f, m]) => `<tr><td style="width:60px">${fl(f)}</td><td class="num">${K.fmtM(m)}</td><td><span class="gbar"><i style="width:${Math.min(100, (m / r.cap.total) * 100)}%"></i></span></td></tr>`).join('')}<tr><td class="t-3">Total</td><td class="num"><b>${K.fmtM(r.cap.total)}</b></td><td class="t-meta">${r.cap.n} sessions</td></tr></tbody></table>` : '<span class="t-3">No data yet</span>'}</div>
  <div class="btn-row3">${r.proj ? `<a class="btn btn-sm" href="#/project/tabs">${sm('projects')}${esc(r.proj)}</a>` : ''}${btn('New project…', 'x', { k: 'btn-sm btn-primary', i: 'plus' }).replace('data-a="x"', `data-x="np" data-arg="${t.id}"`)}<button class="btn btn-sm" data-x="plantg" data-arg="${t.id}">${sm('calendar')}Add to plan</button><a class="btn btn-sm" href="#/targets/simulator" data-x="simfor" data-arg="${t.id}">${sm('sliders')}Simulate</a></div></aside>`;
}
function catalogue(P, v) {
  const rs = rows(v), site = K.SITES.find((s) => s.id === S.siteId), all = K.TG.length, nf = activeF();
  const sel = rs.find((r) => r.t.id === S.tg.sel);
  const mi = K.moonInfo(S.date), night = K.night(S.date, site), ad = night.dark.Astronomical;
  const bandBtns = K.BANDS.map((b) => `<button class="flb${S.tg.bands.has(b) ? ' on' : ''}" data-x="band" data-arg="${b}" aria-pressed="${S.tg.bands.has(b)}" data-tip="Good target for ${b}">${fl(b)}</button>`).join('');
  const bar = `<div class="fbar3"><label class="input search">${sm('search')}<input data-live="1" data-xc="tsearch" value="${esc(S.tg.search)}" placeholder="Search name, constellation, type"></label>
  <span class="fgrp"><span class="seg-lbl">Good for</span><span class="flbs">${bandBtns}</span>${S.tg.bands.size ? `<button class="btn btn-quiet btn-sm" data-x="bandclear">${sm('x')}Clear</button>` : ''}</span>
  <button class="btn btn-sm${nf.length ? ' on3' : ''}" data-x="fpop" data-arg="f">${sm('list-filter')}Filters${nf.length ? ` <span class="cnt3">${nf.length}</span>` : ''}</button>
  <button class="chip3${S.tg.f.fav ? ' on' : ''}" data-x="favonly" aria-pressed="${S.tg.f.fav}">${sm('star')}Favourites</button><span class="grow3"></span>
  <span class="t-meta">${rs.length} of ${all}${S.tg.hideMiss && rs.length < all ? ` · ${all - rs.length} hidden` : ''}</span>${S.tg.hideMiss ? `<button class="btn btn-quiet btn-sm" data-x="showmiss">Show all</button>` : `<button class="btn btn-quiet btn-sm" data-x="showmiss">Hide misses</button>`}</div>
  ${nf.length ? `<div class="fchips">${nf.map(([k, l]) => `<span class="pill pill-x">${esc(l)}<button data-x="fclear" data-arg="${k}" aria-label="Remove ${esc(l)}">${sm('x')}</button></span>`).join('')}<button class="btn btn-quiet btn-sm" data-x="fclearall">Clear all</button></div>` : ''}${critBar(v)}`;
  const nightLine = `<div class="nightline">${moonSvg(mi.illum, mi.waxing)}<span><b>${K.dlabel(S.date)}</b> · Moon ${Math.round(mi.illum * 100)} %</span><span class="t-3">Dark ${ad ? K.hhmm(ad[0]) + '–' + K.hhmm(ad[1]) : 'none'} · ${site.name} ${site.co}</span>${chartKey()}</div>`;
  const body = `<div class="tg3p">${bar}${nightLine}<div class="split3${sel ? ' open' : ''}"><div class="table-wrap scr3"><table class="tbl dense tg3"><thead><tr><th style="width:34px"></th><th style="width:220px">Target</th><th style="width:175px">Good for</th><th style="width:160px">Night</th><th style="width:190px">Window</th><th class="num" style="width:96px">Alt. ${NOWL()}</th><th style="width:150px">Imaging time</th><th style="width:110px">Opposition</th><th style="width:140px">Project</th><th style="width:36px"></th></tr></thead><tbody>${rs.map((r) => row(r, v)).join('') || `<tr><td colspan="10">${emptyState('search', 'No Target matches', '<button class="btn btn-sm" data-x="fclearall">Clear filters</button>')}</td></tr>`}</tbody></table></div>${sel ? detail(sel, v) : ''}</div></div>`;
  const tabs = `<div class="tabs" role="tablist"><a class="tab" role="tab" href="#/targets/catalogue" aria-selected="true">Catalogue</a><a class="tab" role="tab" href="#/targets/simulator" aria-selected="false">Simulator</a></div>`;
  const acts = `${site.name ? `<select class="input site3" data-xc="site" aria-label="Site">${K.SITES.map((s) => `<option value="${s.id}" ${s.id === S.siteId ? 'selected' : ''}>${s.name}</option>`).join('')}</select>` : ''}${dateBar('date')}${timeBar()}${btn('Add Target…', 'x', { i: 'plus', k: 'btn-sm' }).replace('data-a="x"', 'data-x="addtgt"')}`;
  return shell3(P, 'targets', 'Targets', acts, body, { tabs });
}

/* ---------- simulator ---------- */
function simulate() {
  const m = S.sim, site = K.SITES.find((s) => s.id === m.siteId), crit = { alt: m.alt, dark: m.dark, min: 0, moonless: m.moonAware }, y = K.dparts(S.date).y;
  return [...m.ids].map((id) => K.TBY[id]).map((t) => {
    const mh = K.monthHours(t, y, site, crit), bn = K.bestNight(t, `${y}-01-01`, site, crit), tot = mh.reduce((a, x) => a + x.h, 0);
    const order = mh.map((x, i) => [i, x.h]).sort((a, b) => b[1] - a[1]), top = order.slice(0, 3).map((o) => o[0]).sort((a, b) => a - b);
    return { t, mh, bn, tot, top, bestM: order[0][0], peak: Math.round(90 - Math.abs(site.lat - t.dec)) };
  }).sort((a, b) => b.bn.h * 1.0 + b.tot / 100 - (a.bn.h + a.tot / 100));
}
const rng = (a) => { if (!a.length) return '—'; const s = [...a]; return s.length === 1 || s[s.length - 1] - s[0] === s.length - 1 ? (s.length === 1 ? K.MONTHS[s[0]] : `${K.MONTHS[s[0]]}–${K.MONTHS[s[s.length - 1]]}`) : s.map((i) => K.MONTHS[i]).join(', '); };
function barChart(res) {
  const w = 760, h = 250, L = 38, T = 14, B = 26, R = 8, n = Math.max(1, res.length), mx = Math.max(10, ...res.flatMap((r) => r.mh.map((x) => x.h))), top = Math.ceil(mx / 50) * 50 || 50;
  const gw = (w - L - R) / 12, bw = Math.min(14, (gw - 6) / n), Y = (v) => T + (1 - v / top) * (h - T - B);
  let g = '';
  for (let v = 0; v <= top; v += top / 4) g += `<path class="c3-grid" d="M${L} ${Y(v).toFixed(1)}H${w - R}"/><text class="c3-ax" x="${L - 6}" y="${(Y(v) + 4).toFixed(1)}" text-anchor="end">${Math.round(v)}</text>`;
  const bars = res.map((r, ri) => r.mh.map((x, mi) => `<rect class="bar3${mi === r.bestM ? ' best' : ''}" style="--c:${tcol(r.t)}" x="${(L + mi * gw + (gw - bw * n) / 2 + ri * bw).toFixed(1)}" y="${Y(x.h).toFixed(1)}" width="${(bw - 1).toFixed(1)}" height="${Math.max(0, h - B - Y(x.h)).toFixed(1)}"><title>${r.t.n}, ${K.MONTHS[mi]}: ${Math.round(x.h)} h</title></rect>`).join('')).join('');
  const labels = K.MONTHS.map((m, i) => `<text class="c3-ax" x="${(L + i * gw + gw / 2).toFixed(1)}" y="${h - 8}" text-anchor="middle">${m}</text>`).join('');
  return `<svg class="c3 barchart" viewBox="0 0 ${w} ${h}" role="img" aria-label="Hours above ${S.sim.alt}° in darkness per month">${g}${bars}${labels}<text class="c3-ax" x="${L}" y="9">h</text></svg>`;
}
function simulator(P) {
  const m = S.sim, res = simulate(), site = K.SITES.find((s) => s.id === m.siteId), y = K.dparts(S.date).y;
  const ctl = `<aside class="simctl"><div class="field"><span class="field-label">Targets <span class="opt">${m.ids.size} selected</span></span><div class="tchips">${K.TG.map((t) => `<button class="chip3 tc${m.ids.has(t.id) ? ' on' : ''}" style="--c:${tcol(t)}" data-x="simtg" data-arg="${t.id}" aria-pressed="${m.ids.has(t.id)}">${tdot(t)}${t.n}</button>`).join('')}</div><div class="row3"><button class="btn btn-quiet btn-sm" data-x="simall">All</button><button class="btn btn-quiet btn-sm" data-x="simnone">None</button><button class="btn btn-quiet btn-sm" data-x="simfav">Favourites</button></div></div>
  <div class="field"><span class="field-label">Site</span><select class="input" data-xc="simsite">${K.SITES.map((s) => `<option value="${s.id}" ${s.id === m.siteId ? 'selected' : ''}>${s.name} · ${s.co}</option>`).join('')}</select></div>
  <div class="grid2c"><div class="field"><span class="field-label">Min altitude</span><label class="input input-num"><input type="number" data-live="1" data-xc="simalt" value="${m.alt}"><span class="suffix">°</span></label></div><div class="field"><span class="field-label">Darkness</span><select class="input" data-xc="simdark">${Object.keys(K.DARKS).map((d) => `<option ${d === m.dark ? 'selected' : ''}>${d}</option>`).join('')}</select></div></div>
  <label class="check row3"><input type="checkbox" data-xc="simmoon" ${m.moonAware ? 'checked' : ''}><span>Count Moon-free time only ${help('Time with the Moon up counts only when the Target is at least the per-band minimum Moon separation away.')}</span></label></aside>`;
  const lead = res[0] ? `<div class="lead3"><span class="pill">${tdot(res[0].t)}${res[0].t.n}</span><span>Best night <b>${K.dlabel(res[0].bn.date, { nodow: false })}</b> · ${K.hrs(res[0].bn.h)} above ${m.alt}° · Moon ${Math.round(res[0].bn.sk.N.illum * 100)} %</span><span class="t-3">${site.name}, ${y}</span></div>` : '';
  const chartCard = `<div class="card3"><header class="card3-h">${sm('activity')}<h2>Hours above ${m.alt}° per month</h2><span class="grow3"></span><span class="ckey">${res.map((r) => `<span>${tdot(r.t)}${r.t.n}</span>`).join('')}</span></header><div class="card3-b">${res.length ? barChart(res) : '<div class="t-3" style="padding:16px">Select at least one Target.</div>'}</div></div>`;
  const list = `<div class="card3"><header class="card3-h">${sm('sort')}<h2>Ranking</h2><span class="cnt3">${res.length}</span></header><div class="card3-b"><table class="tbl dense"><thead><tr><th style="width:36px" class="num">#</th><th style="width:200px">Target</th><th style="width:120px">Best season</th><th style="width:160px">Best night</th><th class="num" style="width:90px">That night</th><th class="num" style="width:90px">Per year</th><th class="num" style="width:70px">Max alt.</th><th style="width:200px"></th></tr></thead><tbody>${res.map((r, i) => `<tr><td class="num">${i + 1}</td><td>${tdot(r.t)}<b>${r.t.n}</b> <span class="t-3">${r.t.long}</span></td><td>${rng(r.top)}</td><td>${K.dlabel(r.bn.date, { nodow: false })} <span class="t-3">${moonSvg(r.bn.sk.N.illum, r.bn.sk.N.waxing)} ${Math.round(r.bn.sk.N.illum * 100)} %</span></td><td class="num">${K.hrs(r.bn.h)}</td><td class="num">${Math.round(r.tot)} h</td><td class="num">${r.peak}°</td><td><span class="row3"><button class="btn btn-sm" data-x="simgo" data-arg="${r.t.id}:${r.bn.date}">${sm('calendar')}View night</button><button class="btn btn-sm" data-x="simplan" data-arg="${r.t.id}:${r.bn.date}">${sm('plus')}Plan it</button></span></td></tr>`).join('')}</tbody></table></div></div>`;
  const tabs = `<div class="tabs" role="tablist"><a class="tab" role="tab" href="#/targets/catalogue" aria-selected="false">Catalogue</a><a class="tab" role="tab" href="#/targets/simulator" aria-selected="true">Simulator</a></div>`;
  return shell3(P, 'targets', 'Targets', '', `<div class="sim3">${ctl}<div class="simres scr3">${lead}${chartCard}${list}</div></div>`, { tabs });
}

/* ---------- Target page (WP-4): visibility, reminders, sessions per night, Project ---------- */
S.rem = { m1: [{ alt: 30, moon: 60 }] };
function tpage(P) {
  const id = location.hash.split('/')[2].slice(2), t = K.TBY[id], site = siteOf(), crit = { ...S.crit, min: 0, moonless: false };
  if (!t) return shell3(P, 'targets', 'Targets', '', `<div class="state3">${emptyState('targets', 'Target not found', '<a class="btn btn-sm" href="#/targets/catalogue">Back to Targets</a>')}</div>`);
  const sk = K.sky(t, S.date, site, crit), cap = K.captured(id), proj = S.projects[id], rem = S.rem[id] || [];
  const start = K.addDays(S.date, -K.dow(S.date));
  const cells = Array.from({ length: 35 }, (_, i) => { const d = K.addDays(start, i), s = K.sky(t, d, site, crit); return `<button class="cal-d${d === S.date ? ' is-today' : ''}" data-x="tpday" data-arg="${d}" data-tip="${esc(K.moonTip(s.N, s.sep))}"><span class="cal-top"><span class="cal-n">${K.dparts(d).d}</span>${moonSvg(s.N.illum, s.N.waxing)}</span><span class="cal-hours">${s.hours ? K.hrs(s.hours) : '–'}</span><span class="cal-bar" style="width:${Math.round((Math.min(s.hours, 12) / 12) * 100)}%"></span></button>`; }).join('');
  const nights = {};
  SESSIONS.filter((s) => s.t === id && s.state !== 'stack').forEach((s) => { (nights[s.night] ||= []).push(s); });
  /* One row per session so the Target match column lines up with the one on Sessions (same header, same icons). */
  const sess = Object.entries(nights).map(([n, l]) => l.map((s, i) => `<tr><td>${i ? '' : n}</td><td>${fl(s.f)} <span class="t-3">${s.exp} s${s.fr ? ' · ' + s.fr : ''}</span></td><td class="num">${K.fmtM(mins(s))}</td><td class="c-ev">${evi(s.ev, s.src)}</td></tr>`).join('')).join('');
  const body = `<div class="tpg scr3"><div class="tp-lead"><div><div class="t-page-title">${t.n} <span class="t-3">${t.long}</span></div><div class="t-meta">${t.type} · ${t.con} · mag ${t.mag.toFixed(1)} · ${t.size}′</div></div><span class="grow3"></span>${proj ? `<a class="status" href="#/project/tabs">${sm('projects')}${esc(proj)}</a>` : `<button class="btn btn-sm" data-x="np" data-arg="${id}">${sm('plus')}New project…</button>`}<button class="btn btn-sm" data-x="plantg" data-arg="${id}">${sm('calendar')}Add to plan</button></div>
  ${sec3('Visibility', `${dateBar('date')}${timeBar()}`, `<div class="t-meta">${K.dlabel(S.date)} · ${site.name} · alt. ${K.hhmm(NOWH())} ${Math.round(K.altAtHour(sk, NOWH()))}° · <span data-tip="${esc(K.moonTip(sk.N, sk.sep))}">Moon ${Math.round(sk.sep)}° away, ${Math.round(sk.N.illum * 100)} %</span></div>${chart(t, S.date, { crit, sk, w: 720, h: 230, at: NOWH() })}${chartKey()}<h3 class="sub3">Window hours, 5 weeks</h3><div class="cal tcal">${['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'].map((n) => `<div class="cal-h">${n}</div>`).join('')}${cells}</div>`)}
  ${sec3('Reminders', '<button class="btn btn-sm" data-x="remnew" data-arg="' + id + '">' + sm('plus') + 'New reminder…</button>', rem.map((r, i) => `<div class="remrow">${sm('bell')}<span>When above ${r.alt}° in the dark and the Moon is at least ${r.moon}° away</span><button class="btn btn-quiet btn-icon btn-sm" data-x="remdel" data-arg="${id}:${i}" aria-label="Delete reminder">${sm('x')}</button></div>`).join('') || '<span class="t-3">None</span>')}
  ${sec3('Sessions per night', `<span class="t-meta">${cap.n} sessions · ${K.fmtM(cap.total)}</span>`, sess ? `<table class="tbl dense tbl-plain"><thead><tr><th style="width:110px">Night</th><th>Session</th><th class="num" style="width:76px">Integr.</th><th style="width:110px">Target match</th></tr></thead><tbody>${sess}</tbody></table>` : emptyState('sessions', 'No sessions yet'))}</div>`;
  return shell3(P, 'targets', 'Targets', `<a class="btn btn-sm" href="#/targets/catalogue">${sm('chevron-left')}Targets</a>`, body);
}
const sec3 = (title, action, body) => `<section class="tp-sec"><header class="card3-h flat"><h2>${title}</h2><span class="grow3"></span>${action}</header><div class="tp-b">${body}</div></section>`;
H.tpday = (d) => { S.date = d; };
H.remnew = (id) => { S.dlg = { kind: 'rem', id, alt: 30, moon: 60 }; };
H.remdel = (a) => { const [id, i] = a.split(':'); S.rem[id].splice(+i, 1); };
H.remok = () => { const d = S.dlg; (S.rem[d.id] ||= []).push({ alt: d.alt, moon: d.moon }); S.dlg = null; toast('Reminder added'); };
HC.remalt = (v) => { S.dlg.alt = Math.max(0, +v || 0); return 'quiet'; };
HC.remmoon = (v) => { S.dlg.moon = Math.max(0, +v || 0); return 'quiet'; };
DLG.rem = (d) => `<div class="scrim"><div class="dialog dialog-s" role="dialog" aria-modal="true" aria-label="New reminder"><div class="dialog-head"><div class="titles"><h2>New reminder</h2><p class="t-meta">${K.TBY[d.id].n}</p></div><button class="btn btn-quiet btn-icon btn-sm" data-x="dlgx" aria-label="Close">${sm('x')}</button></div>
<div class="dialog-body" style="display:flex;flex-direction:column;gap:12px"><div class="field"><span class="field-label">Above</span><label class="input input-num"><input type="number" data-xc="remalt" value="${d.alt}"><span class="suffix">°</span></label></div><div class="field"><span class="field-label">Moon at least</span><label class="input input-num"><input type="number" data-xc="remmoon" value="${d.moon}"><span class="suffix">° away</span></label></div></div>
<div class="dialog-foot"><button class="btn" data-x="dlgx">Cancel</button><button class="btn btn-primary" data-x="remok">Create</button></div></div></div>`;
VIEW.targets = (P, v) => (v === 'simulator' ? simulator(P) : v === 'page' ? tpage(P) : catalogue(P, v));

/* ---------- handlers ---------- */
const kcrit = (v) => (location.hash.includes('project') ? S.tg.critP : S.tg.crit0);
HC.crit = (val, el, arg) => { const c = kcrit(); c[arg] = el.type === 'number' ? Math.max(0, +val || 0) : val; };
H.critreset = (k) => { const c = kcrit(); c[k] = LIB[k]; };
HC.tsearch = (v) => { S.tg.search = v; };
HC.site = (v) => { S.siteId = v; };
H.band = (b) => { S.tg.bands.has(b) ? S.tg.bands.delete(b) : S.tg.bands.add(b); };
H.bandclear = () => S.tg.bands.clear();
H.favonly = () => { S.tg.f.fav = !S.tg.f.fav; };
H.showmiss = () => { S.tg.hideMiss = !S.tg.hideMiss; };
H.tsel = (id) => { S.tg.sel = S.tg.sel === id || !id ? null : id; };
H.fclear = (k) => { S.tg.f[k] = k === 'fav' ? false : ''; };
H.fclearall = () => { S.tg.f = { type: '', con: '', mag: '', size: '', altNow: '', season: '', proj: '', fav: false, data: '' }; };
H.np = (id) => newProject(id);
H.noop = () => {};
H.addtgt = () => toast('Add Target opens the catalogue search (not built)');
H.plantg = (id) => { addPlan(id, S.date); toast(`${K.TBY[id].n} planned for ${K.dlabel(S.date, { nodow: true })}`); };
H.simfor = (id) => { S.sim.ids = new Set([id, ...[...S.sim.ids].slice(0, 3)]); };
H.rowmenu = (id, el) => openPop('rowmenu', el, { id }, 220);
POP.rowmenu = (p) => { const t = K.TBY[p.id]; return `<div class="menu3"><div class="menu-label">${t.n}</div><button class="menu-item" data-x="np" data-arg="${t.id}">${sm('plus')}New project…</button><button class="menu-item" data-x="plantg" data-arg="${t.id}">${sm('calendar')}Add to plan on ${K.dlabel(S.date, { nodow: true })}</button><a class="menu-item" href="#/planner/timeline" data-x="plnfor" data-arg="${t.id}">${sm('targets')}Show in Planner</a><a class="menu-item" href="#/targets/simulator" data-x="simfor" data-arg="${t.id}">${sm('sliders')}Simulate</a><button class="menu-item" data-x="fav" data-arg="${t.id}">${sm('star')}${S.favs.has(t.id) ? 'Remove from favourites' : 'Favourite'}</button><button class="menu-item" data-x="tsel" data-arg="${t.id}">${sm('info')}Details</button></div>`; };
H.fpop = (a, el) => openPop('fpop', el, {}, 300);
POP.fpop = () => { const f = S.tg.f, sel = (k, opts, lbl) => `<div class="field"><span class="field-label">${lbl}</span><select class="input" data-xc="fset" data-arg="${k}"><option value="">Any</option>${opts.map((o) => `<option value="${Array.isArray(o) ? o[0] : o}" ${(Array.isArray(o) ? o[0] : o) === f[k] ? 'selected' : ''}>${Array.isArray(o) ? o[1] : o}</option>`).join('')}</select></div>`, num = (k, lbl, u) => `<div class="field"><span class="field-label">${lbl}</span><label class="input input-num"><input type="number" data-live="1" data-xc="fset" data-arg="${k}" value="${f[k]}" placeholder="Any"><span class="suffix">${u}</span></label></div>`;
  return `<div class="fform">${sel('type', TYPES, 'Type')}${sel('con', CONS, 'Constellation')}${num('mag', 'Magnitude at most', '')}${num('size', 'Size at least', '′')}${num('altNow', `Altitude at ${K.hhmm(NOWH())} at least`, '°')}${sel('season', ['Spring', 'Summer', 'Autumn', 'Winter'], 'Season (opposition)')}${sel('proj', [['yes', 'In a project'], ['no', 'Not in a project']], 'Project')}${sel('data', [['yes', 'Has data'], ['no', 'No data']], 'Data')}<label class="check row3"><input type="checkbox" data-xc="fset" data-arg="fav" ${f.fav ? 'checked' : ''}><span>Favourites only</span></label></div>`; };
HC.fset = (v, el, arg) => { S.tg.f[arg] = arg === 'fav' ? !!v : v; return el.type === 'number' ? undefined : undefined; };
H.simtg = (id) => { S.sim.ids.has(id) ? S.sim.ids.delete(id) : S.sim.ids.add(id); };
H.simall = () => { S.sim.ids = new Set(K.TG.map((t) => t.id)); };
H.simnone = () => S.sim.ids.clear();
H.simfav = () => { S.sim.ids = new Set(S.favs); };
HC.simsite = (v) => { S.sim.siteId = v; };
HC.simalt = (v) => { S.sim.alt = Math.max(0, Math.min(80, +v || 0)); };
HC.simdark = (v) => { S.sim.dark = v; };
HC.simmoon = (v) => { S.sim.moonAware = v; };
H.simgo = (a) => { const [id, d] = a.split(':'); S.date = d; S.tg.sel = id; S.tg.search = ''; S.tg.hideMiss = false; location.hash = '#/targets/catalogue'; };
H.simplan = (a) => { const [id, d] = a.split(':'); addPlan(id, d); toast(`${K.TBY[id].n} planned for ${K.dlabel(d, { nodow: true })}`); };
H.plnfor = (id) => { S.pl.ids.add(id); };
