//! Default tokenizer and term processing, matching MiniSearch exactly.
//!
//! MiniSearch splits text with `text.split(/[\n\r\p{Z}\p{P}]+/u)` (here:
//! `SPACE_OR_PUNCTUATION`) and lowercases each token with `toLowerCase()`.
//! The separator table is generated from the JavaScript engine's own Unicode
//! data (see `scripts/gen-unicode.mjs`).
//!
//! The byte-level functions accept UTF-8 or CESU-8 text (see [`crate::cesu`]),
//! so text with lone surrogates, which JavaScript strings can hold, is handled
//! like JavaScript handles it. Terms come out in CESU-8.

use std::borrow::Cow;

use crate::cesu;
use crate::unicode_tables::SEPARATOR_RANGES;

const fn ascii_table() -> [bool; 128] {
    let mut table = [false; 128];
    let mut r = 0;
    while r < SEPARATOR_RANGES.len() {
        let (start, end) = SEPARATOR_RANGES[r];
        let mut c = start;
        while c <= end && c < 128 {
            table[c as usize] = true;
            c += 1;
        }
        r += 1;
    }
    table
}

static ASCII_SEPARATORS: [bool; 128] = ascii_table();

/// Whether the code point `cp` is a newline, carriage return, Unicode space
/// (`Z`) or punctuation (`P`) character.
#[inline]
pub fn is_separator_code_point(cp: u32) -> bool {
    if cp < 128 {
        return ASCII_SEPARATORS[cp as usize];
    }
    SEPARATOR_RANGES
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

/// Whether `c` is a separator (see [`is_separator_code_point`]).
#[inline]
pub fn is_separator(c: char) -> bool {
    is_separator_code_point(c as u32)
}

/// Calls `f(start, end)` with the byte range of every token of `text` (UTF-8
/// or CESU-8), exactly like JavaScript's `text.split(SPACE_OR_PUNCTUATION)`:
/// leading or trailing separators yield an empty token, and empty text yields
/// one empty token.
#[inline]
pub fn split_token_ranges(text: &[u8], mut f: impl FnMut(usize, usize)) {
    let mut start = 0;
    let mut in_separator = false;
    let mut i = 0;
    while i < text.len() {
        let b = text[i];
        let (separator, len) = if b < 0x80 {
            (ASCII_SEPARATORS[b as usize], 1)
        } else {
            let (cp, len) = cesu::code_point_at(text, i);
            (is_separator_code_point(cp), len)
        };
        if separator {
            if !in_separator {
                f(start, i);
                in_separator = true;
            }
        } else if in_separator {
            start = i;
            in_separator = false;
        }
        i += len;
    }
    if in_separator {
        f(text.len(), text.len());
    } else {
        f(start, text.len());
    }
}

/// Calls `f` with every token of `text` (see [`split_token_ranges`]).
#[inline]
pub fn split_tokens<'a>(text: &'a str, mut f: impl FnMut(&'a str)) {
    split_token_ranges(text.as_bytes(), |start, end| f(&text[start..end]));
}

/// Tokenizes `text` into a vector (see [`split_token_ranges`]).
pub fn tokenize(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    split_tokens(text, |t| out.push(t));
    out
}

/// The default term processing: JavaScript `toLowerCase()`.
#[inline]
pub fn process_term(term: &str) -> Cow<'_, str> {
    if term.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) {
        Cow::Borrowed(term)
    } else if term.is_ascii() {
        Cow::Owned(term.to_ascii_lowercase())
    } else {
        Cow::Owned(term.to_lowercase())
    }
}

/// Default term processing (JavaScript `toLowerCase()`) of a token in UTF-8 or
/// CESU-8, producing CESU-8: the token itself when it is already lowercase
/// ASCII, otherwise its lowercase form written to `buf`.
#[inline]
pub fn process_term_into<'a>(token: &'a [u8], buf: &'a mut Vec<u8>) -> &'a [u8] {
    if token.iter().all(|&b| b.is_ascii() && !b.is_ascii_uppercase()) {
        return token;
    }
    buf.clear();
    if token.is_ascii() {
        buf.extend(token.iter().map(u8::to_ascii_lowercase));
        return buf;
    }
    if let Ok(s) = std::str::from_utf8(token) {
        if s.contains('Σ') {
            // Final sigma depends on context: let the standard library handle
            // it, like JavaScript does.
            for c in s.to_lowercase().chars() {
                cesu::push_code_point(buf, c as u32);
            }
            return buf;
        }
    }
    let mut i = 0;
    while i < token.len() {
        let (cp, len) = cesu::code_point_at(token, i);
        match char::from_u32(cp) {
            Some(c) => {
                for lower in c.to_lowercase() {
                    cesu::push_code_point(buf, lower as u32);
                }
            }
            None => cesu::push_code_point(buf, cp), // lone surrogate: unchanged
        }
        i += len;
    }
    buf
}

/// Length of `s` in UTF-16 code units (JavaScript `string.length`).
#[inline]
pub fn utf16_len(s: &str) -> usize {
    cesu::utf16_len(s.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lower(t: &str) -> String {
        let mut buf = Vec::new();
        cesu::decode(process_term_into(t.as_bytes(), &mut buf)).into_owned()
    }

    #[test]
    fn splits_like_javascript() {
        assert_eq!(tokenize(""), vec![""]);
        assert_eq!(tokenize("."), vec!["", ""]);
        assert_eq!(tokenize("a.b"), vec!["a", "b"]);
        assert_eq!(tokenize(".a"), vec!["", "a"]);
        assert_eq!(tokenize("a."), vec!["a", ""]);
        assert_eq!(tokenize("Hello,  world!\nfoo"), vec!["Hello", "world", "foo"]);
        assert_eq!(tokenize("über\u{00A0}café"), vec!["über", "café"]);
        assert_eq!(tokenize("a+b"), vec!["a+b"]); // '+' is a symbol, not punctuation
        assert_eq!(tokenize("a\u{10100}b"), vec!["a", "b"]); // astral punctuation
    }

    #[test]
    fn lowercases_like_javascript() {
        for t in ["abc", "ABC", "ÜBER", "İstanbul", "ΟΔΟΣ", "ὈΔΥΣΣΕΎΣ", "straße", "ǅ", "𐐀𐐁", "a😀B"]
        {
            assert_eq!(lower(t), process_term(t), "{t}");
        }
        // Lone surrogates pass through unchanged.
        let lone = cesu::from_utf16(&[0x41, 0xD83D]);
        let mut buf = Vec::new();
        assert_eq!(process_term_into(&lone, &mut buf), &cesu::from_utf16(&[0x61, 0xD83D])[..]);
    }

    #[test]
    fn splits_cesu_text() {
        let units: Vec<u16> = "a😀 b".encode_utf16().chain([0x20, 0xD83D]).collect();
        let text = cesu::from_utf16(&units);
        let mut tokens = Vec::new();
        split_token_ranges(&text, |s, e| tokens.push(text[s..e].to_vec()));
        assert_eq!(tokens.len(), 3);
        assert_eq!(cesu::decode(&tokens[0]), "a😀");
    }
}
