import { defineConfig } from 'astro/config';
import preact from '@astrojs/preact';
import sitemap from '@astrojs/sitemap';
import { writeFile } from 'node:fs/promises';

// Static SPA: one page, one Preact island, client-side routing.
// The node serves dist/ (embedded in its binary) with an index.html fallback.
const SITE = !!process.env.SAMETRA_SITE;
// The website's public address (e.g. https://sametra.example): sitemap URLs and
// canonical links are absolute, so they need it. Only the website build uses it.
const SITE_URL = SITE ? process.env.SAMETRA_SITE_URL : undefined;
if (SITE && !SITE_URL) {
  console.warn('[sametra] SAMETRA_SITE_URL is not set: building the website without a sitemap or canonical links');
}

// Cache rules for static hosts that read a `_headers` file (Cloudflare Pages,
// Netlify, and others; see the README for nginx and Caddy). Everything under
// /_astro/ has a content hash in its name, so it never changes: cache it forever.
// Pages keep their names across releases: always revalidate them.
const HEADERS = `/_astro/*
  Cache-Control: public, max-age=31536000, immutable

/*
  Cache-Control: public, max-age=0, must-revalidate
  X-Content-Type-Options: nosniff
`;

const headersFile = {
  name: 'sametra-headers',
  hooks: {
    'astro:build:done': async ({ dir }) => {
      await writeFile(new URL('_headers', dir), HEADERS);
    },
  },
};

export default defineConfig({
  // SAMETRA_SITE=1: the standalone website (landing + docs), see src/lib/site.js
  outDir: SITE ? 'dist-site' : 'dist',
  site: SITE_URL,
  integrations: [
    preact(),
    // /about repeats the landing page at / on the website: list it once
    ...(SITE_URL ? [sitemap({ filter: (page) => new URL(page).pathname.replace(/\/$/, '') !== '/about' })] : []),
    ...(SITE ? [headersFile] : []),
  ],
  build: { inlineStylesheets: 'never', assets: '_astro' },
  devToolbar: { enabled: false },
  // docs code blocks follow the page's light/dark theme (see docs.css)
  markdown: { shikiConfig: { themes: { light: 'github-light', dark: 'github-dark' } } },
  vite: {
    server: { proxy: { '/api': process.env.SAMETRA_API || 'http://127.0.0.1:42424' } },
    build: { modulePreload: { polyfill: false } },
  },
});
