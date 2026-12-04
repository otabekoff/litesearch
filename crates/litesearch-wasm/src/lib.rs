//! WebAssembly bindings for LiteSearch, used by the `@mohirlab/litesearch` npm package.
//!
//! The JavaScript side keeps what is inherently JavaScript (document IDs,
//! stored fields, user callbacks) and talks to the engine through a shared
//! input buffer in linear memory, so the boundary is crossed as rarely and as
//! cheaply as possible:
//!
//! - documents: all field texts of a batch, encoded into the buffer, with
//!   their lengths;
//! - queries: a binary plan (numbers as `f64`, strings as UTF-16 code units);
//! - results: typed arrays read straight from linear memory.
//!
//! Everything read from the buffer is bounds-checked: a malformed call is an
//! error, never a trap (which would take the whole module down).

use std::cell::{RefCell, UnsafeCell};

use litesearch::query::{FieldBoost, Packed, SearchOutput};
use litesearch::{
    cesu, CombineWith, Index, LoadedExtras, Loader, Query, RadixTree, StructureEvent, TermOptions, TermQuery, Warning,
};
use wasm_bindgen::prelude::*;

#[cfg(target_arch = "wasm32")]
mod alloc;

#[cfg(target_arch = "wasm32")]
#[global_allocator]
static ALLOCATOR: alloc::GlobalDlmalloc = alloc::GlobalDlmalloc::new();

/// Marks a field that is absent from a document.
const MISSING: u32 = u32::MAX;

/// Deepest query nesting accepted (deeper plans would risk the stack).
const MAX_DEPTH: usize = 1000;

// ---------------------------------------------------------------------------
// The shared input buffer.

struct Input(UnsafeCell<Vec<u64>>);

// The WebAssembly build is single-threaded.
unsafe impl Sync for Input {}

static INPUT: Input = Input(UnsafeCell::new(Vec::new()));

fn input() -> &'static [u8] {
    // SAFETY: single-threaded; JavaScript writes the buffer between calls,
    // never during one, and no call holds this slice across another.
    let v = unsafe { &*INPUT.0.get() };
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 8) }
}

/// Frees the shared input buffer if it grew large (after a big batch).
#[wasm_bindgen(js_name = releaseInput)]
pub fn release_input() {
    // SAFETY: see `input`.
    let v = unsafe { &mut *INPUT.0.get() };
    if v.len() > 1 << 14 {
        *v = Vec::new();
    }
}

/// Makes the shared input buffer at least `bytes` long (keeping its content)
/// and returns its address (8-byte aligned). The address changes when it
/// grows.
#[wasm_bindgen(js_name = inputBuffer)]
pub fn input_buffer(bytes: u32) -> *mut u8 {
    // SAFETY: see `input`.
    let v = unsafe { &mut *INPUT.0.get() };
    let words = (bytes as usize).div_ceil(8);
    if v.len() < words {
        v.resize(words, 0);
    }
    v.as_mut_ptr() as *mut u8
}

/// An error from the engine, as JavaScript sees it: errors MiniSearch also
/// throws use MiniSearch's exact text, so LiteSearch stays a drop-in
/// replacement even for code that inspects messages.
fn engine_error(message: &str) -> JsValue {
    const VERSION: &str = "cannot deserialize an index created with an incompatible version";
    if message.ends_with(VERSION) {
        return JsError::new(&format!("MiniSearch: {VERSION}")).into();
    }
    JsError::new(message).into()
}

fn malformed() -> JsValue {
    JsError::new("LiteSearch: malformed internal call").into()
}

