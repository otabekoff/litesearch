// A dependency-free smoke test of the built package, for Node versions the
// full test suite (Vitest) does not run on: node test/smoke.mjs
import { createRequire } from 'node:module'
import assert from 'node:assert/strict'
import LiteSearch from '@mohirlab/litesearch'
import SearchableMap from '@mohirlab/litesearch/SearchableMap'

const require = createRequire(import.meta.url)
const documents = [
  { id: 1, title: 'Moby Dick', text: 'Call me Ishmael. Some years ago...' },
  { id: 2, title: 'Zen and the Art of Motorcycle Maintenance', text: 'I can see by my watch... 😀' },
  { id: 3, title: 'Zen and the Art of Archery', text: 'At first sight it must seem...' }
]

for (const [name, Engine] of [['import', LiteSearch], ['require', require('@mohirlab/litesearch')]]) {
  const ls = new Engine({ fields: ['title', 'text'], storeFields: ['title'] })
  ls.addAll(documents)
  assert.deepEqual(ls.search('zen art').map((r) => r.id), [3, 2], name)
  assert.deepEqual(ls.search('ishmail', { fuzzy: 0.2 }).map((r) => r.id), [1], name)
  assert.equal(ls.search('😀').length, 1, name)
  assert.equal(ls.autoSuggest('zen ar')[0].suggestion, 'zen archery art', name)
  const loaded = Engine.loadJSON(JSON.stringify(ls), { fields: ['title', 'text'], storeFields: ['title'] })
  assert.deepEqual(loaded.search('motorcycle')[0].title, documents[1].title, name)
  assert.throws(() => ls.add({ text: 'no id' }), /MiniSearch: document does not have ID field "id"/)
}
const required = require('@mohirlab/litesearch')
assert.equal(required.default, required)
assert.equal(required.LiteSearch, required)
assert.equal(new SearchableMap().set('a😀', 1).get('a😀'), 1)
assert.equal(require('@mohirlab/litesearch/SearchableMap').from([['x', 2]]).get('x'), 2)
// Site search: build a pack in memory, search it.
const { buildPack } = await import('@mohirlab/litesearch/site/build')
const { SiteSearch } = await import('@mohirlab/litesearch/site')
const pack = buildPack([
  { url: '/a', html: "<body><h1 id=a>O'zgaruvchilar</h1><p>Massivlarning metodlari va addEventListener</p></body>" },
  { url: '/b', html: '<body><h1 id=b>Boshqa sahifa</h1><p>Hech narsa</p></body>' }
])
const site = await SiteSearch.open(pack)
for (const q of ['ozgaruvchi', 'Ўзгарувчи', 'massiv', 'event listener']) {
  const { results } = await site.search(q)
  assert.equal((await results[0].data()).url, '/a#a', q)
}
const cjsSite = require('@mohirlab/litesearch/site')
assert.equal(typeof cjsSite.SiteSearch.open, 'function')
const cjsResults = (await (await cjsSite.SiteSearch.open(pack)).search('massiv')).results
assert.equal((await cjsResults[0].data()).url, '/a#a')
console.log(`litesearch smoke test passed on Node ${process.versions.node}`)
