/* Iteration 3B: small sky model and invented Target / calibration data. No backend, everything is approximate
   (circular orbits, no refraction, Moon on the ecliptic). Good enough to make dates, sites and numbers move together. */
import { SESSIONS, mins } from './data.js';

const R = Math.PI / 180;
export const SITES = [
  { id: 'home', name: 'Backyard', lat: 23.6, lon: 54.7, tz: 4, co: '23.6° N 54.7° E' },
  { id: 'canary', name: 'Canary Islands', lat: 28.3, lon: -16.5, tz: 0, co: '28.3° N 16.5° W' },
  { id: 'namibia', name: 'Namibia farm', lat: -23.3, lon: 16.5, tz: 2, co: '23.3° S 16.5° E' },
];
export const DARKS = { Astronomical: -18, Nautical: -12, Civil: -6 };
export const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
export const TODAY = '2026-12-22';

/* ---------- dates ---------- */
export const iso = (d) => d.toISOString().slice(0, 10);
export const addDays = (s, n) => iso(new Date(Date.parse(s + 'T00:00:00Z') + n * 864e5));
export const dparts = (s) => { const [y, m, d] = s.split('-').map(Number); return { y, m, d }; };
export const dow = (s) => (new Date(s + 'T00:00:00Z').getUTCDay() + 6) % 7; // Monday = 0
export const dlabel = (s, o = {}) => { const { m, d } = dparts(s); const w = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'][dow(s)]; return `${o.nodow ? '' : w + ' '}${d} ${MONTHS[m - 1]}${o.year ? ' ' + dparts(s).y : ''}`; };
export const daysInMonth = (y, m) => new Date(Date.UTC(y, m, 0)).getUTCDate();
export const hhmm = (h) => { const m = Math.round((((h % 24) + 24) % 24) * 60) % 1440; return String(Math.floor(m / 60)).padStart(2, '0') + ':' + String(m % 60).padStart(2, '0'); };
export const hrs = (h) => (h <= 0 ? '0 h' : h < 10 ? h.toFixed(1) + ' h' : Math.round(h) + ' h');

/* ---------- astronomy ---------- */
const jdOf = (s, hour, tz) => (Date.parse(s + 'T00:00:00Z') + (hour - tz) * 36e5) / 864e5 + 2440587.5;
function sunAt(jd) {
  const n = jd - 2451545, L = 280.46 + 0.9856474 * n, g = (357.528 + 0.9856003 * n) * R, lam = (L + 1.915 * Math.sin(g) + 0.02 * Math.sin(2 * g)) * R, eps = 23.439 * R;
  return { lam, ra: Math.atan2(Math.cos(eps) * Math.sin(lam), Math.cos(lam)), dec: Math.asin(Math.sin(eps) * Math.sin(lam)) };
}
const FULL0 = Date.parse('2026-12-23T12:00:00Z') / 864e5 + 2440587.5, SYN = 29.530588;
function moonAt(jd, sun) {
  const el = ((((jd - FULL0) / SYN + 0.5) % 1) + 1) % 1 * 2 * Math.PI, lam = sun.lam + el, eps = 23.439 * R;
  return { ra: Math.atan2(Math.cos(eps) * Math.sin(lam), Math.cos(lam)), dec: Math.asin(Math.sin(eps) * Math.sin(lam)), illum: (1 - Math.cos(el)) / 2, el };
}
export const moonInfo = (s) => { const jd = jdOf(s, 24, 0), m = moonAt(jd, sunAt(jd)); return { illum: m.illum, waxing: m.el < Math.PI }; };
export const moonIllum = (s) => moonInfo(s).illum;
const altOf = (ra, dec, lst, lat) => { const H = lst - ra, a = Math.sin(lat) * Math.sin(dec) + Math.cos(lat) * Math.cos(dec) * Math.cos(H); return Math.asin(Math.max(-1, Math.min(1, a))) / R; };
const lstOf = (jd, lon) => ((280.46061837 + 360.98564736629 * (jd - 2451545) + lon) % 360) * R;
const sepDeg = (r1, d1, r2, d2) => Math.acos(Math.max(-1, Math.min(1, Math.sin(d1) * Math.sin(d2) + Math.cos(d1) * Math.cos(d2) * Math.cos(r1 - r2)))) / R;

/* A night starts at 15:00 local on `date` and ends 09:00 the next day. Samples every 10 minutes (hour 15..33). */
const STEP = 1 / 6, T0 = 15, NS = 109;
const cache = new Map();
export function night(date, site) {
  const key = date + site.id; if (cache.has(key)) return cache.get(key);
  const lat = site.lat * R, ts = [], sunA = [], moonA = [], lsts = [];
  let moon0 = null;
  for (let i = 0; i < NS; i++) {
    const h = T0 + i * STEP, jd = jdOf(date, h, site.tz), sun = sunAt(jd), lst = lstOf(jd, site.lon);
    const moon = moonAt(jd, sun);
    ts.push(h); lsts.push(lst);
    sunA.push(altOf(sun.ra, sun.dec, lst, lat)); moonA.push(altOf(moon.ra, moon.dec, lst, lat));
    if (i === 54) moon0 = moon;
  }
  const span = (lim) => { let a = null, b = null; for (let i = 0; i < NS; i++) if (sunA[i] < lim) { if (a === null) a = ts[i]; b = ts[i]; } return a === null ? null : [a, b]; };
  const N = { date, site, ts, sunA, moonA, lsts, dark: { Astronomical: span(-18), Nautical: span(-12), Civil: span(-6) }, sunset: span(-0.8), illum: moon0.illum, waxing: moon0.el < Math.PI, el: moon0.el, moonRa: moon0.ra, moonDec: moon0.dec };
  const up = []; let s = null;
  for (let i = 0; i < NS; i++) { if (moonA[i] > 0 && s === null) s = ts[i]; if ((moonA[i] <= 0 || i === NS - 1) && s !== null) { up.push([s, ts[i]]); s = null; } }
  N.moonUp = up;
  cache.set(key, N); return N;
}
export const moonPhaseKind = (illum, el) => (illum > 0.93 ? 'full' : illum < 0.07 ? 'new' : illum > 0.4 && illum < 0.6 ? (el === 'fq' ? 'fq' : 'q') : 'part');

/* A Target's altitude over a night, plus the window above `alt` inside the chosen darkness. */
export function sky(t, date, site, crit) {
  const N = night(date, site), lat = site.lat * R, ra = t.ra * 15 * R, dec = t.dec * R;
  const a = N.ts.map((h, i) => altOf(ra, dec, N.lsts[i], lat));
  const dk = N.dark[crit.dark] || N.dark.Astronomical;
  const sep = sepDeg(ra, dec, N.moonRa, N.moonDec);
  const rule = minSep(N, crit.band || 'L'); /* 9D1: crit.band picks the filter's Moon curve (default L) */
  const ok = (i) => dk && N.ts[i] >= dk[0] && N.ts[i] <= dk[1] && a[i] >= crit.alt && (!crit.moonless || N.moonA[i] < 0 || sep >= rule);
  let best = null, cur = null, total = 0;
  for (let i = 0; i < NS; i++) {
    if (ok(i)) { total += STEP; if (!cur) cur = [i, i]; else cur[1] = i; } else if (cur) { if (!best || cur[1] - cur[0] > best[1] - best[0]) best = cur; cur = null; }
  }
  if (cur && (!best || cur[1] - cur[0] > best[1] - best[0])) best = cur;
  const win = best ? [N.ts[best[0]], N.ts[best[1]]] : null;
  let peak = 0, peakH = N.ts[0]; a.forEach((v, i) => { if (v > peak) { peak = v; peakH = N.ts[i]; } });
  return { N, a, win, hours: total, longest: win ? win[1] - win[0] : 0, sep, peak, peakH, good: total * 60 >= crit.min && total > 0 };
}
/* Moon avoidance, as PlateVault documents it (spec 047 FR-009; crates/platevault-model/src/workflow_settings.rs min_separation_deg):
   a band needs the Target at least  distance / (1 + (age / width)^2)  degrees from the Moon. age = the Moon's days from full
   (|phase angle - 180| / 360 x 29.530588, at the night's middle); (distance, width) is the band's curve (library defaults below).
   Phase sets how fast the demand falls, the angle to the Moon is what it is compared with. Equal counts as viable. */
export const CURVE = { L: [120, 14], R: [120, 14], G: [120, 14], B: [120, 14], Ha: [60, 7], SII: [60, 7], OIII: [110, 10] };
export const moonAge = (N) => (Math.abs(N.el - Math.PI) / (2 * Math.PI)) * SYN;
export const minSep = (N, f) => Math.round(CURVE[f][0] / (1 + (moonAge(N) / CURVE[f][1]) ** 2));
export const NARROW = new Set(['Ha', 'OIII', 'SII']);
export const BANDS = ['L', 'R', 'G', 'B', 'Ha', 'OIII', 'SII'];
export const ruleLine = (N, f, sep) => { const [d, w] = CURVE[f], need = minSep(N, f); return `${f}: needs ${need}° = ${d}° / (1 + (${moonAge(N).toFixed(1)} d / ${w} d)²)${sep == null ? '' : sep >= need ? ` · ${Math.round(sep)}° away, clear` : ` · ${Math.round(sep)}° away, too close`}`; };
export const moonTip = (N, sep) => `Moon ${Math.round(N.illum * 100)} % lit, ${moonAge(N).toFixed(1)} d from full, ${Math.round(sep)}° from the Target\n` + BANDS.map((b) => ruleLine(N, b, sep)).join('\n');
export function goodFor(t, f, sk) {
  if (sk.sep < minSep(sk.N, f)) return { ok: false, why: ruleLine(sk.N, f, sk.sep) + ` · ${Math.round(sk.N.illum * 100)} % lit` };
  if (!sk.good) return { ok: false, why: 'Not above the minimum altitude long enough' };
  return { ok: true, why: ruleLine(sk.N, f, sk.sep) + ` · window ${hhmm(sk.win[0])}–${hhmm(sk.win[1])}` };
}

/* Per-month hours above `alt` in darkness (sampled every 3rd night), a whole year, cached. */
const mcache = new Map();
export function monthHours(t, year, site, crit) {
  const key = [t.id, year, site.id, crit.alt, crit.dark, crit.moonless ? 1 : 0, crit.band || ''].join('|');
  if (mcache.has(key)) return mcache.get(key);
  const out = [];
  for (let m = 1; m <= 12; m++) {
    const n = daysInMonth(year, m); let sum = 0, cnt = 0, best = null;
    for (let d = 1; d <= n; d += 3) { const date = `${year}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`, sk = sky(t, date, site, crit); sum += sk.hours; cnt++; if (!best || sk.hours > best.h) best = { h: sk.hours, date }; }
    out.push({ h: (sum / cnt) * n, best });
  }
  mcache.set(key, out); return out;
}
/* Best night in the 12 months after `from`, refined to single days around the best sample. */
export function bestNight(t, from, site, crit) {
  let best = { h: -1, date: from };
  for (let i = 0; i < 365; i += 5) { const d = addDays(from, i), sk = sky(t, d, site, crit); if (sk.hours > best.h) best = { h: sk.hours, date: d }; }
  for (let i = -4; i <= 4; i++) { const d = addDays(best.date, i), sk = sky(t, d, site, crit); if (sk.hours > best.h + 1e-9) best = { h: sk.hours, date: d }; }
  const sk = sky(t, best.date, site, crit);
  return { ...best, sk };
}
/* Opposition: the date the Target is opposite the Sun, and its highest altitude at this site. */
export function opposition(t, year, site) {
  let best = { d: 1e9, date: '' };
  for (let i = 0; i < 366; i += 1) {
    const date = addDays(`${year}-01-01`, i), sun = sunAt(jdOf(date, 12, 0)), diff = Math.abs(((((t.ra * 15 * R - sun.ra - Math.PI) % (2 * Math.PI)) + 3 * Math.PI) % (2 * Math.PI)) - Math.PI);
    if (diff < best.d) best = { d: diff, date };
  }
  return { date: best.date, maxAlt: Math.round(90 - Math.abs(site.lat - t.dec)) };
}
export const season = (date) => { const m = dparts(date).m; return m >= 3 && m <= 5 ? 'Spring' : m >= 6 && m <= 8 ? 'Summer' : m >= 9 && m <= 11 ? 'Autumn' : 'Winter'; };

/* ---------- Targets ---------- */
export const TG = [
  { id: 'm1', n: 'M 1', long: 'Crab Nebula', type: 'Supernova remnant', con: 'Tau', mag: 8.4, size: 7, ra: 5.575, dec: 22.01 },
  { id: 'm33', n: 'M 33', long: 'Triangulum Galaxy', type: 'Galaxy', con: 'Tri', mag: 5.7, size: 71, ra: 1.564, dec: 30.66 },
  { id: 'n7000', n: 'NGC 7000', long: 'North America Nebula', type: 'Emission nebula', con: 'Cyg', mag: 4.0, size: 120, ra: 20.98, dec: 44.33 },
  { id: 'n7293', n: 'NGC 7293', long: 'Helix Nebula', type: 'Planetary nebula', con: 'Aqr', mag: 7.6, size: 25, ra: 22.495, dec: -20.84 },
  { id: 'n1499', n: 'NGC 1499', long: 'California Nebula', type: 'Emission nebula', con: 'Per', mag: 5.0, size: 160, ra: 4.02, dec: 36.6 },
  { id: 'm42', n: 'M 42', long: 'Orion Nebula', type: 'Emission nebula', con: 'Ori', mag: 4.0, size: 85, ra: 5.588, dec: -5.39 },
  { id: 'm31', n: 'M 31', long: 'Andromeda Galaxy', type: 'Galaxy', con: 'And', mag: 3.4, size: 190, ra: 0.712, dec: 41.27 },
  { id: 'ic434', n: 'IC 434', long: 'Horsehead region', type: 'Dark nebula', con: 'Ori', mag: 7.3, size: 60, ra: 5.68, dec: -2.46 },
  { id: 'c14', n: 'C 14', long: 'Double Cluster', type: 'Open cluster', con: 'Per', mag: 3.7, size: 60, ra: 2.33, dec: 57.1 },
  { id: 'n6334', n: 'NGC 6334', long: 'Cat’s Paw Nebula', type: 'Emission nebula', con: 'Sco', mag: 6.0, size: 40, ra: 17.33, dec: -35.9 },
  { id: 'm81', n: 'M 81', long: 'Bode’s Galaxy', type: 'Galaxy', con: 'UMa', mag: 6.9, size: 27, ra: 9.926, dec: 69.07 },
  { id: 'm101', n: 'M 101', long: 'Pinwheel Galaxy', type: 'Galaxy', con: 'UMa', mag: 7.9, size: 29, ra: 14.053, dec: 54.35 },
  { id: 'm45', n: 'M 45', long: 'Pleiades', type: 'Open cluster', con: 'Tau', mag: 1.6, size: 110, ra: 3.79, dec: 24.12 },
  { id: 'ic1396', n: 'IC 1396', long: 'Elephant Trunk region', type: 'Emission nebula', con: 'Cep', mag: 3.5, size: 170, ra: 21.65, dec: 57.5 },
];
export const TBY = Object.fromEntries(TG.map((t) => [t.id, t]));
TG.forEach((t, i) => { t.col = i % 8; });
export const PROJECT_OF = { m1: 'Crab LRGB', n7000: 'North America mosaic', n6334: 'NGC 6334 Dwarf' };
export const GOAL_H = { m1: 40, m33: 20, n7000: 24, n7293: 12, n6334: 4, m42: 16 };
/* Project goals per filter, hours (same numbers as the Home project rows). A Target in a Project takes its goals from here. */
export const PROJECT_GOALS = { m1: { L: 6, R: 2, G: 2, B: 2 }, n7000: { L: 8 }, n6334: { Astro: 1, 'Duo-Band': 1 } };
/* Local clock hour at a site for the real "now" (the mock's clock is 22 Dec 2026 18:44 UTC), on the night axis 15..39. */
export const nowHour = (site) => { const h = (18 + 44 / 60 + site.tz + 24) % 24; return h < 15 ? h + 24 : h; };
export const altAtHour = (sk, h) => sk.a[Math.max(0, Math.min(sk.a.length - 1, Math.round((h - 15) * 6)))];
export const parseHM = (v) => { const [h, m] = v.split(':').map(Number), x = h + m / 60; return x < 15 ? x + 24 : x; };
/* Captured minutes per Target, total and split by filter, from the shared session list. */
export function captured(id) {
  const by = {}; let total = 0, n = 0;
  SESSIONS.filter((s) => s.t === id && s.state !== 'stack').forEach((s) => { const m = mins(s); by[s.f] = (by[s.f] || 0) + m; total += m; n++; });
  return { total, by, n };
}
export const fmtM = (m) => (m >= 60 ? `${Math.floor(m / 60)} h${m % 60 ? ' ' + String(m % 60).padStart(2, '0') : ''}` : `${m} min`);

/* ---------- Calibration data (invented, consistent with the session list) ---------- */
export const CAMS = { c: 'ASI2600MM', h: 'Poseidon-C PRO', d: 'Dwarf 3' };
/* Light metadata that the session list does not carry. */
export const lightMeta = (s) => ({ cam: CAMS[s.rig], gain: s.t === 'n7000' ? 0 : s.rig === 'd' ? 60 : s.rig === 'h' ? 125 : 100, offset: s.rig === 'c' ? 50 : 10, temp: s.rig === 'd' ? 15 : -10, bin: 1 });
let mid = 0;
const M = (kind, cam, gain, offset, temp, exp, filter, frames, date, o = {}) => ({ id: 'ms' + ++mid, kind, cam, gain, offset, temp, exp, bin: 1, filter: filter || '', frames, date, state: 'master', soft: 'Siril', ...o });
export const MASTERS = [
  M('D', 'ASI2600MM', 100, 50, -10, 300, '', 30, '2026-12-02'),
  M('D', 'ASI2600MM', 100, 50, -10, 180, '', 30, '2026-12-02'),
  M('D', 'ASI2600MM', 100, 50, -10, 60, '', 30, '2026-12-02'),
  M('D', 'ASI2600MM', 100, 50, -10, 120, '', 30, '2026-12-02'),
  M('B', 'ASI2600MM', 100, 50, -10, 0.001, '', 50, '2026-12-02'),
  M('F', 'ASI2600MM', 100, 50, -10, 1.2, 'L', 25, '2026-12-15', { soft: 'PixInsight' }),
  M('F', 'ASI2600MM', 100, 50, -10, 1.6, 'R', 25, '2026-12-15', { soft: 'PixInsight' }),
  M('F', 'ASI2600MM', 100, 50, -10, 1.5, 'G', 25, '2026-12-15', { soft: 'PixInsight' }),
  M('F', 'ASI2600MM', 100, 50, -10, 1.9, 'B', 25, '2026-12-15', { soft: 'PixInsight' }),
  M('F', 'ASI2600MM', 100, 50, -10, 4.0, 'Ha', 25, '2026-12-15'),
  M('F', 'ASI2600MM', 100, 50, -10, 4.2, 'OIII', 25, '2024-12-08'),
  M('F', 'ASI2600MM', 100, 50, -10, 1.3, 'L', 25, '2024-12-26'),
  M('D', 'Poseidon-C PRO', 125, 10, -5, 120, '', 20, '2025-08-30'),
  M('F', 'Poseidon-C PRO', 125, 10, -5, 0.8, 'L', 20, '2025-08-22'),
  M('D', 'Dwarf 3', 60, 10, 15, 60, '', 20, '2025-09-02'),
  M('D', 'Dwarf 3', 60, 10, 15, 30, '', 20, '2025-09-02'),
];
/* Raw sets waiting to be stacked: the frames are in the library, the master is not. */
export const RAW0 = [
  M('F', 'ASI2600MM', 100, 50, -10, 1.4, 'L', 20, '2026-12-16', { state: 'raw' }),
  M('F', 'ASI2600MM', 100, 50, -10, 1.8, 'R', 20, '2026-12-16', { state: 'raw' }),
  M('F', 'ASI2600MM', 100, 50, -10, 1.7, 'G', 20, '2026-12-16', { state: 'raw' }),
  M('F', 'ASI2600MM', 100, 50, -10, 2.1, 'B', 20, '2026-12-16', { state: 'raw' }),
  M('F', 'ASI2600MM', 100, 50, -10, 4.1, 'SII', 20, '2024-12-08', { state: 'raw' }),
  M('F', 'ASI2600MM', 100, 50, -10, 4.0, 'Ha', 20, '2024-12-26', { state: 'raw' }),
  M('D', 'Poseidon-C PRO', 0, 10, -5, 120, '', 20, '2025-08-23', { state: 'raw' }),
  M('F', 'Poseidon-C PRO', 125, 10, -5, 0.9, 'L', 20, '2025-08-23', { state: 'raw' }),
  M('F', 'Dwarf 3', 60, 10, 15, 0.5, 'Astro', 15, '2025-09-01', { state: 'raw' }),
  M('B', 'ASI2600MM', 100, 50, -10, 0.001, '', 50, '2026-12-14', { state: 'raw' }),
  M('D', 'ASI2600MM', 100, 50, -10, 300, '', 30, '2026-12-14', { state: 'raw' }),
];
export const KIND = { D: 'Dark', F: 'Flat', B: 'Bias' };
export const nightKey = (s) => s.night;
const MON = { Jan: '01', Feb: '02', Mar: '03', Apr: '04', May: '05', Jun: '06', Jul: '07', Aug: '08', Sep: '09', Oct: '10', Nov: '11', Dec: '12' };
export const isoNight = (n) => { const [d, m, y] = n.split(' '); return `${y}-${MON[m]}-${d.padStart(2, '0')}`; };
