/* Iteration 10: large frame viewer. One canvas per frame (generated star field, natural size 1800 x 1200), zoom and pan, a filmstrip with marks,
   and a 3 x 3 inspection panel (four corners, four edge midpoints, centre, each at 100%) with stats. Everything is a fixture; nothing reads a file.
   State lives on the pane state P: fz ('fit' or a scale), fcx / fcy (image point at the centre of the view), ftile, fcmp, fstat. */
import { SESSIONS, RIGS } from './data.js';
import { sm, esc, fl, paint } from './app.js';
import { frameList } from './screens4a.js';
import { regAct, regKey, toast } from './shared-core.js';
import { defineMenu } from './shared-menu.js';
import { HK, hk, legend } from './hotkeys.js';

const WHISK = 36, ECC_MIN = 0.2; /* full whisker length per unit eccentricity (px); no whisker at or below this eccentricity */
export const W = 1800, H = 1200, ZMAX = 4;
const TILES = ['Top left', 'Top', 'Top right', 'Left', 'Centre', 'Right', 'Bottom left', 'Bottom', 'Bottom right'];

/* ---- stats: one array drives the global table, the tile table column and the tile overlay. Add, remove or reorder rows here only.
   g(b): value for the whole frame from the frame's base numbers; t(v, d): value for a tile, d = 0 at the centre, 1 in a corner.
   tile: shown on the tile overlay. */
export const STATS = [
  { id: 'fwhm', graph: true, label: 'FWHM', unit: 'px', dp: 2, tile: true, g: (b) => b.hfr * 1.9, t: (v, d) => v * (1 + 0.35 * d) },
  { id: 'fitted', label: 'Fitted', dp: 0, g: (b) => b.stars * 0.82, t: (v, d) => (v / 9) * (1 - 0.15 * d) },
  { id: 'hfr', graph: true, label: 'HFR', unit: 'px', dp: 2, g: (b) => b.hfr, t: (v, d) => v * (1 + 0.3 * d) },
  { id: 'ecc', graph: true, label: 'Eccentricity', short: 'Ecc', dp: 2, tile: true, g: (b) => b.ecc, t: (v, d) => v + 0.25 * d * d },
  { id: 'stars', graph: true, label: 'Stars', dp: 0, tile: true, g: (b) => b.stars, t: (v, d) => (v / 9) * (1 - 0.12 * d) },
  { id: 'noise', graph: true, label: 'Noise', dp: 1, g: (b) => b.noise, t: (v, d) => v * (1 + 0.05 * d) },
  /* SNR: whole image only, a fixture shaped like the proposed definition (mean - median) / MRS noise (whole-image-snr-real-data.md); change g here only. */
  { id: 'snr', graph: true, whole: true, label: 'SNR', dp: 2, g: (b) => (b.stars * 0.04) / b.noise, t: () => null },
  { id: 'med', graph: true, label: 'Background', dp: 0, g: (b) => b.med, t: (v, d) => v * (1 + 0.02 * d) },
];
/* intrinsic quality of the generated frame, not the mark: frame 3 of a longer session is the guiding-trail frame */
const trail = (s, f) => s.frames > 3 && f.i === 2;
const base = (s, f) => { const bad = trail(s, f), hfr = +f.hfr * (bad ? 1.5 : 1); return { hfr, ecc: 0.38 + ((f.i * 5) % 9) / 100 + (bad ? 0.2 : 0), stars: 180 + ((f.i * 23) % 60) - (bad ? 40 : 0), noise: 4.1 + (f.i % 5) / 10, med: 1180 + ((f.i * 41) % 90) }; };
const dist = (k) => Math.hypot((k % 3) - 1, Math.floor(k / 3) - 1) / Math.SQRT2;
export const fmt = (st, v) => (v == null ? '–' : st.dp ? v.toFixed(st.dp) : String(Math.round(v)));
export const statGlobal = (s, f) => { const b = base(s, f); return STATS.map((st) => st.g(b)); };
export const statTile = (s, f, k) => { const b = base(s, f), d = dist(k), j = 1 + (((f.i * 7 + k * 5) % 7) - 3) / 100; return STATS.map((st) => { const v = st.t(st.g(b), d); return v == null ? null : v * (st.id === 'stars' ? 1 : j); }); };

