// Iteration 5 walk: every route (old and new) at 1024 and 1280 px, light and dark, 0 console errors, no page-level horizontal overflow.
// Then the iteration 5 flows. Usage: node tools/walk5.mjs   (SHOTS=<dir> saves screenshots)
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const out = process.env.SHOTS || '';
let bad = 0;
const mk = async (w, h = 800, theme = 'light') => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h } });
  await ctx.addInitScript((t) => { try { localStorage.setItem('pv-theme', t); } catch (e) {} }, theme);
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  page.on('requestfailed', (rq) => errs.push('reqfail ' + rq.url()));
  return { page, errs, ctx };
};
// discover routes from the top bar
const d = await mk(1440);
await d.page.goto(base + '#/home/dense'); await d.page.waitForTimeout(400);
const screens = await d.page.$$eval('#bar .grp:first-of-type a', (as) => as.map((a) => a.getAttribute('href')));
const routes = new Set();
for (const s of screens) { await d.page.goto(base + s); await d.page.waitForTimeout(250); (await d.page.$$eval('#bar a', (as) => as.map((a) => a.getAttribute('href')))).filter((h) => h.startsWith('#/')).forEach((h) => routes.add(h)); }
['#/session/condensed/s1', '#/session/needs', '#/targets/t-m1', '#/targets/simulator', '#/planner/timeline', '#/planner/calendar', '#/planner/monthly', '#/planner/list', '#/calibration/camnight', '#/home/1a', '#/editproject/draft', '#/editproject/errors', '#/addsessions/compare', '#/chips/compare', '#/pipeline/scanning', '#/pipeline/scanfail', '#/pipeline/empty', '#/pipeline/importing', '#/pipeline/done'].forEach((r) => routes.add(r));
await d.ctx.close();
console.log('routes:', routes.size);
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const { page, errs, ctx } = await mk(w, 800, theme);
  for (const r of routes) {
    errs.length = 0;
    await page.goto(base + r); await page.waitForTimeout(350);
    const info = await page.evaluate(() => ({ len: document.getElementById('stage').innerText.length, over: document.documentElement.scrollWidth > innerWidth + 2, th: document.documentElement.className }));
    if (out && (r.includes('compare') || r.includes('session/condensed/s1'))) await page.screenshot({ path: `${out}/${theme}_${w}_${r.replace(/[^a-z0-9]+/gi, '_')}.png` });
    if (errs.length || info.len < 40 || info.over) { bad++; console.log('FAIL', theme, w, r, info.over ? 'h-overflow' : '', info.len, errs.slice(0, 3)); }
  }
  console.log('done', theme, w);
  await ctx.close();
}
// ---------- flows ----------
const flows = [];
const flow = (n, f) => flows.push([n, f]);
const go = async (p, h) => { await p.goto(base + h); await p.reload(); await p.waitForTimeout(400); };
const click = async (p, sel, n = 0) => { const l = p.locator(sel).nth(n); await l.waitFor({ timeout: 3000 }); await l.click(); await p.waitForTimeout(200); };
const has = async (p, sel, min = 1) => { const c = await p.locator(sel).count(); if (c < min) throw new Error(`expected ${sel} x${min}, got ${c}`); };
const text = (p, sel) => p.locator(sel).first().innerText();
flow('Edit Project: State shows Open, Closed, Archived, Trashed', async (p) => { await go(p, '#/editproject/form'); const t = await text(p, '.dialog'); for (const w of ['Open', 'Closed', 'Archived', 'Trashed']) if (!t.includes(w)) throw new Error('missing ' + w); await click(p, '[data-a=epstate][data-arg=Archived]'); await has(p, '[data-a=epstate][data-arg=Archived][aria-pressed=true]'); });
flow('Edit Project: Target change warns with count and consequence', async (p) => { await go(p, '#/editproject/form'); await has(p, '.ep-warn', 0); await p.fill('[data-live=eptq]', 'M 33'); await p.click('.tres:has-text("Triangulum")'); await p.waitForTimeout(200); await has(p, '.ep-warn'); const t = await text(p, '.ep-warn'); if (!/\d+ sessions? in this Project/.test(t) || !/Move out|Set their Target/.test(t)) throw new Error(t); });
flow('Edit Project: save moves sessions out, Undo brings them back', async (p) => { await go(p, '#/project/tabs'); const n0 = await text(p, '.section-head .t-meta'); await click(p, '[data-a=opendlg][data-arg=editproject]'); await p.fill('[data-live=eptq]', 'M 33'); await p.click('.tres:has-text("Triangulum")'); await p.waitForTimeout(150); await click(p, '[data-a=epsave]'); await p.waitForTimeout(250); const t = await text(p, '.toast'); if (!/moved out/.test(t)) throw new Error(t); await click(p, '[data-a=undo5]'); await p.waitForTimeout(250); const head = await text(p, '.app'); if (!/M 1/.test(head)) throw new Error('target not restored'); });
flow('Edit Project: retarget choice sets the Target of the sessions', async (p) => { await go(p, '#/project/tabs'); await click(p, '[data-a=opendlg][data-arg=editproject]'); await p.fill('[data-live=eptq]', 'M 33'); await p.click('.tres:has-text("Triangulum")'); await click(p, '[data-a=epmove][data-arg=retarget]'); await click(p, '[data-a=epsave]'); await p.waitForTimeout(250); const t = await text(p, '.toast'); if (!/set to M 33/.test(t)) throw new Error(t); });
flow('Add sessions: decision record, no variant columns', async (p) => { await go(p, '#/addsessions/compare'); await has(p, '.cmppage'); await has(p, '.cmpcol', 0); });
flow('Add sessions: d opens the dialog, a, b, c redirect to d', async (p) => { for (const v of ['d', 'a', 'b', 'c']) { await go(p, '#/addsessions/' + v); await has(p, '.dialog'); if (!p.url().endsWith('#/addsessions/d')) throw new Error('no redirect ' + p.url()); } });
flow('Chips compare: three themes with measured ratios', async (p) => { await go(p, '#/chips/compare'); await has(p, '.cpanel.theme-light', 20); await has(p, '.cpanel.theme-dark.tuned', 20); const n = await p.locator('.cpanel .cr').evaluateAll((e) => e.filter((x) => /text \d/.test(x.textContent)).length); if (n < 60) throw new Error('measured ' + n); const sum = await text(p, '#chsum'); console.log('   ', sum); });
flow('Chips compare: dark tuned filter chips pass 4.5:1', async (p) => { await go(p, '#/chips/compare'); const bad = await p.locator('.cpanel.tuned .fl').evaluateAll((els) => els.filter((e) => e.parentElement.querySelector('.lowc')?.textContent.includes('text')).length); if (bad) throw new Error(bad + ' tuned chips below 4.5'); });
flow('Session detail: frame actions mark unusable, usable, bulk and Undo', async (p) => { await go(p, '#/session/condensed/s1'); const u0 = await text(p, '.dsec:has(.dframes) .dkw'); await click(p, '[data-a=fmark][data-arg^="bad:0"]'); await p.waitForTimeout(200); const u1 = await text(p, '.dsec:has(.dframes) .dkw'); if (u0 === u1) throw new Error('count unchanged ' + u1); await click(p, '[data-a=undo5]'); await p.waitForTimeout(200); const u2 = await text(p, '.dsec:has(.dframes) .dkw'); if (u2 !== u0) throw new Error(`undo: ${u0} vs ${u2}`); await p.locator('.flist9 summary').click(); await p.locator('[data-chg=fsel]').nth(1).check(); await p.locator('[data-chg=fsel]').nth(3).check(); await p.waitForTimeout(150); await click(p, '.fbar [data-a=fmark][data-arg=bad]'); const u3 = await text(p, '.dsec:has(.dframes) .dkw'); if (u3 === u0) throw new Error('bulk unchanged'); });
/* 9A: Reject is Mark bad (Actions menu or key B) */
flow('Undo: Mark bad (key B) then Ctrl+Z restores', async (p) => { await go(p, '#/session/condensed/s1'); await p.keyboard.press('b'); await has(p, '.dstrip .status-warn'); await p.keyboard.press('Control+z'); await p.waitForTimeout(250); await has(p, '.dstrip .status-warn', 0); });
/* 9A: an automatic association counts as confirmed (D-W124), so there is no Undo of it; Use on a Needs a Target session is undoable */
flow('Session detail: Use confirms and Undo brings Needs a Target back', async (p) => { await go(p, '#/session/needs'); await click(p, '[data-a=confirmone]'); await p.waitForTimeout(200); await has(p, '[data-a=confirmone]', 0); await click(p, '[data-a=undo5]'); await p.waitForTimeout(200); await has(p, '[data-a=confirmone]'); });
flow('Sessions: columns resize by drag, keyboard and reset', async (p) => { await go(p, '#/sessions/night'); await has(p, '#sess .rz', 5); const th = p.locator('#sess thead th').nth(2), w0 = (await th.boundingBox()).width, h = await p.locator('#sess .rz').nth(1).boundingBox(); await p.mouse.move(h.x + 3, h.y + 8); await p.mouse.down(); await p.mouse.move(h.x + 63, h.y + 8, { steps: 4 }); await p.mouse.up(); const w1 = (await th.boundingBox()).width; if (w1 < w0 + 40) throw new Error(`drag ${w0} -> ${w1}`); await p.locator('#sess .rz').nth(1).focus(); await p.keyboard.press('ArrowLeft'); const w2 = (await th.boundingBox()).width; if (!(w2 < w1)) throw new Error('keyboard'); await click(p, '[data-a=status][data-arg=Ready]'); const w3 = (await p.locator('#sess thead th').nth(2).boundingBox()).width; if (Math.abs(w3 - w2) > 2) throw new Error(`kept ${w2} vs ${w3}`); });
flow('Existing: Sessions row select, Targets and Planner still render', async (p) => { await go(p, '#/sessions/night'); await has(p, '#sess tbody tr', 3); await go(p, '#/targets/catalogue'); await has(p, '.tg3'); await go(p, '#/planner/timeline'); await has(p, '.pl3'); });
{
  const { page, errs, ctx } = await mk(1440, 900, 'light');
  for (const [n, f] of flows) { errs.length = 0; try { await f(page); const real = errs.filter((x) => !x.startsWith('reqfail')); if (real.length) throw new Error('console: ' + real[0]); console.log('ok  ', n); } catch (e) { bad++; console.log('FAIL', n, '\n     ', String(e.message).slice(0, 300)); } }
  await ctx.close();
}
await browser.close();
console.log(bad ? `${bad} FAILURES` : 'ALL OK');
process.exit(bad ? 1 : 0);
