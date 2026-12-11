import { matchesGlob, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

export const root = new URL('../../', import.meta.url);
// Update the repository URL and base path when Glowberry moves.
export const github = 'https://github.com/tommyothen/patinamc';
export const base = '/patinamc';
export const origin = 'https://tommyothen.github.io';

export const markdownPatterns = ['README.md', 'docs/*.md', 'crates/*/README.md', 'tools/*/README.md'];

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
