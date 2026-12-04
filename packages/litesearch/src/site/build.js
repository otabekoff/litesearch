// Builds the search pack of a static site, in Node: reads its HTML files and
// runs the Rust builder (crates/litesearch-site-wasm) as WebAssembly.
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve, sep } from 'node:path'
import { SiteBuilder, initSync, pageUrl, terms as rustTerms, stripForms as rustStripForms, extract as rustExtract } from '../../site-build/litesearch_site_wasm.js'

let ready = false
function init () {
  if (!ready) {
    initSync({ module: readFileSync(new URL('../../site-build/litesearch_site_wasm_bg.wasm', import.meta.url)) })
    ready = true
  }
}

function htmlFiles (dir, skip, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) {
      if (resolve(path) !== skip) htmlFiles(path, skip, out)
    } else if (entry.isFile() && entry.name.endsWith('.html')) {
      out.push(path)
    }
  }
  return out
}

/**
 * Builds the search pack of the site in `options.site` (a directory of built
 * HTML pages) and writes it to `options.output` (default
 * `<site>/litesearch/index.pack`). Returns statistics.
 */
export async function buildSite (options) {
  const {
    site,
    output = join(site, 'litesearch', 'index.pack'),
    base = '/',
    cleanUrls = false,
    filter = (path) => path !== '404.html',
    ...rest
  } = options
  if (!site) throw new Error('LiteSearch: option "site" must be provided')
  const start = performance.now()
  init()
  const builderOptions = {}
  for (const key of ['preset', 'root', 'exclude', 'code', 'head', 'blockSize', 'chunkPages', 'maxText', 'maxPageText', 'meta']) {
    if (rest[key] !== undefined) builderOptions[key] = rest[key]
  }
  const builder = new SiteBuilder(JSON.stringify(builderOptions))
  try {
    const files = htmlFiles(resolve(site), resolve(dirname(output)))
      .map((path) => ({ path, rel: relative(site, path).split(sep).join('/') }))
      .filter((f) => filter(f.rel))
      .sort((a, b) => (a.rel < b.rel ? -1 : a.rel > b.rel ? 1 : 0))
    let indexed = 0
    for (const f of files) {
      if (builder.addHtml(pageUrl(f.rel, base, cleanUrls), readFileSync(f.path, 'utf8'))) indexed++
    }
    const pack = builder.finish()
    mkdirSync(dirname(output), { recursive: true })
    writeFileSync(output, pack)
    const stats = JSON.parse(builder.stats())
    return { ...stats, output, files: files.length, indexed, ms: performance.now() - start }
  } finally {
    builder.free()
  }
}

/**
 * Builds a pack in memory from pages given as `{ url, html }`.
 */
export function buildPack (pages, options = {}) {
  init()
  const builder = new SiteBuilder(JSON.stringify(options))
  try {
    for (const { url, html } of pages) builder.addHtml(url, html)
    return builder.finish()
  } finally {
    builder.free()
  }
}

/** The terms of a text as the builder sees them (to check the analyzers agree). */
export function builderTerms (text) {
  init()
  return rustTerms(text)
}

/** The suffix-stripped forms of a term, as the builder computes them. */
export function builderStripForms (term) {
  init()
  return rustStripForms(term)
}

/** What the builder extracts from a page (null if nothing is indexed). */
export function extractPage (html, options = {}) {
  init()
  return JSON.parse(rustExtract(html, JSON.stringify(options)))
}
