import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const base = 'http://127.0.0.1:5189/';
let fails = 0, total = 0;
async function flow(name, url, steps, vp = { width: 1440, height: 900 }) {
  total++;
  const page = await browser.newPage({ viewport: vp });
  const errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  await page.goto(base + url);
  await page.waitForTimeout(200);
  try { await steps(page); } catch (e) { errs.push('step: ' + e.message.split('\n')[0]); }
  if (errs.length) { fails++; console.log('FAIL', name, errs.slice(0, 3)); } else console.log('ok  ', name);
  await page.close();
}
const click = (p, sel, n = 0) => p.locator(sel).nth(n).click({ timeout: 3000 });
const ok = (c, m) => { if (!c) throw new Error(m); };
const depth = (p) => p.locator('.ostack > .dialog').count();

await flow('detail-select-open-back', '#/sessions/night', async (p) => {
  await click(p, 'tr.srow', 1); await p.keyboard.press('Enter'); await p.waitForSelector('.dstrip');
  await click(p, '.crumbs a'); await p.waitForSelector('tr.srow.is-selected');
});
await flow('detail-actions', '#/session/condensed/s1', async (p) => {
  /* 9A: Reject is Mark bad in the Actions menu (key B); Set Target is the picker on the page and key T */
  await click(p, 'button:has-text("Actions")'); await click(p, '.s3menu .menu-item:has-text("Mark bad")'); await p.waitForSelector('.dstrip .status-warn'); await click(p, 'button:has-text("Actions")'); await click(p, '.s3menu .menu-item:has-text("Remove mark")');
  await click(p, '#sec-target [data-tsin]'); await p.waitForSelector('.tsel-pop .tres-list');
});
await flow('detail-open-project', '#/session/condensed/s1', async (p) => { await click(p, 'button:has-text("Open in Project")'); await p.waitForSelector('.tabs'); });
await flow('detail-retire', '#/session/condensed/s2', async (p) => { await click(p, 'button:has-text("Actions")'); await click(p, '.s3menu .menu-item:has-text("Retire")'); await p.waitForSelector('.dstrip .status-quiet'); });
await flow('detail-missing', '#/session/condensed/zzz', async (p) => { await p.waitForSelector('.state-frame'); });
await flow('detail-needs-use', '#/session/needs', async (p) => { await click(p, 'button:has-text("Use M 33")'); });
await flow('detail-prev-next', '#/session/condensed/s1', async (p) => { await click(p, '[data-a=snext4]'); await click(p, '[data-a=sprev4]'); });

await flow('kb-arrows-space-esc', '#/sessions/night', async (p) => {
  await p.keyboard.press('ArrowDown'); await p.keyboard.press('ArrowDown');
  ok((await p.locator('tr.srow.is-selected').count()) === 1, 'one selected');
  await p.keyboard.press(' '); ok((await p.locator('tr.srow.is-selected').count()) === 0, 'space toggles off');
  await p.keyboard.press(' '); await p.keyboard.press('ArrowDown'); await p.keyboard.press('Escape');
  ok((await p.locator('tr.srow.is-selected').count()) === 0, 'esc clears');
});
await flow('bulk-bar-stable', '#/sessions/night', async (p) => {
  const m = () => p.evaluate(() => { const b = document.querySelector('.s3bulk').getBoundingClientRect(), t = document.querySelector('.table-wrap').getBoundingClientRect(); return [b.top, b.height, t.top, t.height]; });
  const a = await m(); await click(p, 'tr.srow', 0); await click(p, 'tr.srow', 3, { modifiers: ['Control'] }); const b = await m();
  ok(JSON.stringify(a) === JSON.stringify(b), 'bar or table moved ' + a + ' / ' + b);
});
await flow('states-sessions', '#/sessions/loading', async (p) => {
  await p.waitForSelector('.skel');
  await p.goto(base + '#/sessions/empty'); await p.waitForSelector('.state-frame.is-empty');
  await p.goto(base + '#/sessions/error'); await click(p, 'button:has-text("Retry")'); await p.waitForSelector('tr.srow');
});
await flow('states-sessions-filter-empty', '#/sessions/night', async (p) => { await p.click('[data-fbin]'); await p.keyboard.type('zzzz'); await p.keyboard.press('Enter'); await click(p, 'button:has-text("Clear filters")'); await p.waitForSelector('tr.srow'); });
await flow('states-import', '#/pipeline/scanning', async (p) => {
  await p.waitForSelector('[role=progressbar]');
  await p.goto(base + '#/pipeline/scanfail'); await p.waitForSelector('.state-frame.is-error');
  await p.goto(base + '#/pipeline/empty'); await p.waitForSelector('.state-frame.is-empty');
  await p.goto(base + '#/pipeline/importing'); await p.waitForSelector('[role=progressbar]');
  await p.goto(base + '#/pipeline/done'); await p.waitForSelector('button:has-text("Open in Sessions")');
});
await flow('import-scan-run', '#/pipeline/source', async (p) => { await click(p, '[data-a=native]'); await click(p, '[data-a=nok]'); await click(p, 'button:has-text("Scan")'); await p.waitForSelector('.stepper .st.now:has-text("Review")', { timeout: 4000 }); });
await flow('import-open-sessions', '#/pipeline/done', async (p) => { await click(p, 'button:has-text("Open in Sessions")'); await p.waitForSelector('tr.srow'); });