/* ---- generated frames ---- */
const rng = (seed) => { let z = seed >>> 0 || 1; return () => { z = (z + 0x6d2b79f5) >>> 0; let t = z; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }; };
const jit = (s, f) => { const r = rng(seedOf(s) + f.i * 977); return [(r() - 0.5) * 6, (r() - 0.5) * 6]; };
const seedOf = (s) => [...s.id].reduce((a, c) => a * 31 + c.charCodeAt(0), 7);
const FIELD = new Map();
const field = (s) => {
  if (FIELD.has(s.id)) return FIELD.get(s.id);
  const r = rng(seedOf(s)), st = Array.from({ length: 1400 }, () => ({ x: r() * W, y: r() * H, a: 0.1 + 0.9 * Math.pow(r(), 5) }));
  FIELD.set(s.id, st); return st;
};
function paintFrame(cv, s, f) {
  const k = cv.width / W, c = cv.getContext('2d'), b = base(s, f), bad = trail(s, f), r = rng(seedOf(s) + f.i * 977);
  c.fillStyle = `rgb(${10 + (b.med - 1180) / 14 | 0},${14 + (b.med - 1180) / 14 | 0},${22 + (b.med - 1180) / 10 | 0})`; c.fillRect(0, 0, cv.width, cv.height);
  const neb = (x, y, rad, a) => { const g = c.createRadialGradient(x * k, y * k, 0, x * k, y * k, rad * k); g.addColorStop(0, `rgba(70,90,140,${a})`); g.addColorStop(1, 'rgba(70,90,140,0)'); c.fillStyle = g; c.fillRect(0, 0, cv.width, cv.height); };
  neb(620, 520, 520, 0.2); neb(1300, 800, 420, 0.14);
  const jx = (r() - 0.5) * 6, jy = (r() - 0.5) * 6, sg = b.hfr * 0.85;
  c.globalCompositeOperation = 'lighter';
  for (const t of field(s)) {
    const x = t.x + jx, y = t.y + jy, dx = x - W / 2, dy = y - H / 2, d = Math.hypot(dx, dy) / Math.hypot(W / 2, H / 2);
    const e = bad ? 2.6 : 1 + (0.12 + 1.1 * d * d) * (b.ecc / 0.42), ang = bad ? 0.35 : Math.atan2(dy, dx), R = sg * (3.5 + 5 * t.a) * k;
    c.save(); c.translate(x * k, y * k); c.rotate(ang); c.scale(e, 1);
    const q = bad ? 0.3 : 1, g = c.createRadialGradient(0, 0, 0, 0, 0, R); g.addColorStop(0, `rgba(255,250,240,${Math.min(1, t.a + 0.2) * q})`); g.addColorStop(0.3, `rgba(220,230,255,${t.a * 0.5 * q})`); g.addColorStop(1, 'rgba(200,215,255,0)');
    c.fillStyle = g; c.beginPath(); c.arc(0, 0, R, 0, 6.2832); c.fill(); c.restore();
  }
  if (k > 0.5) { c.fillStyle = 'rgba(255,255,255,.07)'; for (let i = 0; i < 2600; i++) c.fillRect(r() * cv.width, r() * cv.height, 1, 1); }
  c.globalCompositeOperation = 'source-over';
}
const FULL = new Map(), THUMB = new Map();
const mk = (w, h) => { const cv = document.createElement('canvas'); cv.width = w; cv.height = h; return cv; };
export function fullOf(s, f) { const key = s.id + ':' + f.i; if (!FULL.has(key)) { if (FULL.size >= 8) FULL.delete(FULL.keys().next().value); const cv = mk(W, H); paintFrame(cv, s, f); FULL.set(key, cv); } return FULL.get(key); }
const thumbOf = (s, f) => { const key = s.id + ':' + f.i; if (!THUMB.has(key)) { const cv = mk(144, 96); paintFrame(cv, s, f); THUMB.set(key, cv); } return THUMB.get(key); };

/* ---- marks: s.fx[i] is 1 usable, 0 unusable, 2 unreviewed; no entry = the generated default ---- */
export const markOf = (s, f) => { const v = s.fx && s.fx[f.i]; return v === 2 ? 'un' : v === 1 ? 'good' : v === 0 ? 'bad' : f.ok ? 'good' : 'bad'; };
const MARK = { good: ['check', 'Usable'], bad: ['x', 'Unusable'], un: ['minus', 'Unreviewed'] };
function setMark(el, s, i, m) {
  s.fx ||= {}; s.fx[i] = m === 'good' ? 1 : m === 'bad' ? 0 : 2;
  s.usable = s.frames - frameList(s).filter((f) => !f.ok).length;
  toast(el, `Frame ${i + 1} ${MARK[m][1].toLowerCase()}`);
}

