// A Vite plugin that makes `minisearch` imports resolve to LiteSearch.
//
// Works for any Vite app, and for VitePress's local search (the search box
// imports `minisearch`). VitePress still builds the index with MiniSearch at
// build time; LiteSearch loads that index, as the formats are the same.
//
//   // .vitepress/config.js
//   import liteSearch from '@mohirlab/litesearch/vite'
//   export default defineConfig({ vite: { plugins: [liteSearch()] } })

/**
 * @returns {import('vite').Plugin}
 */
export default function liteSearch () {
  return {
    name: 'litesearch',
    enforce: 'pre',
    config () {
      return {
        resolve: {
          alias: [
            { find: /^minisearch$/, replacement: '@mohirlab/litesearch' },
            { find: /^minisearch\/SearchableMap$/, replacement: '@mohirlab/litesearch/SearchableMap' }
          ]
        }
      }
    }
  }
}

export { liteSearch }
