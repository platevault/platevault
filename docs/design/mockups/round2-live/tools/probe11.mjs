import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const [, , route, w, theme, tab, out] = process.argv;
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const ctx = await browser.newContext({ viewport: { width: +w, height: 800 } });
await ctx.addInitScript(([t]) => { try { localStorage.setItem('pv-theme', t); } catch (e) {} }, [theme]);
const p = await ctx.newPage(); const errs = [];
p.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); }); p.on('pageerror', (e) => errs.push('pageerror ' + e.message));
await p.goto('http://127.0.0.1:5189/' + route); await p.waitForTimeout(600);
if (tab) { await p.click(`[data-a=s11tab][data-arg=${tab}]`); await p.waitForTimeout(400); }
await p.screenshot({ path: out }); console.log('errors', JSON.stringify(errs));
await browser.close();