/// Bounds-checked reads from the input buffer.
struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new() -> Self {
        Reader { buf: input() }
    }

    fn u32s(&self, offset: usize, count: usize) -> Result<&'a [u32], JsValue> {
        let end = count.checked_mul(4).and_then(|n| n.checked_add(offset)).ok_or_else(malformed)?;
        let bytes = self.buf.get(offset..end).ok_or_else(malformed)?;
        if !offset.is_multiple_of(4) {
            return Err(malformed());
        }
        // SAFETY: in bounds, and aligned (the buffer is 8-byte aligned).
        Ok(unsafe { std::slice::from_raw_parts(bytes.as_ptr() as *const u32, count) })
    }

    fn f64s(&self, offset: usize, count: usize) -> Result<&'a [f64], JsValue> {
        let end = count.checked_mul(8).and_then(|n| n.checked_add(offset)).ok_or_else(malformed)?;
        let bytes = self.buf.get(offset..end).ok_or_else(malformed)?;
        if !offset.is_multiple_of(8) {
            return Err(malformed());
        }
        // SAFETY: as above.
        Ok(unsafe { std::slice::from_raw_parts(bytes.as_ptr() as *const f64, count) })
    }

    fn u16s(&self, offset: usize, count: usize) -> Result<&'a [u16], JsValue> {
        let end = count.checked_mul(2).and_then(|n| n.checked_add(offset)).ok_or_else(malformed)?;
        let bytes = self.buf.get(offset..end).ok_or_else(malformed)?;
        if !offset.is_multiple_of(2) {
            return Err(malformed());
        }
        // SAFETY: as above.
        Ok(unsafe { std::slice::from_raw_parts(bytes.as_ptr() as *const u16, count) })
    }

    fn bytes(&self, offset: usize, len: usize) -> Result<&'a [u8], JsValue> {
        let end = offset.checked_add(len).ok_or_else(malformed)?;
        self.buf.get(offset..end).ok_or_else(malformed)
    }
}

/// Walks text (UTF-8 or CESU-8), cutting consecutive slices of given UTF-16
/// lengths. Never panics: it stops at the end of the text.
struct Cutter<'a> {
    text: &'a [u8],
    pos: usize,
}

impl<'a> Cutter<'a> {
    fn new(text: &'a [u8]) -> Self {
        Cutter { text, pos: 0 }
    }

    #[inline]
    fn take(&mut self, utf16_len: u32) -> &'a [u8] {
        let start = self.pos;
        let mut units = 0u32;
        let mut pos = start;
        while units < utf16_len && pos < self.text.len() {
            let b = self.text[pos];
            let (len, u) = if b < 0x80 {
                (1, 1)
            } else if b < 0xE0 {
                (2, 1)
            } else if b < 0xF0 {
                (3, 1) // includes CESU-8 surrogates
            } else {
                (4, 2)
            };
            pos = (pos + len).min(self.text.len());
            units += u;
        }
        self.pos = pos;
        &self.text[start..pos]
    }

    /// Takes a term and converts it to CESU-8 (terms may come as UTF-8).
    fn take_term(&mut self, utf16_len: u32) -> Vec<u8> {
        let piece = self.take(utf16_len);
        let mut term = Vec::with_capacity(piece.len());
        let mut i = 0;
        while i < piece.len() {
            let (cp, len) = cesu::code_point_at(piece, i);
            cesu::push_code_point(&mut term, cp);
            i += len;
        }
        term
    }
}

fn align8(n: usize) -> usize {
    (n + 7) & !7
}

fn warnings_json(warnings: &[Warning]) -> String {
    if warnings.is_empty() {
        return String::new();
    }
    let mut out = String::from("[");
    for (i, w) in warnings.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("[{},{},\"", w.short_id, w.field_id));
        for u in cesu::Units::new(&w.term) {
            match u {
                0x22 => out.push_str("\\\""),
                0x5C => out.push_str("\\\\"),
                0x20..=0x7E => out.push(u as u8 as char),
                _ => out.push_str(&format!("\\u{u:04x}")),
            }
        }
        out.push_str("\"]");
    }
    out.push(']');
    out
}

/// A JavaScript string from CESU-8 bytes (exact, lone surrogates included).
fn js_string(b: &[u8]) -> JsValue {
    if cesu::is_well_formed(b) {
        JsValue::from_str(&cesu::decode(b))
    } else {
        let units: Vec<u16> = cesu::Units::new(b).collect();
        js_sys::JsString::from_char_code(&units).into()
    }
}

// ---------------------------------------------------------------------------
// Query plans.
//
// A plan is a stream of f64 (pre-order):
//   wildcard:    0, boostDocument (-1 for none)
//   terms:       1, op, nTerms, (unitOffset, unitLength, fuzzy, prefix, boost)*,
//                nFields, (nameId, fieldId (-1 for none), boost)*,
//                fuzzyWeight, prefixWeight, maxFuzzy, k, b, d, boostDocument
//   combination: 2, op, nQueries, query*
// with op 0 = or, 1 = and, 2 = and_not, and strings as UTF-16 code units.

struct PlanReader<'a> {
    nums: &'a [f64],
    units: &'a [u16],
    pos: usize,
}

