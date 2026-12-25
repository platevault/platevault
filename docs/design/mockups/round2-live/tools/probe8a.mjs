import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
for (const w of [600, 760, 800, 900, 1024]) {
  const ctx = await browser.newContext({ viewport: { width: w, height: 900 } }); const p = await ctx.newPage();
  await p.goto('http://127.0.0.1:5189/#/home/alt3b'); await p.waitForSelector('.h6'); await p.waitForTimeout(300);
  console.log(w, await p.evaluate(() => { const r = (s) => document.querySelector(s)?.getBoundingClientRect(); const m = r('.h6main'), sd = r('.h6side'), sb = r('.sidebar'), t = r('.h6p'); return { sb: sb && Math.round(sb.width), main: Math.round(m.width), side: Math.round(sd.width), overlap: m.right > sd.left + 1, tile: t && Math.round(t.width), tileRight: t && Math.round(t.right), sideLeft: Math.round(sd.left), sw: document.documentElement.scrollWidth }; }));
  await ctx.close();
}
await browser.close();
