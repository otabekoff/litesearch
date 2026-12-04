//! Builds a site search pack from pages.
//!
//! # Pack format (version 1)
//!
//! One file, read by the client with HTTP range requests. Integers are
//! unsigned LEB128 varints unless noted; strings are a varint byte length
//! then UTF-8. "Compressed" means raw DEFLATE.
//!
//! ```text
//! header   magic "LSPACK\0\x01", u32 LE header length, then:
//!          version, build id (u64 LE), pages, sections, terms, roots,
//!          impact range lo, hi (f64 LE), head size, page bits, pages per
//!          index chunk, offsets of the dict, tails, index and pages regions
//!          and the file length,
//!          dict blocks: count, then per block its separator (front-coded
//!            against the previous one: shared length, suffix), compressed and
//!            raw length,
//!          index chunks: count, then per chunk compressed and raw length,
//!          site metadata (a JSON string)
//! dict     compressed blocks of sorted keys: words, and roots (the root
//!          followed by byte 0x01, right after the word itself), which list
//!          the sections of all the words with that root.
//!          Entry: shared prefix length with the previous key, suffix,
//!          document frequency, head length, head postings, tail length
//!          (bytes), tail offset if any
//! tails    the postings after the head of each key, uncompressed so that a
//!          prefix of them can be read
//! index    compressed chunks locating page fragments: offset of the chunk's
//!          first fragment in the pages region, then per page its
//!          compressed and raw length
//! pages    a compressed fragment per page: url, title, section count, then
//!          per section: anchor, title, path (count, titles), text
//! ```
//!
//! A section's number is `page << page_bits | index in the page`, so the page
//! of a result is known without reading anything (pages with more sections
//! are split into several page records).
//!
//! Postings are ordered by impact, highest first, then by section: groups of
//! (impact byte, count, section numbers: the first one, then deltas). The
//! impact byte q (1..=255) stands for the score `lo * (hi / lo)^((q - 1) / 254)`.
//! Scores are BM25F over the fields title, path (page and parent headings),
//! text and code, so that the client only adds them up.

use std::collections::HashMap;

use super::analyze;
use super::html::{self, ExtractOptions, Page};

pub const MAGIC: &[u8; 8] = b"LSPACK\0\x01";
pub const VERSION: u32 = 1;
/// Follows a root in the dictionary (`massiv` then `massiv\x01`).
pub const ROOT_MARK: u8 = 1;
/// Section numbers: page << PAGE_BITS | section index in the page.
pub const PAGE_BITS: u32 = 6;

const FIELDS: usize = 4;
const TITLE: usize = 0;
const PATH: usize = 1;
const TEXT: usize = 2;
const CODE: usize = 3;

/// Options of a build.
#[derive(Clone, Debug)]
pub struct BuildOptions {
    pub extract: ExtractOptions,
    /// Postings stored with each key in the dictionary (the best ones).
    pub head: usize,
    /// Target size of a dictionary block before compression, in bytes.
    pub block_size: usize,
    /// Pages per index chunk.
    pub chunk_pages: usize,
    /// Text kept per section for excerpts, in bytes.
    pub max_text: usize,
    /// Text kept per page for excerpts, in bytes (all its sections).
    pub max_page_text: usize,
    /// Field weights: title, path, text, code.
    pub weights: [f64; FIELDS],
    /// BM25 length normalization per field.
    pub b: [f64; FIELDS],
    pub k1: f64,
    /// Site metadata stored in the header (a JSON object).
    pub meta: String,
}

impl Default for BuildOptions {
    fn default() -> Self {
        BuildOptions {
            extract: ExtractOptions::default(),
            head: 32,
            block_size: 8 * 1024,
            chunk_pages: 256,
            max_text: 4 * 1024,
            max_page_text: 24 * 1024,
            weights: [6.0, 1.5, 1.0, 0.5],
            b: [0.6, 0.3, 0.75, 0.75],
            k1: 1.2,
            meta: "{}".to_string(),
        }
    }
}

#[derive(Clone, Copy)]
struct Posting {
    /// Dense section index (order of addition).
    section: u32,
    tf: [u8; FIELDS],
}

struct SectionRecord {
    anchor: String,
    title: String,
    path: Vec<String>,
    text: String,
}

struct PageRecord {
    url: String,
    title: String,
    /// Dense index of its first section.
    first: u32,
    count: u32,
}

/// Statistics of a build.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub pages: usize,
    pub sections: usize,
    pub terms: usize,
    pub roots: usize,
    pub dict_blocks: usize,
    pub index_chunks: usize,
    pub header_bytes: usize,
    pub dict_bytes: usize,
    pub tails_bytes: usize,
    pub index_bytes: usize,
    pub pages_bytes: usize,
    pub total_bytes: usize,
}

