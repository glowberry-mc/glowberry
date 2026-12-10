import { globSync } from 'node:fs';
import { unified } from '@astrojs/markdown-remark';
import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import remarkRepository from './src/remark-repository.mjs';
import { base, github, markdownPatterns, origin, pageId, root } from './src/repository.mjs';

const pages = globSync(markdownPatterns, { cwd: root }).map(pageId).sort();
const group = (label, directory) => ({
  label,
  items: pages.filter(slug => slug.startsWith(directory + '/')).map(slug => ({ slug })),
});

export default defineConfig({
  site: origin,
  base,
  trailingSlash: 'always',
  markdown: { processor: unified({ remarkPlugins: [remarkRepository] }) },
  integrations: [
    starlight({
      title: 'Glowberry',
      description: 'Documentation for Glowberry, a Minecraft Java Edition server written in Rust.',
      social: [{ icon: 'github', label: 'GitHub', href: github }],
      pagination: false,
      sidebar: [
        { label: 'Overview', items: [{ slug: 'index' }] },
        group('Design', 'design'),
        group('Crates', 'crates'),
        group('Tools', 'tools'),
      ],
    }),
  ],
});
