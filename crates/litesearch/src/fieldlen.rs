//! Per-document field lengths, stored by column (one array per field).
//!
//! Scoring reads the length of one field for many documents in a row; a
//! column keeps those reads contiguous, and avoids a heap allocation per
//! document. Each document also remembers the length of its entry (MiniSearch
//! stores a JavaScript array per document, so this round-trips exactly).

use crate::index::LEN_HOLE;

/// Marks a document without an entry.
const NO_ENTRY: u32 = u32::MAX;

#[derive(Default, Clone)]
pub struct FieldLengths {
    /// `columns[field][doc]`: a length, `LEN_HOLE` or `LEN_NULL`.
    columns: Vec<Vec<u32>>,
    /// `arity[doc]`: length of the document's entry, or `NO_ENTRY`.
    arity: Vec<u32>,
}

impl FieldLengths {
    /// Sets the length of a field of a document, creating its entry.
    pub fn set(&mut self, doc: u32, field: u32, length: u32) {
        let (d, f) = (doc as usize, field as usize);
        if f >= self.columns.len() {
            self.columns.resize_with(f + 1, Vec::new);
        }
        let column = &mut self.columns[f];
        if d >= column.len() {
            column.resize(d + 1, LEN_HOLE);
        }
        column[d] = length;
        if d >= self.arity.len() {
            self.arity.resize(d + 1, NO_ENTRY);
        }
        let arity = &mut self.arity[d];
        if *arity == NO_ENTRY || *arity <= field {
            *arity = field + 1;
        }
    }

    /// The length of a field (`LEN_HOLE` when unset).
    #[inline]
    pub fn get(&self, doc: u32, field: u32) -> u32 {
        self.columns.get(field as usize).and_then(|c| c.get(doc as usize)).copied().unwrap_or(LEN_HOLE)
    }

    /// Removes a document's entry, returning its values.
    pub fn take(&mut self, doc: u32) -> Option<Vec<u32>> {
        let arity = *self.arity.get(doc as usize)?;
        if arity == NO_ENTRY {
            return None;
        }
        let values = (0..arity).map(|f| self.get(doc, f)).collect();
        for f in 0..arity as usize {
            if let Some(v) = self.columns.get_mut(f).and_then(|c| c.get_mut(doc as usize)) {
                *v = LEN_HOLE;
            }
        }
        self.arity[doc as usize] = NO_ENTRY;
        Some(values)
    }

    /// Sets a document's whole entry (when loading).
    pub fn insert_entry(&mut self, doc: u32, values: &[u32]) {
        self.take(doc);
        for (f, &v) in values.iter().enumerate() {
            // Columns hold LEN_HOLE by default: only store actual values.
            if v != LEN_HOLE {
                self.set(doc, f as u32, v);
            }
        }
        let d = doc as usize;
        if d >= self.arity.len() {
            self.arity.resize(d + 1, NO_ENTRY);
        }
        self.arity[d] = values.len() as u32;
    }

    /// Like [`FieldLengths::insert_entry`], but fails instead of aborting when
    /// the memory needed (dense in the document ID) cannot be allocated.
    pub fn try_insert_entry(&mut self, doc: u32, values: &[u32]) -> Result<(), ()> {
        let d = doc as usize + 1;
        self.arity.try_reserve(d.saturating_sub(self.arity.len())).map_err(|_| ())?;
        if self.columns.len() < values.len() {
            self.columns.try_reserve(values.len() - self.columns.len()).map_err(|_| ())?;
            self.columns.resize_with(values.len(), Vec::new);
        }
        for (f, &v) in values.iter().enumerate() {
            if v != LEN_HOLE {
                let column = &mut self.columns[f];
                column.try_reserve(d.saturating_sub(column.len())).map_err(|_| ())?;
            }
        }
        self.insert_entry(doc, values);
        Ok(())
    }

    /// Calls `f(doc, values)` for each entry, in ascending document order.
    pub fn for_each_entry(&self, mut f: impl FnMut(u32, &[u32])) {
        let mut values = Vec::new();
        for (doc, &arity) in self.arity.iter().enumerate() {
            if arity == NO_ENTRY {
                continue;
            }
            values.clear();
            values.extend((0..arity).map(|field| self.get(doc as u32, field)));
            f(doc as u32, &values);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::LEN_NULL;

    #[test]
    fn entries_round_trip() {
        let mut fl = FieldLengths::default();
        fl.set(0, 0, 3);
        fl.set(0, 2, 5);
        fl.set(2, 1, 7);
        let mut seen = Vec::new();
        fl.for_each_entry(|d, v| seen.push((d, v.to_vec())));
        assert_eq!(seen, vec![(0, vec![3, LEN_HOLE, 5]), (2, vec![LEN_HOLE, 7])]);
        assert_eq!(fl.take(0), Some(vec![3, LEN_HOLE, 5]));
        assert_eq!(fl.take(0), None);
        assert_eq!(fl.get(0, 0), LEN_HOLE);
        fl.insert_entry(5, &[LEN_NULL, 4]);
        assert_eq!(fl.get(5, 1), 4);
        assert_eq!(fl.take(5), Some(vec![LEN_NULL, 4]));
    }
}
