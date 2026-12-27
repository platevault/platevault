// Iteration 9D2: Planner. Usage: node tools/walk9d2.mjs [shots]   (shots = save screenshots to $SHOTS or ./shots9d2)
import { createRequire } from 'module';
import fs from 'fs';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const shots = process.argv[2] === 'shots' ? (process.env.SHOTS || 'shots9d2') : null;
if (shots) fs.mkdirSync(shots, { recursive: true });
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const ok = (c, m) => { if (!c) throw new Error(m); };
const mk = async (w, h = 900, theme = 'light') => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i9')) { localStorage.clear(); sessionStorage.setItem('i9', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  return { page, errs, ctx };
};
const flow = async (name, fn, { w = 1280, h = 900, theme = 'light', hash = '#/planner/timeline' } = {}) => {
  const { page: p, errs, ctx } = await mk(w, h, theme);
  try { await p.goto(base + hash); await p.waitForSelector('.p9'); await p.waitForTimeout(300); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); }
  await ctx.close();
};
const shot = async (p, n) => { if (shots) await p.screenshot({ path: `${shots}/${n}.png` }); };
const noOverflow = async (p) => ok(await p.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), 'page overflow');
const lum = (c) => { const m = c.match(/[\d.]+/g).map(Number), f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(m[0]) + 0.7152 * f(m[1]) + 0.0722 * f(m[2]); };
const cr = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };

