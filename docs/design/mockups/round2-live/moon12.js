/* Iteration 12 (beads astro_plan-hb6s0, astro_plan-x39a3.6).
   1. Moon penalty: number plus continuous ramp, strip under the altitude graph, legend, hover readout, assumed / set / loading / empty / error / not possible.
   2. Settings: Sites (site editor with the Bortle dropdown and SQM override), Moon (ramp stops, limits, per-band curve override, import and export fit), Equipment (filter editor).
   3. "Where else the number appears": Targets chips, one Planner week, Home Tonight.
   Every figure is a fixture taken from the design notes (moon-penalty-design.md C8, filter-passbands-design.md section 5). Nothing here is computed from a model. */
import { shell, sm, esc, paint } from './app.js';
import { regAct, regChg, refocus } from './shared-core.js';

/* ---------------- module state, shared by every pane like lib9's S ---------------- */
const LIM0 = { s1: 1.5, s2: 3, np: 10, floor: 5 };
const OV0 = { L: { on: false, d: 120, w: 10 }, R: { on: false, d: 100, w: 9 }, G: { on: false, d: 100, w: 9 }, B: { on: false, d: 110, w: 10 }, Ha: { on: false, d: 60, w: 7 }, OIII: { on: false, d: 80, w: 8 }, SII: { on: false, d: 70, w: 7 } };
const ST = { lim: { ...LIM0 }, over: JSON.parse(JSON.stringify(OV0)), exp: '', sites: [
  { id: 's1', name: 'Mount Hopper', lat: '40.12', lon: '-110.40', elev: '1850', tz: 'America/Denver', floor: '20', bortle: 4, sqm: '' },
  { id: 's2', name: 'Backyard', lat: '52.10', lon: '4.30', elev: '2', tz: 'Europe/Amsterdam', floor: '15', bortle: null, sqm: '' },
] };

/* ---------------- Bortle table (design C2; ranges from memory in the design, to be confirmed against the spec's cited table) ---------------- */
const BORTLE = [
  /* class, name, SQM range, representative: spec 063 FR-044a and docs/research/bortle-sqm-sources.md ("Choice"); ranges meet at their edges, 8 and 9 share "below 18.0" */
  [1, 'Excellent dark-sky site', '21.75 to 22.0', 21.9], [2, 'Typical truly dark site', '21.6 to 21.75', 21.7], [3, 'Rural sky', '21.3 to 21.6', 21.45],
  [4, 'Rural/suburban transition', '20.3 to 21.3', 20.8], [5, 'Suburban sky', '19.25 to 20.3', 20.0], [6, 'Bright suburban sky', '18.5 to 19.25', 18.9],
  [7, 'Suburban/urban transition', '18.0 to 18.5', 18.25], [8, 'City sky', 'below 18.0', 17.5], [9, 'Inner-city sky', 'below 18.0', 16.5],
];
const bLabel = (n) => { const b = BORTLE[n - 1]; return `Bortle ${b[0]} · ${b[1]} · SQM ${b[2]}`; };
const bRange = (n) => { const r = BORTLE[n - 1][2]; if (r.startsWith('below')) return [16, 18.0]; const [a, b] = r.split(' to ').map(Number); return [a, b]; };
const num = (s) => (String(s).trim() === '' ? NaN : Number(s));
const sqmErr = (s) => { if (String(s).trim() === '') return ''; const v = num(s); return Number.isFinite(v) && v >= 16 && v <= 22.5 ? '' : 'Enter 16.0 to 22.5'; };
function eff(site) {
  const o = num(site.sqm);
  if (!sqmErr(site.sqm) && Number.isFinite(o)) return { v: o, src: 'override', txt: `from the SQM override` };
  if (site.bortle) return { v: BORTLE[site.bortle - 1][3], src: 'bortle', txt: `from Bortle ${site.bortle}` };
  return { v: 20.0, src: 'assumed', txt: 'assumed Bortle 5' };
}

/* ---------------- Moon penalty model fixtures ---------------- */
const NS = 49, T0 = 21 * 60; /* 49 samples, 10 minute steps, 21:00 to 05:00 */
const tm = (i) => { const t = T0 + i * 10; return `${String(Math.floor(t / 60) % 24).padStart(2, '0')}:${String(t % 60).padStart(2, '0')}`; };
const fmtM = (M) => (M >= 10 ? `${Math.round(M)}x` : `${M.toFixed(1)}x`);
const lg = (v) => Math.log(v) / Math.log(ST.lim.np);
/* hourly values 21:00..05:00; the Moon is below the floor before `rise` (sample index), where the cost is 1.0 */
const NIGHTS = {
  A: { title: 'California Nebula · Ha 7 nm', sub: 'Night 1 · Moon 3.7 days from full, rises 22:00', site: 'Mount Hopper', sqm: 21.0, src: 'override', h: [1, 2.2, 2.1, 2.1, 2.1, 2.2, 2.4, 2.6, 2.8], rise: 6, sep: [40, 62], pk: 25, pa: 75 },
  B: { title: 'California Nebula · Ha 7 nm', sub: 'Night 2 · same Moon, darker limit lower', site: 'Backyard', sqm: 19.9, src: 'override', h: [1, 1.47, 1.44, 1.44, 1.44, 1.46, 1.49, 1.58, 1.72], rise: 6, sep: [40, 62], pk: 25, pa: 75 },
  C: { title: 'California Nebula · Ha 7 nm', sub: 'Night 1 · Moon 3.7 days from full', site: 'Backyard', sqm: 20.0, src: 'assumed', h: [1, 1.9, 1.8, 1.8, 1.8, 1.9, 2.0, 2.2, 2.4], rise: 6, sep: [40, 62], pk: 25, pa: 75 },
  D: { title: 'California Nebula · Ha 7 nm', sub: 'Night 1 · Moon 3.7 days from full', site: 'Mount Hopper', sqm: 20.8, src: 'bortle', bort: 4, h: [1, 2.2, 2.1, 2.1, 2.1, 2.2, 2.4, 2.6, 2.8], rise: 6, sep: [40, 62], pk: 25, pa: 75 },
  E: { title: 'Crab Nebula · Ha 7 nm', sub: 'Full Moon, 12° away all night', site: 'Mount Hopper', sqm: 21.0, src: 'override', h: [24, 19.5, 16.4, 15, 14.8, 15.5, 17.9, 22.6, 27.9], rise: 0, sep: [12, 12], pk: 24, pa: 78, full: true },
  F: { title: 'Crab Nebula · Ha 7 nm', sub: 'Full Moon, 12° away all night', site: 'Backyard', sqm: 19.9, src: 'override', h: [10.4, 8.9, 8.0, 7.8, 7.6, 7.9, 8.8, 10.9, 12.5], rise: 0, sep: [12, 12], pk: 24, pa: 78, full: true },
};
function samples(N, L) {
  const out = [];
  for (let i = 0; i < NS; i++) {
    const hr = 21 + i / 6, down = i < N.rise;
    let M = 1;
    if (!down) { const k = Math.min(7, Math.floor(i / 6)), f = (i - k * 6) / 6; M = N.h[k] + (N.h[k + 1] - N.h[k]) * f; }
    const sep = Math.round(N.sep[0] + ((N.sep[1] - N.sep[0]) * i) / (NS - 1));
    const malt = N.full ? Math.round(18 + 38 * Math.sin((Math.PI * i) / (NS - 1))) : down ? 0 : Math.round(55 * Math.sin((Math.PI * (hr - 22)) / 12));
    const alt = Math.max(0, Math.round(N.pa * Math.cos((2 * Math.PI * (hr - N.pk)) / 24)));
    out.push({ i, M, sep, malt, alt, down, np: !down && (M > L.np || sep < L.floor) });
  }
  return out;
}
function stats(S) {
  const Ms = S.map((s) => s.M).sort((a, b) => a - b);
  return { worst: Ms[Ms.length - 1], best: Ms[0], med: Ms[Math.floor(Ms.length / 2)], yld: S.reduce((a, s) => a + 1 / s.M, 0) / S.length, np: S.filter((s) => s.np).length };
}
const pct = (x) => Math.round(Math.max(0, Math.min(1, x)) * 100);
function bgOf(M, L) {
  if (M <= L.s1) return 'var(--mp-g)';
  if (M <= L.s2) return `color-mix(in oklab, var(--mp-a) ${pct((M - L.s1) / (L.s2 - L.s1))}%, var(--mp-g))`;
  return `color-mix(in oklab, var(--mp-r) ${pct((M - L.s2) / (L.np - L.s2))}%, var(--mp-a))`;
}
const sqmTxt = (N) => `SQM ${N.sqm.toFixed(1)}${N.src === 'assumed' ? ' assumed' : ''}`;
const readOf = (N, s) => {
  const base = s.down ? `${tm(s.i)} · ${fmtM(s.M)} · Moon below the horizon` : `${tm(s.i)} · ${s.np ? 'Not possible · ' : ''}${fmtM(s.M)} · Moon ${s.sep}° away, ${s.malt}° high`;
  return `${base} · ${sqmTxt(N)}`;
};
const npMark = () => `<span class="mp-np">${sm('ban')}Not possible</span>`;
function legend(L) {
  const g = `var(--mp-g) 0, var(--mp-g) ${(lg(L.s1) * 100).toFixed(1)}%, var(--mp-a) ${(lg(L.s2) * 100).toFixed(1)}%, var(--mp-r) 100%`;
  const tick = (v) => `<i style="left:${(lg(v) * 100).toFixed(1)}%">${v}x</i>`;
  return `<div class="mp-legend"><span class="mp-ramp" role="img" aria-label="Colour ramp: green at 1x, green until ${L.s1}x, amber at ${L.s2}x, red at ${L.np}x" style="background:linear-gradient(to right, ${g})">${tick(1)}${tick(L.s1)}${tick(L.s2)}${tick(L.np)}</span><span><span class="mp-sw"></span>Not possible: above ${L.np}x or the Moon closer than ${L.floor}°</span><a class="mp-link" href="#/settings/moon">Limits in Settings › Moon</a></div>`;
}
function altPath(N) {
  const pts = []; for (let i = 0; i < NS; i++) { const hr = 21 + i / 6, a = Math.max(0, N.pa * Math.cos((2 * Math.PI * (hr - N.pk)) / 24)); pts.push([i, 90 - a]); }
  const d = pts.map((p, k) => `${k ? 'L' : 'M'}${p[0]} ${p[1].toFixed(1)}`).join('');
  return { d, fill: `${d}L48 90L0 90Z` };
}
const siteChip = (N) => (N.src === 'assumed'
  ? `<span class="mp-chip assumed" data-tip="No Bortle class or SQM is set for this site">${sm('info')}Assumed Bortle 5 · SQM 20.0</span><a class="mp-link t-meta" href="#/settings/sitenew">Set sky darkness</a>`
  : `<span class="mp-chip">${sm('map')}${esc(N.site)} · SQM ${N.sqm.toFixed(1)} · ${N.src === 'bortle' ? `Bortle ${N.bort}` : 'override'}</span>`);

