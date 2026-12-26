// Iteration 9E: picker, Library, Settings, Activity. Routes at 1024 and 1280, light and dark (0 console errors, no overflow), then flows.
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const ok = (c, m) => { if (!c) throw new Error(m); };
const mk = async (w, theme = 'light') => {
  const ctx = await browser.newContext({ viewport: { width: w, height: 900 } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i9')) { localStorage.clear(); sessionStorage.setItem('i9', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  return { page, errs, ctx };
};
const routes = ['#/library/folders', '#/settings/library', '#/settings/naming', '#/settings/planning', '#/settings/appearance', '#/settings/updates', '#/activity/log', '#/picker/compare', '#/picker/gallery', '#/pipeline/source', '#/location/card', '#/location/field'];
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const { page, errs, ctx } = await mk(w, theme);
  for (const r of routes) {
    errs.length = 0; await page.goto(base + r); await page.waitForTimeout(300);
    const info = await page.evaluate(() => ({ len: document.getElementById('stage').innerText.length, over: document.documentElement.scrollWidth > innerWidth + 2, off: [...document.querySelectorAll('#stage .content *, #stage .dialog *')].filter((e) => { const b = e.getBoundingClientRect(); return b.width > 0 && b.right > innerWidth + 1 && !e.closest('.table-wrap'); }).length }));
    if (errs.length || info.len < 40 || info.over || info.off) { bad++; console.log('FAIL', theme, w, r, JSON.stringify(info), errs.slice(0, 3)); }
  }
  console.log('done', theme, w); await ctx.close();
}
const flow = async (name, route, fn, { w = 1024, theme = 'light' } = {}) => {
  const { page: p, errs, ctx } = await mk(w, theme);
  try { await p.goto(base + route); await p.waitForTimeout(350); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); }
  await ctx.close();
};
const click = (p, sel, n = 0) => p.locator(sel).nth(n).click({ timeout: 4000 });
const count = (p, sel) => p.locator(sel).count();
const txt = (p) => p.evaluate(() => document.getElementById('stage').innerText);
for (const theme of ['light', 'dark']) {
  await flow('picker: no typed path anywhere, chooser sets path + library + options kept (' + theme + ')', '#/picker/compare', async (p) => {
    ok(!(await count(p, '.fp9 input')), 'text input in a picker');
    await click(p, '[data-pk=card] [data-a=native]', 0); await p.waitForSelector('.native');
    ok(/Library/.test(await p.locator('.native .side').innerText()), 'library places');
    await click(p, '.native [data-a=ncd][data-arg="/Volumes/Astro-T7"]'); await click(p, '.native [data-a=nsel]', 0); await click(p, '[data-a=nok]');
    ok(/Astro-T7\/Captures/.test(await p.locator('[data-pk=card]').first().innerText()), 'path set');
    ok(/Captures/.test(await p.locator('[data-pk=card] .fp-chip.lib').first().innerText()), 'library chip');
    const opt = p.locator('[data-pk=card] .fp-opts [data-arg$="|copy"]').first(); await opt.click(); ok((await opt.getAttribute('aria-pressed')) === 'true', 'option');
    await click(p, '[data-a=native]', 6); await p.waitForSelector('.native'); await click(p, '.native [data-a=nsel]', 0); await click(p, '[data-a=nok]');
    ok((await p.locator('[data-pk=card] .fp-opts [data-arg$="|copy"]').first().getAttribute('aria-pressed')) === 'true', 'option kept after new path');
  }, { theme });
  await flow('picker: six layouts, Use this changes the Import source control (' + theme + ')', '#/picker/compare', async (p) => {
    ok((await count(p, '.pk-var')) === 6, 'six layouts'); await click(p, '[data-a=pkuse][data-arg=crumb]'); await p.goto(base + '#/pipeline/source'); await p.waitForTimeout(300);
    ok((await count(p, '[data-pk=crumb]')) === 1, 'import uses crumb'); ok(!(await count(p, '.fp9 input')), 'typed');
  }, { theme });
  await flow('Library: detail per folder, menu, scan, make default, remove + Undo in Activity (' + theme + ')', '#/library/folders', async (p) => {
    const t = await txt(p); ok(/Volume/.test(t) && /Free/.test(t) && /Files/.test(t) && /Last scan/.test(t) && /Access/.test(t) && /Low space/.test(t) && /Read-only/.test(t), 'details');
    ok((await count(p, '.lib-card')) === 5, '5 cards');
    await click(p, "[data-a=e9lm]", 0); await p.waitForSelector(".shmenu"); ok(/Scan now/.test(await p.locator('.shmenu').innerText()), 'menu');
    ok((await p.locator(".shmenu [data-arg=\"libfolder|def\"]").getAttribute("aria-disabled")) === "true", "default already set"); await click(p, ".shmenu [data-arg=\"libfolder|retire\"]"); ok(/Retired/.test(await p.locator(".lib-card").nth(0).innerText()), "retired");
    await click(p, '[data-a=e9scan]', 2); ok(/Running|Scanning/.test(await p.locator('.lib-card').nth(2).innerText()), 'scanning'); await p.waitForTimeout(2200);
    await click(p, '[data-a=e9lm]', 2); await click(p, '.shmenu [data-arg="libfolder|remove"]'); ok((await count(p, '.lib-card')) === 4, 'removed');
    await p.evaluate(() => { location.hash = '#/activity/log'; }); await p.waitForTimeout(300);
    ok(/Library folder removed/.test(await txt(p)), 'logged');
  }, { theme });
  await flow('Settings: sections, template preview + error, planning reset, update check (' + theme + ')', '#/settings/library', async (p) => {
    ok((await count(p, '.set-nav a')) === 5, '5 sections'); ok((await count(p, '.set-tbl select')) === 5, 'type selects');
    await p.goto(base + '#/settings/naming'); await p.waitForTimeout(250);
    const i = p.locator('[data-live=e9tpl][data-arg=Light]'); await i.fill('{target}/{object}/'); ok(/Unknown token/.test(await txt(p)), 'unknown token'); ok((await count(p, '.field.is-invalid')) === 1, 'red field');
    await p.locator('[data-live=e9tpl][data-arg=Light]').fill('{target}/{filter}/{date}/'); await click(p, '[data-a=e9sample][data-arg="No filter"]'); ok(/M31\/2026-10-04\//.test(await txt(p)), 'filter left out');
    await p.goto(base + '#/settings/planning'); await p.waitForTimeout(250);
    ok(/Astronomical/.test(await txt(p)), 'planning'); await p.locator('[data-chg=e9pl][data-arg=alt]').fill('40'); await p.locator('[data-chg=e9pl][data-arg=alt]').press('Enter'); await p.waitForTimeout(200);
    ok((await count(p, '[data-a=e9plrst][data-arg=alt]')) === 1, 'reset shown'); await click(p, '[data-a=e9plrst][data-arg=alt]'); ok((await p.locator('[data-chg=e9pl][data-arg=alt]').inputValue()) === '30', 'reset');
    await p.goto(base + '#/settings/updates'); await p.waitForTimeout(250); await click(p, '[data-a=e9chan][data-arg=Beta]'); await click(p, '[data-a=e9check]'); ok(/available/.test(await txt(p)), 'update found');
    await p.goto(base + '#/settings/appearance'); await p.waitForTimeout(250); ok(/Language/.test(await txt(p)), 'appearance');
  }, { theme });
  await flow('Activity: filter bar, Undo, show more (' + theme + ')', '#/activity/log', async (p) => {
    ok((await count(p, '.act9 tbody tr:not(.group)')) === 12, '12 rows'); await click(p, '[data-a=e9more]'); ok((await count(p, '.act9 tbody tr:not(.group)')) === 16, 'all rows');
    await click(p, '[data-a=e9undo]', 0); ok(/Undone/.test(await txt(p)), 'undone');
    await p.fill('[data-fbin=activity]', 'failed'); await p.waitForTimeout(150); await p.keyboard.press('Enter'); await p.waitForTimeout(200);
    const n = await count(p, '.act9 tbody tr:not(.group)'); ok(n >= 1 && n < 16, 'filtered ' + n);
  }, { theme });
}
console.log(bad ? `${bad} FAILURES` : 'ALL OK');
await browser.close();
process.exit(bad ? 1 : 0);
