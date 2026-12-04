# VitePress example

A VitePress site whose local search runs on LiteSearch, through the
`@mohirlab/litesearch/vite` plugin (see `docs/.vitepress/config.mjs`).

```sh
# build the package first: cd ../../packages/litesearch && npm install && npm run build
npm install
npm run dev       # or: npm run build && npm run preview
```

Open the site, press `/` or `Ctrl+K`, and search: "levenstein" finds the
section about fuzzy search (a typo of "levenshtein").
