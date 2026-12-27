// Iteration 9F: Results type gone, Project folder (any folder, guards, remembered default), Link or Copy probe, platform fixtures.
// Routes at 1024 and 1280, light and dark (0 console errors, no overflow), then flows. Usage: node tools/walk9f.mjs [shots]
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const shots = process.argv[2] === 'shots' ? '/home/sjors/unison/platevault/reports/rc4-walk/mockups/round2-live/' : '';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const ok = (c, m) => { if (!c) throw new Error(m); };
const mk = async (w, theme = 'light', fx = 'mac') => {
  const ctx = await browser.newContext({ viewport: { width: w, height: 900 } });
  await ctx.addInitScript(([t, f]) => { try { if (!sessionStorage.getItem('i9f')) { localStorage.clear(); sessionStorage.setItem('i9f', '1'); localStorage.setItem('pv-theme', t); localStorage.setItem('pv-fx', f); } } catch (e) {} }, [theme, fx]);
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  return { page, errs, ctx };
};
const routes = ['#/home/dense', '#/library/folders', '#/settings/library', '#/newproject/form', '#/newproject/target', '#/location/card', '#/picker/compare', '#/pipeline/source', '#/activity/log'];
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const { page, errs, ctx } = await mk(w, theme);
  for (const r of routes) {
    errs.length = 0; await page.goto(base + r); await page.waitForTimeout(300);
    const info = await page.evaluate(() => ({ len: document.getElementById('stage').innerText.length, over: document.documentElement.scrollWidth > innerWidth + 2, res: /\bResults\b/.test(document.getElementById('stage').innerText) && !/3 Results/.test(document.getElementById('stage').innerText), off: [...document.querySelectorAll('#stage .content *, #stage .dialog *')].filter((e) => { const b = e.getBoundingClientRect(); return b.width > 0 && b.right > innerWidth + 1 && !e.closest('.table-wrap'); }).length }));
    if (errs.length || info.len < 40 || info.over || info.off || info.res) { bad++; console.log('FAIL', theme, w, r, JSON.stringify(info), errs.slice(0, 3)); }
  }
  console.log('done', theme, w); await ctx.close();
}
const flow = async (name, route, fn, { w = 1024, theme = 'light', fx = 'mac' } = {}) => {
  const { page: p, errs, ctx } = await mk(w, theme, fx);
  try { await p.goto(base + route); await p.waitForTimeout(350); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); }
  await ctx.close();
};
const click = (p, sel, n = 0) => p.locator(sel).nth(n).click({ timeout: 4000 });
const count = (p, sel) => p.locator(sel).count();
const txt = (p, sel = '.dialog') => p.locator(sel).first().innerText();
/* choose a folder in the simulated system chooser: side place, then each subfolder by name */
const choose = async (p, place, ...subs) => {
  await click(p, '.dialog [data-a=native]'); await p.waitForSelector('.native');
  await p.locator(`.native .side button:has-text("${place}")`).first().click();
  for (const s of subs) await p.locator(`.native .ls button:has-text("${s}")`).first().click();
  await click(p, '.native [data-a=nok]'); await p.waitForTimeout(150);
};
const mode = (p) => p.evaluate(() => [...document.querySelectorAll('.dialog [data-a=npmode]')].map((b) => b.textContent.trim() + ':' + b.getAttribute('aria-pressed') + (b.getAttribute('aria-disabled') ? ':off' : '')).join(','));
const np = (p) => p.evaluate(() => document.querySelector('.dialog').innerText);
for (const theme of ['light', 'dark']) {
  const o = { theme };
  await flow('no Results type: Library groups, Settings types, Add folder roles (' + theme + ')', '#/library/folders', async (p) => {
    ok(!/Results|Projects SSD/.test(await txt(p, '.content')), 'Library mentions Results');
    ok((await count(p, '.lib-card')) === 3, 'folders ' + (await count(p, '.lib-card')));
    await p.goto(base + '#/settings/library'); await p.waitForTimeout(300);
    const opts = await p.locator('select option').allInnerTexts(); ok(!opts.includes('Results'), 'type option');
    ok(/Project folder default/.test(await txt(p, '.content')) && /Projects/.test(await txt(p, '.content')), 'default shown');
    await p.goto(base + '#/location/card'); await p.waitForTimeout(300);
    ok(!/Results/.test(await txt(p)), 'Add folder roles');
  }, o);
  await flow('New Project: default prefilled, no typed path, same volume preselects Link, no chip (' + theme + ')', '#/newproject/form', async (p) => {
    ok(!(await count(p, '.dialog .fp9 input[type=text], .dialog .fp9 input:not([type])')), 'typed input');
    ok(/Projects/.test(await np(p)) && /\/Volumes\/Astro-T7\/Projects/.test(await np(p)), 'prefilled');
    ok((await mode(p)) === 'Link:true,Copy:false', 'mode ' + (await mode(p)));
    ok(!(await count(p, '.dialog .field-msg:has(svg.i-sm) >> text=/Inside|System|Read-only/')), 'guard on default');
    ok(/Same volume/.test(await np(p)), 'relation chip');
    if (shots && theme === 'light') await p.screenshot({ path: shots + 'f9-newproject-default.png' });
  }, o);
  await flow('New Project: other volume, removable, network preselect Copy with one-word chip, Link stays selectable (' + theme + ')', '#/newproject/form', async (p) => {
    await choose(p, 'Home', 'Projects'); ok((await mode(p)) === 'Link:false,Copy:true', 'other volume ' + (await mode(p)));
    ok(/Other volume/.test(await txt(p, '.dialog .field:has([data-a=npmode])')), 'chip Other volume');
    await click(p, '[data-a=npmode][data-arg=link]'); ok((await mode(p)) === 'Link:true,Copy:false', 'link selectable');
    await choose(p, 'Scratch', 'Projects'); ok(/Removable/.test(await np(p)) && (await mode(p)).startsWith('Link:true'), 'removable keeps explicit choice ' + (await mode(p)));
    await p.reload(); await p.waitForTimeout(400);
    await choose(p, 'NAS', 'Astro'); ok((await mode(p)) === 'Link:false,Copy:true' && /Network/.test(await txt(p, '.dialog .field:has([data-a=npmode])')), 'network ' + (await mode(p)));
    if (shots && theme === 'light') await p.screenshot({ path: shots + 'f9-newproject-nas.png' });
  }, o);
  await flow('New Project: guards Inside Library, System, Read-only block Create (' + theme + ')', '#/newproject/target', async (p) => {
    for (const [place, subs, word] of [['Astro-T7', ['Captures'], 'Inside Library'], ['Astro-T7', [], 'Inside Library'], ['Computer', [], 'System'], ['Home', [], 'System'], ['Backup', [], 'Read-only']]) {
      await choose(p, place, ...subs);
      const m = await txt(p, '.dialog .fp9 .field-msg'); ok(m.trim() === word, `${place}/${subs} expected ${word} got "${m}"`);
      ok(!/ [a-z]+ [a-z]+ [a-z]+/i.test(m), 'sentence');
      await click(p, '[data-a=npcreate]'); ok(await count(p, '[data-a=npcreate]'), 'dialog closed on blocked ' + word);
    }
    ok((await count(p, '.dialog .fp9.is-invalid')) === 1, 'red state');
    if (shots && theme === 'light') await p.screenshot({ path: shots + 'f9-newproject-guard.png' });
    await click(p, '.dialog [data-a=native]'); await p.waitForSelector('.native');
    await p.locator('.native .side button:has-text("Computer")').click(); ok(/System/.test(await txt(p, '.native .ft')), 'chooser footer guard');
    if (shots && theme === 'light') await p.screenshot({ path: shots + 'f9-picker-chooser.png' });
  }, o);
  await flow('Windows: symlink right missing, junction possible, no links (' + theme + ')', '#/newproject/form', async (p) => {
    await p.evaluate(() => localStorage.setItem('pv-fx', 'win-nolink')); await p.reload(); await p.waitForTimeout(400);
    ok((await mode(p)) === 'Link:false:off,Copy:true' && /No link rights/.test(await np(p)), 'nolink ' + (await mode(p)));
    await p.locator('[data-a=npmode][data-arg=link]').dispatchEvent('click'); ok((await mode(p)).startsWith('Link:false'), 'disabled link clickable');
    await p.evaluate(() => localStorage.setItem('pv-fx', 'win-junction')); await p.reload(); await p.waitForTimeout(400);
    ok((await mode(p)) === 'Link:true,Copy:false' && /Junction/.test(await np(p)), 'junction ' + (await mode(p)));
    await click(p, '.dialog [data-a=native]'); await p.waitForSelector('.native'); await click(p, '.native [data-a=ncancel]');
  }, o);
  await flow('Default is remembered, shown in Settings, reset when the drive is gone (' + theme + ')', '#/newproject/target', async (p) => {
    await choose(p, 'Scratch', 'Projects');
    await p.fill('[data-chg=npname]', 'Remember me'); await p.press('[data-chg=npname]', 'Tab');
    await click(p, '[data-a=npcreate]'); await p.waitForTimeout(250);
    ok(!(await count(p, '.dialog')), 'created');
    await p.goto(base + '#/settings/library'); await p.waitForTimeout(300);
    ok(/Scratch|Projects/.test(await txt(p, '.fp9')), 'settings default');
    await click(p, '[data-fx=drive-gone]'); await p.waitForTimeout(300);
    ok(/Cleared, drive not connected|None/.test(await txt(p, '.content')), 'cleared ' + (await txt(p, '.fp9')).slice(0, 80));
  }, o);
}
await browser.close();
console.log(bad ? `FAILURES: ${bad}` : 'ALL OK');
process.exit(bad ? 1 : 0);