impl PlanReader<'_> {
    fn num(&mut self) -> Result<f64, JsValue> {
        let v = *self.nums.get(self.pos).ok_or_else(malformed)?;
        self.pos += 1;
        Ok(v)
    }

    fn count(&mut self) -> Result<usize, JsValue> {
        let v = self.num()?;
        if !(0.0..=1e9).contains(&v) {
            return Err(malformed());
        }
        Ok(v as usize)
    }

    fn opt_id(&mut self) -> Result<Option<u32>, JsValue> {
        let v = self.num()?;
        Ok(if (0.0..=u32::MAX as f64).contains(&v) { Some(v as u32) } else { None })
    }

    fn op(&mut self) -> Result<CombineWith, JsValue> {
        Ok(match self.num()? as u32 {
            0 => CombineWith::Or,
            1 => CombineWith::And,
            2 => CombineWith::AndNot,
            _ => return Err(malformed()),
        })
    }

    fn query(&mut self, depth: usize) -> Result<Query, JsValue> {
        if depth > MAX_DEPTH {
            return Err(JsError::new("LiteSearch: query too deeply nested").into());
        }
        match self.num()? as u32 {
            0 => Ok(Query::Wildcard { boost_document: self.opt_id()? }),
            1 => {
                let combine_with = self.op()?;
                let n = self.count()?;
                let mut terms = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    let offset = self.count()?;
                    let len = self.count()?;
                    let end = offset.checked_add(len).ok_or_else(malformed)?;
                    let units = self.units.get(offset..end).ok_or_else(malformed)?;
                    let term = cesu::from_utf16(units).into_boxed_slice();
                    let fuzzy = self.num()?;
                    let prefix = self.num()? != 0.0;
                    let boost = self.num()?;
                    terms.push(TermQuery { term, fuzzy, prefix, boost });
                }
                let nf = self.count()?;
                let mut fields = Vec::with_capacity(nf.min(1024));
                for _ in 0..nf {
                    let name = self.num()? as u32;
                    let id = self.opt_id()?;
                    let boost = self.num()?;
                    fields.push(FieldBoost { name, id, boost });
                }
                let options = TermOptions {
                    fields,
                    fuzzy_weight: self.num()?,
                    prefix_weight: self.num()?,
                    max_fuzzy: self.num()?,
                    k: self.num()?,
                    b: self.num()?,
                    d: self.num()?,
                    boost_document: self.opt_id()?,
                };
                Ok(Query::Terms { combine_with, terms, options })
            }
            2 => {
                let combine_with = self.op()?;
                let n = self.count()?;
                let mut queries = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    queries.push(self.query(depth + 1)?);
                }
                Ok(Query::Combination { combine_with, queries })
            }
            _ => Err(malformed()),
        }
    }
}

/// Reads a plan of `num_count` numbers and `unit_count` code units from the
/// input buffer (numbers first; code units at the next 8-byte boundary).
fn read_plan(num_count: u32, unit_count: u32) -> Result<Query, JsValue> {
    let r = Reader::new();
    let nums = r.f64s(0, num_count as usize)?;
    let units = r.u16s(align8(num_count as usize * 8), unit_count as usize)?;
    let mut p = PlanReader { nums, units, pos: 0 };
    let q = p.query(0)?;
    if p.pos != nums.len() {
        return Err(malformed());
    }
    Ok(q)
}

#[wasm_bindgen]
extern "C" {
    /// `(fnIndex, shortId, term | null) => number | null`
    #[wasm_bindgen(typescript_type = "Function")]
    pub type BoostFn;

    #[wasm_bindgen(method, catch, js_name = call)]
    fn call3(this: &BoostFn, ctx: &JsValue, a: u32, b: u32, c: &JsValue) -> Result<JsValue, JsValue>;
}

/// Calls `boostDocument` functions from Rust, caching the term string and
/// remembering the first exception thrown.
struct BoostCaller<'a> {
    f: Option<&'a BoostFn>,
    last_term: Option<(Vec<u8>, JsValue)>,
    error: RefCell<Option<JsValue>>,
}

impl<'a> BoostCaller<'a> {
    fn new(f: Option<&'a BoostFn>) -> Self {
        BoostCaller { f, last_term: None, error: RefCell::new(None) }
    }

