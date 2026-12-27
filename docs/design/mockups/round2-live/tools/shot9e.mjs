// Iteration 9E: screenshots. Usage: node tools/shot9e.mjs <outdir> <route>... [--w=1280] [--dark]
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const args = process.argv.slice(2), out = args[0], routes = args.filter((a, i) => i > 0 && !a.startsWith('--'));
const w = +((args.find((a) => a.startsWith('--w=')) || '--w=1280').slice(4)), dark = args.includes('--dark');
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const ctx = await browser.newContext({ viewport: { width: w, height: 900 } });
await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('s9')) { localStorage.clear(); sessionStorage.setItem('s9', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [dark ? 'dark' : 'light']);
const page = await ctx.newPage(), errs = [];
page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
for (const r of routes) {
  await page.goto('http://127.0.0.1:5189/' + r); await page.waitForTimeout(500);
  await page.screenshot({ path: `${out}/${r.replace(/[#/]+/g, '_')}-${w}${dark ? 'd' : ''}.png`, fullPage: false });
  console.log(r, errs.length ? errs.slice(0, 3) : 'ok'); errs.length = 0;
}
await browser.close();
