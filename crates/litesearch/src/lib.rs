//! # LiteSearch
//!
//! A tiny but blazingly fast full-text search engine: a Rust port of
//! [MiniSearch](https://github.com/lucaong/minisearch), with the same features
//! and the same results, ranking and serialization format.
//!
//! - Exact, prefix and fuzzy (Levenshtein) matching, with per-term options
//! - BM25+ ranking with field and term boosting
//! - `OR`, `AND` and `AND_NOT` query combination, nested queries and a wildcard
//! - Auto-suggestions
//! - Adding, removing, discarding and replacing documents, with vacuuming
//! - MiniSearch-compatible JSON serialization (load indexes built by MiniSearch)
//!
//! ```
//! use litesearch::{LiteSearch, Options, SearchOptions};
//! use serde_json::json;
//!
//! let mut ls = LiteSearch::new(Options::new(&["title", "text"]).store_fields(&["title"]));
//! ls.add_all(&[
//!     json!({ "id": 1, "title": "Moby Dick", "text": "Call me Ishmael." }),
//!     json!({ "id": 2, "title": "Zen and the Art of Motorcycle Maintenance", "text": "I can see by my watch..." }),
//! ]).unwrap();
//!
//! let results = ls.search("zen art", &SearchOptions::default());
//! assert_eq!(results[0].id, json!(2));
//!
//! let fuzzy = ls.search("ishmail", &SearchOptions { fuzzy: 0.2, ..Default::default() });
//! assert_eq!(fuzzy[0].id, json!(1));
//! ```
//!
//! The lower-level [`Index`] works with dense numeric document IDs and
//! resolved [`Query`] plans; it is what the WebAssembly build uses.

pub mod cesu;
mod fieldlen;
pub mod index;
pub mod jsfmt;
mod json;
pub mod query;
pub mod radix;
mod serial;
#[cfg(feature = "site")]
pub mod site;
pub mod terms;
pub mod tokenize;
mod unicode_tables;

use std::collections::HashMap;
use std::fmt;

use serde_json::{Map, Value};

pub use index::{Index, Warning};
pub use json::JsonError;
pub use query::{CombineWith, FieldBoost, Query, SearchOutput, TermOptions, TermQuery};
pub use radix::{RadixTree, StructureEvent};
pub use serial::{LoadedExtras, Loader};
pub use terms::TermIndex;

/// Errors from [`LiteSearch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// BM25+ parameters (defaults: `k = 1.2`, `b = 0.7`, `d = 0.5`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bm25 {
    pub k: f64,
    pub b: f64,
    pub d: f64,
}

impl Default for Bm25 {
    fn default() -> Self {
        Bm25 { k: 1.2, b: 0.7, d: 0.5 }
    }
}

/// Search options (MiniSearch's `SearchOptions`, without callbacks).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchOptions {
    /// Fields to search (default: all indexed fields).
    pub fields: Option<Vec<String>>,
    /// Field boosts, e.g. `[("title", 2.0)]`.
    pub boost: Vec<(String, f64)>,
    /// Match terms by prefix.
    pub prefix: bool,
    /// Fuzziness: 0 for none, below 1 a fraction of the term length, 1 or more
    /// an absolute maximum edit distance.
    pub fuzzy: f64,
    /// Upper bound on the edit distance when `fuzzy` is a fraction.
    pub max_fuzzy: f64,
    pub combine_with: CombineWith,
    /// Relative weight of fuzzy matches (default 0.45).
    pub fuzzy_weight: f64,
    /// Relative weight of prefix matches (default 0.375).
    pub prefix_weight: f64,
    pub bm25: Bm25,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            fields: None,
            boost: Vec::new(),
            prefix: false,
            fuzzy: 0.0,
            max_fuzzy: 6.0,
            combine_with: CombineWith::Or,
            fuzzy_weight: 0.45,
            prefix_weight: 0.375,
            bm25: Bm25::default(),
        }
    }
}

/// Index options.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Fields to index.
    pub fields: Vec<String>,
    /// Name of the ID field (default `"id"`).
    pub id_field: String,
    /// Fields to store and return with results.
    pub store_fields: Vec<String>,
}

impl Options {
    /// Options indexing the given fields.
    pub fn new(fields: &[&str]) -> Self {
        Options {
            fields: fields.iter().map(|s| s.to_string()).collect(),
            id_field: "id".into(),
            store_fields: Vec::new(),
        }
    }

    /// Sets the fields to store.
    pub fn store_fields(mut self, fields: &[&str]) -> Self {
        self.store_fields = fields.iter().map(|s| s.to_string()).collect();
        self
    }