/* ---- view geometry ---- */
const sOf = (el) => SESSIONS.find((x) => x.id === (el._p.screen === 'session' ? el._p.id : el._p.pid));
const curOf = (P) => (P.screen === 'session' ? P.fcur : P.pcur) || 0;
function geo(el) {
  const P = el._p, vp = el.querySelector('.fvp'), cw = vp.clientWidth, ch = vp.clientHeight, fit = Math.min(cw / W, ch / H);
  const sc = !P.fz || P.fz === 'fit' ? fit : Math.min(ZMAX, Math.max(fit, P.fz));
  const cl = (v, full, dim) => { const half = dim / 2 / sc; return full * sc <= dim ? full / 2 : Math.min(full - half, Math.max(half, v)); };
  P.fcx = cl(P.fcx ?? W / 2, W, cw); P.fcy = cl(P.fcy ?? H / 2, H, ch);
  return { vp, cw, ch, fit, sc };
}
function drawMain(el) {
  const P = el._p, s = sOf(el), fr = s && frameList(s)[curOf(P)]; if (!fr || !el.querySelector('.fvp')) return;
  const g = geo(el), cv = g.vp.querySelector('canvas'), dpr = window.devicePixelRatio || 1;
  if (cv.width !== Math.round(g.cw * dpr) || cv.height !== Math.round(g.ch * dpr)) { cv.width = Math.round(g.cw * dpr); cv.height = Math.round(g.ch * dpr); }
  const c = cv.getContext('2d'); c.setTransform(dpr, 0, 0, dpr, 0, 0); c.fillStyle = '#0c1018'; c.fillRect(0, 0, g.cw, g.ch);
  c.imageSmoothingEnabled = g.sc < 1; c.drawImage(fullOf(s, fr), g.cw / 2 - P.fcx * g.sc, g.ch / 2 - P.fcy * g.sc, W * g.sc, H * g.sc);
  /* Compare in the main view: the previous frame fills the right of the split, same zoom and pan, so the two line up star for star */
  if (P.fcmp && P.screen === 'session') {
    const fl2 = frameList(s), pv = fl2[(curOf(P) - 1 + fl2.length) % fl2.length], sx = (P.fsplit ?? 0.5) * g.cw;
    c.save(); c.beginPath(); c.rect(sx, 0, g.cw - sx, g.ch); c.clip(); c.drawImage(fullOf(s, pv), g.cw / 2 - P.fcx * g.sc, g.ch / 2 - P.fcy * g.sc, W * g.sc, H * g.sc); c.restore();
  }
  const pct = Math.round(g.sc * 100) + '%', fitOn = !P.fz || P.fz === 'fit';
  g.vp.dataset.zoom = String(Math.round(g.sc * 100)); g.vp.dataset.fit = fitOn ? '1' : '0';
  const lb = el.querySelector('.fzl'); if (lb && lb.textContent !== pct) lb.textContent = pct;
  el.querySelectorAll('[data-fz]').forEach((b) => { const on = b.dataset.fz === 'fit' ? fitOn : b.dataset.fz === '1' ? !fitOn && Math.abs(g.sc - 1) < 0.005 : b.dataset.fz === '2' ? !fitOn && Math.abs(g.sc - 2) < 0.005 : null; if (on !== null) b.setAttribute('aria-pressed', String(on)); });
}
function drawTiles(el) {
  const P = el._p, s = sOf(el); if (!s) return; const frames = frameList(s), cur = frames[curOf(P)], prev = frames[(curOf(P) - 1 + frames.length) % frames.length];
  el.querySelectorAll('canvas[data-tk]').forEach((cv) => {
    const k = +cv.dataset.tk, f = cv.dataset.src === 'prev' ? prev : cur, dpr = window.devicePixelRatio || 1, w = cv.clientWidth, h = cv.clientHeight; if (!w || !h) return;
    cv.width = Math.round(w * dpr); cv.height = Math.round(h * dpr);
    const [px, py] = tileCentre(k, w, h), c = cv.getContext('2d'); c.imageSmoothingEnabled = false;
    c.drawImage(fullOf(s, f), Math.round(px - w / 2), Math.round(py - h / 2), w, h, 0, 0, cv.width, cv.height);
  });
  /* whiskers, per the metrics research proposal: only stars with eccentricity above ECC_MIN, length proportional to ecc, FWHM circle of radius FWHM / 2 */
  el.querySelectorAll('svg[data-tw]').forEach((sv) => {
    const k = +sv.dataset.tw, f = sv.dataset.src === 'prev' ? prev : cur, cv = sv.parentElement.querySelector(`canvas[data-tk="${k}"][data-src="${sv.dataset.src}"]`), w = cv.clientWidth, h = cv.clientHeight; if (!w || !h) return;
    const [px, py] = tileCentre(k, w, h), x0 = px - w / 2, y0 = py - h / 2, [jx, jy] = jit(s, f), b = base(s, f), bad = trail(s, f); let out = '', n = 0;
    sv.setAttribute('viewBox', `0 0 ${w} ${h}`);
    for (const lim of [0.12, 0]) { if (n) break; for (const t of field(s)) {
      const x = t.x + jx - x0, y = t.y + jy - y0; if (t.a < lim || x < 4 || y < 4 || x > w - 4 || y > h - 4) continue;
      const dx = t.x + jx - W / 2, dy = t.y + jy - H / 2, d = Math.hypot(dx, dy) / Math.hypot(W / 2, H / 2), e = bad ? 2.6 : 1 + (0.12 + 1.1 * d * d) * (b.ecc / 0.42), ecc = Math.sqrt(1 - 1 / (e * e)), a = bad ? 0.35 : Math.atan2(dy, dx), half = WHISK * ecc / 2, fw = b.hfr * 1.9 * (1 + 0.35 * d);
      if (ecc <= ECC_MIN) continue;
      out += `<circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="${(fw / 2).toFixed(1)}"/><line x1="${(x - Math.cos(a) * half).toFixed(1)}" y1="${(y - Math.sin(a) * half).toFixed(1)}" x2="${(x + Math.cos(a) * half).toFixed(1)}" y2="${(y + Math.sin(a) * half).toFixed(1)}"/>`; if (++n >= 14) break;
    } }
    sv.innerHTML = out;
  });
  el.querySelectorAll('canvas[data-fd]').forEach((cv) => { const f = frames[curOf(P)], dpr = window.devicePixelRatio || 1, w = cv.clientWidth; if (!w || !f) return; cv.width = Math.round(w * dpr); cv.height = Math.round(w * dpr * H / W); cv.getContext('2d').drawImage(fullOf(s, f), 0, 0, cv.width, cv.height); });
  el.querySelectorAll('canvas[data-th]').forEach((cv) => { const f = frames[+cv.dataset.th]; if (f) { const c = cv.getContext('2d'); c.drawImage(thumbOf(s, f), 0, 0); } });
  const st = el.querySelector('.fstrip9'), on = st && st.querySelector('.fth.on'); if (on) st.scrollLeft = Math.max(0, on.offsetLeft - st.clientWidth / 2 + on.offsetWidth / 2);
}
/* centre of tile k's crop, kept inside the frame so corner tiles touch the corner */
const tileCentre = (k, w, h) => [k % 3 === 0 ? w / 2 : k % 3 === 2 ? W - w / 2 : W / 2, Math.floor(k / 3) === 0 ? h / 2 : Math.floor(k / 3) === 2 ? H - h / 2 : H / 2];
const redraw = (el) => { drawMain(el); };

