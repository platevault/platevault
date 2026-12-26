// Iteration 9A alignment sweep: text left, numbers right, icons/status centred in fixed-width columns, no centred free text.
// Lists every table column on every route that breaks the rule. Usage: node tools/align9.mjs [--strict]  (strict exits 1 on any finding)
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const base = 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
const p = await ctx.newPage();
const hashes = ['#/home/alt3b', '#/sessions/night', '#/sessions/flat', '#/session/condensed/s1', '#/projects/list', '#/project/tabs', '#/project/rail', '#/targets/catalogue', '#/targets/project', '#/targets/planner', '#/targets/t-m1', '#/calibration/split', '#/calibration/camnight', '#/pipeline/review', '#/pipeline/import', '#/pipeline/done', '#/pipeline/project', '#/pipeline/filters', '#/pipeline/rig', '#/addsessions/d', '#/editproject/form', '#/newproject/target', '#/location/card'];
const out = [];
for (const h of hashes) {
  await p.goto(base + h); await p.waitForTimeout(300);
  const r = await p.evaluate(() => {
    const res = [], NUM = /^[−+-]?[\d.,:%\s]+(\s?(h|min|s|°|px|GB|MB|TB|frames?|×))*[\d.,:%\s hmin×°]*$/;
    document.querySelectorAll('table').forEach((t) => {
      if (!t.offsetParent) return;
      const heads = [...t.querySelectorAll('thead th')];
      [...t.querySelectorAll('tbody tr')].slice(0, 8).forEach((tr) => {
        if (tr.classList.contains('group')) return;
        [...tr.children].forEach((td, i) => {
          if (td.colSpan > 1) return;
          const head = heads[i], cls = td.className + ' ' + (head ? head.className : ''), name = (head ? head.innerText.trim() : '') || `col ${i + 1}`;
          const txt = td.innerText.trim(), plain = txt.replace(/\s/g, ''), cs = getComputedStyle(td).textAlign;
          const kid = td.firstElementChild, jc = kid ? getComputedStyle(kid).justifyContent : '';
          const centred = cs === 'center' || (kid && /^(flex|grid|block)$/.test(getComputedStyle(kid).display) && /center/.test(jc) && kid.getBoundingClientRect().width < td.getBoundingClientRect().width - 12);
          const iconish = /c-ico|c-check|c-menu|c-st|c-ev/.test(cls);
          if (centred && plain.length > 3 && !iconish && !/^\d+\/\d+$/.test(plain)) res.push(`${name}: centred text`);
          if (plain && NUM.test(txt) && !/num/.test(cls) && cs !== 'right' && !iconish && !/\d{4}|Dec|Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov/.test(txt)) res.push(`${name}: number not right-aligned`);
          if (cs === 'right' && !NUM.test(txt) && plain.length > 3 && !/num/.test(cls)) res.push(`${name}: text right-aligned`);
          if (iconish && head && !head.style.width && !getComputedStyle(head).width.endsWith('px')) res.push(`${name}: icon column without a width`);
        });
      });
    });
    return [...new Set(res)];
  });
  if (r.length) out.push(`${h}: ${r.join('; ')}`);
}
console.log(out.length ? out.join('\n') : 'all tables conform');
await browser.close();
process.exit(process.argv.includes('--strict') && out.length ? 1 : 0);
