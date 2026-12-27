/* Iterations 6 and 7: #/home/alt3b, Home by Project.
   Two columns (main, side) hold five sections: Projects, To do, Dismissed suggestions (only when there are some), Tonight, Next nights.
   Rearrange mode (off by default) moves any section inside a column or to the other column, by pointer drag, buttons or the keyboard.
   Projects and Tonight show a capped number of rows with Show more / Show less. The sky numbers come from the mock's own sky model
   (sky3.js): fixture data, not real astronomy. */
import { S, H, VIEW, POP, LAYERS, K, sm, ic, btn, fl, shell3, chart, moonSvg, openPop, repaintAll } from './core3.js';
import { goHash, act, goalBar } from './home3.js';
import { newMatchOn } from './status6.js';
import { openProjects } from './projects7.js';

if (!document.getElementById('home6css')) { const l = document.createElement('link'); l.id = 'home6css'; l.rel = 'stylesheet'; l.href = 'home6.css'; document.head.appendChild(l); }
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const rd = (k, d) => { try { const v = localStorage.getItem(k); return v ? JSON.parse(v) : d; } catch (e) { return d; } };
const wr = (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch (e) { /* private mode */ } };

/* ---------- state kept in the mock: layout, dismissed suggestions, calendar view ---------- */
const DEFAULT = { main: ['projects', 'todo', 'dismissed'], side: ['tonight', 'calendar'] };
const IDS = [...DEFAULT.main, ...DEFAULT.side];
const TITLE = { projects: 'Projects', todo: 'To do', dismissed: 'Dismissed suggestions', tonight: 'Tonight', calendar: 'Next nights' };
const COLNAME = { main: 'main column', side: 'side column' };
function normLay(l) {
  const out = { main: [], side: [] }, seen = new Set();
  for (const c of ['main', 'side']) for (const id of (l && Array.isArray(l[c]) ? l[c] : [])) if (IDS.includes(id) && !seen.has(id)) { out[c].push(id); seen.add(id); }
  for (const c of ['main', 'side']) for (const id of DEFAULT[c]) if (!seen.has(id)) { out[c].push(id); seen.add(id); }
  return out;
}
const H6 = { rearr: false, undo: null, lay: normLay(rd('pv-home7-layout', null)), dismiss: rd('pv-home6-dismiss', {}), cal: rd('pv-home6-cal', 'week'), pin: null, month: K.TODAY.slice(0, 7), exp: {} };
const isDefault = () => JSON.stringify(H6.lay) === JSON.stringify(DEFAULT);
const colOf = (id) => (H6.lay.main.includes(id) ? 'main' : 'side');
/* caps: how many rows show before "Show more" */
const CAPS = { projects: 4, tonight: 4 };
const GOODMIN = 5; /* good night: at least 5 of the 12 open Projects are good */

/* ---------- fixtures (Projects, to do) ---------- */
const PRJ = openProjects().map((p) => ({ ...p, nb: () => (p.nb ? goHash(p.nb[0], p.nb[1]) : btn('Open in Siril', 'noop', { k: 'btn-sm' })) }));
const matchIds = (p) => [...p.match, ...(p.id === 'm1' && newMatchOn() ? ['s-new'] : [])];
const shown = (p) => { const d = H6.dismiss[p.id]; return matchIds(p).filter((id) => !d || !d.ids.includes(id)); };
const TODO = [
  ['Import', 'sd-card', 'DWARF 3 card', '52 FITS files not yet imported · connected 18:31', () => act('Review import…', 'pipe', 'review'), 0],
  ['Sort', 'telescope', 'Save rig APO 120 + ASI2600MM Pro', 'Blocks Target confirmation for 11 sessions of M 33 and NGC 7293', () => act('Save rig', 'push', 'saverig', { k: 'btn-primary' }), 1],
  ['Calibrate', 'calibration', 'NGC 7293 · SII · 8 Dec 2024 has no flats', 'Ha and OIII flats exist', () => goHash('Choose flats…', '#/calibration/split'), 1],
  ['Calibrate', 'calibration', '11 raw flat sets to stack', 'ASI2600MM 8 · Poseidon-C PRO 2 · Dwarf 3 1', () => `<button class="btn btn-sm" data-x="wbhome">${sm('files')}Stack…</button>`, 0],
];

