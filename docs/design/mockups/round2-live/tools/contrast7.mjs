// Iteration 7: contrast of the Target evidence marks (Sessions list and Add sessions bar), light and dark. Text 4.5:1, non-text 3:1.
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
let bad = 0;
for (const theme of ['light', 'dark']) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  await ctx.addInitScript((t) => localStorage.setItem('pv-theme', t), theme);
  const p = await ctx.newPage(); await p.goto('http://127.0.0.1:5189/#/sessions/night'); await p.waitForSelector('.evs'); await p.waitForTimeout(300);
  const r = await p.evaluate(() => {
    const px = (c) => { const x = document.createElement('canvas').getContext('2d'); x.fillStyle = c; x.fillRect(0, 0, 1, 1); return [...x.getImageData(0, 0, 1, 1).data].slice(0, 3); };
    const L = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
    const cr = (a, b) => { const [x, y] = [L(px(a)), L(px(b))].sort((m, n) => n - m); return (x + 0.05) / (y + 0.05); };
    const bg = (el) => { for (let e = el; e; e = e.parentElement) { const c = getComputedStyle(e).backgroundColor; if (c !== 'rgba(0, 0, 0, 0)' && c !== 'transparent') return c; } return getComputedStyle(document.body).backgroundColor; };
    const out = {};
    for (const cls of ['na', 'bad', 'ok']) { const b = document.querySelector(`.evs b.${cls}`); if (!b) continue; const s = getComputedStyle(b), page = bg(b.closest('td')); out[cls] = { glyph: cr(s.color, s.backgroundColor === 'rgba(0, 0, 0, 0)' ? page : s.backgroundColor), edge: cr(s.borderTopColor, page) }; }
    const e = document.querySelector('.evs'); const s = getComputedStyle(e); out.count = cr(s.color, s.backgroundColor === 'rgba(0, 0, 0, 0)' ? bg(e.closest('td')) : s.backgroundColor); out.pill = cr(s.borderTopColor, bg(e.closest('td')));
    return out;
  });
  for (const [k, v] of Object.entries(r)) { const m = typeof v === 'number' ? { value: v } : v; for (const [n, x] of Object.entries(m)) { const need = n === 'count' || n === 'value' && k === 'count' ? 4.5 : 3; const pass = x >= need; if (!pass) bad++; console.log(theme, k, n, x.toFixed(2), `need ${need}`, pass ? 'ok' : 'FAIL'); } }
  await ctx.close();
}
await browser.close(); process.exit(bad ? 1 : 0);
