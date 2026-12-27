// Iteration 9A: shared menu, Target selector, filter bar, Sessions, Session detail, table alignment sweep.
// Usage: node tools/walk9a.mjs
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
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
const routes = ['#/sessions/night', '#/sessions/1c', '#/sessions/flat', '#/sessions/empty', '#/sessions/loading', '#/sessions/error', '#/session/condensed/s1', '#/session/needs', '#/session/condensed/s16'];
const ALIGN = [];
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const { page, errs, ctx } = await mk(w, 800, theme);
  for (const r of routes) {
    errs.length = 0; await page.goto(base + r); await page.waitForTimeout(300);
    const info = await page.evaluate(() => ({ len: document.getElementById('stage').innerText.length, over: document.documentElement.scrollWidth > innerWidth + 2, cut: [...document.querySelectorAll('#sess')].some((t) => { const p = t.closest('.table-wrap'); return p.scrollWidth > p.clientWidth + 2; }) }));
    if (errs.length || info.len < 40 || info.over || info.cut) { bad++; console.log('FAIL', theme, w, r, JSON.stringify(info), errs.slice(0, 3)); }
  }
  console.log('done', theme, w); await ctx.close();
}
const flow = async (name, route, fn, { w = 1280, theme = 'light' } = {}) => {
  const { page: p, errs, ctx } = await mk(w, 900, theme);
  try { await p.goto(base + route); await p.waitForTimeout(350); await fn(p); if (errs.length) throw new Error('console: ' + errs[0]); console.log('ok  ', name); }
  catch (e) { bad++; console.log('FAIL', name, '::', String(e.message).split('\n')[0]); }
  await ctx.close();
};
const click = (p, sel, n = 0) => p.locator(sel).nth(n).click({ timeout: 4000 });
const count = (p, sel) => p.locator(sel).count();
const txt = (p, sel) => p.locator(sel).first().innerText();
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const o = { theme, w }, tag = ` (${theme} ${w})`;
  await flow('Menu: hotkeys G / B / U on the selected row, keys shown in the menu' + tag, '#/sessions/flat', async (p) => {
    await click(p, 'tr.srow', 0); await p.keyboard.press('g'); ok(/Good/.test(await txt(p, 'tr.srow')), 'good'); await p.keyboard.press('b'); ok(/Bad/.test(await txt(p, 'tr.srow')), 'bad');
    await p.keyboard.press('u'); ok(!/Bad|Good/.test(await txt(p, 'tr.srow')), 'unmark');
    await click(p, 'tr.srow .c-menu button'); ok((await count(p, '.shmenu kbd')) >= 8, 'keys in menu'); ok(/Mark good/.test(await txt(p, '.shmenu')), 'menu items');
    await p.keyboard.press('Escape'); await click(p, '[data-a=shkeys]'); ok(/Keys on the selected rows/.test(await txt(p, '.shkeys')) && (await count(p, '.shkeys kbd')) >= 8, 'key list');
  }, o);
  await flow('Menu: T opens the Target picker on the row, Enter picks the first match' + tag, '#/sessions/flat', async (p) => {
    await click(p, 'tr.srow', 7); await p.keyboard.press('t'); await p.waitForSelector('.shmenu input'); await p.keyboard.type('helix'); await p.keyboard.press('Enter'); await p.waitForTimeout(200);
    ok(/NGC 7293/.test(await p.locator('tr.srow').nth(7).innerText()), 'target set by keyboard');
  }, o);
  await flow('Needs a Target: no row label, warning in the group, 4/4 never warns, Use + Other' + tag, '#/sessions/night', async (p) => {
    ok(!(await count(p, 'tr.srow .status-warn')), 'row status');
    ok(!/Needs a Target/.test(await txt(p, '#sess tbody')), 'old label');
    const rows = await p.evaluate(() => [...document.querySelectorAll('tr.srow')].map((r) => ({ t: r.querySelector('.evs .cnt')?.textContent, w: !!r.querySelector('.src-ico.warn') })));
    ok(rows.filter((r) => r.t === '4/4' && r.w).length === 0, '4/4 with a warning'); ok(rows.some((r) => r.w), 'some row needs a Target');
    ok((await count(p, '.gwarn')) >= 1 && (await count(p, '.group-action .btn-primary')) >= 1, 'group warning and Use');
    await click(p, '.group-action button:has-text("Other")'); await p.fill('.shmenu input', 'm 42'); await p.waitForTimeout(150); await click(p, '.shmenu .tres', 0); await p.waitForTimeout(200);
    ok(/M 42/.test(await txt(p, '#sess')), 'other Target set');
  }, o);
  await flow('Needs a Target: Use confirms, keeps the Target' + tag, '#/sessions/night', async (p) => {
    const n0 = await count(p, '.gwarn'); await click(p, '.group-action .btn-primary'); await p.waitForTimeout(200); ok((await count(p, '.gwarn')) < n0, 'warning gone');
  }, o);
  await flow('Add to Project skips sessions without a confirmed Target' + tag, '#/sessions/flat', async (p) => {
    const i = await p.evaluate(() => [...document.querySelectorAll('tr.srow')].findIndex((r) => r.querySelector('.src-ico.warn'))); ok(i >= 0, 'needs row');
    await click(p, 'tr.srow', i); await p.keyboard.press('a'); await p.waitForSelector('.shmenu'); ok(/skipped/.test(await txt(p, '.shmenu')), 'skip note'); await click(p, '.shmenu .menu-item:has-text("Crab LRGB")'); await p.waitForSelector('.toast');
    ok(/Nothing added/.test(await txt(p, '.toast')), 'refused');
  }, o);
  await flow('Filter bar: type ha, pick Filter: Ha; token; text; clear' + tag, '#/sessions/flat', async (p) => {
    const n0 = await count(p, 'tr.srow'); await click(p, '[data-fbin]'); await p.keyboard.type('ha'); await p.waitForSelector('.fbpop .tres'); ok(/Ha/.test(await txt(p, '.fbpop')), 'suggest');
    await p.locator('.fbpop .tres:has-text("Filter")').first().click(); await p.waitForTimeout(150);
    const n1 = await count(p, 'tr.srow'); ok(n1 > 0 && n1 < n0 && (await count(p, '.pvfb .tok')) === 1, 'token filters');
    await click(p, '.pvfb .tok'); await p.waitForTimeout(100); ok(/is not/.test(await txt(p, '.pvfb .tok')), 'flip op');
    await click(p, '.pvfb [data-a=fbclear]'); ok((await count(p, 'tr.srow')) === n0, 'clear');
    await click(p, '[data-fbin]'); await p.keyboard.type('target:'); await p.waitForTimeout(100); ok(/M 1/.test(await txt(p, '.fbpop')), 'target values'); await p.keyboard.press('Enter'); await p.waitForTimeout(150);
    ok(/Target/.test(await txt(p, '.pvfb .tok')), 'target token'); await p.keyboard.press('Backspace'); await p.waitForTimeout(100);
    await p.keyboard.type('zzzz'); await p.keyboard.press('Enter'); await p.waitForTimeout(150); ok((await count(p, 'tr.srow')) === 0 && /Clear filters/.test(await txt(p, '#sess')), 'text with no match');
  }, o);
  await flow('Session detail: stepper, Target, calibration change and hover details' + tag, '#/session/condensed/s1', async (p) => {
    ok((await count(p, '.stepper9 li')) === 5, 'stepper'); ok(!/After the Target/.test(await txt(p, '#stage')), 'old step list');
    await click(p, '[data-a=s9cal][data-arg="1"]'); ok((await count(p, '.shmenu [role=menuitemradio]')) === 2 && /Master flat/.test(await txt(p, '.shmenu')), 'flat candidates');
    ok(/rotator/.test(await p.locator('.shmenu [role=menuitemradio]').first().getAttribute('data-tip')), 'hover details'); await click(p, '.shmenu [role=menuitemradio]', 0); await p.waitForTimeout(150);
    ok(!/Not found/.test(await txt(p, '#sec-cal')), 'flat pinned'); ok(/Master flat/.test(await p.locator('#sec-cal tbody tr').nth(1).getAttribute('data-tip')), 'row tip');
    await click(p, '[data-a=s9cal][data-arg="0"]'); await click(p, '.shmenu .menu-item:has-text("No dark")'); ok(/No dark/.test(await txt(p, '#sec-cal')), 'no dark');
  }, o);
  await flow('Session detail: frame viewer arrows and X / V, strip click' + tag, '#/session/condensed/s1', async (p) => {
    await p.click('[data-a=s11tab][data-arg=review]'); await p.waitForTimeout(200); /* iteration 11: the viewer lives on the Review tab */
    ok(/Frame 1 of 5/.test(await txt(p, '.fdet')), 'frame 1'); await p.keyboard.press('ArrowRight'); ok(/Frame 2 of 5/.test(await txt(p, '.fdet')), 'next');
    await p.keyboard.press('x'); ok(/Unusable/.test(await txt(p, '.fbadge')), 'marked unusable'); ok((await count(p, '.fth.bad')) === 2, 'strip shows 2 unusable'); await p.keyboard.press('p'); ok(/Usable/.test(await txt(p, '.fbadge')) && (await count(p, '.fth.bad')) === 1, 'usable');
    await click(p, '.fth', 4); ok(/Frame 5 of 5/.test(await txt(p, '.fdet')), 'strip click'); ok(/\/#\/session|session/.test(p.url()), 'stayed on session');
    await p.keyboard.press('g'); ok(/Good/.test(await txt(p, '.dstrip')), 'session G key on detail');
  }, o);
  await flow('Session detail: several Projects, needs-a-Target session cannot be in one' + tag, '#/session/condensed/s1', async (p) => {
    await click(p, '[data-a=s9proj]'); ok((await count(p, '.menu a.menu-item')) === 2, 'two Projects');
    await p.goto(base + '#/session/needs'); await p.waitForTimeout(300); ok(/Needs a Target/.test(await txt(p, '.stepper9')) && /No Project/.test(await txt(p, '.dstrip')), 'needs session has no Project');
    await click(p, '#sec-target .btn-primary'); await p.waitForTimeout(150); ok(!/Needs a Target/.test(await txt(p, '.stepper9')), 'Use confirms');
    await click(p, '#sec-target [data-tsin]'); await p.keyboard.type('m 42'); await p.waitForTimeout(150); await p.keyboard.press('Enter'); await p.waitForTimeout(200); ok(/M 42/.test(await txt(p, '#sec-target')), 'other Target from detail');
  }, o);
}
/* Alignment sweep over every table in the mock: centred cells that are not icon or status columns are listed, not failed. */
{
  const { page: p, ctx } = await mk(1280, 800, 'light');
  const hashes = ['#/home/alt3b', '#/sessions/night', '#/session/condensed/s1', '#/projects/list', '#/project/tabs', '#/targets/catalogue', '#/targets/planner', '#/targets/t-m1', '#/calibration/split', '#/calibration/camnight', '#/pipeline/review', '#/pipeline/import', '#/pipeline/done', '#/pipeline/project', '#/pipeline/filters', '#/addsessions/d', '#/editproject/form', '#/location/card'];
  for (const h of hashes) {
    await p.goto(base + h); await p.waitForTimeout(250);
    const r = await p.evaluate(() => { const out = []; document.querySelectorAll('table').forEach((t) => { const heads = [...t.querySelectorAll('thead th')]; t.querySelectorAll('tbody tr').forEach((tr, ri) => { if (ri > 5) return; [...tr.children].forEach((td, i) => { const cs = getComputedStyle(td).textAlign, txt = td.innerText.trim(), ico = !txt || /^[\d\s\/]*$/.test('') ; const cls = td.className + ' ' + (heads[i] ? heads[i].className : ''); const plain = txt.replace(/\s/g, ''); if ((cs === 'center') && plain.length > 3 && !/c-ico|c-check|c-menu|c-st/.test(cls)) out.push(`${(heads[i] ? heads[i].innerText.trim() : '?') || '?'}:${cs}`); else if (cs === 'right' && !/num/.test(cls) && plain.length > 3 && !/^[\d.,:%\s hmin×−+-]+$/.test(txt)) out.push(`${(heads[i] ? heads[i].innerText.trim() : '?') || '?'}:right-text`); }); }); }); return [...new Set(out)]; });
    if (r.length) ALIGN.push(h + ' -> ' + r.join(', '));
  }
  await ctx.close();
}
console.log(ALIGN.length ? 'ALIGNMENT (not conforming):\n  ' + ALIGN.join('\n  ') : 'ALIGNMENT: all tables conform');
console.log(bad ? `${bad} FAILED` : 'ALL OK');
await browser.close();
process.exit(bad ? 1 : 0);
