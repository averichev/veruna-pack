import { existsSync, readdirSync } from 'node:fs';
import { homedir } from 'node:os';
import { delimiter, join } from 'node:path';

function chromePath() {
  if (process.env.CHROME_PATH) return process.env.CHROME_PATH;
  const apps = ['/Applications', join(homedir(), 'Applications')];
  const dirs = (process.env.PATH || '').split(delimiter).filter(Boolean);
  return [
    ...apps.flatMap(dir => ['Google Chrome', 'Chromium'].map(app => join(dir, app + '.app/Contents/MacOS', app))),
    ...dirs.flatMap(dir => ['google-chrome', 'chromium', 'chromium-browser'].map(bin => join(dir, bin))),
  ].find(existsSync);
}

// Prefer a short CSS length that covers each sample, with at most 1% (or
// one pixel) of headroom. Fall back to a new media range at a layout change.
function fit(points) {
  const covers = predict => points.every(([x, y]) => {
    const excess = predict(x) - y;
    return excess >= -0.001 && excess <= Math.max(1, y * 0.01);
  });
  const widths = points.map(([, y]) => y);
  const high = Math.ceil(Math.max(...widths));
  if (covers(() => high)) return high + 'px';

  const low = Math.ceil(Math.min(...widths));
  const fluid = points.filter(([, y]) => y > low);
  const vw = Math.ceil(Math.max(...fluid.map(([x, y]) => 10000 * y / x))) / 100;
  const scaled = x => x * vw / 100;
  if (covers(scaled)) return vw + 'vw';
  if (covers(x => Math.min(high, Math.max(low, scaled(x))))) {
    return `clamp(${low}px, ${vw}vw, ${high}px)`;
  }

  // A fluid column can also have a constant gutter, e.g. calc(50vw - 24px).
  const [x0, y0] = points[0];
  const [x1, y1] = points.at(-1);
  const slope = Math.round(10000 * (y1 - y0) / (x1 - x0)) / 100;
  if (Math.abs(slope) > 200) return;
  const offset = Math.ceil(Math.max(...points.map(([x, y]) => y - x * slope / 100)));
  if (covers(x => x * slope / 100 + offset)) {
    return `calc(${slope}vw ${offset < 0 ? '-' : '+'} ${Math.abs(offset)}px)`;
  }
}

function sizesFor(points) {
  const rules = [];
  for (let start = 0; start < points.length;) {
    let end = start + 1;
    let length = fit([points[start]]);
    while (end < points.length) {
      const next = fit(points.slice(start, end + 1));
      if (!next) break;
      length = next;
      end++;
    }
    const media = end < points.length ? `(max-width: ${points[end - 1][0]}px) ` : '';
    rules.push(media + length);
    start = end;
  }
  return rules.join(', ');
}

async function sample(page, html, assets) {
  // No HTTP server, user profile, page scripts or requests to third parties.
  const origin = 'https://site.invalid/';
  const files = new Map(readdirSync(assets).map(name => [origin + 'assets/' + name, join(assets, name)]));
  await page.route('**/*', route => {
    const request = route.request();
    const url = request.url();
    if (url === origin && request.resourceType() === 'document') {
      return route.fulfill({ contentType: 'text/html; charset=utf-8', body: html });
    }
    const path = files.get(url.split('?', 1)[0]);
    return path && ['font', 'image'].includes(request.resourceType())
      ? route.fulfill({ path }) : route.abort();
  });
  await page.goto(origin, { timeout: 10000 });
  const widths = await page.evaluate(async () => {
    const reset = document.createElement('style');
    reset.textContent = '*,*::before,*::after{animation:none!important;transition:none!important}';
    document.head.append(reset);
    await document.fonts.ready;
    // Sample both sides of media queries as well as fluid ranges and max-width caps.
    const widths = new Set([2048, 2560, 3200, 3840]);
    for (let x = 320; x <= 1920; x += 40) widths.add(x);
    for (const style of document.querySelectorAll('style')) {
      const queries = [style.media, ...(style.textContent.match(/@media[^{]+/gi) ?? [])].join(' ');
      for (const [, value, unit] of queries.matchAll(/([\d.]+)(px|em|rem)\b/gi)) {
        const x = Math.round(Number(value) * (unit === 'px' ? 1 : 16));
        if (x > 320 && x < 3840) {
          widths.add(x - 1);
          widths.add(x);
          widths.add(x + 1);
        }
      }
    }
    return [...widths].sort((a, b) => a - b);
  });

  const images = [];
  for (const width of widths) {
    await page.setViewportSize({ width, height: 900 });
    const row = await page.evaluate(() => Array.from(
      document.querySelectorAll('img[data-veruna-probe]'), img =>
        [Number(img.dataset.verunaProbe), img.getClientRects().length ? parseFloat(getComputedStyle(img).width) : 0],
    ));
    for (const [i, pixels] of row) {
      if (pixels > 0) (images[i] ??= []).push([width, pixels]);
    }
  }
  return images.map(sizesFor);
}

export async function measureSizes(html, assets) {
  const executablePath = chromePath();
  if (!executablePath || !existsSync(executablePath)) {
    console.warn('veruna-pack: Chrome/Chromium не найден. Использованы размеры по умолчанию. Укажите CHROME_PATH для измерения вёрстки.');
    return [];
  }
  const { chromium } = await import('playwright-core');
  let browser, timer;
  try {
    browser = await chromium.launch({ executablePath, timeout: 10000, chromiumSandbox: true });
    const page = await browser.newPage({
      javaScriptEnabled: false, offline: true, serviceWorkers: 'block', reducedMotion: 'reduce',
    });
    const deadline = new Promise((_, reject) => {
      timer = setTimeout(() => reject(Error('измерение заняло больше 15 секунд')), 15000);
    });
    const sizes = await Promise.race([sample(page, html, assets), deadline]);
    console.log(`veruna-pack: измерено изображений в вёрстке — ${sizes.filter(Boolean).length}`);
    return sizes;
  } catch (error) {
    console.warn(`veruna-pack: ${error.message.split('\n')[0]}. Использованы размеры по умолчанию.`);
    return [];
  } finally {
    clearTimeout(timer);
    await browser?.close();
  }
}