/// Collects pages, then writes the pack with [`Builder::finish`].
pub struct Builder {
    options: BuildOptions,
    pages: Vec<PageRecord>,
    sections: Vec<SectionRecord>,
    field_len: Vec<[u32; FIELDS]>,
    vocab: HashMap<Box<str>, u32>,
    terms: Vec<Box<str>>,
    postings: Vec<Vec<Posting>>,
    /// Term frequencies of the section being added (reused).
    scratch: HashMap<u32, [u8; FIELDS]>,
}

impl Builder {
    pub fn new(options: BuildOptions) -> Builder {
        Builder {
            options,
            pages: Vec::new(),
            sections: Vec::new(),
            field_len: Vec::new(),
            vocab: HashMap::new(),
            terms: Vec::new(),
            postings: Vec::new(),
            scratch: HashMap::new(),
        }
    }

    /// Adds a built HTML page. Returns false if it has no content to index
    /// (no element matches the root selector).
    pub fn add_html(&mut self, url: &str, source: &str) -> bool {
        match html::extract(source, &self.options.extract) {
            Some(page) if !page.sections.is_empty() => {
                self.add_page(url, page);
                true
            }
            _ => false,
        }
    }

    /// Adds a page.
    pub fn add_page(&mut self, url: &str, page: Page) {
        let per_page = 1usize << PAGE_BITS;
        let mut budget = self.options.max_page_text;
        let mut sections = page.sections.into_iter().peekable();
        while sections.peek().is_some() {
            self.pages.push(PageRecord {
                url: url.to_string(),
                title: page.title.clone(),
                first: self.sections.len() as u32,
                count: 0,
            });
            for section in sections.by_ref().take(per_page) {
                self.add_section(&page.title, section, &mut budget);
                self.pages.last_mut().unwrap().count += 1;
            }
        }
    }

    fn add_section(&mut self, page_title: &str, section: html::Section, budget: &mut usize) {
        let id = self.sections.len() as u32;
        let mut path: Vec<String> = Vec::with_capacity(section.path.len() + 1);
        if !page_title.is_empty()
            && section.path.first().map(String::as_str) != Some(page_title)
            && section.title != page_title
        {
            path.push(page_title.to_string());
        }
        path.extend(section.path);
        let mut lens = [0u32; FIELDS];
        self.scratch.clear();
        let path_text = path.join("\n");
        for (field, text) in [(TITLE, &section.title), (PATH, &path_text), (TEXT, &section.text), (CODE, &section.code)]
        {
            lens[field] = self.index_field(field, text);
        }
        let mut entries: Vec<(u32, [u8; FIELDS])> = self.scratch.drain().collect();
        entries.sort_unstable_by_key(|e| e.0);
        for (term, tf) in entries {
            self.postings[term as usize].push(Posting { section: id, tf });
        }
        self.field_len.push(lens);
        // Excerpts come from the text; a section of code only shows its code.
        let mut text = if section.text.is_empty() { section.code } else { section.text };
        let max = self.options.max_text.min(*budget);
        if text.len() > max {
            let mut cut = max;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
        }
        *budget -= text.len();
        self.sections.push(SectionRecord { anchor: section.anchor, title: section.title, path, text });
    }

    fn index_field(&mut self, field: usize, text: &str) -> u32 {
        let mut count = 0;
        analyze::tokens(text, |s, e| {
            let token = &text[s..e];
            count += 1;
            let term = analyze::normalize(token);
            self.count(term, field);
            if token.chars().any(char::is_uppercase) {
                for part in analyze::camel_parts(token) {
                    self.count(part, field);
                }
            }
        });
        count
    }

    fn count(&mut self, term: String, field: usize) {
        let id = match self.vocab.get(term.as_str()) {
            Some(&id) => id,
            None => {
                let id = self.terms.len() as u32;
                let term: Box<str> = term.into();
                self.vocab.insert(term.clone(), id);
                self.terms.push(term);
                self.postings.push(Vec::new());
                id
            }
        };
        let tf = self.scratch.entry(id).or_insert([0; FIELDS]);
        tf[field] = tf[field].saturating_add(1);
    }

