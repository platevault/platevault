/* Iteration 6: footer status bar. Left: Library (quiet unless a library folder has a warning). Centre: what is running, or "Nothing running"
   only when idle. Right: warnings by kind (replaces "N sessions to review"). Fixture state comes from the top bar group "Footer fixture":
   warn (default), run, clean. Session warnings are counted live from the fixture sessions. */
import { SESSIONS } from './data.js';
const rd = (k, d) => { try { return localStorage.getItem(k) || d; } catch (e) { return d; } };
export const fixture = () => rd('pv-status6', 'warn');
export const newMatchOn = () => rd('pv-home6-new', '0') === '1';
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

export function sessionWarnings() {
  if (fixture() === 'clean') return [];
  const kinds = [
    ['flats', 'missing flats', SESSIONS.filter((s) => s.cal[1] === 'no').length],
    ['darks', 'missing darks', SESSIONS.filter((s) => s.cal[0] === 'no').length],
    ['evidence', 'evidence disagrees', SESSIONS.filter((s) => Object.values(s.ev).some((v) => v === -1)).length],
  ];
  return kinds.filter((k) => k[2] > 0);
}
/* library folder warnings: offline (from the folder list), low space and scan errors (fixtures) */
export function libWarnings(P) {
  const w = [];
  (P.locs || []).filter((l) => l.online === false).forEach((l) => w.push([l.name, 'offline']));
  if (fixture() !== 'clean') { w.push(['Archive 2025', 'read-only']); w.push(['Captures', '2 scan errors']); }
  return w;
}
const pop = (head, rows) => `<span class="sbpop" role="tooltip"><b>${head}</b>${rows.map(([a, b]) => `<span>${esc(a)}<i>${esc(b)}</i></span>`).join('')}</span>`;

export function statusbar(P, sm) {
  const lw = libWarnings(P), sw = sessionWarnings(), total = sw.reduce((n, k) => n + k[2], 0), run = fixture() === 'run';
  const left = lw.length
    ? `<span class="sbp"><a class="sb-item sb-warn" href="#/library/folders" aria-label="Library folder warnings: ${lw.map((x) => x.join(' ')).join(', ')}">${sm('warning')}${lw.length} library ${lw.length === 1 ? 'warning' : 'warnings'}</a>${pop('Library folders', lw)}</span>`
    : `<a class="sb-item" href="#/library/folders">${sm('drive')}Library</a>`;
  const centre = run
    ? `<span class="sb-item" role="status">${sm('refresh')}Importing 52 files from DWARF 3 · 40 %<span class="sbprog" aria-hidden="true"><i style="width:40%"></i></span></span>`
    : `<span class="sb-item">Nothing running · last scan 18:02</span>`;
  const right = total
    ? `<span class="sbp sbp-r"><a class="sb-item sb-warn" href="#/sessions/night" aria-label="${total} warnings: ${sw.map((k) => k[2] + ' ' + k[1]).join(', ')}">${sm('warning')}${total} ${total === 1 ? 'warning' : 'warnings'}</a>${pop('Warnings by kind', sw.map((k) => [k[1], String(k[2])]))}</span>`
    : '<span></span>';
  return `<footer class="statusbar">${left}<div class="sb-center">${run ? centre + '<span class="sb-item">last scan 18:02</span>' : centre}</div>${right}</footer>`;
}
