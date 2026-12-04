// LiteSearch vs MiniSearch, on MiniSearch's own benchmark corpus (the Divina
// Commedia, ~14k lines) and the same kinds of operations as its benchmarks.
//
//   npm run bench          (node --expose-gc for the memory figures)
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { Bench } from 'tinybench'
import MiniSearch from 'minisearch'
import LiteSearch from '../src/index.js'
import { wasmMemorySize } from '../src/wasm.js'

const lines = JSON.parse(readFileSync(fileURLToPath(new URL('./data/divina-commedia.json', import.meta.url)), 'utf8'))

const options = { fields: ['txt'] }

// A VitePress-like index: VitePress's local search options, on the Billboard
// dataset (title/artist standing in for title/text), queried as typed.
const songs = JSON.parse(readFileSync(fileURLToPath(new URL('./data/billboard.json', import.meta.url)), 'utf8'))
const vpOptions = {
  fields: ['title', 'artist'],
  storeFields: ['title', 'artist'],
  searchOptions: { fuzzy: 0.2, prefix: true, boost: { title: 4, artist: 2 } }
}
const vpMini = new MiniSearch(vpOptions)
vpMini.addAll(songs)
const vpLite = new LiteSearch(vpOptions)
vpLite.addAll(songs)
const typed = ['m', 'mi', 'mic', 'mich', 'micha', 'michae', 'michael', 'michael j', 'michael ja', 'michael jackson']
const ms = new MiniSearch(options)
ms.addAll(lines)
const ls = new LiteSearch(options)
ls.addAll(lines)
const json = JSON.stringify(ms)

const cases = [
  ['Indexing: addAll(14k lines)', (S) => { new S(options).addAll(lines) }],
  ['Exact: search("virtute")', (S, i) => i.search('virtute')],
  ['Exact: search("virtute conoscenza")', (S, i) => i.search('virtute conoscenza')],
  ['Prefix: search("virtu", { prefix })', (S, i) => i.search('virtu', { prefix: true })],
  ['Prefix: search("a", { prefix }) (huge result)', (S, i) => i.search('a', { prefix: true })],
  ['Fuzzy: search("virtute", { fuzzy: 1 })', (S, i) => i.search('virtute', { fuzzy: 1 })],
  ['Fuzzy: search("virtu", { fuzzy: 2 })', (S, i) => i.search('virtu', { fuzzy: 2 })],
  ['Fuzzy: search("virtute", { fuzzy: 4 })', (S, i) => i.search('virtute', { fuzzy: 4 })],
  ['Combined: "virtute conoscienza" prefix+fuzzy 0.2', (S, i) => i.search('virtute conoscienza', { prefix: true, fuzzy: 0.2 })],
  ['AND: "nel mezzo del cammin"', (S, i) => i.search('nel mezzo del cammin', { combineWith: 'AND' })],
  ['Ranking: search("vi", { prefix, fuzzy: 0.4 })', (S, i) => i.search('vi', { prefix: true, fuzzy: 0.4 })],
  ['Filter: search("virtu", { prefix, filter })', (S, i) => i.search('virtu', { prefix: true, filter: (r) => r.id.startsWith('Par') })],
  ['autoSuggest("vir")', (S, i) => i.autoSuggest('vir')],
  ['autoSuggest("virtute cano")', (S, i) => i.autoSuggest('virtute cano')],
  ['Wildcard search', (S, i) => i.search(S.wildcard)],
  ['VitePress-like: typing "michael jackson" (10 searches)', (S) => { const i = S === MiniSearch ? vpMini : vpLite; for (const q of typed) i.search(q) }],
  ['Load: loadJSON(index)', (S) => S.loadJSON(json, options)],
  ['Serialize: JSON.stringify(index)', (S, i) => JSON.stringify(i)]
]

const bench = new Bench({ time: Number(process.env.BENCH_TIME || 400), warmupTime: 100 })
for (const [name, fn] of cases) {
  bench.add(`MiniSearch | ${name}`, () => fn(MiniSearch, ms))
  bench.add(`LiteSearch | ${name}`, () => fn(LiteSearch, ls))
}
await bench.run()

const hz = (name) => bench.tasks.find((t) => t.name === name).result.throughput.mean
const fmt = (n) => n >= 1000 ? `${(n / 1000).toFixed(1)}k` : n.toFixed(n < 10 ? 2 : 0)
console.log('\n| Benchmark | MiniSearch (ops/s) | LiteSearch (ops/s) | Speedup |')
console.log('|---|---:|---:|---:|')
for (const [name] of cases) {
  const m = hz(`MiniSearch | ${name}`)
  const l = hz(`LiteSearch | ${name}`)
  console.log(`| ${name} | ${fmt(m)} | ${fmt(l)} | **${(l / m).toFixed(2)}×** |`)
}

if (globalThis.gc) {
  const heap = () => { gc(); gc(); return process.memoryUsage().heapUsed }
  let before = heap()
  const keepM = new MiniSearch(options); keepM.addAll(lines)
  const msBytes = heap() - before
  before = heap()
  const wasmBefore = wasmMemorySize()
  const keepL = new LiteSearch(options); keepL.addAll(lines)
  const lsBytes = heap() - before + (wasmMemorySize() - wasmBefore)
  const mb = (n) => (n / 1024 / 1024).toFixed(1) + ' MB'
  console.log(`\nMemory for the index: MiniSearch ${mb(msBytes)} (JS heap), LiteSearch ${mb(lsBytes)} (JS heap + WASM memory growth)`)
  void keepM, void keepL
}
console.log(`Index: ${ls.documentCount} documents, ${ls.termCount} terms, ${(json.length / 1024 / 1024).toFixed(1)} MB serialized`)
