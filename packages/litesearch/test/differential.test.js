// Differential tests: LiteSearch must produce the same results as MiniSearch
// (the reference implementation) for random documents, queries and index
// operations. Scores may differ only by floating-point noise.

import MiniSearch from 'minisearch'
import LiteSearch from '../src/index.js'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

// Small seeded PRNG (mulberry32), so failures are reproducible.
const rng = (seed) => () => {
  seed |= 0; seed = seed + 0x6D2B79F5 | 0
  let t = Math.imul(seed ^ seed >>> 15, 1 | seed)
  t = t + Math.imul(t ^ t >>> 7, 61 | t) ^ t
  return ((t ^ t >>> 14) >>> 0) / 4294967296
}

const VOCABULARY = [
  'zen', 'art', 'motorcycle', 'maintenance', 'archery', 'moby', 'dick', 'ishmael', 'whale', 'whales',
  'sea', 'search', 'searching', 'searchable', 'map', 'maps', 'mapping', 'café', 'über', 'naïve',
  'Résumé', 'ÉCOLE', 'straße', 'περιοδικό', 'Ελλάδα', 'москва', 'Москве', '東京', '日本語', 'कंप्यूटर',
  '2015', '0', '42', '007', '1e3', 'v1.2.3', 'a', 'I', 'the', 'The', 'THE', 'of', 'and', 'or',
  'summer', 'summertime', 'summit', 'sum', 'sun', 'acqua', 'aqua', 'acquire', 'poisson', 'qua',
  'border', 'borderline', 'bo', 'bin', 'join', 'perciò', 'mediterraneo', 'parachute', 'parapendio',
  // Outside the Basic Multilingual Plane: two UTF-16 code units each.
  '😀', '😁', '😀😁', 'a😀b', 'smile😀', '𝔘𝔫𝔦𝔠𝔬𝔡𝔢', '𠀀字', '𐐀𐐁', '𐐨𐐩'
]
const SEPARATORS = [' ', ' ', ' ', ', ', '. ', '! ', '\n', ' — ', ' ', '...', ' (', ') ', '-', '_', '/', '+', "'"]

const pick = (r, list) => list[Math.floor(r() * list.length)]
const text = (r, n) => {
  let s = r() < 0.2 ? pick(r, SEPARATORS) : ''
  for (let i = 0; i < n; i++) s += pick(r, VOCABULARY) + pick(r, SEPARATORS)
  return r() < 0.5 ? s.trim() : s
}

const makeDocs = (r, count, startId = 0) => Array.from({ length: count }, (_, i) => {
  const doc = { id: startId + i, title: text(r, 1 + Math.floor(r() * 4)), body: text(r, Math.floor(r() * 30)) }
  if (r() < 0.3) doc.tags = [pick(r, VOCABULARY), pick(r, VOCABULARY)]
  if (r() < 0.1) doc.title = undefined
  if (r() < 0.05) doc.body = ''
  if (r() < 0.2) doc.year = 1965 + Math.floor(r() * 50)
  return doc
})

const randomSearchOptions = (r) => {
  const o = {}
  if (r() < 0.4) o.prefix = true
  if (r() < 0.4) o.fuzzy = pick(r, [true, 0.2, 0.3, 1, 2])
  if (r() < 0.3) o.combineWith = pick(r, ['AND', 'and', 'OR', 'AND_NOT'])
  if (r() < 0.3) o.boost = { title: pick(r, [2, 3, 0.5]) }
  if (r() < 0.2) o.fields = pick(r, [['title'], ['body'], ['body', 'title'], ['tags', 'title', 'nope']])
  if (r() < 0.1) o.maxFuzzy = pick(r, [1, 2])
  if (r() < 0.1) o.weights = { fuzzy: 0.2 }
  if (r() < 0.1) o.bm25 = { k: 1.5, b: 0.5, d: 0.3 }
  return o
}

const randomQuery = (r) => {
  if (r() < 0.05) return MiniSearch.wildcard
  if (r() < 0.15) {
    return {
      combineWith: pick(r, ['AND', 'OR', 'AND_NOT']),
      queries: [text(r, 1 + Math.floor(r() * 2)), { queries: [text(r, 1)], prefix: true }, text(r, 1)]
    }
  }
  return text(r, 1 + Math.floor(r() * 3)).slice(0, 1 + Math.floor(r() * 40))
}