/* ---- zoom and pan, direct on the canvas (no re-render) ---- */
function zoomTo(el, sc, ax, ay) { /* sc: 'fit' or a scale; (ax, ay): client point that stays put, default the view centre */
  const P = el._p, g = geo(el), r = g.vp.getBoundingClientRect(), ox = (ax ?? r.left + g.cw / 2) - r.left - g.cw / 2, oy = (ay ?? r.top + g.ch / 2) - r.top - g.ch / 2;
  if (sc === 'fit') { P.fz = 'fit'; P.fcx = W / 2; P.fcy = H / 2; return redraw(el); }
  const n = Math.min(ZMAX, sc);
  if (n <= g.fit * 1.001) { P.fz = 'fit'; P.fcx = W / 2; P.fcy = H / 2; return redraw(el); }
  P.fcx += ox / g.sc - ox / n; P.fcy += oy / g.sc - oy / n; P.fz = n; redraw(el);
}
const zstep = (el, f, ax, ay) => { const g = geo(el); zoomTo(el, g.sc * f, ax, ay); };
const paneOf = (n) => n.closest && n.closest('.pane');
document.addEventListener('wheel', (e) => { const vp = e.target.closest && e.target.closest('.fvp'); if (!vp) return; e.preventDefault(); zstep(paneOf(vp), e.deltaY < 0 ? 1.25 : 0.8, e.clientX, e.clientY); }, { passive: false });
document.addEventListener('click', (e) => { const b = e.target.closest && e.target.closest('[data-fz]'); if (!b) return; const el = paneOf(b), v = b.dataset.fz; if (v === 'in') zstep(el, 1.25); else if (v === 'out') zstep(el, 0.8); else zoomTo(el, v === 'fit' ? 'fit' : +v); });
let drag = null;
document.addEventListener('pointerdown', (e) => { const cv = e.target.closest && e.target.closest('.fvp'); if (!cv || e.button) return; const el = paneOf(cv), P = el._p; drag = { el, x: e.clientX, y: e.clientY, cx: P.fcx, cy: P.fcy }; cv.setPointerCapture(e.pointerId); cv.classList.add('grab'); });
document.addEventListener('pointermove', (e) => { if (!drag) return; const P = drag.el._p, g = geo(drag.el); P.fcx = drag.cx - (e.clientX - drag.x) / g.sc; P.fcy = drag.cy - (e.clientY - drag.y) / g.sc; redraw(drag.el); });
const endDrag = () => { if (drag) drag.el.querySelector('.fvp')?.classList.remove('grab'); drag = null; };
document.addEventListener('pointerup', endDrag); document.addEventListener('pointercancel', endDrag);
/* Open on Review: double-click, or Enter on a focused frame, anywhere an image or frame row stands for a frame (Details image and rows, Sessions Details pane).
   Inside the Review viewer itself double-click keeps its zoom meaning (Fit / 100%), so no second toggle is needed there; the filmstrip is already on Review. */
export const openReview = (el, sid, frame) => {
  const P = el._p; if (P.screen === 'session' && P.id === sid) { P.fcur = frame; P.stab = 'review'; paint(el); return; }
  window.__pvOpen = { sid, frame }; location.hash = '#/session/condensed/' + sid;
};
const openTarget = (n) => { const o = n.closest && n.closest('[data-open]'); if (!o || !paneOf(o)) return null; const el = paneOf(o), P = el._p; return { el, sid: o.dataset.sid || P.id, frame: +o.dataset.open }; };
/* a click repaints the pane, so the dblclick can land on a detached node: remember what the first press hit */
let lastDown = null;
/* the browser drops dblclick when the first click replaced the node, so a second press on the same frame within the double-click time counts too */
document.addEventListener('pointerdown', (e) => {
  if (e.button || e.shiftKey || e.ctrlKey || e.metaKey) { lastDown = null; return; }
  const o = openTarget(e.target), now = Date.now(); if (!o || e.target.closest('.rv11')) { lastDown = null; return; }
  if (lastDown && lastDown.sid === o.sid && lastDown.frame === o.frame && now - lastDown.t < 450) { lastDown = null; e.preventDefault(); e.stopImmediatePropagation(); openReview(o.el, o.sid, o.frame); return; }
  lastDown = { ...o, t: now };
}, true);
document.addEventListener('dblclick', (e) => { const o = openTarget(e.target) || (lastDown && Date.now() - lastDown.t < 800 ? lastDown : null); if (o && !(e.target.closest && e.target.closest('.rv11'))) { e.preventDefault(); openReview(o.el, o.sid, o.frame); e.stopImmediatePropagation(); } }, true);
document.addEventListener('keydown', (e) => {
  if (hk(e, ['session']) !== 'frame.open') return; const a = document.activeElement, o = a && a.matches && a.matches('[data-open]') && !a.closest('.rv11') ? openTarget(a) : null;
  if (o) { e.preventDefault(); e.stopImmediatePropagation(); openReview(o.el, o.sid, o.frame); }
}, true);
document.addEventListener('dblclick', (e) => { const vp = e.target.closest && e.target.closest('.fvp'); if (!vp) return; const el = paneOf(vp), P = el._p; if (!P.fz || P.fz === 'fit') zoomTo(el, 1, e.clientX, e.clientY); else zoomTo(el, 'fit'); });

/* ---- actions and keys ---- */
regAct('f10mark', ({ el, P, arg }) => { markMany(el, sOf(el), P, arg); return true; });
regAct('f10tile', ({ el, arg }) => { goTile(el, +arg); return true; });
regAct('s3prev', ({ P }) => { if (window.innerWidth >= PREV_MIN) P.prevOn = !P.prevOn; return true; });
regAct('f10pf', ({ P, arg }) => { P.pcur = +arg; return true; });
regAct('f10cmp', ({ P }) => { P.fcmp = !P.fcmp; return true; });
regAct('f10stats', ({ P }) => { P.fstat = P.fstat === false; return true; });
/* keys come from the one registry (hotkeys.js); this file maps action ids to behaviour */
const SES = ['session', 'review'], LIST = ['sessions', 'preview'];
const KEYS_REVIEW = legend(SES), KEYS_DETAILS = legend(['session']);
defineMenu('frame', { items: HK.filter((h) => h.scope === 'session' && /^[a-z]$/.test(h.keys[0])).map((h) => ({ id: h.id, key: h.keys[0], label: h.label, run: () => {} })) });

