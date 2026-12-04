//! Text analysis for site search, shared by the index builder (here) and the
//! JavaScript client (`packages/litesearch/src/site/analyze.js`), which must
//! produce exactly the same terms. Tested against each other on real text.
//!
//! - Tokens are runs of letters, numbers and marks (`\p{L}\p{N}\p{M}`).
//! - Apostrophes between two word characters stay in the word, in any of the
//!   forms Uzbek text uses (`'` `‘` `’` `ʻ` `ʼ` `` ` `` `´`), and the term
//!   drops them: `o'zgaruvchi`, `o‘zgaruvchi` and `ozgaruvchi` are one term.
//! - A single letter followed by `++` or `#` keeps it: `c++`, `c#`.
//! - Terms are lowercase, and Cyrillic is transliterated to Uzbek Latin, so
//!   Cyrillic queries find Latin text and the other way round.
//! - The builder also indexes the parts of camelCase words, and roots: see
//!   [`camel_parts`] and [`strip_forms`].

use crate::unicode_tables::WORD_RANGES;

/// Whether `c` is a word character: a letter, number or mark.
#[inline]
pub fn is_word_char(c: char) -> bool {
    let cp = c as u32;
    if cp < 0x80 {
        return c.is_ascii_alphanumeric();
    }
    if is_apostrophe(c) {
        return false; // U+02BB and U+02BC are letters (Lm), but act as apostrophes
    }
    WORD_RANGES
        .binary_search_by(|&(start, end)| {
            if end < cp {
                std::cmp::Ordering::Less
            } else if start > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Whether `c` is one of the apostrophes of Uzbek text.
#[inline]
pub fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{02BB}' | '\u{02BC}' | '`' | '\u{00B4}')
}

/// Calls `f(start, end)` with the byte range of every token of `text`.
pub fn tokens(text: &str, mut f: impl FnMut(usize, usize)) {
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if !is_word_char(c) {
            continue;
        }
        let mut end = start + c.len_utf8();
        let mut len = 1;
        let mut first = c;
        loop {
            match chars.peek() {
                Some(&(i, c)) if is_word_char(c) => {
                    end = i + c.len_utf8();
                    len += 1;
                    chars.next();
                }
                Some(&(i, c)) if is_apostrophe(c) => {
                    // Keep it only between two word characters.
                    let rest = &text[i + c.len_utf8()..];
                    match rest.chars().next() {
                        Some(next) if is_word_char(next) => {
                            chars.next();
                            end = i + c.len_utf8();
                        }
                        _ => break,
                    }
                }
                _ => break,
            }
        }
        if len == 1 {
            first = text[start..end].chars().next().unwrap_or(first);
        }
        // c++, c#, f#
        if len == 1 && first.is_alphabetic() {
            let rest = &text[end..];
            let after = |n: usize| rest[n..].chars().next().is_none_or(|c| !is_word_char(c));
            if rest.starts_with("++") && after(2) {
                end += 2;
            } else if rest.starts_with('#') && after(1) {
                end += 1;
            }
        }
        f(start, end);
    }
}

/// Splits `text` into its terms (see [`tokens`] and [`normalize`]).
pub fn terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    tokens(text, |s, e| out.push(normalize(&text[s..e])));
    out
}

/// The term of a token: without apostrophes, lowercase, Cyrillic
/// transliterated to Uzbek Latin.
pub fn normalize(token: &str) -> String {
    let lower = if token.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase() && b != b'\'' && b != b'`') {
        return token.to_string();
    } else {
        let without: String = token.chars().filter(|&c| !is_apostrophe(c)).collect();
        without.to_lowercase()
    };
    if lower.is_ascii() {
        return lower;
    }
    let mut out = String::with_capacity(lower.len());
    for (i, c) in lower.chars().enumerate() {
        match transliterate(c, i == 0) {
            Some(latin) => out.push_str(latin),
            None => out.push(c),
        }
    }
    out
}

/// Uzbek Latin for a lowercase Cyrillic letter (Uzbek and Russian alphabets).
#[inline]
pub fn transliterate(c: char, at_start: bool) -> Option<&'static str> {
    Some(match c {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' => "g",
        'д' => "d",
        'е' if at_start => "ye",
        'е' => "e",
        'ё' => "yo",
        'ж' => "j",
        'з' => "z",
        'и' => "i",
        'й' => "y",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' => "u",
        'ф' => "f",
        'х' => "x",
        'ц' => "s",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "sh",
        'ъ' | 'ь' => "",
        'ы' => "i",
        'э' => "e",
        'ю' => "yu",
        'я' => "ya",
        'ў' => "o",
        'қ' => "q",
        'ғ' => "g",
        'ҳ' => "h",
        _ => return None,
    })
}

