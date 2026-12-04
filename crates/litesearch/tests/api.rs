//! Tests of the native Rust API, including compatibility with MiniSearch:
//! `fixtures/minisearch.json` holds an index serialized by MiniSearch and
//! MiniSearch's results for some searches (see
//! `packages/litesearch/scripts/gen-rust-fixture.mjs`).

use litesearch::{Bm25, CombineWith, LiteSearch, Options, SearchOptions, SearchResult};
use serde_json::{json, Value};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/minisearch.json")).unwrap()
}

fn options() -> Options {
    Options::new(&["title", "text"]).store_fields(&["title", "category"])
}

/// Converts MiniSearch search options (JSON) to Rust ones.
fn search_options(o: &Value) -> SearchOptions {
    let mut s = SearchOptions::default();
    if let Some(p) = o.get("prefix") {
        s.prefix = p.as_bool().unwrap();
    }
    if let Some(f) = o.get("fuzzy") {
        s.fuzzy = f.as_f64().unwrap();
    }
    if let Some(c) = o.get("combineWith") {
        s.combine_with = match c.as_str().unwrap() {
            "AND" => CombineWith::And,
            "AND_NOT" => CombineWith::AndNot,
            _ => CombineWith::Or,
        };
    }
    if let Some(b) = o.get("boost") {
        s.boost = b.as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap())).collect();
    }
    if let Some(f) = o.get("fields") {
        s.fields = Some(f.as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect());
    }
    if let Some(b) = o.get("bm25") {
        s.bm25 = Bm25 { k: b["k"].as_f64().unwrap(), b: b["b"].as_f64().unwrap(), d: b["d"].as_f64().unwrap() };
    }
    s
}

fn assert_same_results(actual: &[SearchResult], expected: &Value, label: &str) {
    let expected = expected.as_array().unwrap();
    assert_eq!(actual.len(), expected.len(), "{label}: number of results");
    for (a, e) in actual.iter().zip(expected) {
        assert_eq!(a.id, e["id"], "{label}: id");
        let (sa, se) = (a.score, e["score"].as_f64().unwrap());
        assert!((sa - se).abs() <= 1e-12 * se.abs(), "{label}: score {sa} != {se}");
        assert_eq!(json!(a.terms), e["terms"], "{label}: terms");
        assert_eq!(json!(a.query_terms), e["queryTerms"], "{label}: queryTerms");
        assert_eq!(json!(a.matches), e["match"], "{label}: match");
    }
}

#[test]
fn reproduces_minisearch_results() {
    let f = fixture();
    let mut ls = LiteSearch::new(options());
    ls.add_all(f["documents"].as_array().unwrap()).unwrap();
    for s in f["searches"].as_array().unwrap() {
        let query = s["query"].as_str().unwrap();
        let results = ls.search(query, &search_options(&s["options"]));
        assert_same_results(&results, &s["results"], query);
    }
    for s in f["suggestions"].as_array().unwrap() {
        let query = s["query"].as_str().unwrap();
        let actual = ls.auto_suggest(query, None);
        let expected = s["results"].as_array().unwrap();
        assert_eq!(actual.len(), expected.len(), "{query}");
        for (a, e) in actual.iter().zip(expected) {
            assert_eq!(a.suggestion, e["suggestion"].as_str().unwrap());
            assert_eq!(json!(a.terms), e["terms"]);
            assert!((a.score - e["score"].as_f64().unwrap()).abs() < 1e-9);
        }
    }
}

#[test]
fn loads_an_index_serialized_by_minisearch() {
    let f = fixture();
    let mut ls = LiteSearch::load_json(f["index"].as_str().unwrap(), options()).unwrap();
    assert_eq!(ls.document_count(), f["documents"].as_array().unwrap().len());
    for s in f["searches"].as_array().unwrap() {
        let query = s["query"].as_str().unwrap();
        let results = ls.search(query, &search_options(&s["options"]));
        // Compared with MiniSearch's results after it loads the same JSON.
        assert_same_results(&results, &s["loadedResults"], query);
    }
    let stored = ls.get_stored_fields(&json!(3)).unwrap();
    assert_eq!(stored["title"], "Neuromancer");
}

#[test]
fn serializes_like_minisearch() {
    let f = fixture();
    let mut ls = LiteSearch::new(options());
    ls.add_all(f["documents"].as_array().unwrap()).unwrap();
    let ours: Value = serde_json::from_str(&ls.to_json()).unwrap();
    let theirs: Value = serde_json::from_str(f["index"].as_str().unwrap()).unwrap();
    assert_eq!(ours, theirs);
}

#[test]
fn adds_removes_discards_and_vacuums() {
    let mut ls = LiteSearch::new(Options::new(&["text"]));
    let docs = [
        json!({ "id": 1, "text": "some interesting stuff" }),
        json!({ "id": 2, "text": "some more interesting stuff" }),
        json!({ "id": 3, "text": "other things" }),
    ];
    ls.add_all(&docs).unwrap();
    assert_eq!(ls.document_count(), 3);
    assert!(ls.add(&docs[0]).is_err(), "duplicate IDs are rejected");
    assert!(ls.add(&json!({ "text": "no id" })).is_err());

    let warnings = ls.remove(&docs[2]).unwrap();
    assert!(warnings.is_empty());
    assert!(!ls.has(&json!(3)));
    assert!(ls.search("things", &SearchOptions::default()).is_empty());

    // A changed document cannot be removed cleanly: warnings report it.
    ls.add(&json!({ "id": 3, "text": "other things" })).unwrap();
    let warnings = ls.remove(&json!({ "id": 3, "text": "changed text" })).unwrap();
    assert_eq!(warnings.len(), 2);

    ls.discard(&json!(1)).unwrap();
    assert_eq!(ls.dirt_count(), 1);
    let ids: Vec<Value> = ls.search("stuff", &SearchOptions::default()).into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![json!(2)]);
    ls.vacuum();
    assert_eq!(ls.dirt_count(), 0);

    ls.replace(&json!({ "id": 2, "text": "replaced content" })).unwrap();
    assert!(ls.search("interesting", &SearchOptions::default()).is_empty());
    assert_eq!(ls.search("replaced", &SearchOptions::default()).len(), 1);

    ls.remove_all();
    assert_eq!(ls.document_count(), 0);
    assert_eq!(ls.term_count(), 0);
}

#[test]
fn round_trips_through_json() {
    let f = fixture();
    let mut ls = LiteSearch::new(options());
    ls.add_all(f["documents"].as_array().unwrap()).unwrap();
    ls.discard(&json!(2)).unwrap();
    let mut loaded = LiteSearch::load_json(&ls.to_json(), options()).unwrap();
    for q in ["zen", "summer", "art", "television"] {
        let o = SearchOptions { prefix: true, fuzzy: 0.2, ..Default::default() };
        let a = ls.search(q, &o);
        let b = loaded.search(q, &o);
        assert_eq!(a, b, "{q}");
    }
    assert_eq!(loaded.dirt_count(), 1);
}

#[test]
fn rejects_unknown_serialization_versions() {
    let err = LiteSearch::load_json(r#"{"documentCount":0,"nextId":0,"index":[],"serializationVersion":9}"#, options())
        .err()
        .unwrap();
    assert!(err.0.contains("incompatible version"), "{err}");
}