/* ---------- sky: Tonight and the nights ahead ---------- */
const CRIT = { alt: 30, dark: 'Astronomical', min: 60, moonless: false };
const ST = () => K.SITES[0];
const hh = K.hhmm;
function tonight() {
  const st = ST(), d = K.TODAY, N = K.night(d, st), ad = N.dark.Astronomical;
  const prj = (t) => PRJ.find((p) => p.t === t.id);
  const rs = K.TG.map((t) => { const sk = K.sky(t, d, st, CRIT); return { t, sk, lv: targetLv(t, N, sk, prj(t)) }; }).filter((r) => r.sk.win && r.lv !== 'poor').sort((a, b) => b.sk.longest - a.sk.longest);
  rs.sort((a, b) => (prj(b.t) ? 1 : 0) - (prj(a.t) ? 1 : 0) || b.sk.longest - a.sk.longest);
  return { st, d, N, ad, rs, prj };
}
const winTxt = (sk) => `${hh(sk.win[0])}–${hh(sk.win[1])}`;
const QC = {};
/* Same rule as the app's band grading (crates/platevault-model workflow_settings.rs MoonAvoidanceCurve::min_separation_deg, via K.minSep):
   a filter suits when the Target is at least distance / (1 + (age / width)^2) degrees from the Moon.
   Good: 2 h or more and every filter of the unfinished goals suits. Fair: 1 h or more and at least one filter suits. Poor: anything else. */
