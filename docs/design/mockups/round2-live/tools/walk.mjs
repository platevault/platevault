import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const routes = process.argv.slice(2);
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const out = process.env.SHOTS || '';
let bad = 0;
for (const r of routes) {
  for (const q of ['', '?pal=sho&ico=2&evm=b']) {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const errs = [];
    page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
    page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
    page.on('requestfailed', (rq) => errs.push('reqfail ' + rq.url()));
    await page.goto(base + q + r, { waitUntil: 'load' });
    await page.waitForTimeout(250);
    const info = await page.evaluate(() => ({ len: document.getElementById('stage').innerText.length, over: [...document.querySelectorAll('.pane')].some((p) => p.scrollWidth > p.clientWidth + 2) }));
    if (out && !q) await page.screenshot({ path: `${out}/${r.replace(/[^a-z0-9]+/gi, '_')}.png` });
    if (errs.length || info.len < 50) { bad++; console.log('FAIL', r, q, info, errs.slice(0, 4)); } else console.log('ok  ', r, q || '(default)', info.over ? 'h-overflow' : '');
    await page.close();
  }
}
await browser.close();
console.log(bad ? `${bad} FAILURES` : 'ALL OK');
