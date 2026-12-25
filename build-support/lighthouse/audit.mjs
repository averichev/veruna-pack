import { once } from 'node:events';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { dirname, join } from 'node:path';
import lighthouse, { desktopConfig } from 'lighthouse';
import puppeteer from 'puppeteer-core';
import sirv from 'sirv';
import { chromePath } from './chrome.mjs';

const [site, output, mode] = process.argv.slice(2);
const pages = JSON.parse(readFileSync('pages.json', 'utf8'));
const modes = mode === 'both' ? ['mobile', 'desktop'] : [mode];
const categories = ['performance', 'accessibility', 'best-practices', 'seo'];
const results = [];

function text(value) {
  return String(value).replace(/[\x00-\x1f\x7f]+/g, ' ').slice(0, 300);
}

function diagnostics(lhr) {
  const ids = new Set([
    'unused-javascript', 'unminified-javascript', 'legacy-javascript-insight',
    'duplicated-javascript-insight', 'network-dependency-tree-insight', 'color-contrast',
    ...lhr.categories.seo.auditRefs.map(ref => ref.id),
  ]);
  const issues = [];
  for (const id of ids) {
    const audit = lhr.audits[id];
    if (!audit || (audit.score === null && !audit.errorMessage) || audit.score === 1) continue;
    const items = audit.details?.items ?? [];
    const detail = [];
    if (id === 'network-dependency-tree-insight') {
      let chains = items.find(item => item.value?.type === 'network-tree')?.value.chains;
      const path = [];
      while (chains) {
        const node = Object.values(chains).find(n => n.isLongest);
        if (!node) break;
        if (node.url) path.push(URL.parse(node.url, lhr.finalUrl)?.pathname ?? node.url);
        chains = node.children;
      }
      if (path.length) detail.push(path.join(' → '));
    } else {
      for (const item of items.slice(0, 3)) {
        if (item.node?.selector) detail.push(item.node.selector);
        else if (item.url) detail.push(URL.parse(item.url, lhr.finalUrl)?.pathname ?? item.url);
        else if (item.message) detail.push(item.message);
      }
    }
    const message = [audit.title, audit.displayValue, audit.errorMessage].filter(Boolean).join('\u00a0— ');
    issues.push({ id, message, detail });
  }
  return issues;
}

async function audit(browser, origin, page, device) {
  const context = await browser.createBrowserContext();
  try {
    const tab = await context.newPage();
    const flags = {
      output: 'html', locale: 'ru', logLevel: 'silent', onlyCategories: categories,
      maxWaitForLoad: 20000,
    };
    const config = device === 'desktop' ? desktopConfig : undefined;
    const { lhr, report } = await lighthouse(origin + page.route, flags, config, tab);
    if (lhr.runtimeError) throw Error(lhr.runtimeError.message);
    const file = join(device, page.file);
    const path = join(output, file);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, report);
    const scores = Object.fromEntries(categories.map(id => {
      const score = lhr.categories[id].score;
      return [id, score === null ? null : Math.round(score * 100)];
    }));
    return { scores, issues: diagnostics(lhr), report: file };
  } finally {
    await context.close();
  }
}

async function run() {
  const executablePath = chromePath();
  if (!executablePath || !existsSync(executablePath)) {
    throw Error('Укажите путь к\u00a0Chrome или Chromium через CHROME_PATH.');
  }
  const server = createServer(sirv(site, { brotli: true, gzip: true }));
  let browser;
  try {
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    const origin = 'http://127.0.0.1:' + server.address().port;
    browser = await puppeteer.launch({
      executablePath, headless: true, timeout: 15000,
      allowlist: [origin + '/*'],
    });
    const total = pages.length * modes.length;
    console.log('Lighthouse · производительность / доступность / лучшие практики / SEO');
    for (const device of modes) {
      for (const page of pages) {
        const prefix = '[' + (results.length + 1) + '/' + total + '] ' + device + ' ' + text(page.route);
        const result = { route: page.route, device };
        try {
          Object.assign(result, await audit(browser, origin, page, device));
          console.log(prefix, Object.values(result.scores).map(n => n ?? '—').join(' / '));
          for (const { id, message, detail } of result.issues) {
            console.warn('  ' + id, text(message));
            for (const item of detail) console.warn('    ' + text(item));
          }
        } catch (error) {
          result.error = text(error.message);
          console.warn(prefix, 'ошибка Lighthouse', result.error);
        }
        results.push(result);
      }
    }
    writeFileSync(join(output, 'summary.json'), JSON.stringify(results, null, 2) + '\n');
    const errors = results.filter(r => r.error).length;
    const issues = results.reduce((sum, r) => sum + (r.issues?.length ?? 0), 0);
    console.log('Lighthouse · проверок ' + results.length + ', замечаний ' + issues + ', ошибок проверки ' + errors);
  } finally {
    await browser?.close();
    server.close();
    server.closeAllConnections();
  }
}

run().catch(error => {
  console.error('Lighthouse:', text(error.message));
  process.exitCode = 1;
});
