// Site search client: queries a search pack built by `litesearch-site`
// (format: crates/litesearch/src/site/build.rs), reading only the parts each
// query needs, with HTTP range requests.
import { inflateRaw } from '../inflate.js'
import { normalize, stripForms, swapLayout, tokens } from './analyze.js'

const MAGIC = [0x4c, 0x53, 0x50, 0x41, 0x43, 0x4b, 0, 1] // "LSPACK\0\x01"
const ROOT = '\u0001' // follows a root in the dictionary
const FIRST_READ = 4096
/** The whole page index is read when the pack is opened up to this size. */
const EAGER_INDEX = 32 * 1024
/** Ranges closer than this are read with one request. */
const MERGE_GAP = 4096

const DEFAULTS = {
  /** Results wanted: more are found if the best postings are not enough. */
  limit: 10,
  /** Weight of words with the same root (`massivlar` for `massiv`). */
  root: 0.85,
  /** Weight of completions, times the share of the word typed. */
  prefix: 0.8,
  /** Weights of words at edit distance 1 and 2. */
  fuzzy: [0.55, 0.35],
  /** Completions and typo candidates considered per word. */
  candidates: 24,
  /** Words this long and longer are matched with one typo, and with two from `fuzzy2`. */
  fuzzy1: 4,
  fuzzy2: 8,
  /** Dictionary blocks read per word for completions and typos. */
  blocks: 3,
  /** Bytes of tail postings read per word when the best postings are not enough. */
  tail: 64 * 1024,
  /** One result per page, with the page's other matching sections. */
  group: true,
  /** Other sections listed per page result. */
  sections: 3,
  /** Words around the matches in excerpts. */
  excerptLength: 30
}

const decoder = new TextDecoder()
const encoder = new TextEncoder()
const corrupt = () => new Error('LiteSearch: invalid search pack')

class Bytes {
  constructor (bytes, pos = 0) { this.b = bytes; this.pos = pos }
  varint () {
    let v = 0
    let mul = 1
    for (;;) {
      if (this.pos >= this.b.length) throw corrupt()
      const byte = this.b[this.pos++]
      v += (byte & 0x7f) * mul
      if (byte < 0x80) return v
      mul *= 128
      if (mul > 2 ** 49) throw corrupt()
    }
  }
  bytes () {
    const n = this.varint()
    if (this.pos + n > this.b.length) throw corrupt()
    const out = this.b.subarray(this.pos, this.pos + n)
    this.pos += n
    return out
  }
  string () { return decoder.decode(this.bytes()) }
  f64 () {
    if (this.pos + 8 > this.b.length) throw corrupt()
    const v = new DataView(this.b.buffer, this.b.byteOffset + this.pos, 8).getFloat64(0, true)
    this.pos += 8
    return v
  }
  done () { return this.pos >= this.b.length }
}

const compareBytes = (a, b) => {
  const n = Math.min(a.length, b.length)
  for (let i = 0; i < n; i++) if (a[i] !== b[i]) return a[i] - b[i]
  return a.length - b.length
}

/**
 * Reads groups of postings (impact, count, sections) into `out` as
 * [impact, section] pairs, at most `limit` of them. With `partial`, stops
 * quietly at the end of `bytes` (a tail may be read in part).
 */
function readPostings (bytes, pos, limit, out, partial = false) {
  const r = new Bytes(bytes, pos)
  let n = 0
  try {
    while (n < limit && !r.done()) {
      const q = bytes[r.pos++]
      const count = r.varint()
      let section = 0
      for (let i = 0; i < count && n < limit; i++, n++) {
        section += r.varint()
        out.push(q, section)
      }
    }
  } catch (e) {
    if (!partial) throw e
  }
  return r.pos
}

/**
 * A reader of byte ranges of a URL, with range requests. If the server
 * ignores ranges, the whole file is read once and kept.
 */
