import { matchesGlob, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

export const root = new URL('../../', import.meta.url);
export const github = 'https://github.com/glowberry-mc/glowberry';
// The docs live at the root of their own domain, so the base is empty.
export const base = '';
export const origin = 'https://docs.glowberry.dev';

export const markdownPatterns = ['README.md', 'docs/*.md', 'crates/*/README.md', 'tools/*/README.md'];

export const gettingStarted = ['index', 'design/running', 'design/known-limits', 'design/features'];

export function pageId(file) {
  if (!markdownPatterns.some(pattern => matchesGlob(file, pattern))) return;
  if (file === 'README.md') return 'index';
  if (file.startsWith('docs/')) return 'design/' + file.slice(5, -3);
  return file.slice(0, -'/README.md'.length);
}

export function repositoryRelativePath(file) {
  return relative(fileURLToPath(root), file).split(sep).join('/');
}

export function encodePath(path) {
  return path.split('/').map(encodeURIComponent).join('/');
}
