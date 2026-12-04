// Index memory, measured in a fresh process per engine:
//   node --expose-gc bench/memory.js
// LiteSearch counts the JS heap plus the growth of WebAssembly memory (which
// includes the allocator's free reserve, so it is an upper bound).
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const [, , engine, corpus] = process.argv

if (engine == null) {
  const self = fileURLToPath(import.meta.url)
  const mb = (n) => (n / 1048576).toFixed(1) + ' MB'
  for (const c of ['divina', 'billboard']) {
    const results = {}
    for (const e of ['minisearch', 'litesearch']) {
      results[e] = JSON.parse(execFileSync(process.execPath, ['--expose-gc', self, e, c], { encoding: 'utf8' }))
    }
    console.log(`${c}: ${results.litesearch.documents} documents, ${results.litesearch.terms} terms — ` +
      `MiniSearch ${mb(results.minisearch.bytes)}, LiteSearch ${mb(results.litesearch.bytes)} ` +
      `(${(results.minisearch.bytes / results.litesearch.bytes).toFixed(1)}× less)`)
  }
} else {
  let docs, options
  if (corpus === 'divina') {
    docs = JSON.parse(readFileSync(new URL('./data/divina-commedia.json', import.meta.url), 'utf8'))
    options = { fields: ['txt'] }
  } else {
    docs = JSON.parse(readFileSync(new URL('./data/billboard.json', import.meta.url), 'utf8'))
    options = { fields: ['title', 'artist'], storeFields: ['title', 'artist', 'year'] }
  }
  const heap = () => { gc(); gc(); return process.memoryUsage().heapUsed }
  let index, bytes
  if (engine === 'minisearch') {
    const { default: MiniSearch } = await import('minisearch')
    const before = heap()
    index = new MiniSearch(options)
    index.addAll(docs)
    bytes = heap() - before
  } else {
    const { default: LiteSearch } = await import('../src/index.js')
    const { wasmMemorySize } = await import('../src/wasm.js')
    new LiteSearch({ fields: ['x'] }).free() // initialize the module first
    const before = heap()
    const wasmBefore = wasmMemorySize()
    index = new LiteSearch(options)
    index.addAll(docs)
    bytes = heap() - before + (wasmMemorySize() - wasmBefore)
  }
  console.log(JSON.stringify({ bytes, documents: index.documentCount, terms: index.termCount }))
}
