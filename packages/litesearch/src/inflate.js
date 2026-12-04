// A small raw DEFLATE (RFC 1951) decoder, after zlib's reference decoder
// puff.c. The WebAssembly module is embedded deflate-compressed (25 KB less to
// download), and browsers offer no synchronous built-in decompression; this
// keeps `new LiteSearch()` synchronous. The build verifies that it reproduces
// the module byte for byte.

const LEN_BASE = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258]
const LEN_EXTRA = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0]
const DIST_BASE = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577]
const DIST_EXTRA = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13]
const CODE_ORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15]

/** A canonical Huffman code: symbol counts per length, and symbols. */
function huffman (lengths, n) {
  const count = new Uint16Array(16)
  const offsets = new Uint16Array(16)
  const symbols = new Uint16Array(n)
  for (let i = 0; i < n; i++) count[lengths[i]]++
  count[0] = 0
  for (let len = 1; len < 15; len++) offsets[len + 1] = offsets[len] + count[len]
  for (let i = 0; i < n; i++) if (lengths[i] !== 0) symbols[offsets[lengths[i]]++] = i
  return { count, symbols }
}

/**
 * Decompresses raw DEFLATE data whose decompressed size is `size`.
 * @param {Uint8Array} input
 * @param {number} size
 * @returns {Uint8Array}
 */
export function inflateRaw (input, size) {
  const out = new Uint8Array(size)
  let outPos = 0
  let inPos = 0
  let bitBuffer = 0
  let bitCount = 0

  const bits = (n) => {
    while (bitCount < n) {
      if (inPos >= input.length) throw new Error('LiteSearch: corrupt embedded module')
      bitBuffer |= input[inPos++] << bitCount
      bitCount += 8
    }
    const value = bitBuffer & ((1 << n) - 1)
    bitBuffer >>>= n
    bitCount -= n
    return value
  }

  const decode = (h) => {
    let code = 0
    let first = 0
    let index = 0
    for (let len = 1; len <= 15; len++) {
      code |= bits(1)
      const count = h.count[len]
      if (code - count < first) return h.symbols[index + (code - first)]
      index += count
      first = (first + count) << 1
      code <<= 1
    }
    throw new Error('LiteSearch: corrupt embedded module')
  }

  const codes = (lengthCode, distanceCode) => {
    for (;;) {
      let symbol = decode(lengthCode)
      if (symbol < 256) {
        out[outPos++] = symbol
      } else if (symbol === 256) {
        return
      } else {
        symbol -= 257
        const length = LEN_BASE[symbol] + bits(LEN_EXTRA[symbol])
        const d = decode(distanceCode)
        const distance = DIST_BASE[d] + bits(DIST_EXTRA[d])
        for (let i = 0; i < length; i++, outPos++) out[outPos] = out[outPos - distance]
      }
    }
  }

  let fixed = null
  let last
  do {
    last = bits(1)
    const type = bits(2)
    if (type === 0) {
      // Stored block: skip to a byte boundary, then copy.
      bitBuffer = 0
      bitCount = 0
      const length = input[inPos] | (input[inPos + 1] << 8)
      inPos += 4
      out.set(input.subarray(inPos, inPos + length), outPos)
      inPos += length
      outPos += length
    } else if (type === 1) {
      if (fixed === null) {
        const lengths = new Uint8Array(288)
        lengths.fill(8, 0, 144)
        lengths.fill(9, 144, 256)
        lengths.fill(7, 256, 280)
        lengths.fill(8, 280, 288)
        fixed = [huffman(lengths, 288), huffman(new Uint8Array(30).fill(5), 30)]
      }
      codes(fixed[0], fixed[1])
    } else if (type === 2) {
      const nLength = bits(5) + 257
      const nDistance = bits(5) + 1
      const nCode = bits(4) + 4
      const lengths = new Uint8Array(320)
      for (let i = 0; i < nCode; i++) lengths[CODE_ORDER[i]] = bits(3)
      const lengthsCode = huffman(lengths, 19)
      lengths.fill(0)
      for (let i = 0; i < nLength + nDistance;) {
        const symbol = decode(lengthsCode)
        if (symbol < 16) {
          lengths[i++] = symbol
        } else {
          let value = 0
          let repeat
          if (symbol === 16) {
            value = lengths[i - 1]
            repeat = 3 + bits(2)
          } else if (symbol === 17) {
            repeat = 3 + bits(3)
          } else {
            repeat = 11 + bits(7)
          }
          while (repeat--) lengths[i++] = value
        }
      }
      codes(huffman(lengths, nLength), huffman(lengths.subarray(nLength), nDistance))
    } else {
      throw new Error('LiteSearch: corrupt embedded module')
    }
  } while (!last)

  return out
}
