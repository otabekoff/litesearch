// Type declarations of @mohirlab/litesearch/site (CommonJS).

/** Reads `length` bytes at `offset` of a search pack. */
type PackReader = (offset: number, length: number) => Promise<Uint8Array>

interface SiteSearchOptions {
  /** Results wanted: more postings are read when the best ones are not enough. Default 10. */
  limit?: number
  /** Weight of words with the same root (`massivlar` for `massiv`). Default 0.85. */
  root?: number
  /** Weight of completions, times the share of the word typed. Default 0.8. */
  prefix?: number
  /** Weights of words one and two typos away. Default [0.55, 0.35]. */
  fuzzy?: [number, number]
  /** Completions and typo candidates considered per word. Default 24. */
  candidates?: number
  /** Minimum length of a word for one typo (default 4) and for two typos (default 8). */
  fuzzy1?: number
  fuzzy2?: number
  /** Dictionary blocks read per word for completions and typos. Default 3. */
  blocks?: number
  /** Bytes of further postings read per word when needed. Default 65536. */
  tail?: number
  /** One result per page, with the page's other matching sections. Default true. */
  group?: boolean
  /** Other sections listed per page result. Default 3. */
  sections?: number
  /** Words in an excerpt. Default 30. */
  excerptLength?: number
}

interface OpenOptions extends SiteSearchOptions {
  /** fetch implementation, for URLs. */
  fetch?: typeof fetch
  /** Extra request headers, for URLs. */
  headers?: Record<string, string>
  /** Bytes read first: the size of the pack's header saves a request. Default 4096. */
  headerSize?: number
}

interface SectionData {
  /** The section's URL: the page's URL and the heading's anchor. */
  url: string
  /** The heading's id (empty for the text before the first heading). */
  anchor: string
  /** The heading's text, or the page's title. */
  title: string
  /** The titles of the enclosing headings, outermost first. */
  titles: string[]
  /** HTML: an excerpt of the section's text around the matches, which are in `<mark>`. */
  excerpt: string
}

interface ResultData extends SectionData {
  pageUrl: string
  pageTitle: string
  /** Other matching sections of the page. */
  sections: SectionData[]
}

interface SiteSearchResult {
  /** Number of the best matching section. */
  id: number
  /** Number of the page. */
  page: number
  score: number
  /** The matching sections of the page, best first. */
  sections: { id: number, score: number }[]
  /** Loads the page's URL, title and excerpts. */
  data(): Promise<ResultData>
}

interface SiteSearchResponse {
  results: SiteSearchResult[]
  /** The words of the site that matched. */
  terms: string[]
}

/** Search over a site's search pack, read with HTTP range requests. */
declare class SiteSearch {
  /** Opens a pack: a URL, a `Uint8Array`, or a reader function. */
  static open(source: string | URL | Uint8Array | PackReader, options?: OpenOptions): Promise<SiteSearch>
  constructor(read: PackReader, options?: SiteSearchOptions)
  /** Site metadata given to the builder. */
  readonly meta: Record<string, unknown>
  readonly pageCount: number
  readonly sectionCount: number
  /** Searches. */
  search(query: string, options?: SiteSearchOptions): Promise<SiteSearchResponse>
  /** Loads what a search for `query` needs, for example while the user is typing. */
  preload(query: string, options?: { pages?: number }): Promise<void>
}

/** A reader of a URL with range requests (the whole file if ranges are not supported). */
declare function urlReader(url: string, options?: { fetch?: typeof fetch, headers?: Record<string, string> }): PackReader
/** A reader of a pack in memory. */
declare function bufferReader(bytes: Uint8Array): PackReader

/** Calls `f(start, end)` with the range of every token of `text`. */
declare function tokens(text: string, f: (start: number, end: number) => void): void
/** The terms of a text. */
declare function terms(text: string): string[]
/** The term of a token: without apostrophes, lowercase, Cyrillic transliterated to Uzbek Latin. */
declare function normalize(token: string): string
/** The forms of a term with its Uzbek suffixes removed one at a time. */
declare function stripForms(term: string): string[]
/** Text typed with a Russian keyboard layout instead of an English one, or null. */
declare function swapLayout(text: string): string | null


declare const site: {
  SiteSearch: typeof SiteSearch
  default: typeof SiteSearch
  urlReader: typeof urlReader
  bufferReader: typeof bufferReader
  tokens: typeof tokens
  terms: typeof terms
  normalize: typeof normalize
  stripForms: typeof stripForms
  swapLayout: typeof swapLayout
}
declare namespace site {
  export { PackReader, SiteSearchOptions, OpenOptions, SectionData, ResultData, SiteSearchResult, SiteSearchResponse }
}
export = site
