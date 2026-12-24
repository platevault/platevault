/* Iteration 9E: the folder picker. ONE component for every folder field (Import source, Project folder, Library folders, Edit Project).
   Rule kept from iteration 8: a real selector only. There is no type-or-paste path; Browse opens the system chooser (simulated).
   Restored from earlier designs: six control layouts (see #/picker/compare). Choose the app-wide default with "Use this" there.

   API (coordinated with 9B, Project folder):
     folderPicker(P, id, { label, init, layout, check, hint, opts })
       opts = [{ k: 'mode', label: 'Project folder', choices: [['link','Link'],['copy','Copy']], def: 'link', help: 'text' }]
     state:  P.fp[id] = { path, opt: { mode: 'link' } }   (read P.fp[id].opt.mode; the chooser keeps opt when the path changes)
     shows:  name, full path, the library folder the path belongs to (or "Outside library"), volume, free space, counts, access. */
import { FS, fsMeta, fx } from './data.js';
import { regAct } from './shared-core.js';

const ic = (n, c = '') => `<svg class="i ${c}" aria-hidden="true"><use href="assets/icons.svg#i-${n}"/></svg>`;
const sm = (n) => ic(n, 'i-sm');
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

export const LAYOUTS = {
  card: { label: 'Card', from: 'Add folder R2', rec: true },
  field: { label: 'Field', from: 'Iteration 2' },
  drop: { label: 'Drop zone', from: 'Add folder A' },
  crumb: { label: 'Breadcrumb', from: 'Add folder C' },
  detail: { label: 'Detail card', from: 'Add folder F' },
  bar: { label: 'Location bar', from: 'Add folder H' },
};
export const defaultLayout = () => { try { const v = new URLSearchParams(location.search).get('pk') || localStorage.getItem('pv-pk'); return LAYOUTS[v] ? v : 'card'; } catch (e) { return 'card'; } };

/* the library folder that holds a path (or null) */
export const libOf = (P, path) => (P.locs || []).find((l) => path && (path === l.path || path.startsWith(l.path + '/'))) || null;
/* ---------- Project folder: guards and the Link or Copy probe (9F) ---------- */
/* One red word, or '' when fine. System first, then Read-only, then Inside Library (inside or containing a library folder). */
export const projGuard = (P) => (m) => (m.sys ? 'System' : !m.writable ? 'Read-only' : (P.locs || []).some((l) => m.path === l.path || m.path.startsWith(l.path + '/') || l.path.startsWith(m.path + '/')) ? 'Inside Library' : '');
export const platform = () => fx().find((x) => x !== 'drive-gone') || 'mac';
/* Same volume as the frames (the first Captures folder), removable or network, and whether links work here. pref is what to preselect, why is one word. */
export function linkProbe(P, path) {
  const m = fsMeta(path);
  if (!m || m.err || m.sys) return null;
  const os = platform(), src = fsMeta(((P.locs || []).find((l) => l.role === 'Captures') || {}).path), net = m.kind === 'Network share', rem = m.kind === 'USB drive';
  const same = !!src && !src.err && src.vol === m.vol;
  const links = os === 'win-nolink' ? false : os === 'win-junction' && net ? false : true;
  const note = os === 'win-junction' ? 'Junction' : '';
  const why = os === 'win-nolink' ? 'No link rights' : !links ? 'Network' : net ? 'Network' : rem ? 'Removable' : !same ? 'Other volume' : '';
  return { m, os, same, net, rem, links, note, pref: why ? 'copy' : 'link', why, vol: [same ? 'Same volume' : 'Other volume', m.kind] };
}
export const volOf = (path) => (fsMeta(path) || {}).vol;

