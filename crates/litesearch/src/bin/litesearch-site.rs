//! `litesearch-site`: builds the search pack of a static site.
//!
//! ```text
//! litesearch-site --site dist [--output dist/litesearch/index.pack]
//!                 [--preset vitepress] [--root SELECTOR] [--exclude SELECTOR]
//!                 [--base /] [--clean-urls] [--no-code]
//! ```

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use litesearch::site::{self, page_url, BuildOptions, Builder, Selector};

const USAGE: &str = "usage: litesearch-site --site <dir> [--output <file>] [--preset vitepress] [--root <selector>]
                       [--exclude <selector>] [--base <path>] [--clean-urls] [--no-code]

Builds the search pack of a static site from its HTML files.
  --site        the built site (e.g. dist)
  --output      the pack (default: <site>/litesearch/index.pack)
  --preset      vitepress: index .vp-doc, skip heading anchors and code labels
  --root        elements to index (default: body; pages without one are skipped)
  --exclude     elements to skip, comma-separated compound selectors
  --base        URL prefix of the site (default: /)
  --clean-urls  URLs without .html
  --no-code     do not index code blocks";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("litesearch-site: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut site_dir: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut options = BuildOptions::default();
    let mut root: Option<String> = None;
    let mut exclude: Option<String> = None;
    let mut base = "/".to_string();
    let mut clean = false;
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"));
        match arg.as_str() {
            "--site" => site_dir = Some(value("--site")?.into()),
            "--output" => output = Some(value("--output")?.into()),
            "--preset" => match value("--preset")?.as_str() {
                "vitepress" => options.extract = site::vitepress_extract(),
                other => return Err(format!("unknown preset {other}")),
            },
            "--root" => root = Some(value("--root")?),
            "--exclude" => exclude = Some(value("--exclude")?),
            "--base" => base = value("--base")?,
            "--clean-urls" => clean = true,
            "--no-code" => options.extract.code = false,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    let site_dir = site_dir.ok_or_else(|| format!("--site is required\n\n{USAGE}"))?;
    if let Some(root) = root {
        options.extract.root = Selector::parse(&root);
    }
    if let Some(exclude) = exclude {
        options.extract.exclude = Selector::parse(&exclude);
    }
    let output = output.unwrap_or_else(|| site_dir.join("litesearch").join("index.pack"));
    let start = Instant::now();
    let mut files = Vec::new();
    collect_html(&site_dir, &site_dir, &output, &mut files).map_err(|e| format!("{}: {e}", site_dir.display()))?;
    files.sort();
    let mut builder = Builder::new(options);
    let (mut indexed, mut skipped) = (0, 0);
    let mut reading = std::time::Duration::ZERO;
    for (relative, path) in &files {
        let t = Instant::now();
        let html = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        reading += t.elapsed();
        let html = String::from_utf8_lossy(&html);
        if builder.add_html(&page_url(relative, &base, clean), &html) {
            indexed += 1;
        } else {
            skipped += 1;
        }
    }
    let (pack, stats) = builder.finish();
    if let Some(dir) = output.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&output, &pack).map_err(|e| format!("{}: {e}", output.display()))?;
    let kb = |n: usize| format!("{:.1} KB", n as f64 / 1024.0);
    println!(
        "litesearch-site: {indexed} pages indexed ({skipped} without content), {} sections, {} terms, {} roots",
        stats.sections, stats.terms, stats.roots
    );
    println!(
        "  {}: {} (header {}, dictionary {} in {} blocks, tails {}, page index {}, pages {}) in {:.2} s ({:.2} s reading files)",
        output.display(),
        kb(stats.total_bytes),
        kb(stats.header_bytes),
        kb(stats.dict_bytes),
        stats.dict_blocks,
        kb(stats.tails_bytes),
        kb(stats.index_bytes),
        kb(stats.pages_bytes),
        start.elapsed().as_secs_f64(),
        reading.as_secs_f64()
    );
    Ok(())
}

fn collect_html(root: &Path, dir: &Path, output: &Path, out: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if output.starts_with(&path) && output.parent() == Some(path.as_path()) {
                continue; // the pack's own directory
            }
            collect_html(root, &path, output, out)?;
        } else if path.extension().is_some_and(|e| e == "html") {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            let relative = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            if relative == "404.html" {
                continue;
            }
            out.push((relative, path));
        }
    }
    Ok(())
}
