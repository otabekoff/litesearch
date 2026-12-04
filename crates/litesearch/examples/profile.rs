//! Rough native timings of the core engine:
//! `cargo run --release --example profile -- lines.json` (a JSON array of `{ "id", "txt" }`)

use litesearch::query::SearchOutput;
use litesearch::{Index, LiteSearch, Options, Query, SearchOptions};
use std::hint::black_box;
use std::time::Instant;

fn time(label: &str, n: u32, mut f: impl FnMut()) {
    for _ in 0..n.min(100) {
        f();
    }
    let t = Instant::now();
    for _ in 0..n {
        f();
    }
    println!("{label:<44} {:>10.2} µs", t.elapsed().as_secs_f64() * 1e6 / n as f64);
}

fn main() {
    let path = std::env::args().nth(1).expect("path to a JSON array of documents");
    let docs: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let texts: Vec<&str> = docs.iter().map(|d| d["txt"].as_str().unwrap()).collect();

    let build = || {
        let mut index = Index::new();
        for t in &texts {
            let id = index.add_document();
            index.add_field_text(id, 0, t.as_bytes());
        }
        index
    };
    time("index all lines", 20, || {
        black_box(build());
    });

    let mut idx = build();
    let ls = LiteSearch::new(Options::new(&["txt"]));
    let q = |text: &str, o: SearchOptions| ls.query(text, &o);
    let queries: Vec<(&str, Query, u32)> = vec![
        ("no match", q("zzqqxx", SearchOptions::default()), 200_000),
        ("virtute", q("virtute", SearchOptions::default()), 100_000),
        ("virtu prefix", q("virtu", SearchOptions { prefix: true, ..Default::default() }), 20_000),
        ("virtu fuzzy 2", q("virtu", SearchOptions { fuzzy: 2.0, ..Default::default() }), 2_000),
        ("a prefix", q("a", SearchOptions { prefix: true, ..Default::default() }), 200),
    ];
    let mut out = SearchOutput::default();
    for (label, query, n) in &queries {
        idx.search_into(query, true, &mut |_, _, _| Some(1.0), &mut out);
        let hits = out.len();
        time(&format!("search {label} ({hits} hits)"), *n, || {
            idx.search_into(query, true, &mut |_, _, _| Some(1.0), &mut out);
            black_box(out.len());
        });
    }

    let json = {
        let mut ls = LiteSearch::new(Options::new(&["txt"]));
        ls.add_all(&docs).unwrap();
        ls.to_json()
    };
    time("load serialized index", 20, || {
        black_box(Index::from_json(&json).unwrap());
    });
}
