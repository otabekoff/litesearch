//! A radix tree (compressed prefix tree) mapping string keys to values, with
//! exact, prefix and fuzzy lookup.
//!
//! This is a port of MiniSearch's `SearchableMap`, faithful to the details that
//! show in search results:
//!
//! - MiniSearch stores each node as a JavaScript `Map`, so entries are visited
//!   in insertion order (and iteration goes in reverse). That order decides how
//!   score ties are broken and the order of matched terms. Nodes here keep the
//!   same ordering rules, including the "append, then delete" behaviour of node
//!   splits and merges, and where the value sits among the children.
//! - JavaScript compares strings by UTF-16 code unit. Keys are stored in
//!   CESU-8 (see [`crate::cesu`]), so edges split, and edit distances count,
//!   exactly as in MiniSearch, emoji included.

use crate::cesu::{self, Units};

/// An entry position inside a node: the leaf (value) or the i-th child edge.
#[derive(Clone, Copy)]
enum Slot {
    Leaf,
    Edge(usize),
}

pub(crate) struct Edge<V> {
    /// First UTF-16 code unit of `key`.
    first: u16,
    /// CESU-8 bytes, never empty.
    key: Box<[u8]>,
    node: Node<V>,
}

pub(crate) struct Node<V> {
    leaf: Option<V>,
    /// Position of the leaf among the node's entries (only meaningful when
    /// `leaf` is set): the number of child edges inserted before it.
    leaf_pos: u32,
    edges: Vec<Edge<V>>,
}

impl<V> Node<V> {
    const fn new() -> Self {
        Node { leaf: None, leaf_pos: 0, edges: Vec::new() }
    }

    #[inline]
    fn size(&self) -> usize {
        self.edges.len() + self.leaf.is_some() as usize
    }

    #[inline]
    fn find(&self, unit: u16) -> Option<usize> {
        self.edges.iter().position(|e| e.first == unit)
    }

    #[inline]
    fn slot(&self, p: usize) -> Slot {
        if self.leaf.is_some() {
            let lp = self.leaf_pos as usize;
            if p == lp {
                Slot::Leaf
            } else if p > lp {
                Slot::Edge(p - 1)
            } else {
                Slot::Edge(p)
            }
        } else {
            Slot::Edge(p)
        }
    }

    #[inline]
    fn set_leaf(&mut self, value: V) -> Option<V> {
        if self.leaf.is_none() {
            self.leaf_pos = self.edges.len() as u32;
        }
        self.leaf.replace(value)
    }

    #[inline]
    fn remove_edge(&mut self, i: usize) -> Edge<V> {
        if self.leaf.is_some() && (i as u32) < self.leaf_pos {
            self.leaf_pos -= 1;
        }
        self.edges.remove(i)
    }

    #[inline]
    fn push_edge(&mut self, key: Box<[u8]>, node: Node<V>) {
        self.edges.push(Edge { first: cesu::unit_at(&key), key, node });
    }

    /// The child reached by following `rest` exactly along one edge.
    #[inline]
    fn child<'a>(&self, rest: &'a [u8]) -> Option<(usize, &'a [u8])> {
        let i = self.find(cesu::unit_at(rest))?;
        let tail = rest.strip_prefix(&*self.edges[i].key)?;
        Some((i, tail))
    }
}

/// A map from strings to values, stored as a radix tree.
pub struct RadixTree<V> {
    root: Node<V>,
    len: usize,
    /// An upper bound on the length of keys, in UTF-16 code units (it does
    /// not shrink on removal). Bounds edit distances in fuzzy search.
    max_key_units: usize,
}

impl<V> Default for RadixTree<V> {
    fn default() -> Self {
        Self::new()
    }
}

