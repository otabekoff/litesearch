// LiteSearch: MiniSearch's API, backed by a Rust/WebAssembly engine.
//
// This class keeps what is inherently JavaScript (document IDs, stored fields,
// user callbacks) and delegates tokenization, indexing, scoring, prefix/fuzzy
// matching, query combination, vacuuming and (de)serialization to Rust.
//
// Data crosses into WebAssembly through a shared buffer: document texts are
// encoded straight into it, queries are written as a compact binary plan, and
// results are read straight out of linear memory.

import { ensureWasm, init, memory, releaseInput, startLoad, WasmIndex, writeInput, writePlan } from './wasm.js'

const OR = 'or'
const AND = 'and'
const AND_NOT = 'and_not'

/** Marks a field missing from a document (`u32::MAX` on the Rust side). */
const MISSING = 0xFFFFFFFF

/** Field IDs must be below this (see `MAX_FIELDS` in Rust). */
const MAX_FIELDS = 1 << 16

/** Flush the indexing batch after this many documents… */
const BATCH_DOCS = 4096
/** …or this many UTF-16 code units of text (bounds the input buffer). */
const BATCH_CHARS = 1 << 18
/** After adding at least this many documents at once, release spare memory. */
const COMPACT_AFTER = 1000

/** Terms parsed between yields when loading asynchronously (as MiniSearch). */
const LOAD_BATCH = 1000

// Matches any Unicode space, newline, or punctuation character.
const SPACE_OR_PUNCTUATION = /[\n\r\p{Z}\p{P}]+/u

const defaultTokenize = (text) => text.split(SPACE_OR_PUNCTUATION)
const defaultProcessTerm = (term) => term.toLowerCase()

const defaultOptions = {
  idField: 'id',
  extractField: (document, fieldName) => document[fieldName],
  stringifyField: (fieldValue, fieldName) => fieldValue.toString(),
  tokenize: defaultTokenize,
  processTerm: defaultProcessTerm,
  fields: undefined,
  searchOptions: undefined,
  storeFields: [],
  logger: (level, message) => {
    if (typeof console?.[level] === 'function') console[level](message)
  },
  autoVacuum: true
}

const defaultBM25params = { k: 1.2, b: 0.7, d: 0.5 }

const defaultSearchOptions = {
  combineWith: OR,
  prefix: false,
  fuzzy: false,
  maxFuzzy: 6,
  boost: {},
  weights: { fuzzy: 0.45, prefix: 0.375 },
  bm25: defaultBM25params
}

const defaultAutoSuggestOptions = {
  combineWith: AND,
  prefix: (term, i, terms) => i === terms.length - 1
}

const defaultVacuumOptions = { batchSize: 1000, batchWait: 10 }
const defaultVacuumConditions = { minDirtFactor: 0.1, minDirtCount: 20 }
const defaultAutoVacuumOptions = { ...defaultVacuumOptions, ...defaultVacuumConditions }

const getOwnProperty = (object, property) =>
  Object.prototype.hasOwnProperty.call(object, property) ? object[property] : undefined

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

const byScore = ({ score: a }, { score: b }) => b - a

const utf8 = new TextDecoder()

/**
 * The combination operator's code, validated like MiniSearch: an invalid
 * operator throws, but only when there is something to combine.
 */
const operatorCode = (combineWith = OR, count) => {
  if (count === 0) return 0
  const op = combineWith.toLowerCase()
  if (op === OR) return 0
  if (op === AND) return 1
  if (op === AND_NOT) return 2
  throw new Error(`Invalid combination operator: ${combineWith}`)
}

const setMatch = (match, term, fields) => {
  // Plain assignment would set the prototype for "__proto__".
  if (term === '__proto__') {
    Object.defineProperty(match, term, { value: fields, enumerable: true, writable: true, configurable: true })
  } else {
    match[term] = fields
  }
}

const termToQuerySpec = (options) => (term, i, terms) => {
  const fuzzy = (typeof options.fuzzy === 'function')
    ? options.fuzzy(term, i, terms)
    : (options.fuzzy || false)
  const prefix = (typeof options.prefix === 'function')
    ? options.prefix(term, i, terms)
    : (options.prefix === true)
  const termBoost = (typeof options.boostTerm === 'function')
    ? options.boostTerm(term, i, terms)
    : 1
  return { term, fuzzy, prefix, termBoost }
}

