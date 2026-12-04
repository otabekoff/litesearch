import { defineConfig } from 'vitepress'
import liteSearch from '@mohirlab/litesearch/vite'

export default defineConfig({
  title: 'LiteSearch × VitePress',
  description: 'VitePress local search powered by LiteSearch (Rust + WebAssembly)',
  themeConfig: {
    search: { provider: 'local' },
    nav: [{ text: 'Guide', link: '/guide/getting-started' }],
    sidebar: [
      {
        text: 'Guide',
        items: [
          { text: 'Getting started', link: '/guide/getting-started' },
          { text: 'Searching', link: '/guide/searching' },
          { text: 'Serialization', link: '/guide/serialization' }
        ]
      }
    ]
  },
  vite: {
    // Resolves VitePress's `minisearch` import to LiteSearch.
    plugins: [liteSearch()]
  }
})
