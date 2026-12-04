# Changelog

## 0.2.0 (2026-12-05)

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
  - Against Pagefind: the first search of a visit downloads 37 KB instead
    of 164 KB on mohirdox, 131 KB instead of 1.8 MB on a 36× larger site;
    the right page is in the first five results for 99–100% of known-item
    queries on mohirdox, where Pagefind finds 0.5–93.7%.
- The `litesearch` crate no longer depends on `serde` (it was unused). (#16)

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
