/* Iteration 11: graphs on Session detail (a section on Details and the Graphs tab) and the one small SVG chart helper both use.
   One chart per metric flagged `graph` in STATS (frames10.js): value against frame, a muted session band (median +/- 1.4826 MAD) with the median line,
   outlier markers (ring and filled, so colour is not the only cue), the current frame ringed with a guide line, a readout line for the hovered or focused
   point. Click or Enter on a point selects that frame. Colours come from the app's CSS variables only (see frames10.css, ".chart"). Values are fixtures (statGlobal). */
import { frameList } from './screens4a.js';
import { STATS, statGlobal, fmt } from './frames10.js';
import { esc } from './app.js';
import { scaleLinear } from './vendor/d3/d3-scale.js';
import { line as d3line, area } from './vendor/d3/d3-shape.js';

const median = (a) => { const b = [...a].sort((x, y) => x - y), m = b.length >> 1; return b.length % 2 ? b[m] : (b[m - 1] + b[m]) / 2; };
const madOf = (v) => median(v.map((x) => Math.abs(x - median(v)))) * 1.4826;
/* shortcut: robust z-score on the MAD, plus a 5 % floor so a flat series flags nothing; upgrade to the app's sigma-clip when the real metric lands. */
export const outliers = (v) => { const md = median(v), mad = madOf(v) || 1e-9; return v.map((x) => Math.abs(x - md) / mad > 3 && Math.abs(x - md) > 0.05 * Math.abs(md)); };

/* chart({ id, label, vals, dp, cur, onPoint }) -> svg string */
export function chart({ id, label, vals, dp = 2, cur = 0, onPoint = 's9frame' }) {
  const W = 320, H = 132, L = 38, R = 10, T = 16, B = 20, n = vals.length, md = median(vals), mad = madOf(vals), out = outliers(vals), f = (v) => v.toFixed(dp);
  /* d3 geometry (vendor/d3), the same primitives visx uses: a nice linear y scale with its ticks, a point x scale over frames, line and area paths */
  const ys = scaleLinear().domain([Math.min(...vals, md - mad), Math.max(...vals, md + mad)]).nice(4).range([H - B, T]);
  const xsc = scaleLinear().domain([0, Math.max(1, n - 1)]).range(n === 1 ? [(L + W - R) / 2, (L + W - R) / 2] : [L, W - R]);
  const X = (i) => xsc(i), Y = (v) => ys(v), c = Math.min(n - 1, cur), tk = ys.ticks(4), tf = ys.tickFormat(4);
  const grid = tk.map((v) => `<line class="cg" x1="${L}" x2="${W - R}" y1="${Y(v).toFixed(1)}" y2="${Y(v).toFixed(1)}"/>`).join('');
  const ylab = tk.map((v) => `<text class="ct" x="${L - 4}" y="${(Y(v) + 3).toFixed(1)}" text-anchor="end">${tf(v)}</text>`).join('');
  const xs = n < 4 ? [...Array(n).keys()] : [0, Math.floor((n - 1) / 2), n - 1], xlab = xs.map((i) => `<text class="ct" x="${X(i).toFixed(1)}" y="${H - 5}" text-anchor="middle">${i + 1}</text>`).join('');
  const bandPath = area().x((d) => d).y0(Y(md - mad)).y1(Y(md + mad))([L, W - R]);
  const band = `<path class="cb" d="${bandPath}"/><line class="cm" x1="${L}" x2="${W - R}" y1="${Y(md).toFixed(1)}" y2="${Y(md).toFixed(1)}"/>`;
  const line = n > 1 ? `<path class="cl" d="${d3line().x((v, i) => X(i)).y((v) => Y(v))(vals)}"/>` : '';
  const read = (i) => `Frame ${i + 1} · ${f(vals[i])}${out[i] ? ' · outlier' : ''}`;
  const pts = vals.map((v, i) => `<g class="cpt" tabindex="0" role="button" data-a="${onPoint}" data-arg="${i}" data-out="${out[i] ? 1 : 0}" data-read="${esc(read(i))}" aria-label="${esc(label + ' ' + read(i))}"><circle class="ch" cx="${X(i).toFixed(1)}" cy="${Y(v).toFixed(1)}" r="9"/>${out[i] ? `<circle class="co" cx="${X(i).toFixed(1)}" cy="${Y(v).toFixed(1)}" r="6.5"/>` : ''}<circle class="cd${out[i] ? ' cdo' : ''}" cx="${X(i).toFixed(1)}" cy="${Y(v).toFixed(1)}" r="3"/></g>`).join('');
  const curm = `<line class="cc" x1="${X(c).toFixed(1)}" x2="${X(c).toFixed(1)}" y1="${T}" y2="${H - B}"/><circle class="cr" cx="${X(c).toFixed(1)}" cy="${Y(vals[c]).toFixed(1)}" r="8"/>`;
  return `<svg class="chart" data-m="${id}" data-cur="${esc(read(c))}" viewBox="0 0 ${W} ${H}" role="group" aria-label="${esc(label)} by frame, median ${f(md)}, ${out.filter(Boolean).length} outliers">${grid}${band}${ylab}${xlab}<text class="ct" x="${L - 10}" y="${H - 5}" text-anchor="end">Frame</text><text class="cro" x="${L}" y="9">${esc(read(c))}</text>${curm}${line}${pts}</svg>`;
}