/* One night: numbers, altitude graph, strip, readout, legend. st: ok | loading | empty | error */
function card(P, id, st = 'ok') {
  const L = ST.lim, N = NIGHTS[id], S = samples(N, L), K = stats(S), pin = P.m12.pin[id] ?? 16, ap = altPath(N);
  const ldg = st === 'loading', err = st === 'error', emp = st === 'empty';
  const cells = S.map((s) => {
    const m = emp ? { ...s, M: 1, down: true, np: false } : s, r = readOf(N, m);
    return `<button class="mp-c${m.np ? ' np' : ''}" ${ldg ? '' : `style="--bg:${bgOf(m.M, L)}"`} tabindex="${s.i === pin ? 0 : -1}" ${s.i === pin ? 'aria-current="true"' : ''} data-a="m12pin" data-arg="${id}:${s.i}" data-read="${esc(r)}" aria-label="${esc(r)}"></button>`;
  }).join('');
  const W = emp ? { worst: 1, med: 1, best: 1, yld: 1, np: 0 } : K;
  const big = K.np && !emp ? `<span class="mp-np">${sm('ban')}${fmtM(W.worst)}</span>` : fmtM(W.worst);
  const bigCap = ldg ? 'last result, updating' : err ? 'last result' : emp ? 'Moon down all night' : K.np ? 'Not possible at worst' : 'worst tonight';
  const stLine = ldg ? `<div class="mp-state" role="status">${sm('loader')}Updating the Moon penalty. The numbers are the last result.</div>`
    : err ? `<div class="mp-state err" role="alert">${sm('alert')}Could not calculate the Moon penalty. Showing the last result, ${fmtM(W.worst)} worst, from 14:02.<button class="btn btn-sm" data-a="m12retry">${sm('refresh')}Retry</button></div>`
      : emp ? `<div class="mp-state">${sm('moon')}The Moon is below the horizon for the whole imaging window. It costs nothing, so the cost is 1.0x all night.</div>` : '';
  const sum = `${st === 'ok' ? '' : `${st}: `}worst ${fmtM(W.worst)}, median ${fmtM(W.med)}, best ${fmtM(W.best)}`;
  const pinS = S[pin], pinTxt = emp ? `${tm(pin)} · 1.0x · Moon below the horizon · ${sqmTxt(N)}` : ldg ? `Updating. Last result at ${tm(pin)}: ${fmtM(pinS.M)}` : err ? `Last result at ${tm(pin)}: ${fmtM(pinS.M)}` : readOf(N, pinS);
  return `<section class="mp-card" data-card="${id}" aria-busy="${ldg}" aria-label="${esc(N.title)}, ${esc(N.sub)}">
  <header class="mp-h"><h2>${esc(N.title)}</h2><span class="t-meta">${esc(N.sub)}</span><span class="sp"></span>${siteChip(N)}</header>
  <div class="mp-b"><div class="mp-nums"><div class="mp-big" aria-label="Worst multiplier ${fmtM(W.worst)}">${big}<small>${bigCap}</small></div>
    <div class="mp-line"><span>Median</span><b>${fmtM(W.med)}</b></div><div class="mp-line"><span>Best</span><b>${fmtM(W.best)}</b></div><div class="mp-line" data-tip="Share of a Moon-free night this night gives: sum of 1/M over the window"><span>Yield</span><b>${W.yld.toFixed(2)}</b></div></div>
  <div class="mp-plot"><svg class="mp-alt" viewBox="0 0 48 90" preserveAspectRatio="none" role="img" aria-label="Altitude of the Target from 21:00 to 05:00, peak ${N.pa} degrees"><path class="fl" d="${ap.fill}"/><path class="ln" d="${ap.d}"/></svg>
    <div class="mp-strip${ldg ? ' ld' : ''}${ldg || err ? ' dim' : ''}" role="group" aria-label="Moon penalty across the night, ${esc(sum)}" data-card="${id}">${cells}</div>
    <div class="mp-ticks" aria-hidden="true">${[21, 22, 23, 0, 1, 2, 3, 4, 5].map((h) => `<span>${String(h).padStart(2, '0')}</span>`).join('')}</div></div></div>
  ${stLine}<div class="mp-read" aria-live="polite" data-pin="${esc(pinTxt)}"><span class="mp-readtxt">${esc(pinTxt)}</span></div>${legend(L)}</section>`;
}
const note = (t) => `<p class="mp-note">${sm('info')}<span>${t}</span></p>`;

