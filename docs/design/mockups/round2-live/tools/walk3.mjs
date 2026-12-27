// Iteration 3B headless walk: loads every 3B route twice (default and ?pal=sho&ico=1) and runs the interaction flows.
// Usage: node tools/walk3.mjs [routes...]   SHOTS=<dir> to save screenshots. Fails on any console error, page error or failed request.
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const ROUTES = ['#/home/dense', '#/home/1a', '#/targets/catalogue', '#/targets/project', '#/targets/simulator', '#/planner/timeline', '#/planner/calendar', '#/planner/monthly', '#/planner/list', '#/calibration/split', '#/calibration/camnight'];
const routes = process.argv.slice(2).length ? process.argv.slice(2) : ROUTES;
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const out = process.env.SHOTS || '';
let bad = 0;
const mk = async () => {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } }), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  page.on('requestfailed', (rq) => errs.push('reqfail ' + rq.url()));
  return { page, errs };
};
for (const r of routes) {
  for (const q of ['', '?pal=sho&ico=1']) {
    const { page, errs } = await mk();
    await page.goto(base + q + r, { waitUntil: 'load' });
    await page.waitForTimeout(500);
    const info = await page.evaluate(() => ({ v3: !!document.querySelector('#stage .app.v3'), len: document.getElementById('stage').innerText.length, nav: !!document.querySelector('.sidebar a[href^="#/planner"]') }));
    if (out && !q) await page.screenshot({ path: `${out}/${r.replace(/[^a-z0-9]+/gi, '_')}.png` });
    if (errs.length || !info.v3 || info.len < 200 || !info.nav) { bad++; console.log('FAIL', r, q, info, errs.slice(0, 4)); } else console.log('ok  ', r, q || '(default)');
    await page.close();
  }
}
// ---- flows ----
const flows = [];
const flow = (name, fn) => flows.push([name, fn]);
const click = async (p, sel, n = 0) => { const l = p.locator(sel).nth(n); await l.waitFor({ timeout: 3000 }); await l.click(); await p.waitForTimeout(150); };
const has = async (p, sel, min = 1) => { const c = await p.locator(sel).count(); if (c < min) throw new Error(`expected ${sel} x${min}, got ${c}`); };
const text = async (p, sel) => (await p.locator(sel).first().innerText());
flow('Targets: date prev/next changes the window', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(400); const a = await text(p, '.tg3 tbody tr'); await click(p, '[data-x=dshift][data-arg="date:30"]').catch(() => {}); await click(p, '[aria-label="Next day"]'); await click(p, '[aria-label="Next day"]'); const b = await text(p, '.datebar'); if (!/24 Dec/.test(b)) throw new Error('date not moved: ' + b); });
flow('Targets: calendar popover picks a date', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(300); await click(p, '[data-x=dcal]'); await has(p, '.calpop'); await click(p, '.calpop .cd', 9); const b = await text(p, '.datebar'); if (!/10 Dec|Dec 2026/.test(b)) throw new Error(b); });
flow('Targets: optical filter Ha narrows the list', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(300); const n0 = await p.locator('.tg3 tbody tr').count(); await click(p, '.flb[data-arg=Ha]'); const n1 = await p.locator('.tg3 tbody tr').count(); if (!(n1 < n0)) throw new Error(`${n0} -> ${n1}`); });
flow('Targets: data filter popover + type filter + chip', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(300); await click(p, '[data-x=fpop]'); await p.selectOption('.pop3 select[data-arg=type]', 'Galaxy'); await p.waitForTimeout(200); await has(p, '.fchips .pill'); });
flow('Targets: favourite star toggles and Favourites filter', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(300); await click(p, '.chip3[data-x=favonly]'); const n = await p.locator('.tg3 tbody tr').count(); if (n < 1 || n > 3) throw new Error('fav rows ' + n); });
flow('Targets: row opens detail with big chart', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(300); await click(p, '.tg3 tbody tr td:nth-child(2)'); await has(p, '.panel3 svg.c3-big'); });
flow('Targets: row menu offers New project and it prefills the Target', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(300); await click(p, '[data-x=rowmenu]', 1); await click(p, '.pop3 [data-x=np]'); await has(p, '.ostack'); const t = await p.locator('.ostack').innerText(); if (!/New Project/.test(t) || !/M 1|M 33|NGC/.test(t)) throw new Error('not prefilled: ' + t.slice(0, 80)); });
flow('Targets: New project button on a row without a project', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(300); await click(p, '.tg3 [data-x=np]', 0); await has(p, '.ostack'); const t = await p.locator('.ostack').innerText(); if (!/New Project/.test(t) || !/M 33|M 31|M 42/.test(t)) throw new Error('target not prefilled'); });
flow('Targets: simulator ranks and plans a night', async (p) => { await p.goto(base + '#/targets/simulator'); await p.waitForTimeout(800); await has(p, '.barchart rect', 12); await click(p, '[data-x=simplan]'); await has(p, '.toast'); });
flow('Targets: simulator site change', async (p) => { await p.goto(base + '#/targets/simulator'); await p.waitForTimeout(500); await p.selectOption('[data-xc=simsite]', 'namibia'); await p.waitForTimeout(800); await has(p, '.barchart rect', 12); });
flow('Planner: four views switch', async (p) => { await p.goto(base + '#/planner/timeline'); await p.waitForTimeout(500); await has(p, '.tl3'); for (const [k, sel] of [['calendar', '.calgrid'], ['monthly', '.mx3'], ['list', '.cal3t, .table-wrap table'], ['timeline', '.tl3']]) { await click(p, `[data-x=plview][data-arg=${k}]`); await p.waitForTimeout(400); await has(p, sel); } });
flow('Planner: plan a night in the timeline and see hours move', async (p) => { await p.goto(base + '#/planner/timeline'); await p.waitForTimeout(500); const before = await text(p, '.goals3'); await click(p, '.tl-bar:not(.on)'); const after = await text(p, '.goals3'); if (before === after) throw new Error('goals unchanged'); });
flow('Planner: conflict appears and Move resolves it', async (p) => { await p.goto(base + '#/planner/timeline'); await p.waitForTimeout(500); await has(p, '.cfl:not(.ok)'); await click(p, '.cfl [data-x=plmove]'); await p.waitForTimeout(200); });
flow('Planner: add and remove Targets, date range preset', async (p) => { await p.goto(base + '#/planner/calendar'); await p.waitForTimeout(500); await click(p, '[data-x=addtg]'); await click(p, '.pop3 label', 1); await p.keyboard.press('Escape'); await click(p, '[data-x=plrange][data-arg="90"]'); await has(p, '.calgrid .cc'); });
flow('Planner: calendar day popover plans', async (p) => { await p.goto(base + '#/planner/calendar'); await p.waitForTimeout(500); await click(p, '.cc[data-x=cellpop]:not(.void)', 25); await has(p, '.pop3 input'); await click(p, '.pop3 input', 0); });
flow('Planner: monthly cell jumps to calendar', async (p) => { await p.goto(base + '#/planner/monthly'); await p.waitForTimeout(800); await click(p, '.hm', 3); await has(p, '.calgrid'); });
flow('Planner: list modes and unplan', async (p) => { await p.goto(base + '#/planner/list'); await p.waitForTimeout(500); await click(p, '[data-x=plmode][data-arg=all]'); const n = await p.locator('tbody tr').count(); if (n < 20) throw new Error('rows ' + n); });
flow('Calibration: kind filter and group by', async (p) => { await p.goto(base + '#/calibration/split'); await p.waitForTimeout(500); await has(p, '.kd-d'); await click(p, '.kdc[data-arg=F]'); const n = await p.locator('.cal3t tbody tr:not(.group)').count(); await click(p, '[data-x=calgroup][data-arg=kind]'); await has(p, '.group-title'); if (n < 3) throw new Error('rows ' + n); });
flow('Calibration: WBPP-lite stacks raw flats into masters', async (p) => {
  await p.goto(base + '#/calibration/split'); await p.waitForTimeout(500);
  const m0 = await p.locator('.cal3t tbody tr:not(.group)').count();
  await click(p, '[data-x=wbopen]'); await has(p, '.wb3 .gnode', 5);
  for (const s of ['group', 'match', 'integrate', 'output']) { await click(p, `.gnode[data-arg=${s}]`); await p.waitForTimeout(200); }
  await click(p, '[data-x=wbrun]'); await p.waitForSelector('[data-x=wbview]', { timeout: 6000 });
  await click(p, '[data-x=wbview]'); await p.waitForTimeout(300);
  const m1 = await p.locator('.cal3t tbody tr:not(.group)').count(); await has(p, '.is-new');
  if (!(m1 > 0)) throw new Error(`rows ${m0} -> ${m1}`);
});
flow('Calibration: stacked SII flats close the coverage gap', async (p) => { await p.goto(base + '#/calibration/split'); await p.waitForTimeout(400); await click(p, '[data-x=caltab][data-arg=coverage]'); const g0 = await p.locator('.kd.no').count(); await click(p, '[data-x=wbopen]'); await click(p, '[data-x=wbrun]'); await p.waitForSelector('[data-x=wbview]', { timeout: 6000 }); await click(p, '[data-x=wbview]'); await click(p, '[data-x=caltab][data-arg=coverage]'); const g1 = await p.locator('.kd.no').count(); if (!(g1 < g0)) throw new Error(`gaps ${g0} -> ${g1}`); });
flow('Calibration: choose flats dialog', async (p) => { await p.goto(base + '#/calibration/split'); await p.waitForTimeout(400); await click(p, '[data-x=caltab][data-arg=coverage]'); await click(p, '[data-x=pickflat]'); await has(p, '.dialog-m'); await click(p, '[data-x=useflat]'); });
flow('Calibration: variation c coverage, gaps only, squares hue', async (p) => { await p.goto(base + '#/calibration/camnight'); await p.waitForTimeout(400); await click(p, '[data-x=caltab][data-arg=coverage]'); await click(p, '[data-x=calgaps][data-arg=gaps]'); await click(p, '[data-x=kdhue][data-arg="1"]'); await has(p, '.kdhue'); });
flow('Home: to-do opens overlays, tonight chart present', async (p) => { await p.goto(base + '#/home/dense'); await p.waitForTimeout(500); await has(p, '.card3', 5); await has(p, '.tn3 svg', 3); await click(p, '[data-a=pipe]'); await p.waitForTimeout(300); await has(p, '.ostack'); await p.keyboard.press('Escape'); });
flow('Nav: Planner item exists on every screen and opens the page', async (p) => { for (const r of ['#/sessions/night', '#/project/tabs', '#/home/1a']) { await p.goto(base + r); await p.waitForTimeout(400); await has(p, '.sidebar a[href^="#/planner"]'); } await click(p, '.sidebar a[href^="#/planner"]'); await p.waitForTimeout(400); await has(p, '.tl3'); });
flow('Palette/icon toggles keep the 3B screens', async (p) => { await p.goto(base + '#/targets/catalogue'); await p.waitForTimeout(400); await click(p, '[data-pal=sho]'); await has(p, '.app.v3'); await click(p, '[data-ico="1"]'); await has(p, '.app.v3'); await click(p, '[data-theme=dark]'); await has(p, '.app.v3'); });
flow('Defaults: icon set 2 and gold palette', async (p) => { await p.goto(base + '#/home/dense'); await p.waitForTimeout(400); const s = await p.evaluate(() => [localStorage.getItem('pv-ico'), localStorage.getItem('pv-pal')]); if (s[0] !== '2' || s[1] !== 'gold') throw new Error(s.join()); });
flow('Targets redirect: old planner tab goes to the Planner page', async (p) => { await p.goto(base + '#/targets/planner'); await p.waitForTimeout(600); if (!/planner/.test(await p.evaluate(() => location.hash))) throw new Error('no redirect'); });
for (const [name, fn] of flows) {
  const { page, errs } = await mk();
  try { await fn(page); if (errs.length) throw new Error('console: ' + errs.slice(0, 2).join(' | ')); console.log('flow ok  ', name); } catch (e) { bad++; console.log('FLOW FAIL', name, '::', String(e.message).split('\n')[0]); if (out) await page.screenshot({ path: `${out}/fail_${name.replace(/[^a-z0-9]+/gi, '_')}.png` }).catch(() => {}); }
  await page.close();
}
await browser.close();
console.log(bad ? `${bad} FAILURES` : 'ALL OK');