/* hover and keyboard focus show the point's value in the chart's readout line; leaving restores the current frame */
const readout = (n, on) => { const sv = n.closest && n.closest('.chart'); if (!sv) return; const t = sv.querySelector('.cro'), g = n.closest('.cpt'); t.textContent = on && g ? g.dataset.read : sv.dataset.cur; };
document.addEventListener('mouseover', (e) => { if (e.target.closest && e.target.closest('.cpt')) readout(e.target, true); });
document.addEventListener('mouseout', (e) => { if (e.target.closest && e.target.closest('.cpt')) readout(e.target, false); });
document.addEventListener('focusin', (e) => { if (e.target.classList && e.target.classList.contains('cpt')) readout(e.target, true); });
document.addEventListener('focusout', (e) => { if (e.target.classList && e.target.classList.contains('cpt')) readout(e.target, false); });
/* Enter or Space on a focused point selects its frame, then focus returns to the same point after the repaint */
document.addEventListener('keydown', (e) => {
  const g = e.target.classList && e.target.classList.contains('cpt') ? e.target : null; if (!g || (e.key !== 'Enter' && e.key !== ' ')) return;
  e.preventDefault(); e.stopImmediatePropagation(); const m = g.closest('.chart').dataset.m, i = g.dataset.arg, pane = g.closest('.pane');
  g.dispatchEvent(new MouseEvent('click', { bubbles: true })); setTimeout(() => { const n = pane.querySelector(`.chart[data-m="${m}"] .cpt[data-arg="${i}"]`); if (n) n.focus(); }, 30);
}, true);

export function graphsGrid(P, s) {
  const frames = frameList(s), cur = Math.max(0, Math.min(frames.length - 1, P.fcur || 0)), rows = frames.map((f) => statGlobal(s, f));
  return STATS.map((st, i) => ({ st, i })).filter((x) => x.st.graph).map(({ st, i }) => {
    const v = rows.map((r) => r[i]), md = median(v), n = outliers(v).filter(Boolean).length;
    return `<figure class="gfig"><figcaption class="row-flex"><b>${st.label}</b><span class="t-meta">${st.unit || ''}</span><span class="grow"></span><span class="t-meta">Median <span class="num">${fmt(st, md)}</span></span>${n ? `<span class="t-meta cal-warn">${n} outlier${n > 1 ? 's' : ''}</span>` : ''}</figcaption>${chart({ id: st.id, label: st.label, vals: v, dp: st.dp, cur })}</figure>`;
  }).join('');
}
const keyRow = '<span class="g11key"><i class="k-cur"></i>Current</span><span class="g11key"><i class="k-band"></i>Median</span><span class="g11key"><i class="k-out"></i>Outlier</span>';
/* Graphs tab: full width */
export function graphsTab(P, s) {
  const n = frameList(s).length, cur = Math.max(0, Math.min(n - 1, P.fcur || 0));
  return `<div class="g11"><div class="row-flex g11h"><b>Frame ${cur + 1} of ${n}</b><span class="grow"></span>${keyRow}</div><div class="g11grid">${graphsGrid(P, s)}</div></div>`;
}
/* Details tab: the same charts as a section on the main page */
export const graphsSection = (P, s) => `<section class="section dsec" id="sec-graphs"><div class="row-flex dhead"><h2>Graphs</h2><span class="grow"></span>${keyRow}</div><div class="g11grid g11in">${graphsGrid(P, s)}</div></section>`;
