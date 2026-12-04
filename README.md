# LiteSearch

[![CI](https://github.com/otabekoff/litesearch/actions/workflows/ci.yml/badge.svg)](https://github.com/otabekoff/litesearch/actions/workflows/ci.yml)
[![npm](https://img.shields.io/npm/v/@mohirlab/litesearch)](https://www.npmjs.com/package/@mohirlab/litesearch)
[![crates.io](https://img.shields.io/crates/v/litesearch)](https://crates.io/crates/litesearch)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

LiteSearch is a full-text search engine written in Rust, for the browser, Node
and native Rust programs. It is a port of
[MiniSearch](https://github.com/lucaong/minisearch) with the same API and the
same features. It returns the same results, scores and rankings as MiniSearch,
and its serialized indexes are interchangeable with MiniSearch's.

- **npm package** ([`packages/litesearch`](packages/litesearch)): a drop-in
  replacement for `minisearch`, compiled to WebAssembly. It also works as the
  engine of [VitePress local search](#vitepress).
- **Rust crate** ([`crates/litesearch`](crates/litesearch)): the engine itself,
  usable directly from Rust.
- **Site search** ([`@mohirlab/litesearch/site`](#site-search-for-large-sites)):
  search for large static sites, a replacement for Pagefind. A query reads
  only the part of the index it needs, so its cost does not grow with the
  site. Built for [mohirdox](https://github.com/otabekoff/mohirdox) and sites
  like it, with typo tolerance and Uzbek-aware matching.

```js
import LiteSearch from '@mohirlab/litesearch'

const liteSearch = new LiteSearch({ fields: ['title', 'text'], storeFields: ['title'] })
liteSearch.addAll(documents)
liteSearch.search('zen art motorcycle', { prefix: true, fuzzy: 0.2 })
```

## How fast is it?

LiteSearch is faster than MiniSearch at everything MiniSearch benchmarks. These
are operations per second on MiniSearch's own benchmark corpus (the *Divina
Commedia*, 14,097 lines, 13,497 terms), with the npm package in Node 24. Higher
is better.

| Operation | MiniSearch | LiteSearch | Speedup |
|---|---:|---:|---:|
| Indexing: `addAll` (14k lines) | 14 | 50 | **3.6×** |
| Exact: `search("virtute")` | 134.8k | 229.1k | **1.7×** |
| Exact: `search("virtute conoscenza")` | 92.6k | 164.9k | **1.8×** |
| Prefix: `search("virtu", { prefix })` | 33.4k | 83.7k | **2.5×** |
| Prefix: `search("a", { prefix })` (huge result) | 219 | 728 | **3.3×** |
| Fuzzy: `search("virtute", { fuzzy: 1 })` | 47.2k | 69.1k | **1.5×** |
| Fuzzy: `search("virtu", { fuzzy: 2 })` | 4.3k | 8.9k | **2.1×** |
| Fuzzy: `search("virtute", { fuzzy: 4 })` | 418 | 962 | **2.3×** |
| Prefix + fuzzy: `"virtute conoscienza"` | 5.4k | 9.8k | **1.8×** |
| AND: `"nel mezzo del cammin"` | 5.0k | 27.5k | **5.5×** |
| Ranking: `search("vi", { prefix, fuzzy: 0.4 })` | 309 | 1.2k | **3.7×** |
| Filtered: `search("virtu", { prefix, filter })` | 36.1k | 76.7k | **2.1×** |
| `autoSuggest("vir")` | 22.2k | 71.2k | **3.2×** |
| `autoSuggest("virtute cano")` | 117.6k | 263.7k | **2.2×** |
| Wildcard search | 617 | 1.5k | **2.5×** |
| VitePress-like: typing "michael jackson" (10 searches) | 351 | 964 | **2.7×** |
| Load: `loadJSON` (1.6 MB index) | 27 | 53 | **2.0×** |
| Serialize: `JSON.stringify(index)` | 17 | 26 | **1.6×** |

The "VitePress-like" row searches the Billboard dataset with VitePress's local
search options (prefix, fuzzy 0.2, field boosts, stored fields), once per
keystroke.

**Memory:** the index takes about **3.3–3.7× less memory**: 4.6 MB against
15.0 MB on this corpus, and 1.6 MB against 6.1 MB on the Billboard dataset
(5,086 songs). The WebAssembly module itself adds a fixed ~2 MB.

Run the comparison yourself in `packages/litesearch`: `npm run bench` and
`npm run bench:memory`.

### The trade-off: bundle size

LiteSearch's engine is a WebAssembly module (200 KB), embedded in the package
compressed. This keeps `new LiteSearch()` synchronous like MiniSearch's
constructor, with no extra file to serve. Minified, as an app bundles them:

| | Minified | Gzipped | Brotli |
|---|---:|---:|---:|
| MiniSearch 7.2.0 | 17.2 KB | 5.7 KB | 5.2 KB |
| LiteSearch 0.1.0 | 147.4 KB | 102.1 KB | 99.5 KB |

That is about 96 KB more to download (gzipped). In VitePress, the search box
chunk, loaded when search is first opened, grows from 21.5 KB to 118 KB
gzipped. For a documentation site, weigh that download against the speed. On
disk the npm package is smaller than MiniSearch's: 459 KB unpacked, against
827 KB.

The module is built for size (`opt-level = "s"`); a speed-optimized build is
about 10 KB larger and somewhat faster (`LITESEARCH_OPT_LEVEL=3 npm run build`).

## VitePress

VitePress's local search box imports `minisearch`. There are two ways to make
it use LiteSearch.

**1. The Vite plugin (client side only).** VitePress keeps building the index
with MiniSearch at build time. The search box loads and searches it with
LiteSearch, which reads MiniSearch's format.

```js
// .vitepress/config.js
import { defineConfig } from 'vitepress'
import liteSearch from '@mohirlab/litesearch/vite'

export default defineConfig({
  themeConfig: { search: { provider: 'local' } },
  vite: { plugins: [liteSearch()] }
})
```

**2. A package manager override (client and build time).** This replaces
MiniSearch everywhere, so build-time indexing runs on LiteSearch too.

```jsonc
// package.json (npm). With pnpm use "pnpm": { "overrides": … }, with Yarn "resolutions".
{
  "overrides": { "minisearch": "npm:@mohirlab/litesearch@^0.2.0" }
}
```

[`examples/vitepress`](examples/vitepress) is a working site using the plugin.
Both setups were tested with VitePress 1.6 in Chrome, in dev and production
builds.

## Site search for large sites

MiniSearch-style search, LiteSearch included, loads the whole index into the
browser. On mohirdox (1,215 pages, 10 MB of text) that is 10.7 MB of JSON,
1.6–2.5 MB compressed, before the first search. Faster code does not shrink
the download, so large sites need a different design:

- **One pack file, read with HTTP range requests.** Static hosting is enough.
- **Impact-ordered postings.** Scores are computed at build time and each
  word stores its best sections, so a query reads a few kilobytes per word
  instead of lists that grow with the site.
- **Matching for real users:** typos, completions, Uzbek word roots
  (`massivlarning` → `massiv`), every apostrophe form and none
  (`o‘zgaruvchi`, `ozgaruvchi`), Cyrillic, a Russian keyboard layout
  (`сщтыщду` → `console`), camelCase words and `c++`.
- **A 7 KB client**, no WebAssembly in the browser; the builder is Rust,
  natively or as WebAssembly in Node, and reads any static site's HTML.

```sh
npx litesearch-site --site dist --clean-urls
```

```js
import { SiteSearch } from '@mohirlab/litesearch/site'
const search = await SiteSearch.open('/litesearch/index.pack')
const { results } = await search.search("o'zgaruvchilar")
const { url, title, excerpt } = await results[0].data()
```

Against Pagefind, in Chrome with a throttled mobile connection, the first
search of a visit downloads 37 KB instead of 164 KB on mohirdox, and 131 KB
instead of 1.8 MB on Uzbek Wikipedia (250,343 pages, 36× mohirdox), where
results show in 1.8 s instead of 8.4 s. While typing, both show results in
one round trip. The right page is in the first five results for 99–100% of
known-item queries on mohirdox (as written, other suffixes, typos, no
apostrophes, Cyrillic), where Pagefind finds 0.5–93.7%. See the
[package README](packages/litesearch#site-search-for-large-static-sites)
for the setup, VitePress integration and all measurements.

## Correctness

LiteSearch behaves like MiniSearch down to details that change results: score
ties, the order of matched terms, JavaScript's ordering of integer-like object
keys, and Unicode. It works on UTF-16 code units like JavaScript, so emoji and
even malformed strings (lone surrogates) give the same results. This is
checked in several ways:

- **MiniSearch's own test suites** (165 tests) run against the npm package,
  unchanged apart from the import line. That includes error messages:
  LiteSearch throws MiniSearch's exact errors.
- **Differential tests** run random documents and operations through both
  engines and require identical output: results, scores (to 1e-12), match
  details, suggestions and serialized indexes. The documents mix Unicode,
  emoji, numbers and punctuation. The operations are add, remove, discard,
  replace, vacuum, searches with every option, and serialization in both
  directions. CI runs a few dozen seeds; locally they have been run with 300
  seeds (over 100,000 searches), and the `SearchableMap` suite with 2,000.
- **`JSON.stringify(index)` is byte-identical** to MiniSearch's, including
  escapes, emoji and lone surrogates.
- **Rust tests** load an index serialized by MiniSearch, reproduce MiniSearch's
  results, and serialize the same JSON.

### Robustness

In WebAssembly, a crash would take down every index in the page. LiteSearch is
built so that bad input produces ordinary errors:

- Corrupt or hostile serialized indexes are rejected with an error, never a
  crash or an oversized allocation. This is fuzzed with 20,000 random mutations
  in Rust and 1,500 in JavaScript.
- Everything passed into WebAssembly is bounds-checked; misuse (freed
  instances, callbacks that call back into the index or throw, absurd options)
  ends in an `Error`, and indexes keep working afterwards.
- Random sequences of operations keep the index consistent (checked after
  every step).

### Differences from MiniSearch

- Errors only LiteSearch can raise (a serialized index failing validation,
  for example) start with `LiteSearch:`; all others are MiniSearch's.
- Where MiniSearch has bugs, LiteSearch does not reproduce them:
  - Deleting through an `atPrefix` view can corrupt MiniSearch's tree.
  - MiniSearch's `SearchableMap#size` can be stale after deleting through a
    view.
  - MiniSearch throws a `RangeError` for very large fuzzy distances. LiteSearch
    matches all terms within the distance.
  - In MiniSearch, edit distances overflow for queries of 256 characters or
    more.
- LiteSearch validates serialized indexes more strictly. It rejects field IDs
  of 65,536 or more, and document IDs beyond `nextId`; MiniSearch never writes
  either.
- Queries nested more than 1,000 levels deep throw an error.

## Project layout

```
crates/litesearch/        Rust engine: radix tree, fuzzy search, BM25+, queries, serialization
crates/litesearch-wasm/   WebAssembly bindings (wasm-bindgen) used by the npm package
crates/litesearch/src/site/        Site search: HTML extraction, text analysis, pack builder
crates/litesearch-site-wasm/       The site search builder as WebAssembly, for Node
packages/litesearch/src/site/      Site search client, Node builder API, VitePress integration
packages/litesearch/      npm package: MiniSearch-compatible JavaScript API, tests, benchmarks
examples/vitepress/       VitePress site using LiteSearch for local search
scripts/gen-unicode.mjs   Generates the tokenizer's Unicode tables from the JS engine
minisearch/               The original MiniSearch repository (reference, with its git history)
```

### How it works

The JavaScript class keeps what has to stay in JavaScript: document IDs (any
value), stored fields and user callbacks. Tokenizing, indexing, scoring, prefix
and fuzzy matching, query combination, vacuuming and serialization run in Rust.

The two sides share a buffer in WebAssembly memory, so data crosses with almost
no copying or parsing:

- **Documents:** `addAll` encodes all document texts straight into the shared
  buffer.
- **Queries:** a query is written there as a compact binary plan (numbers and
  UTF-16 code units).
- **Results:** they come back as typed arrays, read directly from WebAssembly
  memory. Strings JavaScript already knows, such as query terms and field
  names, are never sent back.

Searching reuses all of its buffers, so a search allocates almost nothing.

On the Rust side:

- **Exact lookups** go through a hash map.
- **Prefix and fuzzy search** walk a radix tree that reproduces MiniSearch's
  iteration order.
- **Keys** are stored in CESU-8, which splits and compares strings by UTF-16
  code unit, as JavaScript does.
- **Field lengths** are stored by column, so scoring reads them sequentially.
- **Fuzzy matching** runs a Levenshtein automaton over the tree, bounded so
  that no query can exhaust memory.

## Building and testing

Requirements: Rust (stable) with the `wasm32-unknown-unknown` target,
[`wasm-bindgen-cli`](https://crates.io/crates/wasm-bindgen-cli) 0.2.108, and
Node 18 or later.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.108

cargo test                      # Rust engine, fuzz and robustness tests
cd packages/litesearch
npm install
npm run build                   # compile to WebAssembly and bundle
npm test                        # MiniSearch's suites, differential and robustness tests, types
npm run bench                   # LiteSearch vs MiniSearch
```

## Contributing

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md). Please
report security issues privately ([SECURITY.md](SECURITY.md)).

## License and credits

MIT. LiteSearch is a port of [MiniSearch](https://github.com/lucaong/minisearch)
by Luca Ongaro (MIT). Its API, algorithms, documentation and test suites are
the basis of this project.
