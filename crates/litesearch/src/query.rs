//! Query execution: BM25+ scoring, prefix and fuzzy expansion, and AND / OR /
//! AND_NOT combination. A port of MiniSearch's `executeQuery`,
//! `executeQuerySpec`, `termResults` and `combineResults`.
//!
//! Queries arrive as a resolved [`Query`] plan: tokenization, term processing
//! and the per-term callbacks (`fuzzy`, `prefix`, `boostTerm`) have already
//! been applied. Only `boostDocument` is called back during execution, through
//! the `booster` closure.
//!
//! Strings in results are IDs into a [`StrTable`]. The plan's own terms take
//! the first IDs, in plan order, so a caller that knows the plan needs to read
//! only the strings discovered by prefix and fuzzy matching. Field names are
//! IDs into the caller's own table ([`FieldBoost::name`]).
//!
//! Everything a search allocates is kept in [`SearchOutput`] and reused by
//! the next search, so steady-state searching allocates almost nothing.

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::cesu;
use crate::index::{Index, TermData};
use crate::jsfmt::js_round;

/// How the results of several terms or queries are combined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CombineWith {
    /// Documents matching any term (default).
    #[default]
    Or,
    /// Documents matching every term.
    And,
    /// Documents matching the first term but none of the others.
    AndNot,
}

impl CombineWith {
    /// Parses an operator like MiniSearch: `or`, `and` or `and_not`, in any
    /// letter case.
    pub fn parse(op: &str) -> Option<CombineWith> {
        if op.eq_ignore_ascii_case("or") {
            Some(CombineWith::Or)
        } else if op.eq_ignore_ascii_case("and") {
            Some(CombineWith::And)
        } else if op.eq_ignore_ascii_case("and_not") {
            Some(CombineWith::AndNot)
        } else {
            None
        }
    }
}

/// A resolved query plan.
#[derive(Debug, Clone)]
pub enum Query {
    /// Matches every document (MiniSearch's `MiniSearch.wildcard`).
    Wildcard {
        /// Index of the `boostDocument` function to call, if any.
        boost_document: Option<u32>,
    },
    /// The terms of a query string, each searched and then combined.
    Terms { combine_with: CombineWith, terms: Vec<TermQuery>, options: TermOptions },
    /// A combination of sub-queries.
    Combination { combine_with: CombineWith, queries: Vec<Query> },
}

impl Query {
    /// Calls `f` with every term of the plan, in plan (pre-)order: the order
    /// that gives the terms their string IDs.
    pub fn for_each_term<'a>(&'a self, f: &mut impl FnMut(&'a TermQuery)) {
        match self {
            Query::Wildcard { .. } => {}
            Query::Terms { terms, .. } => terms.iter().for_each(f),
            Query::Combination { queries, .. } => queries.iter().for_each(|q| q.for_each_term(f)),
        }
    }
}

/// One query term (MiniSearch's `QuerySpec`).
#[derive(Debug, Clone)]
pub struct TermQuery {
    /// The term, in CESU-8 (see [`crate::cesu`]; UTF-8 is accepted too).
    pub term: Box<[u8]>,
    /// Fuzziness: 0 for none, below 1 a fraction of the term length, 1 or
    /// more an absolute edit distance.
    pub fuzzy: f64,
    pub prefix: bool,
    pub boost: f64,
}

impl TermQuery {
    /// A term query for a string.
    pub fn new(term: &str, fuzzy: f64, prefix: bool, boost: f64) -> TermQuery {
        TermQuery { term: cesu::encode(term).into(), fuzzy, prefix, boost }
    }
}

/// A field to search, with its boost.
#[derive(Debug, Clone, Copy)]
pub struct FieldBoost {
    /// The field's name, as an ID into the caller's table: results report
    /// matched fields with it.
    pub name: u32,
    /// The field's ID in the index (`None` for unknown fields).
    pub id: Option<u32>,
    pub boost: f64,
}

/// Options shared by the terms of one query string.
#[derive(Debug, Clone)]
pub struct TermOptions {
    pub fields: Vec<FieldBoost>,
    pub fuzzy_weight: f64,
    pub prefix_weight: f64,
    pub max_fuzzy: f64,
    pub k: f64,
    pub b: f64,
    pub d: f64,
    pub boost_document: Option<u32>,
}