const filtersOf = (p) => { const fs = [...new Set(p.goals.map((g) => g[0]))], open = fs.filter((f) => p.goals.some((g) => g[0] === f && g[3] > g[2])); return open.length ? open : fs; };
const bandOf = (f) => (K.CURVE[f] ? f : 'L'); /* Astro and other broadband names use the LRGB curve */
const suitsF = (N, f, sep) => sep >= K.minSep(N, bandOf(f));
function grade(N, sk, fs) {
  const ok = fs.filter((f) => suitsF(N, f, sk.sep)).length;
  return sk.hours >= 2 && ok === fs.length ? 'good' : sk.hours >= 1 && ok > 0 ? 'fair' : 'poor';
}
function qual(p, d) {
  const k = p.id + d; if (QC[k]) return QC[k];
  const N = K.night(d, ST()), sk = K.sky(K.TBY[p.t], d, ST(), CRIT);
  return (QC[k] = { lv: grade(N, sk, filtersOf(p)), hrs: sk.hours, sep: sk.sep, win: sk.win });
}
/* a Target with no Project: judged on any band, so only a Moon-blocked or too-short night is poor */
const targetLv = (t, N, sk, p) => (p ? qual(p, N.date).lv : grade(N, sk, K.BANDS.filter((f) => suitsF(N, f, sk.sep)).length ? [K.BANDS.find((f) => suitsF(N, f, sk.sep))] : ['L']));
const LV = { good: 'Good', fair: 'Fair', poor: 'Poor' };
const dot = (lv) => `<svg class="h6dot lv-${lv}" viewBox="0 0 10 10" aria-hidden="true">${lv === 'good' ? '<circle cx="5" cy="5" r="4.5"/>' : lv === 'fair' ? '<circle class="r" cx="5" cy="5" r="4"/><path d="M5 1a4 4 0 0 0 0 8z"/>' : '<circle class="r" cx="5" cy="5" r="4"/>'}</svg>`;
const NI = {};
function nightInfo(d) {
  if (NI[d]) return NI[d];
  const N = K.night(d, ST()), ad = N.dark.Astronomical, qs = PRJ.map((p) => ({ p, ...qual(p, d) })), good = qs.filter((q) => q.lv === 'good').length;
  return (NI[d] = { d, N, ad, qs, good, isGood: good >= GOODMIN });
}
const nightPop = (n, id) => `<span class="h6pop" role="tooltip" id="${id}"><b>${K.dlabel(n.d)} · Moon ${Math.round(n.N.illum * 100)} %</b><span class="t-meta">Dark ${n.ad ? `${hh(n.ad[0])}–${hh(n.ad[1])}` : 'none'} · ${n.good} of ${PRJ.length} Projects good${n.isGood ? ' · good imaging night' : ''}</span>${n.qs.filter((q) => q.lv !== 'poor').map((q) => `<span class="h6pr">${dot(q.lv)}<span class="trunc">${esc(q.p.name)}</span><i>${LV[q.lv]}${q.win ? ` · ${winTxt({ win: q.win })} · ${Math.round(q.sep)}° from Moon` : ''}</i></span>`).join('') || '<span class="t-meta">No Project suits this night.</span>'}<span class="t-meta">Click to pin the list. Fixture data from the mock's sky model</span></span>`;
const pinBtn = (n, pop) => `<button class="h6pinb" data-x="h6pin" data-arg="${n.d}" aria-describedby="${pop}" aria-pressed="${H6.pin === n.d}" aria-label="${nightLabel(n)}. Pin the list of Targets for this night"></button>`;
const pinned = () => {
  if (!H6.pin || H6.pin < K.TODAY) return '';
  const n = nightInfo(H6.pin), rows = n.qs.filter((q) => q.lv !== 'poor');
  const li = rows.map((q) => `<li class="h6pl"><a class="h6tlink" href="#/targets/t-${q.p.t}">${dot(q.lv)}<span class="trunc"><b>${K.TBY[q.p.t].n}</b> <small>${esc(q.p.name)}</small></span></a><span class="win ${q.lv === 'fair' ? 'warn3' : ''}">${q.win ? winTxt({ win: q.win }) : ''}<small>${Math.round(q.sep)}° from Moon</small></span></li>`).join('');
  return `<div class="h6pin" role="region" aria-label="Targets on ${K.dlabel(n.d)}"><div class="h6pin-h"><b>${K.dlabel(n.d)}</b><span class="t-meta">Moon ${Math.round(n.N.illum * 100)} % · ${rows.length} of ${PRJ.length} Projects suit</span><span class="grow3"></span><button class="btn btn-quiet btn-sm" data-x="h6pin" data-arg="${n.d}">${sm('x')}Unpin</button></div>${rows.length ? `<ul class="h6pl-l">${li}</ul>` : '<div class="t-meta">No Project suits this night.</div>'}</div>`;
};
const nightLabel = (n) => `${K.dlabel(n.d)}, Moon ${Math.round(n.N.illum * 100)} %, ${n.good} of ${PRJ.length} Projects good${n.isGood ? ', good imaging night' : ''}`;
function weekCal() {
  return `<ul class="h6week">${Array.from({ length: 7 }, (_, i) => nightInfo(K.addDays(K.TODAY, i))).map((n, i) => `<li class="h6n${n.isGood ? ' is-good' : ''}${i === 0 ? ' is-today' : ''}${H6.pin === n.d ? ' is-pinned' : ''}">${pinBtn(n, 'h6np' + i)}<span class="h6d">${K.dlabel(n.d).replace(/^(\w+) (\d+) (\w+)$/, '$1 $2')}</span>${moonSvg(n.N.illum, n.N.waxing)}<span class="h6dots">${n.qs.map((q) => dot(q.lv)).join('')}</span><b class="h6c">${n.good}/${PRJ.length}</b>${nightPop(n, 'h6np' + i)}</li>`).join('')}</ul>`;
}
const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const ymd = (y, m, d) => `${y}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`;
function monthCal() {
  const [y, m] = H6.month.split('-').map(Number), first = (new Date(Date.UTC(y, m - 1, 1)).getUTCDay() + 6) % 7, len = new Date(Date.UTC(y, m, 0)).getUTCDate();
  const weeks = Math.ceil((first + len) / 7), cells = [];
  for (let i = 0; i < weeks * 7; i++) {
    const day = i - first + 1;
    if (day < 1 || day > len) { cells.push('<span class="h6m is-out" aria-hidden="true"></span>'); continue; }
    const d = ymd(y, m, day), N = K.night(d, ST());
    if (d < K.TODAY) { cells.push(`<span class="h6m is-past" aria-label="${K.dlabel(d)}, past"><span class="h6d">${day}</span>${moonSvg(N.illum, N.waxing)}</span>`); continue; }
    const n = nightInfo(d);
    cells.push(`<span class="h6m${n.isGood ? ' is-good' : ''}${d === K.TODAY ? ' is-today' : ''}${H6.pin === d ? ' is-pinned' : ''}">${pinBtn(n, 'h6mp' + day)}<span class="h6top"><span class="h6d">${day}</span>${moonSvg(n.N.illum, n.N.waxing)}</span><span class="h6dots">${n.qs.map((q) => dot(q.lv)).join('')}</span>${nightPop(n, 'h6mp' + day)}</span>`);
  }
  const rows = Array.from({ length: weeks }, (_, w) => `<div class="h6wk">${cells.slice(w * 7, w * 7 + 7).join('')}</div>`).join('');
  const cur = H6.month === K.TODAY.slice(0, 7);
  return `<div class="h6month"><div class="h6mnav"><button class="btn btn-quiet btn-icon btn-sm" data-x="h6mon" data-arg="-1" aria-label="Previous month">${sm('chevron-left')}</button><b class="h6mt" aria-live="polite">${MONTHS[m - 1]} ${y}</b><button class="btn btn-quiet btn-icon btn-sm" data-x="h6mon" data-arg="1" aria-label="Next month">${sm('chevron-right')}</button>${cur ? '' : '<button class="btn btn-quiet btn-sm" data-x="h6mon" data-arg="0">Today</button>'}</div><div class="h6dow" aria-hidden="true">${['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'].map((x) => `<span>${x}</span>`).join('')}</div><div class="h6mgrid" role="group" aria-label="${MONTHS[m - 1]} ${y}">${rows}</div></div>`;
}
const calLegend = () => `<div class="h6leg t-meta">${[['good', 'Good'], ['fair', 'Fair'], ['poor', 'Poor']].map(([l, t]) => `<span>${dot(l)}${t}</span>`).join('')}<span class="h6c-leg">${H6.cal === 'week' ? 'Good Projects per night' : 'One marker per Project'}</span></div>`;