    /// Writes the pack.
    pub fn finish(self) -> (Vec<u8>, Stats) {
        let o = &self.options;
        let n = self.sections.len();
        // Public section numbers: page << PAGE_BITS | index in the page.
        let mut doc_id = vec![0u32; n];
        for (p, page) in self.pages.iter().enumerate() {
            for k in 0..page.count {
                doc_id[(page.first + k) as usize] = ((p as u32) << PAGE_BITS) | k;
            }
        }

        // Roots: each word's shortest root that is a word of the site itself, or
        // the root of at least two different words.
        let forms: Vec<Vec<String>> = self.terms.iter().map(|t| analyze::strip_forms(t)).collect();
        let mut form_count: HashMap<&str, u32> = HashMap::new();
        for f in forms.iter().flatten() {
            *form_count.entry(f.as_str()).or_default() += 1;
        }
        let mut groups: HashMap<&str, Vec<u32>> = HashMap::new();
        for (id, term_forms) in forms.iter().enumerate() {
            let root = term_forms
                .iter()
                .rev()
                .find(|f| self.vocab.contains_key(f.as_str()) || form_count.get(f.as_str()).is_some_and(|&c| c >= 2));
            if let Some(root) = root {
                groups.entry(root.as_str()).or_default().push(id as u32);
            }
        }
        let mut entries: Vec<(Vec<u8>, Vec<Posting>)> = Vec::with_capacity(self.terms.len() + groups.len());
        let mut roots = 0;
        for (root, mut members) in groups {
            if let Some(&id) = self.vocab.get(root) {
                members.push(id);
            }
            if members.len() < 2 {
                continue; // the word itself: nothing to link
            }
            let mut merged: Vec<Posting> =
                members.iter().flat_map(|&m| self.postings[m as usize].iter().copied()).collect();
            merged.sort_unstable_by_key(|p| p.section);
            merged.dedup_by(|b, a| {
                if a.section == b.section {
                    for f in 0..FIELDS {
                        a.tf[f] = a.tf[f].saturating_add(b.tf[f]);
                    }
                    true
                } else {
                    false
                }
            });
            let mut key = root.as_bytes().to_vec();
            key.push(ROOT_MARK);
            entries.push((key, merged));
            roots += 1;
        }
        let terms = self.terms.len();
        for (term, postings) in self.terms.into_iter().zip(self.postings) {
            entries.push((term.into_boxed_bytes().into_vec(), postings));
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));