export function urlReader (url, { fetch: fetchImpl = globalThis.fetch.bind(globalThis), headers = {} } = {}) {
  let etag = null
  const reader = async (offset, length) => {
    if (reader.whole) return reader.whole.subarray(offset, offset + length)
    const h = { ...headers, Range: `bytes=${offset}-${offset + length - 1}` }
    if (etag) h['If-Range'] = etag
    const res = await fetchImpl(url, { headers: h })
    if (!res.ok) throw new Error(`LiteSearch: cannot read ${url} (HTTP ${res.status})`)
    const bytes = new Uint8Array(await res.arrayBuffer())
    if (res.status === 206) {
      etag = etag ?? res.headers.get('etag')
      return bytes
    }
    // The whole file: ranges are not supported, or the file changed.
    reader.whole = bytes
    return bytes.subarray(offset, offset + length)
  }
  reader.whole = null
  return reader
}

/** A reader of a pack held in memory. */
export function bufferReader (bytes) {
  const reader = async (offset, length) => bytes.subarray(offset, offset + length)
  reader.whole = bytes
  return reader
}

class PackChanged extends Error {}

/**
 * Search over a site's pack. Create it with `SiteSearch.open(url)`.
 */
export class SiteSearch {
  /**
   * Opens a pack: a URL (read with range requests), a `Uint8Array`, or a
   * reader function `(offset, length) => Promise<Uint8Array>`.
   * Options: the defaults of `search()`, plus `fetch` and `headers` for URLs,
   * and `headerSize` (bytes read first; the header's size avoids a request).
   */
  static async open (source, options = {}) {
    const read = typeof source === 'function'
      ? source
      : source instanceof Uint8Array ? bufferReader(source) : urlReader(String(source), options)
    const search = new SiteSearch(read, options)
    await search._init()
    return search
  }

  constructor (read, options = {}) {
    this._read = read
    this._options = { ...DEFAULTS, ...options }
    this._reset()
  }

  _reset () {
    this._cache = new Map() // range -> Promise<Uint8Array>
    this._blocks = new Map() // block index -> Promise<block>
    this._chunks = new Map() // index chunk -> Promise<page locations>
    this._pages = new Map() // page -> Promise<page>
  }

  async _init () {
    let bytes = await this._read(0, Math.max(12, this._options.headerSize ?? FIRST_READ))
    if (bytes.length < 12 || MAGIC.some((b, i) => bytes[i] !== b)) {
      throw new Error('LiteSearch: not a search pack, or one of an unsupported version')
    }
    const headerLen = new DataView(bytes.buffer, bytes.byteOffset + 8, 4).getUint32(0, true)
    if (headerLen > bytes.length) {
      const rest = await this._read(bytes.length, headerLen - bytes.length)
      if (rest.length < headerLen - bytes.length) throw corrupt()
      const all = new Uint8Array(headerLen)
      all.set(bytes)
      all.set(rest, bytes.length)
      bytes = all
    }
    this._header = parseHeader(bytes.subarray(0, headerLen))
    this._whole = this._read.whole ?? null
    // A small page index is read now, so that results show in one request.
    const h = this._header
    if (h.indexEnd - h.indexStart <= EAGER_INDEX) {
      for (let i = 0; i < h.chunks.length; i++) this._chunk(i).catch(() => {})
    }
  }

  /** Site metadata given to the builder. */
  get meta () { return this._header.meta }
  /** Number of pages and sections in the pack. */
  get pageCount () { return this._header.pages }
  get sectionCount () { return this._header.sections }

  _range (offset, length) {
    const key = offset + ':' + length
    let p = this._cache.get(key)
    if (!p) {
      p = this._read(offset, length).then((bytes) => {
        this._checkWhole()
        if (bytes.length < length) throw corrupt()
        return bytes
      })
      p.catch(() => this._cache.delete(key))
      this._cache.set(key, p)
    }
    return p
  }

  /** Reads several ranges, merging close ones into one request. */
  async _ranges (list) {
    const sorted = list.map((r, i) => ({ ...r, i })).sort((a, b) => a.offset - b.offset)
    const groups = []
    for (const r of sorted) {
      const g = groups[groups.length - 1]
      if (g && r.offset <= g.end + MERGE_GAP && !this._cache.has(r.offset + ':' + r.length)) {
        g.end = Math.max(g.end, r.offset + r.length)
        g.items.push(r)
      } else {
        groups.push({ start: r.offset, end: r.offset + r.length, items: [r] })
      }
    }
    const out = new Array(list.length)
    await Promise.all(groups.map(async (g) => {
      if (g.items.length === 1) {
        out[g.items[0].i] = await this._range(g.start, g.end - g.start)
        return
      }
      const bytes = await this._range(g.start, g.end - g.start)
      for (const r of g.items) out[r.i] = bytes.subarray(r.offset - g.start, r.offset - g.start + r.length)
    }))
    return out
  }

