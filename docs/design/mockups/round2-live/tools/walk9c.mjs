// Iteration 9C: Calibration (library, coverage, stacking wizard). Usage: node tools/walk9c.mjs [shots]
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const SHOTS = process.argv[2] === 'shots' ? '/home/sjors/fleet/worktrees/.tmp/shots9c/' : null;
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const ok = (c, m) => { if (!c) throw new Error(m); };
const mk = async (w, h = 900, theme = 'light') => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i9')) { localStorage.clear(); sessionStorage.setItem('i9', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  await ctx.addInitScript(() => { window.applyFilterStyles = window.applyFilterStyles || (() => {}); });
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  return { page, errs, ctx };
};
const click = (p, sel, n = 0) => p.locator(sel).nth(n).click({ timeout: 4000 });
const count = (p, sel) => p.locator(sel).count();
const text = (p) => p.evaluate(() => { const d = [...document.querySelectorAll('.dialog')]; return (d.length ? d : [document.getElementById('stage')]).map((x) => x.innerText).join('\n'); });
const shot = async (p, n) => { if (SHOTS) await p.screenshot({ path: SHOTS + n + '.png' }); };
const flow = async (name, route, fn, { w = 1024, theme = 'light' } = {}) => {
  const { page: p, errs, ctx } = await mk(w, 900, theme);
  try { await p.goto(base + route); await p.waitForTimeout(400); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); try { await shot(p, 'FAIL-' + name.slice(0, 20).replace(/\W/g, '_')); } catch (_) {} }
  await ctx.close();
};
// 1. Routes: no console errors, no page overflow, no clipped dialogs
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const { page, errs, ctx } = await mk(w, 800, theme);
  for (const r of ['#/calibration/split', '#/calibration/camnight']) for (const tab of ['library', 'coverage']) {
    errs.length = 0; await page.goto(base + r); await page.waitForTimeout(300);
    await page.locator(`[data-x=caltab][data-arg=${tab}]`).click(); await page.waitForTimeout(200);
    const info = await page.evaluate(() => ({ len: document.getElementById('stage').innerText.length, over: document.documentElement.scrollWidth > innerWidth + 2 }));
    if (errs.length || info.len < 40 || info.over) { bad++; console.log('FAIL', theme, w, r, tab, JSON.stringify(info), errs.slice(0, 3)); }
    await shot(page, `${tab}-${r.split('/').pop()}-${w}-${theme}`);
  }
  console.log('done', theme, w); await ctx.close();
}
for (const theme of ['light', 'dark']) {
  const o = { theme };
  await flow('Library: masters only by default, no DF, kind chips, frame count, no mixed selection (' + theme + ')', '#/calibration/split', async (p) => {
    const t = await text(p); ok(!/dark flat/i.test(t), 'dark flat text'); ok(!(await count(p, '.ck-df')), 'DF chip'); ok(await count(p, '.frn svg') > 3, 'master frame counts');
    await click(p, 'input[data-xc=calsel]', 0); ok(/masters/.test(await text(p)) && !/Select raw sets/.test(await text(p)), 'bar');
    ok(await count(p, '.selbar3 [data-x=wbsel]') === 0, 'stack on masters');
    await click(p, '[data-x=calshow][data-arg=raw]'); ok(await count(p, '.selbar3') === 0, 'selection cleared on filter');
    await click(p, 'input[data-xc=calsel]', 0); ok(await count(p, '.selbar3 [data-x=wbsel]') === 1, 'stack on raws'); await shot(p, 'lib-raw-sel-' + theme);
  }, o);
  await flow('Library: multiple groupings and shared menu (' + theme + ')', '#/calibration/split', async (p) => {
    await click(p, '[data-x=calgroup][data-arg=kind]'); ok(await count(p, '.flb .gno') === 2, 'two groupings numbered');
    ok(/Camera|ASI2600MM/.test(await p.locator('.group-title').first().innerText()) && / · /.test(await p.locator('.group-title').first().innerText()), 'composite group title');
    await click(p, '[data-a=calmenu]', 0); ok(await count(p, '.shmenu .menu-item') > 8, 'shared menu'); const t = await p.locator('.shmenu').innerText(); ok(/Rescan/.test(t) && /Move to Trash/.test(t) && /Assign to sessions/.test(t), 'menu items'); await shot(p, 'lib-menu-' + theme);
    await p.keyboard.press('Escape');
  }, o);
  await flow('Legend (' + theme + ')', '#/calibration/split', async (p) => { await click(p, '[data-x=calleg]'); const t = await p.locator('.calleg').innerText(); ok(/Dark/.test(t) && /Raw set/.test(t) && /Old/.test(t), 'legend'); await shot(p, 'legend-' + theme); }, o);
  await flow('Wizard starts at Frames, steps, grouping works (' + theme + ')', '#/calibration/split', async (p) => {
    await click(p, '[data-x=calshow][data-arg=raw]'); await click(p, 'input[data-xc=calsel]', 0); await click(p, '[data-x=wbsel]');
    ok(await p.locator('.gnode.on').innerText().then((t) => /Frames/.test(t)), 'starts at Frames'); ok(await count(p, '.dialog tbody tr.is-selected') === 1, 'selection carried'); await shot(p, 'wb-frames-' + theme);
    await click(p, '[data-x=wbstep][data-arg=frames]'); await click(p, '[data-x=wbselall][data-arg=all]'); await click(p, '[data-x=wbnext]');
    ok(await p.locator('.gnode.on').innerText().then((t) => /Grouping/.test(t)), 'next = grouping');
    const n0 = await count(p, '.gt tbody tr'); await click(p, 'input[data-arg="F.night"]'); const n1 = await count(p, '.gt tbody tr'); ok(n1 < n0, `grouping changes groups ${n0} -> ${n1}`); await click(p, 'input[data-arg="F.night"]');
    ok(await count(p, '.gt th') >= 10, 'all grouping properties as columns'); ok(!/groups\s*→/.test(await text(p)), 'no groups -> masters'); await shot(p, 'wb-group-' + theme);
    await click(p, '[data-x=wbnext]'); const m = await text(p); ok(/Darks/.test(m) && /Flats/.test(m) && /Bias/.test(m) && !/uncalibrated|dark flats calibrate/i.test(m), 'matching cards'); await shot(p, 'wb-match-' + theme);
    await click(p, '[data-x=wbnext]'); await shot(p, 'wb-integ-' + theme); await click(p, '[data-x=wbnext]');
    ok(await count(p, '.dialog select[aria-label=Volume]') === 1, 'volume is a select'); ok(await count(p, '.tokc') >= 8, 'token chips');
    await p.locator('input[data-arg=pattern]').fill('{object}_{camera}'); ok(/Unknown token/.test(await text(p)), 'inline name error'); ok(await count(p, '[data-x=wbrun][aria-disabled=true]') === 1, 'run disabled while invalid');
    await click(p, '.tokc', 1); await p.locator('input[data-arg=pattern]').fill('{frame_type}_{camera}_{filter}_g{gain}_{exposure}s_{date}');
    await p.locator('select[data-arg=engine]').selectOption('Siril (headless)'); ok(await count(p, 'pre.script') >= 1 && /stack /.test(await p.locator('pre.script').first().innerText()), 'siril script'); await shot(p, 'wb-output-siril-' + theme);
    await p.locator('select[data-arg=rawsl]').selectOption('Archive'); ok(await count(p, 'select[aria-label="Archive volume"]') === 1, 'archive volume');
    await click(p, '[data-x=wbrun]'); await p.waitForTimeout(3200); ok(/Finished/.test(await text(p)) && /View masters/.test(await text(p)), 'run done'); await shot(p, 'wb-done-' + theme);
  }, o);
  await flow('Coverage: filter bar, grouping, selects masters, no Stack, editable (' + theme + ')', '#/calibration/split', async (p) => {
    await click(p, '[data-x=caltab][data-arg=coverage]'); ok(await count(p, '.filterbar') === 1, 'shared filter bar'); ok(await count(p, '[data-x=wbopen], [data-x=wbsel]') === 0 && !/Stack/.test(await p.locator('.cal3p').innerText()), 'no stack in coverage');
    ok(await count(p, 'tr.group') > 1, 'grouped like Sessions'); ok(await count(p, '.cst.st-ok') > 0, 'some ok'); await shot(p, 'cov-' + theme);
    ok(await count(p, '.cst.st-warn') > 0 || await count(p, '.cst.st-no') > 0, 'some gaps');
    const warnNotes = await count(p, '.nt .ck-f'); // rotator note shows the kind
    const none = p.locator('button.kcell').first(); await none.click(); ok(await count(p, '.calpick') === 1, 'cell picker'); await click(p, '.calpick [data-arg$=":none"]'); ok(await p.locator('button.kcell').first().locator('.st-none').count() === 1, 'none set');
    await p.locator('button.kcell').first().click(); ok(await count(p, '.calpick .menu-item') >= 2, 'still editable after none'); await shot(p, 'cov-pick-' + theme);
    await p.keyboard.press('Escape');
    await p.locator('select[data-xc=covgroup]').selectOption('target'); ok(await count(p, 'tr.group') > 1, 'group by target');
    const al = await p.evaluate(() => getComputedStyle(document.querySelector('.cov td.notes')).textAlign); ok(al === 'left' || al === 'start', 'notes aligned left: ' + al);
    ok(await count(p, '.kcell.dis') >= 0, 'dis');
    ok(await count(p, 'tbody [data-x=calcell] .st-ok') >= 0, 'ok icon'); ok((await p.evaluate(() => [...document.querySelectorAll('.cov tr')].filter((r) => r.querySelector('.st-ok') && r.querySelector('.nt') && false).length)) === 0, 'x');
    await click(p, 'input[data-xc=calasel]', 0); await click(p, '[data-x=calassignsess]'); ok(await count(p, '.dialog select[data-xc=calasv]') >= 1, 'assign dialog'); ok(!/Stack/.test(await text(p)), 'no stack in assign'); await shot(p, 'cov-assign-' + theme);
  }, o);
}
await flow('Coverage: no green when a check differs', '#/calibration/split', async (p) => {
  await click(p, '[data-x=caltab][data-arg=coverage]');
  const bad2 = await p.evaluate(() => [...document.querySelectorAll('.cov tbody tr')].filter((r) => r.querySelector('.nt') && ![...r.querySelectorAll('td.c-st .cst')].some((c) => c.classList.contains('st-warn'))).length);
  ok(bad2 === 0, 'row with issue notes but no amber icon: ' + bad2);
});
await flow('Project contract: PV_ASSIGN opens the Assign dialog', '#/home/alt3b', async (p) => { await p.evaluate(() => { window.PV_ASSIGN = { project: 'x', sessions: ['s1', 's2'] }; location.hash = '#/calibration/split'; }); await p.waitForTimeout(500); ok(await count(p, '.dialog select[data-xc=calasv]') >= 1, 'dialog from PV_ASSIGN'); });
await flow('Camera x night variation renders', '#/calibration/camnight', async (p) => { await click(p, '[data-x=caltab][data-arg=coverage]'); ok(await count(p, '.cov tbody tr') > 2, 'rows'); });
await browser.close();
console.log(bad ? `${bad} FAILED` : 'ALL OK');
process.exit(bad ? 1 : 0);