/* Chip with number and colour, used on Targets and Home */
const chipN = (M, L = ST.lim, sep = 40) => (M > L.np || sep < L.floor ? `<span class="mp-chipn np" data-tip="Not possible: above ${L.np}x or closer than ${L.floor}°"><i></i>${sm('ban')}Not possible ${fmtM(M)}</span>` : `<span class="mp-chipn" data-tip="Moon cost: ${fmtM(M)}"><i style="--bg:${bgOf(M, L)}"></i>${fmtM(M)}</span>`);

function where() {
  const L = ST.lim;
  const tg = [['California Nebula', 'Ha 7 nm · night 1', 2.8], ['M 33', 'L · night 1', 1.3], ['Crab Nebula', 'Ha 7 nm · full Moon, 12° away', 18.2]];
  const wk = [['Mon 21', 'Moon 62 %', 1.2, 0.88], ['Tue 22', 'Moon 71 %', 1.4, 0.81], ['Wed 23', 'Moon 82 %', 1.9, 0.66], ['Thu 24', 'Moon 91 %', 2.8, 0.52], ['Fri 25', 'Moon 98 %', 5.2, 0.31], ['Sat 26', 'Moon 100 %', 11.4, 0.1], ['Sun 27', 'Moon 97 %', 3.4, 0.42]];
  const hm = [['California Nebula', '18:20–00:05 · peak 71°', 2.1], ['M 33', '18:00–23:10 · peak 84°', 1.3], ['Crab Nebula', '19:42–03:10 · peak 78°', 18.2]];
  return `${note('Where else the number appears. The strip itself is only on Target detail and the Target sheet. Everything else shows the number and one colour, never a class word.')}
  <section class="mp-card"><header class="mp-h">${sm('targets')}<h2>Targets</h2><span class="t-meta">worst cost tonight per Target and filter, chip next to the filter chips</span></header><ul class="mp-list">${tg.map(([n, f, M]) => `<li><b>${n}</b><span class="t-meta">${f}</span>${chipN(M, L, M > 10 ? 12 : 40)}</li>`).join('')}</ul></section>
  <section class="mp-card"><header class="mp-h">${sm('calendar')}<h2>Planner · week</h2><span class="t-meta">best window cost and yield per night, no strip in the cell</span></header><div class="mp-week" role="list">${wk.map(([d, m, M, y], i) => { const np = M > L.np; return `<div class="mp-day${i === 1 ? ' sel' : ''}" role="listitem" aria-label="${d}, ${m}, best window ${np ? 'not possible, ' : ''}${fmtM(M)}, yield ${y.toFixed(2)}"><b>${d}</b><span>${m}</span><span class="bar${np ? ' np' : ''}" ${np ? '' : `style="--bg:${bgOf(M, L)}"`}></span><span class="mp-np">${np ? sm('ban') + 'Not possible ' : ''}${fmtM(M)}</span><span>Yield ${y.toFixed(2)}</span></div>`; }).join('')}</div></section>
  <section class="mp-card"><header class="mp-h">${sm('home')}<h2>Home · Tonight</h2><span class="t-meta">one number at the end of the line</span></header><ul class="mp-list">${hm.map(([n, w, M]) => `<li><b>${n}</b><span class="t-meta">${w}</span>${chipN(M, L, M > 10 ? 12 : 40)}</li>`).join('')}</ul></section>`;
}

export function moonScreen(P) {
  st(P);
  const body = ({ strip: () => `${note('Two example nights for the same Target, 12 hours of Moon rise apart from the limit: the number, the strip under the altitude graph and the legend with the limits from Settings. Hover or arrow through the strip for the readout. All values are fixtures.')}${card(P, 'A')}${card(P, 'B')}`,
    assumed: () => `${note('A site with no Bortle class or SQM uses Bortle 5 (SQM 20.0) and says so. Set, the same night names its class.')}${card(P, 'C')}${card(P, 'D')}`,
    notpossible: () => `${note('Not possible is a distinct state: hatch on a neutral fill, a no-entry icon and the words, never colour alone. The Crab 12° from a full Moon at SQM 21.0 is 18x, which is above the 10x limit. At SQM 19.9 it is 7.8x in the middle of the night and passes the limit only at the ends.')}${card(P, 'E')}${card(P, 'F')}`,
    loading: () => `${note('Loading: the last number stays visible, the cells go neutral and pulse, and the card is marked busy.')}${card(P, 'A', 'loading')}`,
    empty: () => `${note('Empty: the Moon never rises in the window, so the strip is one green run and the number is 1.0x.')}${card(P, 'A', 'empty')}`,
    error: () => `${note('Error: the last result stays with its number, dimmed, and a Retry button.')}${card(P, 'A', 'error')}`,
    where: () => where() }[P.v] || (() => ''))();
  return shell(P, 'targets', 'Targets › Moon penalty', '', `<div class="mp">${body}</div>`);
}

/* ---------------- state per pane ---------------- */
const SITE_NEW = { id: 'new', name: 'Backyard', lat: '52.10', lon: '4.30', elev: '2', tz: 'Europe/Amsterdam', floor: '15', bortle: null, sqm: '' };
function st(P) {
  if (P.m12) return P.m12;
  const s = (P.m12 = { pin: { A: 16, B: 16, C: 16, D: 16, E: 20, F: 20 }, dlg: null, dd: false, touched: false, site: null, f: null, draft: Object.fromEntries(Object.entries(ST.lim).map(([k, v]) => [k, String(v)])) });
  const v = P.v;
  if (P.screen === 'settings') {
    if (v === 'moonerr') s.draft.s2 = '1.2';
    if (v.startsWith('site') && v !== 'sites') { s.dlg = 'site'; s.site = { ...SITE_NEW }; }
    if (v === 'sitedd') s.dd = true;
    if (v === 'siteset') s.site.bortle = 4;
    if (v === 'sitefilled') { s.site.bortle = 5; s.site.sqm = '20.7'; }
    if (v === 'siteerr') { s.site.bortle = 4; s.site.sqm = '23.4'; s.touched = true; }
    if (/^f(empty|std|custom|edges|err|erredge|overlap)$/.test(v)) { s.dlg = 'filter'; s.f = filterPreset(v); }
  }
  return s;
}

