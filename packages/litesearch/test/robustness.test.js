// Robustness: misuse and hostile input must produce ordinary errors, never a
// WebAssembly trap (which would break every index in the module), and must
// leave indexes usable.

import MiniSearch from 'minisearch'
import LiteSearch from '../src/index.js'

const documents = [
  { id: 1, title: 'Moby Dick', text: 'Call me Ishmael. Some years ago...' },
  { id: 2, title: 'Zen and the Art of Motorcycle Maintenance', text: 'I can see by my watch...' },
  { id: 3, title: 'Neuromancer', text: 'The sky above the port was...' },
  { id: 4, title: 'Zen and the Art of Archery', text: 'At first sight it must seem...' }
]
const options = { fields: ['title', 'text'], storeFields: ['title'] }

const build = () => {
  const ls = new LiteSearch(options)
  ls.addAll(documents)
  return ls
}

/** Runs `fn`, requiring that it throws an ordinary Error, not a trap. */
const throwsCleanly = (fn) => {
  let error
  try { fn() } catch (e) { error = e }
  expect(error).toBeInstanceOf(Error)
  expect(error).not.toBeInstanceOf(WebAssembly.RuntimeError)
  return error
}

const reference = new MiniSearch(options)
reference.addAll(documents)
const expected = (q) => reference.search(q).map((r) => r.id)

const stillWorks = () => {
  const ls = build()
  expect(ls.search('zen art').map((r) => r.id)).toEqual(expected('zen art'))
}

const rng = (seed) => () => {
  seed |= 0; seed = seed + 0x6D2B79F5 | 0
  let t = Math.imul(seed ^ seed >>> 15, 1 | seed)
  t = t + Math.imul(t ^ t >>> 7, 61 | t) ^ t
  return ((t ^ t >>> 14) >>> 0) / 4294967296
}