const stOf = (P, id, init) => (P.fp[id] ||= { path: init || '' });
function libChip(P, path) {
  const l = libOf(P, path);
  return l ? `<span class="fp-chip lib" data-tip="Inside library folder ${esc(l.name)}">${sm('archive')}${esc(l.name)}${l.name === l.role ? '' : `<i>${esc(l.role)}</i>`}</span>` : `<span class="fp-chip out" data-tip="Not inside a library folder">${sm('minus')}Outside library</span>`;
}
function meta(m) {
  return `<div class="fp-meta"><span>${sm('drive')}${esc(m.vol)} · ${esc(m.free)}</span><span>${sm('files')}${m.files} files</span><span>${sm('folder')}${m.folders} folders</span><span>${sm('images')}${m.fits} FITS/XISF</span><span>${sm('clock')}${esc(m.mtime)}</span><span class="${m.writable ? '' : 'warn'}">${sm(m.writable ? 'check' : 'warning')}${m.writable ? 'writable' : 'read-only'}</span></div>`;
}
/* path split: volume, middle, last two for the breadcrumb */
function crumbs(path) {
  const p = path.split('/').filter(Boolean);
  if (!p.length) return '';
  const vol = p[0] === 'Volumes' ? p[1] : 'Macintosh HD', rest = p[0] === 'Volumes' ? p.slice(2) : p;
  const shown = rest.length > 3 ? ['…', ...rest.slice(-2)] : rest;
  return `<span class="fp-crumb"><span class="seg-v">${sm('drive')}${esc(vol)}</span>${shown.map((s, i) => `<span class="${i === shown.length - 1 ? 'last' : ''}">${esc(s)}</span>`).join('')}</span>`;
}
function optsHtml(id, st, opts) {
  if (!opts || !opts.length) return '';
  return `<div class="fp-opts">${opts.map((o) => { const v = (st.opt && st.opt[o.k]) ?? o.def; return `<div class="fp-opt"><span class="field-label">${esc(o.label)}</span><div class="seg seg-sm" role="group" aria-label="${esc(o.label)}">${o.choices.map(([k, l]) => `<button data-a="fpopt" data-arg="${esc(id)}|${esc(o.k)}|${esc(k)}" aria-pressed="${v === k}">${esc(l)}</button>`).join('')}</div>${o.help ? `<button class="btn btn-quiet btn-icon btn-sm help" data-a="s3help" data-arg="${esc(o.help)}" aria-label="Help">${sm('circle-help')}</button>` : ''}</div>`; }).join('')}</div>`;
}