/* ---------------- Settings: Moon ---------------- */
const limErr = (d) => {
  const v = Object.fromEntries(Object.entries(d).map(([k, x]) => [k, num(x)])), e = {};
  for (const k of Object.keys(v)) if (!Number.isFinite(v[k])) e[k] = 'Enter a number';
  if (!e.s1 && !(v.s1 > 1)) e.s1 = 'Must be above 1x';
  if (!e.s1 && !e.s2 && !(v.s2 > v.s1)) e.s2 = `Must be above the green stop (${v.s1}x)`;
  if (!e.s2 && !e.np && !(v.np > v.s2)) e.np = `Must be above the amber stop (${v.s2}x)`;
  if (!e.floor && !(v.floor >= 0 && v.floor <= 30)) e.floor = 'Enter 0 to 30';
  return e;
};
const BANDS = ['L', 'R', 'G', 'B', 'Ha', 'OIII', 'SII'];
const bchip = (b) => `<span class="fl fl-${b === 'OIII' ? 'oiii' : b === 'SII' ? 'sii' : b.toLowerCase()}">${b}</span>`;
const FITS = { Ha: [71, 2.1, '2.8°'], OIII: [88, 2.4, '3.1°'], SII: [66, 2.0, '2.5°'], R: [78, 2.2, '3.0°'], G: [84, 2.3, '3.6°'], B: [96, 2.6, '4.2°'], L: [180, 14, '29°'] };
export function settingsMoon(P) {
  const s = st(P), e = limErr(s.draft), L = ST.lim, d0 = LIM0;
  const rst = (k) => (String(L[k]) !== String(d0[k]) ? `<button class="btn btn-quiet btn-icon btn-sm" data-a="m12limrst" data-arg="${k}" aria-label="Reset to ${d0[k]}" data-tip="Reset to ${d0[k]}">${sm('undo')}</button>` : '');
  const fld = (k, label, sfx, help) => `<div class="set-row"><span class="field-label">${label}</span><div><div class="field${e[k] ? ' is-invalid' : ''}"><label class="input input-num"><input type="number" step="0.1" data-chg="m12lim" data-arg="${k}" value="${esc(s.draft[k])}" aria-label="${label}" ${e[k] ? 'aria-invalid="true"' : ''}><span class="suffix">${sfx}</span></label>${e[k] ? `<span class="field-msg">${sm('alert')}${e[k]}</span>` : ''}</div><span class="t-meta">${help}</span>${rst(k)}</div></div>`;
  const ovRows = BANDS.map((b) => { const o = ST.over[b]; return `<tr><td>${bchip(b)}</td><td><input type="checkbox" class="switch" data-chg="m12ov" data-arg="${b}:on" ${o.on ? 'checked' : ''} aria-label="Curve override for ${b}"></td><td><label class="input input-num ${o.on ? '' : 'is-disabled'}"><input type="number" data-chg="m12ov" data-arg="${b}:d" value="${o.d}" ${o.on ? '' : 'disabled'} aria-label="${b} separation"><span class="suffix">°</span></label></td><td><label class="input input-num ${o.on ? '' : 'is-disabled'}"><input type="number" step="0.5" data-chg="m12ov" data-arg="${b}:w" value="${o.w}" ${o.on ? '' : 'disabled'} aria-label="${b} width"><span class="suffix">d</span></label></td><td class="t-meta">${o.on ? 'This band uses the curve. The number comes from the curve limit.' : 'Physics model sets the number.'}</td></tr>`; }).join('');
  const fitRows = ST.exp ? `<table class="tbl dense mp-fit" style="max-width:560px;margin-top:8px"><thead><tr><th>Band</th><th class="num">Separation</th><th class="num">Width</th><th class="num">Fit error</th><th>Note</th></tr></thead><tbody>${BANDS.map((b) => { const f = FITS[b], sat = f[0] === 180; return `<tr><td>${bchip(b)}</td><td class="num">${f[0]}°</td><td class="num">${f[1]} d</td><td class="num">${f[2]}</td><td>${sat ? `<span class="status status-warn">${sm('warning')}Curve cannot follow. Exported as 180° / 14 d.</span>` : '<span class="t-3">Fits</span>'}</td></tr>`; }).join('')}</tbody></table>
  <p class="t-meta" style="margin-top:6px">${esc(ST.exp)} takes a separation and a width per band. Fitted at the amber stop (${L.s2}x) for Mount Hopper, SQM 21.0 (override).</p>` : '';
  const chips = [1, L.s1, +((L.s1 + L.s2) / 2).toFixed(1), L.s2, +((L.s2 + L.np) / 2).toFixed(1), L.np].map((m) => chipN(m, L, 40)).join(' ');
  return `<div class="mp-set"><div class="section-head"><h2>Moon</h2><span class="sp"></span><button class="btn btn-sm" data-a="m12limall">Restore defaults</button></div>
  <p class="t-meta" style="margin:-4px 0 8px;max-width:70ch">The number is the exposure time you need for the same signal as a Moon-free sky. The ramp runs from green at 1x through amber to red. All values are Settings, none is fixed.</p>
  ${fld('s1', 'Green until', 'x', 'Up to here the Moon costs under half again.')}${fld('s2', 'Amber at', 'x', 'Where the colour is fully amber.')}${fld('np', 'Not possible above', 'x', 'The night is mostly wasted.')}${fld('floor', 'Not possible closer than', '°', 'Glare and halo. The model is not validated this close.')}
  <div class="set-row"><span class="field-label">Preview</span><div>${chips}</div></div>
  ${legend(L)}
  <div class="section-head" style="margin-top:20px"><h2>Curve override</h2></div>
  <p class="t-meta" style="margin:-4px 0 8px;max-width:70ch">Off, a band follows the physics model. On, that band uses a separation and width in days, as Target Scheduler, ACP and Voyager do. A filter can override its own curve in the filter editor. There is no global switch.</p>
  <table class="tbl dense set-tbl" style="max-width:760px"><thead><tr><th style="width:70px">Band</th><th style="width:70px">Override</th><th style="width:100px">Separation</th><th style="width:90px">Width</th><th></th></tr></thead><tbody>${ovRows}</tbody></table>
  <div class="section-head" style="margin-top:20px"><h2>Import and export</h2></div>
  <div class="row-flex" style="gap:8px;flex-wrap:wrap"><span class="t-meta">Export a fit for</span>${['Target Scheduler', 'ACP', 'Voyager'].map((x) => `<button class="btn btn-sm" data-a="m12exp" data-arg="${x}" aria-pressed="${ST.exp === x}">${x}</button>`).join('')}<span class="sp"></span><button class="btn btn-sm" data-a="m12imp">${sm('import')}Import curve…</button></div>${fitRows}
  <div class="section-head" style="margin-top:20px"><h2>Model</h2></div>
  <div class="set-row"><span class="field-label">Cameras</span><div><span>Mono and colour (OSC) cameras are both modelled. A colour camera uses its Bayer channels.</span></div></div>
  <div class="set-row"><span class="field-label">Wavelengths</span><div><span>300 to 1100 nm. Outside 400 to 750 nm the number is a model estimate.</span></div></div>
  <div class="set-row"><span class="field-label">Sky spectrum</span><div><span>Natural sky scaled by the site's SQM. Lamp lines are not modelled yet.</span></div></div>
  <div class="set-row"><span class="field-label">Sky darkness</span><div><span>A site with no Bortle class uses Bortle 5 (SQM 20.0) and is marked assumed.</span><a class="mp-link" href="#/settings/sites">Sites</a></div></div></div>`;
}
regChg('m12lim', ({ P, arg, t }) => {
  const s = st(P); s.draft[arg] = t.value;
  if (!Object.keys(limErr(s.draft)).length) ST.lim = Object.fromEntries(Object.entries(s.draft).map(([k, x]) => [k, Number(x)]));
  return true;
});
regAct('m12limrst', ({ P, arg }) => { const s = st(P); s.draft[arg] = String(LIM0[arg]); if (!Object.keys(limErr(s.draft)).length) ST.lim = Object.fromEntries(Object.entries(s.draft).map(([k, x]) => [k, Number(x)])); return true; });
regAct('m12limall', ({ P }) => { ST.lim = { ...LIM0 }; st(P).draft = Object.fromEntries(Object.entries(LIM0).map(([k, v]) => [k, String(v)])); return true; });
regChg('m12ov', ({ arg, t }) => { const [b, k] = arg.split(':'); ST.over[b][k] = k === 'on' ? t.checked : Math.max(0, Number(t.value) || 0); return true; });
regAct('m12exp', ({ arg }) => { ST.exp = ST.exp === arg ? '' : arg; return true; });
regAct('m12imp', ({ el, toast }) => { ST.over.Ha = { on: true, d: 62, w: 2 }; toast(el, 'Imported Ha 62° / 2 d as a curve override'); return true; });

