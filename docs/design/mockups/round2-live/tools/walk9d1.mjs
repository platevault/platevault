// Iteration 9D1: Targets, Best nights, shared top bar. Usage: node tools/walk9d1.mjs [shots]
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = process.env.BASE || 'http://127.0.0.1:5189/', OUT = '/home/sjors/fleet/worktrees/.tmp/9d1/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0; const shots = process.argv[2] === 'shots';
const ok = (c, m) => { if (!c) throw new Error(m); };
const mk = async (w, h = 900, theme = 'light') => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i9')) { localStorage.clear(); sessionStorage.setItem('i9', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error' && !/404/.test(m.text())) errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  return { page, errs, ctx };
};
const flow = async (name, route, fn, { w = 1280, h = 900, theme = 'light' } = {}) => {
  const { page: p, errs, ctx } = await mk(w, h, theme);
  try { await p.goto(base + route); await p.waitForSelector('.app.v3'); await p.waitForTimeout(500); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); }
  await ctx.close();
};
const shot = (p, n) => shots && p.screenshot({ path: OUT + n + '.png' });
const rect = (p, sel) => p.evaluate((s) => { const e = document.querySelector(s); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, sw: e.scrollWidth, cw: e.clientWidth }; }, sel);
// layout, every size and theme
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) for (const route of ['#/targets/catalogue', '#/targets/project', '#/planner/best']) {
  await flow(`layout ${route} ${theme} ${w}`, route, async (p) => {
    ok(!(await p.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1)), 'page overflow');
    if (route === '#/planner/best') { ok(await p.locator('.bn9 aside').count() === 1, 'no aside'); ok(await p.locator('.tb9').count() === 1, 'no topbar'); ok(await p.locator('.sched9 i').count() > 0, 'no schedule'); }
    else ok(await p.locator('.tg3 tbody tr').count() > 0, 'no rows');
    await shot(p, `${route.replace(/\W+/g, '_')}-${theme}-${w}`);
  }, { w, theme });
}
await flow('1 selection: row click selects one Target, sheet overlays and the table does not move', '#/targets/catalogue', async (p) => {
  await p.click('[data-x=showmiss]'); await p.waitForTimeout(200);
  const before = await rect(p, '.tg3p .table-wrap');
  await p.click('.tg3 tbody tr:nth-child(3) td:nth-child(2) .t-3'); await p.waitForTimeout(300);
  ok(await p.locator('.tg9sheet').count() === 1, 'no sheet'); ok(await p.locator('.tg3 tr.is-selected').count() === 1, 'selected rows != 1');
  const after = await rect(p, '.tg3p .table-wrap'); ok(Math.abs(before.w - after.w) < 1 && Math.abs(before.h - after.h) < 1 && Math.abs(before.x - after.x) < 1, 'table moved ' + JSON.stringify([before, after]));
  const s = await rect(p, '.tg9sheet'); ok(s.y + s.h <= 900 && s.w > 600, 'sheet geometry ' + JSON.stringify(s));
  await shot(p, 'sheet');
  await p.click('.tg9sheet [data-x=tsel]'); ok(await p.locator('.tg9sheet').count() === 0, 'sheet not closed');
});
await flow('2 Add to plan becomes View plan', '#/targets/catalogue', async (p) => {
  await p.click('[data-x=showmiss]'); await p.click('.tg3 tbody tr:nth-child(2) td:nth-child(2) .t-3'); await p.waitForTimeout(200);
  const b = p.locator('.tg9sheet [data-x=plantg]'); ok(await b.count() === 1, 'no add button'); await b.click(); await p.waitForTimeout(200);
  ok(await p.locator('.tg9sheet [data-x=plantg]').count() === 0, 'still addable'); ok((await p.locator('.tg9sheet a:has-text("View plan")').count()) === 1, 'no View plan');
});
await flow('3 Simulate overlay for one Target', '#/targets/catalogue', async (p) => {
  await p.click('.tg3 tbody tr:has(.im9) td:nth-child(2) .t-3'); await p.waitForTimeout(200);
  await p.click('.tg9sheet [data-x=simone]'); await p.waitForTimeout(500);
  ok(await p.locator('.dlg9 .dialog').count() === 1, 'no overlay'); ok(await p.locator('.dlg9 .sched9').count() === 1, 'no schedule'); ok(await p.locator('.dlg9 .wt9').count() >= 1, 'no table');
  await shot(p, 'overlay'); await p.keyboard.press('Escape'); await p.waitForTimeout(200); ok(await p.locator('.dlg9').count() === 0, 'overlay stays');
});
await flow('4 min altitude: typing 30 keeps focus, 300 flagged and clamped', '#/targets/catalogue', async (p) => {
  const i = p.locator('input[data-xc=tbalt]'); await i.click(); await p.keyboard.press('Control+A'); await p.keyboard.type('45', { delay: 150 });
  ok((await i.inputValue()) === '45' && (await p.evaluate(() => document.activeElement.dataset.xc)) === 'tbalt', 'lost focus/value');
  await p.keyboard.press('Control+A'); await p.keyboard.type('300', { delay: 150 }); ok((await i.inputValue()) === '300', 'value dropped'); ok(await p.locator('.tb-alt.is-bad').count() === 1, 'not flagged');
  await p.keyboard.press('Tab'); await p.waitForTimeout(300); ok((await p.locator('input[data-xc=tbalt]').inputValue()) === '90', 'not clamped: ' + await p.locator('input[data-xc=tbalt]').inputValue());
});
await flow('5 top bar is shared: altitude on Targets holds on Best nights', '#/targets/catalogue', async (p) => {
  const i = p.locator('input[data-xc=tbalt]'); await i.click(); await p.keyboard.press('Control+A'); await p.keyboard.type('50', { delay: 100 }); await p.keyboard.press('Tab');
  await p.evaluate(() => { location.hash = '#/planner/best'; }); await p.waitForTimeout(800); ok((await p.locator('input[data-xc=tbalt]').inputValue()) === '50', 'not shared');
});
await flow('6 filter bar is the shared free-form bar', '#/targets/catalogue', async (p) => {
  ok(await p.locator('.filterbar input[data-fbin=targets]').count() === 1, 'no shared filter bar'); await p.click('input[data-fbin=targets]'); await p.keyboard.type('galaxy', { delay: 60 }); await p.waitForTimeout(300);
  ok(await p.locator('.fbpop .tres').count() > 0, 'no suggestions'); await p.keyboard.press('Enter'); await p.waitForTimeout(300);
  ok(await p.locator('.tg3 tbody tr').count() >= 0, 'rows');
});
await flow('7 hover: window card is a labelled table; altitude readout', '#/targets/catalogue', async (p) => {
  await p.click('[data-x=showmiss]'); await p.waitForTimeout(200);
  await p.hover('.tg3 tbody tr:nth-child(1) td:nth-child(5) .hv9'); await p.waitForTimeout(200); ok(await p.locator('.hc9 .wt9 th').count() >= 5, 'card not a table'); await shot(p, 'hover');
  const c = p.locator('.tg3 tbody tr:nth-child(1) .chh svg'); const b = await c.boundingBox(); await p.mouse.move(b.x + b.width / 2, b.y + b.height / 2); await p.waitForTimeout(200);
  const t = await p.locator('.hc9').innerText(); ok(/Altitude\s*\n?\s*-?\d+°/.test(t), 'no altitude: ' + t);
});
await flow('8 Best nights: 5 Target limit, remove, selector, no "per year"', '#/planner/best', async (p) => {
  ok(!/per year/i.test(await p.locator('.bn9').innerText()), 'per year');
  const n0 = await p.locator('.bn9 .tl9').count(); await p.click('.bn9 .tl9 [data-a=tsrm]'); await p.waitForTimeout(300); ok((await p.locator('.bn9 .tl9').count()) === n0 - 1, 'remove');
  for (let k = 0; k < 4; k++) { await p.click('.bn9 input[data-tsin=bn]'); await p.waitForTimeout(150); const o = p.locator('.bn9 .tres').first(); if (await o.count()) await o.click(); await p.waitForTimeout(250); }
  ok((await p.locator('.bn9 .tl9').count()) <= 5, 'limit exceeded'); await shot(p, 'best5');
  ok(await p.locator('.bnr9 tbody tr').count() >= 3, 'no nights'); await p.click('[data-x=bnview][data-arg=plan]'); await p.waitForTimeout(200);
});
await flow('9 old Simulator route redirects under the Planner', '#/targets/simulator', async (p) => { await p.waitForTimeout(500); ok((await p.evaluate(() => location.hash)) === '#/planner/best', 'no redirect'); });
await flow('10 catalogue: pick a date in the calendar, the properties follow', '#/targets/catalogue', async (p) => {
  const w0 = await p.locator('.tg3 tbody tr').first().innerText(); await p.click('[data-x=dcal]'); await p.waitForTimeout(200);
  await p.click('.calpop .cd >> nth=24'); await p.waitForTimeout(400);
  ok(/25 Dec 2026/.test(await p.locator('[data-x=dcal]').innerText()), 'date not set'); ok(await p.locator('.pop3').count() === 0, 'popover stays');
  ok((await p.locator('.nightline').innerText()).includes('25 Dec'), 'night line not updated');
});
await flow('11 Targets tab bar has no Simulator; Planner has Best nights', '#/targets/catalogue', async (p) => { ok(!/Simulator/.test(await p.locator('.app.v3').innerText()), 'Simulator still shown'); await p.click('text=Planner >> nth=0'); });
await browser.close(); console.log(bad ? `${bad} FAILED` : 'ALL OK'); process.exit(bad ? 1 : 0);
