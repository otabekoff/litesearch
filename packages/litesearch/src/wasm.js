// Loads the LiteSearch WebAssembly module, and moves data in and out of its
// memory.
//
// The module is embedded in the package (base64), so LiteSearch works in Node,
// browsers, workers and bundlers (Vite, VitePress, webpack…) with no extra
// files to serve and no async setup: like MiniSearch, `new LiteSearch()` is
// synchronous. The first instance compiles the module synchronously. To compile
// it off the main thread ahead of time instead, `await LiteSearch.init()` first.

import { initSync, inputBuffer, releaseInput, WasmIndex, WasmLoader, WasmTree } from '../wasm/litesearch_wasm.js'
import { wasmBase64, wasmSize } from '../wasm/litesearch_wasm_bytes.js'
import { inflateRaw } from './inflate.js'

let ready = false
let pending = null
let exports = null

function decodeBase64 (base64) {
  if (typeof Uint8Array.fromBase64 === 'function') return Uint8Array.fromBase64(base64)
  if (typeof Buffer === 'function') return new Uint8Array(Buffer.from(base64, 'base64'))
  const binary = atob(base64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
  return bytes
}

/** The module's bytes, decompressed synchronously. */
function moduleBytes () {
  const deflated = decodeBase64(wasmBase64)
  // Node's zlib when it can be reached synchronously, else the JS decoder.
  const zlib = typeof process === 'object' && typeof process.getBuiltinModule === 'function'
    ? process.getBuiltinModule('node:zlib')
    : null
  if (zlib) return new Uint8Array(zlib.inflateRawSync(deflated))
  return inflateRaw(deflated, wasmSize)
}

/** The module's bytes, decompressed natively where possible. */
async function moduleBytesAsync () {
  if (typeof DecompressionStream === 'function') {
    try {
      const stream = new Blob([decodeBase64(wasmBase64)]).stream().pipeThrough(new DecompressionStream('deflate-raw'))
      return new Uint8Array(await new Response(stream).arrayBuffer())
    } catch {}
  }
  return moduleBytes()
}

/** Instantiates the module synchronously if it is not ready yet. */
export function ensureWasm () {
  if (ready) return
  exports = initSync({ module: moduleBytes() })
  ready = true
}

/**
 * Compiles and instantiates the module asynchronously. Optional: useful in
 * browsers to keep compilation off the main thread.
 */
export function init () {
  if (ready) return Promise.resolve()
  if (pending == null) {
    pending = moduleBytesAsync().then((bytes) => WebAssembly.compile(bytes)).then((module) => {
      if (!ready) {
        exports = initSync({ module })
        ready = true
      }
    })
  }
  return pending
}

/** Bytes of WebAssembly linear memory in use by LiteSearch (0 before init). */
export function wasmMemorySize () {
  return exports ? exports.memory.buffer.byteLength : 0
}

// Views over the whole linear memory, rebuilt only when it grows.
let viewBuffer = null
const views = { u8: null, u16: null, u32: null, f64: null }

/** Typed-array views of linear memory (valid until the next call into it). */
export function memory () {
  const buffer = exports.memory.buffer
  if (buffer !== viewBuffer) {
    viewBuffer = buffer
    views.u8 = new Uint8Array(buffer)
    views.u16 = new Uint16Array(buffer)
    views.u32 = new Uint32Array(buffer)
    views.f64 = new Float64Array(buffer)
  }
  return views
}

const encoder = new TextEncoder()
const align8 = (n) => (n + 7) & ~7

const isWellFormed = typeof String.prototype.isWellFormed === 'function'
  ? (s) => s.isWellFormed()
  : (s) => !/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?:^|[^\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(s)

/**
 * Encodes each UTF-16 code unit of `s` separately (CESU-8), which keeps lone
 * surrogates exactly. Returns the number of bytes written.
 */
function encodeCesu (s, u8, at) {
  let o = at
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i)
    if (c < 0x80) {
      u8[o++] = c
    } else if (c < 0x800) {
      u8[o++] = 0xC0 | (c >> 6)
      u8[o++] = 0x80 | (c & 0x3F)
    } else {
      u8[o++] = 0xE0 | (c >> 12)
      u8[o++] = 0x80 | ((c >> 6) & 0x3F)
      u8[o++] = 0x80 | (c & 0x3F)
    }
  }
  return o - at
}

/**
 * Writes `header` (numbers, as u32) and then `text` (encoded, at the next
 * 8-byte boundary) into the shared input buffer. Returns the text's length in
 * bytes.
 */
export function writeInput (header, text) {
  const textAt = align8(header.length * 4)
  let ptr
  let written = 0
  if (isWellFormed(text)) {
    // Guess the encoded size, and grow if the text turns out to need more.
    let capacity = text.length + (text.length >> 2) + 16
    ptr = inputBuffer(textAt + capacity)
    let read = 0
    for (;;) {
      const { u8 } = memory()
      const target = u8.subarray(ptr + textAt + written, ptr + textAt + capacity)
      const r = encoder.encodeInto(read === 0 ? text : text.slice(read), target)
      read += r.read
      written += r.written
      if (read >= text.length) break
      capacity = written + (text.length - read) * 3 + 16
      ptr = inputBuffer(textAt + capacity)
    }
  } else {
    // Lone surrogates (malformed text): encode them exactly, as CESU-8.
    ptr = inputBuffer(textAt + text.length * 3 + 16)
    written = encodeCesu(text, memory().u8, ptr + textAt)
  }
  memory().u32.set(header, ptr >>> 2)
  return written
}

/**
 * Writes a query plan into the input buffer: `nums` as f64, then the code
 * units of `strings` at the next 8-byte boundary. Returns the number of code
 * units.
 */
export function writePlan (nums, strings) {
  let units = 0
  for (let i = 0; i < strings.length; i++) units += strings[i].length
  const unitsAt = align8(nums.length * 8)
  const ptr = inputBuffer(unitsAt + units * 2 + 8)
  const { f64, u16 } = memory()
  f64.set(nums, ptr >>> 3)
  let o = (ptr + unitsAt) >>> 1
  for (let i = 0; i < strings.length; i++) {
    const s = strings[i]
    for (let j = 0; j < s.length; j++) u16[o++] = s.charCodeAt(j)
  }
  return units
}

/** Starts loading a serialized index (JSON string) into a WasmLoader. */
export function startLoad (json) {
  return new WasmLoader(writeInput([], String(json)))
}

export { releaseInput, WasmIndex, WasmLoader, WasmTree }
