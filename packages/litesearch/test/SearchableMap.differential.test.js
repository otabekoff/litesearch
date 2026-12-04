// Differential tests: LiteSearch's SearchableMap must behave exactly like
// MiniSearch's, including iteration order, the internal tree shape, views and
// UTF-16 semantics (emoji split across nodes, edit distances in code units).

import MiniSearchMap from 'minisearch/SearchableMap'
import SearchableMap from '../src/SearchableMap.js'

const rng = (seed) => () => {
  seed |= 0; seed = seed + 0x6D2B79F5 | 0
  let t = Math.imul(seed ^ seed >>> 15, 1 | seed)
  t = t + Math.imul(t ^ t >>> 7, 61 | t) ^ t
  return ((t ^ t >>> 14) >>> 0) / 4294967296
}

// Pieces that share prefixes, including emoji sharing a high surrogate.
const PIECES = ['a', 'b', 'ab', 'su', 'm', 'mer', 'é', 'ü', '日', '本', '😀', '😁', '😂', '𝔘', '𠀀', 'x', '']
const pick = (r, list) => list[Math.floor(r() * list.length)]
const key = (r) => Array.from({ length: 1 + Math.floor(r() * 4) }, () => pick(r, PIECES)).join('')

const same = (a, b) => expect(a).toEqual(b)
const fuzzyEntries = (m, k, d) => Array.from(m.fuzzyGet(k, d))

describe('differential: SearchableMap vs MiniSearch', () => {
  for (let seed = 1; seed <= Number(process.env.SEEDS || 40); seed++) {
    it(`behaves identically (seed ${seed})`, () => {
      const r = rng(seed)
      const ours = new SearchableMap()
      const theirs = new MiniSearchMap()
      const keys = Array.from({ length: 5 + Math.floor(r() * 60) }, () => key(r))

      keys.forEach((k, i) => { ours.set(k, i); theirs.set(k, i) })
      same(ours.size, theirs.size)
      // Same entries in the same order, and the very same tree structure.
      same(Array.from(ours.entries()), Array.from(theirs.entries()))
      same(ours._tree, theirs._tree)

      for (let q = 0; q < 20; q++) {
        const k = key(r)
        same(ours.get(k), theirs.get(k))
        same(ours.has(k), theirs.has(k))
        const d = Math.floor(r() * 3)
        same(fuzzyEntries(ours, k, d), fuzzyEntries(theirs, k, d))

        // Views: listing, size, and relative get/has/fuzzyGet.
        const prefix = key(r).slice(0, 1 + Math.floor(r() * 3))
        const ov = ours.atPrefix(prefix)
        const tv = theirs.atPrefix(prefix)
        same(Array.from(ov.keys()), Array.from(tv.keys()))
        same(ov.size, tv.size)
        const rel = key(r)
        same(ov.get(rel), tv.get(rel))
        same(ov.has(rel), tv.has(rel))
        same(fuzzyEntries(ov, rel, 1), fuzzyEntries(tv, rel, 1))
      }

      // Deleting (through the map and through views) keeps them in step.
      for (const k of keys) {
        if (r() < 0.3) {
          ours.delete(k); theirs.delete(k)
        } else if (r() < 0.2 && k.length > 1) {
          const p = k.slice(0, 1)
          // Only delete through views that sit on a node: MiniSearch's views
          // that start mid-edge are detached copies.
          if (Array.from(theirs.atPrefix(p).keys()).length > 0 && theirs.atPrefix(p)._tree === findNode(theirs._tree, p)) {
            ours.atPrefix(p).delete(k.slice(1)); theirs.atPrefix(p).delete(k.slice(1))
          }
        }
      }
      let theirEntries
      try {
        theirEntries = Array.from(theirs.entries())
      } catch {
        // Deleting through a view can corrupt MiniSearch's own tree (its
        // iterator then throws). LiteSearch must stay consistent instead.
        for (const [k, v] of ours.entries()) same(ours.get(k), v)
        same(Array.from(ours.entries()).length, ours.size)
        return
      }
      same(Array.from(ours.entries()), theirEntries)
      same(ours._tree, theirs._tree)
      // Not theirs.size: MiniSearch caches it, and deleting through a view
      // leaves the cache stale.
      same(ours.size, theirEntries.length)
    })
  }
})

/** The node at exactly `path` in a MiniSearch tree, if there is one. */
function findNode (tree, path) {
  if (path === '') return tree
  for (const [k, child] of tree) {
    if (k !== '' && path.startsWith(k)) return findNode(child, path.slice(k.length))
  }
  return undefined
}