export function folderPicker(P, id, o = {}) {
  const st = stOf(P, id, o.init);
  const m = fsMeta(st.path);
  let err = m && m.err ? m.err : '';
  if (!err && m && o.check) err = o.check(m) || '';
  const ok = !!m && !m.err && !err, bad = !!m && !ok;
  const lay = LAYOUTS[o.layout] ? o.layout : defaultLayout();
  const label = o.label || 'Folder';
  const go = `data-a="native" data-arg="${esc(id)}"`;
  const name = ok ? esc(m.name) : '';
  const full = esc(st.path);
  const lib = ok ? libChip(P, st.path) : '';
  const msg = `<span class="field-msg">${err ? sm('alert') + esc(err) : o.hint || ''}</span>`;
  const inv = err ? ' is-invalid' : '';
  const browse = (cls = '', txt = ok ? 'Change…' : 'Browse…') => `<button class="btn ${cls}" ${go}>${sm('folder-open')}${txt}</button>`;
  const empty = !st.path;
  let ctl;
  if (lay === 'field') {
    ctl = `<div class="input fpath fp-field">${sm(ok ? 'folder-open' : 'folder')}<span class="fp-path ${empty ? 'ph' : ''}" title="${full}">${empty ? 'No folder chosen' : full}</span>${browse('btn-quiet btn-sm', 'Browse…')}</div>${ok ? `<div class="fp-under">${lib}${meta(m)}</div>` : ''}`;
  } else if (lay === 'drop') {
    ctl = ok ? `<button class="fp-drop picked" ${go} aria-label="${esc(label)}: ${full}. Change">${sm('folder-open')}<span class="pmain"><span class="name">${name}</span><span class="fp-path" title="${full}">${full}</span></span>${lib}<span class="t-meta">Change…</span></button>${meta(m)}`
      : `<button class="fp-drop" ${go}>${sm('folder-plus')}<span>Choose a folder</span></button>`;
  } else if (lay === 'crumb') {
    ctl = `<div class="fp-crumbrow ${bad ? 'is-bad' : ''}">${empty ? '<span class="fp-path ph">No folder chosen</span>' : crumbs(st.path)}${lib}<span class="sp"></span>${browse('btn-sm', ok ? 'Change…' : 'Browse…')}</div>${ok ? meta(m) : ''}`;
  } else if (lay === 'detail') {
    ctl = `<div class="fp-detail ${ok ? '' : 'is-empty'}"><div class="fp-dtop"><span class="tile">${sm(ok ? 'folder-open' : 'folder-plus')}</span><div class="pmain">${ok ? `<div class="name">${name}</div>` : '<div class="name t-3">No folder chosen</div>'}<div class="fp-path" title="${full}">${empty ? '' : full}</div></div></div>${ok ? `<div class="fp-dmid">${lib}${meta(m)}</div>` : ''}<div class="fp-dfoot">${browse(ok ? '' : 'btn-primary', ok ? 'Choose again…' : 'Choose a folder…')}</div></div>`;
  } else if (lay === 'bar') {
    ctl = `<div class="fp-bar ${bad ? 'is-bad' : ''}">${sm(ok ? 'folder-open' : 'folder')}<span class="pmain">${ok ? `<span class="name">${name}</span>` : ''}<span class="fp-path ${empty ? 'ph' : ''}" title="${full}">${empty ? 'No folder chosen' : full}</span></span>${lib}${browse('btn-sm', ok ? 'Change…' : 'Browse…')}</div>${ok ? meta(m) : ''}`;
  } else {
    /* card = R2 */
    ctl = `<div class="folder-pick" style="grid-template-columns:minmax(0,1fr) auto"><button class="folder-card${ok ? '' : ' is-empty'}" ${go} aria-label="${esc(label)}: ${empty ? 'none chosen' : full}. Browse"><span class="tile">${sm(ok ? 'folder-open' : 'folder-plus')}</span><span class="pmain">${ok ? `<span class="name">${name}</span>` : ''}<span class="fp-path ${empty ? 'ph' : ''}" title="${full}">${empty ? 'No folder chosen' : full}</span></span>${lib}</button><button class="btn" style="width:104px" ${go}>${sm('folder-open')}${ok ? 'Change…' : 'Browse…'}</button></div>${ok ? meta(m) : ''}`;
  }
  return `<div class="field fp9${inv}" data-pk="${lay}"><span class="field-label">${esc(label)}</span>${ctl}${msg}${optsHtml(id, st, o.opts)}${o.extra && ok ? o.extra(m) : ''}</div>`;
}