/* hide / show the sidebar: remembered per browser, applied only where the Review viewer is on screen (see frames10.css) */
const SBK = 'pv-sb';
const sbOff = () => { try { return localStorage.getItem(SBK) === '1'; } catch (e) { return false; } };
const sbApply = () => document.documentElement.classList.toggle('sb-off', sbOff());
sbApply();
const sbToggle = () => { try { localStorage.setItem(SBK, sbOff() ? '0' : '1'); } catch (e) { /* private mode: not remembered */ } sbApply(); };
regAct('f11sb', () => { sbToggle(); return true; });

/* move the selected tile in the 3 x 3 grid and pan the main view there (same effect as a click on the tile) */
function goTile(el, k) {
  const P = el._p, g = geo(el), [x, y] = tileCentre(k, g.cw / g.sc, g.ch / g.sc); P.ftile = k; if (!P.fz || P.fz === 'fit') P.fz = 1; P.fcx = x; P.fcy = y;
}
const moveTile = (P, el, dc, dr) => { const k = P.ftile ?? 4, c = Math.max(0, Math.min(2, (k % 3) + dc)), r = Math.max(0, Math.min(2, Math.floor(k / 3) + dr)); goTile(el, r * 3 + c); };
/* the frames a mark key acts on: every selected frame, else the current one */
const targets = (P) => (P.fsel && P.fsel.size ? [...P.fsel].sort((a, b) => a - b) : [P.fcur || 0]);
function markMany(el, s, P, m) {
  const ids = targets(P); s.fx ||= {}; ids.forEach((i) => { s.fx[i] = m === 'good' ? 1 : m === 'bad' ? 0 : 2; });
  s.usable = s.frames - frameList(s).filter((f) => !f.ok).length;
  toast(el, ids.length > 1 ? `${ids.length} frames ${MARK[m][1].toLowerCase()}` : `Frame ${ids[0] + 1} ${MARK[m][1].toLowerCase()}`);
}
/* the frame a focused frame row or thumbnail stands for, else the current frame */
const focusedFrame = (P) => { const a = document.activeElement, o = a && a.closest && a.closest('[data-open]'); return o && o.closest('.pane') ? +o.dataset.open : a === document.body && P.ffocus != null ? P.ffocus : P.fcur || 0; };
/* remember the last focused frame row or thumbnail, so a key pressed while the repaint has not yet restored focus still acts on it */
document.addEventListener('focusin', (e) => { const o = e.target.closest && e.target.closest('[data-open]'), el = o && paneOf(o); if (el && el._p) el._p.ffocus = +o.dataset.open; else { const q = e.target.closest && paneOf(e.target); if (q && q._p) q._p.ffocus = null; } });
/* a focused button, link, field or slider keeps Space for itself */
const ownsSpace = () => { const a = document.activeElement; return !!a && a.matches && a.matches('button:not(.fth), a, input, select, textarea, [role=slider], [role=tab]'); };
const ACT = {
  'frame.next': (P, el, s) => { P.fcur = ((P.fcur || 0) + 1) % s.frames; },
  'frame.prev': (P, el, s) => { P.fcur = ((P.fcur || 0) - 1 + s.frames) % s.frames; },
  'mark.good': (P, el, s) => markMany(el, s, P, 'good'),
  'mark.bad': (P, el, s) => markMany(el, s, P, 'bad'),
  'mark.un': (P, el, s) => markMany(el, s, P, 'un'),
  'sel.toggle': (P) => { if (ownsSpace()) return false; const i = focusedFrame(P); P.fsel ||= new Set(); P.fsel.has(i) ? P.fsel.delete(i) : P.fsel.add(i); P.fanchor = i; },
  'sel.all': (P, el, s) => { P.fsel = P.fsel && P.fsel.size === s.frames ? new Set() : new Set(frameList(s).map((f) => f.i)); },
  'view.sidebar': () => sbToggle(),
  'zoom.in': (P, el) => zstep(el, 1.25), 'zoom.out': (P, el) => zstep(el, 0.8), 'zoom.fit': (P, el) => zoomTo(el, 'fit'), 'zoom.100': (P, el) => zoomTo(el, 1), 'zoom.200': (P, el) => zoomTo(el, 2),
  'view.compare': (P) => { P.fcmp = !P.fcmp; }, 'view.stats': (P) => { P.fstat = P.fstat === false; },
  'pan.left': (P, el) => { P.fcx -= 80 / geo(el).sc; }, 'pan.right': (P, el) => { P.fcx += 80 / geo(el).sc; }, 'pan.up': (P, el) => { P.fcy -= 80 / geo(el).sc; }, 'pan.down': (P, el) => { P.fcy += 80 / geo(el).sc; },
  'tile.left': (P, el) => moveTile(P, el, -1, 0), 'tile.right': (P, el) => moveTile(P, el, 1, 0), 'tile.up': (P, el) => moveTile(P, el, 0, -1), 'tile.down': (P, el) => moveTile(P, el, 0, 1),
  'prev.next': (P, el, s) => { P.pcur = ((P.pcur || 0) + 1) % s.frames; }, 'prev.prev': (P, el, s) => { P.pcur = ((P.pcur || 0) - 1 + s.frames) % s.frames; },
  'ses.toggle': (P) => { if (ownsSpace()) return false; const id = P.cursor || (document.activeElement && document.activeElement.closest && (document.activeElement.closest('tr.srow') || {}).dataset?.arg); if (!id) return false; P.sel.has(id) ? P.sel.delete(id) : P.sel.add(id); P.anchor = id; },
  'ses.all': (P) => { const vis = P.vis || []; P.sel = P.sel.size === vis.length ? new Set() : new Set(vis); },
};
/* which scopes are live for a pane right now */
const scopesOf = (el, P) => (P.screen === 'session' ? (el.querySelector('.rv11') ? SES : ['session']) : P.screen === 'sessions' ? (P.prevOn && P.pid && P.sel && P.sel.size === 1 ? LIST : ['sessions']) : []);
const typingNow = () => /INPUT|SELECT|TEXTAREA/.test((document.activeElement || {}).tagName || '');
function dispatch(e, el, P) {
  if (P.menu || P.stack.length) return false;
  const id = hk(e, scopesOf(el, P)); if (!id || !ACT[id]) return false; /* registry ids without an entry here (the Sessions row keys) belong to screens3a.js */
  const s = sOf(el); if (!s && !id.startsWith('ses.')) return false;
  const a = document.activeElement, fo = a && a.closest && a.closest('[data-open]'), key = fo ? `[data-open="${fo.dataset.open}"]${fo.closest('.fd11') ? '.fth' : fo.tagName === 'TR' ? '' : '.fth'}` : null, inFd = fo && fo.closest('.fd11'), tagTr = fo && fo.tagName === 'TR';
  const done = ACT[id](P, el, s) !== false;
  /* keep focus on the same frame row or thumbnail across the repaint, so Space and the mark keys keep acting on it */
  if (done && fo) setTimeout(() => { const n = el.querySelector(tagTr ? `tr${key}` : `${inFd ? '.fd11 ' : '.rv11 '}${key}`); if (n) n.focus(); }, 0);
  return done;
}
regKey((e, el, P) => dispatch(e, el, P), true);
/* chords with Ctrl or Cmd (tile moves, select all): the shared hotkey listener skips them, so they get their own */
document.addEventListener('keydown', (e) => {
  if (!(e.ctrlKey || e.metaKey) || typingNow()) return;
  for (const el of document.querySelectorAll('.pane')) { const P = el._p; if (P && dispatch(e, el, P)) { e.preventDefault(); e.stopImmediatePropagation(); paint(el); return; } }
}, true);
/* frame rows and thumbnails: Shift+click selects a range from the last picked frame, Ctrl/Cmd+click toggles one; a plain click still makes it current */
document.addEventListener('click', (e) => {
  const o = e.target.closest && e.target.closest('[data-open]'); if (!o || !(e.shiftKey || e.ctrlKey || e.metaKey) || e.target.closest('input, label')) return;
  const el = paneOf(o), P = el._p; if (P.screen !== 'session') return; const i = +o.dataset.open; P.fsel ||= new Set();
  if (e.shiftKey && P.fanchor != null) { const [a, b] = [P.fanchor, i].sort((x, y) => x - y); if (!e.ctrlKey && !e.metaKey) P.fsel.clear(); for (let k = a; k <= b; k++) P.fsel.add(k); }
  else { P.fsel.has(i) ? P.fsel.delete(i) : P.fsel.add(i); P.fanchor = i; }
  e.preventDefault(); e.stopImmediatePropagation(); paint(el);
}, true);
/* the Compare split handle: pointer drag, and Left / Right while it has focus (updates in place so focus stays) */
let sdrag = null;
const setSplit = (el, v) => { const P = el._p; P.fsplit = Math.max(0.05, Math.min(0.95, v)); const h = el.querySelector('.fsplit'); if (h) { h.style.left = P.fsplit * 100 + '%'; h.setAttribute('aria-valuenow', String(Math.round(P.fsplit * 100))); } drawMain(el); };
document.addEventListener('pointerdown', (e) => { const h = e.target.closest && e.target.closest('.fsplit'); if (!h || e.button) return; sdrag = { el: paneOf(h), vp: h.closest('.fvp') }; h.setPointerCapture(e.pointerId); h.focus(); e.stopPropagation(); }, true);
document.addEventListener('pointermove', (e) => { if (!sdrag) return; const r = sdrag.vp.getBoundingClientRect(); setSplit(sdrag.el, (e.clientX - r.left) / r.width); });
document.addEventListener('pointerup', () => { sdrag = null; });
document.addEventListener('keydown', (e) => {
  const h = document.activeElement; if (!h || !h.classList || !h.classList.contains('fsplit') || e.shiftKey || e.ctrlKey || e.metaKey) return;
  const id = hk(e, ['session']); if (id !== 'frame.next' && id !== 'frame.prev') return; /* the slider borrows the frame-step keys while it has focus */
  const el = paneOf(h); e.preventDefault(); e.stopImmediatePropagation(); setSplit(el, (el._p.fsplit ?? 0.5) + (id === 'frame.next' ? 0.05 : -0.05));
}, true);

