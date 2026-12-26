import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const base = 'http://127.0.0.1:5189/';
const SHOTS = process.env.SHOTS || '';
let fails = 0;
async function flow(name, url, steps) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errs = [];
  page.on('console', (m) => { if (m.type() === 'error' && !/Failed to load resource/.test(m.text())) errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  page.on('response', (r) => { if (r.status() >= 400) errs.push('HTTP ' + r.status() + ' ' + r.url()); });
  await page.goto(base + url);
  await page.waitForTimeout(200);
  try { await steps(page); } catch (e) { errs.push('step: ' + e.message.split('\n')[0]); }
  await page.waitForTimeout(120);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/f3a_${name}.png` });
  if (errs.length) { fails++; console.log('FAIL', name, errs.slice(0, 3)); } else console.log('ok  ', name);
  await page.close();
}
const click = (p, sel, n = 0, o = {}) => p.locator(sel).nth(n).click({ timeout: 3000, ...o });
const eq = async (p, sel, n, what) => { const c = await p.locator(sel).count(); if (c !== n) throw new Error(`${what || sel}: expected ${n}, got ${c}`); };
const txt = async (p, sel) => (await p.locator(sel).first().innerText()).replace(/\s+/g, ' ');

await flow('sessions-select', '#/sessions/night', async (p) => {
  await click(p, 'tr.srow', 0); await eq(p, 'tr.srow.is-selected', 1);
  await click(p, 'tr.srow', 2, { modifiers: ['Control'] }); await eq(p, 'tr.srow.is-selected', 2);
  await click(p, 'tr.srow', 5, { modifiers: ['Shift'] }); await eq(p, 'tr.srow.is-selected', 4);
  if (!(await txt(p, '.s3bulk .count')).startsWith('4 selected')) throw new Error('count');
  await click(p, '.group input[type=checkbox]', 0);
});
await flow('sessions-open-dbl', '#/sessions/night', async (p) => {
  await click(p, 'tr.srow td:nth-child(3)', 0);
  if (p.url().includes('/session/')) throw new Error('single click opened');
  await p.locator('tr.srow td:nth-child(3)').first().dblclick();
  await p.waitForFunction(() => location.hash.startsWith('#/session/condensed/'));
});
await flow('sessions-enter-open', '#/sessions/night', async (p) => { await click(p, 'tr.srow td:nth-child(3)', 1); await p.keyboard.press('Enter'); await p.waitForFunction(() => location.hash.startsWith('#/session/condensed/')); });
await flow('sessions-bulk-disabled', '#/sessions/night', async (p) => { await eq(p, '.s3bulk [aria-disabled=true]', 10, 'disabled actions'); });
await flow('sessions-set-target', '#/sessions/1c', async (p) => {
  const before = await p.locator('.group-title').allInnerTexts();
  await click(p, 'tr.srow', 0); await click(p, '.s3bulk button:has-text("Set Target")'); await p.waitForSelector('.s3menu input');
  await p.fill('.s3menu input', 'crab'); await p.waitForSelector('.tres:has-text("M 1")');
  await p.fill('.s3menu input', 'rosette'); await click(p, '.tres:has-text("NGC 2244")'); if (await p.locator('.s3menu .twarn').count()) await click(p, '.s3menu [data-a=s3settgt]');
  await p.waitForSelector('.group-title:has-text("NGC 2244")');
});
await flow('sessions-row-menu', '#/sessions/night', async (p) => {
  await click(p, 'tr.srow .c-menu button', 3); await p.waitForSelector('.s3menu');
  await click(p, '.s3menu .menu-item:has-text("Mark good")'); await p.waitForSelector('.toast');
  await click(p, 'tr.srow .c-menu button', 3); await click(p, '.s3menu .menu-item:has-text("Mark bad")'); await p.waitForSelector('tr.is-muted'); await click(p, 'tr.srow .c-menu button', 3); await p.waitForSelector('.s3menu .menu-item:has-text("Remove mark")'); if (await p.locator('.s3menu .menu-item:has-text("Reject")').count()) throw new Error('separate Reject'); await click(p, '.s3menu .menu-item:has-text("Remove mark")'); await eq(p, 'tr.is-muted', 0);
});
await flow('sessions-trash', '#/sessions/flat', async (p) => {
  const n = await p.locator('tr.srow').count();
  await click(p, 'tr.srow', 0); await click(p, '.s3bulk button:has-text("More")'); await click(p, '.s3menu .menu-item:has-text("Move to Trash")');
  await p.waitForSelector('.ostack'); await click(p, '[data-a=s3confirm]'); await eq(p, 'tr.srow', n - 1);
});
await flow('sessions-project', '#/sessions/flat', async (p) => {
  await click(p, 'tr.srow', 7); await click(p, '.s3bulk button:has-text("Add to project")'); await click(p, '.s3menu .menu-item:has-text("North America")'); await p.waitForSelector('tr.srow td:has-text("North America mosaic")');
  await click(p, '.s3bulk button:has-text("Remove from project")'); 
});
await flow('sessions-retire', '#/sessions/flat', async (p) => {
  await click(p, 'tr.srow', 0); await click(p, '.s3bulk button:has-text("More")'); await click(p, '.s3menu .menu-item:has-text("Retire")');
  await eq(p, 'tr.srow', 19); await click(p, '[data-chg=s3showret]'); await eq(p, 'tr.srow', 20); await click(p, 'tr.srow button:has-text("Restore")'); await click(p, '[data-chg=s3showret]'); await eq(p, 'tr.srow', 20);
});
await flow('sessions-group-select', '#/sessions/night', async (p) => { await click(p, 'tr.group .check input', 1); const c = await txt(p, '.s3bulk .count'); if (c.startsWith('0')) throw new Error('group select ' + c); });
await flow('sessions-groupby', '#/sessions/night', async (p) => { await p.selectOption('select[data-chg=s3group]', '1c'); await p.waitForSelector('.group-title:has-text("M 33")'); await eq(p, 'select[data-chg=s3group]', 1); });
await flow('sessions-add-dialog', '#/sessions/night', async (p) => { await click(p, '.s3bulk button:has-text("Add sessions")'); await p.waitForSelector('.dialog-xl'); });
await flow('sessions-group-use', '#/sessions/1c', async (p) => { await click(p, '.group-action button:has-text("Use")', 0); await p.waitForSelector('.toast'); });
await flow('import-source', '#/pipeline/source', async (p) => { await click(p, '[data-a=native]'); await click(p, '[data-a=nok]'); await p.waitForSelector('.fp-meta'); await click(p, 'button:has-text("Scan")'); await p.waitForSelector('.cnts'); });
await flow('import-review-select', '#/pipeline/review', async (p) => {
  await click(p, '.dialog tbody input[type=checkbox]', 0); await p.waitForSelector('.dialog tr.is-muted');
  await click(p, '.dialog thead input[type=checkbox]'); await click(p, '.dialog thead input[type=checkbox]');
  if (await p.locator('.dialog tr.is-muted').count() < 5) throw new Error('select all');
  await click(p, '.dialog thead input[type=checkbox]');
});
await flow('import-rig-flow', '#/pipeline/review', async (p) => {
  await p.waitForSelector('select[data-chg=plrigrow][aria-invalid=true]'); const sel = p.locator('select[data-chg=plrigrow]').nth(7);
  await sel.selectOption('new'); await p.waitForSelector('.ostack .dialog >> nth=1'); await click(p, '[data-a=rigok]'); await eq(p, 'select[data-chg=plrigrow][aria-invalid=true]', 0);
  if (!(await p.locator('select[data-chg=plrigrow]').nth(0).locator('option:has-text("Dwarf 3")').count())) throw new Error('new rig not in the other rows');
});
await flow('import-plan', '#/pipeline/import', async (p) => { await p.waitForSelector('.plan'); await click(p, '[data-a=plmode][data-arg=copy]'); await p.waitForSelector('.chip3a:has-text("GB")'); await click(p, '[data-a=plgo]'); await p.waitForSelector('.prog3a'); });
await flow('import-project', '#/pipeline/project', async (p) => { await p.waitForSelector('.combo-btn'); const d0 = await txt(p, '.combo-btn >> nth=0'); if (!/Crab LRGB/.test(d0)) throw new Error('default Project ' + d0); await click(p, '[data-a=plpgroup][data-arg=session]'); await eq(p, '.combo-btn', 9); await click(p, '.combo-btn', 0); await p.fill('[data-live=plpq]', 'north'); await click(p, '.combo-list .menu-item:has-text("North America")'); await click(p, '.combo-btn', 1); await click(p, '.combo-list .menu-item:has-text("Skip")'); await click(p, '[data-a=plcreate]'); });
await flow('import-source-error', '#/pipeline/source', async (p) => { if (await p.locator('.folder-card input:not([readonly])').count()) throw new Error('typed path still possible'); await p.waitForSelector('.folder-card input[readonly]'); });
await flow('rig-dialog', '#/pipeline/rig', async (p) => { await p.waitForSelector('.dialog'); await click(p, '[data-a=filters]'); await p.waitForSelector('.swatches'); });
await flow('filters-edit', '#/pipeline/filters', async (p) => {
  await click(p, '.sw3a', 4); await click(p, '[data-a=fnew]'); await p.waitForSelector('text=Add as new filter', { state: 'detached' });
  await p.fill('.alias-in', 'Hydrogen beta'); await p.keyboard.press('Tab'); await p.waitForSelector('.pill:has-text("Hydrogen beta")'); await click(p, '[data-a=filtok]');
});
await flow('newproject-target-search', '#/newproject/form', async (p) => {
  await p.fill('[data-live=nptq]', 'orion'); await click(p, '.tres:has-text("M 42")'); await p.waitForSelector('.pill:has-text("M 42")');
  await click(p, '[data-a=npclear]'); await p.fill('[data-live=nptq]', 'm 1'); await click(p, '.tres:has-text("Crab")'); await p.waitForSelector('.np-ses');
  await click(p, '.np-ses-h input'); await p.fill('input[data-chg=npname]', 'Crab 2'); await p.keyboard.press('Tab'); await click(p, '[data-a=npcreate]');
});
await flow('newproject-prefilled', '#/newproject/target', async (p) => { await p.waitForSelector('.pill:has-text("M 1")'); });
await flow('newproject-import-stack', '#/newproject/target', async (p) => { await click(p, 'button:has-text("Import new sessions")'); await p.waitForSelector('.stepper'); await click(p, '.dialog-back'); await p.waitForSelector('.pill:has-text("M 1")'); });
await flow('pv-newproject-global', '#/home/dense', async (p) => { const ok = await p.evaluate(() => window.PV_newProject('n7000')); if (!ok) throw new Error('no'); await p.waitForSelector('.pill:has-text("NGC 7000")'); });
await flow('pv-newproject-global-sessions', '#/sessions/night', async (p) => { await p.evaluate(() => window.PV_newProject('m33')); await p.waitForSelector('.pill:has-text("M 33")'); });
await flow('project-overview', '#/project/tabs', async (p) => { await p.waitForSelector('.plan-grid'); await p.waitForSelector('.mini-cal'); const n = await p.locator('.nextbar').count(); if (n !== 1) throw new Error('nextbar ' + n); });
await flow('project-calibrate-once', '#/project/tabs', async (p) => { await click(p, '.tab:has-text("Calibrate")'); const n = await p.locator('button:has-text("Choose flats")').count(); if (n !== 1) throw new Error('choose flats x' + n); if (await p.locator('.nextbar').count()) throw new Error('nextbar on calibrate'); });
await flow('project-strip-once', '#/project/strip', async (p) => { await click(p, '.tab:has-text("Calibrate")'); const n = await p.locator('button:has-text("Choose flats")').count(); if (n !== 1) throw new Error('choose flats x' + n); });
await flow('project-mode-chip', '#/project/tabs', async (p) => { await click(p, '.tab:has-text("Folder")'); await click(p, '.chip3a .mode'); await p.waitForSelector('.chip3a:has-text("Copy")'); });
await flow('project-remove-session', '#/project/tabs', async (p) => { await click(p, '.tab:has-text("Sessions")'); const n = await p.locator('[data-a=projrm]').count(); await click(p, '[data-a=projrm]', 0); await eq(p, '[data-a=projrm]', n - 1); });
await flow('help-popover', '#/project/tabs', async (p) => { await click(p, '.help', 0); await p.waitForSelector('.popover'); });
await flow('evm-b-mismatch-only', '?evm=b#/sessions/night', async (p) => { await p.waitForSelector('.evs'); });
await browser.close();
console.log(fails ? fails + ' FAILED' : 'ALL FLOWS OK');