/* narrowband and broadband filters, and what the Moon does to each tonight */
function filterInfo(p, sk, N) {
  const pct = Math.round(N.illum * 100), sep = Math.round(sk.sep), suit = (f) => suitsF(N, f, sk.sep);
  const bb = suit('L'), nb = ['Ha', 'OIII', 'SII'].some(suit);
  const head = bb ? `Moon ${pct} % at ${sep}°: broadband and narrowband both suit tonight.` : nb ? `Moon ${pct} % at ${sep}°: narrowband suits tonight, broadband (needs ${K.minSep(N, 'L')}°) is washed out.` : `Moon ${pct} % at ${sep}°: too close for every filter tonight.`;
  const fs = p ? [...new Set(p.goals.map((g) => g[0]))] : [];
  const left = (f) => p.goals.filter((g) => g[0] === f).reduce((a, g) => a + Math.max(0, g[3] - g[2]), 0);
  const rows = fs.map((f) => { const m = left(f); return `<span class="h6fr">${fl(f)}<span class="${suit(f) ? '' : 'warn3'}">${suit(f) ? sm('check') + 'Suits tonight' : sm('warning') + 'Better another night'}</span><i>${m ? `${(m / 60).toFixed(1)} h left` : 'goal reached'}</i></span>`; }).join('');
  return `<span class="h6flt"><b>Filters tonight</b><span class="t-meta">${head}</span>${rows ? `<span class="h6frs">${rows}</span>` : '<span class="t-meta">No Project for this Target.</span>'}</span>`;
}

