// Compile-only check of the type declarations: npx tsc -p test/types
import LiteSearch, { type SearchResult, type Options, type Suggestion } from '@mohirlab/litesearch'
import SearchableMap from '@mohirlab/litesearch/SearchableMap'

type Doc = { id: number, title: string, text: string, category?: string }

const options: Options<Doc> = { fields: ['title', 'text'], storeFields: ['title', 'category'] }
const ls = new LiteSearch<Doc>(options)
ls.addAll([{ id: 1, title: 'Moby Dick', text: 'Call me Ishmael' }])
const results: SearchResult[] = ls.search('moby', { prefix: true, fuzzy: 0.2, boost: { title: 2 } })
const combined = ls.search({ combineWith: 'AND', queries: ['moby', { queries: ['dick'], prefix: true }] })
const all = ls.search(LiteSearch.wildcard, { boostDocument: (id, term, stored) => 1 })
const suggestions: Suggestion[] = ls.autoSuggest('mo')
const json: string = JSON.stringify(ls)
const loaded: LiteSearch<Doc> = LiteSearch.loadJSON<Doc>(json, options)
void LiteSearch.loadJSONAsync(json, options).then((index) => index.documentCount)
void LiteSearch.init()
loaded.free()
const map = new SearchableMap<number>()
map.set('a', 1)
const fuzzy: Map<string, [number, number]> = map.fuzzyGet('b', 1)
void [results, combined, all, suggestions, fuzzy, map.atPrefix('a').size]
