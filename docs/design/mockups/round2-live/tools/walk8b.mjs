// Iteration 8B: Import, Rig, Filters, Sessions, Targets, Target details. Routes at 1024 and 1280 px, light and dark (0 console errors, no overflow), then the flows.
// Usage: node tools/walk8b.mjs
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const ok = (c, m) => { if (!c) throw new Error(m); };
const mk = async (w, h = 900, theme = 'light') => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i8')) { localStorage.clear(); sessionStorage.setItem('i8', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  return { page, errs, ctx };
};
const routes = ['#/sessions/night', '#/sessions/1c', '#/sessions/flat', '#/sessions/empty', '#/sessions/loading', '#/sessions/error', '#/pipeline/source', '#/pipeline/scanning', '#/pipeline/scanfail', '#/pipeline/review', '#/pipeline/empty', '#/pipeline/import', '#/pipeline/importing', '#/pipeline/done', '#/pipeline/project', '#/pipeline/rig', '#/pipeline/filters', '#/targets/catalogue', '#/targets/project', '#/targets/planner', '#/targets/t-m1', '#/targets/t-m42'];
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const { page, errs, ctx } = await mk(w, 800, theme);
  for (const r of routes) {
    errs.length = 0; await page.goto(base + r); await page.waitForTimeout(300);
    const info = await page.evaluate(() => ({ len: document.getElementById('stage').innerText.length, over: document.documentElement.scrollWidth > innerWidth + 2, off: [...document.querySelectorAll('#stage .dialog *, #stage .s3wrap *, #stage .tpg *')].filter((e) => { const b = e.getBoundingClientRect(); return b.width > 0 && b.right > innerWidth + 1 && !e.closest('.table-wrap'); }).length, cut: [...document.querySelectorAll('.dialog .table-wrap, #sess')].some((t) => { const p = t.closest('.table-wrap') || t; return p.scrollWidth > p.clientWidth + 2; }) }));
    if (errs.length || info.len < 40 || info.over || info.off || info.cut) { bad++; console.log('FAIL', theme, w, r, JSON.stringify(info), errs.slice(0, 3)); }
  }
  console.log('done', theme, w); await ctx.close();
}
const flow = async (name, route, fn, { w = 1024, theme = 'light' } = {}) => {
  const { page: p, errs, ctx } = await mk(w, 900, theme);
  try { await p.goto(base + route); await p.waitForTimeout(350); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); }
  await ctx.close();
};
const click = (p, sel, n = 0) => p.locator(sel).nth(n).click({ timeout: 4000 });
const count = (p, sel) => p.locator(sel).count();
const text = (p) => p.evaluate(() => { const d = [...document.querySelectorAll('.dialog')]; return (d.length ? d : [document.getElementById('stage')]).map((x) => x.innerText).join('\n'); });
for (const theme of ['light', 'dark']) {
  await flow('Import source: native picker only, destination shown, no Mounted volumes (' + theme + ')', '#/pipeline/source', async (p) => {
    ok(!(await count(p, '.folder-card input:not([readonly])')), 'typed path'); const t = await text(p); ok(/Where the frames go/.test(t) && /Captures/.test(t), 'destination'); ok(!/Mounted volumes|type or paste/i.test(t), 'volumes or paste text'); ok(!(await count(p, 'button:has-text("Skip")')), 'skip');
  }, { theme });
  await flow('Import review: calibration per session, Target pick per row, Rig dropdown per row, no skip, no skipped line (' + theme + ')', '#/pipeline/review', async (p) => {
    const t = await text(p); ok(!/non-FITS|skipped/i.test(t), 'skipped line'); ok(!(await count(p, 'button:has-text("Skip")')), 'skip');
    ok((await count(p, '.dialog tbody tr')) === 9 && (await count(p, '.calchips')) === 9, 'calibration per session');
    ok((await count(p, 'select[data-chg=plrigrow]')) === 9, 'rig per row');
    await click(p, '.dialog tbody .tlink', 3); await p.fill('[data-live=pltq]', 'm33'); await click(p, '.tres:has-text("M 33")'); ok(/M 33/.test(await p.locator('.dialog tbody tr').nth(3).innerText()), 'target changed');
    await p.locator('select[data-chg=plrigrow]').nth(7).selectOption('new'); await p.waitForSelector('[data-a=rigok]'); await click(p, '[data-a=rigok]'); ok(!(await count(p, 'select[aria-invalid=true]')), 'rig invalid after save');
    ok((await p.locator('select[data-chg=plrigrow]').nth(0).locator('option:has-text("Dwarf 3")').count()) === 1, 'new rig in other rows');
  }, { theme });
  await flow('Import plan and results: no skip, no skipped, Needs a Target wording, destination (' + theme + ')', '#/pipeline/import', async (p) => {
    const t = await text(p); ok(!/non-FITS|Skipped|go to Sort/.test(t) && /Destination/.test(t), 'plan text'); ok(!(await count(p, 'button:has-text("Skip")')), 'skip');
    await p.goto(base + '#/pipeline/done'); await p.waitForTimeout(300); const d = await text(p); ok(!/non-FITS|to sort|To sort/.test(d) && /Needs a Target/.test(d), 'done text');
  }, { theme });
  await flow('Import projects: table per Target or per session, default Project, search, different Projects (' + theme + ')', '#/pipeline/project', async (p) => {
    ok(/Crab LRGB/.test(await p.locator('.combo-btn').first().innerText()), 'default Project'); ok(!/Add to Crab LRGB|Create a Project|Not now/.test(await text(p)), 'old segmented control');
    await click(p, '[data-a=plpgroup][data-arg=session]'); ok((await count(p, '.combo-btn')) === 9, 'row per session');
    await click(p, '.combo-btn', 0); await p.fill('[data-live=plpq]', 'north'); ok((await count(p, '.combo-list .menu-item')) === 3, 'search'); await click(p, '.combo-list .menu-item:has-text("North America")');
    await click(p, '.combo-btn', 1); await click(p, '.combo-list .menu-item:has-text("New Project")'); ok(/North America/.test(await p.locator('.combo-btn').first().innerText()) && /New Project/.test(await p.locator('.combo-btn').nth(1).innerText()) && /Crab/.test(await p.locator('.combo-btn').nth(2).innerText()), 'different Projects');
    await click(p, '[data-a=plcreate]'); await p.waitForSelector('.toast');
  }, { theme });
  await flow('Rig: camera and telescope picked by name, no creates text, filters on the rig (' + theme + ')', '#/pipeline/rig', async (p) => {
    ok(!/creates the camera|Also creates/i.test(await text(p)), 'creates text'); ok((await count(p, 'select[data-chg=rigcam]')) === 1 && (await count(p, 'select[data-chg=rigtel]')) === 1, 'selects');
    await p.selectOption('select[data-chg=rigcam]', 'ZWO ASI294MC Pro'); ok(/ASI294MC/.test(await p.locator('select[data-chg=rigcam]').evaluate((e) => e.value)), 'camera chosen'); await p.selectOption('select[data-chg=rigtel]', 'custom'); await p.fill('[data-live=rigteltxt]', 'Esprit 100');
    await click(p, '[data-a=filters]'); await p.waitForSelector('[data-chg=frigf]'); await click(p, '[data-chg=frigf]', 0); await click(p, '[data-chg=frigf]', 1);
    await click(p, '[data-a=filtok]'); await p.waitForSelector('select[data-chg=rigcam]');
  }, { theme });
  await flow('Filters: Aliases, Detected filters, nothing falls off at 1024 (' + theme + ')', '#/pipeline/filters', async (p) => {
    const t = await text(p); ok(/Detected filters/.test(t) && /Aliases/.test(t) && !/Seen in headers|Names that mean it/.test(t), 'wording');
    const off = await p.evaluate(() => [...document.querySelectorAll('.dialog th, .dialog td')].filter((e) => e.getBoundingClientRect().right > document.querySelector('.dialog').getBoundingClientRect().right + 1).length); ok(off === 0, 'cells beyond the dialog ' + off);
  }, { theme });
  await flow('Sessions: filter chips toggle, Enable all and Disable all (' + theme + ')', '#/sessions/flat', async (p) => {
    const n0 = await count(p, 'tr.srow'); await click(p, '.ffchip', 0); const n1 = await count(p, 'tr.srow'); ok(n1 < n0, 'L hidden ' + n0 + ' ' + n1); ok((await p.locator('.ffchip').first().getAttribute('aria-pressed')) === 'false', 'pressed');
    await click(p, '[data-arg=off]'); ok((await count(p, 'tr.srow')) === 0, 'disable all'); await click(p, '[data-arg=on]'); ok((await count(p, 'tr.srow')) === n0, 'enable all');
  }, { theme });
  await flow('Sessions: no Confirmed label, Target match last after Calibration, Review shows Bad (' + theme + ')', '#/sessions/night', async (p) => {
    ok(!/Confirmed/.test(await text(p)), 'Confirmed'); const th = await p.locator('#sess thead th').allInnerTexts(); ok(th.indexOf('Target match') > th.indexOf('Calibration') && th[th.length - 2] === 'Target match', th.join()); ok(!th.includes('Evidence'), 'Evidence');
    await click(p, 'tr.srow input[type=checkbox]', 0); await click(p, '.s3bulk button:has-text("Mark bad")'); ok(/Bad/.test(await p.locator('tr.srow').first().innerText()), 'Bad visible'); ok(!!(await count(p, '.s3bulk button:has-text("Remove mark")')), 'flip'); ok(!(await count(p, '.s3bulk button:has-text("Reject")')), 'Reject');
    await click(p, '.s3bulk button:has-text("Remove mark")'); ok(!/Bad/.test(await p.locator('tr.srow').first().innerText()), 'mark removed');
  }, { theme });
  await flow('Sessions: retire, Show retired, Restore (' + theme + ')', '#/sessions/flat', async (p) => {
    const n = await count(p, 'tr.srow'); await click(p, 'tr.srow input[type=checkbox]', 0); await click(p, '.s3bulk button:has-text("More")'); await click(p, '.s3menu .menu-item:has-text("Retire")'); ok((await count(p, 'tr.srow')) === n - 1, 'hidden');
    await click(p, '[data-chg=s3showret]'); ok((await count(p, 'tr.srow')) === n && (await count(p, 'tr.srow .btn:has-text("Restore")')) === 1, 'shown'); await click(p, 'tr.srow .btn:has-text("Restore")'); ok(!(await count(p, 'tr.srow .btn:has-text("Restore")')), 'restored');
    await click(p, 'tr.srow input[type=checkbox]', 0); await click(p, '.s3bulk button:has-text("More")'); await click(p, '.s3menu .menu-item:has-text("Remove from library")'); ok(!/The records go/.test(await text(p)) && /files are not touched/.test(await text(p)), 'copy');
  }, { theme });
  await flow('Sessions: set Target warning stays inside the window (' + theme + ')', '#/sessions/night', async (p) => {
    const r = await p.evaluate(() => { const w = document.querySelector('.group-action .gwarn'); const b = w.getBoundingClientRect(), a = [...document.querySelectorAll('.group-action button')].map((x) => x.getBoundingClientRect().right); return { right: b.right, btn: Math.max(...a), W: innerWidth }; }); ok(r.right <= r.W && r.btn <= r.W, JSON.stringify(r));
  }, { theme });
  await flow('Target details: Target match column with the same header and icons (' + theme + ')', '#/targets/t-m1', async (p) => {
    const th = await p.locator('.tpg thead th').allInnerTexts(); ok(th[th.length - 1] === 'Target match', th.join()); ok((await count(p, '.tpg td.c-ev .evs')) >= 5, 'glyphs');
  }, { theme });
}
console.log(bad ? bad + ' FAILED' : 'ALL OK'); await browser.close(); process.exit(bad ? 1 : 0);