/* ---------- section bodies ---------- */
function projRow(p) {
  const sh = shown(p), n = sh.length;
  const sug = n ? `<div class="h6sug"><span>${n} ${n === 1 ? 'session matches' : 'sessions match'}</span><button class="btn btn-quiet btn-sm" data-x="h6dismiss" data-arg="${p.id}" aria-label="Dismiss the suggestion for ${esc(p.name)}">${sm('x')}Dismiss</button></div>` : '';
  return `<div class="h6p"><div class="h6p-top"><div class="pmain"><div class="row-title"><a href="#/project/tabs" style="color:inherit">${esc(p.name)}</a></div><div class="row-sub t-meta">${esc(p.sub)} · ${p.last}</div></div><div class="h6p-act">${p.nb()}${n ? goHash(`Add to ${esc(p.name)}…`, '#/addsessions/d') : ''}</div></div><div class="goalsd">${p.goals.map(goalBar).join('')}</div>${sug}</div>`;
}
const more = (id, total) => (total > CAPS[id] ? `<button class="btn btn-quiet btn-sm h6more" data-x="h6exp" data-arg="${id}" aria-expanded="${!!H6.exp[id]}">${sm(H6.exp[id] ? 'chevron-up' : 'chevron-down')}${H6.exp[id] ? 'Show less' : `Show ${total - CAPS[id]} more`}</button>` : '');
const SEC = {
  projects: () => {
    const D = tonight(), up = new Set(D.rs.map((r) => r.t.id));
    const ranked = [...PRJ].sort((a, b) => (up.has(a.t) ? 0 : 1) - (up.has(b.t) ? 0 : 1) || a.days - b.days), vis = H6.exp.projects ? ranked : ranked.slice(0, CAPS.projects);
    return { icon: 'projects', title: 'Projects', count: `${PRJ.length} open`, action: goHash(`See all ${PRJ.length} Projects`, '#/projects/list', { k: 'btn-quiet' }), body: `<div class="h6pgrid">${vis.map(projRow).join('')}</div>${more('projects', ranked.length)}` };
  },
  todo: () => ({ icon: 'folder', title: 'To do', count: TODO.length, action: '', body: `<ul class="rows3 h5rows">${TODO.map(([stage, i, t, s, b, w]) => `<li class="${w ? 'is-warn' : ''}"><span class="stg">${stage}</span>${ic(i)}<div class="rm"><div class="row-title">${t}</div><div class="row-sub">${s}</div></div>${b()}</li>`).join('')}</ul>` }),
  dismissed: () => {
    const rows = PRJ.filter((p) => H6.dismiss[p.id]);
    if (!rows.length) return null;
    return { icon: 'eye', title: 'Dismissed suggestions', count: rows.length, action: '', body: `<ul class="rows3 h5rows notag">${rows.map((p) => { const nw = shown(p).length; return `<li>${ic('projects')}<div class="rm"><div class="row-title">${esc(p.name)}</div><div class="row-sub">${H6.dismiss[p.id].ids.length} dismissed on ${H6.dismiss[p.id].at}${nw ? ` · ${nw} new ${nw === 1 ? 'match' : 'matches'} shown above` : ''}</div></div><button class="btn btn-sm" data-x="h6restore" data-arg="${p.id}">Restore</button></li>`; }).join('')}</ul>` };
  },
  tonight: () => {
    const D = tonight(), crit = CRIT;
    const lead = `<div class="tonight-lead">${moonSvg(D.N.illum, D.N.waxing)}<div><div class="t-strong">Moon ${Math.round(D.N.illum * 100)} %${D.N.moonUp.length ? `, up ${hh(D.N.moonUp[0][0])}–${hh(D.N.moonUp[D.N.moonUp.length - 1][1])}` : ''}</div><div class="t-meta">Dark ${hh(D.ad[0])}–${hh(D.ad[1])}</div></div></div>`;
    const vis = H6.exp.tonight ? D.rs : D.rs.slice(0, CAPS.tonight);
    const rows = vis.map(({ t, sk, lv }, i) => { const p = D.prj(t); return `<li class="h6t"><a class="h6tlink" href="#/targets/t-${t.id}" aria-describedby="h6tp${i}"><span class="trunc"><b>${esc(p ? p.name : t.n)}</b>${p ? `<small>${t.n}</small>` : ''}</span></a><span class="win ${lv === 'fair' ? 'warn3' : ''}">${winTxt(sk)}</span><span class="h6pop h6pop-t" role="tooltip" id="h6tp${i}"><b>${esc(p ? p.name : t.n)} · ${t.n} ${esc(t.long)}</b><span class="chwrap">${chart(t, D.d, { mini: true, sk, crit })}</span><span class="t-meta">${LV[lv]} · window ${winTxt(sk)} · ${sk.longest.toFixed(1)} h · ${Math.round(sk.sep)}° from Moon</span>${filterInfo(p, sk, D.N)}</span></li>`; }).join('');
    return { icon: 'moon', title: 'Tonight', count: '', action: goHash('Planner', '#/planner/timeline', { k: 'btn-quiet' }), body: `${lead}<ul class="h6tl">${rows}</ul>${more('tonight', D.rs.length)}` };
  },
  calendar: () => ({ icon: 'calendar', title: 'Next nights', count: '', action: `<span class="seg seg-sm" role="group" aria-label="Calendar view">${[['week', '7 nights'], ['month', 'Month']].map(([k, l]) => `<button data-x="h6cal" data-arg="${k}" aria-pressed="${H6.cal === k}">${l}</button>`).join('')}</span>`, body: `${H6.cal === 'week' ? weekCal() : monthCal()}${calLegend()}${pinned()}` }),
};
function section(id, i, n) {
  const s = SEC[id](); if (!s) return '';
  const c = colOf(id), other = c === 'main' ? 'side' : 'main';
  const mv = H6.rearr ? `<button class="btn btn-quiet btn-icon btn-sm h6h" data-h6h="${id}" aria-label="Move ${s.title}. Up or Down arrow reorders, Left or Right arrow changes column, or drag." data-tip="Drag, or press an arrow key">${sm('sort')}</button><button class="btn btn-quiet btn-icon btn-sm h6up" data-x="h6mv" data-arg="${id}:-1" aria-label="Move ${s.title} up" ${i === 0 ? 'aria-disabled="true"' : ''}>${sm('chevron-down')}</button><button class="btn btn-quiet btn-icon btn-sm" data-x="h6mv" data-arg="${id}:1" aria-label="Move ${s.title} down" ${i === n - 1 ? 'aria-disabled="true"' : ''}>${sm('chevron-down')}</button><button class="btn btn-quiet btn-icon btn-sm" data-x="h6col" data-arg="${id}" aria-label="Move ${s.title} to the ${COLNAME[other]}">${sm(other === 'side' ? 'chevron-right' : 'chevron-left')}</button>` : '';
  return `<section class="card3 flat3 h5sec h6sec${H6.rearr ? ' is-rearr' : ''}" data-h6sec="${id}"><header class="card3-h">${mv}${sm(s.icon)}<h2>${s.title}</h2>${s.count !== '' ? `<span class="cnt3">${s.count}</span>` : ''}<span class="grow3"></span>${s.action}</header><div class="card3-b">${s.body}</div></section>`;
}
const visible = (c) => H6.lay[c].filter((id) => id !== 'dismissed' || Object.keys(H6.dismiss).length);
const column = (c) => { const ids = visible(c); return `<div class="h6col h6${c}" data-h6col="${c}" ${c === 'main' ? 'id="h6main"' : ''}>${ids.map((id, i) => section(id, i, ids.length)).join('')}${H6.rearr && !ids.length ? '<div class="h6empty t-meta">Drop a section here</div>' : ''}${c === 'main' ? '<div class="sr-only" role="status" aria-live="polite" id="h6live"></div>' : ''}</div>`; };
function alt3b() {
  const bar = H6.rearr ? `<div class="h6rearr" role="status">${sm('sort')}<b>Rearranging sections</b><span class="t-meta">Drag a handle, or use its arrow keys</span><span class="grow3"></span>${isDefault() ? '' : '<button class="btn btn-sm btn-quiet" data-x="h6reset">Reset layout</button>'}<button class="btn btn-sm" data-x="h6done">Done</button></div>` : '';
  const head = `<div class="hd-top h5head"><div style="flex:1;min-width:200px"><div class="t-page-title">Tuesday 22 December</div><div class="t-meta">Backyard</div></div>${btn('New project…', 'push', { arg: 'newproject', i: 'plus' })}<button class="btn btn-quiet btn-icon btn-sm" data-x="h6menu" data-arg="menu" aria-label="Home options" aria-haspopup="menu">${sm('more')}</button></div>`;
  return shell3(S.P5, 'home', 'Home', '', `<div class="h5 h6">${head}${bar}<div class="h5grid h6grid">${column('main')}${column('side')}</div></div>`);
}