/** Collects processed terms in the layout `WasmIndex#addTerms` expects. */
class TermBuffer {
  constructor () {
    this.terms = []
    this.lens = []
    this.meta = []
  }

  push (term) {
    if (typeof term !== 'string') { throw new Error('key must be a string') }
    this.terms.push(term)
    this.lens.push(term.length)
  }
}

/** A query plan being built (see `read_plan` in the Rust bindings). */
class Plan {
  constructor () {
    this.nums = []
    this.strings = []
    this.units = 0
    this.fieldNames = []
    this.boosters = []
  }

  term (term) {
    this.nums.push(this.units, term.length)
    this.strings.push(term)
    this.units += term.length
  }

  fieldName (name) {
    let i = this.fieldNames.indexOf(name)
    if (i < 0) i = this.fieldNames.push(name) - 1
    return i
  }

  booster (fn) {
    if (fn == null) return -1
    let i = this.boosters.indexOf(fn)
    if (i < 0) i = this.boosters.push(fn) - 1
    return i
  }
}

/**
 * LiteSearch is a tiny but powerful in-memory full-text search engine, with
 * the same API as MiniSearch, written in Rust and compiled to WebAssembly.
 *
 * @example
 * const discussions = [
 *   { id: 1, title: 'Moby Dick', text: 'Call me Ishmael. Some years ago...' },
 *   { id: 2, title: 'Zen and the Art of Motorcycle Maintenance', text: 'I can see by my watch...' }
 * ]
 * const liteSearch = new LiteSearch({ fields: ['title', 'text'], storeFields: ['title'] })
 * liteSearch.addAll(discussions)
 * liteSearch.search('zen art motorcycle')
 * // => [{ id: 2, title: 'Zen and the Art of Motorcycle Maintenance', score: 9.93, match: { ... }, ... }]
 */
export default class LiteSearch {
  /**
   * @param {object} options configuration (same as MiniSearch's)
   */
  constructor (options) {
    if (options?.fields == null) {
      throw new Error('MiniSearch: option "fields" must be provided')
    }

    ensureWasm()

    const autoVacuum = (options.autoVacuum == null || options.autoVacuum === true) ? defaultAutoVacuumOptions : options.autoVacuum

    this._options = {
      ...defaultOptions,
      ...options,
      autoVacuum,
      searchOptions: { ...defaultSearchOptions, ...(options.searchOptions || {}) },
      autoSuggestOptions: { ...defaultAutoSuggestOptions, ...(options.autoSuggestOptions || {}) }
    }

    this._wasm = new WasmIndex()
    // Document IDs and stored fields by short ID (dense arrays: smaller and
    // faster than maps; removed documents leave `undefined`).
    this._ids = []
    this._stored = []
    this._idToShortId = new Map()
    this._fieldIds = {}
    this._currentVacuum = null
    this._enqueuedVacuum = null
    this._enqueuedVacuumConditions = defaultVacuumConditions

    this.addFields(this._options.fields)
  }

  /**
   * Compiles the WebAssembly module asynchronously. Optional: without it, the
   * first instance compiles it synchronously.
   */
  static init () {
    return init()
  }

  /**
   * Releases the memory of the index right away (LiteSearch only). Optional:
   * otherwise it is released some time after the instance is garbage
   * collected. Useful when creating and dropping many indexes. The instance
   * must not be used afterwards. Also available as `[Symbol.dispose]`, for
   * `using` declarations.
   */
  free () {
    if (this._wasm.__wbg_ptr !== 0) this._wasm.free()
  }

  /** Adds a document to the index. */
  add (document) {
    this._addBatch([document])
  }

  /** Adds all the given documents to the index. */
  addAll (documents) {
    this._addBatch(documents)
  }

  /**
   * Adds all the given documents to the index asynchronously, in chunks,
   * yielding to the event loop between chunks.
   */
  addAllAsync (documents, options = {}) {
    const { chunkSize = 10 } = options
    const acc = { chunk: [], promise: Promise.resolve() }

    const { chunk, promise } = documents.reduce(({ chunk, promise }, document, i) => {
      chunk.push(document)
      if ((i + 1) % chunkSize === 0) {
        return {
          chunk: [],
          promise: promise
            .then(() => new Promise(resolve => setTimeout(resolve, 0)))
            .then(() => this.addAll(chunk))
        }
      } else {
        return { chunk, promise }
      }
    }, acc)

    return promise.then(() => this.addAll(chunk))
  }

