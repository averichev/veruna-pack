import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, extname, join, relative, resolve, sep } from 'node:path';
import { brotliCompressSync, gzipSync } from 'node:zlib';
import { build, transform } from 'esbuild';
import { defaultTreeAdapter as tree, parse, serialize } from 'parse5';
import sharp from 'sharp';
import { measureSizes } from './sizes.mjs';

const root = realpathSync(process.argv[2]);
const output = process.argv[3];
mkdirSync(join(output, 'assets'));
const external = url => !url || /^(?:[a-z][\w+.-]*:|\/\/|#|\?)/i.test(url);

function local(url, dir = root) {
  const name = decodeURIComponent(url.split(/[?#]/, 1)[0]);
  const path = name.startsWith('/') ? resolve(root, '.' + name) : resolve(dir, name);
  const allowed = file => relative(root, file).split(sep).every(part =>
    !part.startsWith('.') && part !== 'node_modules' && part !== 'website-dist');
  if (!allowed(path) || !existsSync(path) || !allowed(realpathSync(path)) || !statSync(path).isFile()) {
    throw Error(`Ресурс не найден или находится вне каталога сайта: ${url}`);
  }
  return path;
}

function write(name, bytes) {
  const path = join(output, name);
  writeFileSync(path, bytes);
  if (/\.(html|css|m?js|svg|xml)$/i.test(name) && Buffer.byteLength(bytes) >= 1024) {
    writeFileSync(path + '.br', brotliCompressSync(bytes));
    writeFileSync(path + '.gz', gzipSync(bytes, { level: 9 }));
  }
}

function asset(path, bytes = readFileSync(path), ext = extname(path)) {
  const stem = basename(path, extname(path)).replace(/[^a-zA-Z0-9_-]+/g, '-') || 'file';
  const hash = createHash('sha256').update(bytes).digest('hex').slice(0, 12);
  const name = `assets/${stem}.${hash}${ext}`;
  if (!existsSync(join(output, name))) write(name, bytes);
  return './' + name;
}

function copy(url, dir = root) {
  if (external(url)) return url;
  const path = local(url, dir);
  // Keep the license distributed alongside local fonts.
  if (/\.(woff2?|otf|ttf)$/i.test(path)) {
    for (const name of readdirSync(dirname(path))) {
      if (/^(?:[\w-]+-)?(?:OFL|LICENSE)\.txt$/i.test(name)) {
        const bytes = readFileSync(local(name, dirname(path)));
        if (existsSync(join(output, name)) && !readFileSync(join(output, name)).equals(bytes)) {
          throw Error(`Разные лицензии с именем ${name}`);
        }
        write(name, bytes);
      }
    }
  }
  return asset(path) + (url.match(/[?#].*$/)?.[0] ?? '');
}

// Resolve CSS url() and HTML preload through the same asset function. Restrict
// nested imports to static sources in the site, including through symlinks.
const sources = {
  name: 'site',
  setup(builder) {
    builder.onResolve({ filter: /.*/ }, ({ path, resolveDir, kind }) => {
      if (external(path)) return { path, external: true };
      if (kind === 'url-token') return { path: copy(path, resolveDir), external: true };
      return { path: local(path, resolveDir), namespace: 'site' };
    });
    builder.onLoad({ filter: /.*/, namespace: 'site' }, ({ path }) => ({
      contents: readFileSync(path), resolveDir: dirname(path),
      loader: path.endsWith('.css') ? 'css' : 'js',
    }));
  },
};

const minify = { minify: true, charset: 'utf8', target: 'es2020' };
async function bundle(path, loader, contents = readFileSync(path)) {
  const result = await build({
    ...minify, stdin: { contents, loader, resolveDir: dirname(path), sourcefile: basename(path) },
    bundle: true, format: 'esm', plugins: [sources], write: false, logLevel: 'silent',
  });
  if (result.warnings.length || result.outputFiles.length !== 1) {
    throw Error(`${path}: ${result.warnings[0]?.text ?? 'ожидался один файл'}`);
  }
  return result.outputFiles[0].text.trim();
}

function elements(node) {
  return (node.content ?? node).childNodes.flatMap(child =>
    child.tagName ? [child, ...elements(child)] : []);
}
const attr = (node, name) => node.attrs.find(a => a.name === name)?.value;
function set(node, name, value) {
  const existing = node.attrs.find(a => a.name === name);
  if (existing) existing.value = String(value);
  else node.attrs.push({ name, value: String(value) });
}
function element(parent, name, attrs = {}) {
  const node = tree.createElement(name, parent.namespaceURI, []);
  for (const [key, value] of Object.entries(attrs)) set(node, key, value);
  return node;
}

async function script(node, url) {
  const path = local(url);
  const type = attr(node, 'type');
  if (type === 'module') {
    const code = await bundle(path, 'js');
    if (node.attrs.every(a => ['type', 'src'].includes(a.name)) && Buffer.byteLength(code) <= 8192) {
      node.attrs = node.attrs.filter(a => a.name !== 'src');
      node.childNodes = [];
      tree.insertText(node, code);
    } else {
      set(node, 'src', asset(path, code, '.js'));
    }
  } else if (!type || /^(?:text|application)\/javascript$/i.test(type)) {
    // Separate classic scripts may share globals. Keep their order and defer/async semantics.
    const { code } = await transform(readFileSync(path, 'utf8'), { ...minify, sourcefile: path });
    set(node, 'src', asset(path, code, '.js'));
  } else {
    set(node, 'src', copy(url));
  }
}

const toMeasure = [];
async function image(node, url) {
  const path = local(url);
  if (!/\.(jpe?g|png|webp|avif)$/i.test(path)) return set(node, 'src', copy(url));
  const input = sharp(path);
  const { width, height, pages, orientation } = await input.metadata();
  if (orientation > 1 || pages > 1) return set(node, 'src', copy(url));
  const w = attr(node, 'width');
  const h = attr(node, 'height');
  if (!w && !h) {
    set(node, 'width', width);
    set(node, 'height', height);
  } else if (!w && Number(h)) set(node, 'width', Math.round(h * width / height));
  else if (!h && Number(w)) set(node, 'height', Math.round(w * height / width));

  const picture = node.parentNode.tagName === 'picture' ? node.parentNode : null;
  if (width <= 320 || attr(node, 'srcset') || picture?.childNodes.some(n => n.tagName === 'source')) {
    return set(node, 'src', copy(url));
  }

  const sizes = attr(node, 'sizes') || attr(node, 'data-sizes');
  node.attrs = node.attrs.filter(a => a.name !== 'data-sizes');
  const variants = [];
  const widths = [240, 400, 640, 960, 1280, 1920].filter(size => size < width * 0.9);
  let fallback;
  for (const size of [...widths, width]) {
    const resized = input.clone().resize(size);
    let bytes = await (picture ? resized.avif({ quality: 58 }) : resized.webp({ quality: 83 })).toBuffer();
    if (!picture && size === width && path.endsWith('.webp') && statSync(path).size <= bytes.length) {
      bytes = readFileSync(path);
    }
    const src = asset(path, bytes, picture ? '.avif' : '.webp');
    variants.push(`${src} ${size}w`);
    fallback = src;
  }
  const target = picture ? element(picture, 'source', { type: 'image/avif' }) : node;
  set(target, 'sizes', sizes || `min(100vw, ${width}px)`);
  set(target, 'srcset', variants.join(', '));
  if (!sizes) toMeasure.push({ node, target });
  if (picture) {
    // A source must not take up its own grid cell or flex gap in the picture.
    set(target, 'hidden', '');
    tree.insertBefore(picture, target, node);
    const bytes = await input.resize(Math.min(width, 960)).webp({ quality: 83 }).toBuffer();
    set(node, 'src', asset(path, bytes, '.webp'));
  } else {
    set(node, 'src', fallback);
  }
}

const index = local('index.html');
const page = parse(readFileSync(index, 'utf8'), {
  onParseError(error) {
    if (error.code !== 'missing-doctype') throw Error(`index.html:${error.startLine}: ${error.code}`);
  },
});
const nodes = elements(page);
const head = nodes.find(n => n.tagName === 'head');
for (const node of nodes) {
  const url = attr(node, 'src');
  const href = attr(node, 'href');
  const rel = attr(node, 'rel')?.toLowerCase();
  // Rewrite only author-provided candidates, before generating any new ones.
  for (const name of ['srcset', 'imagesrcset']) {
    const list = attr(node, name);
    if (list) {
      set(node, name, list.replace(/(^|,)\s*(data:\S+|[^\s,]+)/gi,
        (_, prefix, path) => (prefix ? ', ' : '') + copy(path)));
    }
  }
  if (attr(node, 'integrity') && (!external(url) || !external(href))) {
    throw Error(`Нельзя изменить локальный ресурс с integrity: ${url ?? href}`);
  }
  if (node.tagName === 'base' && href) throw Error('Для статического сайта нужны ссылки без <base href>');
  if (node.tagName === 'link' && !external(href) && rel === 'stylesheet') {
    const style = element(node.parentNode, 'style');
    style.attrs = node.attrs.filter(a => !['rel', 'href', 'crossorigin'].includes(a.name));
    tree.insertText(style, await bundle(local(href), 'css'));
    tree.insertBefore(node.parentNode, style, node);
    tree.detachNode(node);
  } else if (node.tagName === 'style' && node.childNodes.length) {
    node.childNodes[0].value = await bundle(index, 'css', node.childNodes[0].value);
  } else if (node.tagName === 'script' && !url && attr(node, 'type') === 'module' && node.childNodes.length) {
    node.childNodes[0].value = await bundle(index, 'js', node.childNodes[0].value);
  } else if ((node.tagName === 'link' && /(?:^|\s)(icon|apple-touch-icon|preload|manifest)(?:\s|$)/.test(rel))
      || ['use', 'image'].includes(node.tagName)) {
    if (!external(href)) set(node, 'href', copy(href));
  } else if (!external(url)) {
    if (node.tagName === 'script') await script(node, url);
    else if (node.tagName === 'img') await image(node, url);
    else set(node, 'src', copy(url));
  }
  if (attr(node, 'poster')) set(node, 'poster', copy(attr(node, 'poster')));
}

let canonical = nodes.find(n => n.tagName === 'link' && attr(n, 'rel') === 'canonical');
if (process.env.PUBLIC_SITE_URL) {
  const url = new URL(process.env.PUBLIC_SITE_URL);
  if (url.protocol !== 'https:' || url.href !== url.origin + '/') {
    throw Error('PUBLIC_SITE_URL должен указывать на корень HTTPS-сайта');
  }
  if (!canonical) {
    canonical = element(head, 'link', { rel: 'canonical' });
    tree.appendChild(head, canonical);
  }
  set(canonical, 'href', url.href);
}
let robots = 'User-agent: *\nAllow: /\n';
const origin = canonical && attr(canonical, 'href');
if (origin && /^https:\/\/[a-z0-9.-]+(:\d+)?\/$/i.test(origin)) {
  robots += `Sitemap: ${origin}sitemap.xml\n`;
  write('sitemap.xml', `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"><url><loc>${origin}</loc></url></urlset>\n`);
}
write('robots.txt', robots);
write('_headers', `/
  Cache-Control: no-cache
/index.html
  Cache-Control: no-cache
/assets/*
  Cache-Control: public, max-age=31536000, immutable
`);
for (const name of ['robots.txt', 'sitemap.xml', '_headers', 'favicon.ico']) {
  if (existsSync(join(root, name))) write(name, readFileSync(local(name)));
}
if (toMeasure.length) {
  // Match each occurrence, even if the same image is used in different columns.
  toMeasure.forEach(({ node }, i) => node.attrs.push({ name: 'data-veruna-probe', value: String(i) }));
  const snapshot = serialize(page);
  for (const { node } of toMeasure) node.attrs.pop();
  const sizes = await measureSizes(snapshot, join(output, 'assets'));
  toMeasure.forEach(({ target }, i) => {
    if (sizes[i]) set(target, 'sizes', sizes[i]);
  });
}
write('index.html', serialize(page));