const toLite = (q) => q === MiniSearch.wildcard ? LiteSearch.wildcard : q

/** Deep comparison where numbers may differ by a relative 1e-12. */
const close = (a, b, path = '$') => {
  if (typeof a === 'number' && typeof b === 'number') {
    if (Number.isNaN(a) && Number.isNaN(b)) return
    if (a === b || Math.abs(a - b) <= 1e-12 * Math.max(Math.abs(a), Math.abs(b))) return
    throw new Error(`${path}: ${a} !== ${b}`)
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) {
      throw new Error(`${path}: ${JSON.stringify(a)?.slice(0, 300)} !== ${JSON.stringify(b)?.slice(0, 300)}`)
    }
    a.forEach((x, i) => close(x, b[i], `${path}[${i}]`))
    return
  }
  if (a && b && typeof a === 'object' && typeof b === 'object') {
    const ka = Object.keys(a)
    const kb = Object.keys(b)
    if (ka.join('\u0000') !== kb.join('\u0000')) throw new Error(`${path}: keys ${ka} !== ${kb}`)
    ka.forEach((k) => close(a[k], b[k], `${path}.${k}`))
    return
  }
  if (a !== b) throw new Error(`${path}: ${JSON.stringify(a)} !== ${JSON.stringify(b)}`)
}

const OPTIONS = {
  fields: ['title', 'body', 'tags'],
  storeFields: ['title', 'year'],
  stringifyField: (value, field) => Array.isArray(value) ? value.join(' ') : value.toString(),
  autoVacuum: false
}

const compareSearches = (r, ms, ls, n) => {
  for (let i = 0; i < n; i++) {
    const query = randomQuery(r)
    const options = randomSearchOptions(r)
    const label = `search(${JSON.stringify(query === MiniSearch.wildcard ? '*' : query)}, ${JSON.stringify(options)})`
    try {
      close(ls.search(toLite(query), options), ms.search(query, options))
      if (typeof query === 'string') {
        close(ls.autoSuggest(query, options), ms.autoSuggest(query, options))
        close(ls.autoSuggest(query), ms.autoSuggest(query))
      }
    } catch (e) {
      e.message = `${label}: ${e.message}`
      throw e
    }
  }
}

