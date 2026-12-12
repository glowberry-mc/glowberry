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

    // Keep short shell instructions with their commands, even on narrow screens.
    for (let i = 1; i < tree.children.length; i++) {
      const code = tree.children[i];
      const lead = tree.children[i - 1];
      if (code.type !== 'code' || !['sh', 'bash'].includes(code.lang)) continue;
      if (lead.type !== 'paragraph' || code.value.split('\n').some(line => line.length > 46)) continue;
      const instruction = toString(lead);
      if (instruction.length > 160 || !instruction.endsWith(':')) continue;
      tree.children.splice(i - 1, 2, {
        type: 'commandPair',
        data: { hName: 'div', hProperties: { className: ['command-pair'] } },
        children: [lead, code],
      });
    }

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
