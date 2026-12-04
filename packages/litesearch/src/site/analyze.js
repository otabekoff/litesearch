// Text analysis of the site search, identical to the Rust builder's
// (crates/litesearch/src/site/analyze.rs): see the documentation there. The
// two are tested against each other on real text.

const WORD = /[\p{L}\p{N}\p{M}]/u
const ALPHABETIC = /\p{Alphabetic}/u
const APOSTROPHES = /['‘’ʻʼ`´]/g
const ASCII = /^[\x00-\x7f]*$/

/** Whether the code point `cp` is an apostrophe of Uzbek text. */
const isApostrophe = (cp) =>
  cp === 0x27 || cp === 0x2018 || cp === 0x2019 || cp === 0x2bb || cp === 0x2bc || cp === 0x60 || cp === 0xb4

/** Whether the code point `cp` is a word character (letter, number, mark). */
const isWord = (cp) => {
  if (cp < 0x80) return (cp >= 0x30 && cp <= 0x39) || (cp >= 0x41 && cp <= 0x5a) || (cp >= 0x61 && cp <= 0x7a)
  return !isApostrophe(cp) && WORD.test(String.fromCodePoint(cp))
}

/**
 * Calls `f(start, end)` with the range (UTF-16 indexes) of every token of
 * `text`.
 */
export function tokens (text, f) {
  const n = text.length
  let i = 0
  while (i < n) {
    const cp = text.codePointAt(i)
    const len = cp > 0xffff ? 2 : 1
    if (!isWord(cp)) { i += len; continue }
    const start = i
    let end = i + len
    let count = 1
    i = end
    while (i < n) {
      const c = text.codePointAt(i)
      if (isWord(c)) {
        end = i + (c > 0xffff ? 2 : 1)
        count++
        i = end
      } else if (isApostrophe(c) && i + 1 < n && isWord(text.codePointAt(i + 1))) {
        end = i + 1
        i = end
      } else {
        break
      }
    }
    // c++, c#, f#
    if (count === 1 && ALPHABETIC.test(String.fromCodePoint(cp))) {
      const after = (k) => k >= n || !isWord(text.codePointAt(k))
      if (text.startsWith('++', end) && after(end + 2)) {
        end += 2
      } else if (text[end] === '#' && after(end + 1)) {
        end += 1
      }
    }
    f(start, end)
    i = Math.max(i, end)
  }
}

/** The terms of `text`. */
export function terms (text) {
  const out = []
  tokens(text, (s, e) => out.push(normalize(text.slice(s, e))))
  return out
}

const CYRILLIC = {
  а: 'a', б: 'b', в: 'v', г: 'g', д: 'd', е: 'e', ё: 'yo', ж: 'j', з: 'z', и: 'i', й: 'y', к: 'k', л: 'l', м: 'm',
  н: 'n', о: 'o', п: 'p', р: 'r', с: 's', т: 't', у: 'u', ф: 'f', х: 'x', ц: 's', ч: 'ch', ш: 'sh', щ: 'sh', ъ: '',
  ь: '', ы: 'i', э: 'e', ю: 'yu', я: 'ya', ў: 'o', қ: 'q', ғ: 'g', ҳ: 'h'
}

/**
 * The term of a token: without apostrophes, lowercase, Cyrillic
 * transliterated to Uzbek Latin.
 */
export function normalize (token) {
  const lower = token.replace(APOSTROPHES, '').toLowerCase()
  if (ASCII.test(lower)) return lower
  let out = ''
  let first = true
  for (const c of lower) {
    if (first && c === 'е') out += 'ye'
    else out += CYRILLIC[c] ?? c
    first = false
  }
  return out
}

/** Uzbek suffixes, longest first (see analyze.rs). */
export const SUFFIXES = [
  'gacha', 'moqda', 'yapti', 'ingiz', 'dagi', 'imiz', 'lari', 'ning', 'ngiz', 'dan', 'tan', 'lar', 'lik', 'siz', 'chi',
  'miz', 'ing', 'ish', 'moq', 'gan', 'adi', 'dek', 'cha', 'ga', 'ka', 'qa', 'da', 'ta', 'ni', 'im', 'si', 'li', 'ib',
  'di', 'i'
]
const MIN_STEM = 3
const charCount = (s) => { let n = 0; for (const _ of s) n++; return n }

/** The successive forms of `term` with its suffixes removed one at a time. */
export function stripForms (term) {
  const forms = []
  let current = term
  for (let step = 0; step < 4; step++) {
    const chars = charCount(current)
    const suffix = SUFFIXES.find((s) => current.endsWith(s) && chars >= MIN_STEM + s.length)
    if (!suffix) break
    current = current.slice(0, current.length - suffix.length)
    forms.push(current)
  }
  return forms
}

const RU_TO_EN = {
  й: 'q', ц: 'w', у: 'e', к: 'r', е: 't', н: 'y', г: 'u', ш: 'i', щ: 'o', з: 'p', х: '[', ъ: ']', ф: 'a', ы: 's',
  в: 'd', а: 'f', п: 'g', р: 'h', о: 'j', л: 'k', д: 'l', ж: ';', э: "'", я: 'z', ч: 'x', с: 'c', м: 'v', и: 'b',
  т: 'n', ь: 'm', б: ',', ю: '.', ё: '`'
}

/**
 * `text` typed with a Russian keyboard layout instead of an English one:
 * "сщтыщду" → "console". Null if it has no Cyrillic letters.
 */
export function swapLayout (text) {
  let changed = false
  let out = ''
  for (const c of text.toLowerCase()) {
    const latin = RU_TO_EN[c]
    if (latin !== undefined) { changed = true; out += latin } else out += c
  }
  return changed ? out : null
}