    /// Sets the ID field.
    pub fn id_field(mut self, field: &str) -> Self {
        self.id_field = field.to_owned();
        self
    }
}

/// A search result.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchResult {
    pub id: Value,
    pub score: f64,
    /// Matched document terms.
    pub terms: Vec<String>,
    /// Matched query terms.
    pub query_terms: Vec<String>,
    /// For each matched term, the fields it was found in.
    pub matches: Vec<(String, Vec<String>)>,
    /// The document's stored fields.
    pub stored: Map<String, Value>,
}

/// An auto-suggestion.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub suggestion: String,
    pub terms: Vec<String>,
    pub score: f64,
}

/// A full-text index of JSON documents, with MiniSearch's API.
pub struct LiteSearch {
    options: Options,
    field_ids: Vec<(String, u32)>,
    index: Index,
    ids: HashMap<u32, Value>,
    short_ids: HashMap<String, u32>,
    stored: HashMap<u32, Map<String, Value>>,
}

/// JavaScript `String(value)` for JSON values.
fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            let mut s = String::new();
            jsfmt::push_js_number(&mut s, n.as_f64().unwrap_or(f64::NAN));
            s
        }
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            a.iter().map(|v| if v.is_null() { String::new() } else { js_string(v) }).collect::<Vec<_>>().join(",")
        }
        Value::Object(_) => "[object Object]".into(),
    }
}

fn id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

impl LiteSearch {
    /// Creates an empty index.
    pub fn new(options: Options) -> Self {
        let field_ids = options.fields.iter().enumerate().map(|(i, f)| (f.clone(), i as u32)).collect();
        LiteSearch {
            options,
            field_ids,
            index: Index::new(),
            ids: HashMap::new(),
            short_ids: HashMap::new(),
            stored: HashMap::new(),
        }
    }

    fn field_id(&self, name: &str) -> Option<u32> {
        self.field_ids.iter().find(|(n, _)| n == name).map(|(_, id)| *id)
    }

    fn doc_id(&self, doc: &Value) -> Result<Value, Error> {
        match doc.get(&self.options.id_field) {
            Some(id) if !id.is_null() => Ok(id.clone()),
            _ => Err(Error(format!("LiteSearch: document does not have ID field \"{}\"", self.options.id_field))),
        }
    }

    /// Adds a document (a JSON object) to the index.
    pub fn add(&mut self, doc: &Value) -> Result<(), Error> {
        let id = self.doc_id(doc)?;
        let key = id_key(&id);
        if self.short_ids.contains_key(&key) {
            return Err(Error(format!("LiteSearch: duplicate ID {}", js_string(&id))));
        }
        let short_id = self.index.add_document();
        self.short_ids.insert(key, short_id);
        self.ids.insert(short_id, id);
        if !self.options.store_fields.is_empty() {
            let stored: Map<String, Value> =
                self.options.store_fields.iter().filter_map(|f| doc.get(f).map(|v| (f.clone(), v.clone()))).collect();
            self.stored.insert(short_id, stored);
        }
        for field in self.options.fields.clone() {
            let Some(value) = doc.get(&field).filter(|v| !v.is_null()) else { continue };
            let Some(field_id) = self.field_id(&field) else { continue };
            self.index.add_field_text(short_id, field_id, js_string(value).as_bytes());
        }
        Ok(())
    }

    /// Adds several documents.
    pub fn add_all(&mut self, docs: &[Value]) -> Result<(), Error> {
        docs.iter().try_for_each(|d| self.add(d))
    }

    /// Removes a document. It must be identical to the indexed version.
    /// Returns warnings about terms that were not found (the document changed).
    pub fn remove(&mut self, doc: &Value) -> Result<Vec<Warning>, Error> {
        let id = self.doc_id(doc)?;
        let key = id_key(&id);
        let Some(&short_id) = self.short_ids.get(&key) else {
            return Err(Error(format!(
                "LiteSearch: cannot remove document with ID {}: it is not in the index",
                js_string(&id)
            )));
        };
        let mut warnings = Vec::new();
        for field in self.options.fields.clone() {
            let Some(value) = doc.get(&field).filter(|v| !v.is_null()) else { continue };
            let Some(field_id) = self.field_id(&field) else { continue };
            self.index.remove_field_text(short_id, field_id, js_string(value).as_bytes(), &mut warnings);
        }
        self.stored.remove(&short_id);
        self.ids.remove(&short_id);
        self.short_ids.remove(&key);
        self.index.finish_remove(short_id);
        Ok(warnings)
    }

    /// Removes every document.
    pub fn remove_all(&mut self) {
        self.index.clear();
        self.ids.clear();
        self.short_ids.clear();
        self.stored.clear();
    }