impl Default for TermOptions {
    fn default() -> Self {
        TermOptions {
            fields: Vec::new(),
            fuzzy_weight: 0.45,
            prefix_weight: 0.375,
            max_fuzzy: 6.0,
            k: 1.2,
            b: 0.7,
            d: 0.5,
            boost_document: None,
        }
    }
}

/// Called as `booster(function_index, short_id, term)`; `term` is `None` for
/// wildcard queries, and CESU-8 otherwise. Returning `None` skips the
/// document (a falsy boost).
pub type Booster<'a> = dyn FnMut(u32, u32, Option<&[u8]>) -> Option<f64> + 'a;

/// An interning table of CESU-8 strings, reusable across searches: clearing
/// it is O(1) (slots are tagged with a generation).
#[derive(Default)]
pub struct StrTable {
    arena: Vec<u8>,
    spans: Vec<(u32, u32)>,
    index_value: Vec<Option<u32>>,
    /// Open addressing: `(generation, id)`.
    slots: Vec<(u32, u32)>,
    generation: u32,
    known: u32,
    has_space: bool,
}

#[inline]
fn hash_bytes(b: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = rustc_hash::FxHasher::default();
    h.write(b);
    h.write_usize(b.len());
    h.finish()
}

impl StrTable {
    fn clear(&mut self) {
        self.arena.clear();
        self.spans.clear();
        self.index_value.clear();
        self.known = 0;
        self.has_space = false;
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            // Wrapped around: slots tagged with old generations could match.
            self.slots.iter_mut().for_each(|s| *s = (0, 0));
            self.generation = 1;
        }
    }

    /// The string with this ID (CESU-8).
    #[inline]
    pub fn get(&self, id: u32) -> &[u8] {
        let (start, end) = self.spans[id as usize];
        &self.arena[start as usize..end as usize]
    }

    /// The string with this ID, decoded.
    pub fn get_str(&self, id: u32) -> std::borrow::Cow<'_, str> {
        cesu::decode(self.get(id))
    }

    /// Number of strings.
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// Whether the table is empty.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Number of leading IDs that are the plan's terms, in plan order.
    pub fn known(&self) -> u32 {
        self.known
    }

    fn push(&mut self, s: &[u8]) -> u32 {
        let start = self.arena.len() as u32;
        self.arena.extend_from_slice(s);
        self.spans.push((start, self.arena.len() as u32));
        self.index_value.push(array_index(s));
        self.has_space |= s.contains(&b' ');
        (self.spans.len() - 1) as u32
    }

    fn grow(&mut self) {
        let cap = (self.slots.len() * 2).max(16);
        self.slots = vec![(0, 0); cap];
        let mask = cap - 1;
        for id in 0..self.spans.len() as u32 {
            let mut i = hash_bytes(self.get(id)) as usize & mask;
            while self.slots[i].0 == self.generation {
                i = (i + 1) & mask;
            }
            self.slots[i] = (self.generation, id);
        }
    }

    /// Adds a plan term: always a new ID (so IDs follow plan order), but
    /// later lookups find the first occurrence.
    fn add_known(&mut self, s: &[u8]) {
        if self.find(s).is_none() {
            self.insert_new(s);
        } else {
            self.push(s);
        }
        self.known += 1;
    }

    fn find(&self, s: &[u8]) -> Option<u32> {
        if self.slots.is_empty() {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut i = hash_bytes(s) as usize & mask;
        loop {
            let (generation, id) = self.slots[i];
            if generation != self.generation {
                return None;
            }
            if self.get(id) == s {
                return Some(id);
            }
            i = (i + 1) & mask;
        }
    }

    fn insert_new(&mut self, s: &[u8]) -> u32 {
        if (self.spans.len() + 1) * 2 > self.slots.len() {
            self.grow();
        }
        let id = self.push(s);
        let mask = self.slots.len() - 1;
        let mut i = hash_bytes(s) as usize & mask;
        while self.slots[i].0 == self.generation {
            i = (i + 1) & mask;
        }
        self.slots[i] = (self.generation, id);
        id
    }

    #[inline]
    fn intern(&mut self, s: &[u8]) -> u32 {
        match self.find(s) {
            Some(id) => id,
            None => self.insert_new(s),
        }
    }
}

