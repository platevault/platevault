// Iteration 10: frame viewer, zoom, 9-tile inspection panel, stats, Sessions preview.
// Usage: node tools/walk10.mjs [shotdir]   (screenshots only when a dir is given)
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/', shots = process.argv[2];
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const ok = (c, m) => { if (!c) throw new Error(m); };
const mk = async (w, h, theme) => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i10')) { localStorage.clear(); sessionStorage.setItem('i10', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  return { page, errs, ctx };
};
const hash = (p, sel) => p.evaluate((s) => { const c = document.querySelector(s), d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data; let h = 0; for (let i = 0; i < d.length; i += 4) h = (h * 31 + d[i] + d[i + 1] * 3) >>> 0; return h; }, sel);
const zoom = (p) => p.evaluate(() => +document.querySelector('.fvp').dataset.zoom);
const tiles = (p) => p.evaluate(() => [...document.querySelectorAll('canvas[data-tk][data-src=cur]')].map((c) => { const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data; let h = 0; for (let i = 0; i < d.length; i += 4) h = (h * 31 + d[i]) >>> 0; return h; }));
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const tag = ` (${theme} ${w})`, { page: p, errs, ctx } = await mk(w, 800, theme);
  const flow = async (name, fn) => { try { errs.length = 0; await fn(); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name + tag); } catch (e) { bad++; console.log('FAIL', name + tag, '::', String(e.message).split('\n')[0]); } };
  await p.goto(base + '#/session/condensed/s1'); await p.waitForTimeout(500);
  await p.click('[data-a=s11tab][data-arg=review]'); await p.waitForTimeout(300); /* iteration 11: the viewer lives on the Review tab */
  await flow('geometry', async () => {
    const g = await p.evaluate(() => { const r = (s) => document.querySelector(s).getBoundingClientRect(), c = r('.content') || r('#stage'), v = r('.fvp'), sd = r('.fv-side'), st = document.documentElement; const ov = [...document.querySelectorAll('.fv10 *')].filter((n) => { const b = n.getBoundingClientRect(); return b.width && (b.right > sd.right + 1 && n.closest('.fv-side') || b.right > document.querySelector('.fv10').getBoundingClientRect().right + 1); }).map((n) => n.className).slice(0, 3); return { vw: v.width, cw: c.width, ratio: v.width / c.width, ov, page: st.scrollWidth > innerWidth + 2, tiles: document.querySelectorAll('.f10-tile').length, tw: r('.f10-tile').width, vis: r(".f10-tiles").bottom <= innerHeight && r(".fstrip9").bottom <= innerHeight, strip: r('.fstrip9').bottom, tb: r('.fkeys').bottom }; });
    console.log('    ', JSON.stringify(g));
    ok(g.vis, "tiles and strip within the window " + JSON.stringify(g)); ok(!g.page && !g.ov.length, 'overflow ' + JSON.stringify(g.ov)); ok(g.tiles === 9, '9 tiles'); if (w === 1280) ok(g.ratio >= 0.66, 'viewer share ' + g.ratio.toFixed(2)); /* iteration 11 widened the side column for the stats (note 7); hide the sidebar for more */
    ok((await p.locator('.fkeys kbd').count()) >= 10, 'legend');
    if (shots) await p.screenshot({ path: `${shots}/viewer-${theme}-${w}.png` });
  });
  await flow('J/K step, tiles and stats update', async () => {
    const t0 = await tiles(p), m0 = await hash(p, '.fvp canvas'); await p.keyboard.press('j'); await p.waitForTimeout(150);
    ok(/Frame 2 of 5/.test(await p.innerText('.fdet')), 'frame 2'); const t1 = await tiles(p); ok(t0.some((h, i) => h !== t1[i]), 'tiles unchanged'); ok((await hash(p, '.fvp canvas')) !== m0, 'main unchanged');
    ok((await p.locator('.fstat tbody tr').count()) === (await p.evaluate(() => document.querySelectorAll('.f10-tile:first-child .ts b').length)) + 5, 'stat rows') /* iteration 11 adds SNR */;
    await p.keyboard.press('k'); await p.waitForTimeout(150); ok(/Frame 1 of 5/.test(await p.innerText('.fdet')), 'back'); ok((await tiles(p)).every((h, i) => h === t0[i]), 'tiles restore');
  });
  await flow('marks P/X/U keep tiles visible, strip shows mark', async () => {
    await p.keyboard.press('x'); ok(/Unusable/.test(await p.innerText('.fbadge')), 'X'); ok((await p.locator('.fth.bad').count()) === 2, 'strip bad');
    await p.keyboard.press('u'); ok(/Unreviewed/.test(await p.innerText('.fbadge')) && (await p.locator('.fth.un').count()) === 1, 'U'); await p.keyboard.press('p'); ok(/Usable/.test(await p.innerText('.fbadge')), 'P');
    ok((await p.locator('.f10-tile canvas').count()) === 9 && (await p.locator('.f10-tile').first().isVisible()), 'tiles visible');
    ok((await p.locator('.fth.on').count()) === 1, 'current highlighted');
  });
  await flow('zoom: keys, buttons, wheel, drag, dblclick', async () => {
    const z0 = await zoom(p); await p.keyboard.press('+'); const z1 = await zoom(p); ok(z1 > z0, 'plus ' + z0 + '>' + z1); await p.keyboard.press('-'); ok((await zoom(p)) <= z1, 'minus');
    await p.click('[data-fz="1"]'); ok((await zoom(p)) === 100 && /100%/.test(await p.innerText('.fzl')), '100'); await p.click('[data-fz="2"]'); ok((await zoom(p)) === 200, '200');
    await p.click('[data-fz="fit"]'); ok((await p.locator('.fvp').getAttribute('data-fit')) === '1', 'fit');
    const b = await p.locator('.fvp').boundingBox(); await p.mouse.move(b.x + b.width / 2, b.y + b.height / 2); await p.mouse.wheel(0, -300); await p.waitForTimeout(100); ok((await zoom(p)) > z0, 'wheel');
    await p.click('[data-fz="1"]'); const h0 = await hash(p, '.fvp canvas'); await p.mouse.move(b.x + 200, b.y + 200); await p.mouse.down(); await p.mouse.move(b.x + 100, b.y + 150, { steps: 4 }); await p.mouse.up(); ok((await hash(p, '.fvp canvas')) !== h0, 'drag pans');
    await p.click('[data-fz="fit"]'); await p.mouse.dblclick(b.x + 100, b.y + 100); ok((await zoom(p)) === 100, 'dblclick to 100'); await p.mouse.dblclick(b.x + 100, b.y + 100); ok((await p.locator('.fvp').getAttribute('data-fit')) === '1', 'dblclick to fit');
    await p.keyboard.press('f');
    await p.focus('[data-fz="1"]'); await p.keyboard.press('Enter'); ok((await zoom(p)) === 100, 'keyboard on button'); await p.keyboard.press('f');
  });
  await flow('tile click pans, compare and stats toggles', async () => {
    await p.click('.f10-tile >> nth=8'); await p.waitForTimeout(150); ok((await zoom(p)) === 100, 'zoom 100'); ok(/Bottom right/.test(await p.innerText('.fsh b')), 'tile name') /* iteration 11: the panel heading names the tile, the column reads Tile */;
    const h = await hash(p, '.fvp canvas'); await p.click('.f10-tile >> nth=0'); ok((await hash(p, '.fvp canvas')) !== h, 'pan to top left');
    await p.click('[data-a=f10cmp]'); ok((await p.locator('canvas[data-src=prev]').count()) === 9, 'compare tiles'); await p.keyboard.press('v'); ok((await p.locator('canvas[data-src=prev]').count()) === 0, 'v toggles');
    ok((await p.locator('.f10-tile .ts').count()) === 9, 'tile stats on'); await p.click('[data-a=f10stats]'); ok((await p.locator('.f10-tile .ts').count()) === 0, 'tile stats off'); await p.keyboard.press('i'); ok((await p.locator('.f10-tile .ts').count()) === 9, 'i toggles');
    if (shots) { await p.click('[data-a=f10cmp]'); await p.keyboard.press('j'); await p.screenshot({ path: `${shots}/viewer-cmp-${theme}-${w}.png` }); await p.keyboard.press('v'); }
  });
  await ctx.close();
}
console.log(bad ? `${bad} FAILED` : 'ALL OK');
await browser.close();
process.exit(bad ? 1 : 0);