    /// Discards a document by ID; its data is cleaned up by [`LiteSearch::vacuum`].
    pub fn discard(&mut self, id: &Value) -> Result<(), Error> {
        let Some(short_id) = self.short_ids.remove(&id_key(id)) else {
            return Err(Error(format!(
                "LiteSearch: cannot discard document with ID {}: it is not in the index",
                js_string(id)
            )));
        };
        self.ids.remove(&short_id);
        self.stored.remove(&short_id);
        self.index.discard(short_id);
        Ok(())
    }

    /// Replaces a document with an updated version (same ID).
    pub fn replace(&mut self, doc: &Value) -> Result<(), Error> {
        let id = self.doc_id(doc)?;
        self.discard(&id)?;
        self.add(doc)
    }

    /// Removes discarded documents from the term index.
    pub fn vacuum(&mut self) {
        self.index.vacuum();
    }

    /// Whether a document with this ID is indexed.
    pub fn has(&self, id: &Value) -> bool {
        self.short_ids.contains_key(&id_key(id))
    }

    /// The stored fields of a document.
    pub fn get_stored_fields(&self, id: &Value) -> Option<&Map<String, Value>> {
        self.stored.get(self.short_ids.get(&id_key(id))?)
    }

    /// Number of documents.
    pub fn document_count(&self) -> usize {
        self.index.document_count() as usize
    }

    /// Number of distinct terms.
    pub fn term_count(&self) -> usize {
        self.index.term_count()
    }

    /// Number of discarded documents not yet vacuumed.
    pub fn dirt_count(&self) -> usize {
        self.index.dirt_count() as usize
    }

    /// Builds the query plan for a query string.
    pub fn query(&self, text: &str, options: &SearchOptions) -> Query {
        let fields = options.fields.as_ref().unwrap_or(&self.options.fields);
        let mut seen: Vec<&String> = Vec::new();
        let mut field_boosts: Vec<FieldBoost> = Vec::new();
        for f in fields {
            if seen.contains(&f) {
                continue;
            }
            seen.push(f);
            let boost = options.boost.iter().find(|(n, _)| n == f).map(|(_, b)| *b).filter(|b| *b != 0.0);
            // Field name IDs are positions in `field_ids`.
            let name = self.field_ids.iter().position(|(n, _)| n == f).map_or(u32::MAX, |i| i as u32);
            field_boosts.push(FieldBoost { name, id: self.field_id(f), boost: boost.unwrap_or(1.0) });
        }
        let terms = tokenize::tokenize(text)
            .into_iter()
            .map(tokenize::process_term)
            .filter(|t| !t.is_empty())
            .map(|t| TermQuery::new(&t, options.fuzzy, options.prefix, 1.0))
            .collect();
        Query::Terms {
            combine_with: options.combine_with,
            terms,
            options: TermOptions {
                fields: field_boosts,
                fuzzy_weight: options.fuzzy_weight,
                prefix_weight: options.prefix_weight,
                max_fuzzy: options.max_fuzzy,
                k: options.bm25.k,
                b: options.bm25.b,
                d: options.bm25.d,
                boost_document: None,
            },
        }
    }

    /// Searches the index.
    pub fn search(&mut self, text: &str, options: &SearchOptions) -> Vec<SearchResult> {
        let query = self.query(text, options);
        self.search_query(&query)
    }

    /// Runs a query plan (for combined, nested or wildcard queries). Field
    /// name IDs in the plan are positions in the index's fields.
    pub fn search_query(&mut self, query: &Query) -> Vec<SearchResult> {
        let sort = !matches!(query, Query::Wildcard { boost_document: None });
        let out = self.index.search(query, sort, &mut |_, _, _| Some(1.0));
        let s = &out.strings;
        let field_name = |f: u32| self.field_ids.get(f as usize).map_or(String::new(), |(n, _)| n.clone());
        out.hits()
            .map(|h| SearchResult {
                id: self.ids.get(&h.short_id).cloned().unwrap_or(Value::Null),
                score: h.score,
                terms: h.matches.iter().map(|(t, _)| s.get_str(*t).into_owned()).collect(),
                query_terms: h.query_terms.iter().map(|&t| s.get_str(t).into_owned()).collect(),
                matches: h
                    .matches
                    .iter()
                    .map(|(t, fs)| (s.get_str(*t).into_owned(), fs.iter().map(|&f| field_name(f)).collect()))
                    .collect(),
                stored: self.stored.get(&h.short_id).cloned().unwrap_or_default(),
            })
            .collect()
    }