  _fieldIdList () {
    return this._options.fields.map((field) => {
      const id = getOwnProperty(this._fieldIds, field)
      return Number.isInteger(id) && id >= 0 && id < MAX_FIELDS ? id : MISSING
    })
  }

  _fastPipeline () {
    return this._options.tokenize === defaultTokenize && this._options.processTerm === defaultProcessTerm
  }

  _addBatch (documents) {
    const { extractField, stringifyField, fields, idField } = this._options
    const fieldIds = this._fieldIdList()
    const nf = fields.length
    const fast = this._fastPipeline()
    const index = this._wasm

    let count = 0
    let chars = 0
    let baseId = index.nextId()
    let texts = []
    let lens = []
    let buffer = new TermBuffer()

    const flush = () => {
      if (count > 0) {
        if (fast) {
          const bytes = writeInput(fieldIds.concat(lens), texts.join(''))
          index.addTexts(count, nf, bytes)
        } else {
          const bytes = writeInput(fieldIds.concat(buffer.meta, buffer.lens), buffer.terms.join(''))
          index.addTerms(count, nf, buffer.lens.length, bytes)
        }
      }
      count = 0
      chars = 0
      texts = []
      lens = []
      buffer = new TermBuffer()
      baseId = index.nextId()
    }

    let total = 0
    try {
      for (const document of documents) {
        total++
        const id = extractField(document, idField)
        if (id == null) {
          throw new Error(`MiniSearch: document does not have ID field "${idField}"`)
        }
        if (this._idToShortId.has(id)) {
          throw new Error(`MiniSearch: duplicate ID ${id}`)
        }

        const shortId = baseId + count
        this._idToShortId.set(id, shortId)
        this._ids[shortId] = id
        this.saveStoredFields(shortId, document)
        count++

        let f = 0
        try {
          for (; f < nf; f++) {
            const field = fields[f]
            const fieldValue = extractField(document, field)
            if (fieldValue == null || fieldIds[f] === MISSING) {
              if (fast) { lens.push(MISSING) } else { buffer.meta.push(MISSING, 0) }
              continue
            }
            const text = stringifyField(fieldValue, field)
            if (fast) {
              if (typeof text !== 'string') defaultTokenize(text)
              texts.push(text)
              lens.push(text.length)
              chars += text.length
            } else {
              chars += this._collectTerms(buffer, text, field)
            }
          }
        } catch (error) {
          // Keep the fields indexed so far, like MiniSearch does.
          for (; f < nf; f++) {
            if (fast) { lens.push(MISSING) } else { buffer.meta.push(MISSING, 0) }
          }
          throw error
        }

        if (count >= BATCH_DOCS || chars >= BATCH_CHARS) flush()
      }
    } finally {
      flush()
      if (total >= COMPACT_AFTER) {
        index.compact()
        releaseInput()
      }
    }
  }

  _collectTerms (buffer, text, field) {
    const { tokenize, processTerm } = this._options
    const tokens = tokenize(text, field)
    const unique = new Set(tokens).size
    const before = buffer.terms.length
    let chars = 0
    for (const term of tokens) {
      const processedTerm = processTerm(term, field)
      if (Array.isArray(processedTerm)) {
        for (const t of processedTerm) {
          buffer.push(t)
          chars += t.length
        }
      } else if (processedTerm) {
        buffer.push(processedTerm)
        chars += processedTerm.length
      }
    }
    buffer.meta.push(unique, buffer.terms.length - before)
    return chars
  }

