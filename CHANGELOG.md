# Changelog

## Unreleased

- **Site search for large static sites** (`@mohirlab/litesearch/site`, and
  the Rust crate's `site` feature). A replacement for Pagefind, where the cost
  of a query does not grow with the size of the site:
  - One pack file read with HTTP range requests. The best results of each
    word are stored with the word, scores are computed at build time.
  - Typo tolerance, completions, Uzbek word roots, apostrophe variants and
    omitted apostrophes, Cyrillic, keyboard layout correction, camelCase
    words, `c++`/`c#`, code blocks in their own field.
  - Results by section, grouped by page, with excerpts and highlighting.
  - A 7 KB client (gzipped), no WebAssembly in the browser.
  - The builder reads any static site's HTML: `npx litesearch-site`, a
    VitePress `buildEnd` hook, or natively with
    `cargo install litesearch --features cli`.
  - On mohirdox, against Pagefind: 3.4× less data and 1.65× faster for the
    first search, and the right page in the first five results 98–99.8% of
    the time where Pagefind finds it 0.8–80.5% of the time.

## 0.1.1 (2026-12-04)

- **Fixed:** TypeScript types for CommonJS (`require`) users. CommonJS
  TypeScript files (`.cts`, or `module: node16`/`nodenext` CommonJS projects)
  could not use the types: `node16` refused the import (TS1471) and `nodenext`
  typed `LiteSearch` as not constructable. The package now ships CommonJS
  declarations (`types/*.d.cts`) for its `require` entry points. (#13)
- `require('@mohirlab/litesearch').LiteSearch` now works, like the ES module's
  named export.

## 0.1.0 (2026-12-04)

First release: a Rust port of MiniSearch 7.2.0.

- **Rust crate `litesearch`:** the search engine, with a native `LiteSearch`
  API for JSON documents. It covers:
  - a radix tree with exact, prefix and fuzzy matching
  - BM25+ ranking
  - query combination
  - auto-suggestions
  - document removal and vacuuming
  - MiniSearch-compatible serialization, with a resumable loader
- **npm package `@mohirlab/litesearch`:** MiniSearch's JavaScript API on the Rust engine,
  compiled to WebAssembly and embedded in the package.
  - Same results as MiniSearch, down to tie-breaking, term order and UTF-16
    semantics (emoji and lone surrogates included).
  - `JSON.stringify(index)` output is byte-identical to MiniSearch's, and
    errors MiniSearch throws are thrown with its exact messages.
  - Faster than MiniSearch on every benchmark: indexing about 3.6×, searches
    1.5–5.5×, loading 2× and saving 1.6× faster.
  - Uses about 3.5× less memory.
  - The WebAssembly module is built for size and embedded deflate-compressed:
    about 102 KB minified and gzipped.
- **`@mohirlab/litesearch/vite`:** a Vite plugin to use LiteSearch in place of
  MiniSearch, for example in VitePress local search.
- **LiteSearch-only additions:**
  - `LiteSearch.init()`, for asynchronous WebAssembly compilation
  - `free()` / `[Symbol.dispose]`, for immediate memory release
  - `loadJSONAsync`, which really yields to the event loop while parsing
- **Robustness:**
  - Corrupt or hostile serialized indexes, absurd options and misuse produce
    errors, never a WebAssembly trap.
  - Fuzzed in Rust and JavaScript.
- **MiniSearch bugs not reproduced:**
  - corruption after deleting through `atPrefix` views
  - a stale `SearchableMap#size`
  - `RangeError` on large fuzzy distances
  - edit-distance overflow for queries of 256 characters or more
