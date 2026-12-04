//! The inverted index: terms → fields → documents → term frequency, plus the
//! per-document field lengths used for BM25 scoring.
//!
//! Documents are identified by a dense, never-reused "short ID" (`u32`), like
//! MiniSearch's internal IDs. Mapping them to user-facing IDs and keeping
//! stored fields is left to the caller (the JavaScript wrapper, or
//! [`crate::LiteSearch`] in Rust).
//!
//! Text is UTF-8 or CESU-8 bytes, and terms CESU-8 (see [`crate::cesu`]).

use crate::cesu;
use crate::fieldlen::FieldLengths;
use crate::terms::TermIndex;
use crate::tokenize::{process_term_into, split_token_ranges};

/// `(short_id, term_frequency)` pairs, sorted by short ID.
pub type Postings = Vec<(u32, u32)>;

/// Per-field postings of one term, in insertion order: `(field_id, postings)`.
pub type TermData = Vec<(u32, Postings)>;

/// Field length marker: the field was never set for this document
/// (`undefined` in MiniSearch).
pub const LEN_HOLE: u32 = u32::MAX;
/// Field length marker: `null`, as found in a deserialized index.
pub const LEN_NULL: u32 = u32::MAX - 1;

/// Field IDs must be below this (MiniSearch numbers fields 0, 1, 2…; a larger
/// ID only comes from a corrupt index, and would waste memory).
pub const MAX_FIELDS: u32 = 1 << 16;

/// Document short IDs must be below this.
pub const MAX_SHORT_ID: u32 = 1 << 28;

/// A warning raised while removing a document whose content changed since it
/// was added (MiniSearch's `version_conflict`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub short_id: u32,
    pub field_id: u32,
    /// The term (CESU-8).
    pub term: Box<[u8]>,
}

impl Warning {
    /// The term, as a string.
    pub fn term_str(&self) -> String {
        cesu::decode(&self.term).into_owned()
    }
}

/// The core search index.
#[derive(Default)]
pub struct Index {
    pub(crate) tree: TermIndex,
    pub(crate) document_count: f64,
    pub(crate) next_id: u32,
    pub(crate) live: Vec<bool>,
    pub(crate) field_length: FieldLengths,
    pub(crate) avg_field_length: Vec<Option<f64>>,
    pub(crate) dirt_count: f64,
    pub(crate) vacuum_queue: Vec<Box<[u8]>>,
    pub(crate) vacuum_pos: usize,
    pub(crate) scratch: Scratch,
}

/// Buffers reused across calls, so indexing does not allocate per field.
#[derive(Default)]
pub(crate) struct Scratch {
    tokens: Vec<(u32, u32)>,
    sorted: Vec<(u32, u32)>,
    term: Vec<u8>,
}

impl Scratch {
    /// Tokenizes `text` into `self.tokens` (byte ranges) and returns the
    /// number of distinct tokens, empty ones included, as in MiniSearch's
    /// `new Set(tokens).size`.
    fn tokenize(&mut self, text: &[u8]) -> u32 {
        self.tokens.clear();
        split_token_ranges(text, |start, end| self.tokens.push((start as u32, end as u32)));
        match self.tokens.len() {
            0 | 1 => self.tokens.len() as u32,
            2 => {
                let [a, b] = [self.tokens[0], self.tokens[1]];
                if slice(text, a) == slice(text, b) {
                    1
                } else {
                    2
                }
            }
            _ => {
                self.sorted.clone_from(&self.tokens);
                self.sorted.sort_unstable_by(|&a, &b| slice(text, a).cmp(slice(text, b)));
                1 + self.sorted.windows(2).filter(|w| slice(text, w[0]) != slice(text, w[1])).count() as u32
            }
        }
    }
}

#[inline]
fn slice(text: &[u8], (start, end): (u32, u32)) -> &[u8] {
    &text[start as usize..end as usize]
}

impl Index {
    /// Creates an empty index.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of (live) documents.
    pub fn document_count(&self) -> f64 {
        self.document_count
    }

