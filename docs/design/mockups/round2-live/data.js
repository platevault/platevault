// Mock data. Everything is invented; no backend.
export const FILTERS = { L: 'l', R: 'r', G: 'g', B: 'b', Ha: 'ha', OIII: 'oiii', SII: 'sii', Astro: 'astro', 'Duo-Band': 'duo' };
export const RIGS = { c: 'C925 + ASI2600MM', h: 'C925 HS + Poseidon-C PRO', d: 'Dwarf 3' };
export const TARGETS = {
  m1: { id: 'm1', name: 'M 1', long: 'Crab Nebula' },
  m33: { id: 'm33', name: 'M 33', long: 'Triangulum Galaxy' },
  n7293: { id: 'n7293', name: 'NGC 7293', long: 'Helix Nebula' },
  n7000: { id: 'n7000', name: 'NGC 7000', long: 'North America Nebula' },
  n6334: { id: 'n6334', name: 'NGC 6334', long: 'Cat’s Paw Nebula' },
};
// ev: p pointing, f field, s plate solve, o object. 1 agrees, 0 absent, -1 disagrees.
const E = (p, f, s, o) => ({ p, f, s, o });
const ALL = E(1, 1, 1, 1);
let n = 0;
const S = (t, night, f, exp, frames, rig, o = {}) => ({
  id: 's' + ++n, t, night, f, exp, frames, rig, ev: ALL, cal: ['ok', 'ok', 'ok'], state: 'review', note: '', fr: '', usable: frames, ...o,
});
export const SESSIONS = [
  S('m1', '14 Dec 2026', 'L', 300, 5, 'c', { proj: 1, cal: ['ok', 'no', 'ok'], note: 'No flats found for 14 Dec' }),
  S('m1', '14 Dec 2026', 'R', 300, 5, 'c', { proj: 1, cal: ['ok', 'no', 'ok'], note: 'No flats found for 14 Dec' }),
  S('m1', '14 Dec 2026', 'G', 300, 4, 'c', { proj: 1, cal: ['ok', 'no', 'ok'], note: 'No flats found for 14 Dec' }),
  S('m1', '14 Dec 2026', 'G', 300, 1, 'c', { proj: 1, fr: 'framing 2', note: 'Rotator 90° → 67°', ev: E(1, -1, 1, 1), cal: ['ok', 'no', 'ok'] }),
  S('m1', '14 Dec 2026', 'B', 300, 5, 'c', { proj: 1, cal: ['ok', 'no', 'ok'], note: 'No flats found for 14 Dec' }),
  S('m1', '15 Dec 2026', 'L', 300, 6, 'c'),
  S('m1', '15 Dec 2026', 'Ha', 300, 4, 'c', { cal: ['ok', 'ok', 'ok'] }),
  S('m33', '26 Dec 2024', 'L', 60, 3, 'c'),
  S('m33', '26 Dec 2024', 'L', 5400, 1, 'c', { state: 'stack', note: 'Stack of 90', cal: ['na', 'na', 'na'] }),
  S('m33', '26 Dec 2024', 'R', 180, 3, 'c'),
  S('m33', '26 Dec 2024', 'G', 180, 1, 'c', { fr: 'framing 2' }),
  S('m33', '26 Dec 2024', 'G', 180, 1, 'c', { fr: 'framing 3', note: 'Pointing moved 1.1°', ev: E(-1, 1, 1, 1) }),
  S('m33', '26 Dec 2024', 'Ha', 300, 4, 'c'),
  S('n7293', '8 Dec 2024', 'Ha', 60, 5, 'c'),
  S('n7293', '8 Dec 2024', 'OIII', 60, 5, 'c'),
  S('n7293', '8 Dec 2024', 'SII', 60, 2, 'c', { cal: ['ok', 'no', 'ok'], note: 'No SII flats that night' }),
  S('n7000', '22 Aug 2025', 'L', 120, 8, 'h', { fr: 'panel 1', note: 'Darks gain 125; lights 0', cal: ['no', 'ok', 'ok'] }),
  S('n7000', '22 Aug 2025', 'L', 120, 8, 'h', { fr: 'panel 2', note: 'Darks gain 125; lights 0', cal: ['no', 'ok', 'ok'] }),
  S('n6334', '1 Sep 2025', 'Astro', 60, 1, 'd', { ev: E(0, 0, 0, 1), src: 'folder' }),
  S('n6334', '1 Sep 2025', 'Duo-Band', 60, 1, 'd', { ev: E(0, 0, 0, 1), src: 'folder' }),
];
export const mins = (s) => Math.round((s.exp * s.frames) / 60);
export const fmtMin = (m) => (m >= 60 ? `${Math.floor(m / 60)} h${m % 60 ? ' ' + (m % 60) + ' min' : ''}` : `${m} min`);

