// Optional browser regression for fyva-releases.py smoke. No external origins.
'use strict';
const assert = require('node:assert/strict');
const {createHash} = require('node:crypto');
const fs = require('node:fs');
const {chromium} = require('playwright-core');

async function main() {
  const {site, base, paths, preview} = JSON.parse(fs.readFileSync(0, 'utf8'));
  const origins = new Set([new URL(site).origin, new URL(base).origin]);
  for (const origin of origins) assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
  const browser = await chromium.launch({
    executablePath: process.argv[2], chromiumSandbox: true, headless: true,
    args: ['--disable-background-networking'],
  });
  try {
    const context = await browser.newContext({acceptDownloads: true, serviceWorkers: 'block'});
    await context.route('**/*', route =>
      origins.has(new URL(route.request().url()).origin) ? route.continue() : route.abort());
    const page = await context.newPage();
    await page.goto(site);
    const panel = page.locator('#downloads[data-state="ready"]');
    await panel.waitFor();
    assert.equal(await panel.locator('a.download').count(), 2);
    const installers = preview.release.artifacts.filter(a => a.distribution_role === 'installer');
    assert.equal(installers.length, 2);
    for (const a of installers) {
      const latest = base + '/fyva/latest/' + a.target + '?type=installer&format=' + a.file_type;
      const link = panel.locator('a.download[href="' + latest + '"]');
      const size = new Intl.NumberFormat('ru-RU', {maximumFractionDigits: 1}).format(a.size_bytes / 1e6);
      const info = panel.locator('.build').filter({has: page.locator('a[href="' + latest + '"]')});
      assert.equal(await info.locator('.build-info').innerText(),
        'v' + preview.version + ' · ' + a.file_type.toUpperCase() + ' · ' + size + ' МБ');
      assert.equal(await link.getAttribute('aria-disabled'), null);
      const [download] = await Promise.all([page.waitForEvent('download'), link.click()]);
      assert.equal(download.url(), base + paths[a.file]);
      const file = await download.path();
      assert.equal(fs.statSync(file).size, a.size_bytes);
      const digest = createHash('sha256');
      for await (const chunk of fs.createReadStream(file)) digest.update(chunk);
      assert.equal(digest.digest('hex'), a.sha256);
      await download.delete();
      console.log(preview.version, 'Chromium', a.file, 'click, URL, label, size and SHA-256 OK');
    }
    await context.close();
  } finally {
    await browser.close();
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
