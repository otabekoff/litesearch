//! Extracts the searchable content of built HTML pages: the page title and
//! its sections, split at headings that have an `id` (their anchors).
//!
//! A small, forgiving HTML reader: enough for the output of static site
//! generators. Only elements inside the root selector are read; `script`,
//! `style` and similar elements, elements matching an exclude selector and
//! elements marked `data-litesearch-ignore` (or `data-pagefind-ignore`) are
//! skipped. Code blocks (`pre`) go to a separate field.
//!
//! Selectors are compound selectors separated by commas: a tag name, `.class`,
//! `#id`, `[attr]`, `[attr=value]`, `[attr*=value]`, `[attr^=value]`,
//! `[attr$=value]`, combined like `div.language-js`. No combinators.

/// A section of a page: the text under a heading, up to the next one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    /// The heading's `id` (empty for the text before the first heading).
    pub anchor: String,
    /// The heading's text (empty for the text before the first heading).
    pub title: String,
    /// Heading level (1 to 6; 0 before the first heading).
    pub level: u8,
    /// Titles of the enclosing headings, outermost first.
    pub path: Vec<String>,
    /// Prose, paragraphs separated by newlines.
    pub text: String,
    /// Code blocks.
    pub code: String,
}

/// The searchable content of a page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// The page title: its first `h1`, else `<title>`.
    pub title: String,
    /// The `lang` attribute of `<html>`.
    pub lang: String,
    pub sections: Vec<Section>,
}

/// What to read in a page.
#[derive(Clone, Debug)]
pub struct ExtractOptions {
    /// Elements whose content is indexed. Pages without one are skipped.
    pub root: Selector,
    /// Elements skipped, with their content.
    pub exclude: Selector,
    /// Whether code blocks are indexed (in their own field).
    pub code: bool,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        ExtractOptions { root: Selector::parse("body"), exclude: Selector::parse(""), code: true }
    }
}

/// A list of compound selectors (see the module documentation).
#[derive(Clone, Debug, Default)]
pub struct Selector(Vec<Compound>);

