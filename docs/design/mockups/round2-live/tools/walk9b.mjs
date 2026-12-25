// Iteration 9B: Projects (sidebar, list, page, New/Edit Project) and Add sessions.
// Routes at 1024 and 1280 px, light and dark: 0 console errors, no page overflow, no clipped text in buttons, chips and menus. Then the flows.
// Usage: node tools/walk9b.mjs
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
const ok = (c, m) => { if (!c) throw new Error(m); };
const mk = async (w, h = 900, theme = 'light') => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i9b')) { localStorage.clear(); sessionStorage.setItem('i9b', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  const page = await ctx.newPage(), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  return { page, errs, ctx };
};
/* text clipped inside a control: a button, chip, token, label or menu item whose content is wider than its box */
const clipped = () => [...document.querySelectorAll('#stage .dialog button, #stage .dialog .tok, #stage .dialog .chip3a, #stage .dialog .lbl, #stage .menu .menu-item, #stage .tgtbar *, #stage .plist .status, #stage .prjhead > *, #stage .nav-sub')].filter((e) => { const b = e.getBoundingClientRect(); return b.width > 0 && getComputedStyle(e).textOverflow !== 'ellipsis' && !e.classList.contains('trunc') && e.scrollWidth > e.clientWidth + 2 && getComputedStyle(e).overflow !== 'visible'; }).map((e) => (e.className || e.tagName) + ':' + e.textContent.trim().slice(0, 30)).slice(0, 3);
const routes = ['#/projects/list', '#/project/tabs/m1', '#/project/tabs/n7000', '#/project/tabs/n6334', '#/newproject/form', '#/newproject/target', '#/editproject/form', '#/editproject/errors', '#/addsessions/d'];
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const { page, errs, ctx } = await mk(w, 800, theme);
  for (const r of routes) {
    errs.length = 0; await page.goto(base + r); await page.waitForTimeout(300);
    const info = await page.evaluate((cf) => ({ len: document.getElementById('stage').innerText.length, over: document.documentElement.scrollWidth > innerWidth + 2, off: [...document.querySelectorAll('#stage .dialog *, #stage .content *')].filter((e) => { const b = e.getBoundingClientRect(); return b.width > 0 && b.right > innerWidth + 1 && !e.closest('.table-wrap'); }).length, clip: eval(cf)() }), '(' + clipped.toString() + ')');
    if (errs.length || info.len < 40 || info.over || info.off || info.clip.length) { bad++; console.log('FAIL', theme, w, r, JSON.stringify(info), errs.slice(0, 3)); }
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
const text = (p, sel = '#stage') => p.locator(sel).first().innerText();
for (const theme of ['light', 'dark']) {
  const o = { theme };
  await flow('Sidebar: selected Project highlighted, last 10 active, no Show more, section folds (' + theme + ')', '#/project/tabs/n7000', async (p) => {
    ok((await p.locator('.nav-sub[aria-current=page]').innerText()).includes('North America'), 'highlight');
    ok(!(await count(p, '.nav-item[aria-current=page]:not(.nav-sub)')), 'Projects row also highlighted');
    ok((await count(p, '.nav-sub')) === 10, 'not 10');
    ok(!(await count(p, '.nav-more')) && !/Show \d+ more/.test(await text(p, '.sidebar')), 'show more');
    await click(p, '[data-a=navcol]'); ok(!(await count(p, '.nav-sub')), 'did not fold');
    await click(p, '[data-a=navcol]'); ok((await count(p, '.nav-sub')) === 10, 'did not unfold');
  }, o);
  await flow('Projects list: select like Sessions, double-click opens, one subtitle, goals per filter, next with rule (' + theme + ')', '#/projects/list', async (p) => {
    const subs = await p.locator('.plist tbody td:nth-child(2) .t-meta').allInnerTexts();
    ok(subs.length === 14 && subs.every((s) => / · /.test(s) && !/panel/.test(s)), 'subtitle ' + subs[1]);
    ok((await count(p, '.plist tbody tr:first-child .pg')) === 4, 'goal per filter');
    ok(/Rule 1 of 4/.test(await p.locator('.plist tbody tr:first-child .nx9').getAttribute('data-tip')), 'next rule tip');
    await click(p, '.plist tbody tr:nth-child(2) td:nth-child(4)'); ok((await count(p, '.plist tr.is-selected')) === 1, 'select');
    await p.locator('.plist tbody tr:nth-child(4) td:nth-child(4)').click({ modifiers: ['Shift'] }); ok((await count(p, '.plist tr.is-selected')) === 3, 'shift range');
    ok(/3 selected/.test(await text(p, '.bulkbar')), 'bulk count');
    await p.locator('.plist tbody tr:nth-child(3) td:nth-child(4)').dblclick(); await p.waitForTimeout(250);
    ok(/#\/project\/tabs\/n6334/.test(p.url()), 'dblclick open ' + p.url());
  }, o);
  await flow('Projects list: shared filter bar, row menu with actions, Trash has Undo (' + theme + ')', '#/projects/list', async (p) => {
    ok(await count(p, '[data-fb] [data-fbin=projects]'), 'shared filter bar');
    await p.fill('[data-fbin=projects]', 'Helix'); await p.waitForTimeout(150); await click(p, '[data-fb] .tres'); await p.waitForTimeout(150);
    ok((await count(p, '.plist tbody tr')) === 1, 'text filter');
    await click(p, '[data-a=fbclear]'); ok((await count(p, '.plist tbody tr')) === 14, 'clear');
    await click(p, '.plist tbody tr:nth-child(2) [data-a=prjmenu]');
    const m = await text(p, '.shmenu');
    for (const w of ['Open', 'Edit', 'Add sessions', 'Plan session', 'Assign calibration', 'Close', 'Archive', 'Move to Trash']) ok(m.includes(w), 'menu lacks ' + w);
    ok(!(await count(p, '.toolbar-actions button:has-text("Edit")')), 'Edit button still in toolbar');
    await click(p, '.shmenu .menu-item:has-text("Move to Trash")'); await p.waitForTimeout(150);
    ok(/Trashed/.test(await text(p, '.plist tbody tr:nth-child(2)')), 'not trashed');
    const t = await text(p, '.toast'); ok(t.length < 30 && !/system trash|records stay/i.test(t), 'toast wording ' + t);
    await click(p, '.toast-undo'); await p.waitForTimeout(150); ok(/Open/.test(await text(p, '.plist tbody tr:nth-child(2)')), 'undo');
  }, o);
  await flow('Project page: one Overview, no tabs, folder read-only, criteria on the shared filter bar, Home moons, labelled stars (' + theme + ')', '#/project/tabs/m1', async (p) => {
    ok(!(await count(p, '.tabs')), 'tabs present');
    const t = await text(p); ok(!/PixInsight found|pending additions only|apply to add files|Apply/i.test(t), 'old folder copy');
    ok((await count(p, '.prjhead .fchip')) === 1 && !(await count(p, '.content input[data-chg=fp]')), 'folder not read-only');
    ok((await count(p, '.section [data-fb] .tok')) === 4, 'criteria tokens');
    ok((await count(p, '.mini-cal svg.moon')) === 21, 'moon per night');
    ok(/Planned/.test(await text(p, '.plan-cal')), 'star legend');
    await click(p, '[data-a=critreset]');
    await click(p, '[data-a=plansess]'); await p.waitForTimeout(400); ok(/#\/planner/.test(p.url()), 'plan session');
  }, o);
  await flow('Project page: session row menu, Remove from Project has Undo, Assign calibration opens Coverage (' + theme + ')', '#/project/tabs/m1', async (p) => {
    const n = await count(p, '.section [data-a=prjsesmenu]'); ok(n > 0, 'no session menus');
    await click(p, '[data-a=prjsesmenu]'); const m = await text(p, '.shmenu'); ok(/Assign calibration/.test(m) && /Remove from Project/.test(m), 'menu');
    await click(p, '.shmenu .menu-item:has-text("Remove from Project")'); await p.waitForTimeout(150);
    ok((await count(p, '.section [data-a=prjsesmenu]')) === n - 1, 'not removed');
    await click(p, '.toast-undo'); await p.waitForTimeout(150); ok((await count(p, '.section [data-a=prjsesmenu]')) === n, 'undo');
    await click(p, '[data-a=assigncal]'); await p.waitForTimeout(400); ok(/#\/calibration/.test(p.url()), 'calibration');
  }, o);
  await flow('New Project: multi-Target selector, generated editable name, location with what is created, Link or Copy, rigs close outside, no slop (' + theme + ')', '#/newproject/target', async (p) => {
    ok((await count(p, '.dialog .tspill')) === 1, 'preset target');
    const n1 = await p.inputValue('[data-chg=npname]'); ok(/^M 1/.test(n1), 'auto name ' + n1);
    await p.locator('[data-tsin=np]').click(); await p.fill('[data-tsin=np]', 'm42'); await p.waitForTimeout(150); await click(p, '.tsel-pop .tres'); await p.waitForTimeout(150);
    ok((await count(p, '.dialog .tspill')) === 2, 'second target ' + (await count(p, '.dialog .tspill')));
    await click(p, '.dialog h2'); const n2 = await p.inputValue('[data-chg=npname]'); ok(/M 1 \+ M 42/.test(n2), 'auto name 2 ' + n2);
    await p.fill('[data-chg=npname]', 'My Project'); await p.press('[data-chg=npname]', 'Tab'); await p.waitForTimeout(100);
    ok((await p.inputValue('[data-chg=npname]')) === 'My Project', 'edited name kept');
    const t = await text(p, '.dialog'); ok(!/Fix the red field|Name the Project|CRAB/i.test(t), 'slop');
    ok(/View/.test(t) && /Processing/.test(t) && /Output/.test(t) && /Link/.test(t) && /Copy/.test(t), 'location and mode');
    ok((await count(p, '.dialog [data-a=native]')) >= 1 && !(await count(p, '[data-a=nploc]')), 'Project folder picker');
    await click(p, '[data-a=npms]'); ok(await count(p, '.ms-list'), 'rigs open'); await click(p, '.dialog-head h2'); ok(!(await count(p, '.ms-list')), 'rigs did not close');
  }, o);
  await flow('New Project: empty submit outlines fields red, no message line (' + theme + ')', '#/newproject/form', async (p) => {
    await click(p, '[data-a=npcreate]'); ok((await count(p, '.dialog .field.is-invalid')) >= 2, 'invalid outline'); ok(!/Fix the red/.test(await text(p, '.dialog-foot')), 'foot slop');
  }, o);
  await flow('Project menu: Edit… opens Edit Project and saves (' + theme + ')', '#/project/tabs/m1', async (p) => {
    ok(!(await count(p, '.toolbar-actions [data-arg=editproject]')), 'Edit button outside the menu');
    await click(p, '.prjhead [data-a=prjmenu]'); await click(p, '.shmenu .menu-item:has-text("Edit")');
    await p.waitForSelector('.dialog [data-chg=epname]'); await p.fill('[data-chg=epname]', 'Crab LRGB 2027'); await p.press('[data-chg=epname]', 'Tab');
    await click(p, '[data-a=epsave]'); await p.waitForTimeout(200); ok(!(await count(p, '.dialog')), 'dialog still open');
    ok(/Crab LRGB 2027/.test(await text(p, '.sidebar')), 'name not saved');
  }, o);
  await flow('Edit Project: folder read-only (' + theme + ')', '#/editproject/form', async (p) => {
    ok((await count(p, '.dialog .fchip')) === 1 && !(await count(p, '.dialog [data-a=native]')), 'folder editable');
  }, o);
  await flow('Add sessions: plain Target toggle (no menu), Group by None or Night, folder and Link or Copy, filter bar kept (' + theme + ')', '#/addsessions/d', async (p) => {
    ok(await count(p, '.dialog .tokbar'), 'token bar gone');
    const g = await p.locator('.as-group button').allInnerTexts(); ok(g.join(',') === 'None,Night', 'group ' + g);
    await click(p, '[data-a=astoggle][data-arg=set]'); ok(!(await count(p, '.menu')), 'menu opened');
    ok((await p.locator('[data-a=astoggle][data-arg=set]').getAttribute('aria-pressed')) === 'true', 'toggle');
    await click(p, '[data-a=astoggle][data-arg=keep]'); ok((await p.locator('[data-a=astoggle][data-arg=keep]').getAttribute('aria-pressed')) === 'true', 'toggle back');
    ok(/Crab LRGB/.test(await text(p, '.destbar')) && (await count(p, '.destbar [data-a=pmode]')) === 2, 'destination');
    await click(p, '.as-group button:has-text("Night")'); ok(await count(p, '.dialog tr.group'), 'night groups');
    await click(p, '[data-a=addsess]'); await p.waitForTimeout(150); ok(/linked/.test(await text(p, '.toast')), 'placed on add');
  }, o);
}
console.log(bad ? `FAILURES: ${bad}` : 'ALL OK');
await browser.close();
process.exit(bad ? 1 : 0);
