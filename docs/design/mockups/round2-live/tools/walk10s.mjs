// Iteration 10: Sessions preview pane (1280 px and wider), disabled below.
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/', shots = process.argv[2];
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0; const ok = (c, m) => { if (!c) throw new Error(m); };
for (const theme of ['light', 'dark']) for (const w of [1024, 1280]) {
  const ctx = await browser.newContext({ viewport: { width: w, height: 800 } });
  await ctx.addInitScript(([t]) => { try { if (!sessionStorage.getItem('i10s')) { localStorage.clear(); sessionStorage.setItem('i10s', '1'); localStorage.setItem('pv-theme', t); } } catch (e) {} }, [theme]);
  const p = await ctx.newPage(), errs = []; p.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); }); p.on('pageerror', (e) => errs.push(e.message));
  try {
    await p.goto(base + '#/sessions/flat'); await p.waitForTimeout(400);
    if (w < 1280) { ok((await p.locator('[data-a=s3prev]').getAttribute('aria-disabled')) === 'true', 'disabled'); await p.click('[data-a=s3prev]', { force: true }); ok((await p.locator('.s3prev').count()) === 0, 'no pane'); }
    else {
      await p.click('[data-a=s3prev]'); ok((await p.locator('.s3prev').count()) === 1, 'pane'); await p.click('tr.srow >> nth=0'); await p.waitForTimeout(200);
      ok((await p.locator('.s3prev .fvp').count()) === 1, 'viewer'); const f0 = await p.innerText('.s3prev .fdh'); await p.keyboard.press('j'); await p.waitForTimeout(100); ok((await p.innerText('.s3prev .fdh')) !== f0, 'J steps');
      await p.keyboard.press('g'); ok(/Good/.test(await p.innerText('.s3prev')), 'G marks session'); await p.keyboard.press('b'); ok(/Bad/.test(await p.innerText('.s3prev')), 'B');
      const g = await p.evaluate(() => { const t = document.querySelector('#sess').closest('.table-wrap'); return { clip: t.scrollWidth > t.clientWidth + 2, page: document.documentElement.scrollWidth > innerWidth + 2, pv: document.querySelector('.s3prev').getBoundingClientRect().right <= innerWidth }; });
      ok(!g.clip && !g.page && g.pv, 'geometry ' + JSON.stringify(g)); if (shots) await p.screenshot({ path: `${shots}/sessions-${theme}-${w}.png` });
    }
    ok(!errs.length, 'console ' + errs[0]); console.log('ok  ', theme, w);
  } catch (e) { bad++; console.log('FAIL', theme, w, String(e.message).split('\n')[0]); }
  await ctx.close();
}
console.log(bad ? bad + ' FAILED' : 'ALL OK'); await browser.close(); process.exit(bad ? 1 : 0);
