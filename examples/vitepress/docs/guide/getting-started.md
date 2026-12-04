# Getting started

LiteSearch is a full-text search engine with the same API as MiniSearch,
written in Rust and compiled to WebAssembly.

## Installation

Install the package with npm, then create an index with the fields to search.

## Indexing documents

Documents are plain objects with an ID field. Add them one by one with `add`,
or in bulk with `addAll`.