#[derive(Clone, Debug, Default)]
struct Compound {
    tag: Option<String>,
    classes: Vec<String>,
    id: Option<String>,
    attrs: Vec<(String, AttrOp, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum AttrOp {
    Exists,
    Equals,
    Contains,
    Starts,
    Ends,
    Word,
}

impl Selector {
    /// Parses a selector list. Unsupported syntax makes a compound that never
    /// matches, rather than one that matches too much.
    pub fn parse(s: &str) -> Selector {
        Selector(s.split(',').map(str::trim).filter(|s| !s.is_empty()).filter_map(Compound::parse).collect())
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn matches(&self, tag: &str, attrs: &[(String, String)]) -> bool {
        self.0.iter().any(|c| c.matches(tag, attrs))
    }
}

impl Compound {
    fn parse(s: &str) -> Option<Compound> {
        let mut c = Compound::default();
        let b = s.as_bytes();
        let ident_end = |from: usize| {
            let mut i = from;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b'_' || b[i] >= 0x80) {
                i += 1;
            }
            i
        };
        let mut i = 0;
        if i < b.len() && b[i] == b'*' {
            i += 1;
        } else {
            let end = ident_end(0);
            if end > 0 {
                c.tag = Some(s[..end].to_ascii_lowercase());
                i = end;
            }
        }
        while i < b.len() {
            match b[i] {
                b'.' | b'#' => {
                    let end = ident_end(i + 1);
                    if end == i + 1 {
                        return None;
                    }
                    let name = s[i + 1..end].to_string();
                    if b[i] == b'.' {
                        c.classes.push(name);
                    } else {
                        c.id = Some(name);
                    }
                    i = end;
                }
                b'[' => {
                    let close = s[i..].find(']')? + i;
                    let inner = &s[i + 1..close];
                    let (name, op, value) = match inner.find('=') {
                        None => (inner.trim(), AttrOp::Exists, ""),
                        Some(eq) => {
                            let (op, name_end) = match inner.as_bytes().get(eq.wrapping_sub(1)) {
                                Some(b'*') => (AttrOp::Contains, eq - 1),
                                Some(b'^') => (AttrOp::Starts, eq - 1),
                                Some(b'$') => (AttrOp::Ends, eq - 1),
                                Some(b'~') => (AttrOp::Word, eq - 1),
                                _ => (AttrOp::Equals, eq),
                            };
                            let value = inner[eq + 1..].trim().trim_matches(|c| c == '"' || c == '\'');
                            (inner[..name_end].trim(), op, value)
                        }
                    };
                    if name.is_empty() {
                        return None;
                    }
                    c.attrs.push((name.to_ascii_lowercase(), op, value.to_string()));
                    i = close + 1;
                }
                _ => return None,
            }
        }
        Some(c)
    }

    fn matches(&self, tag: &str, attrs: &[(String, String)]) -> bool {
        let get = |name: &str| attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
        if self.tag.as_deref().is_some_and(|t| t != tag) {
            return false;
        }
        if let Some(id) = &self.id {
            if get("id") != Some(id) {
                return false;
            }
        }
        if !self.classes.is_empty() {
            let class = get("class").unwrap_or("");
            if !self.classes.iter().all(|c| class.split_ascii_whitespace().any(|x| x == c)) {
                return false;
            }
        }
        self.attrs.iter().all(|(name, op, value)| match get(name) {
            None => false,
            Some(v) => match op {
                AttrOp::Exists => true,
                AttrOp::Equals => v == value,
                AttrOp::Contains => !value.is_empty() && v.contains(value.as_str()),
                AttrOp::Starts => !value.is_empty() && v.starts_with(value.as_str()),
                AttrOp::Ends => !value.is_empty() && v.ends_with(value.as_str()),
                AttrOp::Word => v.split_ascii_whitespace().any(|w| w == value),
            },
        })
    }
}

const VOID: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
const RAW_TEXT: &[&str] = &["script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes"];
const SKIPPED: &[&str] =
    &["script", "style", "noscript", "template", "svg", "math", "button", "textarea", "select", "iframe", "object"];
const INLINE: &[&str] = &[
    "a", "abbr", "b", "bdi", "bdo", "cite", "code", "data", "dfn", "em", "i", "kbd", "mark", "q", "s", "samp", "small",
    "span", "strong", "sub", "sup", "time", "u", "var", "del", "ins",
];

struct Open {
    tag: String,
    ignored: bool,
    root: bool,
    pre: bool,
    heading: bool,
}

#[derive(Default)]
struct State {
    page: Page,
    current: Section,
    /// Open headings (level, title), for section paths.
    headings: Vec<(u8, String)>,
    ignore: usize,
    root: usize,
    pre: usize,
    /// Text of the heading being read, if any.
    heading: Option<String>,
    first_h1: Option<String>,
    title_tag: String,
}

impl State {
    fn text(&mut self, s: &str) {
        if self.ignore > 0 || self.root == 0 {
            return;
        }
        if let Some(h) = &mut self.heading {
            h.push_str(s);
        } else if self.pre > 0 {
            self.current.code.push_str(s);
        } else {
            self.current.text.push_str(s);
        }
    }

    fn separate(&mut self, block: bool) {
        if self.ignore > 0 || self.root == 0 || !block {
            return; // inline elements don't separate words
        }
        if let Some(h) = &mut self.heading {
            h.push(' ');
        } else if self.pre > 0 {
            self.current.code.push('\n');
        } else {
            self.current.text.push('\n');
        }
    }

    fn finish_section(&mut self) {
        let mut section = std::mem::take(&mut self.current);
        section.text = clean(&section.text, true);
        section.code = clean(&section.code, true);
        if !section.title.is_empty() || !section.text.is_empty() || !section.code.is_empty() {
            self.page.sections.push(section);
        }
    }
}

/// Collapses whitespace: runs of spaces become one space; with `lines`,
/// line breaks are kept (one at most in a row) and lines are trimmed.
pub fn clean(s: &str, lines: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    let mut newline = false;
    for c in s.chars() {
        if c == '\n' && lines {
            newline = true;
            space = false;
        } else if c.is_whitespace() {
            space = true;
        } else {
            if !out.is_empty() {
                if newline {
                    out.push('\n');
                } else if space {
                    out.push(' ');
                }
            }
            newline = false;
            space = false;
            out.push(c);
        }
    }
    out
}

/// Extracts the content of a page. Returns `None` if no element matches the
/// root selector.
pub fn extract(html: &str, options: &ExtractOptions) -> Option<Page> {
    let mut st = State::default();
    let mut stack: Vec<Open> = Vec::new();
    let mut matched_root = false;
    let b = html.as_bytes();
    let mut i = 0;
    let mut text_start = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &html[i..];
        // Text before the tag.
        if text_start < i {
            let t = decode_entities(&html[text_start..i]);
            st.text(&t);
        }
        if rest.starts_with("<!--") {
            i = rest.find("-->").map_or(b.len(), |e| i + e + 3);
            text_start = i;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            i = rest.find('>').map_or(b.len(), |e| i + e + 1);
            text_start = i;
            continue;
        }
        let closing = rest.as_bytes().get(1) == Some(&b'/');
        let name_start = i + 1 + closing as usize;
        let mut j = name_start;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-' || b[j] == b':') {
            j += 1;
        }
        if j == name_start {
            // Not a tag: a literal '<'.
            st.text("<");
            i += 1;
            text_start = i;
            continue;
        }
        let tag = html[name_start..j].to_ascii_lowercase();
        let (attrs, self_closing, end) = parse_attributes(html, j);
        i = end;
        text_start = i;
        if closing {
            if let Some(pos) = stack.iter().rposition(|o| o.tag == tag) {
                while stack.len() > pos {
                    let open = stack.pop().unwrap();
                    close(&mut st, &open);
                }
            }
            continue;
        }
        if tag == "html" {
            if let Some((_, lang)) = attrs.iter().find(|(n, _)| n == "lang") {
                st.page.lang = lang.clone();
            }
        }
        if RAW_TEXT.contains(&tag.as_str()) {
            // Content up to the closing tag, not parsed.
            let lower_close = format!("</{tag}");
            let end_pos = find_ascii_ci(&html[i..], &lower_close).map_or(b.len(), |e| i + e);
            if tag == "title" && st.title_tag.is_empty() {
                st.title_tag = clean(&decode_entities(&html[i..end_pos]), false);
            }
            if !SKIPPED.contains(&tag.as_str()) && tag != "title" {
                let t = decode_entities(&html[i..end_pos]);
                st.text(&t);
            }
            i = html[end_pos..].find('>').map_or(b.len(), |e| end_pos + e + 1);
            text_start = i;
            continue;
        }
        let is_void = VOID.contains(&tag.as_str()) || self_closing;
        let ignored = SKIPPED.contains(&tag.as_str())
            || attrs.iter().any(|(n, _)| n == "data-litesearch-ignore" || n == "data-pagefind-ignore")
            || (!options.exclude.is_empty() && options.exclude.matches(&tag, &attrs));
        let root = st.root == 0 && options.root.matches(&tag, &attrs);
        let pre = tag == "pre" && options.code;
        let heading_level = match tag.as_bytes() {
            [b'h', d @ b'1'..=b'6'] => Some(d - b'0'),
            _ => None,
        };
        let block = !INLINE.contains(&tag.as_str());
        if is_void {
            if tag == "br" || tag == "hr" || block {
                st.separate(tag != "wbr");
            }
            continue;
        }
        if root {
            matched_root = true;
        }
        let mut open = Open { tag, ignored, root, pre, heading: false };
        if root {
            st.root += 1;
        }
        st.separate(block);
        if ignored {
            st.ignore += 1;
        }
        if pre {
            st.pre += 1;
        }
        if let Some(level) = heading_level {
            if st.ignore == 0 && st.root > 0 && st.heading.is_none() {
                let id = attrs.iter().find(|(n, _)| n == "id").map(|(_, v)| v.clone());
                st.finish_section();
                st.headings.retain(|(l, _)| *l < level);
                st.current = Section {
                    anchor: id.unwrap_or_default(),
                    level,
                    path: st.headings.iter().map(|(_, t)| t.clone()).collect(),
                    ..Section::default()
                };
                st.heading = Some(String::new());
                open.heading = true;
            }
        }
        stack.push(open);
    }
    if text_start < b.len() {
        let t = decode_entities(&html[text_start..]);
        st.text(&t);
    }
    while let Some(open) = stack.pop() {
        close(&mut st, &open);
    }
    if !matched_root {
        return None;
    }
    st.finish_section();
    let mut page = st.page;
    page.title = st.first_h1.unwrap_or(st.title_tag);
    Some(page)
}