/// If `s` is a JavaScript array index (a canonical integer below 2^32 - 1),
/// returns its value. Such keys come first, in ascending order, when a
/// JavaScript object's keys are enumerated.
fn array_index(s: &[u8]) -> Option<u32> {
    if s.is_empty() || s.len() > 10 || !s.iter().all(u8::is_ascii_digit) || (s.len() > 1 && s[0] == b'0') {
        return None;
    }
    let v = s.iter().fold(0u64, |v, &d| v * 10 + (d - b'0') as u64);
    (v < 4_294_967_295).then_some(v as u32)
}

/// Fields a term was found in (field name IDs).
pub type Fields = SmallVec<[u32; 2]>;
/// Matched terms and their fields, in JavaScript object insertion order.
pub type Matches = SmallVec<[(u32, Fields); 2]>;
/// Matched query terms.
pub type QueryTerms = SmallVec<[u32; 4]>;

/// An intermediate result for one document.
#[derive(Debug, Clone)]
pub struct RawResult {
    pub score: f64,
    /// Matched query terms (string IDs), without duplicates.
    pub terms: QueryTerms,
    /// Matched document terms (string IDs) and the fields they were found in,
    /// in JavaScript object insertion order.
    pub matches: Matches,
}

/// An insertion-ordered map from short ID to result.
#[derive(Default)]
struct ResultMap {
    slots: Vec<Option<(u32, RawResult)>>,
    pos: FxHashMap<u32, u32>,
}

impl ResultMap {
    #[inline]
    fn get_mut(&mut self, doc: u32) -> Option<&mut RawResult> {
        let &i = self.pos.get(&doc)?;
        self.slots[i as usize].as_mut().map(|(_, r)| r)
    }

    #[inline]
    fn take(&mut self, doc: u32) -> Option<RawResult> {
        let i = self.pos.remove(&doc)?;
        self.slots[i as usize].take().map(|(_, r)| r)
    }

    #[inline]
    fn insert(&mut self, doc: u32, r: RawResult) {
        self.pos.insert(doc, self.slots.len() as u32);
        self.slots.push(Some((doc, r)));
    }

    fn clear(&mut self) {
        self.slots.clear();
        self.pos.clear();
    }
}

/// A finished search result.
#[derive(Debug, Clone, Copy)]
pub struct Hit<'a> {
    pub short_id: u32,
    pub score: f64,
    /// Matched query terms (string IDs).
    pub query_terms: &'a [u32],
    /// Matched document terms (string IDs) and their fields (field name IDs),
    /// in `Object.keys(match)` order (so the terms are MiniSearch's `terms`).
    pub matches: &'a [(u32, Fields)],
}

/// A suggestion from [`SearchOutput::suggestions`].
#[derive(Debug, Clone)]
pub struct Suggestion {
    /// The suggested terms (string IDs).
    pub terms: Vec<u32>,
    pub score: f64,
}

/// The output of a search: hits and the string table their IDs refer to.
///
/// Reuse one `SearchOutput` across searches ([`Index::search_into`]): its
/// buffers are kept, so searching allocates almost nothing.
#[derive(Default)]
pub struct SearchOutput {
    slots: Vec<Option<(u32, RawResult)>>,
    order: Vec<u32>,
    keys: Vec<(f64, u32)>,
    pool: Vec<ResultMap>,
    cleanup: Vec<(Box<[u8]>, u32, u32)>,
    fields: Vec<ResolvedField>,
    /// The strings that results refer to.
    pub strings: StrTable,
}

/// Results packed into flat arrays, for cheap transfer to JavaScript.
#[derive(Debug, Default)]
pub struct Packed {
    /// Per hit: `shortId, nQueryTerms, queryTerm…, nMatches, (term, nFields, field…)…`.
    /// Per suggestion: `nTerms, term…`.
    pub structure: Vec<u32>,
    pub scores: Vec<f64>,
    /// Strings beyond the plan's terms, concatenated: as UTF-8 when they are
    /// all well-formed ([`Packed::new_strings_utf8`]), otherwise as UTF-16
    /// code units ([`Packed::new_strings`]).
    pub new_strings_utf8: Vec<u8>,
    /// See [`Packed::new_strings_utf8`].
    pub new_strings: Vec<u16>,
    /// Length of each new string, in UTF-16 code units.
    pub new_string_lens: Vec<u32>,
    /// Whether the new strings are in `new_strings_utf8`.
    pub utf8: bool,
}

#[inline]
fn assign_unique(target: &mut QueryTerms, term: u32) {
    if !target.contains(&term) {
        target.push(term);
    }
}