  /**
   * Removes the given document from the index. The document must be identical
   * to the one that was added (use {@link LiteSearch#discard} otherwise).
   */
  remove (document) {
    const { extractField, stringifyField, fields, idField } = this._options
    const id = extractField(document, idField)

    if (id == null) {
      throw new Error(`MiniSearch: document does not have ID field "${idField}"`)
    }

    const shortId = this._idToShortId.get(id)

    if (shortId == null) {
      throw new Error(`MiniSearch: cannot remove document with ID ${id}: it is not in the index`)
    }

    const fieldIds = this._fieldIdList()
    const nf = fields.length
    let warnings
    if (this._fastPipeline()) {
      const texts = []
      const lens = []
      for (let f = 0; f < nf; f++) {
        const fieldValue = extractField(document, fields[f])
        if (fieldValue == null || fieldIds[f] === MISSING) { lens.push(MISSING); continue }
        const text = stringifyField(fieldValue, fields[f])
        if (typeof text !== 'string') defaultTokenize(text)
        texts.push(text)
        lens.push(text.length)
      }
      const bytes = writeInput(fieldIds.concat(lens), texts.join(''))
      warnings = this._wasm.removeTexts(shortId, nf, bytes)
    } else {
      const buffer = new TermBuffer()
      for (let f = 0; f < nf; f++) {
        const fieldValue = extractField(document, fields[f])
        if (fieldValue == null || fieldIds[f] === MISSING) { buffer.meta.push(MISSING, 0); continue }
        this._collectTerms(buffer, stringifyField(fieldValue, fields[f]), fields[f])
      }
      const bytes = writeInput(fieldIds.concat(buffer.meta, buffer.lens), buffer.terms.join(''))
      warnings = this._wasm.removeTerms(shortId, nf, buffer.lens.length, bytes)
    }

    if (warnings) {
      for (const [sid, fieldId, term] of JSON.parse(warnings)) {
        this.warnDocumentChanged(sid, fieldId, term)
      }
    }

    this._stored[shortId] = undefined
    this._ids[shortId] = undefined
    this._idToShortId.delete(id)
  }

  /**
   * Removes all the given documents from the index. Called without
   * arguments, removes _all_ documents.
   */
  removeAll (documents) {
    if (documents) {
      for (const document of documents) this.remove(document)
    } else if (arguments.length > 0) {
      throw new Error('Expected documents to be present. Omit the argument to remove all documents.')
    } else {
      this._wasm.clear()
      this._ids = []
      this._stored = []
      this._idToShortId = new Map()
    }
  }

  /**
   * Discards the document with the given ID: it stops appearing in results at
   * once, and its data is cleaned up lazily or by vacuuming.
   */
  discard (id) {
    const shortId = this._idToShortId.get(id)

    if (shortId == null) {
      throw new Error(`MiniSearch: cannot discard document with ID ${id}: it is not in the index`)
    }

    this._idToShortId.delete(id)
    this._ids[shortId] = undefined
    this._stored[shortId] = undefined
    this._wasm.discard(shortId)

    this.maybeAutoVacuum()
  }

  maybeAutoVacuum () {
    if (this._options.autoVacuum === false) { return }

    const { minDirtFactor, minDirtCount, batchSize, batchWait } = this._options.autoVacuum
    this.conditionalVacuum({ batchSize, batchWait }, { minDirtCount, minDirtFactor })
  }

  /** Discards the documents with the given IDs. */
  discardAll (ids) {
    const autoVacuum = this._options.autoVacuum
    try {
      this._options.autoVacuum = false

      for (const id of ids) {
        this.discard(id)
      }
    } finally {
      this._options.autoVacuum = autoVacuum
    }

    this.maybeAutoVacuum()
  }

  /** Replaces an existing document with an updated version (same ID). */
  replace (updatedDocument) {
    const { idField, extractField } = this._options
    const id = extractField(updatedDocument, idField)

    this.discard(id)
    this.add(updatedDocument)
  }

  /**
   * Cleans up the data of discarded documents. Returns a promise resolving
   * when done; work is done in batches, yielding between them.
   */
  vacuum (options = {}) {
    return this.conditionalVacuum(options)
  }

  conditionalVacuum (options, conditions) {
    // If a vacuum is already ongoing, schedule another as soon as it finishes,
    // unless there's already one enqueued. If one was already enqueued, do not
    // enqueue another on top, but make sure that the conditions are the
    // broadest.
    if (this._currentVacuum) {
      this._enqueuedVacuumConditions = this._enqueuedVacuumConditions && conditions
      if (this._enqueuedVacuum != null) { return this._enqueuedVacuum }

      this._enqueuedVacuum = this._currentVacuum.then(() => {
        const conditions = this._enqueuedVacuumConditions
        this._enqueuedVacuumConditions = defaultVacuumConditions
        return this.performVacuuming(options, conditions)
      })
      return this._enqueuedVacuum
    }

    if (this.vacuumConditionsMet(conditions) === false) { return Promise.resolve() }

    this._currentVacuum = this.performVacuuming(options)
    return this._currentVacuum
  }