/* ---------- the chooser (system dialog, simulated) ---------- */
export function nativePicker(P) {
  const N = P.native;
  const kids = FS[N.cwd] || [];
  const join = (k) => (N.cwd === '/' ? '/' + k : N.cwd + '/' + k);
  const cur = N.sel || N.cwd, cm = fsMeta(cur), g = /^(npfolder|pfdef)$/.test(N.fp) && cm && !cm.err ? projGuard(P)(cm) : '', lib = g ? `<span class="fp-chip bad">${sm('alert')}${g}</span>` : libChip(P, cur);
  const places = [['Home', '/Users/sjors', 'home'], ['Astro-T7', '/Volumes/Astro-T7', 'drive'], ['Backup', '/Volumes/Backup', 'drive'], ['Scratch', '/Volumes/Scratch', 'drive'], ['NAS', '/Volumes/NAS', 'drive'], ['Computer', '/', 'drive']];
  const libs = (P.locs || []).map((l) => [l.name, l.path]);
  return `<div class="native" data-a="noop"><div class="win" role="dialog" aria-modal="true" aria-label="Choose a folder (system chooser, simulated)"><div class="tb"><span class="dots"><i></i><i></i><i></i></span><span>Choose a folder <span class="t-3">· system chooser (simulated)</span></span></div>
  <div class="cols"><div class="side"><span class="menu-label">Places</span>${places.map(([l, p, i]) => `<button data-a="ncd" data-arg="${p}">${sm(i)}${l}</button>`).join('')}${libs.length ? `<span class="menu-label">Library</span>${libs.map(([l, p]) => `<button data-a="ncd" data-arg="${esc(p)}">${sm('folder')}${esc(l)}</button>`).join('')}` : ''}</div>
  <div class="ls"><div class="row-flex" style="padding:2px 4px 6px">${N.cwd !== '/' ? `<button class="btn btn-sm" data-a="nup" style="width:auto;height:24px">${sm('arrow-left')}Up</button>` : ''}<span class="t-data trunc">${esc(N.cwd)}</span></div>
  ${kids.length ? kids.map((k) => `<button class="${N.sel === join(k) ? 'sel' : ''}" data-a="nsel" data-arg="${esc(join(k))}" data-dbl="ncd">${sm('folder')}${esc(k)}${FS[join(k)] ? `<span style="margin-left:auto" class="t-3">${sm('chevron-right')}</span>` : ''}</button>`).join('') : '<div class="note-line" style="padding:8px">No subfolders. Choose this folder.</div>'}</div></div>
  <div class="ft"><span class="t-meta trunc">${sm('folder')}${esc(cur)}</span>${lib}<span class="btn-row"><button class="btn" data-a="ncancel">Cancel</button><button class="btn btn-primary" data-a="nok">Choose</button></span></div></div></div>`;
}

/* ---------- compare route: #/picker/compare ---------- */
export function pickerCompare(P, shell) {
  P.locs ||= [];
  const cur = defaultLayout();
  const states = (lay) => {
    const f = (k, o) => { P.fp[`c-${lay}-${k}`] ||= { path: o.path || '' }; return folderPicker(P, `c-${lay}-${k}`, { layout: lay, label: o.label, check: o.check, opts: o.opts }); };
    return `<div class="pk-states">
      <div><div class="pk-st">Empty</div>${f('e', { label: 'Folder' })}</div>
      <div><div class="pk-st">In a library folder</div>${f('l', { label: 'Folder', path: '/Volumes/Astro-T7/Captures/Crab Nebula' })}</div>
      <div><div class="pk-st">Project folder, with options</div>${f('o', { label: 'Project folder', path: '/Users/sjors/Projects/Crab LRGB', opts: [{ k: 'mode', label: 'Frames', choices: [['link', 'Link'], ['copy', 'Copy']], def: 'link', help: 'Link keeps one copy in the library. Copy duplicates the frames into the Project.' }] })}</div>
      <div><div class="pk-st">Error</div>${f('x', { label: 'Folder', path: '/Volumes/Astro-T7/Captures', check: () => 'Inside a library folder. Choose a folder outside your library.' })}</div>
    </div>`;
  };
  const body = `<div class="page pk9"><div class="pk-head"><span class="t-meta">${sm('info')}Selector only, no typing. Click any control to open the chooser.</span></div>
  ${Object.entries(LAYOUTS).map(([k, v]) => `<section class="section pk-var"><div class="section-head"><h2>${v.label}</h2><span class="tag">${esc(v.from)}</span>${v.rec ? '<span class="status status-act">Recommended</span>' : ''}<span class="sp"></span>${k === cur ? `<span class="status">${sm('check')}App default</span>` : `<button class="btn btn-sm" data-a="pkuse" data-arg="${k}">Use this</button>`}</div>${states(k)}</section>`).join('')}</div>`;
  return shell(P, 'settings', 'Folder picker', '', body);
}

regAct('fpopt', ({ P, arg }) => { const [id, k, v] = arg.split('|'); const st = stOf(P, id); st.opt = { ...(st.opt || {}), [k]: v }; return true; });
regAct('pkuse', ({ arg, toast, el }) => { try { localStorage.setItem('pv-pk', arg); } catch (e) { /* private mode */ } toast(el, `Picker: ${LAYOUTS[arg].label}`); return true; });