  _checkWhole () {
    // A server that ignored a range sent the whole file: it may be a newer
    // build than the header read before.
    const whole = this._read.whole
    if (whole && whole !== this._whole) {
      this._whole = whole
      const len = new DataView(whole.buffer, whole.byteOffset + 8, 4).getUint32(0, true)
      const fresh = parseHeader(whole.subarray(0, len))
      if (fresh.buildId !== this._header.buildId) {
        this._header = fresh
        this._reset()
        throw new PackChanged()
      }
    }
  }

  /** Loads dictionary blocks, reading neighbours with one request. */
  _loadBlocks (indexes) {
    const h = this._header
    const missing = indexes.filter((i) => !this._blocks.has(i))
    if (missing.length > 0) {
      const reads = this._ranges(missing.map((i) => ({ offset: h.dictStart + h.blocks[i].offset, length: h.blocks[i].compressed })))
      missing.forEach((i, k) => {
        const p = reads.then((all) => parseBlock(inflateRaw(all[k], h.blocks[i].raw)))
        p.catch(() => this._blocks.delete(i))
        this._blocks.set(i, p)
      })
    }
    return Promise.all(indexes.map((i) => this._blocks.get(i)))
  }

  /** Index of the dictionary block that would hold the key `bytes`. */
  _blockOf (bytes) {
    const blocks = this._header.blocks
    let lo = 0
    let hi = blocks.length - 1
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1
      if (compareBytes(blocks[mid].sep, bytes) <= 0) lo = mid
      else hi = mid - 1
    }
    return lo
  }

  /** Indexes of the blocks holding keys that start with `prefix`, at most `max`. */
  _blocksOfPrefix (prefix, max) {
    const bytes = encoder.encode(prefix)
    const first = this._blockOf(bytes)
    const end = new Uint8Array(bytes.length + 1)
    end.set(bytes)
    end[bytes.length] = 0xff
    const last = Math.min(this._blockOf(end), first + max - 1)
    const out = []
    for (let i = first; i <= last; i++) out.push(i)
    return out
  }

  _plan (query) {
    const words = []
    tokens(query, (s, e) => words.push(normalize(query.slice(s, e))))
    const o = this._options
    const unique = [...new Set(words)]
    return unique.map((term, index) => {
      const roots = [term, ...stripForms(term)]
      const blocks = new Set([this._blockOf(encoder.encode(term))])
      for (const r of roots) {
        blocks.add(this._blockOf(encoder.encode(r + ROOT)))
        blocks.add(this._blockOf(encoder.encode(r)))
      }
      // Completions for the word being typed: the last one.
      const prefix = index === unique.length - 1
      // Completions of one or two letters are too many: one block of them.
      if (prefix) for (const b of this._blocksOfPrefix(term, term.length < 3 ? 1 : o.blocks)) blocks.add(b)
      return { term, roots, prefix, fuzzy: false, blocks: [...blocks].sort((a, b) => a - b) }
    })
  }

  /**
   * Blocks of the words one or two typos from `term`: they keep its first two
   * letters, and mostly sort near it (a typo after the third letter does not
   * move a word far), else near the start of its first three letters.
   */
  _fuzzyBlocks (term) {
    const range = this._blocksOfPrefix(firstChars(term, 2), Infinity)
    const first = range[0]
    const last = range[range.length - 1]
    const at = this._blockOf(encoder.encode(term))
    const out = new Set(this._blocksOfPrefix(firstChars(term, 3), 1))
    for (let b = Math.max(first, at - 1); b <= Math.min(last, at + 1); b++) out.add(b)
    return [...out]
  }

  /**
   * Loads what a search for `query` needs from the dictionary, for example
   * while the user is typing.
   */
  preload (query, { pages = 0 } = {}) {
    const plan = this._plan(String(query))
    if (plan.length === 0) return Promise.resolve()
    // The dictionary blocks, then where the best pages are: showing them
    // then takes one request. With `pages`, the first pages are read too, so
    // that showing them takes none (for example once typing pauses).
    const o = this._options
    const h = this._header
    // As many as a results list shows at first (page locations are small).
    const located = query.trim().length >= 3 ? Math.min(o.limit, 6) : 0
    return this._match(plan, o)
      .then(({ results }) => Promise.all(results.slice(0, Math.max(located, pages)).map((r, i) =>
        i < pages ? this._page(r.page) : this._chunk(Math.floor(r.page / h.chunkPages)))))
      .then(() => {}, () => {})
  }

  /**
   * Searches. Returns `{ results, terms }`: results ordered by relevance,
   * each `{ id, page, score, sections, data() }`, where `data()` loads the
   * page's URL, title and excerpts. `terms` are the words of the site that
   * matched. Options override those given to `open`.
   */
  async search (query, options = {}) {
    try {
      return await this._search(String(query), options)
    } catch (e) {
      if (e instanceof PackChanged) return this._search(String(query), options)
      throw e
    }
  }

  async _search (query, options) {
    const o = { ...this._options, ...options }
    const plan = this._plan(query)
    if (plan.length === 0) return { results: [], terms: [] }
    let found = await this._match(plan, o)
    // Typed with a Russian keyboard layout instead of an English one?
    const swapped = found.results.length < o.limit ? swapLayout(query) : null
    if (swapped) {
      const other = await this._match(this._plan(swapped), o)
      if (other.results.length > found.results.length) found = other
    }
    return found
  }

  async _match (plan, o) {
    const blockAt = new Map()
    const load = async (indexes) => {
      const todo = [...new Set(indexes)].filter((b) => !blockAt.has(b))
      const loaded = await this._loadBlocks(todo)
      todo.forEach((b, i) => blockAt.set(b, loaded[i]))
    }
    await load(plan.flatMap((w) => w.blocks))
    // Words that are not in the dictionary, even by their root: typos? Their
    // neighbours are read in a second round.
    // A word being typed is known if it starts some word.
    const known = (w) => w.blocks.some((b) => {
      const block = blockAt.get(b)
      return block.index.has(w.term) || w.roots.some((r) => block.index.has(r + ROOT) || block.index.has(r)) ||
        (w.prefix && block.keys.some((k) => k.startsWith(w.term) && !k.endsWith(ROOT)))
    })
    const words = plan.map((w) => {
      if (known(w) || charCount(w.term) < o.fuzzy1) return { ...w }
      const extra = this._fuzzyBlocks(w.term)
      return { ...w, fuzzy: true, blocks: [...new Set([...w.blocks, ...extra])] }
    })
    if (words.some((w) => w.fuzzy)) await load(words.flatMap((w) => w.blocks))
    for (const w of words) w.candidates = candidates(w, w.blocks.map((b) => blockAt.get(b)), o)
    let scores = this._score(words, false)
    // Not enough results with every word: read more postings of each word's
    // main entry (the word itself, else its root), best first, in rounds.
    const wanted = o.limit * (o.group ? 3 : 1)
    const complete = () => { let n = 0; for (const e of scores.values()) if (e.matched === words.length) n++; return n }
    const tails = words.map((w) => {
      const main = w.candidates.filter((c) => c.weight >= o.root).sort((a, b) => b.weight - a.weight)[0]
      return main && main.entry.tailLen > 0 ? main : null
    }).filter(Boolean)
    const h = this._header
    for (const budget of [o.tail / 4, o.tail]) {
      if (tails.length === 0 || complete() >= wanted) break
      const todo = tails.filter((c) => (c.tailRead ?? 0) < Math.min(c.entry.tailLen, budget))
      if (todo.length === 0) break
      const reads = await this._ranges(todo.map((c) => ({
        offset: h.tailsStart + c.entry.tailOff,
        length: Math.min(c.entry.tailLen, budget)
      })))
      todo.forEach((c, i) => {
        c.tail = []
        readPostings(reads[i], 0, Infinity, c.tail, true)
        c.tailRead = reads[i].length
      })
      scores = this._score(words, true)
    }
    const sections = [...scores.entries()]
      .map(([id, e]) => ({ id, score: e.score * (e.matched / words.length) ** 2 }))
      .sort((a, b) => b.score - a.score || a.id - b.id)
    const terms = new Set()
    for (const w of words) for (const c of w.candidates) if (!c.root) terms.add(c.key)
    const roots = new Set(words.flatMap((w) => w.candidates.filter((c) => c.root).map((c) => c.key.slice(0, -1))))
    const highlight = { terms, roots, words: words.map((w) => w.term) }
    const shift = this._header.pageBits
    let results
    if (o.group) {
      const byPage = new Map()
      for (const s of sections) {
        const page = Math.floor(s.id / 2 ** shift)
        const r = byPage.get(page)
        if (r) r.sections.push(s)
        else byPage.set(page, { page, sections: [s] })
      }
      results = [...byPage.values()].map((r) => {
        const [best, second] = r.sections
        const score = best.score + (second ? 0.2 * second.score : 0)
        return { id: best.id, page: r.page, score, sections: r.sections.slice(0, 1 + o.sections) }
      }).sort((a, b) => b.score - a.score || a.id - b.id)
    } else {
      results = sections.map((s) => ({ id: s.id, page: Math.floor(s.id / 2 ** shift), score: s.score, sections: [s] }))
    }
    for (const r of results) r.data = () => this._data(r, highlight, o)
    return { results, terms: [...terms] }
  }

  _score (words, withTails) {
    const impact = this._header.impact
    const scores = new Map()
    for (const w of words) {
      const best = new Map()
      for (const c of w.candidates) {
        const postings = c.postings ?? (c.postings = c.block.postings(c.entry))
        const lists = withTails && c.tail ? [postings, c.tail] : [postings]
        for (const list of lists) {
          for (let i = 0; i < list.length; i += 2) {
            const s = impact[list[i]] * c.weight
            const id = list[i + 1]
            if (!(best.get(id) >= s)) best.set(id, s)
          }
        }
      }
      for (const [id, s] of best) {
        const e = scores.get(id)
        if (e) { e.score += s; e.matched++ } else scores.set(id, { score: s, matched: 1 })
      }
    }
    return scores
  }

  _chunk (i) {
    let p = this._chunks.get(i)
    if (!p) {
      const h = this._header
      const c = h.chunks[i]
      if (!c) return Promise.reject(corrupt())
      p = this._range(h.indexStart + c.offset, c.compressed).then((bytes) => {
        const r = new Bytes(inflateRaw(bytes, c.raw))
        let offset = r.varint()
        const out = []
        while (!r.done()) {
          const compressed = r.varint()
          const raw = r.varint()
          out.push({ offset, compressed, raw })
          offset += compressed
        }
        return out
      })
      p.catch(() => this._chunks.delete(i))
      this._chunks.set(i, p)
    }
    return p
  }

  /** Loads a page: URL, title and sections with their text. */
  _page (page) {
    let p = this._pages.get(page)
    if (!p) {
      const h = this._header
      p = this._chunk(Math.floor(page / h.chunkPages)).then(async (chunk) => {
        const loc = chunk[page % h.chunkPages]
        if (!loc) throw corrupt()
        const bytes = await this._range(h.pagesStart + loc.offset, loc.compressed)
        return parsePage(inflateRaw(bytes, loc.raw))
      })
      p.catch(() => this._pages.delete(page))
      this._pages.set(page, p)
    }
    return p
  }

  async _data (result, highlight, o) {
    const page = await this._page(result.page)
    const mask = 2 ** this._header.pageBits - 1
    const section = (id) => {
      const s = page.sections[id & mask]
      if (!s) throw corrupt()
      const url = s.anchor ? `${page.url}#${s.anchor}` : page.url
      return { url, anchor: s.anchor, title: s.title || page.title, titles: s.path, excerpt: excerpt(s.text, highlight, o.excerptLength) }
    }
    const best = section(result.id)
    return {
      ...best,
      pageUrl: page.url,
      pageTitle: page.title,
      sections: result.sections.slice(1).map((s) => section(s.id))
    }
  }
}

