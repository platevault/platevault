/* Hotkey registry for the mock. ONE list; pages, legends, menu hints and the walks read it. Shape (kept simple on purpose, an audit of the real app can emit the same):
     { id, scope, keys, label, show?, group? }
   id     dotted action id, unique ("frame.next"). The page maps an id to what it does; the registry never holds behaviour.
   scope  where the key is live: 'session' (Session detail, every tab), 'review' (Review viewer only), 'sessions' (Sessions list), 'preview' (Sessions Details pane).
          Two entries with the same chord in the same scope, or in a scope that overlaps it (see OVERLAP), are a conflict (conflicts()).
   keys   chords, any of which fires the action. A chord is optional modifiers then a key, joined by '+':
          Mod (Ctrl, or Cmd on macOS), Alt, Shift (only written for named keys such as ArrowLeft), then the key as KeyboardEvent.key
          (letters lower case, ' ' for Space). Same list on mac and the rest: Mod covers the difference.
   label  one word for menus and legends.
   show   legend caption for the key (optional; entries without it stay out of the legend). "{mod}" is replaced by the platform's modifier.
   Usage: hk(e, scopes) returns the id for a KeyboardEvent, or null. legend(scopes) returns [[caption, label]]. keyHint(id) is for menu hints. */
const MAC = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent || '');
export const MOD = MAC ? '⌘⇧' : 'Ctrl⇧';

export const HK = [
  /* frames: Session detail, any tab */
  { id: 'frame.next', scope: 'session', keys: ['ArrowRight', 'ArrowDown', 'j'], label: 'Frame', show: '← → ↑ ↓' },
  { id: 'frame.prev', scope: 'session', keys: ['ArrowLeft', 'ArrowUp', 'k'], label: 'Frame' },
  { id: 'mark.good', scope: 'session', keys: ['p', 'g'], label: 'Usable', show: 'P or G' }, /* 067 PIX-FR-13: G marks good, the quality P sets */
  { id: 'mark.bad', scope: 'session', keys: ['x'], label: 'Unusable', show: 'X' },
  { id: 'mark.un', scope: 'session', keys: ['u'], label: 'Unreviewed', show: 'U' },
  { id: 'sel.toggle', scope: 'session', keys: [' '], label: 'Select', show: 'Space' },
  { id: 'sel.all', scope: 'session', keys: ['Mod+a'], label: 'All', show: '{mac}A' },
  { id: 'frame.open', scope: 'session', keys: ['Enter'], label: 'Review', show: 'Enter' }, /* also on the Sessions Details image: the listener matches the chord only */
  { id: 'view.sidebar', scope: 'session', keys: ['['], label: 'Sidebar', show: '[' },
  /* review viewer */
  { id: 'zoom.in', scope: 'review', keys: ['+', '='], label: 'Zoom', show: '+ −' },
  { id: 'zoom.out', scope: 'review', keys: ['-', '_'], label: 'Zoom' },
  { id: 'zoom.fit', scope: 'review', keys: ['f'], label: 'Fit', show: 'F' },
  { id: 'zoom.100', scope: 'review', keys: ['1'], label: '100%', show: '1' },
  { id: 'zoom.200', scope: 'review', keys: ['2'], label: '200%', show: '2' },
  { id: 'view.compare', scope: 'review', keys: ['v'], label: 'Compare', show: 'V' },
  { id: 'view.stats', scope: 'review', keys: ['i'], label: 'Stats', show: 'I' },
  { id: 'pan.left', scope: 'review', keys: ['Shift+ArrowLeft'], label: 'Pan', show: '⇧ ← → ↑ ↓' },
  { id: 'pan.right', scope: 'review', keys: ['Shift+ArrowRight'], label: 'Pan' },
  { id: 'pan.up', scope: 'review', keys: ['Shift+ArrowUp'], label: 'Pan' },
  { id: 'pan.down', scope: 'review', keys: ['Shift+ArrowDown'], label: 'Pan' },
  { id: 'tile.left', scope: 'review', keys: ['Mod+Shift+ArrowLeft'], label: 'Tile', show: '{mod} ← → ↑ ↓' },
  { id: 'tile.right', scope: 'review', keys: ['Mod+Shift+ArrowRight'], label: 'Tile' },
  { id: 'tile.up', scope: 'review', keys: ['Mod+Shift+ArrowUp'], label: 'Tile' },
  { id: 'tile.down', scope: 'review', keys: ['Mod+Shift+ArrowDown'], label: 'Tile' },
  /* Sessions list (the menu in screens3a.js still carries these as its own literals; they are listed here so the conflict check sees them) */
  { id: 'ses.good', scope: 'sessions', keys: ['g'], label: 'Good', show: 'G' },
  { id: 'ses.bad', scope: 'sessions', keys: ['b'], label: 'Bad', show: 'B' },
  { id: 'ses.unmark', scope: 'sessions', keys: ['u'], label: 'Unmark' },
  { id: 'ses.target', scope: 'sessions', keys: ['t'], label: 'Target' },
  { id: 'ses.rig', scope: 'sessions', keys: ['r'], label: 'Rig' },
  { id: 'ses.addproject', scope: 'sessions', keys: ['a'], label: 'Project' },
  { id: 'ses.rmproject', scope: 'sessions', keys: ['o'], label: 'Remove' },
  { id: 'ses.rescan', scope: 'sessions', keys: ['s'], label: 'Rescan' },
  { id: 'ses.retire', scope: 'sessions', keys: ['h'], label: 'Retire' },
  { id: 'ses.trash', scope: 'sessions', keys: ['Delete'], label: 'Trash' },
  { id: 'ses.toggle', scope: 'sessions', keys: [' '], label: 'Select' },
  { id: 'ses.all', scope: 'sessions', keys: ['Mod+a'], label: 'All' },
  { id: 'ses.open', scope: 'sessions', keys: ['Enter'], label: 'Open', show: 'Enter' },
  /* go-to leader (063 FR-042, FR-042a): Ctrl+G, Cmd+G on macOS, then one letter. G alone is never the leader. goto12.js reads these. */
  { id: 'go.leader', scope: 'global', keys: ['Mod+g'], label: 'Go to', show: '{mac}G then a letter' },
  { id: 'go.home', scope: 'goto', keys: ['h'], label: 'Home' }, { id: 'go.projects', scope: 'goto', keys: ['p'], label: 'Projects' }, { id: 'go.targets', scope: 'goto', keys: ['t'], label: 'Targets' },
  { id: 'go.sessions', scope: 'goto', keys: ['s'], label: 'Sessions' }, { id: 'go.calibration', scope: 'goto', keys: ['c'], label: 'Calibration' }, { id: 'go.activity', scope: 'goto', keys: ['a'], label: 'Activity' }, { id: 'go.settings', scope: 'goto', keys: [','], label: 'Settings' },
  /* Sessions Details pane */
  { id: 'prev.next', scope: 'preview', keys: ['ArrowRight', 'j'], label: 'Frame', show: '← →' },
  { id: 'prev.prev', scope: 'preview', keys: ['ArrowLeft', 'k'], label: 'Frame' },
];
/* scopes that are live together: a chord may repeat only across scopes that never overlap */
export const OVERLAP = { global: ['global'], goto: ['goto'], session: ['session', 'review'], review: ['session', 'review'], sessions: ['sessions', 'preview'], preview: ['sessions', 'preview'] };