/* ---------------- Settings: Sites and the site editor ---------------- */
export function settingsSites(P) {
  const s = st(P);
  const rows = ST.sites.map((x) => { const e = eff(x); return `<tr><td>${esc(x.name)}</td><td class="t-data">${x.lat}°, ${x.lon}°</td><td class="num">${x.floor}°</td><td><span class="mp-chip${e.src === 'assumed' ? ' assumed' : ''}">${e.src === 'assumed' ? sm('info') : ''}SQM ${e.v.toFixed(1)} · ${e.src === 'assumed' ? 'Bortle 5 assumed' : e.src === 'bortle' ? `Bortle ${x.bortle}` : 'override'}</span></td><td class="c-menu"><button class="btn btn-quiet btn-sm" data-a="m12site" data-arg="${x.id}">Edit…</button></td></tr>`; }).join('');
  void s;
  return `<div class="section-head"><h2>Sites</h2><span class="sp"></span><button class="btn btn-sm btn-primary" data-a="m12site" data-arg="new">${sm('plus')}Add site…</button></div>
  <table class="tbl dense set-tbl"><thead><tr><th style="width:170px">Name</th><th style="width:170px">Position</th><th class="num" style="width:110px">Obstruction floor</th><th>Sky darkness</th><th style="width:70px"></th></tr></thead><tbody>${rows}</tbody></table>`;
}
regAct('m12site', ({ P, arg }) => { const s = st(P); s.dlg = 'site'; s.dd = false; s.touched = false; s.site = arg === 'new' ? { ...SITE_NEW, name: '' } : { ...ST.sites.find((x) => x.id === arg) }; return true; });
regAct('m12close', ({ P }) => { const s = st(P); s.dlg = null; s.dd = false; return true; });
regAct('m12dd', ({ P }) => { const s = st(P); s.dd = !s.dd; return true; });
regAct('m12bort', ({ P, arg }) => { const s = st(P); s.site.bortle = arg === '' ? null : Number(arg); s.dd = false; return true; });
regChg('m12sf', ({ P, arg, t }) => { st(P).site[arg] = t.value; return true; });
regAct('m12sitesave', ({ el, P, toast }) => {
  const s = st(P); s.touched = true;
  if (sqmErr(s.site.sqm) || !s.site.name.trim()) return true;
  const ix = ST.sites.findIndex((x) => x.id === s.site.id);
  if (ix >= 0) ST.sites[ix] = { ...s.site }; else ST.sites.push({ ...s.site, id: 's' + (ST.sites.length + 1) });
  s.dlg = null; toast(el, `Saved ${s.site.name}`); return true;
});
function siteDlg(P) {
  const s = st(P), x = s.site, e = eff(x), se = sqmErr(x.sqm), ne = s.touched && !x.name.trim() ? 'Name is required' : '', cls = x.bortle, lab = cls ? bLabel(cls) : 'Not set · assume Bortle 5';
  const [lo, hi] = cls ? bRange(cls) : [0, 99], sv = num(x.sqm), mism = cls && !se && Number.isFinite(sv) && (sv < lo || sv > hi) ? (() => { const m = BORTLE.find((b) => { const [a, c] = bRange(b[0]); return sv >= a && sv <= c; }); return m ? `SQM ${sv} is in the Bortle ${m[0]}${m[0] === 8 ? ' or 9' : ''} range` : ''; })() : '';
  const list = `<ul class="mp-ddl" role="listbox" aria-label="Bortle class">${[['', 'Not set · assume Bortle 5']].concat(BORTLE.map((b) => [String(b[0]), bLabel(b[0])])).map(([v, t]) => `<li role="option" tabindex="0" data-a="m12bort" data-arg="${v}" aria-selected="${String(cls ?? '') === v}">${String(cls ?? '') === v ? sm('check') : '<span></span>'}<span>${esc(t)}</span></li>`).join('')}</ul>`;
  const fl = (k, label, sfx, type = 'number') => `<div class="field"><span class="field-label">${label}</span><label class="input"><input type="${type}" step="any" data-chg="m12sf" data-arg="${k}" value="${esc(x[k])}" aria-label="${label}">${sfx ? `<span class="suffix">${sfx}</span>` : ''}</label></div>`;
  const body = `<div class="mp-dl" style="display:flex;flex-direction:column;gap:12px"><div class="field${ne ? ' is-invalid' : ''}"><span class="field-label">Name</span><label class="input"><input data-chg="m12sf" data-arg="name" value="${esc(x.name)}" aria-label="Name" placeholder="Site name"></label><span class="field-msg">${ne ? sm('alert') + ne : ''}</span></div>
  <div class="mp-two">${fl('lat', 'Latitude', '°')}${fl('lon', 'Longitude', '°')}${fl('elev', 'Elevation', 'm')}</div>
  <div class="mp-two"><div class="field"><span class="field-label">Time zone</span><label class="input"><input data-chg="m12sf" data-arg="tz" value="${esc(x.tz)}" aria-label="Time zone"></label></div>${fl('floor', 'Obstruction floor', '°')}</div>
  <h3 style="margin-top:4px">Sky darkness</h3>
  <div class="field mp-fieldrow"><span class="field-label" id="bl">Bortle class</span><div class="mp-dd"><button class="btn mp-ddb" data-a="m12dd" aria-haspopup="listbox" aria-expanded="${s.dd}" aria-labelledby="bl"><span class="trunc">${esc(lab)}</span>${sm('chevron-down')}</button>${s.dd ? list : ''}</div></div>
  <div class="field${se ? ' is-invalid' : ''}"><span class="field-label">SQM override (mag per square arcsecond)<span class="opt">Optional</span></span><label class="input input-num" style="width:160px"><input type="number" step="0.01" data-chg="m12sf" data-arg="sqm" value="${esc(x.sqm)}" placeholder="${cls ? BORTLE[cls - 1][3].toFixed(1) + ' from Bortle ' + cls : '20.0 assumed'}" aria-label="SQM override" ${se ? 'aria-invalid="true"' : ''}></label><span class="field-msg">${se ? sm('alert') + se : mism ? sm('info') + mism : ''}</span></div>
  <div class="mp-eff"><span>Effective SQM <b>${e.v.toFixed(1)}</b></span><span class="mp-chip${e.src === 'assumed' ? ' assumed' : ''}">${e.src === 'assumed' ? sm('info') : ''}${e.src === 'assumed' ? 'Assumed Bortle 5' : e.src === 'override' ? 'Override' : `Bortle ${x.bortle}`}</span></div>
  <a class="mp-link" href="https://www.lightpollutionmap.info/#zoom=9&lat=${esc(x.lat)}&lon=${esc(x.lon)}" target="_blank" rel="noopener">${sm('external')}Look up your Bortle class or SQM</a>
  <span class="t-meta">The Moon model uses the natural sky spectrum scaled by this number.</span></div>`;
  return dlg({ title: ST.sites.some((q) => q.id === x.id) ? `Edit site · ${esc(x.name)}` : 'New site', size: 'm', body, foot: `<span class="summary">Effective SQM ${e.v.toFixed(1)} · ${e.src === 'assumed' ? 'assumed' : e.src}</span><button class="btn" data-a="m12close">Cancel</button><button class="btn btn-primary" data-a="m12sitesave">Save site</button>` });
}
function dlg(o) {
  return `<div class="dialog dialog-${o.size}" role="dialog" aria-modal="true" aria-label="${esc(o.title)}"><div class="dialog-head"><div class="titles"><h2>${o.title}</h2></div><button class="btn btn-quiet btn-icon btn-sm" data-a="m12close" aria-label="Close">${sm('x')}</button></div><div class="dialog-body" style="padding-bottom:12px">${o.body}</div><div class="dialog-foot">${o.foot}</div></div>`;
}