fn close(st: &mut State, open: &Open) {
    let block = !INLINE.contains(&open.tag.as_str());
    if open.heading {
        let title = clean(&st.heading.take().unwrap_or_default(), false);
        if st.current.level == 1 && st.first_h1.is_none() && !title.is_empty() {
            st.first_h1 = Some(title.clone());
        }
        st.headings.push((st.current.level, title.clone()));
        st.current.title = title;
    }
    if open.pre {
        st.pre -= 1;
    }
    if open.ignored {
        st.ignore -= 1;
    }
    st.separate(block);
    if open.root {
        st.root -= 1;
    }
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// Parses the attributes of a tag starting at `i` (after its name). Returns
/// them (names lowercase, values decoded), whether the tag ends with `/>`,
/// and the position after the tag.
fn parse_attributes(html: &str, mut i: usize) -> (Vec<(String, String)>, bool, usize) {
    let b = html.as_bytes();
    let mut attrs = Vec::new();
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            if b[i] == b'/' && b.get(i + 1) == Some(&b'>') {
                return (attrs, true, i + 2);
            }
            i += 1;
        }
        if i >= b.len() {
            return (attrs, false, i);
        }
        if b[i] == b'>' {
            return (attrs, false, i + 1);
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let name = html[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let quote = b[i];
                let end = html[i + 1..].find(quote as char).map_or(b.len(), |e| i + 1 + e);
                value = decode_entities(&html[i + 1..end]);
                i = (end + 1).min(b.len());
            } else {
                let start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                value = decode_entities(&html[start..i]);
            }
        }
        if !name.is_empty() {
            attrs.push((name, value));
        }
    }
}

