//! Robustness: hostile input and random operation sequences must never panic
//! (in WebAssembly a panic aborts the whole module), and must keep the index
//! consistent.

use litesearch::query::{SearchOutput, TermOptions};
use litesearch::{cesu, CombineWith, FieldBoost, Index, LiteSearch, Options, Query, TermQuery};
use serde_json::json;

/// xorshift64*: small, deterministic, dependency-free.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() % 10_000) as f64 / 10_000.0 < p
    }
}

fn sample_index_json() -> String {
    let mut ls = LiteSearch::new(Options::new(&["title", "text"]).store_fields(&["title"]));
    ls.add_all(&[
        json!({ "id": 1, "title": "Moby Dick", "text": "Call me Ishmael. Some years ago..." }),
        json!({ "id": "two", "title": "Zen 😀 and the Art", "text": "I can see by my watch, 2015..." }),
        json!({ "id": 3, "title": "Neuromancer", "text": "The sky above the port was the color of television" }),
    ])
    .unwrap();
    ls.discard(&json!(3)).unwrap();
    ls.to_json()
}

#[test]
fn loading_mutated_indexes_never_panics() {
    let valid = sample_index_json();
    assert!(Index::from_json(&valid).is_ok());
    let bytes = valid.as_bytes();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let junk: &[&[u8]] = &[
        b"{",
        b"}",
        b"[",
        b"]",
        b",",
        b":",
        b"\"",
        b"\\",
        b"\\u",
        b"\\ud83d",
        b"null",
        b"-1",
        b"1e999",
        b"4294967295",
        b"99999999999",
        b"\xF0\x9F",
        b"\xED\xA0\x80",
        b" ",
    ];
    for _ in 0..20_000 {
        let mut m = bytes.to_vec();
        for _ in 0..1 + rng.below(4) {
            let at = rng.below(m.len() + 1);
            match rng.below(4) {
                0 => {
                    if at < m.len() {
                        m[at] = rng.next() as u8;
                    }
                }
                1 => m.truncate(at),
                2 => {
                    let piece = junk[rng.below(junk.len())];
                    m.splice(at..at, piece.iter().copied());
                }
                _ => {
                    let end = (at + rng.below(20)).min(m.len());
                    m.drain(at..end);
                }
            }
        }
        // Lossy: the loader takes text, as JavaScript passes it.
        let text = String::from_utf8_lossy(&m);
        if let Ok((mut index, _)) = Index::from_json(&text) {
            // A loaded index must be usable.
            let ids: Vec<u32> = (0..index.next_id().min(64)).collect();
            let _ = index.set_live_ids(&ids);
            let q = Query::Terms {
                combine_with: CombineWith::Or,
                terms: vec![TermQuery::new("zen", 1.0, true, 1.0)],
                options: TermOptions {
                    fields: vec![FieldBoost { name: 0, id: Some(0), boost: 1.0 }],
                    ..Default::default()
                },
            };
            let mut out = SearchOutput::default();
            index.search_into(&q, true, &mut |_, _, _| Some(1.0), &mut out);
            let _ = index.to_json_parts();
            index.vacuum();
        }
    }
}

