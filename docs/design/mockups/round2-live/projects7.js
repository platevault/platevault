/* Iteration 9B: one subtitle everywhere, `${Target} · ${rig}` (prjSub). next/rule/why mirror the real Next rules (PRJ-FR-18, crates/platevault-core/src/home.rs next_action):
   1 sessions to review, 2 something waits on the user, 3 unmet goal with a window tonight, 4 apply changes / open folder / add sessions.
   Iteration 7: the Project fixture shared by Home, the Projects list page and the sidebar sub-list. Plain data, no imports,
   so app.js can read it at render time. goals: [filter, usable min, usable + unreviewed min, goal min, panel?]. */
export const PRJ_DATA = [
  { id: 'm1', t: 'm1', name: 'Crab LRGB', rig: 'C925 + ASI2600MM', state: 'Open', last: 'today', days: 0, goals: [['L', 0, 25, 360], ['R', 25, 25, 120], ['G', 20, 25, 120], ['B', 25, 25, 120]], rule: 1, next: 'Review 2 sessions', why: '2 sessions of 14 Dec 2026 match M 1 and wait for review', match: ['s6', 's7'] },
  { id: 'n7000', t: 'n7000', name: 'North America mosaic', rig: 'C925 + ASI2600MM', state: 'Open', last: 'yesterday', days: 1, goals: [['L', 16, 16, 240, 'P1'], ['L', 16, 16, 240, 'P2']], rule: 3, next: 'Plan tonight', why: 'Goal unmet on NGC 7000 and it has a window tonight', match: [] },
  { id: 'n6334', t: 'n6334', name: 'NGC 6334 Dwarf', rig: 'Dwarf 3', state: 'Open', last: '3 days ago', days: 3, goals: [['Astro', 1, 1, 60], ['Duo-Band', 1, 1, 60]], rule: 4, next: 'Open folder', why: 'Goals met, folder exists, nothing pending', match: [] },
  { id: 'm33', t: 'm33', name: 'M 33 LRGB', rig: 'C925 + ASI2600MM', state: 'Open', last: '5 days ago', days: 5, goals: [['L', 4, 6, 300], ['R', 3, 3, 120], ['G', 3, 3, 120], ['B', 3, 3, 120]], rule: 4, next: 'Apply 5 changes', why: '5 folder changes pending', match: [] },
  { id: 'n7293', t: 'n7293', name: 'Helix SHO', rig: 'C925 HS + Poseidon-C PRO', state: 'Open', last: '2 weeks ago', days: 14, goals: [['Ha', 5, 5, 120], ['OIII', 5, 5, 120], ['SII', 2, 2, 120]], rule: 2, next: 'Choose flats', why: 'A suggested session waits for its flats', match: [] },
  { id: 'm42', t: 'm42', name: 'Orion Ha and OIII', rig: 'C925 HS + Poseidon-C PRO', state: 'Open', last: '2 weeks ago', days: 15, goals: [['Ha', 4, 6, 180], ['OIII', 3, 3, 180]], rule: 3, next: 'Plan tonight', why: 'OIII goal unmet on M 42 and it has a window tonight', match: [] },
  { id: 'm31', t: 'm31', name: 'Andromeda LRGB', rig: 'C925 + ASI2600MM', state: 'Open', last: '3 weeks ago', days: 21, goals: [['L', 10, 10, 300], ['R', 4, 4, 120], ['G', 4, 4, 120], ['B', 2, 2, 120]], rule: 4, next: 'Open folder', why: 'Goal unmet, but M 31 has no window tonight', match: [] },
  { id: 'n1499', t: 'n1499', name: 'California Ha', rig: 'APO 120 + ASI2600MM Pro', state: 'Open', last: '3 weeks ago', days: 22, goals: [['Ha', 6, 6, 240]], rule: 4, next: 'Open folder', why: 'Goal unmet, but NGC 1499 has no window tonight', match: [] },
  { id: 'ic434', t: 'ic434', name: 'Horsehead', rig: 'C925 HS + Poseidon-C PRO', state: 'Open', last: '4 weeks ago', days: 28, goals: [['Ha', 8, 8, 180], ['L', 6, 6, 120]], rule: 2, next: 'Apply not finished', why: 'The last folder apply was cancelled', match: [] },
  { id: 'c14', t: 'c14', name: 'Double Cluster', rig: 'Dwarf 3', state: 'Open', last: '5 weeks ago', days: 35, goals: [['Astro', 2, 2, 60]], rule: 4, next: 'Open folder', why: 'Goals met, folder exists, nothing pending', match: [] },
  { id: 'm81', t: 'm81', name: 'Bode and Cigar', rig: 'C925 + ASI2600MM', state: 'Open', last: '6 weeks ago', days: 42, goals: [['L', 3, 3, 240], ['R', 1, 1, 120]], rule: 4, next: 'Add sessions', why: 'No folder yet and no goal window tonight', match: [] },
  { id: 'm101', t: 'm101', name: 'Pinwheel', rig: 'C925 + ASI2600MM', state: 'Open', last: '7 weeks ago', days: 49, goals: [['L', 2, 2, 300], ['G', 1, 1, 120]], rule: 4, next: 'Add sessions', why: 'No folder yet and no goal window tonight', match: [] },
  { id: 'm45', t: 'm45', name: 'Pleiades 2025', rig: 'Dwarf 3', state: 'Closed', last: '9 months ago', days: 270, goals: [['Astro', 2, 2, 120]], rule: 0, next: 'None', why: 'Closed and archived Projects have no next step', match: [] },
  { id: 'ic1396', t: 'ic1396', name: 'Elephant Trunk', rig: 'C925 HS + Poseidon-C PRO', state: 'Archived', last: '1 year ago', days: 380, goals: [['Ha', 6, 6, 180], ['OIII', 6, 6, 180]], rule: 0, next: 'None', why: 'Closed and archived Projects have no next step', match: [] },
];
export const openProjects = () => PRJ_DATA.filter((p) => p.state === 'Open');
/* percent of the goal hours reached, goals capped at 100 % each, weighted by goal minutes */
export const progress = (p) => { const g = p.goals.reduce((a, x) => a + x[3], 0); return Math.round((p.goals.reduce((a, x) => a + Math.min(x[3], x[2]), 0) / g) * 100); };

const TN = { m1: 'M 1', n7000: 'NGC 7000', n6334: 'NGC 6334', m33: 'M 33', n7293: 'NGC 7293', m42: 'M 42', m31: 'M 31', n1499: 'NGC 1499', ic434: 'IC 434', c14: 'C 14', m81: 'M 81', m101: 'M 101', m45: 'M 45', ic1396: 'IC 1396' };
const HREF = { 1: '#/sessions/night', 2: '#/calibration/split', 3: '#/planner/timeline', 4: '#/project/tabs/' };
/* ONE subtitle everywhere (list, sidebar tooltip, Home tiles, detail header): Target, then rig. */
export const prjSub = (p) => `${TN[p.t] || p.t} · ${p.rig}`;
PRJ_DATA.forEach((p) => { p.sub = prjSub(p); p.nb = p.rule ? [p.next, HREF[p.rule] + (p.rule === 4 ? p.id : '')] : null; });
export const prjById = (id) => PRJ_DATA.find((p) => p.id === id);
export const recentActive = (n = 10) => PRJ_DATA.filter((p) => p.state === 'Open').sort((a, b) => a.days - b.days).slice(0, n);