const charCount = (s) => { let n = 0; for (const _ of s) n++; return n }
const firstChars = (s, n) => { let out = ''; for (const c of s) { if (n-- === 0) break; out += c } return out }

function parseHeader (bytes) {
  const r = new Bytes(bytes, 12)
  if (r.varint() !== 1) throw new Error('LiteSearch: unsupported search pack version')
  if (r.pos + 8 > bytes.length) throw corrupt()
  const buildId = Array.from(bytes.subarray(r.pos, r.pos + 8), (b) => b.toString(16).padStart(2, '0')).join('')
  r.pos += 8
  const pages = r.varint()
  const sections = r.varint()
  const terms = r.varint()
  const roots = r.varint()
  const lo = r.f64()
  const hi = r.f64()
  const head = r.varint()
  const pageBits = r.varint()
  const chunkPages = r.varint()
  const dictStart = r.varint()
  const tailsStart = r.varint()
  const indexStart = r.varint()
  const pagesStart = r.varint()
  const fileLen = r.varint()
  if (!(lo > 0 && hi >= lo) || pageBits > 16 || chunkPages < 1) throw corrupt()
  if (!(dictStart <= tailsStart && tailsStart <= indexStart && indexStart <= pagesStart && pagesStart <= fileLen)) throw corrupt()
  const blocks = []
  let prev = new Uint8Array(0)
  let offset = 0
  for (let n = r.varint(), i = 0; i < n; i++) {
    const shared = r.varint()
    const suffix = r.bytes()
    if (shared > prev.length) throw corrupt()
    const sep = new Uint8Array(shared + suffix.length)
    sep.set(prev.subarray(0, shared))
    sep.set(suffix, shared)
    const compressed = r.varint()
    const raw = r.varint()
    blocks.push({ sep, offset, compressed, raw })
    offset += compressed
    prev = sep
  }
  if (blocks.length === 0 || dictStart + offset > tailsStart) throw corrupt()
  const chunks = []
  offset = 0
  for (let n = r.varint(), i = 0; i < n; i++) {
    const compressed = r.varint()
    const raw = r.varint()
    chunks.push({ offset, compressed, raw })
    offset += compressed
  }
  if (indexStart + offset > pagesStart) throw corrupt()
  let meta = {}
  try { meta = JSON.parse(r.string()) } catch { meta = {} }
  // Scores of the impact levels.
  const impact = new Float64Array(256)
  const step = Math.log(hi / lo) / 254
  for (let q = 1; q < 256; q++) impact[q] = lo * Math.exp((q - 1) * step)
  return {
    buildId, pages, sections, terms, roots, head, pageBits, chunkPages, dictStart, tailsStart, indexStart,
    indexEnd: indexStart + offset, pagesStart, fileLen, blocks, chunks, meta, impact
  }
}

