import { globSync } from 'node:fs';
import { unified } from '@astrojs/markdown-remark';
import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import remarkRepository from './src/remark-repository.mjs';
import { base, gettingStarted, github, markdownPatterns, origin, pageId, root } from './src/repository.mjs';

const pages = globSync(markdownPatterns, { cwd: root }).map(pageId).sort();
const group = (label, directory) => ({
  label,
  items: pages
    .filter(slug => slug.startsWith(directory + '/') && !gettingStarted.includes(slug))
    .map(slug => ({ slug })),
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
      expressiveCode: {
        defaultProps: { frame: 'none', overridesByLang: { 'bash,sh': { wrap: true } } },
      },
      customCss: ['./src/docs.css'],
      components: {
        SiteTitle: './src/Brand.astro',
        PageTitle: './src/Title.astro',
        ThemeProvider: './src/DarkOnly.astro',
        ThemeSelect: './src/DarkOnly.astro',
      },
      sidebar: [
        { label: 'Get started', items: gettingStarted.map(slug => ({ slug })) },
        group('Design', 'design'),
        group('Crates', 'crates'),
        group('Tools', 'tools'),
      ],
    }),
  ],
});
