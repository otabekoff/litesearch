import { describe, it, expect } from 'vitest'
import fc from 'fast-check'
import { SiteSearch, urlReader, terms, stripForms, swapLayout, normalize } from '../src/site/index.js'
import { buildPack, builderTerms, builderStripForms, extractPage } from '../src/site/build.js'

const page = (title, sections) => `<!doctype html><html lang="uz"><head><title>${title} | Sayt</title></head><body>
<nav>Menyu</nav><div class="vp-doc"><h1 id="top">${title}<a class="header-anchor" href="#top">#</a></h1>
${sections.map(([id, h, text, code]) => `<h2 id="${id}">${h}</h2><p>${text}</p>${code ? `<div class="language-js"><span class="lang">js</span><pre><code>${code}</code></pre></div>` : ''}`).join('\n')}
</div><footer>Footer</footer></body></html>`

const pages = [
  { url: '/js/ozgaruvchilar', html: page("O'zgaruvchilar", [
    ['let', 'let kalit so‘zi', "O'zgaruvchi let bilan e'lon qilinadi. O'zgaruvchilarning qiymati o'zgaradi.", 'let x = 1'],
    ['const', 'const', "Doimiy o'zgaruvchilar const bilan yoziladi."]
  ]) },
  { url: '/js/massivlar', html: page('Massivlar', [
    ['metodlar', 'Massiv metodlari', 'Massivlarning ko‘plab metodlari bor: push, pop, map.', 'arr.map(x => x * 2)'],
    ['saralash', 'Saralash', 'Massivni sort metodi bilan saralash mumkin.']
  ]) },
  { url: '/js/hodisalar', html: page('Hodisalar', [
    ['addeventlistener', 'addEventListener', 'Hodisa tinglovchisini qo‘shish: element.addEventListener("click", f).', 'btn.addEventListener("click", onClick)']
  ]) },
  { url: '/js/console', html: page('Console', [
    ['log', 'console.log', 'console.log() xabar chiqaradi.']
  ]) },
  { url: '/cpp/klasslar', html: page('C++ klasslar', [
    ['klass', 'Klass', 'C++ da klass class kalit so‘zi bilan yoziladi.']
  ]) }
]

const pack = buildPack(pages, { preset: 'vitepress' })
const open = (options) => SiteSearch.open(pack, options)
const urls = async (search, q, options) => {
  const { results } = await search.search(q, options)
  return Promise.all(results.map((r) => r.data().then((d) => d.url)))
}

describe('analyzer', () => {
  it('matches the Rust builder on real text', () => {
    for (const { html } of pages) {
      const text = html.replace(/<[^>]+>/g, ' ')
      expect(terms(text)).toEqual(builderTerms(text))
    }
  })

  it('matches the Rust builder on any text', () => {
    const chars = [
      ...'aAzZ09 _-+#.,;:!?()[]{}<>/\\"\n\t', "'", '‘', '’', 'ʻ', 'ʼ', '`', '´', 'ЕеЁёЎўҚқҒғҲҳЦцЬьЪъ', 'ΣσςΑ', 'İıẞß',
      'ǅ', '́', ' ', ' ', '😀', '𐐀', '中文', 'ـ', '٣', 'Ⅻ', 'ʰ', '\ud800'
    ]
    fc.assert(fc.property(fc.array(fc.constantFrom(...chars), { maxLength: 40 }), (parts) => {
      const text = parts.join('')
      expect(terms(text)).toEqual(builderTerms(text))
    }), { numRuns: 3000 })
  })

  it('strips suffixes like the Rust builder', () => {
    for (const t of ['massivlarning', 'funksiyalar', 'kitobi', 'olma', 'da', 'o‘zgaruvchilarimizdan', 'string']) {
      expect(stripForms(normalize(t))).toEqual(builderStripForms(normalize(t)))
    }
  })

  it('normalizes Uzbek text', () => {
    expect(terms("O'zgaruvchi o‘zgaruvchi ozgaruvchi Ўзгарувчи")).toEqual(['ozgaruvchi', 'ozgaruvchi', 'ozgaruvchi', 'ozgaruvchi'])
    expect(terms('C++ va C#, c+d')).toEqual(['c++', 'va', 'c#', 'c', 'd'])
    expect(swapLayout('сщтыщду')).toBe('console')
    expect(swapLayout('console')).toBe(null)
  })
})

describe('extractPage', () => {
  it('reads VitePress pages', () => {
    const p = extractPage(pages[0].html, { preset: 'vitepress' })
    expect(p.title).toBe("O'zgaruvchilar")
    expect(p.sections.map((s) => s.anchor)).toEqual(['top', 'let', 'const'])
    expect(p.sections[1].code).toBe('let x = 1')
    expect(p.sections[1].text).not.toContain('js')
    expect(extractPage('<body><p>x</p></body>', { preset: 'vitepress' })).toBe(null)
  })
})