/// `Object.assign(target, source)` for match objects.
fn assign_matches(target: &mut Matches, source: Matches) {
    for (term, fields) in source {
        match target.iter_mut().find(|(t, _)| *t == term) {
            Some(existing) => existing.1 = fields,
            None => target.push((term, fields)),
        }
    }
}

fn take_map(pool: &mut Vec<ResultMap>) -> ResultMap {
    pool.pop().unwrap_or_default()
}

fn recycle(pool: &mut Vec<ResultMap>, mut map: ResultMap) {
    map.clear();
    pool.push(map);
}

fn combine(mut results: Vec<ResultMap>, op: CombineWith, pool: &mut Vec<ResultMap>) -> ResultMap {
    if results.is_empty() {
        return take_map(pool);
    }
    let rest = results.split_off(1);
    let mut acc = results.pop().unwrap();
    for mut b in rest {
        acc = match op {
            CombineWith::Or => {
                for (doc, rb) in b.slots.drain(..).flatten() {
                    match acc.get_mut(doc) {
                        None => acc.insert(doc, rb),
                        Some(existing) => {
                            existing.score += rb.score;
                            assign_matches(&mut existing.matches, rb.matches);
                            for t in rb.terms {
                                assign_unique(&mut existing.terms, t);
                            }
                        }
                    }
                }
                recycle(pool, b);
                acc
            }
            CombineWith::And => {
                let mut combined = take_map(pool);
                for (doc, rb) in b.slots.drain(..).flatten() {
                    let Some(mut existing) = acc.take(doc) else { continue };
                    for t in rb.terms {
                        assign_unique(&mut existing.terms, t);
                    }
                    existing.score += rb.score;
                    assign_matches(&mut existing.matches, rb.matches);
                    combined.insert(doc, existing);
                }
                recycle(pool, b);
                recycle(pool, acc);
                combined
            }
            CombineWith::AndNot => {
                for (doc, _) in b.slots.drain(..).flatten() {
                    acc.take(doc);
                }
                recycle(pool, b);
                acc
            }
        };
    }
    acc
}

/// Inverse document frequency part of BM25+.
#[inline]
fn bm25_idf(matching: f64, total: f64) -> f64 {
    (1.0 + (total - matching + 0.5) / (matching + 0.5)).ln()
}

/// BM25+ relevance of one term in one field of one document, given its IDF.
#[inline]
fn bm25(idf: f64, tf: f64, field_len: f64, avg_len: f64, k: f64, b: f64, d: f64) -> f64 {
    idf * (d + tf * (k + 1.0) / (tf + k * (1.0 - b + b * field_len / avg_len)))
}

/// A field of a [`TermOptions`], resolved once per query string.
#[derive(Clone, Copy)]
struct ResolvedField {
    id: u32,
    name: u32,
    boost: f64,
}

struct TermParams<'a> {
    source: u32,
    term_boost: f64,
    opts: &'a TermOptions,
    fields: &'a [ResolvedField],
}

/// Where one query term's results are accumulated.
struct Sink<'r> {
    results: &'r mut ResultMap,
    cleanup: &'r mut Vec<(Box<[u8]>, u32, u32)>,
    strings: &'r mut StrTable,
}

impl Index {
    /// Runs a query, filling `out` (whose buffers are reused): scores are
    /// multiplied by the number of matched query terms, and hits are sorted by
    /// descending score when `sort` is true (MiniSearch skips sorting for an
    /// unboosted wildcard query).
    pub fn search_into(&mut self, query: &Query, sort: bool, booster: &mut Booster<'_>, out: &mut SearchOutput) {
        out.strings.clear();
        query.for_each_term(&mut |t| out.strings.add_known(&cesu::normalize(&t.term)));
        let mut map = self.execute_query(query, booster, out);
        // Take the final map's slots as the output, and recycle the old ones.
        std::mem::swap(&mut out.slots, &mut map.slots);
        recycle(&mut out.pool, map);
        out.keys.clear();
        for (i, slot) in out.slots.iter_mut().enumerate() {
            let Some((_, r)) = slot else { continue };
            let quality = if r.terms.is_empty() { 1.0 } else { r.terms.len() as f64 };
            r.score *= quality;
            js_key_order(&mut r.matches, &out.strings);
            out.keys.push((r.score, i as u32));
        }
        if sort {
            sort_by_score(&mut out.keys);
        }
        out.order.clear();
        out.order.extend(out.keys.iter().map(|&(_, i)| i));
    }

