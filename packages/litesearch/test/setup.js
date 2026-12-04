// The test suites are ported from MiniSearch's Jest suites.
import { expect, vi } from 'vitest'
import LiteSearch from '../src/index.js'
import { WasmIndex } from '../src/wasm.js'

// They use Jest's mock API under the `jest` name.
globalThis.jest = vi

// Some MiniSearch tests inspect (and a few write) private fields. LiteSearch
// keeps that state in Rust: expose equivalent views here, for the tests only,
// so those tests can run unchanged.
const parts = (ls) => JSON.parse(ls._wasm.toJSONParts())
const numericMap = (object) => new Map(Object.entries(object).map(([k, v]) => [Number(k), v]))
const denseToMap = (array) => {
  const map = new Map()
  array.forEach((v, i) => { if (v !== undefined) map.set(i, v) })
  return map
}

Object.defineProperties(LiteSearch.prototype, {
  _documentCount: { get () { return this.documentCount } },
  // shortId → ID and stored fields, as maps (LiteSearch keeps dense arrays).
  _documentIds: { get () { return denseToMap(this._ids) } },
  _storedFields: { get () { return denseToMap(this._stored) } },
  _dirtCount: {
    get () { return this.dirtCount },
    set (value) { this._wasm.setDirtCount(value) }
  },
  _fieldLength: { get () { return numericMap(parts(this).fieldLength) } },
  _avgFieldLength: { get () { return this.toJSON().averageFieldLength } },
  // term → fieldId → shortId → term frequency, like MiniSearch's index.
  _index: {
    get () {
      return new Map(parts(this).index.map(([term, fields]) =>
        [term, new Map(Object.entries(fields).map(([fieldId, docs]) => [Number(fieldId), numericMap(docs)]))]
      ))
    }
  }
})

// Deep equality of two LiteSearch instances compares their Rust indexes by
// content, as MiniSearch's tests compare its JavaScript index structures.
expect.addEqualityTesters([
  function wasmIndexEquality (a, b) {
    if (!(a instanceof WasmIndex) || !(b instanceof WasmIndex)) return undefined
    return a.documentCount() === b.documentCount() &&
      a.nextId() === b.nextId() &&
      a.dirtCount() === b.dirtCount() &&
      a.toJSONParts() === b.toJSONParts() &&
      a.averageFieldLength().join() === b.averageFieldLength().join()
  }
])