  async performVacuuming (options, conditions) {
    const initialDirtCount = this.dirtCount

    if (this.vacuumConditionsMet(conditions)) {
      const batchSize = options.batchSize || defaultVacuumOptions.batchSize
      const batchWait = options.batchWait || defaultVacuumOptions.batchWait
      const index = this._wasm

      index.vacuumBegin()
      while (index === this._wasm && index.__wbg_ptr !== 0) {
        const processed = index.vacuumStep(batchSize)
        if (processed < batchSize) break
        await wait(batchWait)
      }
      if (index === this._wasm && index.__wbg_ptr !== 0) index.vacuumEnd(initialDirtCount)
    }

    // Make the next lines always async, so they execute after this function returns
    await null

    this._currentVacuum = this._enqueuedVacuum
    this._enqueuedVacuum = null
  }

  vacuumConditionsMet (conditions) {
    if (conditions == null) { return true }

    let { minDirtCount, minDirtFactor } = conditions
    minDirtCount = minDirtCount || defaultAutoVacuumOptions.minDirtCount
    minDirtFactor = minDirtFactor || defaultAutoVacuumOptions.minDirtFactor

    return this.dirtCount >= minDirtCount && this.dirtFactor >= minDirtFactor
  }

  /** Whether a vacuum is in progress. */
  get isVacuuming () {
    return this._currentVacuum != null
  }

  /** Number of discarded documents not yet vacuumed. */
  get dirtCount () {
    return this._wasm.dirtCount()
  }

  /** `dirtCount / (1 + documentCount + dirtCount)`, between 0 and 1. */
  get dirtFactor () {
    const dirt = this.dirtCount
    return dirt / (1 + this.documentCount + dirt)
  }

  /** Whether a document with the given ID is in the index. */
  has (id) {
    return this._idToShortId.has(id)
  }

  /** The stored fields of the document with the given ID. */
  getStoredFields (id) {
    const shortId = this._idToShortId.get(id)

    if (shortId == null) { return undefined }

    return this._stored[shortId]
  }

  /**
   * Searches the index. `query` is a string, a query combination object, or
   * {@link LiteSearch.wildcard}.
   */
  search (query, searchOptions = {}) {
    const { searchOptions: globalSearchOptions } = this._options
    const searchOptionsWithDefaults = { ...globalSearchOptions, ...searchOptions }

    const plan = new Plan()
    this._plan(plan, query, searchOptions)
    // If it's a wildcard query, and no document boost is applied, skip sorting
    // the results, as all results have the same score of 1
    const sort = !(query === LiteSearch.wildcard && searchOptionsWithDefaults.boostDocument == null)
    const units = writePlan(plan.nums, plan.strings)
    const count = this._wasm.search(plan.nums.length, units, sort, this._boostCaller(plan.boosters))
    if (count === 0) return []

    const results = new Array(count)
    const { u32, f64 } = memory()
    const layout = this._wasm.outLayout() >>> 2
    let p = u32[layout] >>> 2
    const scoreAt = u32[layout + 2] >>> 3
    const strings = this._outputStrings(plan.strings, layout)
    const fieldNames = plan.fieldNames
    const ids = this._ids
    const stored = this._stored

    // Build every result before running any user code (the filter), which
    // could call into the index and overwrite the output.
    for (let i = 0; i < count; i++) {
      const shortId = u32[p++]
      const queryTermCount = u32[p++]
      const queryTerms = new Array(queryTermCount)
      for (let j = 0; j < queryTermCount; j++) queryTerms[j] = strings[u32[p++]]
      const matchCount = u32[p++]
      const terms = new Array(matchCount)
      const match = {}
      for (let j = 0; j < matchCount; j++) {
        const term = strings[u32[p++]]
        const fieldCount = u32[p++]
        const matchFields = new Array(fieldCount)
        for (let k = 0; k < fieldCount; k++) matchFields[k] = fieldNames[u32[p++]]
        terms[j] = term
        setMatch(match, term, matchFields)
      }
      const result = { id: ids[shortId], score: f64[scoreAt + i], terms, queryTerms, match }
      const storedFields = stored[shortId]
      if (storedFields !== undefined) Object.assign(result, storedFields)
      results[i] = result
    }

    const filter = searchOptionsWithDefaults.filter
    if (filter == null) return results
    const filtered = []
    for (const result of results) {
      if (filter(result)) filtered.push(result)
    }
    return filtered
  }

