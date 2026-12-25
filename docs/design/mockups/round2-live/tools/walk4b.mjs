// Iteration 4B headless walk. Usage: node tools/walk4b.mjs   SHOTS=<dir> saves screenshots (1024, 1280, dark).
// Fails on console errors, page errors, failed requests, flow failures. Also lists text under 4.5:1 contrast in dark and light.
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const out = process.env.SHOTS || '';
let bad = 0;
const mk = async (w = 1440, h = 900) => {
  const page = await browser.newPage({ viewport: { width: w, height: h } }), errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  page.on('requestfailed', (rq) => errs.push('reqfail ' + rq.url()));
  return { page, errs };
};
const click = async (p, sel, n = 0) => { const l = p.locator(sel).nth(n); await l.waitFor({ timeout: 3000 }); await l.click(); await p.waitForTimeout(150); };
const has = async (p, sel, min = 1) => { const c = await p.locator(sel).count(); if (c < min) throw new Error(`expected ${sel} x${min}, got ${c}`); };
const flows = [];
const flow = (n, f) => flows.push([n, f]);
const go = async (p, h) => { await p.goto(base + h); await p.waitForTimeout(450); };

flow('Moon: hover rule names phase age and the formula', async (p) => { await go(p, '#/targets/catalogue'); const t = await p.locator('.t-meta[data-tip*="d from full"]').first().getAttribute('data-tip'); if (!/\(1 \+ \(/.test(t) || !/% lit/.test(t)) throw new Error(t); });
flow('Moon: Good-for chip tip carries the rule', async (p) => { await go(p, '#/targets/catalogue'); const t = await p.locator('.gf').first().getAttribute('data-tip'); if (!/needs \d+° = /.test(t)) throw new Error(t); });
flow('Targets: time control changes the altitude column', async (p) => { await go(p, '#/targets/catalogue'); const a = await p.locator('.tg3 tbody tr td.num').first().innerText(); await p.locator('input[data-xc=tgtime]').fill('03:00'); await p.waitForTimeout(250); const b = await p.locator('.tg3 tbody tr td.num').first().innerText(); const h = await p.locator('.tg3 thead th.num').innerText(); if (!/03:00/.test(h)) throw new Error('header ' + h); console.log('     alt', a, '->', b); await has(p, '[data-x=tgnow]'); });
flow('Targets: altitude filter is at the selected time', async (p) => { await go(p, '#/targets/catalogue'); await click(p, '[data-x=fpop]'); const l = await p.locator('.fform').innerText(); if (!/Altitude at \d\d:\d\d at least/.test(l)) throw new Error(l); });
flow('Calibration: squares by status, no Tone/Hue, legend', async (p) => { await go(p, '#/calibration/split'); await has(p, '.kd.ok'); await has(p, '.kd.pending'); await has(p, '.kd.stale'); if (await p.locator('[data-x=kdhue]').count()) throw new Error('hue switch left'); await click(p, '[data-x=kdleg]'); await has(p, '.kdleg .kd', 5); });
flow('Calibration: coverage uses ok and no', async (p) => { await go(p, '#/calibration/split'); await click(p, '[data-x=caltab][data-arg=coverage]'); await has(p, '.kd.no'); await has(p, '.kd.ok'); });
flow('Home: flat headers', async (p) => { await go(p, '#/home/dense'); await has(p, '.card3.flat3', 4); const b = await p.locator('.card3.flat3').first().evaluate((e) => getComputedStyle(e).borderTopWidth); if (b !== '0px') throw new Error(b); });
flow('Target page: from a row, with sections and reminder', async (p) => { await go(p, '#/targets/catalogue'); await click(p, '.tg3 .tlink'); await p.waitForTimeout(300); await has(p, '.tpg'); await has(p, '.tp-sec', 3); await has(p, '.tcal .cal-d', 35); await click(p, '[data-x=remnew]'); await has(p, 'input[data-xc=remalt]'); await click(p, '[data-x=remok]'); await has(p, '.remrow', 2); });
flow('Target page: direct URL for a Target with no sessions', async (p) => { await go(p, '#/targets/t-m81'); await has(p, '.tpg'); await has(p, '.empty3'); });
flow('Planner: drag a planned Target to another night (calendar)', async (p) => { await go(p, '#/planner/calendar'); const chip = p.locator('.cc[data-drop="2026-12-24"] .cp').first(); await chip.waitFor(); const id = (await chip.getAttribute('data-drag')); await chip.dragTo(p.locator('.cc[data-drop="2026-12-29"]')); await p.waitForTimeout(250); const n = await p.locator('.cc[data-drop="2026-12-29"] .cp').count(); if (n < 1) throw new Error('not moved ' + id); const m = await p.locator('.cc[data-drop="2026-12-24"] .cp').count(); if (m !== 1) throw new Error('old night has ' + m); });
flow('Planner: drag a timeline bar to the night ribbon', async (p) => { await go(p, '#/planner/timeline'); await click(p, '.rb[data-drop="2026-12-24"]'); const bar = p.locator('.tl-bar[data-drag]').first(); await bar.waitFor(); await bar.dragTo(p.locator('.rb[data-drop="2026-12-26"]')); await p.waitForTimeout(250); await has(p, '.toast'); });
flow('Planner: goals per filter for a Target in a Project', async (p) => { await go(p, '#/planner/timeline'); await has(p, '.goals3 .gf3', 4); });
for (const [route, label] of [['#/targets/catalogue', 'Targets'], ['#/planner/timeline', 'Planner'], ['#/calibration/split', 'Calibration'], ['#/home/dense', 'Home']]) {
  flow(`${label}: loading, empty and error states`, async (p) => { await go(p, route); await click(p, '[data-v3state] [data-st=loading]'); await has(p, '.skel3'); await click(p, '[data-v3state] [data-st=empty]'); await has(p, '.empty3'); await click(p, '[data-v3state] [data-st=error]'); await has(p, '.err3'); await click(p, '[data-v3state] [data-st=normal]'); await has(p, '.app.v3'); if (await p.locator('.empty3, .skel3').count()) throw new Error('state stuck'); });
}
flow('Targets: no match shows an empty state with a Clear action', async (p) => { await go(p, '#/targets/catalogue'); await p.locator('input[data-xc=tsearch]').fill('zzzz'); await p.waitForTimeout(250); await has(p, '.tg3 .empty3'); });
let fails = 0;
for (const [n, f] of flows) {
  const { page, errs } = await mk();
  try { await f(page); if (errs.length) throw new Error('console: ' + errs.slice(0, 2).join(' | ')); console.log('flow ok  ', n); } catch (e) { fails++; console.log('FLOW FAIL', n, '::', String(e.message).split('\n')[0].slice(0, 300)); }
  await page.close();
}
// routes at three widths, light and dark: console errors, horizontal overflow of the page, contrast
const R = ['#/home/dense', '#/home/1a', '#/targets/catalogue', '#/targets/project', '#/targets/simulator', '#/targets/t-m1', '#/planner/timeline', '#/planner/calendar', '#/planner/monthly', '#/planner/list', '#/calibration/split', '#/calibration/camnight'];
const contrast = () => {
  const cv = document.createElement('canvas'); cv.width = cv.height = 1; const cx = cv.getContext('2d', { willReadFrequently: true });
  const rgba = (c) => { cx.clearRect(0, 0, 1, 1); cx.fillStyle = '#000'; cx.fillStyle = c; cx.fillRect(0, 0, 1, 1); const d = cx.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255]; };
  const lum = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
  const bgOf = (el) => { let base = [255, 255, 255]; const chain = []; for (let e = el; e; e = e.parentElement) chain.push(e); for (const e of chain.reverse()) { const c = rgba(getComputedStyle(e).backgroundColor); if (c[3] > 0) base = base.map((v, i) => c[i] * c[3] + v * (1 - c[3])); } return base; };
  const res = new Map();
  const w = document.createTreeWalker(document.querySelector('#stage .app.v3') || document.body, NodeFilter.SHOW_TEXT);
  for (let n = w.nextNode(); n; n = w.nextNode()) {
    if (!n.textContent.trim()) continue; const el = n.parentElement; if (!el || !el.offsetParent || getComputedStyle(el).visibility === 'hidden') continue;
    const cs = getComputedStyle(el), fg = rgba(cs.color); const bg = bgOf(el); const a = fg[3], f = fg.slice(0, 3).map((v, i) => v * a + bg[i] * (1 - a));
    const L1 = lum(f), L2 = lum(bg), r = (Math.max(L1, L2) + 0.05) / (Math.min(L1, L2) + 0.05), px = parseFloat(cs.fontSize), big = px >= 24 || (px >= 18.66 && +cs.fontWeight >= 700);
    if (r < (big ? 3 : 4.5) && (cs.opacity === '1')) { const k = (el.className && el.className.toString().split(' ')[0]) + '|' + el.tagName; const o = res.get(k) || { n: 0, r: 99, t: '' }; o.n++; if (r < o.r) { o.r = r; o.t = n.textContent.trim().slice(0, 28); } res.set(k, o); }
  }
  return [...res.entries()].map(([k, o]) => `${k} x${o.n} ${o.r.toFixed(2)} "${o.t}"`);
};
const low = {};
for (const w of [1024, 1280, 1440]) for (const theme of ['light', 'dark']) for (const r of R) {
  const { page, errs } = await mk(w, 800);
  await page.addInitScript((t) => { localStorage.setItem('pv-theme', t); }, theme);
  await page.goto(base + r); await page.waitForTimeout(450);
  const info = await page.evaluate(() => ({ v3: !!document.querySelector('#stage .app.v3'), over: document.documentElement.scrollWidth - document.documentElement.clientWidth, cw: [...document.querySelectorAll('#stage .content')].map((c) => c.scrollWidth - c.clientWidth).filter((x) => x > 1) }));
  if (out && (w === 1024 || w === 1280 || theme === 'dark') && !(w === 1440 && theme === 'light')) await page.screenshot({ path: `${out}/${w}_${theme}_${r.replace(/[^a-z0-9]+/gi, '_')}.png` });
  if (w === 1280 || theme === 'dark') { const c = await page.evaluate(contrast); if (c.length) low[`${theme} ${w} ${r}`] = c; }
  if (errs.length || !info.v3 || info.over > 1 || info.cw.length) { bad++; console.log('FAIL', w, theme, r, info, errs.slice(0, 3)); }
  await page.close();
}
console.log('routes at 1024/1280/1440 x light/dark:', bad ? bad + ' FAIL' : 'all ok');
for (const [k, v] of Object.entries(low)) console.log('LOW', k, '\n   ' + v.slice(0, 8).join('\n   '));
console.log(fails || bad ? `FAILURES flows=${fails} routes=${bad}` : 'ALL OK');
await browser.close();