/// An event of [`RadixTree::visit_structure`].
pub enum StructureEvent<'a, V> {
    /// A value stored at the current node.
    Leaf(&'a V),
    /// Entering the child node reached through this edge key (CESU-8: an
    /// edge can hold half of a surrogate pair; see [`crate::cesu`]).
    Enter(&'a [u8]),
    /// Leaving the child node entered last.
    Exit,
}

impl<V> RadixTree<V> {
    /// Creates an empty tree.
    pub const fn new() -> Self {
        RadixTree { root: Node::new(), len: 0, max_key_units: 0 }
    }

    /// Number of keys in the tree.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the tree is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Removes every entry.
    pub fn clear(&mut self) {
        self.root = Node::new();
        self.len = 0;
        self.max_key_units = 0;
    }

    fn lookup(&self, key: &[u8]) -> Option<&Node<V>> {
        let mut node = &self.root;
        let mut rest = key;
        while !rest.is_empty() {
            let (i, tail) = node.child(rest)?;
            node = &node.edges[i].node;
            rest = tail;
        }
        Some(node)
    }

    fn lookup_mut(&mut self, key: &[u8]) -> Option<&mut Node<V>> {
        let mut node = &mut self.root;
        let mut rest = key;
        while !rest.is_empty() {
            let n = node;
            let (i, tail) = n.child(rest)?;
            node = &mut n.edges[i].node;
            rest = tail;
        }
        Some(node)
    }

    /// Returns the value stored at `key`.
    pub fn get(&self, key: &str) -> Option<&V> {
        self.get_raw(&cesu::encode(key))
    }

    /// Returns the value stored at a CESU-8 key (see [`crate::cesu`]; UTF-8
    /// is accepted too, as for every `_raw` method).
    pub fn get_raw(&self, key: &[u8]) -> Option<&V> {
        self.lookup(&cesu::normalize(key))?.leaf.as_ref()
    }

    /// Returns a mutable reference to the value stored at `key`.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.lookup_mut(&cesu::encode(key))?.leaf.as_mut()
    }

    /// Whether `key` is in the tree.
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Finds the node for `key`, creating the path (and splitting edges) as
    /// needed. Port of MiniSearch's `createPath`.
    fn create_path<'n>(root: &'n mut Node<V>, key: &[u8]) -> &'n mut Node<V> {
        let mut node = root;
        let mut pos = 0;
        while pos < key.len() {
            let rest = &key[pos..];
            let n = node;
            match n.find(cesu::unit_at(rest)) {
                Some(i) => {
                    let offset = cesu::common_prefix(rest, &n.edges[i].key);
                    if offset == n.edges[i].key.len() {
                        node = &mut n.edges[i].node;
                    } else {
                        // Partial match: insert an intermediate node holding
                        // both the existing subtree and (later) the new key.
                        // JavaScript appends the new key and then deletes the
                        // old one, which moves it to the end of the node.
                        let old = n.remove_edge(i);
                        let mut intermediate = Node::new();
                        intermediate.push_edge(old.key[offset..].into(), old.node);
                        n.push_edge(rest[..offset].into(), intermediate);
                        node = &mut n.edges.last_mut().unwrap().node;
                    }
                    pos += offset;
                }
                None => {
                    n.push_edge(rest.into(), Node::new());
                    return &mut n.edges.last_mut().unwrap().node;
                }
            }
        }
        node
    }

    /// Inserts `value` at `key`, returning the previous value.
    pub fn insert(&mut self, key: &str, value: V) -> Option<V> {
        self.insert_raw(&cesu::encode(key), value)
    }

    /// Inserts `value` at a CESU-8 key, returning the previous value.
    pub fn insert_raw(&mut self, key: &[u8], value: V) -> Option<V> {
        let key = cesu::normalize(key);
        let old = Self::create_path(&mut self.root, &key).set_leaf(value);
        if old.is_none() {
            self.len += 1;
            self.max_key_units = self.max_key_units.max(cesu::unit_count(&key));
        }
        old
    }

    /// Returns the value at `key`, inserting `init()` first if absent.
    pub fn get_or_insert_with(&mut self, key: &str, init: impl FnOnce() -> V) -> &mut V {
        let key = cesu::encode(key);
        let units = cesu::unit_count(&key);
        let node = Self::create_path(&mut self.root, &key);
        if node.leaf.is_none() {
            node.set_leaf(init());
            self.len += 1;
            self.max_key_units = self.max_key_units.max(units);
        }
        node.leaf.as_mut().unwrap()
    }

    /// Edge indices from the root to the node for `key`, if that node exists.
    fn track_down(&self, key: &[u8]) -> Option<Vec<usize>> {
        let mut path = Vec::new();
        let mut node = &self.root;
        let mut rest = key;
        while !rest.is_empty() {
            let (i, tail) = node.child(rest)?;
            path.push(i);
            node = &node.edges[i].node;
            rest = tail;
        }
        Some(path)
    }

    fn node_at_mut(&mut self, path: &[usize]) -> &mut Node<V> {
        let mut node = &mut self.root;
        for &i in path {
            node = &mut node.edges[i].node;
        }
        node
    }

    /// Removes `key`, returning its value. Port of MiniSearch's `remove`,
    /// including how emptied nodes are cleaned up and single children merged.
    pub fn remove(&mut self, key: &str) -> Option<V> {
        self.remove_below(0, &cesu::encode(key))
    }

    /// Removes `key` without merging or deleting nodes at depth `floor` or
    /// above (the root of a view, like removing from a MiniSearch `atPrefix`
    /// view).
    fn remove_below(&mut self, floor: usize, key: &[u8]) -> Option<V> {
        let path = self.track_down(key)?;
        let node = self.node_at_mut(&path);
        let old = node.leaf.take();
        let size = node.size();
        if old.is_some() {
            self.len -= 1;
        }
        if size == 0 {
            self.cleanup(floor, &path);
        } else if size == 1 {
            self.merge(floor, &path);
        }
        old
    }

    fn cleanup(&mut self, floor: usize, path: &[usize]) {
        if path.len() <= floor {
            return;
        }
        let (&last, parent_path) = path.split_last().unwrap();
        let node = self.node_at_mut(parent_path);
        node.remove_edge(last);
        if node.size() == 0 {
            self.cleanup(floor, parent_path);
        } else if node.size() == 1 && node.leaf.is_none() {
            self.merge(floor, parent_path);
        }
    }

    /// Replaces the node at `path` (which has exactly one child edge and no
    /// leaf) by that child, concatenating the edge keys.
    fn merge(&mut self, floor: usize, path: &[usize]) {
        if path.len() <= floor {
            return;
        }
        let (&last, parent_path) = path.split_last().unwrap();
        let parent = self.node_at_mut(parent_path);
        let edge = parent.remove_edge(last);
        let mut node = edge.node;
        let child = node.edges.pop().expect("merged node has one child");
        let mut key = Vec::with_capacity(edge.key.len() + child.key.len());
        key.extend_from_slice(&edge.key);
        key.extend_from_slice(&child.key);
        parent.push_edge(key.into(), child.node);
    }

    /// Visits every entry in MiniSearch iteration order.
    pub fn for_each<'a>(&'a self, mut f: impl FnMut(&str, &'a V)) {
        let mut key = Vec::new();
        visit(&self.root, &mut key, &mut f);
    }

    /// Collects every key in iteration order.
    pub fn keys(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.len);
        self.for_each(|k, _| out.push(k.to_owned()));
        out
    }

    /// Walks the tree structure depth-first, visiting each node's entries in
    /// insertion order (for debugging and structural comparisons).
    pub fn visit_structure<'a>(&'a self, mut f: impl FnMut(StructureEvent<'a, V>)) {
        fn walk<'a, V>(node: &'a Node<V>, f: &mut impl FnMut(StructureEvent<'a, V>)) {
            for p in 0..node.size() {
                match node.slot(p) {
                    Slot::Leaf => f(StructureEvent::Leaf(node.leaf.as_ref().unwrap())),
                    Slot::Edge(i) => {
                        let e = &node.edges[i];
                        f(StructureEvent::Enter(&e.key));
                        walk(&e.node, f);
                        f(StructureEvent::Exit);
                    }
                }
            }
        }
        walk(&self.root, &mut f);
    }

    /// The subtree holding all keys that start with `prefix`, as MiniSearch's
    /// `atPrefix` finds it: the node at `prefix`, or the child whose edge
    /// extends past it. Returns that node, the part of its edge beyond
    /// `prefix` (CESU-8), and its depth.
    fn view_root<'a>(&'a self, prefix: &[u8]) -> Option<(&'a Node<V>, &'a [u8], usize)> {
        let mut node = &self.root;
        let mut rest = prefix;
        let mut depth = 0;
        loop {
            if rest.is_empty() {
                return Some((node, &[], depth));
            }
            let e = &node.edges[node.find(cesu::unit_at(rest))?];
            depth += 1;
            if let Some(tail) = rest.strip_prefix(&*e.key) {
                node = &e.node;
                rest = tail;
            } else if e.key.starts_with(rest) {
                return Some((&e.node, &e.key[rest.len()..], depth));
            } else {
                return None;
            }
        }
    }

    /// Visits every entry whose key starts with `prefix`, in iteration order.
    pub fn for_each_prefix<'a>(&'a self, prefix: &str, mut f: impl FnMut(&str, &'a V)) {
        self.for_each_prefix_raw(&cesu::encode(prefix), |k, v| f(&cesu::decode(k), v));
    }

    /// Like [`RadixTree::for_each_prefix`], with CESU-8 keys.
    pub fn for_each_prefix_raw<'a>(&'a self, prefix: &[u8], mut f: impl FnMut(&[u8], &'a V)) {
        let prefix = &*cesu::normalize(prefix);
        if let Some((node, extra, _)) = self.view_root(prefix) {
            let mut key = Vec::with_capacity(prefix.len() + extra.len() + 16);
            key.extend_from_slice(prefix);
            key.extend_from_slice(extra);
            visit_raw(node, &mut key, &mut f);
        }
    }

    /// Collects the entries whose key starts with `prefix`.
    pub fn prefix_entries(&self, prefix: &str) -> Vec<(String, &V)> {
        let mut out = Vec::new();
        self.for_each_prefix(prefix, |k, v| out.push((k.to_owned(), v)));
        out
    }

    /// Number of entries whose key starts with `prefix` (CESU-8).
    pub fn prefix_len_raw(&self, prefix: &[u8]) -> usize {
        let mut n = 0;
        self.for_each_prefix_raw(prefix, |_, _| n += 1);
        n
    }

    /// Returns every key within `max_distance` (Levenshtein, in UTF-16 code
    /// units) of `query`, with its value and distance, in MiniSearch order.
    pub fn fuzzy_get(&self, query: &str, max_distance: u32) -> Vec<(String, &V, u32)> {
        let mut out = Vec::new();
        self.fuzzy_for_each(query, max_distance, |k, v, d| out.push((k.to_owned(), v, d)));
        out
    }

    /// Calls `f(key, value, distance)` for every key within `max_distance`
    /// (Levenshtein, in UTF-16 code units) of `query`, in MiniSearch order.
    pub fn fuzzy_for_each<'a>(&'a self, query: &str, max_distance: u32, f: impl FnMut(&str, &'a V, u32)) {
        self.fuzzy_under("", query, max_distance, f);
    }

    /// Fuzzy search within the view at `prefix` (MiniSearch's
    /// `atPrefix(prefix).fuzzyGet(query, maxDistance)`): matches keys relative
    /// to the view, and reports them relative to it.
    pub fn fuzzy_under<'a>(
        &'a self,
        prefix: &str,
        query: &str,
        max_distance: u32,
        mut f: impl FnMut(&str, &'a V, u32),
    ) {
        let q: Vec<u16> = query.encode_utf16().collect();
        self.fuzzy_under_raw(&cesu::encode(prefix), &q, max_distance, |k, v, d| f(&cesu::decode(k), v, d));
    }

    /// Like [`RadixTree::fuzzy_under`], with a CESU-8 prefix, a UTF-16 query
    /// and CESU-8 keys.
    pub fn fuzzy_under_raw<'a>(
        &'a self,
        prefix: &[u8],
        q: &[u16],
        max_distance: u32,
        mut f: impl FnMut(&[u8], &'a V, u32),
    ) {
        let Some((node, extra, _)) = self.view_root(&cesu::normalize(prefix)) else { return };
        let n = q.len() + 1;
        // No edit distance can exceed the query's length plus the longest
        // key's: a larger maximum changes nothing, but would size the matrix.
        // Cells are u16, which caps the maximum (only reached by keys and
        // queries tens of thousands of code units long).
        let bound = (n - 1).saturating_add(self.max_key_units).min(u16::MAX as usize - 1);
        let max_d = (max_distance as usize).min(bound);
        let m = n + max_d;
        let Some(cells) = m.checked_mul(n) else { return };
        let mut matrix: Vec<u16> = Vec::new();
        if matrix.try_reserve_exact(cells).is_err() {
            return; // far beyond any real query: no fuzzy matches
        }
        matrix.resize(cells, (max_d + 1) as u16);
        for (j, cell) in matrix.iter_mut().take(n).enumerate() {
            *cell = j.min(u16::MAX as usize) as u16;
        }
        for i in 1..m {
            matrix[i * n] = i.min(u16::MAX as usize) as u16;
        }
        let mut fz = Fuzzy { query: q, max_d, n, m, matrix, key: Vec::new() };
        if extra.is_empty() {
            fz.recurse(node, 1, &mut f);
        } else {
            // The view's root holds a single edge: the rest of the edge that
            // extends past the prefix.
            fz.edge(extra, node, 1, &mut f);
        }
    }

    /// Removes `key` from the view at `prefix` (MiniSearch's
    /// `atPrefix(prefix).delete(key)`): nodes above the view are untouched.
    pub fn remove_under(&mut self, prefix: &str, key: &str) -> Option<V> {
        self.remove_under_raw(&cesu::encode(prefix), &cesu::encode(key))
    }

    /// Like [`RadixTree::remove_under`], with CESU-8 keys.
    pub fn remove_under_raw(&mut self, prefix: &[u8], key: &[u8]) -> Option<V> {
        let (prefix, key) = (&*cesu::normalize(prefix), &*cesu::normalize(key));
        // The view's root: the node at the prefix, or (when the prefix ends
        // inside an edge) that edge's node.
        let (_, _, floor) = self.view_root(prefix)?;
        let mut full = prefix.to_vec();
        full.extend_from_slice(key);
        self.remove_below(floor, &full)
    }
}