describe('robustness', () => {
  it('rejects corrupt serialized indexes with an Error, and keeps working', () => {
    const json = JSON.stringify(build())
    const corrupt = [
      '', '{', 'null', '[]', '"index"', json.slice(0, json.length >> 1),
      json.replace('"index":[', '"index":[[1,2],'),
      json.replace('"nextId":', '"nextId":-'),
      json.replace('"serializationVersion":2', '"serializationVersion":7'),
      json.replace(/"fieldIds":\{[^}]*\}/, '"fieldIds":{"title":1e9,"text":1}'),
      json.replace(/"documentIds":\{/, '"documentIds":{"4294967290":"x",'),
      json.replace(/"fieldLength":\{/, '"fieldLength":{"268435455":[1],')
    ]
    for (const c of corrupt) throwsCleanly(() => LiteSearch.loadJSON(c, options))
    stillWorks()
  })

  it('never traps on randomly mutated serialized indexes', async () => {
    const json = JSON.stringify(build())
    const r = rng(1)
    const junk = ['{', '}', '[', ']', ',', ':', '"', '\\', '\\ud83d', 'null', '-1', '1e400', '4294967295', '😀', '\ud800']
    for (let i = 0; i < 1500; i++) {
      let m = json
      for (let k = 0; k < 1 + Math.floor(r() * 3); k++) {
        const at = Math.floor(r() * m.length)
        const op = Math.floor(r() * 3)
        if (op === 0) m = m.slice(0, at) + junk[Math.floor(r() * junk.length)] + m.slice(at)
        else if (op === 1) m = m.slice(0, at) + m.slice(at + 1 + Math.floor(r() * 10))
        else m = m.slice(0, at)
      }
      let loaded
      try {
        loaded = i % 2 ? LiteSearch.loadJSON(m, options) : await LiteSearch.loadJSONAsync(m, options)
      } catch (e) {
        expect(e).not.toBeInstanceOf(WebAssembly.RuntimeError)
        continue
      }
      // Whatever loaded must be usable.
      loaded.search('zen', { prefix: true, fuzzy: 1 })
      loaded.autoSuggest('ze')
      JSON.stringify(loaded)
      loaded.free()
    }
    stillWorks()
  })

  it('survives misuse of instances and callbacks', () => {
    const ls = build()

    // A freed instance throws; others are unaffected.
    const freed = build()
    freed.free()
    freed.free() // idempotent
    throwsCleanly(() => freed.search('zen'))
    expect(ls.search('zen').length).toBe(2)

    // Calling back into the index from boostDocument, or throwing there.
    throwsCleanly(() => ls.search('zen', { boostDocument: () => ls.search('art').length }))
    expect(() => ls.search('zen', { boostDocument: () => { throw new Error('boom') } })).toThrow('boom')
    expect(ls.search('zen').length).toBe(2)

    // Calling back from a filter is fine (results are complete by then).
    const nested = ls.search('zen', { filter: (r) => ls.search('art').length > 0 })
    expect(nested.map((r) => r.id)).toEqual(expected('zen'))

    // Custom pipelines that misbehave.
    const odd = new LiteSearch({ fields: ['text'], processTerm: (t) => t === 'bad' ? [42] : t })
    expect(() => odd.add({ id: 1, text: 'good bad' })).toThrow('key must be a string')
    odd.add({ id: 2, text: 'good' })
    expect(odd.search('good').map((r) => r.id)).toEqual([2])

    // Invalid operators, as in MiniSearch.
    expect(() => ls.search('zen', { combineWith: 'XOR' })).toThrow('Invalid combination operator: XOR')
    expect(ls.search('', { combineWith: 'XOR' })).toEqual([])
    stillWorks()
  })

  it('handles absurd fuzzy settings without exhausting memory', () => {
    const ls = build()
    // MiniSearch throws a RangeError here (its distance matrix cannot be
    // allocated); every term is within such a distance, so all match.
    expect(ls.search('zen', { fuzzy: 1e9 }).length).toBe(documents.length)
    expect(ls.search('zen', { fuzzy: 0.9, maxFuzzy: 1e12 }).length).toBeGreaterThan(0)
    expect(ls.search('x'.repeat(20000), { fuzzy: 2 })).toEqual([])
    stillWorks()
  })

  it('handles deeply nested queries', () => {
    const ls = build()
    let query = 'zen'
    for (let i = 0; i < 500; i++) query = { queries: [query], combineWith: 'OR' }
    expect(ls.search(query).map((r) => r.id)).toEqual(expected('zen'))
    let deeper = 'zen'
    for (let i = 0; i < 5000; i++) deeper = { queries: [deeper] }
    let error
    try { ls.search(deeper) } catch (e) { error = e }
    expect(error).toBeDefined()
    expect(error).not.toBeInstanceOf(WebAssembly.RuntimeError)
    stillWorks()
  })

  it('handles lone surrogates in documents and queries like MiniSearch', () => {
    const docs = [
      { id: 1, text: 'half \ud83d emoji, other half \ude00 too, whole 😀 and a\ud83db' },
      { id: 2, text: '\ud83d\ud83d double high, 😁😀 pair' },
      { id: 3, text: 'plain words only' }
    ]
    const ms = new MiniSearch({ fields: ['text'] })
    const ls = new LiteSearch({ fields: ['text'] })
    ms.addAll(docs)
    ls.addAll(docs)
    expect(ls.termCount).toBe(ms.termCount)
    for (const q of ['\ud83d', '\ude00', 'a\ud83db', '😀', '\ud83d\ud83d', 'half', 'pair 😁']) {
      for (const o of [{}, { prefix: true }, { fuzzy: 1 }, { prefix: true, fuzzy: 2 }]) {
        expect(ls.search(q, o)).toEqual(ms.search(q, o))
      }
    }
    expect(JSON.stringify(ls)).toBe(JSON.stringify(ms))
    // Loaded indexes (which order prefix matches differently) agree too.
    const back = LiteSearch.loadJSON(JSON.stringify(ms), { fields: ['text'] })
    const msBack = MiniSearch.loadJSON(JSON.stringify(ms), { fields: ['text'] })
    expect(back.search('\ud83d', { prefix: true })).toEqual(msBack.search('\ud83d', { prefix: true }))
  })

  it('handles empty, huge and unusual documents like MiniSearch', () => {
    const big = Array.from({ length: 50000 }, (_, i) => `word${i % 997}`).join(' ')
    const docs = [
      { id: 0, text: '' },
      { id: '', text: 'empty string id' },
      { id: 'big', text: big },
      { id: 'mixed', text: 42 },
      { id: 'array', text: ['a', 'b', 'c'] },
      { id: 'nulls', text: null },
      { id: 'punct', text: '...!!!???' }
    ]
    const ms = new MiniSearch({ fields: ['text'], storeFields: ['text'] })
    const ls = new LiteSearch({ fields: ['text'], storeFields: ['text'] })
    ms.addAll(docs)
    ls.addAll(docs)
    for (const q of ['word5', 'word1', '42', 'a', 'empty', '']) {
      expect(ls.search(q, { prefix: true })).toEqual(ms.search(q, { prefix: true }))
    }
    expect(JSON.stringify(ls)).toBe(JSON.stringify(ms))
  })

  it('validates IDs when adding, like MiniSearch', () => {
    const ls = new LiteSearch({ fields: ['text'] })
    expect(() => ls.add({ text: 'no id' })).toThrow('MiniSearch: document does not have ID field "id"')
    ls.add({ id: 1, text: 'one' })
    expect(() => ls.addAll([{ id: 2, text: 'two' }, { id: 1, text: 'dup' }])).toThrow('MiniSearch: duplicate ID 1')
    // Documents before the failing one are added, as in MiniSearch.
    expect(ls.has(2)).toBe(true)
    expect(ls.documentCount).toBe(2)
  })
})