/* ---- markup ---- */
const mbtn = (m, v, label, key) => `<button class="btn btn-sm${m === v ? ' btn-primary' : ''}" data-a="f10mark" data-arg="${v}" aria-pressed="${m === v}" data-tip="${label} (${key})">${sm(MARK[v][0])}${label}</button>`;
const marks = (m) => `<span class="row-flex" style="gap:4px">${mbtn(m, 'good', 'Usable', 'P')}${mbtn(m, 'bad', 'Unusable', 'X')}${mbtn(m, 'un', 'Unreviewed', 'U')}</span>`;
const legend10 = (keys) => `<div class="fkeys" aria-label="Keys">${keys.map(([k, l]) => `<span><kbd>${k}</kbd>${l}</span>`).join('')}</div>`;
/* the filmstrip, on Review and on Details: click makes a frame current, Shift / Ctrl+click select, double-click or Enter opens Review (data-open) */
const stripOf = (s, frames, cur, fsel) => `<div class="fstrip9" role="listbox" aria-label="Frames" aria-multiselectable="true">${frames.map((f) => { const mm = markOf(s, f); return `<button class="fth${f.i === cur ? ' on' : ''}${mm === 'bad' ? ' bad' : ''}${mm === 'un' ? ' un' : ''}${fsel.has(f.i) ? ' sel' : ''}" role="option" aria-selected="${fsel.has(f.i)}" aria-current="${f.i === cur}" aria-label="Frame ${f.i + 1}, ${MARK[mm][1]}" data-a="s9frame" data-arg="${f.i}" data-open="${f.i}" data-tip="${esc(f.n)} · HFR ${f.hfr} · ${MARK[mm][1]}"><canvas data-th="${f.i}" width="144" height="96"></canvas><span class="fn">${f.i + 1}</span><span class="fm fm-${mm}">${sm(MARK[mm][0])}</span></button>`; }).join('')}</div>`;
/* Review tab: viewer, filmstrip and the 9-tile panel with stats. Fills the window height; the page does not scroll for it. */
export function frameViewer(P, s) {
  const frames = frameList(s), cur = Math.max(0, Math.min(frames.length - 1, P.fcur || 0)), cf = frames[cur], prev = frames[(cur - 1 + frames.length) % frames.length];
  if (P.fzId !== s.id) { P.fzId = s.id; P.fz = 'fit'; P.fcx = W / 2; P.fcy = H / 2; P.ftile = 4; }
  const m = markOf(s, cf), fsel = P.fsel || new Set(), tk = P.ftile ?? 4, sg = statGlobal(s, cf), st = statTile(s, cf, tk), sp = statGlobal(s, prev), showS = P.fstat !== false, sb = document.documentElement.classList.contains('sb-off');
  const bar = `<div class="fv-bar" role="toolbar" aria-label="Zoom and marks"><button class="btn btn-sm btn-quiet btn-icon" data-a="f11sb" aria-pressed="${sb}" aria-label="Sidebar" data-tip="Sidebar ([)">${sm('sidebar')}</button><span class="row-flex" style="gap:4px"><button class="btn btn-sm btn-quiet btn-icon" data-fz="out" aria-label="Zoom out" data-tip="Zoom out (−)">${sm('minus')}</button><span class="fzl t-data" aria-live="polite" data-tip="Zoom">100%</span><button class="btn btn-sm btn-quiet btn-icon" data-fz="in" aria-label="Zoom in" data-tip="Zoom in (+)">${sm('plus')}</button><button class="btn btn-sm" data-fz="fit" aria-pressed="true" data-tip="Fit (F)">Fit</button><button class="btn btn-sm" data-fz="1" aria-pressed="false" data-tip="100% (1)">100%</button><button class="btn btn-sm" data-fz="2" aria-pressed="false" data-tip="200% (2)">200%</button></span><span class="grow"></span>${marks(m)}</div>`;
  const strip = stripOf(s, frames, cur, fsel);
  const det = `<div class="fdet"><div class="row-flex fdh"><b>Frame ${cur + 1} of ${frames.length}</b><span class="t-meta trunc">${esc(cf.n)}</span><span class="t-meta">${cf.t}</span></div></div>`;
  const tile = (k) => {
    const vals = statTile(s, cf, k), ov = showS ? `<span class="ts">${STATS.map((x, i) => (x.tile ? `<span>${x.short || x.label}</span><b>${fmt(x, vals[i])}</b>` : '')).join('')}</span>` : '';
    const tip = `${TILES[k]} · ${STATS.map((x, i) => x.label + ' ' + fmt(x, vals[i])).join(' · ')}`, tw = (src) => (showS ? `<svg class="tw" data-tw="${k}" data-src="${src}" aria-hidden="true"></svg>` : '');
    return `<button class="f10-tile${P.fcmp ? ' cmp' : ''}${k === tk ? ' on' : ''}" data-a="f10tile" data-arg="${k}" aria-label="${TILES[k]}" aria-pressed="${k === tk}" data-tip="${esc(tip)}"><canvas data-tk="${k}" data-src="cur"></canvas>${P.fcmp ? `<canvas data-tk="${k}" data-src="prev"></canvas><span class="tn tn-c">${cur + 1}</span><span class="tn tn-p">${prev.i + 1}</span>` : ''}${tw('cur')}${P.fcmp ? tw('prev') : ''}<span class="tl">${TILES[k]}</span>${ov}</button>`;
  };
  const stat = `<table class="tbl dense tbl-plain fstat"><thead><tr><th>Stat</th><th class="num">Frame</th><th class="num" data-tip="${TILES[tk]}">Tile</th>${P.fcmp ? `<th class="num">Prev</th>` : ''}</tr></thead><tbody>${STATS.map((x, i) => `<tr><td data-tip="${x.label}${x.unit ? ' (' + x.unit + ')' : ''}">${x.label}</td><td class="num">${fmt(x, sg[i])}</td><td class="num">${fmt(x, st[i])}</td>${P.fcmp ? `<td class="num">${fmt(x, sp[i])}</td>` : ''}</tr>`).join('')}</tbody></table>`;
  const side = `<aside class="fv-side" aria-label="Inspection"><div class="row-flex fsh"><b>${TILES[tk]}</b><span class="grow"></span><button class="btn btn-sm${P.fcmp ? ' btn-primary' : ''}" data-a="f10cmp" aria-pressed="${!!P.fcmp}" data-tip="Compare with previous frame (V)">Compare</button><button class="btn btn-sm${showS ? ' btn-primary' : ''}" data-a="f10stats" aria-pressed="${showS}" data-tip="Stats and whiskers on tiles (I)">Stats</button></div><div class="f10-tiles">${TILES.map((_, k) => tile(k)).join('')}</div>${stat}${legend10(KEYS_REVIEW)}</aside>`;
  const split = P.fcmp ? `<div class="fsplit" role="slider" tabindex="0" aria-label="Compare split" aria-valuemin="5" aria-valuemax="95" aria-valuenow="${Math.round((P.fsplit ?? 0.5) * 100)}" style="left:${(P.fsplit ?? 0.5) * 100}%"><span class="fsl fsl-c">${cur + 1}</span><span class="fsl fsl-p">${prev.i + 1}</span></div>` : '';
  return `<div class="fv10 rv11"><div class="fv-main">${bar}<div class="fvp" tabindex="0" role="application" aria-label="Frame ${cur + 1}, zoom and pan"><canvas></canvas><span class="fbadge ${m === 'bad' ? 'bad' : ''}">${sm(MARK[m][0])}${MARK[m][1]}</span>${split}</div>${strip}${det}</div>${side}</div>`;
}