/* ---------- actions ---------- */
const save = () => { wr('pv-home7-layout', H6.lay); wr('pv-home6-dismiss', H6.dismiss); wr('pv-home6-cal', H6.cal); };
const live = (t) => { setTimeout(() => { const n = document.getElementById('h6live'); if (n) n.textContent = t; }, 0); };
/* put a section into a column before another section (or at the end) */
function place(id, col, before) {
  const lay = { main: H6.lay.main.filter((x) => x !== id), side: H6.lay.side.filter((x) => x !== id) };
  const i = before ? lay[col].indexOf(before) : -1;
  lay[col].splice(i < 0 ? lay[col].length : i, 0, id); H6.lay = lay; save();
  const pos = visible(col).indexOf(id) + 1;
  live(`${TITLE[id]} moved to position ${pos} in the ${COLNAME[col]}`);
}
const move = (id, dir) => { const c = colOf(id), ids = visible(c), i = ids.indexOf(id), j = i + dir; if (j < 0 || j >= ids.length) return false; place(id, c, dir < 0 ? ids[j] : ids[j + 1]); return true; };
const toCol = (id, col) => { if (colOf(id) === col) return false; const ids = visible(col), i = Math.min(visible(colOf(id)).indexOf(id), ids.length); place(id, col, ids[i]); return true; };
const refocus = (id) => setTimeout(() => document.querySelector(`[data-h6h="${id}"]`)?.focus(), 0);
let undoTimer;
const setUndo = (text, fn) => { H6.undo = { text, fn }; clearTimeout(undoTimer); undoTimer = setTimeout(() => { H6.undo = null; repaintAll(); }, 7000); };
H.h6menu = (a, el) => openPop('h6menu', el, {}, 230);
POP.h6menu = () => `<div class="menu3" role="menu"><button class="menu-item" role="menuitemcheckbox" aria-checked="${H6.rearr}" data-x="h6rearr">${sm('sort')}Rearrange sections${H6.rearr ? '<span class="meta">On</span>' : ''}</button><button class="menu-item" role="menuitem" data-x="h6reset" ${isDefault() ? 'aria-disabled="true"' : ''}>${sm('undo')}Reset section layout</button></div>`;
H.h6rearr = () => { H6.rearr = !H6.rearr; S.pop = null; };
H.h6done = () => { H6.rearr = false; };
H.h6reset = () => { if (isDefault()) { S.pop = null; return; } H6.lay = normLay(null); save(); S.pop = null; live('Section layout reset'); };
H.h6mv = (arg) => { const [id, d] = arg.split(':'); if (move(id, Number(d))) setTimeout(() => document.querySelector(`[data-x=h6mv][data-arg="${id}:${d}"]`)?.focus(), 0); };
H.h6col = (id) => { toCol(id, colOf(id) === 'main' ? 'side' : 'main'); setTimeout(() => document.querySelector(`[data-x=h6col][data-arg="${id}"]`)?.focus(), 0); };
H.h6cal = (k) => { H6.cal = k; save(); };
H.h6pin = (d) => { H6.pin = H6.pin === d ? null : d; setTimeout(() => (document.querySelector(`[data-x=h6pin][data-arg="${d}"]`) || document.querySelector('.h6pin'))?.focus?.(), 0); };
H.h6mon = (d) => {
  const n = Number(d), [y, m] = H6.month.split('-').map(Number), t = new Date(Date.UTC(y, m - 1 + n, 1));
  H6.month = n === 0 ? K.TODAY.slice(0, 7) : `${t.getUTCFullYear()}-${String(t.getUTCMonth() + 1).padStart(2, '0')}`;
  setTimeout(() => document.querySelector(`[data-x=h6mon][data-arg="${n === 0 ? 1 : d}"]`)?.focus(), 0);
};
H.h6exp = (id) => { H6.exp[id] = !H6.exp[id]; setTimeout(() => document.querySelector(`[data-x=h6exp][data-arg="${id}"]`)?.focus(), 0); };
H.h6dismiss = (id) => {
  const p = PRJ.find((x) => x.id === id), prev = H6.dismiss[id];
  H6.dismiss[id] = { ids: matchIds(p), at: '22 Dec' }; save();
  setUndo(`Suggestion for ${p.name} dismissed`, () => { if (prev) H6.dismiss[id] = prev; else delete H6.dismiss[id]; save(); });
};
H.h6restore = (id) => { const prev = H6.dismiss[id], p = PRJ.find((x) => x.id === id); delete H6.dismiss[id]; save(); setUndo(`Suggestion for ${p.name} restored`, () => { H6.dismiss[id] = prev; save(); }); };
H.h6undo = () => { const u = H6.undo; H6.undo = null; if (u) u.fn(); };
LAYERS.push(() => (H6.undo ? `<div class="toastbox"><div class="toast">${sm('check')}${esc(H6.undo.text)}<button class="btn btn-sm btn-quiet h6u" data-x="h6undo">Undo</button></div></div>` : ''));