    fn call(&mut self, index: u32, short_id: u32, term: Option<&[u8]>) -> Option<f64> {
        if self.error.borrow().is_some() {
            return None;
        }
        let f = self.f?;
        let term = match term {
            None => JsValue::NULL,
            Some(t) => match &self.last_term {
                Some((s, v)) if s == t => v.clone(),
                _ => {
                    let v = js_string(t);
                    self.last_term = Some((t.to_vec(), v.clone()));
                    v
                }
            },
        };
        match f.call3(&JsValue::UNDEFINED, index, short_id, &term) {
            Ok(v) => v.as_f64(),
            Err(e) => {
                *self.error.borrow_mut() = Some(e);
                None
            }
        }
    }

    fn finish(self) -> Result<(), JsValue> {
        match self.error.into_inner() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

// ---------------------------------------------------------------------------
// The index.

/// The search index, driven by the JavaScript `LiteSearch` class.
#[wasm_bindgen]
pub struct WasmIndex {
    index: Index,
    extras: LoadedExtras,
    out: SearchOutput,
    packed: Packed,
    /// `[structurePtr, structureLen, scoresPtr, scoresLen, stringsPtr,
    /// stringsLen, lensPtr, lensLen, utf8]` of `packed`, for JavaScript to
    /// read straight from linear memory. New strings are UTF-8 bytes when
    /// `utf8` is 1, UTF-16 code units otherwise.
    layout: [u32; 9],
}

impl WasmIndex {
    fn with(index: Index, extras: LoadedExtras) -> WasmIndex {
        WasmIndex { index, extras, out: SearchOutput::default(), packed: Packed::default(), layout: [0; 9] }
    }

    fn update_layout(&mut self) {
        let p = &self.packed;
        let (strings_ptr, strings_len) = if p.utf8 {
            (p.new_strings_utf8.as_ptr() as u32, p.new_strings_utf8.len() as u32)
        } else {
            (p.new_strings.as_ptr() as u32, p.new_strings.len() as u32)
        };
        self.layout = [
            p.structure.as_ptr() as u32,
            p.structure.len() as u32,
            p.scores.as_ptr() as u32,
            p.scores.len() as u32,
            strings_ptr,
            strings_len,
            p.new_string_lens.as_ptr() as u32,
            p.new_string_lens.len() as u32,
            p.utf8 as u32,
        ];
    }

    fn run(&mut self, num_count: u32, unit_count: u32, sort: bool, boost: Option<BoostFn>) -> Result<(), JsValue> {
        let query = read_plan(num_count, unit_count)?;
        let mut caller = BoostCaller::new(boost.as_ref());
        self.index.search_into(&query, sort, &mut |i, d, t| caller.call(i, d, t), &mut self.out);
        caller.finish()
    }
}

impl Default for WasmIndex {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl WasmIndex {
    #[wasm_bindgen(constructor)]
    pub fn new() -> WasmIndex {
        WasmIndex::with(Index::new(), LoadedExtras::default())
    }

    #[wasm_bindgen(js_name = documentCount)]
    pub fn document_count(&self) -> f64 {
        self.index.document_count()
    }

    #[wasm_bindgen(js_name = nextId)]
    pub fn next_id(&self) -> u32 {
        self.index.next_id()
    }

    #[wasm_bindgen(js_name = termCount)]
    pub fn term_count(&self) -> u32 {
        self.index.term_count() as u32
    }

    #[wasm_bindgen(js_name = dirtCount)]
    pub fn dirt_count(&self) -> f64 {
        self.index.dirt_count()
    }

    #[wasm_bindgen(js_name = setDirtCount)]
    pub fn set_dirt_count(&mut self, dirt_count: f64) {
        self.index.set_dirt_count(dirt_count);
    }

    /// Adds `doc_count` documents with the default tokenizer. Input:
    /// `u32 fieldIds[fieldCount]`, `u32 lens[docCount × fieldCount]` (UTF-16
    /// length, or `MISSING`), then, at the next 8-byte boundary, the
    /// concatenated texts (`byte_len` bytes, UTF-8 or CESU-8).
    #[wasm_bindgen(js_name = addTexts)]
    pub fn add_texts(&mut self, doc_count: u32, field_count: u32, byte_len: u32) -> Result<(), JsValue> {
        let r = Reader::new();
        let (nd, nf) = (doc_count as usize, field_count as usize);
        let field_ids = r.u32s(0, nf)?;
        let lens = r.u32s(nf * 4, nd.checked_mul(nf).ok_or_else(malformed)?)?;
        let text = r.bytes(align8((nf + nd * nf) * 4), byte_len as usize)?;
        let mut cut = Cutter::new(text);
        for d in 0..nd {
            let short_id = self.index.add_document();
            for (f, &field_id) in field_ids.iter().enumerate() {
                let len = lens[d * nf + f];
                if len == MISSING {
                    continue;
                }
                self.index.add_field_text(short_id, field_id, cut.take(len));
            }
        }
        Ok(())
    }

    /// Adds `doc_count` documents from processed terms. Input:
    /// `u32 fieldIds[fieldCount]`, `u32 meta[docCount × fieldCount × 2]`
    /// (distinct token count or `MISSING`, term count), `u32
    /// termLens[termCount]` (UTF-16), then, at the next 8-byte boundary, the
    /// concatenated terms.
    #[wasm_bindgen(js_name = addTerms)]
    pub fn add_terms(
        &mut self,
        doc_count: u32,
        field_count: u32,
        term_count: u32,
        byte_len: u32,
    ) -> Result<(), JsValue> {
        let r = Reader::new();
        let (nd, nf, nt) = (doc_count as usize, field_count as usize, term_count as usize);
        let field_ids = r.u32s(0, nf)?;
        let meta_count = nd.checked_mul(nf).and_then(|n| n.checked_mul(2)).ok_or_else(malformed)?;
        let meta = r.u32s(nf * 4, meta_count)?;
        let term_lens = r.u32s((nf + meta_count) * 4, nt)?;
        let text = r.bytes(align8((nf + meta_count + nt) * 4), byte_len as usize)?;
        let mut cut = Cutter::new(text);
        let mut lens = term_lens.iter();
        for d in 0..nd {
            let short_id = self.index.add_document();
            for (f, &field_id) in field_ids.iter().enumerate() {
                let i = (d * nf + f) * 2;
                let (unique, n) = (meta[i], meta[i + 1]);
                if unique == MISSING {
                    continue;
                }
                let terms: Vec<Vec<u8>> = (0..n).map(|_| cut.take_term(*lens.next().unwrap_or(&0))).collect();
                self.index.add_field_terms(short_id, field_id, unique, terms.iter().map(|t| &t[..]));
            }
        }
        Ok(())
    }

    /// Removes one document's fields (default tokenizer; input as for
    /// `addTexts` with one document). Returns warnings as JSON `[[shortId,
    /// fieldId, term], …]`, or `""`.
    #[wasm_bindgen(js_name = removeTexts)]
    pub fn remove_texts(&mut self, short_id: u32, field_count: u32, byte_len: u32) -> Result<String, JsValue> {
        let r = Reader::new();
        let nf = field_count as usize;
        let field_ids = r.u32s(0, nf)?;
        let lens = r.u32s(nf * 4, nf)?;
        let text = r.bytes(align8(nf * 2 * 4), byte_len as usize)?;
        let mut cut = Cutter::new(text);
        let mut warnings = Vec::new();
        for (f, &field_id) in field_ids.iter().enumerate() {
            if lens[f] == MISSING {
                continue;
            }
            self.index.remove_field_text(short_id, field_id, cut.take(lens[f]), &mut warnings);
        }
        self.index.finish_remove(short_id);
        Ok(warnings_json(&warnings))
    }

    /// Removes one document's fields from processed terms (input as for
    /// `addTerms` with one document).
    #[wasm_bindgen(js_name = removeTerms)]
    pub fn remove_terms(
        &mut self,
        short_id: u32,
        field_count: u32,
        term_count: u32,
        byte_len: u32,
    ) -> Result<String, JsValue> {
        let r = Reader::new();
        let (nf, nt) = (field_count as usize, term_count as usize);
        let field_ids = r.u32s(0, nf)?;
        let meta = r.u32s(nf * 4, nf * 2)?;
        let term_lens = r.u32s(nf * 3 * 4, nt)?;
        let text = r.bytes(align8((nf * 3 + nt) * 4), byte_len as usize)?;
        let mut cut = Cutter::new(text);
        let mut lens = term_lens.iter();
        let mut warnings = Vec::new();
        for (f, &field_id) in field_ids.iter().enumerate() {
            let (unique, n) = (meta[f * 2], meta[f * 2 + 1]);
            if unique == MISSING {
                continue;
            }
            let terms: Vec<Vec<u8>> = (0..n).map(|_| cut.take_term(*lens.next().unwrap_or(&0))).collect();
            self.index.remove_field_terms(short_id, field_id, unique, terms.iter().map(|t| &t[..]), &mut warnings);
        }
        self.index.finish_remove(short_id);
        Ok(warnings_json(&warnings))
    }

    /// Releases spare capacity (after adding many documents).
    pub fn compact(&mut self) {
        self.index.compact();
    }

    pub fn discard(&mut self, short_id: u32) {
        self.index.discard(short_id);
    }

    pub fn clear(&mut self) {
        self.index.clear();
    }

    /// Runs the plan in the input buffer (see `read_plan`). Returns the
    /// number of hits; read them through `outLayout`.
    pub fn search(
        &mut self,
        num_count: u32,
        unit_count: u32,
        sort: bool,
        boost: Option<BoostFn>,
    ) -> Result<u32, JsValue> {
        self.run(num_count, unit_count, sort, boost)?;
        self.out.pack_hits_into(&mut self.packed);
        self.update_layout();
        Ok(self.packed.scores.len() as u32)
    }

    /// Runs the plan and groups the results into suggestions. Returns their
    /// number; read them through `outLayout`.
    pub fn suggest(&mut self, num_count: u32, unit_count: u32, boost: Option<BoostFn>) -> Result<u32, JsValue> {
        self.run(num_count, unit_count, true, boost)?;
        self.out.pack_suggestions_into(&mut self.packed);
        self.update_layout();
        Ok(self.packed.scores.len() as u32)
    }

    /// Address of the output layout (nine `u32`, see `layout`). Valid
    /// until the next call into the module.
    #[wasm_bindgen(js_name = outLayout)]
    pub fn out_layout(&self) -> *const u32 {
        self.layout.as_ptr()
    }

    #[wasm_bindgen(js_name = vacuumBegin)]
    pub fn vacuum_begin(&mut self) -> u32 {
        self.index.vacuum_begin() as u32
    }

    #[wasm_bindgen(js_name = vacuumStep)]
    pub fn vacuum_step(&mut self, batch_size: u32) -> u32 {
        self.index.vacuum_step(batch_size as usize) as u32
    }

    #[wasm_bindgen(js_name = vacuumEnd)]
    pub fn vacuum_end(&mut self, initial_dirt_count: f64) {
        self.index.vacuum_end(initial_dirt_count);
    }

    /// `{"fieldLength":…,"index":…}` as JSON (see `averageFieldLength`).
    #[wasm_bindgen(js_name = toJSONParts)]
    pub fn to_json_parts(&self) -> String {
        let mut out = String::from("{\"fieldLength\":");
        self.index.write_field_length(&mut out);
        out.push_str(",\"index\":");
        self.index.write_index(&mut out);
        out.push('}');
        out
    }

    /// Average field lengths, `NaN` where unset (serialized as `null`).
    /// Formatting them is left to JavaScript, which keeps float formatting
    /// code out of the module.
    #[wasm_bindgen(js_name = averageFieldLength)]
    pub fn average_field_length(&self) -> Vec<f64> {
        self.index.average_field_lengths().iter().map(|a| a.unwrap_or(f64::NAN)).collect()
    }

    #[wasm_bindgen(js_name = setLive)]
    pub fn set_live(&mut self, ids: &[u32]) -> Result<(), JsValue> {
        self.index.set_live_ids(ids).map_err(|e| engine_error(&e))
    }

    #[wasm_bindgen(js_name = takeDocumentIds)]
    pub fn take_document_ids(&mut self) -> Option<String> {
        self.extras.document_ids.take().map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    #[wasm_bindgen(js_name = takeFieldIds)]
    pub fn take_field_ids(&mut self) -> Option<String> {
        self.extras.field_ids.take().map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    #[wasm_bindgen(js_name = takeStoredFields)]
    pub fn take_stored_fields(&mut self) -> Option<String> {
        self.extras.stored_fields.take().map(|b| String::from_utf8_lossy(&b).into_owned())
    }
}

/// Loads a serialized index from the input buffer, in steps.
#[wasm_bindgen]
pub struct WasmLoader {
    loader: Option<Loader>,
}

#[wasm_bindgen]
impl WasmLoader {
    /// Starts loading the `byte_len` bytes of JSON in the input buffer
    /// (validating everything but the term index).
    #[wasm_bindgen(constructor)]
    pub fn new(byte_len: u32) -> Result<WasmLoader, JsValue> {
        let json = Reader::new().bytes(0, byte_len as usize)?.to_vec();
        let loader = Loader::new(json).map_err(|e| engine_error(&e))?;
        Ok(WasmLoader { loader: Some(loader) })
    }

    /// Parses up to `max_terms` terms. Returns whether loading is complete.
    pub fn step(&mut self, max_terms: u32) -> Result<bool, JsValue> {
        let loader = self.loader.as_mut().ok_or_else(malformed)?;
        loader.step(max_terms as usize).map_err(|e| engine_error(&e))
    }

    /// The loaded index (after `step` returned `true`).
    pub fn finish(&mut self) -> Result<WasmIndex, JsValue> {
        let loader = self.loader.take().ok_or_else(malformed)?;
        let (index, extras) = loader.finish();
        Ok(WasmIndex::with(index, extras))
    }
}

// ---------------------------------------------------------------------------
// SearchableMap.

/// A radix tree of JavaScript values, behind the `SearchableMap` export.
///
/// Keys cross the boundary as UTF-16 code units, so any JavaScript string,
/// even one with a lone surrogate (half an emoji), is stored exactly.
#[wasm_bindgen]
pub struct WasmTree {
    tree: RadixTree<JsValue>,
}

impl Default for WasmTree {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl WasmTree {
    #[wasm_bindgen(constructor)]
    pub fn new() -> WasmTree {
        WasmTree { tree: RadixTree::new() }
    }

    pub fn get(&self, key: &[u16]) -> JsValue {
        self.tree.get_raw(&cesu::from_utf16(key)).cloned().unwrap_or(JsValue::UNDEFINED)
    }

    pub fn has(&self, key: &[u16]) -> bool {
        self.tree.get_raw(&cesu::from_utf16(key)).is_some()
    }

    pub fn set(&mut self, key: &[u16], value: JsValue) {
        self.tree.insert_raw(&cesu::from_utf16(key), value);
    }

    /// Deletes `prefix + key`, without restructuring nodes above the view
    /// at `prefix` (as MiniSearch's `atPrefix` views do).
    pub fn delete(&mut self, prefix: &[u16], key: &[u16]) {
        self.tree.remove_under_raw(&cesu::from_utf16(prefix), &cesu::from_utf16(key));
    }

    pub fn clear(&mut self) {
        self.tree.clear();
    }

    pub fn size(&self) -> u32 {
        self.tree.len() as u32
    }

    #[wasm_bindgen(js_name = prefixSize)]
    pub fn prefix_size(&self, prefix: &[u16]) -> u32 {
        self.tree.prefix_len_raw(&cesu::from_utf16(prefix)) as u32
    }

    /// Entries under `prefix`, flattened: `[key, value, key, value, …]`.
    pub fn entries(&self, prefix: &[u16]) -> Vec<JsValue> {
        let mut out = Vec::new();
        self.tree.for_each_prefix_raw(&cesu::from_utf16(prefix), |k, v| {
            out.push(js_string(k));
            out.push(v.clone());
        });
        out
    }

    /// The node structure in insertion order, as tokens: `0, value` for a
    /// leaf, `1, key` to enter a child, `2` to leave it.
    pub fn structure(&self) -> Vec<JsValue> {
        let mut out = Vec::new();
        self.tree.visit_structure(|e| match e {
            StructureEvent::Leaf(v) => {
                out.push(JsValue::from(0));
                out.push(v.clone());
            }
            StructureEvent::Enter(k) => {
                out.push(JsValue::from(1));
                out.push(js_string(k));
            }
            StructureEvent::Exit => out.push(JsValue::from(2)),
        });
        out
    }

    /// Fuzzy matches within the view at `prefix`, relative to it, flattened:
    /// `[key, value, distance, …]`.
    #[wasm_bindgen(js_name = fuzzyGet)]
    pub fn fuzzy_get(&self, prefix: &[u16], key: &[u16], max_distance: u32) -> Vec<JsValue> {
        let mut out = Vec::new();
        self.tree.fuzzy_under_raw(&cesu::from_utf16(prefix), key, max_distance, |k, v, d| {
            out.push(js_string(k));
            out.push(v.clone());
            out.push(JsValue::from(d));
        });
        out
    }
}