/// Decodes character references: numeric ones and the common named ones.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let end = rest[1..].find(|c: char| !c.is_ascii_alphanumeric() && c != '#').map_or(rest.len(), |e| e + 1);
        let name = &rest[1..end];
        let decoded = if let Some(num) = name.strip_prefix('#') {
            let cp = if let Some(hex) = num.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()
            } else {
                num.parse().ok()
            };
            cp.map(|cp| char::from_u32(cp).unwrap_or('\u{FFFD}'))
        } else {
            named_entity(name)
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end..];
                if rest.starts_with(';') {
                    rest = &rest[1..];
                }
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{A0}',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "bull" => '•',
        "middot" => '·',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "times" => '×',
        "divide" => '÷',
        "deg" => '°',
        "plusmn" => '±',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        "harr" => '↔',
        "le" => '≤',
        "ge" => '≥',
        "ne" => '≠',
        "shy" => '\u{AD}',
        "zwj" => '\u{200D}',
        "zwnj" => '\u{200C}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "sect" => '§',
        "para" => '¶',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(root: &str, exclude: &str) -> ExtractOptions {
        ExtractOptions { root: Selector::parse(root), exclude: Selector::parse(exclude), code: true }
    }

    #[test]
    fn extracts_sections() {
        let html = r##"<!doctype html><html lang="uz"><head><title>Kirish | Mohirdox</title>
            <script>var x = "<h2>no</h2>"</script></head><body><nav>Menu</nav>
            <div class="vp-doc"><h1 id="kirish">Kirish <a class="header-anchor" href="#kirish">#</a></h1>
            <p>Salom, <b>dunyo</b>! &amp; &lt;tag&gt; &#x41;&#66;</p>
            <h2 id="ozgaruvchilar">O&#39;zgaruvchilar</h2><p>Birinchi<br>ikkinchi</p>
            <div class="language-js"><button class="copy"></button><span class="lang">js</span><pre><code>let x = 1</code></pre></div>
            <h3 id="let">let</h3><p data-pagefind-ignore>yashirin</p><p>ko'rinadi</p>
            <h2>No id</h2><p>matn</p></div><footer>Footer</footer></body></html>"##;
        let page = extract(html, &opts(".vp-doc", ".header-anchor, .lang")).unwrap();
        assert_eq!(page.title, "Kirish");
        assert_eq!(page.lang, "uz");
        let s = &page.sections;
        assert_eq!(s.len(), 4);
        assert_eq!((s[0].anchor.as_str(), s[0].title.as_str(), s[0].level), ("kirish", "Kirish", 1));
        assert_eq!(s[0].text, "Salom, dunyo! & <tag> AB");
        assert_eq!(s[1].title, "O'zgaruvchilar");
        assert_eq!(s[1].path, ["Kirish"]);
        assert_eq!(s[1].text, "Birinchi\nikkinchi");
        assert_eq!(s[1].code, "let x = 1");
        assert_eq!(s[2].path, ["Kirish", "O'zgaruvchilar"]);
        assert_eq!(s[2].text, "ko'rinadi");
        assert_eq!((s[3].anchor.as_str(), s[3].title.as_str()), ("", "No id"));
        assert_eq!(s[3].path, ["Kirish"]);
    }

    #[test]
    fn skips_pages_without_root() {
        assert!(extract("<html><body><p>x</p></body></html>", &opts("main", "")).is_none());
        assert!(extract("<html><body><main>x</main></body></html>", &opts("main", "")).is_some());
    }

    #[test]
    fn survives_broken_html() {
        for html in
            ["<", "<a", "<a b='", "<!--", "<p>x</div></p>", "<main><p>a<li>b</main>c", "&#xFFFFFF; &#;", "<script>"]
        {
            let _ = extract(html, &opts("body, main", ""));
        }
        let page = extract("<main><p>a<li>b</main><p>c", &opts("main", "")).unwrap();
        assert_eq!(page.sections[0].text, "a\nb");
    }

    #[test]
    fn never_panics() {
        let pieces = [
            "<",
            ">",
            "/",
            "<h2 id=x>",
            "</h2>",
            "<p>",
            "</p>",
            "<main>",
            "</main>",
            "<pre>",
            "</pre>",
            "<script>",
            "</script>",
            "<!--",
            "-->",
            "<!x>",
            "&",
            "&amp;",
            "&#x",
            ";",
            "&#99999999;",
            "=",
            "'",
            "\"",
            " ",
            "a",
            "é",
            "😀",
            "<br/>",
            "<div data-pagefind-ignore>",
            "</div>",
            "<title>",
            "</title>",
            "<h1>",
            "<a b='c",
            "\n",
        ];
        let options = opts("main, body, [x], .y, div[data-k*=v]", "pre, .z");
        let mut seed = 12345u64;
        for _ in 0..20_000 {
            let mut html = String::new();
            for _ in 0..(seed % 40) {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                html.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
            }
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let _ = extract(&html, &options);
            let _ = decode_entities(&html);
            let _ = Selector::parse(&html);
        }
    }

    #[test]
    fn selectors() {
        let attrs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let a = attrs(&[("class", "language-js vp-adaptive"), ("id", "x"), ("data-k", "v")]);
        assert!(Selector::parse("div[class*='language-']").matches("div", &a));
        assert!(Selector::parse(".vp-adaptive#x").matches("div", &a));
        assert!(Selector::parse("[data-k=v]").matches("p", &a));
        assert!(!Selector::parse("span.vp-adaptive").matches("div", &a));
        assert!(!Selector::parse("div > p").matches("div", &a));
        assert!(Selector::parse("p, div").matches("div", &a));
    }
}