/* keyboard on a drag handle: Up and Down reorder inside the column, Left and Right change column */
document.addEventListener('keydown', (e) => {
  const h = e.target.closest?.('[data-h6h]'); if (!h || !['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(e.key)) return;
  e.preventDefault(); e.stopPropagation();
  const id = h.dataset.h6h;
  const ok = e.key === 'ArrowUp' ? move(id, -1) : e.key === 'ArrowDown' ? move(id, 1) : toCol(id, e.key === 'ArrowRight' ? 'side' : 'main');
  if (ok) { repaintAll(); refocus(id); }
}, true);
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') document.activeElement?.closest?.('.h6n, .h6m, .h6t')?.querySelector?.('a,button')?.blur(); }, true);

/* pointer drag (mouse, pen and touch): the handle follows the pointer, a line shows where the section lands, release drops it.
   Not the HTML5 drag API: Firefox does not start a native drag from a <button>, and the native ghost cannot show the landing line. */
let dg = null;
const clearDrag = () => { document.querySelectorAll('.h6ghost, .h6drop').forEach((n) => n.remove()); document.querySelectorAll('.is-dragging').forEach((n) => n.classList.remove('is-dragging')); document.body.classList.remove('h6dragging'); dg = null; };
function dropTarget(x, y) {
  const el = document.elementFromPoint(x, y), sec = el?.closest?.('[data-h6sec]'), colEl = el?.closest?.('[data-h6col]');
  if (!colEl) return null;
  const col = colEl.dataset.h6col, secs = [...colEl.querySelectorAll('[data-h6sec]')].filter((s) => s.dataset.h6sec !== dg.id);
  let before = null;
  if (sec && sec.dataset.h6sec !== dg.id) { const r = sec.getBoundingClientRect(); before = y < r.top + r.height / 2 ? sec.dataset.h6sec : (secs[secs.indexOf(sec) + 1]?.dataset.h6sec || null); }
  else if (!sec) before = secs.find((s) => y < s.getBoundingClientRect().top + s.getBoundingClientRect().height / 2)?.dataset.h6sec || null;
  else return null;
  return { col, before, colEl, secs };
}
document.addEventListener('pointerdown', (e) => {
  const h = e.target.closest?.('[data-h6h]'); if (!h || e.button !== 0) return;
  dg = { id: h.dataset.h6h, x: e.clientX, y: e.clientY, on: false, t: null };
  try { h.setPointerCapture(e.pointerId); } catch (err) { /* synthetic pointer */ }
});
document.addEventListener('pointermove', (e) => {
  if (!dg) return;
  if (!dg.on) {
    if (Math.hypot(e.clientX - dg.x, e.clientY - dg.y) < 5) return;
    dg.on = true; document.body.classList.add('h6dragging');
    document.querySelector(`[data-h6sec="${dg.id}"]`)?.classList.add('is-dragging');
    const g = document.createElement('div'); g.className = 'h6ghost'; g.textContent = TITLE[dg.id]; document.body.appendChild(g);
    const l = document.createElement('div'); l.className = 'h6drop'; l.hidden = true; document.body.appendChild(l);
  }
  const g = document.querySelector('.h6ghost'), l = document.querySelector('.h6drop'); if (!g || !l) return;
  g.style.left = `${e.clientX + 12}px`; g.style.top = `${e.clientY + 8}px`;
  dg.t = dropTarget(e.clientX, e.clientY);
  if (!dg.t) { l.hidden = true; return; }
  const { colEl, secs, before } = dg.t, cr = colEl.getBoundingClientRect(), ref = before ? secs.find((s) => s.dataset.h6sec === before) : secs[secs.length - 1];
  const y = !ref ? cr.top + 2 : before ? ref.getBoundingClientRect().top - 2 : ref.getBoundingClientRect().bottom + 2;
  l.hidden = false; l.style.left = `${cr.left}px`; l.style.width = `${cr.width}px`; l.style.top = `${y}px`;
});
document.addEventListener('pointerup', () => {
  if (!dg) return;
  const { id, on, t } = dg; clearDrag();
  if (on && t) { place(id, t.col, t.before); repaintAll(); refocus(id); }
});
document.addEventListener('pointercancel', clearDrag);
document.addEventListener('keydown', (e) => { if (dg && e.key === 'Escape') { clearDrag(); e.stopPropagation(); } }, true);

/* popovers: open towards the side that has room, and stay inside the window */
function placePop(e) {
  const host = e.target.closest?.('.h6t, .h6n, .h6m'); const pop = host?.querySelector(':scope > .h6pop'); if (!pop) return;
  pop.classList.remove('pop-r'); pop.style.transform = '';
  const hr = host.getBoundingClientRect(), w = pop.offsetWidth || 270;
  if (hr.left - w - 8 < 0) pop.classList.add('pop-r');
  const pr = pop.getBoundingClientRect(), over = pr.bottom - (innerHeight - 8);
  if (over > 0) pop.style.transform = `translateY(${-Math.min(over, Math.max(0, pr.top - 8))}px)`;
}
document.addEventListener('mouseover', placePop); document.addEventListener('focusin', placePop);

window.PV_FAVS = () => [...S.favs]; /* the Target pickers list favourites first */
const orig = VIEW.home;
VIEW.home = (P, v) => { if (v !== 'alt3b') return orig(P, v); S.P5 = P; return alt3b(); };
