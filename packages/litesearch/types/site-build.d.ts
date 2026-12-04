// Type declarations of @mohirlab/litesearch/site/build: the site search builder (Node).

export interface BuildOptions {
  /** The built site: a directory of HTML pages. */
  site: string
  /** The pack. Default: `<site>/litesearch/index.pack`. */
  output?: string
  /** `vitepress`: index `.vp-doc`, skip heading anchors and code labels. */
  preset?: 'vitepress'
  /** Elements to index (default `body`); pages without one are skipped. Compound selectors, comma-separated. */
  root?: string
  /** Elements to skip, with their content. */
  exclude?: string
  /** Whether code blocks are indexed (in their own field). Default true. */
  code?: boolean
  /** URL prefix of the site. Default `/`. */
  base?: string
  /** URLs without `.html`. Default false. */
  cleanUrls?: boolean
  /** Which files to index, by path relative to the site (default: all but 404.html). */
  filter?: (path: string) => boolean
  /** Postings stored with each word in the dictionary. Default 32. */
  head?: number
  /** Size of a dictionary block before compression, in bytes. Default 8192. */
  blockSize?: number
  /** Pages per index chunk. Default 256. */
  chunkPages?: number
  /** Text kept per section for excerpts, in bytes. Default 4096. */
  maxText?: number
  /** Text kept per page for excerpts, in bytes. Default 24576. */
  maxPageText?: number
  /** Site metadata stored in the pack (`SiteSearch#meta`). */
  meta?: Record<string, unknown>
}

export interface BuildStats {
  output: string
  /** HTML files read, and those indexed. */
  files: number
  indexed: number
  pages: number
  sections: number
  terms: number
  roots: number
  dictBlocks: number
  indexChunks: number
  headerBytes: number
  dictBytes: number
  tailsBytes: number
  indexBytes: number
  pagesBytes: number
  totalBytes: number
  /** Build time in milliseconds. */
  ms: number
}

/** Builds the search pack of a static site and writes it. */
export declare function buildSite(options: BuildOptions): Promise<BuildStats>
/** Builds a pack in memory from pages. */
export declare function buildPack(pages: Iterable<{ url: string, html: string }>, options?: Omit<BuildOptions, 'site' | 'output' | 'base' | 'cleanUrls' | 'filter'>): Uint8Array
/** The terms of a text as the builder sees them. */
export declare function builderTerms(text: string): string[]
/** The suffix-stripped forms of a term, as the builder computes them. */
export declare function builderStripForms(term: string): string[]
/** What the builder extracts from a page, or null if nothing would be indexed. */
export declare function extractPage(html: string, options?: { preset?: 'vitepress', root?: string, exclude?: string }): {
  title: string
  lang: string
  sections: { anchor: string, title: string, level: number, path: string[], text: string, code: string }[]
} | null