describe('differential: LiteSearch vs MiniSearch', () => {
  for (let seed = 1; seed <= Number(process.env.SEEDS || 12); seed++) {
    it(`gives identical results (seed ${seed})`, () => {
      const r = rng(seed)
      const ms = new MiniSearch(OPTIONS)
      const ls = new LiteSearch(OPTIONS)
      const docs = makeDocs(r, 40 + Math.floor(r() * 160))
      ms.addAll(docs)
      ls.addAll(docs)
      expect(ls.documentCount).toBe(ms.documentCount)
      expect(ls.termCount).toBe(ms.termCount)
      compareSearches(r, ms, ls, 60)

      // Discard, remove and replace some documents.
      for (const doc of docs) {
        const x = r()
        if (x < 0.1) {
          ms.discard(doc.id); ls.discard(doc.id)
        } else if (x < 0.15) {
          ms.remove(doc); ls.remove(doc)
        } else if (x < 0.2) {
          const updated = { ...doc, body: text(r, 5) }
          ms.replace(updated); ls.replace(updated)
        }
      }
      expect(ls.documentCount).toBe(ms.documentCount)
      expect(ls.dirtCount).toBe(ms.dirtCount)
      compareSearches(r, ms, ls, 60)

      // Serialization: same JSON, and indexes load across implementations.
      close(JSON.parse(JSON.stringify(ls)), JSON.parse(JSON.stringify(ms)))
      const lsFromMs = LiteSearch.loadJSON(JSON.stringify(ms), OPTIONS)
      const msFromLs = MiniSearch.loadJSON(JSON.stringify(ls), OPTIONS)
      compareSearches(rng(seed * 7), msFromLs, lsFromMs, 30)
    })
  }

  it('gives identical results after vacuuming', async () => {
    const r = rng(99)
    const ms = new MiniSearch(OPTIONS)
    const ls = new LiteSearch(OPTIONS)
    const docs = makeDocs(r, 300)
    ms.addAll(docs)
    ls.addAll(docs)
    for (const doc of docs) {
      if (r() < 0.3) { ms.discard(doc.id); ls.discard(doc.id) }
    }
    await Promise.all([ms.vacuum({ batchSize: 7 }), ls.vacuum({ batchSize: 7 })])
    expect(ls.dirtCount).toBe(0)
    expect(ls.termCount).toBe(ms.termCount)
    close(JSON.parse(JSON.stringify(ls)), JSON.parse(JSON.stringify(ms)))
    compareSearches(r, ms, ls, 80)
  })

  it('gives identical results with custom tokenize, processTerm and callbacks', () => {
    const r = rng(7)
    const options = {
      fields: ['title', 'body'],
      storeFields: ['title'],
      tokenize: (s) => s.split(/[\s,.!]+/),
      processTerm: (t) => t.length < 2 ? null : (t.endsWith('s') ? [t.toLowerCase(), t.slice(0, -1).toLowerCase()] : t.toLowerCase()),
      searchOptions: {
        fuzzy: (term) => term.length > 4 ? 0.25 : false,
        prefix: (term, i, terms) => i === terms.length - 1,
        boostTerm: (term, i) => i === 0 ? 2 : 1,
        boostDocument: (id, term, stored) => (stored?.title?.length ?? 0) % 3 === 0 ? 0 : 1 + (id % 4) / 4
      }
    }
    const ms = new MiniSearch(options)
    const ls = new LiteSearch(options)
    const docs = makeDocs(r, 150)
    ms.addAll(docs)
    ls.addAll(docs)
    expect(ls.termCount).toBe(ms.termCount)
    compareSearches(r, ms, ls, 100)
    const filter = (result) => result.id % 2 === 0
    close(ls.search('zen art', { filter }), ms.search('zen art', { filter }))
    close(ls.autoSuggest('sum', { filter }), ms.autoSuggest('sum', { filter }))
    close(ls.search(LiteSearch.wildcard, { boostDocument: (id) => id % 5 }), ms.search(MiniSearch.wildcard, { boostDocument: (id) => id % 5 }))
  })

  it('gives identical results on a real corpus (Billboard hits 1965-2015)', () => {
    const songs = JSON.parse(readFileSync(fileURLToPath(new URL('../bench/data/billboard.json', import.meta.url)), 'utf8'))
    const options = { fields: ['title', 'artist'], storeFields: ['title', 'artist', 'year'] }
    const ms = new MiniSearch(options)
    const ls = new LiteSearch(options)
    ms.addAll(songs)
    ls.addAll(songs)
    expect(ls.termCount).toBe(ms.termCount)
    for (const q of ['love', 'i want to hold your hand', 'beatles', 'bealtes', 'mad', 'MICHAEL jackson', 'night fever', 'the', 'xyzzy']) {
      for (const o of [{}, { prefix: true }, { fuzzy: 0.2 }, { prefix: true, fuzzy: 0.2, combineWith: 'AND' }, { boost: { artist: 2 } }]) {
        close(ls.search(q, o), ms.search(q, o))
        close(ls.autoSuggest(q, o), ms.autoSuggest(q, o))
      }
    }
    close(JSON.parse(JSON.stringify(ls)), JSON.parse(JSON.stringify(ms)))
  })
})

describe('serialization', () => {
  it('JSON.stringify output is byte-identical to MiniSearch, including escapes and lone surrogates', () => {
    const docs = [
      { id: 1, t: 'quote" back\slash tab\t nl\n ctrl\u0001   é 😀 \ud83d alone', s: 'x' },
      { id: 'two', t: 'Ζεύς ΟΔΟΣ 2015 0 007 __proto__ constructor', s: { nested: [1, 'a"b'] } },
      { id: 3, t: '' },
      { id: 4 }
    ]
    const options = { fields: ['t', 'u'], storeFields: ['s'] }
    const ms = new MiniSearch(options)
    const ls = new LiteSearch(options)
    ms.addAll(docs)
    ls.addAll(docs)
    ms.discard(3)
    ls.discard(3)
    expect(JSON.stringify(ls)).toBe(JSON.stringify(ms))
    expect(ls.toJSON()).toEqual(JSON.parse(JSON.stringify(ms)))
    // And the result loads back in both.
    const back = LiteSearch.loadJSON(JSON.stringify(ls), options)
    close(back.search('alone ζεύς', { prefix: true }), MiniSearch.loadJSON(JSON.stringify(ms), options).search('alone ζεύς', { prefix: true }))
  })
})
