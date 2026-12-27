// Iteration 8B helper: screenshots of the 8B routes. Usage: node tools/shot8b.mjs <outdir> [width] [theme]
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const out = process.argv[2], w = +(process.argv[3] || 1024), theme = process.argv[4] || 'light';
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const ctx = await browser.newContext({ viewport: { width: w, height: 800 } });
await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i8')) { localStorage.clear(); sessionStorage.setItem('i8', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
const page = await ctx.newPage(), errs = [];
page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
const routes = { sessions: '#/sessions/night', sessions1c: '#/sessions/1c', src: '#/pipeline/source', review: '#/pipeline/review', plan: '#/pipeline/import', done: '#/pipeline/done', project: '#/pipeline/project', rig: '#/pipeline/rig', filters: '#/pipeline/filters', target: '#/targets/t-m1' };
for (const [n, r] of Object.entries(routes)) {
  await page.goto(base + r); await page.waitForTimeout(350);
  await page.screenshot({ path: `${out}/${n}-${w}-${theme}.png` });
  const off = await page.evaluate(() => { const W = innerWidth; return [...document.querySelectorAll('#stage *')].filter((e) => { const r = e.getBoundingClientRect(); return r.width > 0 && r.right > W + 1 && getComputedStyle(e).position !== 'fixed'; }).slice(0, 3).map((e) => e.tagName + '.' + e.className); });
  console.log(n, 'offscreen:', JSON.stringify(off));
}
console.log('errors:', errs);
await browser.close();