function parseBlock (raw) {
  const r = new Bytes(raw)
  const keys = []
  const entries = []
  let prev = new Uint8Array(0)
  while (!r.done()) {
    const shared = r.varint()
    const suffix = r.bytes()
    if (shared > prev.length) throw corrupt()
    const key = new Uint8Array(shared + suffix.length)
    key.set(prev.subarray(0, shared))
    key.set(suffix, shared)
    prev = key
    const df = r.varint()
    const headCount = r.varint()
    const headStart = r.pos
    r.pos = readPostings(raw, r.pos, headCount, [])
    const tailLen = r.varint()
    const tailOff = tailLen > 0 ? r.varint() : 0
    keys.push(decoder.decode(key))
    entries.push({ df, headStart, headCount, tailLen, tailOff })
  }
  return {
    keys,
    entries,
    index: new Map(keys.map((k, i) => [k, i])),
    postings (entry) {
      const out = []
      readPostings(raw, entry.headStart, entry.headCount, out)
      return out
    }
  }
}

function parsePage (raw) {
  const r = new Bytes(raw)
  const url = r.string()
  const title = r.string()
  const sections = []
  for (let n = r.varint(), i = 0; i < n; i++) {
    const anchor = r.string()
    const stitle = r.string()
    const path = []
    for (let k = r.varint(), j = 0; j < k; j++) path.push(r.string())
    sections.push({ anchor, title: stitle, path, text: r.string() })
  }
  return { url, title, sections }
}

