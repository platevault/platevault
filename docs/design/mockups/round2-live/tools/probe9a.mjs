// Quick probe: node tools/probe9a.mjs '#/sessions/night' [w] [theme]  -> console errors, screenshot to $OUT or /tmp/pv9a.png
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const route = process.argv[2] || '#/sessions/night', w = +(process.argv[3] || 1280), theme = process.argv[4] || 'light';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const ctx = await browser.newContext({ viewport: { width: w, height: 900 } });
await ctx.addInitScript(([t]) => { try { localStorage.setItem('pv-theme', t); } catch (e) {} }, [theme]);
const page = await ctx.newPage(), errs = [];
page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
await page.goto('http://127.0.0.1:5189/' + route); await page.waitForTimeout(500);
await page.screenshot({ path: process.env.OUT || '/local/home/sjors/fleet/worktrees/.tmp/pv9a.png' });
console.log('errors', errs);
await browser.close();
