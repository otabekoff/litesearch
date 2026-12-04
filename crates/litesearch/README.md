# litesearch

A full-text search engine in Rust: a port of
[MiniSearch](https://github.com/lucaong/minisearch) with the same features and
the same results.

- Exact, prefix and fuzzy (Levenshtein) matching
- BM25+ ranking, with field, term and document boosting
- `OR`, `AND` and `AND_NOT` query combination, nested queries, wildcard
- Auto-suggestions
- Adding, removing, discarding and replacing documents, and vacuuming
- MiniSearch's JSON serialization format: indexes built by MiniSearch load
  here, and the other way round

The same engine powers the [`@mohirlab/litesearch`](https://www.npmjs.com/package/@mohirlab/litesearch)
npm package through WebAssembly.

```rust
use litesearch::{CombineWith, LiteSearch, Options, SearchOptions};
use serde_json::json;

let mut index = LiteSearch::new(Options::new(&["title", "text"]).store_fields(&["title"]));
index.add_all(&[
    json!({ "id": 1, "title": "Moby Dick", "text": "Call me Ishmael. Some years ago..." }),
    json!({ "id": 2, "title": "Zen and the Art of Motorcycle Maintenance", "text": "I can see by my watch..." }),
    json!({ "id": 3, "title": "Zen and the Art of Archery", "text": "At first sight it must seem..." }),
])?;

let results = index.search("zen art", &SearchOptions { combine_with: CombineWith::And, ..Default::default() });
assert_eq!(results.len(), 2);

let typo = index.search("ishmail", &SearchOptions { fuzzy: 0.2, ..Default::default() });
assert_eq!(typo[0].id, json!(1));
assert_eq!(typo[0].stored["title"], "Moby Dick");

let suggestions = index.auto_suggest("zen ar", None);
assert_eq!(suggestions[0].suggestion, "zen archery art");

// MiniSearch-compatible serialization.
let json = index.to_json();
let loaded = LiteSearch::load_json(&json, Options::new(&["title", "text"]).store_fields(&["title"]))?;
assert_eq!(loaded.document_count(), 3);
# Ok::<(), litesearch::Error>(())
```

For full control, [`Index`](https://docs.rs/litesearch/latest/litesearch/index/struct.Index.html)
works with dense numeric document IDs and resolved
[`Query`](https://docs.rs/litesearch/latest/litesearch/query/enum.Query.html)
plans, including per-term fuzziness, prefix and boosts, and document boosting
through a callback.

## Site search

With the `site` feature, [`site`](https://docs.rs/litesearch/latest/litesearch/site/index.html)
builds search packs for static sites, read by the `@mohirlab/litesearch/site`
JavaScript client with HTTP range requests. The `cli` feature adds the
`litesearch-site` command:

```sh
cargo install litesearch --features cli
litesearch-site --site dist --preset vitepress --clean-urls
```

## License

MIT. Based on MiniSearch by Luca Ongaro (MIT).