export const chordOf = (e) => {
  const k = e.key.length === 1 ? e.key.toLowerCase() : e.key, named = e.key.length > 1;
  return `${e.ctrlKey || e.metaKey ? 'Mod+' : ''}${e.altKey ? 'Alt+' : ''}${e.shiftKey && named ? 'Shift+' : ''}${k}`;
};
const IDX = new Map(); for (const h of HK) for (const c of h.keys) { const k = c; (IDX.get(k) || IDX.set(k, []).get(k)).push(h); }
export const hk = (e, scopes) => { const hs = IDX.get(chordOf(e)); if (!hs) return null; const h = hs.find((x) => scopes.includes(x.scope)); return h ? h.id : null; };
export const keysOf = (id) => (HK.find((h) => h.id === id) || { keys: [] }).keys;
export const keyHint = (id) => keysOf(id)[0] || '';
export const legend = (scopes) => HK.filter((h) => h.show && scopes.includes(h.scope)).map((h) => [h.show.replace('{mod}', MOD).replace('{mac}', MAC ? '⌘' : 'Ctrl+'), h.label]);
/* every pair of entries that share a chord in overlapping scopes */
export const conflicts = () => {
  const out = [];
  for (const [chord, hs] of IDX) for (let i = 0; i < hs.length; i++) for (let j = i + 1; j < hs.length; j++) if (OVERLAP[hs[i].scope].includes(hs[j].scope)) out.push(`${chord}: ${hs[i].id} (${hs[i].scope}) and ${hs[j].id} (${hs[j].scope})`);
  return out;
};