    /// Runs a query and returns its output (see [`Index::search_into`]).
    pub fn search(&mut self, query: &Query, sort: bool, booster: &mut Booster<'_>) -> SearchOutput {
        let mut out = SearchOutput::default();
        self.search_into(query, sort, booster, &mut out);
        out
    }

    fn execute_query(&mut self, query: &Query, booster: &mut Booster<'_>, out: &mut SearchOutput) -> ResultMap {
        match query {
            Query::Wildcard { boost_document } => {
                let mut results = take_map(&mut out.pool);
                for doc in self.live_ids() {
                    let score = match boost_document {
                        Some(bd) => booster(*bd, doc, None).unwrap_or(f64::NAN),
                        None => 1.0,
                    };
                    results.insert(doc, RawResult { score, terms: QueryTerms::new(), matches: Matches::new() });
                }
                results
            }
            Query::Combination { combine_with, queries } => {
                let results: Vec<ResultMap> = queries.iter().map(|q| self.execute_query(q, booster, out)).collect();
                combine(results, *combine_with, &mut out.pool)
            }
            Query::Terms { combine_with, terms, options } => {
                let mut fields = std::mem::take(&mut out.fields);
                fields.clear();
                fields.extend(
                    options
                        .fields
                        .iter()
                        .filter_map(|f| Some(ResolvedField { id: f.id?, name: f.name, boost: f.boost })),
                );
                let mut results = Vec::with_capacity(terms.len());
                for spec in terms {
                    let mut map = take_map(&mut out.pool);
                    let mut cleanup = std::mem::take(&mut out.cleanup);
                    let source = out.strings.find(&cesu::normalize(&spec.term)).unwrap_or(0);
                    let mut sink = Sink { results: &mut map, cleanup: &mut cleanup, strings: &mut out.strings };
                    self.execute_term(spec, source, options, &fields, booster, &mut sink);
                    // MiniSearch removes stale postings of discarded documents
                    // as it finds them; apply those removals now.
                    for (term, field_id, doc) in cleanup.drain(..) {
                        self.remove_term(field_id, doc, &term, None);
                    }
                    out.cleanup = cleanup;
                    results.push(map);
                }
                out.fields = fields;
                combine(results, *combine_with, &mut out.pool)
            }
        }
    }

    fn execute_term(
        &self,
        spec: &TermQuery,
        source: u32,
        opts: &TermOptions,
        fields: &[ResolvedField],
        booster: &mut Booster<'_>,
        sink: &mut Sink<'_>,
    ) {
        let normalized = cesu::normalize(&spec.term);
        let term: &[u8] = &normalized;
        let query_len = cesu::utf16_len(term);
        let p = TermParams { source, term_boost: spec.boost, opts, fields };

        if let Some(data) = self.tree.get(term) {
            self.term_results(&p, term, 1.0, data, booster, sink);
        }

        if spec.prefix {
            self.tree.for_each_prefix(term, |derived, data| {
                if derived.len() == term.len() {
                    return; // exact match, already scored
                }
                let len = cesu::utf16_len(derived);
                let distance = (len - query_len) as f64;
                let len = len as f64;
                let weight = opts.prefix_weight * len / (len + 0.3 * distance);
                self.term_results(&p, derived, weight, data, booster, sink);
            });
        }

        if spec.fuzzy != 0.0 && !spec.fuzzy.is_nan() {
            let fuzzy = spec.fuzzy;
            let max_distance = if fuzzy < 1.0 { opts.max_fuzzy.min(js_round(query_len as f64 * fuzzy)) } else { fuzzy };
            if max_distance >= 1.0 {
                let max_distance = max_distance.min(u32::MAX as f64) as u32;
                let units: SmallVec<[u16; 32]> = cesu::Units::new(term).collect();
                self.tree.fuzzy_for_each(&units, max_distance, |derived, data, distance| {
                    // Exact matches are already scored, and prefix matches are
                    // scored as prefix matches.
                    if distance == 0 || (spec.prefix && derived.starts_with(term)) {
                        return;
                    }
                    let len = cesu::utf16_len(derived) as f64;
                    let weight = opts.fuzzy_weight * len / (len + distance as f64);
                    self.term_results(&p, derived, weight, data, booster, sink);
                });
            }
        }
    }

