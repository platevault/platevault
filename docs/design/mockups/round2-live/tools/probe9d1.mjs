import { createRequire } from 'module';
const require = createRequire('/local/home/sjors/.cache/development/npm/_npx/b49c9934802ea985/node_modules/');
const { chromium } = require('playwright-core');
const browser = await chromium.launch({ executablePath: '/home/sjors/.kiro/crew/browser-harness/chromium/154.0.8037.0/chrome-linux-arm64/chrome', args: ['--no-sandbox'] });
const p = await (await browser.newContext({ viewport: { width: 1280, height: 900 } })).newPage();
p.on('console', (m) => console.log('C', m.type(), m.text().slice(0, 120)));
await p.goto('http://127.0.0.1:5472/#/targets/catalogue'); await p.waitForTimeout(1200);
const i = p.locator('input[data-xc=tbalt]'); await i.click(); await p.keyboard.press('Control+A');
await p.evaluate(() => { document.addEventListener("focusout", (e) => console.log("focusout", e.target.dataset.xc, String(e.relatedTarget)), true); new MutationObserver(() => console.log("mut")).observe(document.getElementById("stage"), {childList:true, subtree:true}); });
for (const k of ['4', '5']) { await p.keyboard.type(k); await p.waitForTimeout(300); console.log(k, await p.evaluate(() => [document.activeElement.tagName, document.activeElement.dataset.xc, document.querySelector('input[data-xc=tbalt]').value])); }
await browser.close();
