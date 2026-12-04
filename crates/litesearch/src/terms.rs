//! The term dictionary: maps each indexed term to its postings.
//!
//! Exact lookups (by far the most frequent operation: every indexed token and
//! every query term) go through a hash map. The radix tree holds the same
//! terms for what needs order or structure: iteration in MiniSearch order,
//! prefix search and fuzzy search. Term data lives in a slab indexed by term
//! ID, which both structures point to.
//!
//! Terms are CESU-8 byte strings (see [`crate::cesu`]): for text without
//! characters outside the Basic Multilingual Plane, the same bytes as UTF-8.

use rustc_hash::FxHashMap;

use crate::index::TermData;
use crate::radix::RadixTree;

/// The set of indexed terms and their postings.
#[derive(Default)]
pub struct TermIndex {
    tree: RadixTree<u32>,
    ids: FxHashMap<Box<[u8]>, u32>,
    data: Vec<TermData>,
    free: Vec<u32>,
}

impl TermIndex {
    /// Number of terms.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Whether there are no terms.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The radix tree of terms (values are internal term IDs).
    pub fn tree(&self) -> &RadixTree<u32> {
        &self.tree
    }

    /// The postings of a term (CESU-8, or UTF-8).
    #[inline]
    pub fn get(&self, term: &[u8]) -> Option<&TermData> {
        self.ids.get(&*crate::cesu::normalize(term)).map(|&id| &self.data[id as usize])
    }

    /// The postings of a term given as a string.
    pub fn get_str(&self, term: &str) -> Option<&TermData> {
        self.get(&crate::cesu::encode(term))
    }

    #[inline]
    pub(crate) fn get_mut(&mut self, term: &[u8]) -> Option<&mut TermData> {
        let id = *self.ids.get(term)?;
        Some(&mut self.data[id as usize])
    }

    fn alloc(&mut self, term: &[u8], data: TermData) -> u32 {
        let id = match self.free.pop() {
            Some(id) => {
                self.data[id as usize] = data;
                id
            }
            None => {
                self.data.push(data);
                (self.data.len() - 1) as u32
            }
        };
        self.tree.insert_raw(term, id);
        self.ids.insert(term.into(), id);
        id
    }

    /// The postings of a term, created empty if absent.
    #[inline]
    pub(crate) fn get_or_insert(&mut self, term: &[u8]) -> &mut TermData {
        let id = match self.ids.get(term) {
            Some(&id) => id,
            None => self.alloc(term, TermData::new()),
        };
        &mut self.data[id as usize]
    }

    /// Sets the postings of a term.
    pub(crate) fn insert(&mut self, term: &[u8], data: TermData) {
        match self.ids.get(term) {
            Some(&id) => self.data[id as usize] = data,
            None => {
                self.alloc(term, data);
            }
        }
    }

    /// Removes a term.
    pub(crate) fn remove(&mut self, term: &[u8]) {
        if let Some(id) = self.ids.remove(term) {
            self.tree.remove_under_raw(&[], term);
            self.data[id as usize] = TermData::new();
            self.free.push(id);
        }
    }

    /// Visits every term in MiniSearch iteration order.
    pub fn for_each<'a>(&'a self, mut f: impl FnMut(&[u8], &'a TermData)) {
        self.tree.for_each_prefix_raw(&[], |k, &id| f(k, &self.data[id as usize]));
    }

    /// Visits the terms starting with `prefix`, in MiniSearch order.
    pub fn for_each_prefix<'a>(&'a self, prefix: &[u8], mut f: impl FnMut(&[u8], &'a TermData)) {
        self.tree.for_each_prefix_raw(prefix, |k, &id| f(k, &self.data[id as usize]));
    }

    /// Visits the terms within `max_distance` edits (in UTF-16 code units) of
    /// `query`, with their distance, in MiniSearch order.
    pub fn fuzzy_for_each<'a>(&'a self, query: &[u16], max_distance: u32, mut f: impl FnMut(&[u8], &'a TermData, u32)) {
        self.tree.fuzzy_under_raw(&[], query, max_distance, |k, &id, d| f(k, &self.data[id as usize], d));
    }

    /// Calls `f` with the postings of every term, in no particular order.
    pub(crate) fn for_each_data_mut(&mut self, f: impl FnMut(&mut TermData)) {
        self.data.iter_mut().for_each(f);
    }

    /// All terms (CESU-8), in iteration order.
    pub fn keys(&self) -> Vec<Box<[u8]>> {
        let mut out = Vec::with_capacity(self.len());
        self.tree.for_each_prefix_raw(&[], |k, _| out.push(k.into()));
        out
    }
}