/* Details tab: the selected frame, large, with its marks and the whole-frame stats. */
export function frameCard(P, s) {
  const frames = frameList(s), cur = Math.max(0, Math.min(frames.length - 1, P.fcur || 0)), cf = frames[cur], m = markOf(s, cf), sg = statGlobal(s, cf), fsel = P.fsel || new Set();
  return `<aside class="fd11" aria-label="Selected frame"><div class="row-flex fdh"><b>Frame ${cur + 1} of ${frames.length}</b><span class="t-meta trunc">${esc(cf.n)}</span><span class="grow"></span><span class="t-meta">${cf.t}</span></div><div class="fd-img" tabindex="0" role="img" aria-label="Frame ${cur + 1}, open in Review" data-open="${cur}" data-tip="Double-click to review"><canvas data-fd></canvas><span class="fbadge ${m === 'bad' ? 'bad' : ''}">${sm(MARK[m][0])}${MARK[m][1]}</span></div>${stripOf(s, frames, cur, fsel)}${marks(m)}${fsel.size ? `<span class="t-meta">${fsel.size} selected</span>` : ''}<table class="tbl dense tbl-plain fstat"><tbody>${STATS.map((x, i) => `<tr><td data-tip="${x.label}${x.unit ? ' (' + x.unit + ')' : ''}">${x.label}</td><td class="num">${fmt(x, sg[i])}</td><td class="t-3">${x.unit || ''}</td></tr>`).join('')}</tbody></table>${legend10(KEYS_DETAILS)}</aside>`;
}