        // Scores.
        let mut avg = [0f64; FIELDS];
        for lens in &self.field_len {
            for f in 0..FIELDS {
                avg[f] += lens[f] as f64;
            }
        }
        for a in &mut avg {
            *a = if n > 0 { (*a / n as f64).max(1e-9) } else { 1.0 };
        }
        let score = |df: usize, p: &Posting| -> f64 {
            let idf = (1.0 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
            let lens = &self.field_len[p.section as usize];
            let mut tf = 0.0;
            for f in 0..FIELDS {
                if p.tf[f] > 0 {
                    let norm = 1.0 - o.b[f] + o.b[f] * lens[f] as f64 / avg[f];
                    tf += o.weights[f] * p.tf[f] as f64 / norm;
                }
            }
            idf * tf * (o.k1 + 1.0) / (tf + o.k1)
        };
        let (mut lo, mut hi) = (f64::INFINITY, 0f64);
        for (_, postings) in &entries {
            for p in postings {
                let s = score(postings.len(), p);
                lo = lo.min(s);
                hi = hi.max(s);
            }
        }
        if hi.is_nan() || hi <= 0.0 {
            hi = 1.0;
        }
        lo = lo.max(hi * 1e-5);
        let range = (hi / lo).ln().max(1e-9);
        let quantize =
            |s: f64| -> u8 { (1.0 + (254.0 * (s.max(lo) / lo).ln() / range).round()).clamp(1.0, 255.0) as u8 };

        // Dictionary blocks and tails.
        let mut dict = Vec::new();
        let mut tails = Vec::new();
        let mut blocks: Vec<(Vec<u8>, usize, usize)> = Vec::new(); // separator, compressed, raw
        let mut raw = Vec::with_capacity(o.block_size * 2);
        let mut block_first: Option<Vec<u8>> = None;
        let mut prev_key: Vec<u8> = Vec::new();
        let mut last_of_previous: Vec<u8> = Vec::new();
        let mut scored: Vec<(u8, u32)> = Vec::new();
        let mut flush = |raw: &mut Vec<u8>, first: &mut Option<Vec<u8>>, last_prev: &mut Vec<u8>, prev: &[u8]| {
            let Some(first) = first.take() else { return };
            let sep = if blocks.is_empty() { Vec::new() } else { separator(last_prev, &first) };
            let compressed = miniz_oxide::deflate::compress_to_vec(raw, 9);
            dict.extend_from_slice(&compressed);
            blocks.push((sep, compressed.len(), raw.len()));
            raw.clear();
            *last_prev = prev.to_vec();
        };
        for (key, postings) in &entries {
            if postings.is_empty() {
                continue;
            }
            scored.clear();
            scored.extend(postings.iter().map(|p| (quantize(score(postings.len(), p)), doc_id[p.section as usize])));
            scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            let head = scored.len().min(o.head);
            let shared = if block_first.is_none() { 0 } else { common_prefix(&prev_key, key) };
            if block_first.is_none() {
                block_first = Some(key.clone());
            }
            write_varint(&mut raw, shared as u64);
            write_bytes(&mut raw, &key[shared..]);
            write_varint(&mut raw, postings.len() as u64);
            write_varint(&mut raw, head as u64);
            write_groups(&mut raw, &scored[..head]);
            if head < scored.len() {
                let start = tails.len();
                write_groups(&mut tails, &scored[head..]);
                write_varint(&mut raw, (tails.len() - start) as u64);
                write_varint(&mut raw, start as u64);
            } else {
                write_varint(&mut raw, 0);
            }
            prev_key.clone_from(key);
            if raw.len() >= o.block_size {
                flush(&mut raw, &mut block_first, &mut last_of_previous, &prev_key);
            }
        }
        flush(&mut raw, &mut block_first, &mut last_of_previous, &prev_key);

        // Page fragments and their index.
        let mut pages = Vec::new();
        let mut index = Vec::new();
        let mut chunks: Vec<(usize, usize)> = Vec::new();
        for chunk in self.pages.chunks(o.chunk_pages.max(1)) {
            let mut list = Vec::new();
            write_varint(&mut list, pages.len() as u64);
            for page in chunk {
                let mut fragment = Vec::new();
                write_bytes(&mut fragment, page.url.as_bytes());
                write_bytes(&mut fragment, page.title.as_bytes());
                write_varint(&mut fragment, page.count as u64);
                for s in &self.sections[page.first as usize..(page.first + page.count) as usize] {
                    write_bytes(&mut fragment, s.anchor.as_bytes());
                    write_bytes(&mut fragment, s.title.as_bytes());
                    write_varint(&mut fragment, s.path.len() as u64);
                    for t in &s.path {
                        write_bytes(&mut fragment, t.as_bytes());
                    }
                    write_bytes(&mut fragment, s.text.as_bytes());
                }
                let compressed = miniz_oxide::deflate::compress_to_vec(&fragment, 9);
                write_varint(&mut list, compressed.len() as u64);
                write_varint(&mut list, fragment.len() as u64);
                pages.extend_from_slice(&compressed);
            }
            let compressed = miniz_oxide::deflate::compress_to_vec(&list, 9);
            chunks.push((compressed.len(), list.len()));
            index.extend_from_slice(&compressed);
        }

        // Header, then the regions.
        let header_fields = |offsets: [u64; 5], build_id: u64| {
            let mut h = Vec::new();
            h.extend_from_slice(MAGIC);
            h.extend_from_slice(&[0; 4]);
            write_varint(&mut h, VERSION as u64);
            h.extend_from_slice(&build_id.to_le_bytes());
            for v in [self.pages.len(), n, terms, roots] {
                write_varint(&mut h, v as u64);
            }
            h.extend_from_slice(&lo.to_le_bytes());
            h.extend_from_slice(&hi.to_le_bytes());
            write_varint(&mut h, o.head as u64);
            write_varint(&mut h, PAGE_BITS as u64);
            write_varint(&mut h, o.chunk_pages.max(1) as u64);
            for v in offsets {
                write_varint(&mut h, v);
            }
            write_varint(&mut h, blocks.len() as u64);
            let mut prev: &[u8] = &[];
            for (sep, compressed, raw) in &blocks {
                let shared = common_prefix(prev, sep);
                write_varint(&mut h, shared as u64);
                write_bytes(&mut h, &sep[shared..]);
                write_varint(&mut h, *compressed as u64);
                write_varint(&mut h, *raw as u64);
                prev = sep;
            }
            write_varint(&mut h, chunks.len() as u64);
            for (compressed, raw) in &chunks {
                write_varint(&mut h, *compressed as u64);
                write_varint(&mut h, *raw as u64);
            }
            write_bytes(&mut h, o.meta.as_bytes());
            let len = h.len() as u32;
            h[8..12].copy_from_slice(&len.to_le_bytes());
            h
        };
        let mut hash = Fnv::default();
        for region in [&dict, &tails, &index, &pages] {
            hash.write(region);
        }
        // Offsets depend on the header length, which depends on the offsets'
        // varint sizes: iterate until stable.
        let mut header_len = 0usize;
        let header = loop {
            let dict_start = header_len as u64;
            let tails_start = dict_start + dict.len() as u64;
            let index_start = tails_start + tails.len() as u64;
            let pages_start = index_start + index.len() as u64;
            let end = pages_start + pages.len() as u64;
            let h = header_fields([dict_start, tails_start, index_start, pages_start, end], hash.0);
            if h.len() == header_len {
                break h;
            }
            header_len = h.len();
        };
        let stats = Stats {
            pages: self.pages.len(),
            sections: n,
            terms,
            roots,
            dict_blocks: blocks.len(),
            index_chunks: chunks.len(),
            header_bytes: header.len(),
            dict_bytes: dict.len(),
            tails_bytes: tails.len(),
            index_bytes: index.len(),
            pages_bytes: pages.len(),
            total_bytes: header.len() + dict.len() + tails.len() + index.len() + pages.len(),
        };
        let mut out = header;
        out.reserve(stats.total_bytes - out.len());
        for region in [dict, tails, index, pages] {
            out.extend_from_slice(&region);
        }
        (out, stats)
    }
}

