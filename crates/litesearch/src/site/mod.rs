//! Site search: builds a search pack for a static site, read by the
//! JavaScript client (`@mohirlab/litesearch/site`) with HTTP range requests,
//! so that the cost of a query does not depend on the size of the site.
//!
//! Enabled by the `site` feature. See [`build`] for the pack format,
//! [`analyze`] for text analysis and [`html`] for content extraction.

pub mod analyze;
pub mod build;
pub mod html;

pub use build::{page_url, BuildOptions, Builder, Stats};
pub use html::{extract, ExtractOptions, Page, Section, Selector};

/// Options of a site build for VitePress sites: the page content is
/// `.vp-doc`; heading anchors, language labels and the table of contents are
/// left out.
pub fn vitepress_extract() -> ExtractOptions {
    ExtractOptions {
        root: Selector::parse(".vp-doc"),
        exclude: Selector::parse(".header-anchor, .lang, .table-of-contents, .vp-code-group .tabs"),
        code: true,
    }
}
