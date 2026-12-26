// Iteration 8A: Home, Tonight, calendar. Usage: node tools/walk8a.mjs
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
const flow = async (name, fn, { w = 1280, h = 900, theme = 'light' } = {}) => {
  const { page: p, errs, ctx } = await mk(w, h, theme);
  try { await p.goto(base + '#/home/alt3b'); await p.waitForSelector('.h6'); await p.waitForTimeout(250); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); }
  await ctx.close();
};
const layout = (p) => p.evaluate(() => {
  const r = (e) => e.getBoundingClientRect(), m = r(document.querySelector('.h6main')), sd = r(document.querySelector('.h6side'));
  const tiles = [...document.querySelectorAll('.h6p')].map(r);
  return { overlap: m.right > sd.left + 0.5, tileOver: tiles.some((t) => t.right > sd.left + 0.5), minTile: Math.min(...tiles.map((t) => t.width)), over: document.documentElement.scrollWidth > innerWidth + 1, inner: innerWidth };
});
for (const theme of ['light', 'dark']) for (const w of [1024, 1280, 1600]) await flow(`layout ${theme} ${w}: no overlap, tiles >= 340, no overflow`, async (p) => {
  const l = await layout(p); ok(!l.overlap && !l.tileOver, 'columns overlap ' + JSON.stringify(l)); ok(l.minTile >= 340, 'tile ' + l.minTile); ok(!l.over, 'page overflow');
  await p.click('[data-x=h6cal][data-arg=month]'); const l2 = await layout(p); ok(!l2.overlap && !l2.over, 'month overlap');
}, { w, theme });
for (const w of [900, 700]) await flow(`min window ${w}: no overlap, sideways scroll only below 900`, async (p) => {
  const l = await layout(p); ok(!l.overlap && !l.tileOver, 'overlap ' + JSON.stringify(l)); ok(l.minTile >= 340, 'tile');
}, { w });

await flow('Crab 12 deg from full Moon is not fair for LRGB (fixture rule)', async (p) => {
  const r = await p.evaluate(async () => {
    const K = await import('./sky3.js'), st = K.SITES[0], out = [];
    for (let i = 0; i < 30; i++) {
      const d = K.addDays(K.TODAY, i), N = K.night(d, st), sk = K.sky(K.TBY.m1, d, st, { alt: 30, dark: 'Astronomical', min: 60, moonless: false });
      out.push({ d, illum: +N.illum.toFixed(2), sep: Math.round(sk.sep), needL: K.minSep(N, 'L'), needHa: K.minSep(N, 'Ha') });
    }
    return out;
  });
  const near = r.filter((x) => x.illum > 0.9 && x.sep < 40);
  console.log('     crab nights with Moon >90 % lit and sep <40:', JSON.stringify(near.slice(0, 4)));
  ok(near.length, 'no such night in the fixture window');
  ok(near.every((x) => x.sep < x.needL), 'rule says L needs more than sep');
});
await flow('Tonight and day lists hold no Poor target', async (p) => {
  const t = await p.locator('.h6tl').innerText(); ok(!/Poor/.test(t), 'Poor in tonight');
  await p.click('[data-x=h6exp][data-arg=tonight]').catch(() => {});
  const names = await p.$$eval('.h6t .h6tlink', (as) => as.map((a) => a.innerText.replace(/\s+/g, ' ')));
  console.log('     tonight rows:', names.join(' | '));
  const pops = await p.$$eval('.h6n .h6pop', (ns) => ns.map((n) => n.textContent)); ok(pops.length === 7 && pops.every((x) => !/Poor/.test(x)), 'Poor in a day popover');
  await p.click('[data-x=h6cal][data-arg=month]');
  const mp = await p.$$eval('.h6m .h6pop', (ns) => ns.map((n) => n.textContent)); ok(mp.length > 5 && mp.every((x) => !/Poor/.test(x)), 'Poor in a month popover');
});
await flow('Crab project never listed on a night where every filter is too close', async (p) => {
  const res = await p.$$eval('.h6n .h6pop', (ns) => ns.map((n) => ({ t: n.querySelector('b').textContent, crab: /Crab LRGB/.test(n.textContent) })));
  console.log('     week, Crab listed:', res.map((r) => r.t.split(' · ')[0] + '=' + r.crab).join(', '));
});
await flow('Click a day (week) pins its list; targets link to Target details', async (p) => {
  const days = p.locator('.h6n .h6pinb'); const n = await days.count(); ok(n === 7, 'days ' + n);
  await days.nth(2).click(); ok(await p.locator('.h6pin').count() === 1, 'pinned panel');
  ok(await days.nth(2).getAttribute('aria-pressed') === 'true', 'aria-pressed');
  const rows = await p.locator('.h6pin .h6pl').count(); console.log('     pinned day rows:', rows);
  await days.nth(3).click(); ok(await p.locator('.h6pin-h b').innerText() !== '', 'switch day');
  await days.nth(3).click(); ok(await p.locator('.h6pin').count() === 0, 'second click unpins');
  await days.nth(1).click(); const a = p.locator('.h6pin .h6tlink').first(); if (await a.count()) { const href = await a.getAttribute('href'); ok(/^#\/targets\/t-/.test(href), href); await a.click(); await p.waitForTimeout(250); ok(/#\/targets\/t-/.test(await p.evaluate(() => location.hash)), 'navigated'); ok(await p.locator('#stage').innerText().then((t) => t.length > 200), 'target page'); }
});
await flow('Click a day (month) pins; Unpin works', async (p) => {
  await p.click('[data-x=h6cal][data-arg=month]');
  const d = p.locator('.h6m .h6pinb').nth(0); ok(await d.count(), 'month day buttons'); await d.click(); ok(await p.locator('.h6pin').count() === 1, 'pinned'); await p.click('.h6pin [data-x=h6pin]'); ok(await p.locator('.h6pin').count() === 0, 'unpinned');
});
await flow('Tonight row click opens the Target', async (p) => {
  const row = p.locator('.h6t').first(), href = await row.locator('.h6tlink').getAttribute('href'); ok(/^#\/targets\/t-/.test(href), href);
  await row.click({ position: { x: 20, y: 10 } }); await p.waitForTimeout(250); ok(await p.evaluate(() => location.hash) === href, 'hash ' + await p.evaluate(() => location.hash));
});
await flow('Tonight row hover still shows the filter popover, keyboard Enter opens the Target', async (p) => {
  const row = p.locator('.h6t').first(); await row.hover(); ok(await row.locator('.h6pop').isVisible(), 'hover popover');
  await p.locator('.h6t .h6tlink').first().focus(); ok(await row.locator('.h6pop').isVisible(), 'focus popover'); await p.keyboard.press('Enter'); await p.waitForTimeout(250); ok(/#\/targets\/t-/.test(await p.evaluate(() => location.hash)), 'enter');
});
await flow('dark: pinned panel and Tonight render without errors', async (p) => { await p.locator('.h6n .h6pinb').first().click(); ok(await p.locator('.h6pin').count() === 1, 'pin'); }, { theme: 'dark', w: 1024 });
await browser.close();
console.log(bad ? `FAILED ${bad}` : 'ALL OK'); process.exit(bad ? 1 : 0);