describe('SiteSearch', () => {
  it('finds sections, with every spelling', async () => {
    const s = await open()
    expect(s.pageCount).toBe(5)
    for (const q of ["o'zgaruvchi", 'o‘zgaruvchi', 'ozgaruvchi', 'Ўзгарувчи', "o'zgaruvhci", 'ozgaruvchilarimiz']) {
      expect((await urls(s, q))[0], q).toMatch(/^\/js\/ozgaruvchilar#/)
    }
  })

  it('finds words with their suffixes and completions', async () => {
    const s = await open()
    expect(await urls(s, 'massivlarning')).toContain('/js/massivlar#metodlar')
    expect(await urls(s, 'massiv')).toContain('/js/massivlar#metodlar')
    expect((await urls(s, 'sarala'))[0]).toBe('/js/massivlar#saralash')
  })

  it('finds code words and their parts', async () => {
    const s = await open()
    expect((await urls(s, 'addEventListener'))[0]).toBe('/js/hodisalar#addeventlistener')
    expect((await urls(s, 'event listener'))[0]).toBe('/js/hodisalar#addeventlistener')
    expect((await urls(s, 'c++ klass'))[0]).toBe('/cpp/klasslar#klass')
  })

  it('fixes the keyboard layout', async () => {
    const s = await open()
    expect((await urls(s, 'сщтыщду'))[0]).toMatch(/^\/js\/console#/)
  })

  it('groups results by page, with sections', async () => {
    const s = await open()
    const { results } = await s.search('const let')
    const data = await results[0].data()
    expect(data.pageUrl).toBe('/js/ozgaruvchilar')
    expect(data.pageTitle).toBe("O'zgaruvchilar")
    expect(data.sections.length).toBeGreaterThan(0)
    const flat = await s.search('const let', { group: false })
    expect(flat.results.length).toBeGreaterThan(results.length)
  })

  it('highlights matches in excerpts', async () => {
    const s = await open()
    const [r] = (await s.search('massivlarning metodlari')).results
    const d = await r.data()
    expect(d.excerpt).toContain('<mark>Massivlarning</mark>')
    expect(d.excerpt).toContain('<mark>metodlari</mark>')
    expect(d.excerpt).not.toMatch(/<(?!\/?mark>)/)
  })

  it('returns nothing for nothing', async () => {
    const s = await open()
    expect((await s.search('')).results).toEqual([])
    expect((await s.search('  ,.!  ')).results).toEqual([])
    expect((await s.search('qwxzqwxz')).results).toEqual([])
  })

  it('preloads, so that searching reads nothing more', async () => {
    const reads = []
    const s = await SiteSearch.open(async (o, l) => { reads.push(l); return pack.subarray(o, o + l) })
    await s.preload('massivlarning', { pages: 3 })
    reads.length = 0
    const { results } = await s.search('massivlarning')
    await Promise.all(results.slice(0, 3).map((r) => r.data()))
    expect(reads).toEqual([])
    await s.preload('')
  })

  it('reads only the ranges it needs', async () => {
    const reads = []
    const s = await SiteSearch.open(async (o, l) => { reads.push(l); return pack.subarray(o, o + l) })
    reads.length = 0
    const { results } = await s.search('massiv')
    await results[0].data()
    expect(reads.reduce((a, b) => a + b, 0)).toBeLessThan(pack.length)
  })
})

describe('urlReader', () => {
  const server = (ranges) => async (url, { headers }) => {
    const m = /^bytes=(\d+)-(\d+)$/.exec(headers.Range)
    if (ranges && m) {
      const body = pack.subarray(Number(m[1]), Number(m[2]) + 1)
      return new Response(body, { status: 206, headers: { etag: '"1"' } })
    }
    return new Response(pack, { status: 200 })
  }

  it('reads ranges', async () => {
    const s = await SiteSearch.open('https://example.com/index.pack', { fetch: server(true) })
    expect((await urls(s, 'massiv')).length).toBeGreaterThan(0)
  })

  it('reads the whole file if ranges are not supported', async () => {
    const s = await SiteSearch.open('https://example.com/index.pack', { fetch: server(false) })
    expect((await urls(s, 'massiv')).length).toBeGreaterThan(0)
  })

  it('reports HTTP errors', async () => {
    const fetch = async () => new Response('', { status: 404 })
    await expect(SiteSearch.open('https://example.com/x', { fetch })).rejects.toThrow(/HTTP 404/)
    expect(typeof urlReader('x', { fetch })).toBe('function')
  })
})

describe('robustness', () => {
  it('rejects what is not a pack', async () => {
    await expect(SiteSearch.open(new Uint8Array(100))).rejects.toThrow(/not a search pack/)
    await expect(SiteSearch.open(new Uint8Array(0))).rejects.toThrow()
  })

  it('throws errors on corrupt packs, never hangs or crashes', async () => {
    let seed = 7
    const rand = (n) => { seed = (seed * 1103515245 + 12345) % 2147483648; return seed % n }
    let failures = 0
    for (let k = 0; k < 400; k++) {
      const bytes = pack.slice()
      const edits = 1 + rand(8)
      for (let e = 0; e < edits; e++) bytes[12 + rand(bytes.length - 12)] = rand(256)
      if (k % 50 === 0) bytes.fill(0, 12 + rand(bytes.length - 12))
      try {
        const s = await SiteSearch.open(bytes)
        for (const q of ['massiv', "o'zgaruvchi", 'addEventListener', 'x']) {
          const { results } = await s.search(q)
          for (const r of results.slice(0, 3)) await r.data()
        }
      } catch (e) {
        expect(e).toBeInstanceOf(Error)
        failures++
      }
    }
    expect(failures).toBeGreaterThan(0)
  })
})
