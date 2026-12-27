/* Iteration 12 probe: every new route in both themes. Checks console errors, the number in each card, the ramp contrast, no class words,
   the site editor and filter editor states, and the Ctrl+G leader. DOM and text only, no screenshots are read.
   Usage: node tools/probe12.mjs [base]   (needs playwright-core and a Chromium, paths as in probe11.mjs) */
import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const BASE = process.argv[2] || 'http://127.0.0.1:5189/';
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const lum = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
const cr = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
let fail = 0; const ok = (c, m) => { if (!c) { fail++; console.log('FAIL', m); } };
const ROUTES = ['moon/strip', 'moon/assumed', 'moon/notpossible', 'moon/loading', 'moon/empty', 'moon/error', 'moon/where', 'settings/sites', 'settings/sitenew', 'settings/sitedd', 'settings/siteset', 'settings/sitefilled', 'settings/siteerr', 'settings/moon', 'settings/moonerr', 'settings/equipment', 'settings/fempty', 'settings/fstd', 'settings/fcustom', 'settings/fedges', 'settings/ferr', 'settings/ferredge', 'settings/foverlap'];
for (const theme of ['light', 'dark']) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  await ctx.addInitScript(([t]) => { try { localStorage.setItem('pv-theme', t); } catch (e) {} }, [theme]);
  const p = await ctx.newPage(); const errs = [];
  p.on('console', (m) => { if (m.type() === 'error') errs.push(m.text()); }); p.on('pageerror', (e) => errs.push('pageerror ' + e.message));
  const go = async (r) => { await p.goto(BASE + '#/' + r); await p.reload(); await p.waitForTimeout(250); };
  for (const r of ROUTES) {
    await go(r);
    const txt = await p.evaluate(() => document.querySelector('.pane').innerText);
    ok(!/narrowband|broadband|\bpoor\b|failing/i.test(txt), `${theme} ${r}: class word in the text`);
    if (r.startsWith('moon/') && r !== 'moon/where') {
      const n = await p.$$eval('.mp-big', (a) => a.map((x) => /\d/.test(x.innerText))); ok(n.length > 0 && n.every(Boolean), `${theme} ${r}: number missing in a card`);
      const cells = await p.$$eval('.mp-strip', (a) => a.map((s) => s.children.length)); ok(cells.every((c) => c === 49), `${theme} ${r}: strip is not 49 cells`);
    }
  }
  await go('moon/strip');
  const col = await p.evaluate(() => {
    const probe = document.createElement('i'); document.body.appendChild(probe); const out = {};
    const rgb = (c) => { const cv = document.createElement('canvas'); cv.width = cv.height = 1; const x = cv.getContext('2d'); x.fillStyle = c; x.fillRect(0, 0, 1, 1); return [...x.getImageData(0, 0, 1, 1).data].slice(0, 3); };
    const get = (c) => { probe.style.color = c; return rgb(getComputedStyle(probe).color); };
    for (const v of ['--mp-g', '--mp-a', '--mp-r', '--mp-np-fill', '--mp-np-line', '--color-raised', '--color-bg']) out[v] = get(`var(${v})`);
    for (const m of [1.5, 2.25, 3, 5, 7, 9.9]) { const bg = m <= 3 ? `color-mix(in oklab, var(--mp-a) ${Math.round((m - 1.5) / 1.5 * 100)}%, var(--mp-g))` : `color-mix(in oklab, var(--mp-r) ${Math.round((m - 3) / 7 * 100)}%, var(--mp-a))`; out['mix' + m] = get(bg); }
    probe.remove(); return out;
  });
  for (const k of Object.keys(col)) if (/^(--mp-[gar]$|mix)/.test(k)) ok(cr(col[k], col['--color-raised']) >= 3 && cr(col[k], col['--color-bg']) >= 3, `${theme} ${k} contrast vs card ${cr(col[k], col['--color-raised']).toFixed(2)} vs page ${cr(col[k], col['--color-bg']).toFixed(2)}`);
  ok(cr(col['--mp-np-line'], col['--mp-np-fill']) >= 3, `${theme} hatch line vs fill ${cr(col['--mp-np-line'], col['--mp-np-fill']).toFixed(2)}`);
  console.log(theme, 'contrast vs card', Object.entries(col).filter(([k]) => /^(--mp-[gar]$|mix|--mp-np)/.test(k)).map(([k, v]) => `${k}:${cr(v, col['--color-raised']).toFixed(1)}`).join(' '));
  await p.hover('.mp-card[data-card=A] .mp-c:nth-child(30)'); const hv = await p.textContent('.mp-card[data-card=A] .mp-readtxt'); ok(/\dx/.test(hv) && /Moon \d+° away/.test(hv), `${theme} hover readout: ${hv}`);
  await p.click('.mp-card[data-card=A] .mp-c:nth-child(12)'); await p.keyboard.press('ArrowRight'); const pinned = await p.textContent('.mp-card[data-card=A] .mp-readtxt'); ok(/\dx/.test(pinned), `${theme} arrow key readout: ${pinned}`);
  console.log(theme, 'pinned', pinned);
  await go('settings/moon');
  await p.fill('[data-arg=np]', '6'); await p.press('[data-arg=np]', 'Tab'); await p.waitForTimeout(150);
  await p.goto(BASE + '#/moon/notpossible'); await p.waitForTimeout(250);
  const npCells = await p.$$eval('.mp-card[data-card=F] .mp-c.np', (a) => a.length); ok(npCells > 10, `${theme} limit 6x makes more cells not possible: ${npCells}`);
  await go('settings/moonerr'); ok(await p.$('.set-row .field.is-invalid') !== null, `${theme} moonerr shows an invalid field`);
  await go('settings/sitedd'); ok((await p.$$('.mp-ddl [role=option]')).length === 10, `${theme} dropdown has 9 classes plus Not set`);
  await p.click('.mp-ddl [data-arg="4"]'); const lab = await p.textContent('.mp-ddb'); ok(/Bortle 4 · Rural\/suburban transition · SQM 20.3 to 21.3/.test(lab), `${theme} label ${lab}`);
  await go('settings/sitedd'); await p.focus('.mp-ddl [data-arg="6"]'); await p.keyboard.press('Enter'); await p.waitForTimeout(100);
  const lab6 = await p.textContent('.mp-ddb'); ok(/Bortle 6 · Bright suburban sky · SQM 18.5 to 19.25/.test(lab6), `${theme} Enter selects the option: ${lab6}`);
  ok(await p.$('.mp-ddl') === null, `${theme} list closes after Enter`);
  ok(await p.getAttribute('.dialog', 'aria-modal') === 'true', `${theme} dialog aria-modal`);
  await go('settings/sitenew'); await p.fill('[data-arg=sqm]', '15.5'); await p.press('[data-arg=sqm]', 'Tab'); await p.waitForTimeout(100);
  ok(/Enter 16.0 to 22.5/.test(await p.textContent('.dialog')), `${theme} 15.5 refused, range 16.0 to 22.5`);
  await p.fill('[data-arg=sqm]', '16.0'); await p.press('[data-arg=sqm]', 'Tab'); await p.waitForTimeout(100);
  ok(!/Enter 16.0 to 22.5/.test(await p.textContent('.dialog')), `${theme} 16.0 accepted`);
  await go('settings/siteerr'); ok(await p.$('.dialog .field.is-invalid input[data-arg=sqm]') !== null, `${theme} siteerr outline`);
  await go('settings/sitefilled'); ok(/SQM 20.7 is in the Bortle 4 range/.test(await p.textContent('.dialog')), `${theme} sitefilled note`);
  await go('settings/foverlap'); ok(/Passbands overlap/.test(await p.textContent('.dialog')), `${theme} overlap warning`);
  await go('settings/ferr'); const ft = await p.textContent('.dialog'); ok(/Centre must be 300 to 1100 nm/.test(ft) && /Width must be 0.5 to 400 nm/.test(ft) && /Name is required/.test(ft), `${theme} ferr messages`);
  await go('settings/ferredge'); const et = await p.textContent('.dialog'); ok(/Min must be below Max/.test(et) && /Edges must be 300 to 1100 nm/.test(et), `${theme} ferredge messages`);
  await go('settings/fcustom'); ok(/Model estimate outside 400 to 750 nm/.test(await p.textContent('.dialog')), `${theme} model estimate note`);
  ok(/Ha 7 nm \+ 790 nm 10 nm/.test(await p.textContent('.mp-sum')), `${theme} summary line ${await p.textContent('.mp-sum')}`);
  const widths = await p.$$eval('[data-arg="0:w"] option', (o) => o.map((x) => x.value)); ok(widths.join() === '3,4,5,6,7,8.5,10,12,15,18,24,35,Custom', `${theme} widths ${widths}`);
  await p.selectOption('[data-chg=m12fstd]', 'L-eNhance'); ok(/Ha 10 nm \+ OIII 24 nm \+ Hb 24 nm/.test(await p.textContent('.mp-sum')), `${theme} standard fills rows`);
  await go('home/alt3b');
  await p.keyboard.press('g'); await p.keyboard.press('t'); await p.waitForTimeout(150); ok(!/#\/targets/.test(await p.evaluate(() => location.hash)), `${theme} G then T must not navigate`);
  await p.keyboard.press('Control+g'); ok(await p.$('.go12') !== null, `${theme} leader chip`); await p.keyboard.press('t'); await p.waitForTimeout(150);
  ok(/#\/targets/.test(await p.evaluate(() => location.hash)), `${theme} Ctrl+G T opens Targets`);
  for (const [k, h] of [['p', '#/projects'], ['s', '#/sessions'], ['c', '#/calibration'], ['a', '#/activity'], [',', '#/settings'], ['h', '#/home']]) { await p.keyboard.press('Control+g'); await p.keyboard.press(k); await p.waitForTimeout(100); ok((await p.evaluate(() => location.hash)).startsWith(h), `${theme} Ctrl+G ${k} -> ${h}`); }
  await p.evaluate(() => localStorage.setItem('pv-single-keys', 'off'));
  await go('home/alt3b'); await p.keyboard.press('Control+g'); await p.keyboard.press('t'); await p.waitForTimeout(100); ok(!/#\/targets/.test(await p.evaluate(() => location.hash)), `${theme} shortcuts off: no navigation`);
  await p.evaluate(() => localStorage.removeItem('pv-single-keys'));
  await go('home/alt3b'); await p.keyboard.press('?'); ok(await p.$('.help12') !== null, `${theme} ? opens help`);
  console.log(theme, 'errors', JSON.stringify(errs)); ok(errs.length === 0, `${theme} console errors`);
  await ctx.close();
}
await browser.close(); console.log(fail ? `${fail} FAILED` : 'ALL OK'); process.exit(fail ? 1 : 0);