    /// The short ID the next added document will get.
    pub fn next_id(&self) -> u32 {
        self.next_id
    }

    /// Average length of each field (`None` where never set).
    pub fn average_field_lengths(&self) -> &[Option<f64>] {
        &self.avg_field_length
    }

    /// The term dictionary: term → per-field postings.
    pub fn terms(&self) -> &TermIndex {
        &self.tree
    }

    /// Number of distinct terms in the index.
    pub fn term_count(&self) -> usize {
        self.tree.len()
    }

    /// Number of discarded documents whose data is still in the index.
    pub fn dirt_count(&self) -> f64 {
        self.dirt_count
    }

    /// Overrides the dirt count (MiniSearch exposes it as a mutable field).
    pub fn set_dirt_count(&mut self, dirt_count: f64) {
        self.dirt_count = dirt_count;
    }

    /// `dirt_count / (1 + document_count + dirt_count)`.
    pub fn dirt_factor(&self) -> f64 {
        self.dirt_count / (1.0 + self.document_count + self.dirt_count)
    }

    /// Whether a short ID refers to a live document.
    #[inline]
    pub fn is_live(&self, short_id: u32) -> bool {
        self.live.get(short_id as usize).copied().unwrap_or(false)
    }

    /// Iterates live short IDs in ascending order.
    pub fn live_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.live.iter().enumerate().filter(|(_, &l)| l).map(|(i, _)| i as u32)
    }

    fn set_live(&mut self, short_id: u32, live: bool) {
        let i = short_id as usize;
        if i >= self.live.len() {
            if !live {
                return;
            }
            self.live.resize(i + 1, false);
        }
        self.live[i] = live;
    }

    /// Marks the given short IDs as live (used after deserialization).
    /// Fails, changing nothing, on an ID too large to be genuine.
    pub fn set_live_ids(&mut self, ids: &[u32]) -> Result<(), String> {
        let Some(&max) = ids.iter().max() else { return Ok(()) };
        if max >= MAX_SHORT_ID || max >= self.next_id {
            return Err("LiteSearch: invalid serialized index: document ID beyond nextId".into());
        }
        let needed = (max as usize + 1).saturating_sub(self.live.len());
        self.live.try_reserve(needed).map_err(|_| "LiteSearch: invalid serialized index: too large".to_owned())?;
        for &id in ids {
            self.set_live(id, true);
        }
        Ok(())
    }

    /// Registers a new document and returns its short ID.
    pub fn add_document(&mut self) -> u32 {
        let id = self.next_id;
        self.set_live(id, true);
        self.document_count += 1.0;
        self.next_id += 1;
        id
    }

    /// Indexes one field of a document with the default pipeline: tokenize
    /// like MiniSearch and lowercase every token. `text` is UTF-8 or CESU-8.
    pub fn add_field_text(&mut self, short_id: u32, field_id: u32, text: &[u8]) {
        if field_id >= MAX_FIELDS {
            return;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        let unique = scratch.tokenize(text);
        self.add_field_length(short_id, field_id, self.document_count - 1.0, unique);
        for &range in &scratch.tokens {
            let term = process_term_into(slice(text, range), &mut scratch.term);
            if !term.is_empty() {
                self.add_term(field_id, short_id, term);
            }
        }
        self.scratch = scratch;
    }

    /// Indexes one field of a document from already processed terms (CESU-8
    /// or UTF-8). `unique_tokens` is the number of distinct tokens before
    /// processing.
    pub fn add_field_terms<'t>(
        &mut self,
        short_id: u32,
        field_id: u32,
        unique_tokens: u32,
        terms: impl IntoIterator<Item = &'t [u8]>,
    ) {
        if field_id >= MAX_FIELDS {
            return;
        }
        self.add_field_length(short_id, field_id, self.document_count - 1.0, unique_tokens);
        for term in terms {
            self.add_term(field_id, short_id, &cesu::normalize(term));
        }
    }

    /// Removes one field of a document, re-tokenizing its text with the
    /// default pipeline. Call [`Index::finish_remove`] afterwards.
    pub fn remove_field_text(&mut self, short_id: u32, field_id: u32, text: &[u8], warnings: &mut Vec<Warning>) {
        if field_id >= MAX_FIELDS {
            return;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        let unique = scratch.tokenize(text);
        self.remove_field_length(field_id, self.document_count, unique as f64);
        for &range in &scratch.tokens {
            let term = process_term_into(slice(text, range), &mut scratch.term);
            if !term.is_empty() {
                self.remove_term(field_id, short_id, term, Some(warnings));
            }
        }
        self.scratch = scratch;
    }

    /// Removes one field of a document from already processed terms.
    pub fn remove_field_terms<'t>(
        &mut self,
        short_id: u32,
        field_id: u32,
        unique_tokens: u32,
        terms: impl IntoIterator<Item = &'t [u8]>,
        warnings: &mut Vec<Warning>,
    ) {
        if field_id >= MAX_FIELDS {
            return;
        }
        self.remove_field_length(field_id, self.document_count, unique_tokens as f64);
        for term in terms {
            self.remove_term(field_id, short_id, &cesu::normalize(term), Some(warnings));
        }
    }

    /// Completes the removal of a document after its fields were removed.
    pub fn finish_remove(&mut self, short_id: u32) {
        self.set_live(short_id, false);
        self.field_length.take(short_id);
        self.document_count -= 1.0;
    }

    /// Discards a document without touching the term index (MiniSearch's
    /// `discard`): it stops matching at once and its data is cleaned up
    /// lazily or by [`Index::vacuum`].
    pub fn discard(&mut self, short_id: u32) {
        self.set_live(short_id, false);
        if let Some(lengths) = self.field_length.take(short_id) {
            for (field_id, &len) in lengths.iter().enumerate() {
                if len == LEN_HOLE {
                    continue; // Array.prototype.forEach skips holes
                }
                let len = if len == LEN_NULL { 0.0 } else { len as f64 };
                self.remove_field_length(field_id as u32, self.document_count, len);
            }
        }
        self.document_count -= 1.0;
        self.dirt_count += 1.0;
    }

    /// Removes all documents (MiniSearch's `removeAll()` without arguments).
    /// Like MiniSearch, the dirt count is kept.
    pub fn clear(&mut self) {
        let dirt = self.dirt_count;
        *self = Index::default();
        self.dirt_count = dirt;
    }

    fn add_field_length(&mut self, short_id: u32, field_id: u32, count: f64, length: u32) {
        self.field_length.set(short_id, field_id, length);
        let f = field_id as usize;
        if f >= self.avg_field_length.len() {
            self.avg_field_length.resize(f + 1, None);
        }
        let avg = match self.avg_field_length[f] {
            Some(a) if !a.is_nan() => a, // `|| 0`
            _ => 0.0,
        };
        let total = avg * count + length as f64;
        self.avg_field_length[f] = Some(total / (count + 1.0));
    }

    fn remove_field_length(&mut self, field_id: u32, count: f64, length: f64) {
        let f = field_id as usize;
        if f >= self.avg_field_length.len() {
            self.avg_field_length.resize(f + 1, None);
        }
        if count == 1.0 {
            self.avg_field_length[f] = Some(0.0);
            return;
        }
        let avg = self.avg_field_length[f].unwrap_or(0.0);
        let total = avg * count - length;
        self.avg_field_length[f] = Some(total / (count - 1.0));
    }

    pub(crate) fn add_term(&mut self, field_id: u32, short_id: u32, term: &[u8]) {
        let data = self.tree.get_or_insert(term);
        match data.iter_mut().find(|(f, _)| *f == field_id) {
            None => data.push((field_id, vec![(short_id, 1)])),
            Some((_, postings)) => match postings.last_mut() {
                Some(last) if last.0 == short_id => last.1 = last.1.saturating_add(1),
                Some(last) if last.0 < short_id => postings.push((short_id, 1)),
                None => postings.push((short_id, 1)),
                Some(_) => match postings.binary_search_by_key(&short_id, |p| p.0) {
                    Ok(i) => postings[i].1 = postings[i].1.saturating_add(1),
                    Err(i) => postings.insert(i, (short_id, 1)),
                },
            },
        }
    }

    /// Port of MiniSearch's `removeTerm`, including its warnings.
    pub(crate) fn remove_term(
        &mut self,
        field_id: u32,
        short_id: u32,
        term: &[u8],
        warnings: Option<&mut Vec<Warning>>,
    ) {
        let warn = |warnings: Option<&mut Vec<Warning>>| {
            if let Some(w) = warnings {
                w.push(Warning { short_id, field_id, term: term.into() });
            }
        };
        let Some(data) = self.tree.get_mut(term) else {
            warn(warnings);
            return;
        };
        match data.iter().position(|(f, _)| *f == field_id) {
            None => warn(warnings),
            Some(fi) => {
                let postings = &mut data[fi].1;
                match postings.binary_search_by_key(&short_id, |p| p.0) {
                    Err(_) => warn(warnings),
                    Ok(pi) => {
                        if postings[pi].1 <= 1 {
                            if postings.len() <= 1 {
                                data.remove(fi);
                            } else {
                                postings.remove(pi);
                            }
                        } else {
                            postings[pi].1 -= 1;
                        }
                    }
                }
            }
        }
        if data.is_empty() {
            self.tree.remove(term);
        }
    }

    /// Releases spare capacity in the postings (left by their growth while
    /// indexing). Worth calling after adding many documents at once.
    pub fn compact(&mut self) {
        self.tree.for_each_data_mut(|data| {
            for (_, postings) in data.iter_mut() {
                postings.shrink_to_fit();
            }
            data.shrink_to_fit();
        });
        self.scratch = Scratch::default();
    }

    /// Starts an incremental vacuum: snapshots the terms to visit and returns
    /// how many there are. Call [`Index::vacuum_step`] until it returns 0.
    pub fn vacuum_begin(&mut self) -> usize {
        self.vacuum_queue = self.tree.keys();
        self.vacuum_pos = 0;
        self.vacuum_queue.len()
    }

    /// Cleans up to `batch_size` terms; returns how many were processed.
    pub fn vacuum_step(&mut self, batch_size: usize) -> usize {
        let start = self.vacuum_pos.min(self.vacuum_queue.len());
        let end = start.saturating_add(batch_size.max(1)).min(self.vacuum_queue.len());
        let terms = std::mem::take(&mut self.vacuum_queue);
        for term in &terms[start..end] {
            let Some(data) = self.tree.get_mut(term) else { continue };
            let live = &self.live;
            for (_, postings) in data.iter_mut() {
                postings.retain(|&(id, _)| live.get(id as usize).copied().unwrap_or(false));
            }
            data.retain(|(_, p)| !p.is_empty());
            if data.is_empty() {
                self.tree.remove(term);
            }
        }
        self.vacuum_pos = end;
        self.vacuum_queue = terms;
        end - start
    }

    /// Finishes a vacuum: subtracts the dirt count measured when it began.
    pub fn vacuum_end(&mut self, initial_dirt_count: f64) {
        self.dirt_count -= initial_dirt_count;
        self.vacuum_queue = Vec::new();
        self.vacuum_pos = 0;
    }

    /// Synchronously removes all discarded documents from the term index.
    pub fn vacuum(&mut self) {
        let initial = self.dirt_count;
        let n = self.vacuum_begin();
        self.vacuum_step(n);
        self.vacuum_end(initial);
    }

    /// The length of a field in a document, as JavaScript arithmetic sees it.
    #[inline]
    pub(crate) fn field_len_value(&self, short_id: u32, field_id: u32) -> f64 {
        let len = self.field_length.get(short_id, field_id);
        match len {
            LEN_HOLE => f64::NAN, // undefined
            LEN_NULL => 0.0,      // null
            n => n as f64,
        }
    }

    #[inline]
    pub(crate) fn avg_len_value(&self, field_id: u32) -> f64 {
        self.avg_field_length.get(field_id as usize).copied().flatten().unwrap_or(f64::NAN)
    }
}
