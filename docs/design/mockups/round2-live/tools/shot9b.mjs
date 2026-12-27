// Iteration 9B helper: screenshots. Usage: node tools/shot9b.mjs <outdir> <width> <theme> name=route ...
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const [out, w, theme, ...rs] = process.argv.slice(2);
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const ctx = await browser.newContext({ viewport: { width: +w, height: 800 } });
await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i9')) { localStorage.clear(); sessionStorage.setItem('i9', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
const page = await ctx.newPage(), errs = [];
page.on('response', (r) => { if (r.status() >= 400) errs.push(r.status() + ' ' + r.url()); });
page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
for (const r of rs) {
  const [n, route] = r.split('=');
  await page.goto(base + route); await page.waitForTimeout(400);
  await page.screenshot({ path: `${out}/${n}-${w}-${theme}.png` });
}
console.log('errors:', errs);
await browser.close();
