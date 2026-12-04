// Compile-only check of the CommonJS type declarations (types/*.d.cts), as a
// CommonJS TypeScript file sees them.
import LiteSearch = require('@mohirlab/litesearch')
import DefaultLiteSearch from '@mohirlab/litesearch'
import SearchableMap = require('@mohirlab/litesearch/SearchableMap')

type Doc = { id: number, title: string, text: string }

const options: LiteSearch.Options<Doc> = { fields: ['title', 'text'], storeFields: ['title'] }
const ls: LiteSearch<Doc> = new LiteSearch<Doc>(options)
ls.addAll([{ id: 1, title: 'Moby Dick', text: 'Call me Ishmael' }])
const results: LiteSearch.SearchResult[] = ls.search('moby', { prefix: true, fuzzy: 0.2 })
const suggestions: LiteSearch.Suggestion[] = ls.autoSuggest('mo')
const query: LiteSearch.Query = { combineWith: 'AND', queries: ['moby', LiteSearch.wildcard] }
const loaded: LiteSearch<Doc> = LiteSearch.loadJSON<Doc>(JSON.stringify(ls), options)
const named = new LiteSearch.LiteSearch<Doc>(options)
const viaDefault = new DefaultLiteSearch<Doc>(options)
const map = new SearchableMap<number>()
map.set('a', 1)

void [results, suggestions, query, loaded, named, viaDefault]

import site = require('@mohirlab/litesearch/site')
void site.SiteSearch.open(new Uint8Array(0)).then(async (s) => {
  const r: site.SiteSearchResponse = await s.search('x')
  void r.results.length
})
