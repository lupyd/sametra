// Two builds from one source (read at build time, in .astro frontmatter only):
//  - the node's build (default, dist/): embedded in the binary; the app is at /,
//    the landing page at /about, the docs at /docs.
//  - the website (SAMETRA_SITE=1, dist-site/): static files for any host, no node
//    behind them; the landing page is at /, the docs at /docs, and "open the app"
//    links to a node (SAMETRA_APP_URL, default your own at 127.0.0.1:42424).
export const SITE = !!process.env.SAMETRA_SITE;
export const APP_URL = SITE ? process.env.SAMETRA_APP_URL || 'http://127.0.0.1:42424/' : '/';
export const APP_LABEL = SITE ? 'Open your node' : 'Open the app';
export const HOME = SITE ? '/' : '/about';