    /// Suggestions for completing a query: by default `AND` combination with
    /// prefix matching on the last term, like MiniSearch's `autoSuggest`.
    pub fn auto_suggest(&mut self, text: &str, options: Option<&SearchOptions>) -> Vec<Suggestion> {
        let defaults = SearchOptions { combine_with: CombineWith::And, ..Default::default() };
        let options = options.unwrap_or(&defaults);
        let mut query = self.query(text, options);
        if options == &defaults {
            if let Query::Terms { terms, .. } = &mut query {
                if let Some(last) = terms.last_mut() {
                    last.prefix = true;
                }
            }
        }
        let out = self.index.search(&query, true, &mut |_, _, _| Some(1.0));
        out.suggestions()
            .into_iter()
            .map(|sg| {
                let terms: Vec<String> = sg.terms.iter().map(|&t| out.strings.get_str(t).into_owned()).collect();
                Suggestion { suggestion: terms.join(" "), terms, score: sg.score }
            })
            .collect()
    }

    /// Serializes the index in MiniSearch's JSON format.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\"documentCount\":");
        jsfmt::push_json_number(&mut out, self.index.document_count());
        out.push_str(",\"nextId\":");
        out.push_str(&self.index.next_id().to_string());
        out.push_str(",\"documentIds\":");
        let mut ids: Vec<_> = self.ids.iter().collect();
        ids.sort_by_key(|(k, _)| **k);
        let ids: Map<String, Value> = ids.into_iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        out.push_str(&ordered_object(&ids, |a, b| a.parse::<u32>().ok().cmp(&b.parse::<u32>().ok())));
        out.push_str(",\"fieldIds\":{");
        for (i, (name, id)) in self.field_ids.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            jsfmt::push_json_str(&mut out, name);
            out.push(':');
            out.push_str(&id.to_string());
        }
        out.push_str("},\"fieldLength\":");
        self.index.write_field_length(&mut out);
        out.push_str(",\"averageFieldLength\":");
        self.index.write_avg_field_length(&mut out);
        out.push_str(",\"storedFields\":");
        let mut stored: Vec<_> = self.stored.iter().collect();
        stored.sort_by_key(|(k, _)| **k);
        out.push('{');
        for (i, (k, v)) in stored.into_iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push('"');
            out.push_str(&k.to_string());
            out.push_str("\":");
            out.push_str(&serde_json::to_string(v).unwrap_or_default());
        }
        out.push('}');
        out.push_str(",\"dirtCount\":");
        jsfmt::push_json_number(&mut out, self.index.dirt_count());
        out.push_str(",\"index\":");
        self.index.write_index(&mut out);
        out.push_str(",\"serializationVersion\":2}");
        out
    }

    /// Loads an index serialized by [`LiteSearch::to_json`] or by MiniSearch.
    /// The options must match those used to build it.
    pub fn load_json(json: &str, options: Options) -> Result<Self, Error> {
        let (mut index, extras) = Index::from_json(json).map_err(Error)?;
        let mut ls = LiteSearch::new(options);
        let parse_map = |raw: Option<Vec<u8>>| -> Result<Map<String, Value>, Error> {
            match raw {
                Some(raw) => serde_json::from_slice(&raw).map_err(|e| Error(e.to_string())),
                None => Ok(Map::new()),
            }
        };
        let mut live = Vec::new();
        for (k, v) in parse_map(extras.document_ids)? {
            let short_id: u32 = k.parse().map_err(|_| Error(format!("invalid document key {k:?}")))?;
            ls.short_ids.insert(id_key(&v), short_id);
            ls.ids.insert(short_id, v);
            live.push(short_id);
        }
        index.set_live_ids(&live).map_err(Error)?;
        if let Some(raw) = extras.field_ids {
            let ids: Map<String, Value> = serde_json::from_slice(&raw).map_err(|e| Error(e.to_string()))?;
            ls.field_ids = ids.into_iter().filter_map(|(k, v)| Some((k, v.as_u64()? as u32))).collect();
        }
        for (k, v) in parse_map(extras.stored_fields)? {
            if let (Ok(short_id), Value::Object(fields)) = (k.parse::<u32>(), v) {
                ls.stored.insert(short_id, fields);
            }
        }
        ls.index = index;
        Ok(ls)
    }
}

fn ordered_object(map: &Map<String, Value>, cmp: impl Fn(&String, &String) -> std::cmp::Ordering) -> String {
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by(|a, b| cmp(a.0, b.0));
    let mut out = String::from("{");
    for (i, (k, v)) in entries.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        jsfmt::push_json_str(&mut out, k);
        out.push(':');
        out.push_str(&serde_json::to_string(v).unwrap_or_default());
    }
    out.push('}');
    out
}

/// Runs the README example as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
