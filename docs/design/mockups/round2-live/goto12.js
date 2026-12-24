/* Iteration 12: the go-to leader. Spec: 063 FR-042 and FR-042a (PR #2770), 067 PIX-FR-13 and PIX-AC-32.
   Ctrl+G (Cmd+G on macOS) then a letter opens a page. G alone is "good" and never the leader. ? opens keyboard help.
   The keys come from hotkeys.js (scope 'global' for the leader, 'goto' for the letter); this file holds no key literal.
   Single-key shortcuts can be switched off in Settings > Appearance; then neither sequence fires. Typing in a field fires nothing. */
import { hk, legend, keyHint, HK } from './hotkeys.js';
import { regChg } from './shared-core.js';

const DEST = { 'go.home': '#/home/alt3b', 'go.projects': '#/projects/list', 'go.targets': '#/targets/catalogue', 'go.sessions': '#/sessions/night', 'go.calibration': '#/calibration/split', 'go.activity': '#/activity/log', 'go.settings': '#/settings/library' };
const NAME = { 'go.home': 'Home', 'go.projects': 'Projects', 'go.targets': 'Targets', 'go.sessions': 'Sessions', 'go.calibration': 'Calibration', 'go.activity': 'Activity', 'go.settings': 'Settings' };
const MAC = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent || '');
const LEAD = MAC ? '⌘G' : 'Ctrl+G';
const on = () => localStorage.getItem('pv-single-keys') !== 'off';
const typing = () => /INPUT|SELECT|TEXTAREA/.test((document.activeElement || {}).tagName || '') || (document.activeElement && document.activeElement.isContentEditable);
const key = (id) => { const k = keyHint(id); return k === ',' ? ',' : k.toUpperCase(); };
let armed = false, timer = 0, chip = null;
const clearChip = () => { armed = false; clearTimeout(timer); if (chip) { chip.remove(); chip = null; } };
function showChip() {
  clearChip(); armed = true;
  chip = document.createElement('div'); chip.className = 'go12'; chip.setAttribute('role', 'status'); chip.setAttribute('aria-live', 'polite');
  chip.innerHTML = `<b>Go to</b>${Object.keys(DEST).map((id) => `<span><kbd>${key(id)}</kbd> ${NAME[id]}</span>`).join('')}<span>Esc cancels</span>`;
  document.body.appendChild(chip); timer = setTimeout(clearChip, 4000);
}
function help() {
  if (document.querySelector('.help12')) { document.querySelector('.help12').remove(); return; }
  const rows = [[LEAD + ' then…', Object.keys(DEST).map((id) => `<kbd>${key(id)}</kbd> ${NAME[id]}`).join(' &nbsp; ')], ['G alone', 'Mark the frame or row good (the quality P sets)'], ['[', 'Toggle the sidebar'], ['?', 'This help'], [MAC ? '⌘K' : 'Ctrl+K', 'Command palette (always on)']];
  const frame = legend(['session']).map(([k, l]) => [k, l]);
  const d = document.createElement('div'); d.className = 'help12'; d.setAttribute('role', 'presentation');
  d.innerHTML = `<div class="dialog" role="dialog" aria-modal="true" aria-label="Keyboard help"><div class="dialog-head"><div class="titles"><h2>Keyboard</h2><p class="t-meta">Single-key shortcuts are ${on() ? 'on' : 'off'}. Switch them in Settings, Appearance.</p></div></div><div class="dialog-body kbd12" style="padding-bottom:12px">${rows.map(([k, t]) => `<span><kbd>${k}</kbd></span><span>${t}</span>`).join('')}<span class="t-meta" style="grid-column:1/-1;margin-top:6px">In a Session</span>${frame.map(([k, l]) => `<span><kbd>${k}</kbd></span><span>${l}</span>`).join('')}</div><div class="dialog-foot"><span class="summary"></span><button class="btn btn-primary" data-help12>Close</button></div></div>`;
  d.addEventListener('click', (e) => { if (e.target === d || e.target.closest('[data-help12]')) d.remove(); });
  document.body.appendChild(d); d.querySelector('[data-help12]').focus();
}
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && document.querySelector('.help12')) { document.querySelector('.help12').remove(); e.stopImmediatePropagation(); return; }
  if (armed) {
    if (['Control', 'Meta', 'Shift', 'Alt'].includes(e.key)) return;
    const id = e.ctrlKey || e.metaKey || e.altKey ? null : hk(e, ['goto']);
    clearChip(); e.preventDefault(); e.stopImmediatePropagation();
    if (id && DEST[id]) location.hash = DEST[id];
    return;
  }
  if (typing()) return;
  if (hk(e, ['global']) === 'go.leader') { e.preventDefault(); e.stopImmediatePropagation(); if (on()) showChip(); return; } /* also stops the browser's find-next */
  if (!on() || e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.key === '?') { e.preventDefault(); e.stopImmediatePropagation(); help(); }
}, true);
regChg('m12keys', ({ t }) => { localStorage.setItem('pv-single-keys', t.checked ? 'on' : 'off'); return true; });
export const gotoIds = () => HK.filter((h) => h.scope === 'goto').map((h) => h.id);