/** Damerau-Levenshtein (optimal string alignment) distance, or max + 1 if larger. */
function distance (a, b, max) {
  const n = a.length
  const m = b.length
  if (Math.abs(n - m) > max) return max + 1
  let prev2 = new Array(m + 1).fill(0)
  let prev = Array.from({ length: m + 1 }, (_, j) => j)
  let cur = new Array(m + 1)
  for (let i = 1; i <= n; i++) {
    cur[0] = i
    let rowMin = i
    for (let j = 1; j <= m; j++) {
      const cost = a[i - 1] === b[j - 1] ? 0 : 1
      let v = Math.min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + cost)
      if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) v = Math.min(v, prev2[j - 2] + 1)
      cur[j] = v
      if (v < rowMin) rowMin = v
    }
    if (rowMin > max) return max + 1
    const t = prev2; prev2 = prev; prev = cur; cur = t
  }
  return prev[m]
}

/** The dictionary entries matching a word, with their weights. */
function candidates (w, blocks, o) {
  const byKey = new Map()
  const add = (key, block, i, weight, root = false) => {
    const c = byKey.get(key)
    if (!c || c.weight < weight) byKey.set(key, { key, block, entry: block.entries[i], weight, root })
  }
  const unique = [...new Set(blocks)]
  for (const block of unique) {
    const i = block.index.get(w.term)
    if (i !== undefined) add(w.term, block, i, 1)
    for (const r of w.roots) {
      const j = block.index.get(r + ROOT)
      if (j !== undefined) add(r + ROOT, block, j, o.root, true)
      // The word without its suffixes, when it is a word of the site.
      const k = r === w.term ? undefined : block.index.get(r)
      if (k !== undefined) add(r, block, k, o.root)
    }
  }
  const termChars = [...w.term]
  const extra = []
  const maxDist = termChars.length >= o.fuzzy2 ? 2 : 1
  const prefix2 = firstChars(w.term, 2)
  for (const block of unique) {
    const keys = block.keys
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i]
      if (key === w.term || key.endsWith(ROOT)) continue
      if (w.prefix && key.startsWith(w.term)) {
        extra.push({ key, block, i, weight: o.prefix * w.term.length / key.length, df: block.entries[i].df })
      } else if (w.fuzzy && key.startsWith(prefix2)) {
        const d = distance(termChars, [...key], maxDist)
        if (d <= maxDist) extra.push({ key, block, i, weight: o.fuzzy[d - 1], df: block.entries[i].df })
      }
    }
  }
  extra.sort((a, b) => b.weight - a.weight || b.df - a.df)
  for (const c of extra.slice(0, o.candidates)) add(c.key, c.block, c.i, c.weight)
  return [...byKey.values()]
}

