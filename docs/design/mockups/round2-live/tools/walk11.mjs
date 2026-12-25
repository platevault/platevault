// Iteration 11: Session detail tabs (Details, Review, Graphs), calibration table, compare in the main view, sidebar toggle, keys, graphs, whiskers.
// Usage: node tools/walk11.mjs [shotdir]
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/', shots = process.argv[2];
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const ok = (c, m) => { if (!c) throw new Error(m); };
const hash = (p, sel) => p.evaluate((s) => { const c = document.querySelector(s), d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data; let h = 0; for (let i = 0; i < d.length; i += 4) h = (h * 31 + d[i] + d[i + 1] * 3) >>> 0; return h; }, sel);
const frameNo = async (p) => +(/Frame (\d+) of/.exec(await p.innerText('.fdh'))[1]);
const lum = (c) => { const [r, g, b] = c.match(/[\d.]+/g).slice(0, 3).map(Number).map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
{ /* hotkey registry: no chord bound twice in overlapping scopes, every frame key listed in the legend source */
  const ctx = await browser.newContext(), p = await ctx.newPage(); await p.goto(base + '#/home/alt3b');
  const r = await p.evaluate(async () => { const m = await import('./hotkeys.js'); return { c: m.conflicts(), n: m.HK.length, ids: new Set(m.HK.map((h) => h.id)).size }; });
  if (r.c.length || r.ids !== r.n) { bad++; console.log('FAIL hotkey conflicts ::', JSON.stringify(r)); } else console.log('ok   hotkey registry: ' + r.n + ' entries, 0 conflicts');
  const lit = await p.evaluate(async () => { const src = await (await fetch('./frames10.js')).text(); return (src.match(/e\.key === '[^']+'|K === '[a-z]'|k === '[^']+'/g) || []); });
  if (lit.length) { bad++; console.log('FAIL key literals in frames10.js ::', lit.join(' ')); } else console.log('ok   no key literals in frames10.js');
  await ctx.close();
}
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const tag = ` (${theme} ${w})`, ctx = await browser.newContext({ viewport: { width: w, height: 800 } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i11')) { localStorage.clear(); sessionStorage.setItem('i11', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  const p = await ctx.newPage(), errs = [];
  p.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); }); p.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  const flow = async (name, fn) => { try { errs.length = 0; await fn(); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name + tag); } catch (e) { bad++; console.log('FAIL', name + tag, '::', String(e.message).split('\n')[0]); } };
  const tab = async (k) => { await p.click(`[data-a=s11tab][data-arg=${k}]`); await p.waitForTimeout(250); };
  await p.goto(base + '#/session/condensed/s1'); await p.waitForTimeout(500);
  await flow('tabs and Details content', async () => {
    ok((await p.locator('[role=tab][aria-selected=true]').innerText()) === 'Details', 'default Details');
    for (const sel of ['#sec-target', '#sec-cal', '#sec-frames', '.fd11', '.stepper9', '.dside']) ok((await p.locator(sel).count()) === 1, 'missing ' + sel);
    const t = await p.innerText('.content'); ok(!/Guiding/i.test(t), 'guiding text present'); ok(!/Flat None|Master dark 2026-12-01 \/ /.test(t), 'redundant calibration line');
    const g = await p.evaluate(() => { const c = document.querySelector('.calnarrow').getBoundingClientRect(), m = document.querySelector('.content').getBoundingClientRect(), t = [...document.querySelectorAll('.calnarrow td, .calnarrow th')].filter((n) => n.scrollWidth > n.clientWidth + 1).length; return { cw: c.width, mw: m.width, trunc: t, page: document.documentElement.scrollWidth > innerWidth + 2, fd: document.querySelector('.fd11').getBoundingClientRect().width }; });
    ok(g.cw <= 310 && g.cw < g.mw / 2, 'calibration table narrow ' + JSON.stringify(g)); ok(!g.trunc, 'calibration cells truncated'); ok(!g.page, 'page overflow'); ok(g.fd > 250, 'frame card');
    ok((await p.locator('#sec-frames tbody tr').count()) === 5, 'frames rows');
    if (shots) await p.screenshot({ path: `${shots}/details-${theme}-${w}.png` });
  });
  await flow('arrows in Details step frames, row click selects', async () => {
    ok((await frameNo(p)) === 1, 'start 1'); await p.keyboard.press('ArrowRight'); ok((await frameNo(p)) === 2, 'right'); await p.keyboard.press('ArrowDown'); ok((await frameNo(p)) === 3, 'down');
    await p.keyboard.press('ArrowLeft'); await p.keyboard.press('ArrowUp'); ok((await frameNo(p)) === 1, 'left, up');
    await p.click('#sec-frames tbody tr:nth-child(4) td:nth-child(2)'); ok((await frameNo(p)) === 4, 'row click'); ok((await p.locator('#sec-frames tr.cur11').count()) === 1, 'current row');
    await p.keyboard.press('ArrowUp'); await p.keyboard.press('ArrowUp'); await p.keyboard.press('ArrowUp'); ok((await frameNo(p)) === 1, 'back to 1');
  });
  await flow('calibration menu: no overlap, warning icon on mismatch', async () => {
    await p.click('[data-a=s9cal][data-arg="0"]'); await p.waitForTimeout(200);
    const g = await p.evaluate(() => { const items = [...document.querySelectorAll('.shmenu .menu-item')]; const bad = items.filter((it) => { const l = it.querySelector('.lbl'), m = it.querySelector('.meta'); if (!l) return false; const a = l.getBoundingClientRect(); const over = l.scrollWidth > l.clientWidth + 1 || [...it.children].some((c) => c !== l && c.getBoundingClientRect().width && c.getBoundingClientRect().left < a.right - 0.5 && c.getBoundingClientRect().right > a.left + 0.5 && c !== it.querySelector('.tick') && !(c.getBoundingClientRect().left >= a.right - 0.5)); const r = it.getBoundingClientRect(), lb = l.getBoundingClientRect(), nx = it.nextElementSibling && it.nextElementSibling.getBoundingClientRect(); return over || lb.right > r.right + 1 || lb.bottom > r.bottom + 0.5 || lb.top < r.top - 0.5 || (nx && nx.height && nx.top < r.bottom - 0.5); }).length; const mr = document.querySelector('.shmenu').getBoundingClientRect(); return { n: items.length, bad, inside: mr.left >= 0 && mr.right <= innerWidth && mr.top >= 0 && mr.bottom <= innerHeight, w: mr.width }; });
    ok(g.n === 4 && !g.bad && g.inside, 'menu ' + JSON.stringify(g)); if (shots) await p.screenshot({ path: `${shots}/calmenu-${theme}-${w}.png` });
    await p.click('.shmenu .menu-item >> nth=2'); await p.waitForTimeout(200);
    ok((await p.locator('.calnarrow .cal-warn').count()) === 1, 'amber icon in table'); ok((await p.locator('#sec-frames tbody .cal-warn').count()) === 5, 'amber icon in each frame row');
    const c = await p.evaluate(() => { const svg = document.querySelector('.calnarrow .cal-warn svg'), col = getComputedStyle(svg).color; let n = svg; let bg = 'rgba(0, 0, 0, 0)'; while (n && /rgba\(0, 0, 0, 0\)|transparent/.test(bg)) { bg = getComputedStyle(n).backgroundColor; n = n.parentElement; } return { col, bg }; });
    const L1 = lum(c.col), L2 = lum(c.bg), cr = (Math.max(L1, L2) + 0.05) / (Math.min(L1, L2) + 0.05); ok(cr >= 3, `contrast ${cr.toFixed(2)} ${JSON.stringify(c)}`); ok(!/rgb\(\s*(\d+),\s*(\d+),\s*(\d+)/.test(c.col) || (() => { const [r, g, b] = c.col.match(/\d+/g).map(Number); return r > g && r > b; })(), 'amber, not green: ' + c.col);
    await p.click('[data-a=s9cal][data-arg="0"]'); await p.click('.shmenu .menu-item >> nth=0'); await p.waitForTimeout(150); ok((await p.locator('.calnarrow .cal-warn').count()) === 0, 'cleared');
  });
  await tab('review');
  await flow('Review: fills height, one Compare and Stats, stats not truncated', async () => {
    const g = await p.evaluate(() => { const c = document.querySelector('.content'), v = document.querySelector('.fvp').getBoundingClientRect(), s = document.querySelector('.fv-side'), cells = [...document.querySelectorAll('.fstat th, .fstat td')].filter((n) => n.scrollWidth > n.clientWidth + 1).length; return { noscroll: c.scrollHeight <= c.clientHeight + 1, vh: v.height, vw: v.width, bottom: document.querySelector('.fstrip9').getBoundingClientRect().bottom, ih: innerHeight, cmp: document.querySelectorAll('[data-a=f10cmp]').length, st: document.querySelectorAll('[data-a=f10stats]').length, cells, sideX: s.scrollWidth > s.clientWidth + 1, page: document.documentElement.scrollWidth > innerWidth + 2, tiles: document.querySelectorAll('.f10-tile').length }; });
    ok(g.noscroll && g.vh >= 200 && g.bottom <= g.ih, 'viewer fits ' + JSON.stringify(g)); ok(g.cmp === 1 && g.st === 1, 'one set of buttons'); ok(!g.cells && !g.sideX && !g.page, 'truncation or overflow ' + JSON.stringify(g)); ok(g.tiles === 9, 'tiles');
    ok((await p.locator('.f10-tile .tw line').count()) >= 9, 'whiskers'); ok((await p.locator('.fkeys kbd').count()) >= 12, 'legend');
    const legend = await p.innerText('.fkeys'); ok(/Tile/.test(legend) && /Pan/.test(legend) && /Sidebar/.test(legend), 'legend keys');
    if (shots) await p.screenshot({ path: `${shots}/review-${theme}-${w}.png` });
  });
  await flow('every tile has whiskers (and compare adds a second set)', async () => {
    const n = await p.evaluate(() => [...document.querySelectorAll('.f10-tile')].map((t) => t.querySelectorAll('.tw line').length));
    ok(n.every((x) => x >= 1), 'tile without whiskers ' + n); await p.keyboard.press('v'); const m = await p.evaluate(() => [...document.querySelectorAll('.f10-tile')].map((t) => t.querySelectorAll('.tw').length)); ok(m.every((x) => x === 2), 'compare whiskers'); await p.keyboard.press('v');
  });
  await flow('Compare works in the main view', async () => {
    const h0 = await hash(p, '.fvp canvas'); await p.click('[data-a=f10cmp]'); await p.waitForTimeout(250);
    ok((await p.locator('.fsplit').count()) === 1, 'split handle'); ok((await hash(p, '.fvp canvas')) !== h0, 'main shows previous frame'); ok((await p.locator('canvas[data-src=prev]').count()) === 9, 'tile crops too');
    const b = await p.locator('.fvp').boundingBox(), h1 = await hash(p, '.fvp canvas'); await p.mouse.move(b.x + b.width / 2, b.y + b.height / 2); await p.mouse.down(); await p.mouse.move(b.x + b.width * 0.8, b.y + b.height / 2, { steps: 4 }); await p.mouse.up();
    ok((await hash(p, '.fvp canvas')) !== h1, 'dragging the split changes the image'); ok(+(await p.locator('.fsplit').getAttribute('aria-valuenow')) > 60, 'split moved');
    await p.focus('.fsplit'); await p.keyboard.press('ArrowLeft'); ok(+(await p.locator('.fsplit').getAttribute('aria-valuenow')) < 80, 'slider key');
    if (shots) await p.screenshot({ path: `${shots}/compare-${theme}-${w}.png` });
    await p.keyboard.press('v'); ok((await p.locator('.fsplit').count()) === 0, 'v off'); ok((await hash(p, '.fvp canvas')) === h0, 'single frame again');
  });
  await flow('Review keys: arrows, shift pans, ctrl+shift moves tile', async () => {
    await p.locator('.fvp').focus(); ok((await frameNo(p)) === 1, 'frame 1'); await p.keyboard.press('ArrowRight'); ok((await frameNo(p)) === 2, 'right'); await p.keyboard.press('ArrowDown'); ok((await frameNo(p)) === 3, 'down'); await p.keyboard.press('ArrowLeft'); await p.keyboard.press('ArrowUp'); ok((await frameNo(p)) === 1, 'back');
    await p.keyboard.press('2'); const h = await hash(p, '.fvp canvas'); await p.keyboard.press('Shift+ArrowRight'); ok((await hash(p, '.fvp canvas')) !== h, 'shift pans'); ok((await frameNo(p)) === 1, 'shift does not step');
    const on = () => p.evaluate(() => [...document.querySelectorAll('.f10-tile')].findIndex((t) => t.classList.contains('on')));
    ok((await on()) === 4, 'centre'); await p.keyboard.press('Control+Shift+ArrowRight'); ok((await on()) === 5, 'ctrl right'); await p.keyboard.press('Control+Shift+ArrowDown'); ok((await on()) === 8, 'ctrl down'); await p.keyboard.press('Meta+Shift+ArrowLeft'); ok((await on()) === 7, 'cmd left'); await p.keyboard.press('Meta+Shift+ArrowUp'); ok((await on()) === 4, 'cmd up');
    ok((await frameNo(p)) === 1, 'tile move keeps frame'); await p.keyboard.press('f');
  });
  await flow('sidebar toggle: button, key, remembered', async () => {
    const vw = () => p.evaluate(() => document.querySelector('.fvp').getBoundingClientRect().width), vis = () => p.evaluate(() => document.querySelector('.sidebar').getBoundingClientRect().width > 50);
    const w0 = await vw(); ok(await vis(), 'sidebar visible'); await p.click('[data-a=f11sb]'); await p.waitForTimeout(250); ok(!(await vis()), 'hidden'); ok((await vw()) > w0 + 100, 'viewer wider ' + w0 + ' -> ' + (await vw()));
    await p.reload(); await p.waitForTimeout(500); ok(!(await vis()) || !(await p.locator('.fvp').count()), 'remembered'); if (!(await p.locator('.fvp').count())) await tab('review'); ok(!(await vis()), 'remembered after reload');
    await p.keyboard.press('['); await p.waitForTimeout(200); ok(await vis(), 'key shows again'); await p.keyboard.press('['); await p.waitForTimeout(200); ok(!(await vis()), 'key hides');
    if (shots) await p.screenshot({ path: `${shots}/nosidebar-${theme}-${w}.png` });
    await p.keyboard.press('['); await p.waitForTimeout(200); ok(await vis(), 'restored');
  });
  await tab('graphs');
  await flow('Graphs: render, outliers, click selects, current highlighted', async () => {
    ok((await p.locator('.chart').count()) === 7, '7 charts'); ok((await p.locator('.chart .cl').count()) === 7, 'lines'); ok((await p.locator('.chart .cm').count()) === 7, 'median lines'); ok((await p.locator('.chart .co').count()) >= 1, 'outlier markers');
    ok((await p.locator('.chart .cr').count()) === 7, 'current ring'); const x0 = await p.locator('.chart .cr').first().getAttribute('cx');
    await p.locator('.chart >> nth=0').locator('.cpt >> nth=3').dispatchEvent('click'); await p.waitForTimeout(250); ok(/Frame 4 of 5/.test(await p.innerText('.g11h')), 'frame 4 selected'); ok((await p.locator('.chart .cr').first().getAttribute('cx')) !== x0, 'ring moved');
    const g = await p.evaluate(() => ({ page: document.documentElement.scrollWidth > innerWidth + 2, clip: [...document.querySelectorAll('.gfig')].some((f) => f.scrollWidth > f.clientWidth + 1) }));
    ok(!g.page && !g.clip, 'overflow ' + JSON.stringify(g));
    const cs = await p.evaluate(() => { const bg = (n) => { let b = 'rgba(0, 0, 0, 0)'; while (n && /rgba\(0, 0, 0, 0\)|transparent/.test(b)) { b = getComputedStyle(n).backgroundColor; n = n.parentElement; } return b; }, e = document.querySelector('.chart'); return { line: getComputedStyle(e.querySelector('.cl')).stroke, out: getComputedStyle(e.querySelector('.co')).stroke, txt: getComputedStyle(e.querySelector('.ct')).fill, bg: bg(e) }; });
    for (const k of ['line', 'out', 'txt']) { const a = lum(cs[k]), b = lum(cs.bg), r = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05); ok(r >= 3, `chart ${k} contrast ${r.toFixed(2)} ${JSON.stringify(cs)}`); }
    if (shots) await p.screenshot({ path: `${shots}/graphs-${theme}-${w}.png` });
  });
  await flow('Graphs: hover readout, keyboard focus and Enter', async () => {
    const pt = p.locator('.chart >> nth=1').locator('.cpt >> nth=2'); await pt.hover(); ok(/Frame 3 ·/.test(await p.locator('.chart >> nth=1').locator('.cro').textContent()), 'hover readout');
    await p.mouse.move(5, 5); ok(!/Frame 3 ·/.test(await p.locator('.chart >> nth=1').locator('.cro').textContent()), 'readout restored');
    await p.locator('.chart >> nth=0').locator('.cpt >> nth=4').focus(); ok(/Frame 5 ·/.test(await p.locator('.chart >> nth=0').locator('.cro').textContent()), 'focus readout');
    await p.keyboard.press('Enter'); await p.waitForTimeout(250); ok(/Frame 5 of 5/.test(await p.innerText('.g11h')), 'Enter selects'); ok((await p.evaluate(() => document.activeElement.classList.contains('cpt'))), 'focus kept');
  });
  await flow('Graphs section on Details, SNR row in the one array', async () => {
    await tab('details'); ok((await p.locator('#sec-graphs .chart').count()) === 7, '7 charts on Details'); ok((await p.locator('#sec-graphs .chart[data-m=snr]').count()) === 1, 'SNR chart');
    const t = await p.innerText('.fd11'); ok(/SNR/.test(t), 'SNR row in the frame card'); await p.locator('#sec-graphs .chart >> nth=0').locator('.cpt >> nth=1').dispatchEvent('click'); await p.waitForTimeout(200); ok((await frameNo(p)) === 2, 'click selects on Details');
    const g = await p.evaluate(() => ({ page: document.documentElement.scrollWidth > innerWidth + 2, clip: [...document.querySelectorAll('#sec-graphs .gfig')].some((f) => f.scrollWidth > f.clientWidth + 1) })); ok(!g.page && !g.clip, 'overflow ' + JSON.stringify(g));
    if (shots) { await p.locator('#sec-graphs').scrollIntoViewIfNeeded(); await p.screenshot({ path: `${shots}/details-graphs-${theme}-${w}.png` }); }
    await tab('review'); ok(/SNR/.test(await p.innerText('.fstat')) && (await p.locator('.fstat tbody tr').last().innerText()).length > 0, 'SNR row in Review stats'); const row = (await p.locator('.fstat tbody tr', { hasText: 'SNR' }).innerText()).replace(/\s+/g, ' '); ok(/–/.test(row), 'SNR tile cell is a dash: ' + row);
    await tab('details');
  });
  await flow('frame selection: Space, Shift/Ctrl+click, Ctrl+A, bulk marks, one toast, Ctrl+Z', async () => {
    const nsel = () => p.locator('#sec-frames tbody tr.is-selected').count();
    await p.locator('#sec-frames tbody tr:nth-child(1)').focus(); await p.keyboard.press(' '); ok((await nsel()) === 1, 'Space selects'); await p.keyboard.press(' '); ok((await nsel()) === 0, 'Space toggles off');
    await p.click('#sec-frames tbody tr:nth-child(2) td:nth-child(2)', { modifiers: ['Control'] }); await p.click('#sec-frames tbody tr:nth-child(4) td:nth-child(2)', { modifiers: ['Shift'] }); ok((await nsel()) === 3, 'Ctrl then Shift range = 3, got ' + (await nsel()));
    ok(/3 frames selected/.test(await p.innerText('#sec-frames .fbar')), 'count shown');
    await p.locator('#sec-frames tbody tr:nth-child(2)').focus(); await p.keyboard.press('x'); await p.waitForTimeout(150);
    const t = await p.innerText('.pane'); ok(/3 frames unusable/.test(t), 'one bulk toast');
    const marked = await p.evaluate(() => [...document.querySelectorAll('.fd11 .fth')].filter((n) => n.classList.contains('bad')).length); ok(marked === 3, 'three marked unusable, got ' + marked);
    await p.keyboard.press('Control+z'); await p.waitForTimeout(250); const after = await p.evaluate(() => [...document.querySelectorAll('.fd11 .fth')].filter((n) => n.classList.contains('bad')).length); ok(after === 1, 'Ctrl+Z undoes the batch, bad now ' + after);
    await p.locator('#sec-frames tbody tr:nth-child(1)').focus(); await p.keyboard.press('Control+a'); ok((await nsel()) === 5, 'Ctrl+A selects all'); await p.keyboard.press('Control+a'); ok((await nsel()) === 0, 'Ctrl+A again clears');
    await p.locator('.fd11 .fth >> nth=1').focus(); await p.keyboard.press(' '); ok((await p.locator('.fd11 .fth.sel').count()) === 1, 'Space on a thumbnail'); await p.keyboard.press(' ');
  });
  await flow('double-click and Enter open Review on that frame', async () => {
    await p.dblclick('.fd-img'); await p.waitForTimeout(250); ok((await p.locator('[role=tab][aria-selected=true]').innerText()) === 'Review', 'image opens Review'); ok(/Frame 2 of/.test(await p.innerText('.fdh')), 'frame kept');
    await tab('details'); await p.dblclick('#sec-frames tbody tr:nth-child(4) td:nth-child(2)'); await p.waitForTimeout(250); ok((await p.locator('[role=tab][aria-selected=true]').innerText()) === 'Review' && /Frame 4 of/.test(await p.innerText('.fdh')), 'row opens Review on frame 4');
    const z0 = await p.evaluate(() => document.querySelector('.fvp').dataset.fit); await p.mouse.dblclick(...(await p.locator('.fvp').boundingBox().then((b) => [b.x + 100, b.y + 100]))); ok((await p.evaluate(() => document.querySelector('.fvp').dataset.fit)) !== z0, 'double-click in Review still toggles zoom'); ok((await p.locator('[role=tab][aria-selected=true]').innerText()) === 'Review', 'stays on Review'); await p.keyboard.press('f');
    await tab('details'); await p.locator('#sec-frames tbody tr:nth-child(3)').focus(); await p.keyboard.press('Enter'); await p.waitForTimeout(250); ok((await p.locator('[role=tab][aria-selected=true]').innerText()) === 'Review' && /Frame 3 of/.test(await p.innerText('.fdh')), 'Enter on a focused row');
    await tab('details'); await p.locator('.fd-img').focus(); await p.keyboard.press('Enter'); await p.waitForTimeout(250); ok((await p.locator('[role=tab][aria-selected=true]').innerText()) === 'Review', 'Enter on the image');
  });
  await flow('Sessions: Details pane, arrows step frames, G/B', async () => {
    await p.goto(base + '#/sessions/flat'); await p.waitForTimeout(400); const btn = p.locator('[data-a=s3prev]'); ok(/Details/.test(await btn.innerText()) && !/Preview/.test(await p.innerText('.content')), 'renamed');
    if (w < 1280) { ok((await btn.getAttribute('aria-disabled')) === 'true', 'disabled below 1280'); return; }
    await btn.click(); await p.click('tr.srow >> nth=0'); await p.waitForTimeout(200); ok(/Target/.test(await p.innerText('.s3prev .s11facts')), 'session facts');
    const f0 = await p.innerText('.s3prev .fdh'); await p.keyboard.press('ArrowRight'); await p.waitForTimeout(100); ok((await p.innerText('.s3prev .fdh')) !== f0, 'arrow steps'); await p.keyboard.press('ArrowLeft'); ok((await p.innerText('.s3prev .fdh')) === f0, 'arrow back');
    await p.keyboard.press('g'); ok(/Good/.test(await p.innerText('.s3prev')), 'G'); await p.keyboard.press('b'); ok(/Bad/.test(await p.innerText('.s3prev')), 'B');
    const g = await p.evaluate(() => ({ page: document.documentElement.scrollWidth > innerWidth + 2, pv: document.querySelector('.s3prev').getBoundingClientRect().right <= innerWidth, t: [...document.querySelectorAll('.s3prev .s11facts dd')].filter((n) => n.scrollWidth > n.clientWidth + 1).length }));
    ok(!g.page && g.pv, 'geometry ' + JSON.stringify(g));
    if (shots) await p.screenshot({ path: `${shots}/sessions-${theme}-${w}.png` });
    await p.keyboard.press('ArrowRight'); await p.waitForTimeout(100); const fi = +(/Frame (\d+) of/.exec(await p.innerText('.s3prev .fdh'))[1]); await p.locator('.s3prev .fvp').dblclick(); await p.waitForTimeout(500);
    ok(/#\/session\/condensed\/s\d+/.test(p.url()) && (await p.locator('[role=tab][aria-selected=true]').innerText()) === 'Review' && (await frameNo(p)) === fi, 'preview image opens Review on frame ' + fi); await p.goBack(); await p.waitForTimeout(300);
  });
  await ctx.close();
}
console.log(bad ? `${bad} FAILED` : 'ALL OK');
await browser.close();
process.exit(bad ? 1 : 0);