await flow('addsessions-group-add', '#/addsessions/d', async (p) => {
  await p.selectOption('select[data-chg=asgroup]', 'night'); await p.waitForSelector('.group-title');
  await click(p, '.dialog-foot .btn-primary'); await p.waitForSelector('.toast');
  ok((await depth(p)) === 0, 'closed');
});
await flow('addsessions-mod-enter', '#/addsessions/a', async (p) => { await p.keyboard.press('Control+Enter'); await p.waitForSelector('.toast'); });
await flow('addsessions-discard', '#/addsessions/a', async (p) => {
  await p.fill('.dialog input[data-chg=search]', 'zzz'); await p.keyboard.press('Escape');
  await p.waitForSelector('text=Discard changes?'); ok((await depth(p)) === 2, 'depth 2');
  await click(p, 'button:has-text("Keep editing")'); ok((await depth(p)) === 1, 'back to 1');
});
await flow('addsessions-empty', '#/addsessions/a', async (p) => { await p.fill('.dialog input[data-chg=search]', 'zzz'); await p.keyboard.press('Tab'); await p.waitForSelector('.dialog .state-frame'); });
await flow('addsessions-from-project', '#/project/tabs', async (p) => { await click(p, 'button:has-text("Add sessions…")', 0); await p.waitForSelector('.ostack .dialog-xl'); await p.keyboard.press('Escape'); ok((await depth(p)) === 0, 'esc closes'); });
await flow('addsessions-target-set', '#/addsessions/d', async (p) => { await click(p, '[data-a=astgt]'); await p.fill('[data-live=astq]', 'M 33'); await click(p, '.tres:has-text("Triangulum")'); await click(p, '[data-a=aspend][data-arg=set]'); await p.waitForSelector('text=(set here)'); });

await flow('editproject-open-save', '#/project/tabs', async (p) => {
  await click(p, 'button:has-text("Edit…")'); await p.waitForSelector('.dialog-l');
  ok(await p.locator('.dialog-foot .btn-primary[aria-disabled=true]').count() === 1, 'save disabled without changes');
  await p.fill('input[data-chg=epname]', 'Crab 2026'); await p.keyboard.press('Tab');
  await click(p, '.dialog-foot .btn-primary'); await p.waitForSelector('.toast:has-text("Crab 2026")');
});
await flow('editproject-draft-restored', '#/project/tabs', async (p) => {
  await click(p, 'button:has-text("Edit…")'); await p.fill('input[data-chg=epname]', 'Draft name'); await p.keyboard.press('Tab');
  await p.keyboard.press('Escape'); ok((await depth(p)) === 0, 'closed without a prompt');
  await click(p, 'button:has-text("Edit…")'); await p.waitForSelector('.draft'); ok((await p.inputValue('input[data-chg=epname]')) === 'Draft name', 'draft value');
  await click(p, '.draft button'); ok((await p.inputValue('input[data-chg=epname]')) === 'Crab LRGB', 'discarded');
});
await flow('editproject-errors', '#/editproject/errors', async (p) => { await p.waitForSelector('.is-invalid'); await click(p, '.dialog-foot .btn-primary'); ok((await depth(p)) === 1, 'stays open'); });
await flow('editproject-goal-add-remove', '#/editproject/form', async (p) => { await p.selectOption('select[data-chg=epgoaladd]', 'Ha'); await p.waitForSelector('.goal-row:has-text("Ha")'); await click(p, '[data-a=epgoalrm][data-arg=Ha]'); });
await flow('editproject-goals-edit', '#/project/tabs', async (p) => { await click(p, 'button:has-text("Edit goals")'); await p.waitForSelector('.dialog-l'); });

await flow('depth-two-filters', '#/pipeline/filters', async (p) => {
  ok((await depth(p)) === 2, 'filters over import is depth 2'); await click(p, '.dialog-back');
  await p.waitForSelector('[aria-label="Save rig"]'); ok((await depth(p)) === 2, 'save rig restored over import');
});
await flow('depth-newproject-import-saverig', '#/newproject/target', async (p) => {
  await click(p, 'button:has-text("Import new sessions")'); await p.waitForSelector('.stepper'); ok((await depth(p)) === 2, 'depth 2');
});
await flow('location-on-stack', '#/location/card', async (p) => { ok((await depth(p)) === 1, 'on the stack'); await p.keyboard.press('Escape'); ok((await depth(p)) === 0, 'esc closes'); });
await flow('width-1024-detail', '#/session/condensed/s1', async (p) => { ok(!(await p.evaluate(() => document.querySelector('.pane').scrollWidth > document.querySelector('.pane').clientWidth + 2)), 'h-overflow'); }, { width: 1024, height: 768 });
await flow('width-1024-addsessions', '#/addsessions/d', async (p) => { const r = await p.evaluate(() => { const d = document.querySelector('.dialog-xl').getBoundingClientRect(); return d.left >= 0 && d.right <= innerWidth; }); ok(r, 'dialog clipped'); }, { width: 1024, height: 768 });
await browser.close();
console.log(fails ? `${fails} of ${total} FAILED` : `ALL ${total} FLOWS OK`);
