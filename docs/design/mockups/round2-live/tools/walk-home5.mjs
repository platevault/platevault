// Home alternatives walk. Usage: SHOTS=<dir> node tools/walk-home5.mjs
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const out = process.env.SHOTS || '';
let bad = 0;
for (const route of ['dense', '1a', 'alt1', 'alt2', 'alt3', 'alt3b', 'alt4', 'compare']) {
  for (const w of [1024, 1280]) {
    for (const scheme of ['light', 'dark']) {
      const page = await browser.newPage({ viewport: { width: w, height: 800 }, colorScheme: scheme }), errs = [];
      page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
      page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
      page.on('requestfailed', (r) => errs.push('reqfail ' + r.url()));
      await page.goto(base + '#/home/' + route); await page.waitForTimeout(500); if (scheme === 'dark') { await page.locator('#bar a, #bar button').filter({ hasText: /^dark$/ }).first().click(); await page.waitForTimeout(200); }
      const info = await page.evaluate(() => ({ v3: !!document.querySelector('.app.v3'), h5: !!document.querySelector('.h5'), over: document.documentElement.scrollWidth > innerWidth + 1 }));
      const ok = errs.length === 0 && info.v3 && (route.startsWith('alt') || route === 'compare' ? info.h5 : true);
      if (!ok) bad++;
      console.log(ok ? 'ok  ' : 'FAIL', route, w, scheme, JSON.stringify(info), errs.slice(0, 3).join(' | '));
      if (out) await page.screenshot({ path: `${out}/${route}-${w}-${scheme}.png` });
      await page.close();
    }
  }
}
await browser.close();
console.log(bad ? `${bad} failures` : 'all ok');
process.exit(bad ? 1 : 0);
