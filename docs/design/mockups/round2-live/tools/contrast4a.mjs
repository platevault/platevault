/* Dark and light theme contrast (text against the nearest opaque background) and horizontal overflow at 1024 and 1280. Usage: node tools/contrast4a.mjs [route...] */
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const routes = process.argv.slice(2).length ? process.argv.slice(2) : ['#/sessions/night', '#/sessions/loading', '#/sessions/empty', '#/sessions/error', '#/session/condensed/s1', '#/session/needs', '#/project/tabs', '#/addsessions/d', '#/editproject/draft', '#/editproject/errors', '#/pipeline/source', '#/pipeline/review', '#/pipeline/import', '#/pipeline/done', '#/pipeline/scanfail', '#/location/card'];
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
for (const w of [1024, 1280]) for (const theme of ['light', 'dark']) for (const r of routes) {
  const page = await browser.newPage({ viewport: { width: w, height: 800 } });
  const errs = [];
  page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); });
  page.on('pageerror', (e) => errs.push(e.message));
  await page.addInitScript((t) => localStorage.setItem('pv-theme', t), theme);
  await page.goto('http://127.0.0.1:5189/' + r); await page.waitForTimeout(300);
  const res = await page.evaluate(() => {
    const cv = document.createElement('canvas'); cv.width = cv.height = 1; const cx = cv.getContext('2d', { willReadFrequently: true });
    const rgba = (c) => { cx.clearRect(0, 0, 1, 1); cx.fillStyle = '#000'; cx.fillStyle = c; cx.fillRect(0, 0, 1, 1); const d = cx.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255]; };
    const lum = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
    const bgOf = (el) => { let layers = []; for (let n = el; n; n = n.parentElement) { const c = rgba(getComputedStyle(n).backgroundColor); if (c[3] > 0) layers.push(c); if (c[3] >= 1) break; } let base = [255, 255, 255]; for (const c of layers.reverse()) base = base.map((v, i) => c[i] * c[3] + v * (1 - c[3])); return base; };
    const out = [], seen = new Set();
    const stage = document.getElementById('stage');
    for (const el of stage.querySelectorAll('*')) {
      const own = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
      if (!own) continue;
      const cs = getComputedStyle(el), rc = el.getBoundingClientRect();
      if (cs.visibility === 'hidden' || cs.display === 'none' || rc.width === 0 || rc.height === 0 || Number(cs.opacity) === 0) continue;
      if (el.closest('[aria-disabled=true], .is-disabled, [disabled]')) continue;
      const fg = rgba(cs.color), bg = bgOf(el), a = fg[3], f = fg.slice(0, 3).map((v, i) => v * a + bg[i] * (1 - a));
      const L1 = lum(f), L2 = lum(bg), ratio = (Math.max(L1, L2) + 0.05) / (Math.min(L1, L2) + 0.05);
      const px = parseFloat(cs.fontSize), big = px >= 24 || (px >= 18.66 && Number(cs.fontWeight) >= 700), need = big ? 3 : 4.5;
      if (ratio < need) { const k = (el.className + '|' + el.textContent.trim().slice(0, 24)); if (seen.has(k)) continue; seen.add(k); out.push([ratio.toFixed(2), el.tagName.toLowerCase() + '.' + String(el.className).split(' ')[0], el.textContent.trim().slice(0, 30)]); }
    }
    const pane = document.querySelector('.pane'), dlg = [...document.querySelectorAll('.ostack > .dialog')].map((d) => d.getBoundingClientRect()).filter((d) => d.left < 0 || d.right > innerWidth + 1).length;
    return { low: out.slice(0, 8), nlow: out.length, hover: pane.scrollWidth > pane.clientWidth + 2, dlg };
  });
  const flag = res.nlow || res.hover || res.dlg || errs.length;
  if (flag) bad++;
  console.log(flag ? 'FLAG' : 'ok  ', w, theme, r, res.hover ? 'h-overflow' : '', res.dlg ? 'dialog-clipped' : '', errs.length ? 'errors ' + errs[0] : '', res.nlow ? JSON.stringify(res.low) : '');
  await page.close();
}
await browser.close();
console.log(bad ? bad + ' flagged' : 'ALL OK');
