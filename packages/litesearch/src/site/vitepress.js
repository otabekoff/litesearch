// VitePress integration of the site search.
import { createReadStream, existsSync, statSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { buildSite } from './build.js'

/** Where the pack is served, relative to the site's base. */
export const PACK_PATH = 'litesearch/index.pack'

/**
 * A VitePress `buildEnd` hook that builds the search pack of the site after
 * VitePress has written it:
 *
 *   export default defineConfig({ buildEnd: liteSearchBuildEnd() })
 *
 * Options are those of `buildSite` (preset vitepress, the site's base and
 * cleanUrls are filled in).
 */
export function liteSearchBuildEnd (options = {}) {
  return async (siteConfig) => {
    const s = await buildSite({
      site: siteConfig.outDir,
      output: join(siteConfig.outDir, ...PACK_PATH.split('/')),
      preset: 'vitepress',
      base: siteConfig.site?.base ?? '/',
      cleanUrls: Boolean(siteConfig.cleanUrls),
      ...options
    })
    if (options.log !== false) {
      console.log(`litesearch: ${s.indexed} pages, ${s.sections} sections indexed in ${(s.ms / 1000).toFixed(2)} s ` +
        `(${(s.totalBytes / 1024).toFixed(0)} KB pack)`)
    }
    return s
  }
}

/**
 * A Vite plugin for `vitepress dev`: serves the pack of the last build
 * (`<outDir>/litesearch/index.pack`, default `.vitepress/dist`), with range
 * requests, so that search works while writing.
 */
export function liteSearchDev ({ outDir = '.vitepress/dist', base = '/' } = {}) {
  const url = base.replace(/\/?$/, '/') + PACK_PATH
  return {
    name: 'litesearch-site-dev',
    apply: 'serve',
    configureServer (server) {
      server.middlewares.use((req, res, next) => {
        if (req.url?.split('?')[0] !== url) return next()
        const file = resolve(server.config.root, outDir, ...PACK_PATH.split('/'))
        if (!existsSync(file)) {
          res.statusCode = 404
          return res.end('LiteSearch: no search pack yet: run a build first')
        }
        const size = statSync(file).size
        res.setHeader('Accept-Ranges', 'bytes')
        res.setHeader('Cache-Control', 'no-cache')
        res.setHeader('ETag', `"${size}-${statSync(file).mtimeMs}"`)
        const m = /^bytes=(\d+)-(\d*)$/.exec(req.headers.range ?? '')
        if (m) {
          const start = Number(m[1])
          const end = Math.min(m[2] ? Number(m[2]) : size - 1, size - 1)
          if (start > end) {
            res.statusCode = 416
            res.setHeader('Content-Range', `bytes */${size}`)
            return res.end()
          }
          res.statusCode = 206
          res.setHeader('Content-Range', `bytes ${start}-${end}/${size}`)
          res.setHeader('Content-Length', end - start + 1)
          return createReadStream(file, { start, end }).pipe(res)
        }
        res.setHeader('Content-Length', size)
        createReadStream(file).pipe(res)
      })
    }
  }
}
