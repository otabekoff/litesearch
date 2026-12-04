#!/usr/bin/env node
// Builds the search pack of a static site. See --help.
import { buildSite } from '../src/site/build.js'

const USAGE = `usage: litesearch-site --site <dir> [options]

Builds the search pack of a static site from its HTML files.
  --site <dir>          the built site (e.g. dist)
  --output <file>       the pack (default: <site>/litesearch/index.pack)
  --preset vitepress    index .vp-doc, skip heading anchors and code labels
  --root <selector>     elements to index (default: body; pages without one are skipped)
  --exclude <selector>  elements to skip, comma-separated compound selectors
  --base <path>         URL prefix of the site (default: /)
  --clean-urls          URLs without .html
  --no-code             do not index code blocks`

const options = {}
const args = process.argv.slice(2)
for (let i = 0; i < args.length; i++) {
  const arg = args[i]
  const value = () => {
    if (i + 1 >= args.length) fail(`${arg} needs a value`)
    return args[++i]
  }
  switch (arg) {
    case '--site': options.site = value(); break
    case '--output': options.output = value(); break
    case '--preset': options.preset = value(); break
    case '--root': options.root = value(); break
    case '--exclude': options.exclude = value(); break
    case '--base': options.base = value(); break
    case '--clean-urls': options.cleanUrls = true; break
    case '--no-code': options.code = false; break
    case '-h': case '--help': console.log(USAGE); process.exit(0); break
    default: fail(`unknown argument ${arg}`)
  }
}
if (!options.site) fail('--site is required')
if (options.preset && options.preset !== 'vitepress') fail(`unknown preset ${options.preset}`)

function fail (message) {
  console.error(`litesearch-site: ${message}\n\n${USAGE}`)
  process.exit(1)
}

try {
  const s = await buildSite(options)
  const kb = (n) => `${(n / 1024).toFixed(1)} KB`
  console.log(`litesearch-site: ${s.indexed} pages indexed (${s.files - s.indexed} without content), ${s.sections} sections, ${s.terms} terms, ${s.roots} roots`)
  console.log(`  ${s.output}: ${kb(s.totalBytes)} (header ${kb(s.headerBytes)}, dictionary ${kb(s.dictBytes)} in ${s.dictBlocks} blocks, pages ${kb(s.pagesBytes)}) in ${(s.ms / 1000).toFixed(2)} s`)
} catch (e) {
  console.error(`litesearch-site: ${e.message}`)
  process.exit(1)
}
