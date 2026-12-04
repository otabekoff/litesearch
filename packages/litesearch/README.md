# litesearch

A full-text search engine for the browser and Node, written in Rust and
compiled to WebAssembly. It has [MiniSearch](https://github.com/lucaong/minisearch)'s
API and returns the same results, but it is faster at everything MiniSearch
benchmarks:

- indexing is 3.6× faster
- searches are 1.5–5.5× faster
- auto-suggest is 2.2–3.2× faster
- loading indexes is 2× faster, and saving them 1.6× faster

It also uses about 3.5× less memory.

```sh
npm install @mohirlab/litesearch
```

```js
import LiteSearch from '@mohirlab/litesearch'

const documents = [
  { id: 1, title: 'Moby Dick', text: 'Call me Ishmael. Some years ago...', category: 'fiction' },
  { id: 2, title: 'Zen and the Art of Motorcycle Maintenance', text: 'I can see by my watch...', category: 'fiction' },
  { id: 3, title: 'Neuromancer', text: 'The sky above the port was...', category: 'fiction' },
  { id: 4, title: 'Zen and the Art of Archery', text: 'At first sight it must seem...', category: 'non-fiction' }
]

const liteSearch = new LiteSearch({
  fields: ['title', 'text'],          // fields to index
  storeFields: ['title', 'category']  // fields to return with results
})

liteSearch.addAll(documents)

liteSearch.search('zen art motorcycle')
// => [{ id: 2, title: 'Zen and the Art of Motorcycle Maintenance', category: 'fiction', score: 9.93, match: { … }, … },
//     { id: 4, title: 'Zen and the Art of Archery', category: 'non-fiction', score: 3.71, match: { … }, … }]

liteSearch.search('moby', { prefix: true, fuzzy: 0.2, boost: { title: 2 } })
liteSearch.autoSuggest('zen ar')
// => [{ suggestion: 'zen archery art', terms: ['zen', 'archery', 'art'], score: 3.49 },
//     { suggestion: 'zen art', terms: ['zen', 'art'], score: 2.37 }]
```

## Coming from MiniSearch

The API is MiniSearch's, so the
[MiniSearch documentation](https://lucaong.github.io/minisearch/) applies.
LiteSearch supports all of it:

- indexing with `add`, `addAll` and `addAllAsync`, custom `tokenize`,
  `processTerm`, `extractField` and `stringifyField`
- `remove`, `removeAll`, `discard`, `discardAll` and `replace`
- vacuuming, both automatic and with `vacuum()`
- prefix, fuzzy and combined queries with `AND`, `OR` and `AND_NOT`
- nested queries and the `wildcard`
- field, term and document boosting, BM25 parameters and result filters
- `autoSuggest`
- `toJSON`, `loadJSON` and `loadJS` (plus their async versions), and
  `getDefault`
- `@mohirlab/litesearch/SearchableMap`

Switching is a one-line change:

```diff
- import MiniSearch from 'minisearch'
+ import MiniSearch from '@mohirlab/litesearch'
```

Indexes serialized by MiniSearch load in LiteSearch, and the other way round.

LiteSearch adds three things:

| | |
|---|---|
| `await LiteSearch.init()` | Optional. Compiles the WebAssembly module asynchronously. Without it, the first `new LiteSearch()` compiles it synchronously (a few milliseconds). |
| `liteSearch.free()` / `using` | Optional. Releases the index's memory at once instead of when the object is garbage collected. Useful when creating many indexes in a loop. |
| `@mohirlab/litesearch/vite` | A Vite plugin that makes `minisearch` imports resolve to LiteSearch (see VitePress below). |

## VitePress

VitePress's local search uses MiniSearch. To run it on LiteSearch, add the
plugin:

```js
// .vitepress/config.js
import { defineConfig } from 'vitepress'
import liteSearch from '@mohirlab/litesearch/vite'

export default defineConfig({
  themeConfig: { search: { provider: 'local' } },
  vite: { plugins: [liteSearch()] }
})
```

The plugin only covers the search box in the browser: VitePress still builds
the index with MiniSearch, and LiteSearch loads it. To build the index with
LiteSearch too, replace `minisearch` with a package manager override instead:

```jsonc
// package.json (npm). With pnpm use "pnpm": { "overrides": … }, with Yarn "resolutions".
{ "overrides": { "minisearch": "npm:@mohirlab/litesearch@^0.1.0" } }
```

## Performance

These are operations per second on MiniSearch's benchmark corpus (14,097
lines), in Node 24. Higher is better.

| Operation | MiniSearch | LiteSearch | |
|---|---:|---:|---:|
| `addAll` (14k lines) | 14 | 50 | **3.6×** |
| `search("virtute")` (single exact term) | 134.8k | 229.1k | **1.7×** |
| `search("virtu", { prefix })` | 33.4k | 83.7k | **2.5×** |
| `search("virtute", { fuzzy: 1 })` | 47.2k | 69.1k | **1.5×** |
| `search("virtu", { fuzzy: 2 })` | 4.3k | 8.9k | **2.1×** |
| `search("virtute conoscienza", { prefix, fuzzy: 0.2 })` | 5.4k | 9.8k | **1.8×** |
| `search("nel mezzo del cammin", { combineWith: 'AND' })` | 5.0k | 27.5k | **5.5×** |
| `autoSuggest("vir")` | 22.2k | 71.2k | **3.2×** |
| Typing a query with VitePress's options (10 searches) | 351 | 964 | **2.7×** |
| `loadJSON` (1.6 MB) | 27 | 53 | **2.0×** |
| `JSON.stringify(index)` | 17 | 26 | **1.6×** |


The index uses 4.6 MB of memory where MiniSearch uses 15.0 MB, plus a fixed
~2 MB for the WebAssembly module.

**Size.** The WebAssembly engine is embedded in the package (compressed), so
there is no extra file to serve and no async setup. Minified and gzipped,
LiteSearch adds about 102 KB to a bundle, against 5.7 KB for MiniSearch. That
is the cost of the speed. It matters most for small sites that load search
eagerly. VitePress loads search only when it is first opened.

## Compatibility

- Node 18+, and every browser with WebAssembly (all current ones). The package
  works with bundlers without configuration, and can be used from `import` or
  `require`.
- **TypeScript** declarations are included, for both: `import LiteSearch from
  '@mohirlab/litesearch'`, or `import LiteSearch = require('@mohirlab/litesearch')`
  in CommonJS, where types are under the class (`LiteSearch.SearchResult`).
- **Results** are identical to MiniSearch's, including tie-breaking, the order
  of matched terms, and Unicode handling: emoji and even malformed strings
  (lone surrogates) behave exactly as in MiniSearch. `JSON.stringify(index)`
  produces the same bytes. LiteSearch runs MiniSearch's own test suites, plus
  differential tests against MiniSearch on random data.
- **Robust:** corrupt indexes, absurd options and misuse produce ordinary
  errors, and indexes keep working.
- **Differences:**
  - Errors only LiteSearch can raise (such as a corrupt serialized index)
    start with `LiteSearch:`; MiniSearch's errors are reproduced exactly.
  - Bugs of MiniSearch are not reproduced: deleting through `atPrefix` views,
    which can corrupt MiniSearch's tree, works correctly, and very large fuzzy
    distances work instead of throwing.
  - Serialized indexes are validated more strictly.
  - Queries nested more than 1,000 levels deep throw.

## License

MIT. Based on [MiniSearch](https://github.com/lucaong/minisearch) by Luca
Ongaro (MIT).