/* ---------------- Filter editor ---------------- */
const LINES = [['HeII 468.6', 468.6], ['Hb 486.1', 486.1], ['OIII 495.9', 495.9], ['OIII 500.7', 500.7], ['Na D 589.3', 589.3], ['OI 630.0', 630.0], ['NII 654.8', 654.8], ['Ha 656.3', 656.3], ['NII 658.4', 658.4], ['SII 671.6', 671.6], ['SII 672.4', 672.4], ['SII 673.1', 673.1], ['ArIII 713.6', 713.6]];
const BB = { L: [400, 700], R: [590, 700], G: [500, 590], B: [400, 500] };
const WIDTHS = [3, 4, 5, 6, 7, 8.5, 10, 12, 15, 18, 24, 35];
const cOf = (line) => (LINES.find((l) => l[0] === line) || [])[1];
const STDF = { 'L-eXtreme': { fits: 'L-eXtreme, LeXtreme', rows: [['Ha 656.3', 7], ['OIII 500.7', 7]] }, 'L-eNhance': { fits: 'L-eNhance', rows: [['Ha 656.3', 10], ['OIII 500.7', 24], ['Hb 486.1', 24]] }, 'L-Ultimate': { fits: 'L-Ultimate', rows: [['Ha 656.3', 3], ['OIII 500.7', 3]] }, 'ALP-T 5 nm': { fits: 'ALP-T', rows: [['Ha 656.3', 5], ['OIII 500.7', 5]] }, 'Duo-band (ZWO)': { fits: 'Duo-band, DuoBand', rows: [['Ha 656.3', 15], ['OIII 500.7', 35]] }, 'Triad Ultra': { fits: 'Triad', rows: [['Hb 486.1', 5], ['OIII 500.7', 4], ['Ha 656.3', 4], ['SII 671.6', 4]] }, 'Ha 7 nm': { fits: 'Ha, H-alpha', rows: [['Ha 656.3', 7]] }, 'SII 7 nm': { fits: 'SII, S2', rows: [['SII 672.4', 7]] }, 'OIII 7 nm': { fits: 'OIII, O3', rows: [['OIII 500.7', 7]] }, L: { fits: 'L, Lum', rows: [['L', 'bb']] }, R: { fits: 'R, Red', rows: [['R', 'bb']] }, G: { fits: 'G, Green', rows: [['G', 'bb']] }, B: { fits: 'B, Blue', rows: [['B', 'bb']] } };
const mkRow = ([line, w]) => ({ line, w: String(w), c: String(cOf(line) ?? ''), f: w === 'bb' ? '' : String(w), mn: '', mx: '' });
function filterPreset(v) {
  const base = { name: '', fits: '', std: 'Custom', rows: [], edges: false, touched: false, ovr: { on: false, d: 60, w: 7 } };
  if (v === 'fempty') return base;
  if (v === 'fstd') return { ...base, name: 'L-eXtreme', fits: STDF['L-eXtreme'].fits, std: 'L-eXtreme', rows: STDF['L-eXtreme'].rows.map(mkRow) };
  if (v === 'fcustom') return { ...base, name: 'My dual band', fits: 'MyDual', rows: [mkRow(['Ha 656.3', 7]), { line: 'Custom', w: 'Custom', c: '790', f: '10', mn: '', mx: '' }] };
  if (v === 'fedges') return { ...base, name: 'My Ha edges', fits: 'MyHa', edges: true, rows: [{ line: 'Custom', w: 'Custom', c: '658.5', f: '7', mn: '655', mx: '662' }, mkRow(['OIII 500.7', 7])] };
  if (v === 'foverlap') return { ...base, name: 'L-eNhance', fits: STDF['L-eNhance'].fits, std: 'L-eNhance', rows: STDF['L-eNhance'].rows.map(mkRow) };
  if (v === 'ferr') return { ...base, name: '', fits: 'Bad', touched: true, rows: [{ line: 'Custom', w: 'Custom', c: '1250', f: '0.2', mn: '', mx: '' }, { line: 'Custom', w: 'Custom', c: '600', f: '450', mn: '', mx: '' }] };
  return { ...base, name: 'Edges wrong', fits: 'Bad', touched: true, edges: true, rows: [{ line: 'Custom', w: 'Custom', c: '658.5', f: '7', mn: '662', mx: '655' }, { line: 'Custom', w: 'Custom', c: '650', f: '900', mn: '250', mx: '1150' }] }; /* ferredge */
}
function calc(r, edges) {
  const out = { errs: {}, warn: '' };
  const bb = BB[r.line];
  if (bb) { out.lo = bb[0]; out.hi = bb[1]; out.c = (bb[0] + bb[1]) / 2; out.f = bb[1] - bb[0]; out.bb = true; return out; }
  const custom = r.line === 'Custom' || r.w === 'Custom';
  const c = custom ? num(r.c) : cOf(r.line), f = r.w === 'Custom' ? num(r.f) : Number(r.w);
  if (custom && edges && r.mn !== '' && r.mx !== '' ) {
    const lo = num(r.mn), hi = num(r.mx);
    if (!Number.isFinite(lo) || !Number.isFinite(hi)) out.errs.e = 'Enter a number';
    else if (!(lo < hi)) out.errs.e = 'Min must be below Max';
    else if (lo < 300 || hi > 1100) out.errs.e = 'Edges must be 300 to 1100 nm';
    out.c = (lo + hi) / 2; out.f = hi - lo; out.lo = lo; out.hi = hi;
    if (!out.errs.e && (out.c < 400 || out.c > 750)) out.warn = 'Model estimate outside 400 to 750 nm';
    return out;
  }
  if (!Number.isFinite(c)) out.errs.c = custom ? 'Enter a number' : '';
  else if (c < 300 || c > 1100) out.errs.c = 'Centre must be 300 to 1100 nm';
  if (!Number.isFinite(f)) out.errs.f = 'Enter a number';
  else if (f < 0.5 || f > 400) out.errs.f = 'Width must be 0.5 to 400 nm';
  out.c = c; out.f = f; out.lo = c - f / 2; out.hi = c + f / 2;
  if (!out.errs.c && !out.errs.f && (c < 400 || c > 750)) out.warn = 'Model estimate outside 400 to 750 nm';
  return out;
}
const fmtN = (v) => (Number.isInteger(v) ? String(v) : String(+v.toFixed(1)));
function label(r, k) { if (BB[r.line]) return `${r.line} ${BB[r.line][0]} to ${BB[r.line][1]} nm`; const nm = r.line === 'Custom' ? `${fmtN(k.c)} nm` : r.line.split(' ')[0]; return `${nm} ${fmtN(k.f)} nm`; }
function fcheck(f) {
  const K = f.rows.map((r) => calc(r, f.edges)), ov = [];
  for (let i = 0; i < K.length; i++) for (let j = i + 1; j < K.length; j++) { const a = K[i], b = K[j]; if ([a.lo, a.hi, b.lo, b.hi].every(Number.isFinite) && a.lo < b.hi && b.lo < a.hi) ov.push([i, j]); }
  const errs = [];
  if (!f.name.trim()) errs.push('Name is required');
  if (!f.rows.length) errs.push('Add at least one passband');
  if (f.rows.length > 8) errs.push('At most 8 passbands');
  K.forEach((k, i) => Object.values(k.errs).filter(Boolean).forEach((m) => errs.push(`Passband ${i + 1}: ${m}`)));
  return { K, ov, errs };
}
function filterDlg(P) {
  const s = st(P), f = s.f, { K, ov, errs } = fcheck(f), sh = f.touched;
  const rowHtml = f.rows.map((r, i) => {
    const k = K[i], custom = r.line === 'Custom' || r.w === 'Custom', bb = !!BB[r.line], edge = f.edges && custom;
    const lineSel = `<select class="input" data-chg="m12fr" data-arg="${i}:line" aria-label="Passband ${i + 1} line"><optgroup label="Lines">${LINES.map(([n]) => `<option ${r.line === n ? 'selected' : ''}>${n}</option>`).join('')}</optgroup><optgroup label="Wide">${Object.keys(BB).map((n) => `<option ${r.line === n ? 'selected' : ''}>${n}</option>`).join('')}</optgroup><option ${r.line === 'Custom' ? 'selected' : ''}>Custom</option></select>`;
    const wSel = bb ? `<select class="input" disabled aria-label="Passband ${i + 1} width"><option>${BB[r.line][0]} to ${BB[r.line][1]} nm</option></select>` : `<select class="input" data-chg="m12fr" data-arg="${i}:w" aria-label="Passband ${i + 1} width">${WIDTHS.map((w) => `<option value="${w}" ${String(w) === r.w ? 'selected' : ''}>${w} nm</option>`).join('')}<option value="Custom" ${r.w === 'Custom' ? 'selected' : ''}>Custom</option></select>`;
    const inp = (key, val, ed, lab, sfx = 'nm', er) => `<label class="input input-num ${ed ? '' : 'is-readonly'} ${er && sh ? 'is-invalid' : ''}" style="width:100%"><input type="number" step="any" ${ed ? `data-chg="m12fr" data-arg="${i}:${key}"` : 'readonly tabindex="-1"'} value="${esc(val)}" aria-label="Passband ${i + 1} ${lab}" ${er && sh ? 'aria-invalid="true"' : ''}><span class="suffix">${sfx}</span></label>`;
    const c3 = edge ? inp('mn', r.mn, true, 'min', 'nm', k.errs.e) : inp('c', Number.isFinite(k.c) ? fmtN(k.c) : r.c, r.line === 'Custom' && !bb, 'centre', 'nm', k.errs.c);
    const c4 = edge ? inp('mx', r.mx, true, 'max', 'nm', k.errs.e) : inp('f', Number.isFinite(k.f) ? fmtN(k.f) : r.f, r.w === 'Custom' && !bb, 'width', 'nm', k.errs.f);
    const msgs = [...(sh ? Object.values(k.errs).filter(Boolean).map((m) => `<div class="sub err">${sm('alert')}${m}</div>`) : []), k.warn ? `<div class="sub warn">${sm('info')}${k.warn}</div>` : ''].join('');
    return `<tr><td style="width:150px">${lineSel}</td><td style="width:118px">${wSel}</td><td style="width:100px">${c3}</td><td style="width:100px">${c4}</td><td style="width:34px"><button class="btn btn-quiet btn-icon btn-sm" data-a="m12frm" data-arg="${i}" aria-label="Remove passband ${i + 1}">${sm('x')}</button></td></tr>${msgs ? `<tr><td colspan="5" style="padding-top:0">${msgs}</td></tr>` : ''}`;
  }).join('');
  const summary = f.rows.length ? f.rows.map((r, i) => label(r, K[i])).join(' + ') : 'No passbands';
  const ovl = ov.length ? `<div class="mp-warn" role="status">${sm('warning')}<span>Passbands overlap: ${ov.map(([a, b]) => `${esc(f.rows[a].line === 'Custom' ? fmtN(K[a].c) + ' nm' : f.rows[a].line.split(' ')[0])} and ${esc(f.rows[b].line === 'Custom' ? fmtN(K[b].c) + ' nm' : f.rows[b].line.split(' ')[0])}`).join('; ')}. The calculation merges them. Saving is still allowed.</span></div>` : '';
  const body = `<div class="mp-dl" style="display:flex;flex-direction:column;gap:12px">
  <div class="field${sh && !f.name.trim() ? ' is-invalid' : ''}"><span class="field-label">Name</span><label class="input"><input data-chg="m12fn" data-arg="name" value="${esc(f.name)}" aria-label="Name" placeholder="Filter name"></label><span class="field-msg">${sh && !f.name.trim() ? sm('alert') + 'Name is required' : ''}</span></div>
  <div class="field"><span class="field-label">FITS values</span><label class="input"><input data-chg="m12fn" data-arg="fits" value="${esc(f.fits)}" aria-label="FITS values" placeholder="FILTER header values, comma separated"></label></div>
  <div class="field"><span class="field-label">Standard</span><select class="input" data-chg="m12fstd" aria-label="Standard filter"><option ${f.std === 'Custom' ? 'selected' : ''}>Custom</option>${Object.keys(STDF).map((n) => `<option ${f.std === n ? 'selected' : ''}>${n}</option>`).join('')}</select></div>
  <div class="field"><div class="row-flex" style="gap:8px"><span class="field-label">Passbands</span><span class="sp" style="flex:1"></span><span class="seg seg-sm" role="group" aria-label="Custom passband input"><button data-a="m12fedges" data-arg="0" aria-pressed="${!f.edges}">Centre and width</button><button data-a="m12fedges" data-arg="1" aria-pressed="${f.edges}">Min and max</button></span></div>
  ${f.rows.length ? `<table class="mp-pb"><thead><tr><th>Line</th><th>Width</th><th>${f.edges ? 'Min' : 'Centre'}</th><th>${f.edges ? 'Max' : 'Width'}</th><th></th></tr></thead><tbody>${rowHtml}</tbody></table>` : `<div class="t-meta" style="padding:8px 0">No passbands yet. Pick a Standard filter, or add a passband.</div>`}
  <div><button class="btn btn-sm" data-a="m12fadd">${sm('plus')}Add passband</button></div>${sh && errs.includes('Add at least one passband') ? `<span class="field-msg" style="color:var(--color-danger)">${sm('alert')}Add at least one passband</span>` : ''}${sh && errs.includes('At most 8 passbands') ? `<span class="field-msg" style="color:var(--color-danger)">${sm('alert')}At most 8 passbands</span>` : ''}</div>
  ${ovl}
  <div class="mp-sum"><span class="field-label" style="margin:0">Summary</span><b>${esc(summary)}</b></div>
  <div class="field"><span class="field-label">Curve override</span><div class="row-flex" style="gap:8px"><input type="checkbox" class="switch" data-chg="m12fovr" data-arg="on" ${f.ovr.on ? 'checked' : ''} aria-label="Override this filter with a curve"><label class="input input-num ${f.ovr.on ? '' : 'is-disabled'}"><input type="number" data-chg="m12fovr" data-arg="d" value="${f.ovr.d}" ${f.ovr.on ? '' : 'disabled'} aria-label="Separation"><span class="suffix">°</span></label><label class="input input-num ${f.ovr.on ? '' : 'is-disabled'}"><input type="number" step="0.5" data-chg="m12fovr" data-arg="w" value="${f.ovr.w}" ${f.ovr.on ? '' : 'disabled'} aria-label="Width"><span class="suffix">d</span></label><span class="t-meta">Off: the physics model sets the number for this filter.</span></div></div></div>`;
  return dlg({ title: f.name ? `Filter · ${esc(f.name)}` : 'New filter', size: 'l', body, foot: `<span class="summary">${f.rows.length} passband${f.rows.length === 1 ? '' : 's'}${ov.length ? ' · overlap' : ''}${sh && errs.length ? ` · ${errs.length} to fix` : ''}</span><button class="btn" data-a="m12close">Cancel</button><button class="btn btn-primary" data-a="m12fsave">Save filter</button>` });
}
export function settingsEquipment() {
  const rows = [['L-eXtreme', 'L-eXtreme'], ['L-eNhance', 'L-eNhance'], ['Ha 7 nm', 'Ha 7 nm'], ['L', 'L']].map(([n, k]) => { const f = { rows: STDF[k].rows.map(mkRow), edges: false }; const { K } = fcheck({ ...f, name: n }); return `<tr><td>${n}</td><td>${f.rows.map((r, i) => label(r, K[i])).join(' + ')}</td><td class="t-3">${STDF[k].fits}</td><td class="c-menu"><button class="btn btn-quiet btn-sm" data-a="m12fopen" data-arg="${esc(k)}">Edit…</button></td></tr>`; }).join('');
  return `<div class="section-head"><h2>Filters</h2><span class="sp"></span><button class="btn btn-sm btn-primary" data-a="m12fopen" data-arg="">${sm('plus')}Add filter…</button></div>
  <table class="tbl dense set-tbl"><thead><tr><th style="width:150px">Filter</th><th>Passbands</th><th style="width:200px">FITS values</th><th style="width:70px"></th></tr></thead><tbody>${rows}</tbody></table>`;
}
regAct('m12fopen', ({ P, arg }) => { const s = st(P); s.dlg = 'filter'; s.f = arg ? { ...filterPreset('fstd'), name: arg, std: arg, fits: STDF[arg].fits, rows: STDF[arg].rows.map(mkRow) } : filterPreset('fempty'); return true; });
regChg('m12fn', ({ P, arg, t }) => { st(P).f[arg] = t.value; return true; });
regChg('m12fstd', ({ P, t }) => { const f = st(P).f, v = t.value; f.std = v; if (v !== 'Custom') { f.rows = STDF[v].rows.map(mkRow); if (!f.name.trim()) f.name = v; if (!f.fits) f.fits = STDF[v].fits; } return true; });
regChg('m12fr', ({ P, arg, t }) => {
  const f = st(P).f, [i, k] = arg.split(':'), r = f.rows[+i]; r[k] = t.value; f.std = 'Custom';
  if (k === 'line' && cOf(t.value)) r.c = String(cOf(t.value));
  if (k === 'line' && BB[t.value]) r.w = 'bb';
  if (k === 'line' && !BB[t.value] && r.w === 'bb') { r.w = '7'; r.f = '7'; }
  if (k === 'w' && t.value !== 'Custom') r.f = t.value;
  if (k === 'c' || k === 'f') { const c = num(r.c), w = num(r.f); if (Number.isFinite(c) && Number.isFinite(w)) { r.mn = fmtN(c - w / 2); r.mx = fmtN(c + w / 2); } }
  if (k === 'mn' || k === 'mx') { const a = num(r.mn), b = num(r.mx); if (Number.isFinite(a) && Number.isFinite(b)) { r.c = fmtN((a + b) / 2); r.f = fmtN(b - a); } r.line = 'Custom'; r.w = 'Custom'; }
  return true;
});
regAct('m12fadd', ({ P }) => { const f = st(P).f; f.rows.push(mkRow(['Ha 656.3', 7])); f.std = 'Custom'; return true; });
regAct('m12frm', ({ P, arg }) => { const f = st(P).f; f.rows.splice(+arg, 1); f.std = 'Custom'; return true; });
regAct('m12fedges', ({ P, arg }) => { const f = st(P).f; f.edges = arg === '1'; if (f.edges) f.rows.forEach((r) => { const c = num(r.c), w = num(r.f); if ((r.line === 'Custom' || r.w === 'Custom') && Number.isFinite(c) && Number.isFinite(w) && r.mn === '') { r.mn = fmtN(c - w / 2); r.mx = fmtN(c + w / 2); } }); return true; });
regChg('m12fovr', ({ P, arg, t }) => { const o = st(P).f.ovr; o[arg] = arg === 'on' ? t.checked : Math.max(0, Number(t.value) || 0); return true; });
regAct('m12fsave', ({ el, P, toast }) => { const s = st(P); s.f.touched = true; if (fcheck(s.f).errs.length) return true; s.dlg = null; toast(el, `Saved ${s.f.name}`); return true; });
regAct('m12retry', ({ el, toast }) => { toast(el, 'Moon penalty recalculated'); return true; });

