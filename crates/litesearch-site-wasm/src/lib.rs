//! The site search builder for Node, as WebAssembly (see the `litesearch`
//! crate's `site` module). Used by `@mohirlab/litesearch/site/build`.

use litesearch::site::{self, analyze, BuildOptions, Builder, Selector};
use serde_json::Value;
use wasm_bindgen::prelude::*;

/// Builds a search pack: add pages, then `finish()`.
#[wasm_bindgen]
pub struct SiteBuilder {
    builder: Option<Builder>,
    stats: Option<site::Stats>,
}

#[wasm_bindgen]
impl SiteBuilder {
    /// Options (JSON): preset ("vitepress"), root, exclude (selectors), code,
    /// head, blockSize, chunkPages, maxText, maxPageText, meta (an object).
    #[wasm_bindgen(constructor)]
    pub fn new(options: &str) -> Result<SiteBuilder, JsError> {
        let value: Value =
            serde_json::from_str(options).map_err(|e| JsError::new(&format!("LiteSearch: invalid options: {e}")))?;
        let mut o = BuildOptions::default();
        if value.get("preset").and_then(Value::as_str) == Some("vitepress") {
            o.extract = site::vitepress_extract();
        }
        if let Some(root) = value.get("root").and_then(Value::as_str) {
            o.extract.root = Selector::parse(root);
        }
        if let Some(exclude) = value.get("exclude").and_then(Value::as_str) {
            o.extract.exclude = Selector::parse(exclude);
        }
        if let Some(code) = value.get("code").and_then(Value::as_bool) {
            o.extract.code = code;
        }
        let num = |name: &str, min: u64, max: u64| -> Result<Option<usize>, JsError> {
            match value.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => match v.as_u64() {
                    Some(n) if (min..=max).contains(&n) => Ok(Some(n as usize)),
                    _ => {
                        Err(JsError::new(&format!("LiteSearch: option {name} must be an integer from {min} to {max}")))
                    }
                },
            }
        };
        if let Some(n) = num("head", 1, 4096)? {
            o.head = n;
        }
        if let Some(n) = num("blockSize", 512, 1 << 24)? {
            o.block_size = n;
        }
        if let Some(n) = num("chunkPages", 1, 1 << 20)? {
            o.chunk_pages = n;
        }
        if let Some(n) = num("maxText", 0, 1 << 24)? {
            o.max_text = n;
        }
        if let Some(n) = num("maxPageText", 0, 1 << 26)? {
            o.max_page_text = n;
        }
        if let Some(meta) = value.get("meta") {
            o.meta = meta.to_string();
        }
        Ok(SiteBuilder { builder: Some(Builder::new(o)), stats: None })
    }

    /// Adds a built HTML page. Returns false if it has nothing to index.
    #[wasm_bindgen(js_name = addHtml)]
    pub fn add_html(&mut self, url: &str, html: &str) -> Result<bool, JsError> {
        let b = self.builder.as_mut().ok_or_else(|| JsError::new("LiteSearch: the pack is already built"))?;
        Ok(b.add_html(url, html))
    }

    /// Writes the pack.
    pub fn finish(&mut self) -> Result<Vec<u8>, JsError> {
        let b = self.builder.take().ok_or_else(|| JsError::new("LiteSearch: the pack is already built"))?;
        let (pack, stats) = b.finish();
        self.stats = Some(stats);
        Ok(pack)
    }

    /// Statistics of the built pack (JSON), after `finish()`.
    pub fn stats(&self) -> String {
        let Some(s) = &self.stats else { return "null".into() };
        serde_json::json!({
            "pages": s.pages, "sections": s.sections, "terms": s.terms, "roots": s.roots,
            "dictBlocks": s.dict_blocks, "indexChunks": s.index_chunks, "headerBytes": s.header_bytes,
            "dictBytes": s.dict_bytes, "tailsBytes": s.tails_bytes, "indexBytes": s.index_bytes,
            "pagesBytes": s.pages_bytes, "totalBytes": s.total_bytes
        })
        .to_string()
    }
}

/// The URL of a page from its path relative to the site's root.
#[wasm_bindgen(js_name = pageUrl)]
pub fn page_url(relative: &str, base: &str, clean: bool) -> String {
    site::page_url(relative, base, clean)
}

/// The terms of a text, as the builder sees them (for tests).
#[wasm_bindgen]
pub fn terms(text: &str) -> Vec<String> {
    analyze::terms(text)
}

/// The suffix-stripped forms of a term (for tests).
#[wasm_bindgen(js_name = stripForms)]
pub fn strip_forms(term: &str) -> Vec<String> {
    analyze::strip_forms(term)
}

/// Extracts a page's content as the builder sees it (JSON, for tests and
/// debugging), with the given options; null if nothing would be indexed.
#[wasm_bindgen]
pub fn extract(html: &str, options: &str) -> Result<String, JsError> {
    let value: Value =
        serde_json::from_str(options).map_err(|e| JsError::new(&format!("LiteSearch: invalid options: {e}")))?;
    let mut o = if value.get("preset").and_then(Value::as_str) == Some("vitepress") {
        site::vitepress_extract()
    } else {
        site::ExtractOptions::default()
    };
    if let Some(root) = value.get("root").and_then(Value::as_str) {
        o.root = Selector::parse(root);
    }
    if let Some(exclude) = value.get("exclude").and_then(Value::as_str) {
        o.exclude = Selector::parse(exclude);
    }
    Ok(match site::extract(html, &o) {
        None => "null".into(),
        Some(page) => serde_json::json!({
            "title": page.title,
            "lang": page.lang,
            "sections": page.sections.iter().map(|s| serde_json::json!({
                "anchor": s.anchor, "title": s.title, "level": s.level, "path": s.path, "text": s.text, "code": s.code
            })).collect::<Vec<_>>()
        })
        .to_string(),
    })
}
