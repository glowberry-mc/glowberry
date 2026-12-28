import { glob, readFile } from 'node:fs/promises';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { fromHtml } from 'hast-util-from-html';
import { visit } from 'unist-util-visit';
import { base, origin } from './repository.mjs';

const output = new URL('../dist/', import.meta.url);
const pages = new Map();
const assets = new Set();

for await (const file of glob('**/*', { cwd: output, withFileTypes: true })) {
  if (!file.isFile()) continue;
  const path = relative(fileURLToPath(output), join(file.parentPath, file.name));
  assets.add(path);
  if (!path.endsWith('.html')) continue;
  const tree = fromHtml(await readFile(join(file.parentPath, file.name), 'utf8'));
  const anchors = new Set();
  const links = [];
  visit(tree, 'element', ({ tagName, properties }) => {
    if (properties.id !== undefined) anchors.add(properties.id);
    // GitHub Pages serves 404.html for missing URLs. Its canonical URL is synthetic.
    if (path === '404.html' && tagName === 'link' && properties.rel?.includes('canonical')) return;
    const link = properties.href ?? properties.src;
    if (link !== undefined) links.push(link);
  });
  pages.set(path, { anchors, links });
}

const broken = [];
for (const [file, { links }] of pages) {
  const pageUrl = new URL(base + '/' + file.replace(/(^|\/)index\.html$/, '$1'), origin);
  for (const link of new Set(links)) {
    const target = new URL(link, pageUrl);
    if (target.origin !== origin) continue;

    const path = decodeURIComponent(target.pathname);
    if (path !== base && !path.startsWith(base + '/')) {
      broken.push(`${file}: ${link} is outside ${base}/`);
      continue;
    }
    const relativePath = path.slice(base.length).replace(/^\//, '');
    const index = relativePath ? relativePath.replace(/\/?$/, '/') + 'index.html' : 'index.html';
    const destination = assets.has(relativePath) ? relativePath : index;

    if (!assets.has(destination)) {
      broken.push(`${file}: ${link} has no destination`);
    } else if (target.hash && pages.has(destination) && !target.hash.startsWith('#:~:') &&
               !pages.get(destination).anchors.has(decodeURIComponent(target.hash.slice(1)))) {
      broken.push(`${file}: ${link} has no matching anchor`);
    }
  }
}

if (broken.length) {
  console.error(broken.join('\n'));
  process.exitCode = 1;
} else {
  console.log(`Checked links in ${pages.size} HTML pages.`);
}