/* draw canvases after every render and on resize */
function hydrate() { document.querySelectorAll('.pane').forEach((el) => { const fv = el.querySelector('.fv10, .fv10p, .fd11'); if (!fv || fv._d) return; fv._d = 1; drawMain(el); drawTiles(el); }); }
new MutationObserver(hydrate).observe(document.body, { childList: true, subtree: true });
window.addEventListener('resize', () => document.querySelectorAll('.pane').forEach((el) => { if (el.querySelector('.fv10, .fv10p, .fd11')) { drawMain(el); drawTiles(el); } }));

/* ---- Sessions preview: the selected session's frames beside the table (1280 px and wider only) ---- */
export const PREV_MIN = 1280;
export function previewPane(P, s, n) {
  if (!s) { P.pid = null; return `<aside class="s3prev"><span class="t-3">${n ? n + ' selected' : 'No selection'}</span></aside>`; }
  if (P.pid !== s.id) { P.pid = s.id; P.pcur = 0; P.fz = 'fit'; P.fcx = W / 2; P.fcy = H / 2; }
  const frames = frameList(s), cur = Math.min(P.pcur || 0, frames.length - 1), cf = frames[cur], m = markOf(s, cf);
  const q = s.q === 'good' ? `<span class="status">${sm('check')}Good</span>` : s.q === 'bad' ? `<span class="status status-warn">${sm('x')}Bad</span>` : '';
  const strip = `<div class="fstrip9" role="listbox" aria-label="Frames">${frames.map((f) => { const mm = markOf(s, f); return `<button class="fth${f.i === cur ? ' on' : ''}${mm === 'bad' ? ' bad' : ''}" role="option" aria-selected="${f.i === cur}" aria-label="Frame ${f.i + 1}, ${MARK[mm][1]}" data-a="f10pf" data-arg="${f.i}" data-open="${f.i}" data-sid="${s.id}" data-tip="${esc(f.n)} · ${MARK[mm][1]}"><canvas data-th="${f.i}" width="144" height="96"></canvas><span class="fn">${f.i + 1}</span><span class="fm fm-${mm}">${sm(MARK[mm][0])}</span></button>`; }).join('')}</div>`;
  const keys = legend(LIST), sg = statGlobal(s, cf);
  const facts = [['Target', s.tn || ''], ['Night', s.night], ['Rig', RIGS[s.rig] || ''], ['Frames', `${s.frames} × ${s.exp} s`]];
  return `<aside class="s3prev fv10p" aria-label="Details"><div class="row-flex fsh"><b class="trunc">${esc(s.tn || '')}</b>${fl(s.f)}<span class="grow"></span>${q}</div><dl class="kv s11facts">${facts.map(([k, v]) => `<dt>${k}</dt><dd class="trunc" data-tip="${esc(String(v))}">${esc(String(v))}</dd>`).join('')}</dl><div class="fvp" tabindex="0" role="application" aria-label="Frame ${cur + 1}" data-open="${cur}" data-sid="${s.id}"><canvas></canvas><span class="fbadge ${m === 'bad' ? 'bad' : ''}">${sm(MARK[m][0])}${MARK[m][1]}</span></div>${strip}<div class="row-flex fdh"><b>Frame ${cur + 1} of ${frames.length}</b><span class="t-meta trunc">${esc(cf.n)}</span><span class="grow"></span><span class="t-meta">${cf.t}</span></div><dl class="kv s11facts">${STATS.filter((x) => x.tile).map((x) => `<dt>${x.label}</dt><dd class="num">${fmt(x, sg[STATS.indexOf(x)])}</dd>`).join('')}</dl><div class="fkeys" aria-label="Keys">${keys.map(([k, l]) => `<span><kbd>${k}</kbd>${l}</span>`).join('')}</div></aside>`;
}
