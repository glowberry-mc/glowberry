import { glob, readFile } from 'node:fs/promises';
import { relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineCollection } from 'astro:content';
import { docsSchema } from '@astrojs/starlight/schema';
import { encodePath, github, markdownPatterns, pageId, repositoryRelativePath, root } from './repository.mjs';

const docs = defineCollection({
  schema: docsSchema(),
  loader: {
    name: 'repository-markdown',
    async load({ config, logger, store, parseData, renderMarkdown, watcher }) {
      async function loadFile(path: string) {
        const id = pageId(path);
        if (id === undefined) return;
        const fileURL = new URL(encodePath(path), root);
        const body = await readFile(fileURL, 'utf8');
        const rendered = await renderMarkdown(body, { fileURL });
        const data = await parseData({
          id,
          data: {
            ...rendered.metadata?.frontmatter,
            editUrl: `${github}/edit/main/${encodePath(path)}`,
            // The README's heading is the site title, so the home page would
            // otherwise read "Glowberry | Glowberry".
            ...(id === 'index' && { head: [{ tag: 'title', content: rendered.metadata?.frontmatter.title }] }),
          },
        });
        const filePath = relative(fileURLToPath(config.root), fileURLToPath(fileURL));
        store.set({ id, data, body, rendered, filePath });
      }

      store.clear();
      for await (const path of glob(markdownPatterns, { cwd: root })) {
        await loadFile(path);
      }

      if (watcher) {
        watcher.add(['README.md', 'docs', 'crates', 'tools'].map(path => fileURLToPath(new URL(path, root))));
        const update = async (event: string, path: string) => {
          if (!['add', 'change', 'unlink'].includes(event)) return;
          const relativePath = repositoryRelativePath(path);
          const id = pageId(relativePath);
          if (id === undefined) return;
          if (event === 'unlink') store.delete(id);
          else {
            try {
              await loadFile(relativePath);
            } catch (error) {
              logger.error(String(error));
            }
          }
        };
        watcher.on('all', update);
      }
    },
  },
});

export const collections = { docs };
