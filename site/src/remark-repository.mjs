import { statSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { toString } from 'mdast-util-to-string';
import { visit } from 'unist-util-visit';
import { base, encodePath, github, pageId, repositoryRelativePath, root } from './repository.mjs';

export default function remarkRepository() {
  return (tree, file) => {
    const headingIndex = tree.children.findIndex(node => node.type === 'heading' && node.depth === 1);
    if (headingIndex < 0) file.fail('Expected a level-one heading for the page title.');
    const [heading] = tree.children.splice(headingIndex, 1);
    file.data.astro.frontmatter.title = toString(heading);

    const source = pathToFileURL(file.path);
    const linkReferences = new Set();
    visit(tree, 'linkReference', node => {
      linkReferences.add(node.identifier);
    });
    visit(tree, ['link', 'definition'], node => {
      if (node.type === 'definition' && !linkReferences.has(node.identifier)) return;
      const url = node.url;
      if (!url || url.startsWith('#') || /^(?:[a-z][a-z\d+.-]*:|\/\/)/i.test(url)) return;
      if (url === base || url.startsWith(base + '/')) return;

      const target = new URL(url.replace(/^\//, ''), url.startsWith('/') ? root : source);
      const path = repositoryRelativePath(fileURLToPath(target));
      const stat = statSync(target, { throwIfNoEntry: false });
      if (path === '..' || path.startsWith('../') || !stat) {
        file.fail(`Repository link has no target: ${url}`, node);
      }

      const id = pageId(path);
      const branchView = stat.isDirectory() ? 'tree' : 'blob';
      const suffix = target.search + target.hash;
      if (id === 'index') node.url = `${base}/${suffix}`;
      else if (id) node.url = `${base}/${encodePath(id)}/${suffix}`;
      else node.url = `${github}/${branchView}/main/${encodePath(path)}${suffix}`;
    });
  };
}