  /**
   * The strings results refer to: the plan's terms (known here), then the
   * terms found by prefix and fuzzy matching, read from linear memory.
   */
  _outputStrings (known, layout) {
    const { u8, u16, u32 } = memory()
    const lensCount = u32[layout + 7]
    if (lensCount === 0) return known
    const strings = known.slice()
    const lensAt = u32[layout + 6] >>> 2
    const at = u32[layout + 4]
    const length = u32[layout + 5]
    if (u32[layout + 8] === 1) {
      // UTF-8 (well-formed strings): one decode, then slices.
      const joined = utf8.decode(u8.subarray(at, at + length))
      let offset = 0
      for (let i = 0; i < lensCount; i++) {
        const len = u32[lensAt + i]
        strings.push(joined.slice(offset, offset + len))
        offset += len
      }
    } else {
      // UTF-16 code units (some string has a lone surrogate): exact.
      let offset = at >>> 1
      for (let i = 0; i < lensCount; i++) {
        const len = u32[lensAt + i]
        let s = ''
        for (let j = 0; j < len; j += 4096) {
          s += String.fromCharCode.apply(null, u16.subarray(offset + j, offset + Math.min(len, j + 4096)))
        }
        strings.push(s)
        offset += len
      }
    }
    return strings
  }

  /** Suggestions for completing the given query, for auto-completion. */
  autoSuggest (queryString, options = {}) {
    options = { ...this._options.autoSuggestOptions, ...options }

    if ({ ...this._options.searchOptions, ...options }.filter != null) {
      return this._autoSuggestFiltered(queryString, options)
    }

    const plan = new Plan()
    this._plan(plan, queryString, options)
    const units = writePlan(plan.nums, plan.strings)
    const count = this._wasm.suggest(plan.nums.length, units, this._boostCaller(plan.boosters))
    const results = new Array(count)
    if (count === 0) return results

    const { u32, f64 } = memory()
    const layout = this._wasm.outLayout() >>> 2
    let p = u32[layout] >>> 2
    const scoreAt = u32[layout + 2] >>> 3
    const strings = this._outputStrings(plan.strings, layout)
    for (let i = 0; i < count; i++) {
      const termCount = u32[p++]
      const terms = new Array(termCount)
      for (let j = 0; j < termCount; j++) terms[j] = strings[u32[p++]]
      results[i] = { suggestion: terms.join(' '), terms, score: f64[scoreAt + i] }
    }
    return results
  }

  _autoSuggestFiltered (queryString, options) {
    const suggestions = new Map()

    for (const { score, terms } of this.search(queryString, options)) {
      const phrase = terms.join(' ')
      const suggestion = suggestions.get(phrase)
      if (suggestion != null) {
        suggestion.score += score
        suggestion.count += 1
      } else {
        suggestions.set(phrase, { score, terms, count: 1 })
      }
    }

    const results = []
    for (const [suggestion, { score, terms, count }] of suggestions) {
      results.push({ suggestion, terms, score: score / count })
    }

    results.sort(byScore)
    return results
  }

  /** Number of documents in the index. */
  get documentCount () {
    return this._wasm.documentCount()
  }

  /** Number of distinct terms in the index. */
  get termCount () {
    return this._wasm.termCount()
  }

  /**
   * Loads an index serialized with `JSON.stringify(index)`, by LiteSearch or
   * MiniSearch. `options` must be the ones used to create the index.
   */
  static loadJSON (json, options) {
    if (options == null) {
      throw new Error('MiniSearch: loadJSON should be given the same options used when serializing the index')
    }
    if (this.loadJS !== LiteSearch.loadJS) {
      // A subclass customized loadJS: go through it.
      return this.loadJS(JSON.parse(json), options)
    }
    return this._load(new this(options), json)
  }

