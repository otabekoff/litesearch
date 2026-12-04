// Generates crates/litesearch/tests/fixtures/minisearch.json: an index
// serialized by MiniSearch, plus MiniSearch's results for some searches. The
// Rust tests check that the crate loads the index and reproduces the results.
import { writeFileSync } from 'node:fs'
import MiniSearch from 'minisearch'

const documents = [
  { id: 1, title: 'Moby Dick', text: 'Call me Ishmael. Some years ago, never mind how long precisely...', category: 'fiction' },
  { id: 2, title: 'Zen and the Art of Motorcycle Maintenance', text: 'I can see by my watch, without taking my hand from the left grip of the cycle...', category: 'fiction' },
  { id: 3, title: 'Neuromancer', text: 'The sky above the port was the color of television, tuned to a dead channel.', category: 'fiction' },
  { id: 4, title: 'Zen and the Art of Archery', text: 'At first sight it must seem intolerably degrading for Zen to be associated with something so mundane as archery.', category: 'non-fiction' },
  { id: 'five', title: 'L\'Étranger', text: 'Aujourd\'hui, maman est morte. Ou peut-être hier, je ne sais pas.', category: 'fiction' },
  { id: 6, title: 'Summer of 2015', text: 'Summertime, summit, sum: 2015 was a summer of sums.', category: 'blog' }
]
const options = { fields: ['title', 'text'], storeFields: ['title', 'category'] }
const ms = new MiniSearch(options)
ms.addAll(documents)

// A loaded index can order prefix and fuzzy matches differently from the
// original (the tree is rebuilt in serialized order), so record both.
const loaded = MiniSearch.loadJSON(JSON.stringify(ms), options)
const simplify = (results) => results.map(({ id, score, terms, queryTerms, match }) => ({ id, score, terms, queryTerms, match: Object.entries(match) }))

const searches = [
  ['zen art motorcycle', {}],
  ['zen', { prefix: true }],
  ['ishmal', { fuzzy: 0.2 }],
  ['art zen', { combineWith: 'AND' }],
  ['zen archery', { combineWith: 'AND_NOT' }],
  ['sum 2015', { prefix: true, boost: { title: 2 } }],
  ['étranger', {}],
  ['moby', { fields: ['text'] }],
  ['sky', { fuzzy: 1, prefix: true, bm25: { k: 1.5, b: 0.5, d: 0.3 } }]
].map(([query, o]) => ({
  query,
  options: o,
  results: simplify(ms.search(query, o)),
  loadedResults: simplify(loaded.search(query, o))
}))
const suggestions = ['zen ar', 'sum'].map((query) => ({ query, results: ms.autoSuggest(query) }))

writeFileSync(new URL('../../../crates/litesearch/tests/fixtures/minisearch.json', import.meta.url),
  JSON.stringify({ documents, index: JSON.stringify(ms), searches, suggestions }, null, 1) + '\n')
console.log('fixture written')