export const LOCS = [
  { name: 'Captures', role: 'Captures', path: '/Volumes/Astro-T7/Captures', online: true },
  { name: 'Calibration', role: 'Calibration', path: '/Volumes/Astro-T7/Calibration', online: true },
  { name: 'Archive 2025', role: 'Captures', path: '/Volumes/Backup/2025', online: true },
];

// Mock file system for the folder picker.
export const FS = {
  '/': ['Volumes', 'Users'],
  '/Volumes': ['Astro-T7', 'Backup', 'Scratch', 'NAS'],
  '/Volumes/Astro-T7': ['Captures', 'Calibration', 'Projects', 'Exports', 'ASIAIR'],
  '/Volumes/Astro-T7/Projects': ['Crab LRGB', 'NGC 7000 HOO'],
  '/Volumes/Scratch': ['Projects'],
  '/Volumes/NAS': ['Astro'],
  '/System': ['Library'],
  '/Volumes/Astro-T7/Captures': ['Crab Nebula', 'NGC 7000', 'M 33', 'Dwarf 3'],
  '/Volumes/Astro-T7/Captures/Crab Nebula': ['2026-12-14', '2026-12-15'],
  '/Volumes/Astro-T7/ASIAIR': ['Autorun', 'Plan', 'AutoSave'],
  '/Volumes/Backup': ['2025', '2026'],
  '/Users': ['sjors'],
  '/Users/sjors': ['Documents', 'Pictures', 'Projects'],
  '/Users/sjors/Projects': ['Crab LRGB', 'North America mosaic', 'NGC 6334 Dwarf'],
  '/Users/sjors/Pictures': ['Astro results'],
};
/* Volumes and what the Project folder probe needs: kind (Internal, External SSD, USB drive, Network share) and read-only. */
export const VOLS = {
  'Macintosh HD': { kind: 'Internal', free: '212 GB free' },
  'Astro-T7': { kind: 'External SSD', free: '1.2 TB free' },
  Backup: { kind: 'Network share', free: '3.1 TB free', ro: true },
  Scratch: { kind: 'USB drive', free: '420 GB free' },
  NAS: { kind: 'Network share', free: '8.4 TB free' },
};
const SYS = ['/', '/Volumes', '/Users', '/Users/sjors'];
/* Platform fixtures, toggled in the top bar: ?fx=mac (default), win (symlink right), win-junction (no symlink right, junction works for folders),
   win-nolink (no symlink right, no junction), plus drive-gone (the Scratch drive is unplugged). Several can be joined with a comma. */
export const fx = () => { try { return (new URLSearchParams(location.search).get('fx') || localStorage.getItem('pv-fx') || 'mac').split(','); } catch (e) { return ['mac']; } };
const GONE = { has: (v) => v === 'Scratch' && fx().includes('drive-gone') };
const hash = (s) => [...s].reduce((a, c) => (a * 31 + c.charCodeAt(0)) >>> 0, 7);
export function fsMeta(path) {
  const p = (path || '').trim().replace(/\/+$/, '') || ((path || '').trim() === '/' ? '/' : '');
  if (!p) return null;
  if (!p.startsWith('/')) return { err: 'Enter an absolute path, for example /Volumes/Astro-T7/Captures.' };
  const h = hash(p);
  /* System folders: the filesystem root, the OS folders, the home root. */
  if (SYS.includes(p) || /^\/(System|Library|usr|bin|etc)(\/|$)/.test(p)) return { path: p, name: p.split('/').pop() || '/', vol: 'Macintosh HD', kind: 'Internal', free: '212 GB free', files: 20 + (h % 380), folders: h % 40, fits: 0, mtime: '14 Dec 2026', writable: true, sys: true };
  const roots = ['/Volumes/Astro-T7', '/Volumes/Backup', '/Volumes/Scratch', '/Volumes/NAS', '/Users/sjors'];
  const root = roots.find((r) => p === r || p.startsWith(r + '/'));
  if (!root || (GONE.has(root.split('/')[2]))) return { err: 'This folder does not exist or is not mounted.' };
  const vol = root === '/Users/sjors' ? 'Macintosh HD' : root.split('/')[2];
  return {
    path: p, name: p.split('/').pop(), vol, kind: VOLS[vol].kind, free: VOLS[vol].free,
    files: 20 + (h % 380), folders: h % 40, fits: 10 + (h % 300), size: (1 + (h % 90) / 10).toFixed(1) + ' GB', mtime: ['today 12:31', '14 Dec 2026', '22 Aug 2025'][h % 3], writable: !VOLS[vol].ro,
  };
}
export const NIGHTS = [...new Set(SESSIONS.map((s) => s.night))];
