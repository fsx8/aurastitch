// Screenshots of every section. Needs a running `pnpm preview`.
// node scripts/shots.mjs <width> <height> <light|dark> [section …]
import { mkdirSync } from 'node:fs';
import { chromium } from '@playwright/test';

const [, , w = '1440', h = '900', theme = 'light', ...only] = process.argv;
const width = Number(w);
const height = Number(h);
const out = `.shots/${width < 700 ? 'phone' : 'desktop'}-${width}-${theme}`;
mkdirSync(out, { recursive: true });
const browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: width < 700 ? 2 : 1, colorScheme: theme, hasTouch: width < 700 });
page.on('pageerror', (e) => console.log('ERROR', e.message));
page.on('console', (m) => m.type() === 'error' && console.log('CONSOLE', m.text()));
await page.goto(process.env.URL ?? 'http://127.0.0.1:4321/', { waitUntil: 'load' });
await page.waitForTimeout(1900);
const names = ['hero', 'bend', 'leaves', 'term', 'formats', 'get', 'foot'];
let n = 0;
for (const name of names) {
  n += 1;
  if (only.length && !only.some((o) => o.split(':')[0] === name)) continue;
  const measure = () => page.evaluate((s) => { const r = document.querySelector(`section.${s}, footer.${s}`).getBoundingClientRect(); return { top: r.top + scrollY, height: r.height }; }, name);
  let box = await measure();
  const shot = async (y, tag = '', wait = 500) => {
    await page.evaluate((to) => scrollTo({ top: to, behavior: 'instant' }), y);
    await page.waitForTimeout(wait);
    await page.screenshot({ path: `${out}/${String(n).padStart(2, '0')}-${name}${tag}.png` });
  };
  if (name === 'hero') await shot(0);
  else {
    for (let y = box.top - height / 2; y < box.top + box.height; y += height * 0.6) { await page.evaluate((to) => scrollTo({ top: to, behavior: 'instant' }), y); await page.waitForTimeout(220); }
    await page.waitForTimeout(name === 'bend' ? 2100 : 350);
    box = await measure();
    await page.screenshot({ path: `${out}/${String(n).padStart(2, '0')}-${name}.png`, fullPage: true, clip: { x: 0, y: Math.max(0, box.top - 50), width, height: box.height + 100 } });
  }
}
const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
console.log(out, 'overflow', wide);
await browser.close();
