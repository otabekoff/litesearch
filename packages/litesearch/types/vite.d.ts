/**
 * A Vite plugin that makes `minisearch` imports resolve to LiteSearch (for
 * example VitePress's local search box).
 */
declare function liteSearch(): {
  name: string
  enforce: 'pre'
  config(): { resolve: { alias: { find: RegExp, replacement: string }[] } }
}
export { liteSearch as default, liteSearch }