    fn term_results(
        &self,
        p: &TermParams<'_>,
        derived: &[u8],
        weight: f64,
        data: &TermData,
        booster: &mut Booster<'_>,
        sink: &mut Sink<'_>,
    ) {
        let mut derived_id = None;
        let opts = p.opts;
        for field in p.fields {
            let Some((_, postings)) = data.iter().find(|(f, _)| *f == field.id) else { continue };
            let mut matching = postings.len() as f64;
            let avg_len = self.avg_len_value(field.id);
            // The IDF only changes when a discarded document is skipped:
            // compute the logarithm once per field, not once per document.
            let mut idf_matching = f64::NAN;
            let mut idf = 0.0;
            sink.results.pos.reserve(postings.len());
            for &(doc, tf) in postings {
                if !self.is_live(doc) {
                    sink.cleanup.push((derived.into(), field.id, doc));
                    matching -= 1.0;
                    continue;
                }
                let doc_boost = match opts.boost_document {
                    Some(bd) => match booster(bd, doc, Some(derived)) {
                        Some(v) => v,
                        None => continue,
                    },
                    None => 1.0,
                };
                if matching != idf_matching {
                    idf = bm25_idf(matching, self.document_count);
                    idf_matching = matching;
                }
                let field_len = self.field_len_value(doc, field.id);
                let raw = bm25(idf, tf as f64, field_len, avg_len, opts.k, opts.b, opts.d);
                let weighted = weight * p.term_boost * field.boost * doc_boost * raw;
                let derived_id = *derived_id.get_or_insert_with(|| sink.strings.intern(derived));
                match sink.results.get_mut(doc) {
                    Some(r) => {
                        r.score += weighted;
                        assign_unique(&mut r.terms, p.source);
                        match r.matches.iter_mut().find(|(t, _)| *t == derived_id) {
                            Some(m) => m.1.push(field.name),
                            None => r.matches.push((derived_id, smallvec::smallvec![field.name])),
                        }
                    }
                    None => {
                        let mut terms = QueryTerms::new();
                        terms.push(p.source);
                        let mut matches = Matches::new();
                        matches.push((derived_id, smallvec::smallvec![field.name]));
                        sink.results.insert(doc, RawResult { score: weighted, terms, matches });
                    }
                }
            }
        }
    }
}