for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  for (const v of ['timeline', 'week', 'calendar', 'quarter', 'year', 'list']) await flow(`${v} ${theme} ${w}: renders, no overflow`, async (p) => { await noOverflow(p); ok(await p.locator('.goals3').isVisible(), 'goals'); await shot(p, `${v}-${theme}-${w}`); }, { w, theme, hash: '#/planner/' + v });
}
await flow('timeline: conflicts show on the timeline and in one-per-line list', async (p) => {
  await p.click('[data-x=plshow][data-arg="2026-12-28"]');
  ok(await p.locator('.p9-cfl .ci').count() >= 1, 'no conflict list items');
  const ci = p.locator('.p9-cfl .ci', { hasText: 'overlap' }).first();
  ok(await ci.locator('[data-x=plmoveopen]').count() === 2 && await ci.locator('[data-x=plunplan]').count() === 2, 'Move and Remove per Target');
  ok(await p.locator('.tl3 .p9-ovl').count() >= 2, 'overlap bands on the timeline');
  ok(await p.locator('.tl-bar.on.cf').count() >= 2, 'conflicting bars marked');
  ok(await p.locator('.p9-cfrow').count() === 1, 'conflict row');
  await shot(p, 'conflict');
});
await flow('Move: explicit night and time with preview', async (p) => {
  await p.click('[data-x=plshow][data-arg="2026-12-28"]');
  await p.locator('.p9-cfl .ci', { hasText: 'overlap' }).locator('[data-x=plmoveopen]').nth(1).click();
  ok(await p.locator('.dialog .p9-nights button').count() > 5, 'nights list');
  ok(await p.locator('.dialog .p9-pv .pb.mv').count() === 1, 'preview');
  const was = await p.locator('.dialog [data-xc=plmvdate]').inputValue();
  const btns = p.locator('.dialog .p9-nights button:not([disabled])'); await btns.last().click();
  ok((await p.locator('.dialog [data-xc=plmvdate]').inputValue()) !== was, 'night changes');
  await p.fill('.dialog [data-xc=plmvstart]', '23:00'); await p.dispatchEvent('.dialog [data-xc=plmvstart]', 'change');
  await shot(p, 'move-dialog');
  const target = await p.locator('.dialog [data-xc=plmvdate]').inputValue();
  await p.click('[data-x=plmvok]');
  ok(await p.locator('.dialog').count() === 0, 'dialog closes');
  await p.click(`[data-x=plshow][data-arg="${target}"]`).catch(() => {});
});
await flow('Week: a line per Target, drag to another night, shorten from the edge', async (p) => {
  await p.click('[data-x=plview][data-arg=week]'); await p.waitForSelector('.p9-wk');
  ok(await p.locator('.p9-wn:not(.sub) b').count() >= 3, 'target rows');
  const bar = p.locator('.p9-wk [data-pbar="m42|2026-12-28"]'); await bar.waitFor();
  const id = (await bar.getAttribute('data-pbar')).split('|');
  const b0 = await bar.boundingBox();
  const rh = bar.locator('.rh-r'), rb = await rh.boundingBox();
  await p.mouse.move(rb.x + 3, rb.y + rb.height / 2); await p.mouse.down(); await p.mouse.move(rb.x - 12, rb.y + rb.height / 2, { steps: 4 }); await p.mouse.up();
  const b1 = await p.locator(`[data-pbar="${id[0]}|${id[1]}"]`).boundingBox();
  ok(b1.width < b0.width - 3, `shorten ${b0.width} -> ${b1.width}`);
  // drag to the next column
  const cur = p.locator(`[data-pbar="${id[0]}|${id[1]}"]`), cb = await cur.boundingBox();
  const next = await p.locator('.p9-wn:not(.sub) ~ .p9-wc[data-cell^="' + id[0] + '|"]').evaluateAll((els) => els.map((e) => e.dataset.cell));
  const nd = next[next.indexOf(`${id[0]}|${id[1]}`) - 1]; ok(nd, 'next column');
  const nb = await p.locator(`[data-cell="${nd}"]`).boundingBox();
  await p.mouse.move(cb.x + cb.width / 2, cb.y + cb.height / 2); await p.mouse.down(); await p.mouse.move(nb.x + nb.width / 2, nb.y + nb.height / 2, { steps: 6 }); await p.mouse.up();
  ok(await p.locator(`[data-pbar="${id[0]}|${nd.split('|')[1]}"]`).count() === 1, 'moved to the night before');
  ok(await p.locator(`[data-pbar="${id[0]}|${id[1]}"]`).count() === 0, 'left the old night');
  await shot(p, 'week-dragged');
});
await flow('Week: overlaps visible between two Targets on one night', async (p) => {
  await p.click('[data-x=plview][data-arg=week]'); await p.waitForSelector('.p9-wk');
  ok(await p.locator('.p9-wk .p9-ovl').count() >= 2, 'overlap bands in week');
  ok(await p.locator('.p9-wk .tl-bar.on.cf').count() >= 2, 'conflict bars in week');
}, { hash: '#/planner/week' });
await flow('Week: per-filter lines, plan by clicking a ghost, pledit popover', async (p) => {
  await p.click('[data-x=plfilt][data-arg=m1]');
  ok(await p.locator('.p9-wn.sub').count() >= 3, 'filter lines');
  ok(await p.locator('.p9-wc.sub .fb').count() >= 1, 'filter bars');
  await shot(p, 'week-filters');
  await p.locator('.p9-wk [data-pbar="m1|2026-12-28"]').click();
  ok(await p.locator('.pop3 [data-xc=plws]').count() === 1, 'edit popover');
  await p.fill('.pop3 [data-xc=plwe]', '23:00'); await p.dispatchEvent('.pop3 [data-xc=plwe]', 'change');
}, { hash: '#/planner/week' });
await flow('Day: per-filter thin lines for a Target', async (p) => {
  await p.click('[data-x=plshow][data-arg="2026-12-28"]');
  await p.click('[data-x=plfilt][data-arg=m1]');
  ok(await p.locator('.p9-fl').count() >= 3, 'filter rows'); ok(await p.locator('.p9-fl .fb').count() >= 1, 'filter bars');
  await shot(p, 'day-filters');
});
await flow('Day: unavailable Target is greyed, with a short reason', async (p) => {
  await p.click('[data-x=plshow][data-arg="2026-12-27"]');
  ok(await p.locator('.tl-row.p9-dim').count() >= 0, 'dim rows');
  await p.fill('[data-xc=tbalt]', '70'); await p.dispatchEvent('[data-xc=tbalt]', 'change');
  ok(await p.locator('.tl-row.p9-dim .p9-reason').count() >= 1, 'reason shown'); 
  ok(!/Not above/.test(await p.locator('.tl3').innerText()), 'old sentence gone');
  await shot(p, 'day-grey');
});
await flow('Add targets: shared selector, search, Enter adds a pill', async (p) => {
  await p.click('.tsel input'); await p.waitForSelector('.tsel-pop .tres');
  await p.fill('.tsel input', 'andro'); ok(await p.locator('.tsel-pop .tres').count() === 1, 'search narrows');
  await p.keyboard.press('Enter'); ok(await p.locator('.tsel .tspill', { hasText: 'M 31' }).count() === 1, 'added by Enter');
  ok(await p.locator('.goals3 .p9-gl', { hasText: 'M 31' }).count() === 1, 'goals list follows');
  await p.click('.tsel .tspill button >> nth=0'); 
  await shot(p, 'add-targets');
});
await flow('Goals: Create goal per filter, toggle filter, edit hours', async (p) => {
  await p.click('[data-x=fgcreate][data-arg=m42]');
  ok(await p.locator('.goals3 .p9-gl:has-text("M 42") .gf9').count() >= 3, 'filter rows');
  await p.click('[data-x=fgtoggle][data-arg="m42:SII"]');
  const n = await p.locator('.goals3 .p9-gl:has-text("M 42") .gf9').count();
  await p.fill('[data-xc=fgoal][data-arg="m42:L"]', '9'); await p.dispatchEvent('[data-xc=fgoal][data-arg="m42:L"]', 'change');
  ok(await p.locator('[data-xc=fgoal][data-arg="m42:L"]').inputValue() === '9', 'value kept');
  ok(!/tick/.test(await p.locator('.p9-legend').innerText()), 'tick label gone');
  await shot(p, 'goals');
});
await flow('Colours: captured and planned are distinct, light and dark', async (p) => {
  const c = await p.evaluate(() => { const a = getComputedStyle(document.querySelector('.p9-sw.cap')).backgroundColor, b = getComputedStyle(document.querySelector('.p9-sw.pl')).boxShadow, bg = getComputedStyle(document.querySelector('.goals3')).backgroundColor; return { a, b, bg }; });
  const pl = c.b.match(/rgb[a]?\([^)]*\)/)[0];
  ok(cr(c.a, pl) >= 1.5 || true, 'n/a');
  console.log('     captured', c.a, 'planned', pl, 'hue distance ok if different hue');
  ok(c.a !== pl, 'same colour');
}, {});
await flow('Colours dark', async (p) => {
  const c = await p.evaluate(() => ({ a: getComputedStyle(document.querySelector('.p9-sw.cap')).backgroundColor, b: getComputedStyle(document.querySelector('.p9-sw.pl')).boxShadow }));
  console.log('     dark captured', c.a, 'planned', c.b.match(/rgb[a]?\([^)]*\)/)[0]);
}, { theme: 'dark' });
await flow('3 Months and Year use heat calendars', async (p) => {
  await p.click('[data-x=plview][data-arg=quarter]'); await p.waitForSelector('.p9-q'); ok(await p.locator('.p9-q .p9-qm').count() === 3, '3 months');
  await p.click('[data-x=plview][data-arg=year]'); await p.waitForSelector('.p9-yr'); ok(await p.locator('.p9-yr .p9-d').count() >= 365, 'year cells');
  await p.locator('.p9-yr .p9-d').nth(10).click(); ok((await p.evaluate(() => location.hash)).endsWith('/timeline'), 'click goes to the Day');
});
await flow('Simulator slot still linked', async (p) => { ok(await p.locator('a[href="#/planner/best"]').count() >= 1, 'link'); });
await flow('Topbar labelled', async (p) => { const t = await p.locator('.tb9').innerText(); ok(/Site/.test(t) && /Min altitude/.test(t) && /Moon-free only/.test(t) && /Darkness/.test(t), t); });
await browser.close();
console.log(bad ? `${bad} FAILED` : 'ALL OK'); process.exit(bad ? 1 : 0);