/// The shortest prefix of `first` greater than `last` (`last < first`).
fn separator(last: &[u8], first: &[u8]) -> Vec<u8> {
    let l = common_prefix(last, first);
    first[..(l + 1).min(first.len())].to_vec()
}

fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

fn write_groups(out: &mut Vec<u8>, postings: &[(u8, u32)]) {
    let mut i = 0;
    while i < postings.len() {
        let q = postings[i].0;
        let mut j = i;
        while j < postings.len() && postings[j].0 == q {
            j += 1;
        }
        out.push(q);
        write_varint(out, (j - i) as u64);
        let mut prev = 0;
        for &(_, section) in &postings[i..j] {
            write_varint(out, (section - prev) as u64);
            prev = section;
        }
        i = j;
    }
}

pub(crate) fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn write_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    write_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

#[derive(Clone, Copy)]
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Fnv(0xcbf29ce484222325)
    }
}

impl Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
}

/// The URL of a page from its path relative to the site's root (with `/`
/// separators): `guide/intro.html` → `/guide/intro.html`, or with `clean`
/// `/guide/intro`; `guide/index.html` → `/guide/`. `base` is prefixed
/// (`/` by default).
pub fn page_url(relative: &str, base: &str, clean: bool) -> String {
    let rel = relative.trim_start_matches('/');
    let path = if rel == "index.html" {
        String::new()
    } else if let Some(dir) = rel.strip_suffix("/index.html") {
        format!("{dir}/")
    } else if clean {
        rel.strip_suffix(".html").unwrap_or(rel).to_string()
    } else {
        rel.to_string()
    };
    let base = if base.is_empty() { "/" } else { base };
    let base = base.strip_suffix('/').unwrap_or(base);
    format!("{base}/{path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(page_url("index.html", "/", false), "/");
        assert_eq!(page_url("guide/index.html", "", true), "/guide/");
        assert_eq!(page_url("guide/intro.html", "/docs/", true), "/docs/guide/intro");
        assert_eq!(page_url("guide/intro.html", "/docs", false), "/docs/guide/intro.html");
    }

    #[test]
    fn separators() {
        assert_eq!(separator(b"abc", b"abd"), b"abd");
        assert_eq!(separator(b"ab", b"abc"), b"abc");
        assert_eq!(separator(b"a", b"bcd"), b"b");
    }

    #[test]
    fn builds_a_pack() {
        let mut b = Builder::new(BuildOptions::default());
        assert!(b.add_html("/a", "<html><body><h1 id=a>Massivlar</h1><p>Massivning elementlari</p></body></html>"));
        assert!(!b.add_html("/empty", "<html><body></body></html>"));
        let (pack, stats) = b.finish();
        assert_eq!(&pack[..8], MAGIC);
        assert_eq!(stats.pages, 1);
        assert_eq!(stats.sections, 1);
        assert_eq!(stats.roots, 1); // massiv: massivlar, massivning
        assert_eq!(pack.len(), stats.total_bytes);
    }

    #[test]
    fn splits_long_pages() {
        let mut b = Builder::new(BuildOptions::default());
        let html: String = (0..100).map(|i| format!("<h2 id=s{i}>S {i}</h2><p>text {i}</p>")).collect();
        assert!(b.add_html("/long", &format!("<body>{html}</body>")));
        let (_, stats) = b.finish();
        assert_eq!(stats.sections, 100);
        assert_eq!(stats.pages, 2); // 64 + 36 sections
    }
}