  /**
   * Async version of {@link LiteSearch.loadJSON}: parses the index in
   * batches, yielding to the event loop between them.
   */
  static async loadJSONAsync (json, options) {
    if (options == null) {
      throw new Error('MiniSearch: loadJSON should be given the same options used when serializing the index')
    }
    if (this.loadJSAsync !== LiteSearch.loadJSAsync) {
      return this.loadJSAsync(JSON.parse(json), options)
    }
    return this._loadAsync(new this(options), json)
  }

  /** Returns the default value of an option. */
  static getDefault (optionName) {
    if (Object.prototype.hasOwnProperty.call(defaultOptions, optionName)) {
      return getOwnProperty(defaultOptions, optionName)
    } else {
      throw new Error(`MiniSearch: unknown option "${optionName}"`)
    }
  }

  /**
   * Loads an index from the object returned by `index.toJSON()` (already
   * parsed JSON).
   */
  static loadJS (js, options) {
    return this._load(new this(options), JSON.stringify(js))
  }

  /** Async version of {@link LiteSearch.loadJS}. */
  static async loadJSAsync (js, options) {
    return this._loadAsync(new this(options), JSON.stringify(js))
  }

  static _load (liteSearch, json) {
    const loader = startLoad(json)
    releaseInput()
    try {
      while (!loader.step(0xFFFFFFFF)) { /* parse everything at once */ }
      liteSearch._restore(loader.finish())
    } finally {
      loader.free()
    }
    return liteSearch
  }

  static async _loadAsync (liteSearch, json) {
    const loader = startLoad(json)
    releaseInput()
    try {
      while (!loader.step(LOAD_BATCH)) await wait(0)
      liteSearch._restore(loader.finish())
    } finally {
      loader.free()
    }
    return liteSearch
  }

  _restore (index) {
    try {
      const parse = (json) => json == null ? undefined : JSON.parse(json)
      const documentIds = parse(index.takeDocumentIds()) || {}
      const fieldIds = parse(index.takeFieldIds()) || {}
      const storedFields = parse(index.takeStoredFields()) || {}

      for (const id of Object.values(fieldIds)) {
        if (!Number.isInteger(id) || id < 0 || id >= MAX_FIELDS) {
          throw new Error('LiteSearch: invalid serialized index: invalid field ID')
        }
      }

      const ids = []
      const idToShortId = new Map()
      const live = []
      for (const key of Object.keys(documentIds)) {
        const shortId = parseInt(key, 10)
        if (!(shortId >= 0 && shortId < 2 ** 31)) {
          throw new Error('LiteSearch: invalid serialized index: invalid document ID')
        }
        ids[shortId] = documentIds[key]
        idToShortId.set(documentIds[key], shortId)
        live.push(shortId)
      }
      const stored = []
      for (const key of Object.keys(storedFields)) {
        const shortId = parseInt(key, 10)
        if (shortId >= 0 && shortId < 2 ** 31) stored[shortId] = storedFields[key]
      }
      index.setLive(Uint32Array.from(live))

      this._wasm.free()
      this._wasm = index
      this._ids = ids
      this._stored = stored
      this._idToShortId = idToShortId
      this._fieldIds = fieldIds
    } catch (error) {
      index.free()
      throw error
    }
  }

  /** Builds the query plan executed by the Rust engine. */
  _plan (plan, query, searchOptions) {
    if (query === LiteSearch.wildcard) {
      const options = { ...this._options.searchOptions, ...searchOptions }
      plan.nums.push(0, plan.booster(options.boostDocument))
      return
    }

    if (typeof query !== 'string') {
      const options = { ...searchOptions, ...query, queries: undefined }
      const queries = query.queries
      plan.nums.push(2, 0, queries.length)
      const opAt = plan.nums.length - 2
      for (const subquery of queries) this._plan(plan, subquery, options)
      plan.nums[opAt] = operatorCode(options.combineWith, queries.length)
      return
    }

    const { tokenize, processTerm, searchOptions: globalSearchOptions } = this._options
    const options = { tokenize, processTerm, ...globalSearchOptions, ...searchOptions }
    const { tokenize: searchTokenize, processTerm: searchProcessTerm } = options
    const terms = searchTokenize(query)
      .flatMap((term) => searchProcessTerm(term))
      .filter((term) => !!term)
    const specs = terms.map(termToQuerySpec(options))

    const nums = plan.nums
    nums.push(1, operatorCode(options.combineWith, specs.length), specs.length)
    for (const { term, fuzzy, prefix, termBoost } of specs) {
      plan.term(String(term))
      nums.push(fuzzy ? (fuzzy === true ? 0.2 : Number(fuzzy)) : 0, prefix === true ? 1 : 0, Number(termBoost))
    }
    this._termOptions(plan, options)
  }