const escapeHtml = (s) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`)

/**
 * An excerpt of `text` around the words that matched, as HTML with `<mark>`
 * around them.
 */
function excerpt (text, highlight, length) {
  const spans = []
  tokens(text, (s, e) => spans.push([s, e]))
  if (spans.length === 0) return ''
  const hit = spans.map(([s, e]) => {
    const term = normalize(text.slice(s, e))
    if (highlight.terms.has(term)) return term
    if (highlight.words.some((w) => w.length >= 2 && term.startsWith(w))) return term
    if (highlight.roots.size > 0 && [term, ...stripForms(term)].some((f) => highlight.roots.has(f))) return term
    return null
  })
  // The window of `length` words with the most distinct matches.
  let best = 0
  let bestScore = -1
  for (let start = 0; start < spans.length; start += Math.max(1, length >> 2)) {
    const seen = new Set()
    let count = 0
    for (let k = start; k < Math.min(spans.length, start + length); k++) {
      if (hit[k]) { seen.add(hit[k]); count++ }
    }
    const score = seen.size * 1000 + count
    if (score > bestScore) { bestScore = score; best = start }
    if (start + length >= spans.length) break
  }
  const first = Math.max(0, Math.min(best, spans.length - length))
  const last = Math.min(spans.length, first + length) - 1
  let html = first > 0 ? '… ' : ''
  let pos = spans[first][0]
  for (let k = first; k <= last; k++) {
    const [s, e] = spans[k]
    if (k > first) html += escapeHtml(text.slice(pos, s).replace(/\s+/g, ' '))
    const word = escapeHtml(text.slice(s, e))
    html += hit[k] ? `<mark>${word}</mark>` : word
    pos = e
  }
  html += escapeHtml(text.slice(pos).match(/^[^\s\p{L}\p{N}]*/u)[0])
  if (last < spans.length - 1) html += ' …'
  return html
}

export { tokens, normalize, stripForms, swapLayout, terms } from './analyze.js'
export default SiteSearch
