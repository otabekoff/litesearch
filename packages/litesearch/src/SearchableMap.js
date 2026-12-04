// SearchableMap: a radix tree of JavaScript values with exact, prefix and fuzzy
// lookup, backed by LiteSearch's Rust radix tree. Same API as MiniSearch's
// `minisearch/SearchableMap`.

import { ensureWasm, WasmTree } from './wasm.js'

const checkKey = (key) => {
  if (typeof key !== 'string') { throw new Error('key must be a string') }
}

/**
 * A string's UTF-16 code units: keys cross into WebAssembly this way, so even
 * strings with lone surrogates are stored exactly.
 */
const units = (s) => {
  const out = new Uint16Array(s.length)
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i)
  return out
}

function * pairs (flat) {
  for (let i = 0; i < flat.length; i += 2) yield [flat[i], flat[i + 1]]
}

function importTree (wasmTree, node, key) {
  for (const [k, child] of node) {
    if (k === '') wasmTree.set(units(key), child)
    else importTree(wasmTree, child, key + k)
  }
}

function exportTree (wasmTree) {
  const tokens = wasmTree.structure()
  const root = new Map()
  const stack = [root]
  for (let i = 0; i < tokens.length; i++) {
    const node = stack[stack.length - 1]
    if (tokens[i] === 0) {
      node.set('', tokens[++i])
    } else if (tokens[i] === 1) {
      const child = new Map()
      node.set(tokens[++i], child)
      stack.push(child)
    } else {
      stack.pop()
    }
  }
  return root
}

/**
 * A map from string keys to values, stored as a radix tree, supporting exact,
 * prefix and fuzzy lookups.
 *
 * Views returned by {@link SearchableMap#atPrefix} share the underlying tree.
 * As in MiniSearch, they list entries with their full keys, but take keys
 * relative to their prefix in `get`, `has`, `set`, `delete`, `update`,
 * `fetch` and `fuzzyGet`.
 */
export default class SearchableMap {
  /**
   * The constructor is normally called without arguments, creating an empty
   * map.
   *
   * @param {WasmTree|Map} [tree] internal: tree to share (used by atPrefix),
   *   or a MiniSearch-style radix tree of nested `Map`s to import
   * @param {string} [prefix] internal: prefix of the view
   */
  constructor (tree, prefix = '') {
    ensureWasm()
    const wasmTree = tree instanceof WasmTree ? tree : new WasmTree()
    Object.defineProperty(this, '_wasmTree', { value: wasmTree })
    // The tree structure as nested `Map`s, in MiniSearch's `RadixTree` format
    // (an empty-string key holds a node's value). Built on demand: for
    // debugging and structural comparisons.
    Object.defineProperty(this, '_tree', { get: () => exportTree(wasmTree), enumerable: true })
    if (tree instanceof Map) importTree(wasmTree, tree, prefix)
    this._prefix = prefix
  }

  /** A view of the entries whose key starts with `prefix`. */
  atPrefix (prefix) {
    if (!prefix.startsWith(this._prefix)) { throw new Error('Mismatched prefix') }
    return new SearchableMap(this._wasmTree, prefix)
  }

  /** Removes every entry (of a view: every entry under its prefix). */
  clear () {
    if (this._prefix === '') {
      this._wasmTree.clear()
    } else {
      for (const key of [...this.keys()]) this._wasmTree.delete(units(this._prefix), units(key.slice(this._prefix.length)))
    }
  }

  /** Removes the entry at `key`. */
  delete (key) {
    this._wasmTree.delete(units(this._prefix), units(key))
  }

  /** Iterator of `[key, value]` entries. */
  entries () {
    return pairs(this._wasmTree.entries(units(this._prefix)))
  }

  /** Calls `fn(key, value, map)` for each entry. */
  forEach (fn) {
    for (const [key, value] of this) {
      fn(key, value, this)
    }
  }

  /**
   * Entries within `maxEditDistance` (Levenshtein) of `key`, as a `Map` of
   * key → `[value, distance]`.
   */
  fuzzyGet (key, maxEditDistance) {
    const results = new Map()
    if (key === undefined) return results
    const flat = this._wasmTree.fuzzyGet(units(this._prefix), units(key), maxEditDistance)
    for (let i = 0; i < flat.length; i += 3) {
      results.set(flat[i], [flat[i + 1], flat[i + 2]])
    }
    return results
  }

  /** The value at `key`, or `undefined`. */
  get (key) {
    return this._wasmTree.get(units(this._prefix + key))
  }

  /** Whether `key` is in the map. */
  has (key) {
    return this._wasmTree.has(units(this._prefix + key))
  }

  /** Iterator of keys. */
  * keys () {
    const flat = this._wasmTree.entries(units(this._prefix))
    for (let i = 0; i < flat.length; i += 2) yield flat[i]
  }

  /** Sets `value` at `key`. */
  set (key, value) {
    checkKey(key)
    this._wasmTree.set(units(this._prefix + key), value)
    return this
  }

  /** Number of entries. */
  get size () {
    return this._prefix === '' ? this._wasmTree.size() : this._wasmTree.prefixSize(units(this._prefix))
  }

  /** Sets the value at `key` to `fn(currentValue)`. */
  update (key, fn) {
    checkKey(key)
    const full = units(this._prefix + key)
    this._wasmTree.set(full, fn(this._wasmTree.get(full)))
    return this
  }

  /** The value at `key`, first setting it to `initial()` if absent. */
  fetch (key, initial) {
    checkKey(key)
    const full = units(this._prefix + key)
    let value = this._wasmTree.get(full)
    if (value === undefined) {
      value = initial()
      this._wasmTree.set(full, value)
    }
    return value
  }

  /** Iterator of values. */
  * values () {
    const flat = this._wasmTree.entries(units(this._prefix))
    for (let i = 1; i < flat.length; i += 2) yield flat[i]
  }

  [Symbol.iterator] () {
    return this.entries()
  }

  /** Creates a map from an iterable of `[key, value]` entries. */
  static from (entries) {
    const tree = new SearchableMap()
    for (const [key, value] of entries) {
      tree.set(key, value)
    }
    return tree
  }

  /** Creates a map from an object's own enumerable properties. */
  static fromObject (object) {
    return SearchableMap.from(Object.entries(object))
  }
}