#[test]
fn rejects_hostile_indexes_without_allocating() {
    let cases = [
        // Document and field IDs far beyond any real index.
        r#"{"documentCount":1,"nextId":1,"fieldLength":{"2147483647":[1]},"index":[],"serializationVersion":2}"#,
        r#"{"documentCount":1,"nextId":1e15,"index":[],"serializationVersion":2}"#,
        r#"{"documentCount":1,"nextId":1,"index":[["a",{"4000000000":{"0":1}}]],"serializationVersion":2}"#,
        r#"{"documentCount":1,"nextId":1,"averageFieldLength":[0],"index":[["a",{"0":{"0":"x"}}]],"serializationVersion":2}"#,
        r#"{"index":[],"serializationVersion":3}"#,
        r#"{"index":[] "serializationVersion":2}"#,
    ];
    for case in cases {
        assert!(Index::from_json(case).is_err(), "{case}");
    }
    // Deep nesting in a skipped value.
    let deep = format!(r#"{{"x":{}{},"index":[],"serializationVersion":2}}"#, "[".repeat(200_000), "]".repeat(200_000));
    assert!(Index::from_json(&deep).is_ok());
    // Live IDs beyond the limit are refused, not allocated.
    let mut index = Index::new();
    assert!(index.set_live_ids(&[u32::MAX]).is_err());
}

#[test]
fn random_operations_keep_the_index_consistent() {
    let mut rng = Rng(42);
    let words: Vec<Vec<u8>> = ["zen", "art", "summer", "sum", "😀", "😁", "a😀b", "ÉCOLE", "2015", "", "x"]
        .iter()
        .map(|w| w.as_bytes().to_vec())
        .chain([cesu::from_utf16(&[0xD83D]), cesu::from_utf16(&[0x61, 0xDE00, 0x62])]) // lone surrogates
        .collect();
    for round in 0..30 {
        let mut index = Index::new();
        let mut docs: Vec<Option<Vec<Vec<u8>>>> = Vec::new();
        let mut out = SearchOutput::default();
        for _ in 0..300 {
            match rng.below(10) {
                0..=4 => {
                    let id = index.add_document();
                    let mut fields = Vec::new();
                    for f in 0..2 {
                        let mut text = Vec::new();
                        for _ in 0..rng.below(8) {
                            text.extend_from_slice(&words[rng.below(words.len())]);
                            text.extend_from_slice(if rng.chance(0.2) { b". " } else { b" " });
                        }
                        index.add_field_text(id, f, &text);
                        fields.push(text);
                    }
                    assert_eq!(docs.len(), id as usize);
                    docs.push(Some(fields));
                }
                5 if !docs.is_empty() => {
                    let id = rng.below(docs.len());
                    if let Some(fields) = docs[id].take() {
                        let mut warnings = Vec::new();
                        for (f, text) in fields.iter().enumerate() {
                            index.remove_field_text(id as u32, f as u32, text, &mut warnings);
                        }
                        index.finish_remove(id as u32);
                        assert!(warnings.is_empty(), "round {round}: {warnings:?}");
                    }
                }
                6 if !docs.is_empty() => {
                    let id = rng.below(docs.len());
                    if docs[id].take().is_some() {
                        index.discard(id as u32);
                    }
                }
                7 => {
                    index.vacuum_begin();
                    index.vacuum_step(1 + rng.below(5));
                    if rng.chance(0.5) {
                        let d = index.dirt_count();
                        index.vacuum_step(usize::MAX);
                        index.vacuum_end(d);
                    }
                }
                _ => {
                    let term = &words[rng.below(words.len())];
                    let q = Query::Terms {
                        combine_with: [CombineWith::Or, CombineWith::And, CombineWith::AndNot][rng.below(3)],
                        terms: vec![
                            TermQuery {
                                term: term.clone().into(),
                                fuzzy: [0.0, 0.2, 1.0, 2.0][rng.below(4)],
                                prefix: rng.chance(0.5),
                                boost: 1.0,
                            },
                            TermQuery::new("art", 0.0, rng.chance(0.5), 2.0),
                        ],
                        options: TermOptions {
                            fields: vec![
                                FieldBoost { name: 0, id: Some(0), boost: 1.0 },
                                FieldBoost { name: 1, id: Some(1), boost: 2.0 },
                                FieldBoost { name: 2, id: None, boost: 1.0 },
                            ],
                            ..Default::default()
                        },
                    };
                    index.search_into(&q, true, &mut |_, _, _| Some(1.0), &mut out);
                    for hit in out.hits() {
                        assert!(docs[hit.short_id as usize].is_some(), "round {round}: hit on a removed document");
                        assert!(hit.score.is_finite());
                    }
                }
            }
            let live = docs.iter().filter(|d| d.is_some()).count();
            assert_eq!(index.document_count() as usize, live);
            assert_eq!(index.terms().keys().len(), index.term_count());
        }
        // The index round-trips through JSON.
        let mut ls_json = String::from("{\"documentCount\":");
        ls_json.push_str(&index.document_count().to_string());
        ls_json.push_str(",\"nextId\":");
        ls_json.push_str(&index.next_id().to_string());
        let parts = index.to_json_parts();
        ls_json.push(',');
        ls_json.push_str(&parts[1..parts.len() - 1]);
        ls_json.push_str(",\"serializationVersion\":2}");
        let (loaded, _) = Index::from_json(&ls_json).expect("round trip");
        assert_eq!(loaded.term_count(), index.term_count());
        // Same content; like MiniSearch, a loaded index iterates terms in a
        // different order (it is rebuilt in serialized order).
        let content = |index: &Index| {
            let mut terms = std::collections::BTreeMap::new();
            index.terms().for_each(|term, data| {
                let mut data = data.clone();
                data.sort();
                terms.insert(term.to_vec(), data);
            });
            terms
        };
        assert_eq!(content(&loaded), content(&index));
        let field_lengths = |parts: &str| parts[..parts.find(",\"index\"").unwrap()].to_owned();
        assert_eq!(field_lengths(&loaded.to_json_parts()), field_lengths(&parts));
    }
}