  _termOptions (plan, options) {
    const fieldList = options.fields || this._options.fields
    const { boost, weights, maxFuzzy, bm25, boostDocument } = options

    const boosts = {}
    for (const field of fieldList) {
      const value = getOwnProperty(boost, field) || 1
      if (field === '__proto__') {
        Object.defineProperty(boosts, field, { value, enumerable: true, writable: true, configurable: true })
      } else {
        boosts[field] = value
      }
    }
    const names = Object.keys(boosts)
    const nums = plan.nums
    nums.push(names.length)
    for (const name of names) {
      const id = getOwnProperty(this._fieldIds, name)
      nums.push(plan.fieldName(name), Number.isInteger(id) && id >= 0 && id < MAX_FIELDS ? id : -1, Number(boosts[name]))
    }
    const { fuzzy: fuzzyWeight, prefix: prefixWeight } = { ...defaultSearchOptions.weights, ...weights }
    const { k, b, d } = bm25 || {}
    nums.push(Number(fuzzyWeight), Number(prefixWeight), Number(maxFuzzy), Number(k), Number(b), Number(d), plan.booster(boostDocument))
  }

  _boostCaller (boosters) {
    if (boosters.length === 0) return undefined
    const ids = this._ids
    const stored = this._stored
    return (i, shortId, term) => {
      const value = boosters[i](ids[shortId], term === null ? '' : term, stored[shortId])
      // Wildcard queries use the raw value as the score; term matches skip the
      // document when the boost is falsy.
      if (term === null) return Number(value)
      return value ? Number(value) : null
    }
  }

  /**
   * Allows serialization of the index to JSON, e.g. `JSON.stringify(index)`.
   * The format is the same as MiniSearch's.
   */
  toJSON () {
    const parts = JSON.parse(this._wasm.toJSONParts())
    const documentIds = {}
    const storedFields = {}
    for (let i = 0; i < this._ids.length; i++) {
      if (this._ids[i] !== undefined) documentIds[i] = this._ids[i]
    }
    for (let i = 0; i < this._stored.length; i++) {
      if (this._stored[i] !== undefined) storedFields[i] = this._stored[i]
    }
    return {
      documentCount: this.documentCount,
      nextId: this._wasm.nextId(),
      documentIds,
      fieldIds: this._fieldIds,
      fieldLength: parts.fieldLength,
      averageFieldLength: Array.from(this._wasm.averageFieldLength(), (n) => Number.isNaN(n) ? null : n),
      storedFields,
      dirtCount: this.dirtCount,
      index: parts.index,
      serializationVersion: 2
    }
  }

  warnDocumentChanged (shortDocumentId, fieldId, term) {
    for (const fieldName of Object.keys(this._fieldIds)) {
      if (this._fieldIds[fieldName] === fieldId) {
        this._options.logger('warn', `MiniSearch: document with ID ${this._ids[shortDocumentId]} has changed before removal: term "${term}" was not present in field "${fieldName}". Removing a document after it has changed can corrupt the index!`, 'version_conflict')
        return
      }
    }
  }

  addFields (fields) {
    for (let i = 0; i < fields.length; i++) {
      this._fieldIds[fields[i]] = i
    }
  }

  saveStoredFields (documentId, doc) {
    const { storeFields, extractField } = this._options
    if (storeFields == null || storeFields.length === 0) { return }

    let documentFields = this._stored[documentId]
    if (documentFields === undefined) this._stored[documentId] = documentFields = {}

    for (const fieldName of storeFields) {
      const fieldValue = extractField(doc, fieldName)
      if (fieldValue !== undefined) documentFields[fieldName] = fieldValue
    }
  }
}

/**
 * The special wildcard symbol that can be passed to {@link LiteSearch#search}
 * to match all documents.
 */
LiteSearch.wildcard = Symbol('*')

if (typeof Symbol.dispose === 'symbol') {
  LiteSearch.prototype[Symbol.dispose] = LiteSearch.prototype.free
}

export { LiteSearch }
