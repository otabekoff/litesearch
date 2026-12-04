// Type declarations of @mohirlab/litesearch/site/vitepress.
import type { BuildOptions, BuildStats } from './site-build.js'

/** Where the pack is served, relative to the site's base: `litesearch/index.pack`. */
export declare const PACK_PATH: string

/**
 * A VitePress `buildEnd` hook that builds the site's search pack:
 * `defineConfig({ buildEnd: liteSearchBuildEnd() })`.
 */
export declare function liteSearchBuildEnd(options?: Partial<BuildOptions> & { log?: boolean }):
  (siteConfig: { outDir: string, cleanUrls?: boolean, site?: { base?: string } }) => Promise<BuildStats>

/** A Vite plugin serving the last built pack in `vitepress dev`. */
export declare function liteSearchDev(options?: { outDir?: string, base?: string }): {
  name: string
  apply: 'serve'
  configureServer(server: any): void
}