/// The parts of a camelCase or PascalCase token, normalized, if it has more
/// than one: `addEventListener` → add, event, listener; `XMLHttpRequest` →
/// xml, http, request. Used by the builder only: queries match the whole word
/// or its parts.
pub fn camel_parts(token: &str) -> Vec<String> {
    let chars: Vec<char> = token.chars().filter(|&c| !is_apostrophe(c)).collect();
    let mut parts = Vec::new();
    let mut start = 0;
    for i in 1..chars.len() {
        let (prev, c) = (chars[i - 1], chars[i]);
        let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        let boundary = (prev.is_lowercase() || prev.is_ascii_digit()) && c.is_uppercase()
            || prev.is_uppercase() && c.is_uppercase() && next_lower;
        if boundary {
            parts.push(chars[start..i].iter().collect::<String>());
            start = i;
        }
    }
    if parts.is_empty() {
        return parts;
    }
    parts.push(chars[start..].iter().collect());
    parts.iter().map(|p| normalize(p)).collect()
}

/// Uzbek suffixes (and a few that also fit English), longest first. A root is
/// only used if it is itself a word of the site (checked by the builder), so
/// a wrong cut like `string` → `str` never links anything.
pub const SUFFIXES: &[&str] = &[
    "gacha", "moqda", "yapti", "ingiz", "dagi", "imiz", "lari", "ning", "ngiz", "dan", "tan", "lar", "lik", "siz",
    "chi", "miz", "ing", "ish", "moq", "gan", "adi", "dek", "cha", "ga", "ka", "qa", "da", "ta", "ni", "im", "si",
    "li", "ib", "di", "i",
];

/// Shortest stem: shorter roots match too much.
pub const MIN_STEM: usize = 3;

/// The successive forms of `term` with its suffixes removed one at a time:
/// `massivlarning` → massivlar, massiv. Up to 4 steps.
pub fn strip_forms(term: &str) -> Vec<String> {
    let mut forms = Vec::new();
    let mut current = term;
    for _ in 0..4 {
        let chars = current.chars().count();
        let Some(suffix) = SUFFIXES.iter().find(|s| current.ends_with(*s) && chars >= MIN_STEM + s.chars().count())
        else {
            break;
        };
        current = &current[..current.len() - suffix.len()];
        forms.push(current.to_string());
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes() {
        assert_eq!(
            terms("O'zgaruvchi va o‘zgaruvchilar, ozgaruvchi!"),
            ["ozgaruvchi", "va", "ozgaruvchilar", "ozgaruvchi"]
        );
        assert_eq!(terms("'quoted' it's"), ["quoted", "its"]);
        assert_eq!(terms("C++ va C# hamda c+d, x#y"), ["c++", "va", "c#", "hamda", "c", "d", "x", "y"]);
        assert_eq!(terms("std::vector<int> a.map() snake_case"), ["std", "vector", "int", "a", "map", "snake", "case"]);
        assert_eq!(terms("Ўзбекистон ва ёзув, Ер"), ["ozbekiston", "va", "yozuv", "yer"]);
        assert_eq!(terms("ПЕРЕМЕННАЯ"), ["peremennaya"]);
        assert_eq!(terms("Ʉ ǅemal ὈΔΥΣΣΕΎΣ"), ["ʉ", "ǆemal", "ὀδυσσεύς"]);
        assert_eq!(terms(""), Vec::<String>::new());
        assert_eq!(terms("ʻ'`"), Vec::<String>::new());
    }

    #[test]
    fn camel_case() {
        assert_eq!(camel_parts("addEventListener"), ["add", "event", "listener"]);
        assert_eq!(camel_parts("XMLHttpRequest"), ["xml", "http", "request"]);
        assert_eq!(camel_parts("getElementById"), ["get", "element", "by", "id"]);
        assert_eq!(camel_parts("utf8Decode"), ["utf8", "decode"]);
        assert!(camel_parts("simple").is_empty());
        assert!(camel_parts("HTML").is_empty());
    }

    #[test]
    fn strips_suffixes() {
        assert_eq!(strip_forms("massivlarning"), ["massivlar", "massiv"]);
        assert_eq!(strip_forms("funksiyalar"), ["funksiya"]);
        assert_eq!(strip_forms("kitobi"), ["kitob"]);
        assert!(strip_forms("olma").is_empty());
        assert!(strip_forms("da").is_empty());
    }
}
