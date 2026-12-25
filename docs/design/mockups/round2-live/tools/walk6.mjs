// Iteration 6 flows: Home alt3b, footer, rearrange, dismiss, Tonight and calendar, moon, Target combobox. Usage: node tools/walk6.mjs
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const flow = async (name, fn, { w = 1280, h = 900, theme = 'light', ls = {} } = {}) => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h } }), errs = [];
  await ctx.addInitScript(([t, o]) => { try { if (!sessionStorage.getItem('init6')) { localStorage.clear(); sessionStorage.setItem('init6', '1'); localStorage.setItem('pv-theme', t); for (const k in o) localStorage.setItem(k, o[k]); } } catch (e) {} }, [theme, ls]);
  const p = await ctx.newPage();
  p.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); }); p.on('pageerror', (e) => errs.push('pageerror ' + e.message));
  try { await p.goto(base + '#/home/alt3b'); await p.waitForSelector('.h6'); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); }
  await ctx.close();
};
const ok = (c, m) => { if (!c) throw new Error(m); };
const txt = (p, s) => p.locator(s).first().innerText();

await flow('route: /#/home opens alt3b, headings and removed copy', async (p) => {
  await p.goto(base + '#/home'); await p.waitForSelector('.h6');
  const t = await p.locator('#stage').innerText();
  ok(/\bTo do\b/.test(t), 'To do'); ok(!/Not in any Project/.test(t), 'old name'); ok(!/lives where/i.test(t), 'slop table'); ok(!/last scan 18:02.*\n.*Library|3 folders/.test(t.replace(/Nothing running · last scan 18:02/, '')), 'links line');
  ok(!(await p.locator('.h5links').count()), 'links line present'); ok(!/sessions to review/.test(t), 'review count');
});
await flow('Projects: cap 4 of 12, See all link, actions on the name line, no date in match line', async (p) => {
  ok((await p.locator('.h6p').count()) === 4, 'rows'); ok(/See all 12 Projects/.test(await txt(p, '.h6sec[data-h6sec=projects] .card3-h')), 'see all');
  const nm = await p.locator('.h6p').first().locator('.row-title').boundingBox(), b = await p.locator('.h6p').first().locator('.h6p-act .btn').first().boundingBox();
  ok(Math.abs((nm.y + nm.height / 2) - (b.y + b.height / 2)) < 24 && b.x > nm.x + 100, 'button on the right of the name');
  const s = await txt(p, '.h6sug'); ok(/^2 sessions match/.test(s) && !/Dec|\d{4}/.test(s), s);
});
await flow('footer: idle shows Nothing running, running replaces it, clean is quiet', async (p) => {
  let f = await txt(p, '.statusbar'); ok(/Nothing running/.test(f), 'idle'); ok(/9 warnings|\d+ warnings/.test(f), 'warnings'); ok(/2 library warnings/.test(f), 'lib warnings'); ok(!/to review/.test(f), 'review');
  await p.evaluate(() => localStorage.setItem('pv-status6', 'run')); await p.reload(); await p.waitForSelector('.h6'); f = await txt(p, '.statusbar'); ok(!/Nothing running/.test(f) && /Importing/.test(f), 'running: ' + f);
  await p.evaluate(() => localStorage.setItem('pv-status6', 'clean')); await p.reload(); await p.waitForSelector('.h6'); f = await txt(p, '.statusbar'); ok(!/warning/.test(f) && /Library/.test(f) && /Nothing running/.test(f), 'clean: ' + f);
});
await flow('rearrange: off by default, menu toggles it, keyboard and buttons move, order persists, Reset', async (p) => {
  ok(!(await p.locator('.h6h').count()), 'handles without mode'); const first = () => p.locator('.h6sec').first().getAttribute('data-h6sec');
  ok((await first()) === 'projects', 'default first');
  await p.click('[data-x=h6menu]'); await p.click('[data-x=h6rearr]'); ok((await p.locator('.h6h').count()) === 4, 'handles');
  await p.focus('[data-h6h=projects]'); await p.keyboard.press('ArrowDown'); await p.waitForTimeout(100); ok((await first()) === 'todo', 'arrow moved');
  ok(await p.evaluate(() => document.activeElement?.dataset.h6h === 'projects'), 'focus stays on handle');
  await p.click('[data-x=h6done]'); ok(!(await p.locator('.h6h').count()), 'handles gone'); await p.reload(); await p.waitForSelector('.h6'); ok((await first()) === 'todo', 'persisted');
  await p.click('[data-x=h6menu]'); await p.click('[data-x=h6reset]'); ok((await first()) === 'projects', 'reset');
  await p.click('[data-x=h6menu]'); await p.click('[data-x=h6rearr]'); await p.click('[data-x=h6mv][data-arg="todo:-1"]'); ok((await first()) === 'todo', 'button moved');
  const a = await p.locator('[data-h6sec=projects] .h6h').getAttribute('aria-label'); ok(/Move Projects/.test(a), 'label');
  const bb = await p.locator('[data-h6sec=projects]').boundingBox(); await p.dragAndDrop('[data-h6h=todo]', '[data-h6sec=projects]', { targetPosition: { x: 40, y: bb.height - 4 } }); await p.waitForTimeout(150); ok((await first()) === 'projects', 'drag moved');
}, { h: 1600 });
await flow('dismiss: hides the suggestion and Add to, Undo, Restore, new match revives', async (p) => {
  ok(/Add to Crab LRGB/.test(await txt(p, '.h6p')), 'add shown'); await p.click('[data-x=h6dismiss][data-arg=m1]'); await p.waitForTimeout(150);
  ok(!/Add to Crab LRGB/.test(await p.locator('#stage').innerText()), 'add hidden'); ok(await p.locator('[data-h6sec=dismissed]').count(), 'dismissed section');
  await p.click('[data-x=h6undo]'); ok(!(await p.locator('[data-h6sec=dismissed]').count()), 'undone'); ok(/Add to Crab LRGB/.test(await txt(p, '.h6p')), 'back');
  await p.click('[data-x=h6dismiss][data-arg=m1]'); await p.reload(); await p.waitForSelector('.h6'); ok(await p.locator('[data-h6sec=dismissed]').count(), 'persisted');
  await p.evaluate(() => localStorage.setItem('pv-home6-new', '1')); await p.reload(); await p.waitForSelector('.h6'); ok(/1 session matches/.test(await txt(p, '.h6sug')), 'revived with the new one only');
  await p.evaluate(() => localStorage.setItem('pv-home6-new', '0')); await p.reload(); await p.waitForSelector('.h6'); await p.click('[data-x=h6restore][data-arg=m1]'); ok(/2 sessions match/.test(await txt(p, '.h6sug')), 'restored');
});
await flow('Tonight: hover and focus show the details popover', async (p) => {
  const row = p.locator('.h6t').first(); await row.hover(); ok(await row.locator('.h6pop').isVisible(), 'hover'); ok(await row.locator('.h6pop svg').count(), 'chart');
  await p.mouse.move(5, 5); ok(!(await row.locator('.h6pop').isVisible()), 'hidden'); await row.focus(); ok(await row.locator('.h6pop').isVisible(), 'focus');
});
await flow('calendar: 7 nights with dots, counters, good nights, popover, month toggle', async (p) => {
  ok((await p.locator('.h6n').count()) === 7, 'seven'); ok((await p.locator('.h6n .h6dots .h6dot').count()) === 84, 'dots'); const g = await p.locator('.h6n.is-good').count(); console.log('     good nights in the week:', g);
  const n = p.locator('.h6n').nth(1); await n.focus(); ok(await n.locator('.h6pop').isVisible(), 'popover'); ok(/Projects good|Good|Fair|Poor/.test(await n.locator('.h6pop').innerText()), 'popover text');
  await p.click('[data-x=h6cal][data-arg=month]'); ok(await p.locator('.h6m').count() >= 28, 'month'); console.log('     good days in month:', await p.locator('.h6m.is-good').count());
  ok(/Fixture/.test(await p.locator('.h6m:not(.is-past):not(.is-out)').first().innerHTML()), 'fixture label');
});
for (const theme of ['light', 'dark']) await flow('moon: full moon is a light disc in ' + theme, async (p) => {
  const r = await p.evaluate(() => { const l = document.querySelector('.h6side .moon .lit, .tonight-lead .moon .lit, .h6n .moon .lit'); const c = getComputedStyle(l).fill.match(/\d+/g).map(Number); return c; });
  ok(r[0] > 200 && r[1] > 200 && r[2] > 190, 'lit ' + r);
  const u = await p.evaluate(() => getComputedStyle(document.querySelector('.moon .unlit')).fill.match(/\d+/g).map(Number)); ok(u[0] < 130, 'unlit ' + u);
}, { theme });
await flow('Target combobox in Edit Project: favourites first, keyboard, ARIA', async (p) => {
  await p.goto(base + '#/editproject/form'); await p.waitForSelector('[data-live=eptq]'); await p.focus('[data-live=eptq]');
  const i = p.locator('[data-live=eptq]'); ok((await i.getAttribute('role')) === 'combobox' && (await i.getAttribute('aria-expanded')) === 'true', 'aria');
  const opts = await p.locator('.tcb [role=option]').allInnerTexts(); ok(/^M 1/.test(opts[0]), 'first is a favourite: ' + opts[0]); const grp = await p.locator('.tcb .tres-grp').allInnerTexts(); ok(grp[0] === 'Favourites' && grp[1] === 'Recent', grp.join());
  await p.keyboard.press('ArrowDown'); ok((await i.getAttribute('aria-activedescendant')).includes('eptq-o-'), 'activedescendant');
  await p.keyboard.type('M 33'); await p.waitForTimeout(150); await p.keyboard.press('Enter'); await p.waitForTimeout(200); ok(await p.locator('.ep-warn').count(), 'M 33 chosen, warning shown');
  const v = await p.locator('[data-live=eptq]').inputValue(); ok(/M 33/.test(v), 'value ' + v);
});
await flow('Target combobox in New Project and Add sessions', async (p) => {
  await p.goto(base + '#/newproject/form'); await p.waitForSelector('[data-live=nptq]'); const o = await p.locator('.tres[role=option]').allInnerTexts(); ok(/^M 1/.test(o[0]), 'np first ' + o[0]);
  await p.goto(base + '#/addsessions/d'); await p.waitForSelector('[data-a=astgt]'); await p.click('[data-a=astgt]'); ok((await p.locator('[data-live=astq]').getAttribute('role')) === 'combobox', 'menu combobox'); ok(/Keep each/.test(await txt(p, '.menu [role=option]')), 'keep first');
});
await flow('1024 px: no horizontal overflow, calendar popover inside window', async (p) => {
  ok(!(await p.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1)), 'overflow'); await p.locator('.h6n').nth(2).hover(); const b = await p.locator('.h6n').nth(2).locator('.h6pop').boundingBox(); ok(b.x >= 0, 'popover x ' + b.x);
}, { w: 1024 });
await browser.close(); console.log(bad ? `${bad} FAILED` : 'ALL OK'); process.exit(bad ? 1 : 0);