fn visit<'a, V>(node: &'a Node<V>, key: &mut Vec<u8>, f: &mut impl FnMut(&str, &'a V)) {
    visit_raw(node, key, &mut |k, v| f(&cesu::decode(k), v));
}

fn visit_raw<'a, V>(node: &'a Node<V>, key: &mut Vec<u8>, f: &mut impl FnMut(&[u8], &'a V)) {
    for p in (0..node.size()).rev() {
        match node.slot(p) {
            Slot::Leaf => f(key, node.leaf.as_ref().unwrap()),
            Slot::Edge(i) => {
                let e = &node.edges[i];
                let len = key.len();
                key.extend_from_slice(&e.key);
                visit_raw(&e.node, key, f);
                key.truncate(len);
            }
        }
    }
}

/// Levenshtein-automaton search over the tree. Modified version of
/// http://stevehanov.ca/blog/?id=114, ported from MiniSearch: one matrix row
/// per UTF-16 code unit of the current tree path, shared across the traversal.
struct Fuzzy<'q> {
    query: &'q [u16],
    max_d: usize,
    n: usize,
    m: usize,
    /// `m × n` cells; distances saturate at `u16::MAX` (above `max_d`).
    matrix: Vec<u16>,
    key: Vec<u8>,
}

impl Fuzzy<'_> {
    fn recurse<'a, V>(&mut self, node: &'a Node<V>, m: usize, f: &mut impl FnMut(&[u8], &'a V, u32)) {
        for p in 0..node.size() {
            match node.slot(p) {
                Slot::Leaf => {
                    let distance = self.matrix[m * self.n - 1] as u32;
                    if distance <= self.max_d as u32 {
                        f(&self.key, node.leaf.as_ref().unwrap(), distance);
                    }
                }
                Slot::Edge(i) => {
                    let e = &node.edges[i];
                    self.edge(&e.key, &e.node, m, f);
                }
            }
        }
    }

    /// Extends the matrix with the code units of an edge key, and recurses
    /// into its node unless the distance can no longer be within bounds.
    fn edge<'a, V>(&mut self, key: &[u8], node: &'a Node<V>, m: usize, f: &mut impl FnMut(&[u8], &'a V, u32)) {
        let n = self.n;
        let max_d = self.max_d as u16;
        let matrix = self.matrix.as_mut_ptr();
        let query = self.query;
        let mut i = m;
        for unit in Units::new(key) {
            // Rows past the matrix can never match.
            if i >= self.m {
                return;
            }
            let this_row = n * i;
            let prev_row = this_row - n;
            let jmin = i.saturating_sub(self.max_d + 1);
            let jmax = (n - 1).min(i + self.max_d);
            debug_assert!(this_row + jmax < self.matrix.len() && jmax <= query.len());
            // SAFETY: i < m and j < jmax <= n - 1, so every index below is
            // under (i + 1) * n <= m * n == matrix.len(), and j < query.len().
            let mut min_distance = unsafe { *matrix.add(this_row) };
            for j in jmin..jmax {
                unsafe {
                    let different = (unit != *query.get_unchecked(j)) as u16;
                    let rpl = (*matrix.add(prev_row + j)).saturating_add(different);
                    let del = (*matrix.add(prev_row + j + 1)).saturating_add(1);
                    let ins = (*matrix.add(this_row + j)).saturating_add(1);
                    let dist = rpl.min(del).min(ins);
                    *matrix.add(this_row + j + 1) = dist;
                    if dist < min_distance {
                        min_distance = dist;
                    }
                }
            }
            // The distance can only grow from here: prune.
            if min_distance > max_d {
                return;
            }
            i += 1;
        }
        let len = self.key.len();
        self.key.extend_from_slice(key);
        self.recurse(node, i, f);
        self.key.truncate(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(keys: &[&str]) -> RadixTree<usize> {
        let mut t = RadixTree::new();
        for (i, k) in keys.iter().enumerate() {
            t.insert(k, i);
        }
        t
    }

    fn shape(t: &RadixTree<usize>) -> String {
        let mut out = String::new();
        t.visit_structure(|e| match e {
            StructureEvent::Leaf(v) => out.push_str(&format!("={v}")),
            StructureEvent::Enter(k) => out.push_str(&format!("{}(", cesu::decode(k))),
            StructureEvent::Exit => out.push(')'),
        });
        out
    }

    #[test]
    fn insert_get_remove() {
        let mut t = tree(&["summer", "summit", "sum", "sun", "winter"]);
        assert_eq!(t.len(), 5);
        assert_eq!(t.get("summit"), Some(&1));
        assert_eq!(t.get("su"), None);
        assert_eq!(t.remove("summit"), Some(1));
        assert_eq!(t.get("summit"), None);
        assert_eq!(t.get("summer"), Some(&0));
        assert_eq!(t.len(), 4);
        assert_eq!(t.remove("nope"), None);
        for k in ["summer", "sum", "sun", "winter"] {
            t.remove(k);
        }
        assert!(t.is_empty());
        assert_eq!(t.root.size(), 0);
    }

    #[test]
    fn iteration_order_matches_minisearch() {
        // Reverse insertion order at each node; "cat" then "cats" puts the
        // child after the leaf, so "cats" comes first.
        assert_eq!(tree(&["cat", "cats"]).keys(), vec!["cats", "cat"]);
        assert_eq!(tree(&["cats", "cat"]).keys(), vec!["cat", "cats"]);
        assert_eq!(tree(&["a", "b", "c"]).keys(), vec!["c", "b", "a"]);
    }

    #[test]
    fn removal_restores_structure() {
        let mut t = tree(&["hello"]);
        let before = shape(&t);
        t.insert("help", 1);
        assert_eq!(shape(&t), "hel(lo(=0)p(=1))");
        t.remove("help");
        assert_eq!(shape(&t), before);
        assert_eq!(before, "hello(=0)");
    }

    #[test]
    fn splits_surrogate_pairs_like_javascript() {
        // 😀 and 😁 share their high surrogate: JavaScript splits the pair.
        let t = tree(&["😀", "😁"]);
        assert_eq!(t.root.edges.len(), 1);
        assert_eq!(t.get("😀"), Some(&0));
        assert_eq!(t.get("😁"), Some(&1));
        assert_eq!(t.keys(), vec!["😁", "😀"]);
        // Edit distances count UTF-16 code units: 😀 → 😁 is one substitution.
        let f: Vec<_> = t.fuzzy_get("😀", 1).into_iter().map(|(k, _, d)| (k, d)).collect();
        assert_eq!(f, vec![("😀".to_owned(), 0), ("😁".to_owned(), 1)]);
        assert_eq!(t.fuzzy_get("a😀", 1).len(), 1);
    }

    #[test]
    fn prefix_and_fuzzy() {
        let t = tree(&["summer", "summit", "sum", "sun", "winter", "acqua", "aqua", "acquire"]);
        let mut p: Vec<_> = t.prefix_entries("summ").into_iter().map(|(k, _)| k).collect();
        p.sort();
        assert_eq!(p, vec!["summer", "summit"]);
        assert_eq!(t.prefix_entries("summe").len(), 1);
        assert!(t.prefix_entries("x").is_empty());
        let f: Vec<_> = t.fuzzy_get("acqua", 1).into_iter().map(|(k, _, d)| (k, d)).collect();
        assert!(f.contains(&("acqua".into(), 0)));
        assert!(f.contains(&("aqua".into(), 1)));
        assert_eq!(f.len(), 2);
    }

    #[test]
    fn huge_fuzzy_distances_are_bounded() {
        let t = tree(&["summer", "summit", "a"]);
        // Every key is within these distances; the matrix must stay small.
        assert_eq!(t.fuzzy_get("sum", u32::MAX).len(), 3);
        assert_eq!(t.fuzzy_get("", 1_000_000_000).len(), 3);
        assert_eq!(RadixTree::<u32>::new().fuzzy_get("abc", u32::MAX).len(), 0);
    }

    #[test]
    fn views_are_relative_like_minisearch() {
        let mut t = tree(&["summer", "summit", "sum", "sun"]);
        let mut rel = Vec::new();
        t.fuzzy_under("sum", "mer", 0, |k, v, d| rel.push((k.to_owned(), *v, d)));
        assert_eq!(rel, vec![("mer".to_owned(), 0, 0)]);
        assert_eq!(t.remove_under("sum", "mer"), Some(0));
        assert_eq!(t.get("summer"), None);
        assert_eq!(t.get("summit"), Some(&1));
    }
}
