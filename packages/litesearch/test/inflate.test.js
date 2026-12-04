// The DEFLATE decoder used to decompress the embedded module in browsers must
// agree with zlib on every kind of block: stored, fixed and dynamic Huffman.

import { deflateRawSync } from 'node:zlib'
import { inflateRaw } from '../src/inflate.js'
import { wasmBase64, wasmSize } from '../wasm/litesearch_wasm_bytes.js'

const rng = (seed) => () => {
  seed |= 0; seed = seed + 0x6D2B79F5 | 0
  let t = Math.imul(seed ^ seed >>> 15, 1 | seed)
  t = t + Math.imul(t ^ t >>> 7, 61 | t) ^ t
  return ((t ^ t >>> 14) >>> 0) / 4294967296
}

describe('inflateRaw', () => {
  it('reproduces the embedded WebAssembly module', () => {
    const bytes = inflateRaw(new Uint8Array(Buffer.from(wasmBase64, 'base64')), wasmSize)
    expect(Array.from(bytes.subarray(0, 4))).toEqual([0x00, 0x61, 0x73, 0x6d]) // "\0asm"
    expect(WebAssembly.validate(bytes)).toBe(true)
  })

  it('agrees with zlib on random data, at every level', () => {
    const r = rng(3)
    for (let round = 0; round < 60; round++) {
      const size = Math.floor(r() * (round < 30 ? 300 : 100000))
      const alphabet = 1 + Math.floor(r() * 255)
      const data = new Uint8Array(size)
      for (let i = 0; i < size; i++) {
        // Mix random bytes with repeats, so both literals and matches occur.
        data[i] = r() < 0.5 && i > 10 ? data[i - 1 - Math.floor(r() * 10)] : Math.floor(r() * alphabet)
      }
      for (const level of [0, 1, 6, 9]) {
        const compressed = deflateRawSync(data, { level })
        expect(Buffer.from(inflateRaw(compressed, size)).equals(Buffer.from(data))).toBe(true)
      }
    }
  })

  it('rejects truncated input with an error', () => {
    const compressed = deflateRawSync(Buffer.from('hello hello hello hello world'.repeat(50)))
    expect(() => inflateRaw(compressed.subarray(0, compressed.length >> 1), 1450)).toThrow('corrupt')
  })
})