/* ---------------- strip: pin, hover, arrow keys ---------------- */
regAct('m12pin', ({ el, P, arg }) => { const [id, i] = arg.split(':'); st(P).pin[id] = +i; setTimeout(() => refocus(el, `.mp-card[data-card="${id}"] .mp-c[tabindex="0"]`, false), 0); return true; });
document.addEventListener('mouseover', (e) => {
  const c = e.target.closest && e.target.closest('.mp-c'); if (!c) return;
  const r = c.closest('.mp-card').querySelector('.mp-readtxt'); if (r) r.textContent = c.dataset.read;
});
document.addEventListener('mouseout', (e) => {
  const c = e.target.closest && e.target.closest('.mp-c'); if (!c || (e.relatedTarget && e.relatedTarget.closest && e.relatedTarget.closest('.mp-c'))) return;
  const d = c.closest('.mp-card').querySelector('.mp-read'); if (d) d.querySelector('.mp-readtxt').textContent = d.dataset.pin;
});
document.addEventListener('keydown', (e) => {
  const c = e.target.closest && e.target.closest('.mp-c');
  if (c && ['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key) && !e.ctrlKey && !e.metaKey) {
    const cells = [...c.parentNode.children], i = cells.indexOf(c), n = e.key === 'Home' ? 0 : e.key === 'End' ? cells.length - 1 : Math.max(0, Math.min(cells.length - 1, i + (e.key === 'ArrowRight' ? 1 : -1)));
    e.preventDefault(); e.stopImmediatePropagation(); cells[n].click(); return;
  }
  const op = e.target.closest && e.target.closest('.mp-ddl [role=option]');
  if (op && ['Enter', ' ', 'ArrowDown', 'ArrowUp'].includes(e.key)) {
    e.preventDefault(); e.stopImmediatePropagation();
    if (e.key === 'Enter' || e.key === ' ') { op.click(); setTimeout(() => { const b = document.querySelector('.mp-ddb'); if (b) b.focus(); }, 0); }
    else { const o2 = [...op.parentNode.children], n = o2.indexOf(op) + (e.key === 'ArrowDown' ? 1 : -1); if (o2[n]) o2[n].focus(); }
    return;
  }
  if (e.key === 'Escape') { const el = document.querySelector('.pane'); if (el && el._p && el._p.m12 && el._p.m12.dlg) { if (el._p.m12.dd) el._p.m12.dd = false; else el._p.m12.dlg = null; e.stopImmediatePropagation(); paint(el); } }
}, true);

/* ---------------- hooks used by app.js and lib9.js ---------------- */
export function overlays(P) {
  if (P.screen !== 'settings') return '';
  const s = st(P);
  return s.dlg ? `<div class="ostack">${s.dlg === 'site' ? siteDlg(P) : filterDlg(P)}</div>` : '';
}
export const sectionOf = (v) => (/^site/.test(v) ? 'sites' : /^moon/.test(v) ? 'moon' : /^f(empty|std|custom|edges|err|erredge|overlap)$/.test(v) || v === 'equipment' ? 'equipment' : '');