/// Puts matches in `Object.keys(match)` order: integer-like keys first,
/// ascending, then the others in insertion order.
fn js_key_order(matches: &mut Matches, strings: &StrTable) {
    if matches.len() < 2 || !matches.iter().any(|(t, _)| strings.index_value[*t as usize].is_some()) {
        return;
    }
    let key = |t: u32| match strings.index_value[t as usize] {
        Some(v) => (0u8, v),
        None => (1u8, 0),
    };
    // Insertion sort: stable, tiny, and match lists are short.
    for i in 1..matches.len() {
        let mut j = i;
        while j > 0 && key(matches[j - 1].0) > key(matches[j].0) {
            matches.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// Sorts `(score, position)` keys by descending score, ties in position
/// order (so it is a stable sort by score); NaN scores go last.
fn sort_by_score(keys: &mut [(f64, u32)]) {
    keys.sort_unstable_by(|&(a, i), &(b, j)| {
        let by_score = match (a.is_nan(), b.is_nan()) {
            (false, false) => b.total_cmp(&a),
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
        };
        by_score.then(i.cmp(&j))
    });
}

/// What identifies a suggestion: MiniSearch groups by `terms.join(' ')`.
#[derive(PartialEq, Eq, Hash)]
enum PhraseKey {
    /// The term IDs: equal phrases have equal IDs when no term contains a
    /// space (terms are interned).
    Ids(SmallVec<[u32; 4]>),
    /// The joined text, when some term contains a space (custom tokenizers).
    Text(Vec<u8>),
}

impl SearchOutput {
    /// Number of hits.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether there are no hits.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The hits, in result order.
    pub fn hits(&self) -> impl ExactSizeIterator<Item = Hit<'_>> + '_ {
        self.order.iter().map(move |&i| {
            let (short_id, r) = self.slots[i as usize].as_ref().expect("ordered slots are filled");
            Hit { short_id: *short_id, score: r.score, query_terms: &r.terms, matches: &r.matches }
        })
    }

    fn phrase_key(&self, terms: impl Iterator<Item = u32>) -> PhraseKey {
        if !self.strings.has_space {
            return PhraseKey::Ids(terms.collect());
        }
        let mut text = Vec::new();
        for (i, t) in terms.enumerate() {
            if i > 0 {
                text.push(b' ');
            }
            text.extend_from_slice(self.strings.get(t));
        }
        PhraseKey::Text(text)
    }

    /// Groups the (sorted) hits into suggestions, like MiniSearch's
    /// `autoSuggest`: by the phrase of their matched terms.
    pub fn suggestions(&self) -> Vec<Suggestion> {
        let mut groups: Vec<(Suggestion, f64)> = Vec::new();
        let mut by_phrase: FxHashMap<PhraseKey, usize> = FxHashMap::default();
        for hit in self.hits() {
            let key = self.phrase_key(hit.matches.iter().map(|(t, _)| *t));
            match by_phrase.get(&key) {
                Some(&i) => {
                    groups[i].0.score += hit.score;
                    groups[i].1 += 1.0;
                }
                None => {
                    by_phrase.insert(key, groups.len());
                    let terms = hit.matches.iter().map(|(t, _)| *t).collect();
                    groups.push((Suggestion { terms, score: hit.score }, 1.0));
                }
            }
        }
        let mut keys: Vec<(f64, u32)> = Vec::with_capacity(groups.len());
        for (i, (s, count)) in groups.iter_mut().enumerate() {
            s.score /= *count;
            keys.push((s.score, i as u32));
        }
        sort_by_score(&mut keys);
        let mut groups: Vec<Option<Suggestion>> = groups.into_iter().map(|(s, _)| Some(s)).collect();
        keys.iter().filter_map(|&(_, i)| groups[i as usize].take()).collect()
    }

    fn pack_new_strings(&self, packed: &mut Packed) {
        packed.new_strings.clear();
        packed.new_strings_utf8.clear();
        packed.new_string_lens.clear();
        let ids = self.strings.known()..self.strings.len() as u32;
        packed.utf8 = ids.clone().all(|id| cesu::is_well_formed(self.strings.get(id)));
        for id in ids {
            let s = self.strings.get(id);
            packed.new_string_lens.push(cesu::utf16_len(s) as u32);
            if packed.utf8 {
                packed.new_strings_utf8.extend_from_slice(cesu::decode(s).as_bytes());
            } else {
                packed.new_strings.extend(cesu::Units::new(s));
            }
        }
    }

    /// Packs the hits into `packed`, reusing its buffers (see [`Packed`]).
    pub fn pack_hits_into(&self, packed: &mut Packed) {
        packed.structure.clear();
        packed.scores.clear();
        packed.structure.reserve(self.len() * 6);
        packed.scores.reserve(self.len());
        for h in self.hits() {
            let st = &mut packed.structure;
            st.push(h.short_id);
            st.push(h.query_terms.len() as u32);
            st.extend_from_slice(h.query_terms);
            st.push(h.matches.len() as u32);
            for (term, fields) in h.matches {
                st.push(*term);
                st.push(fields.len() as u32);
                st.extend_from_slice(fields);
            }
            packed.scores.push(h.score);
        }
        self.pack_new_strings(packed);
    }

    /// Packs the suggestions into `packed`, reusing its buffers.
    pub fn pack_suggestions_into(&self, packed: &mut Packed) {
        let suggestions = self.suggestions();
        packed.structure.clear();
        packed.scores.clear();
        for s in &suggestions {
            packed.structure.push(s.terms.len() as u32);
            packed.structure.extend_from_slice(&s.terms);
            packed.scores.push(s.score);
        }
        self.pack_new_strings(packed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_table_interns_and_clears() {
        let mut t = StrTable::default();
        for round in 0..3 {
            t.clear();
            t.add_known(b"zen");
            t.add_known(b"art");
            t.add_known(b"zen");
            assert_eq!(t.known(), 3);
            assert_eq!(t.intern(b"zen"), 0, "round {round}");
            assert_eq!(t.intern(b"art"), 1);
            let ids: Vec<u32> = (0..100).map(|i| t.intern(format!("term{i}").as_bytes())).collect();
            assert_eq!(ids[0], 3);
            assert_eq!(t.intern(b"term42"), ids[42]);
            assert_eq!(t.get(ids[7]), b"term7");
        }
    }

    #[test]
    fn array_indexes() {
        assert_eq!(array_index(b"0"), Some(0));
        assert_eq!(array_index(b"2015"), Some(2015));
        assert_eq!(array_index(b"01"), None);
        assert_eq!(array_index(b"4294967295"), None);
        assert_eq!(array_index(b"abc"), None);
        assert_eq!(array_index(b""), None);
    }
}
