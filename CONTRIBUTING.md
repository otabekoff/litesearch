# Contributing to LiteSearch

Thanks for your interest! Bug reports, questions and pull requests are welcome.

LiteSearch's promise is to behave exactly like MiniSearch, only faster. So the
most valuable bug reports show a difference from MiniSearch: include the
documents, options and query, and both libraries' outputs.

## Setup

You need Rust (stable, 1.87 or later) with the `wasm32-unknown-unknown`
target, [`wasm-bindgen-cli`](https://crates.io/crates/wasm-bindgen-cli) 0.2.108
(the version must match the `wasm-bindgen` crate), and Node 22 or later for the
test suite.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.108

cargo test                  # the Rust engine
cd packages/litesearch
npm install
npm run build               # compile to WebAssembly, embed, bundle
npm test                    # all JavaScript tests and the type check
npm run bench               # compare with MiniSearch
```

## Where things are

- `crates/litesearch`: the engine (pure Rust). `src/query.rs` runs searches,
  `src/radix.rs` is the radix tree with prefix and fuzzy search, `src/serial.rs`
  reads and writes MiniSearch's JSON format.
- `crates/litesearch-wasm`: the WebAssembly bindings. Everything read from
  JavaScript is bounds-checked: keep it that way (a panic in WebAssembly aborts
  the whole module).
- `packages/litesearch`: the npm package. `src/index.js` is the
  MiniSearch-compatible API, `test/` holds MiniSearch's own test suite (kept
  verbatim apart from its import), differential tests against MiniSearch,
  and robustness tests.

## Guidelines

- **Match MiniSearch.** If a change affects results, the differential tests
  (`test/differential.test.js`) must still pass; run them with more seeds with
  `SEEDS=300 npx vitest run test/differential.test.js`.
- **No panics on any input.** Code reachable from JavaScript must return errors
  instead. `crates/litesearch/tests/robustness.rs` fuzzes the loader and random
  operation sequences; extend it when you add input paths.
- **Measure performance.** Use `npm run bench` (and
  `cargo run --release --example profile -- packages/litesearch/bench/data/divina-commedia.json`
  for the engine alone), before and after.
- Run `cargo fmt` and `cargo clippy --workspace --all-targets -- -D warnings`.
- Update `CHANGELOG.md` for changes users will notice.

## Releasing

Releases are published from GitHub Actions with trusted publishing (OIDC): no
tokens are stored anywhere. The repository `otabekoff/litesearch` and the
workflow `release.yml` are registered as trusted publisher of the npm package
and of the crate.

1. Update the version in `Cargo.toml` (workspace, then `cargo update -w`) and
   `packages/litesearch/package.json` (`npm version X.Y.Z --no-git-tag-version`),
   and add a `## X.Y.Z (date)` section to `CHANGELOG.md`: it becomes the
   release notes, and the workflow stops if it is missing.
2. Merge to `main`, then tag: `git tag v0.2.0 && git push origin v0.2.0`.
3. The `Release` workflow tests everything, publishes the npm package (with
   provenance) and the crate, and creates the GitHub release. Versions already
   published are skipped, so after a partial failure, re-run the workflow.

By contributing, you agree that your contributions are licensed under the MIT
license.
