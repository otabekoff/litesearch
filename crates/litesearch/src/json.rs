//! A small, strict JSON pull parser for loading serialized indexes.
//!
//! - Strings decode to CESU-8 (see [`crate::cesu`]), so `\uXXXX` escapes of
//!   lone surrogates, which `JSON.stringify` produces for such strings, are
//!   kept exactly.
//! - Skipping values is iterative, so deeply nested input cannot overflow the
//!   stack.
//! - Errors carry the byte position; the parser never panics on any input.

use crate::cesu;

/// A JSON syntax error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    /// Byte offset in the input.
    pub pos: usize,
    pub message: &'static str,
}

pub(crate) type Result<T> = std::result::Result<T, JsonError>;

pub(crate) struct Parser<'a> {
    b: &'a [u8],
    pub(crate) pos: usize,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(b: &'a [u8]) -> Self {
        Parser { b, pos: 0 }
    }

    pub(crate) fn at(b: &'a [u8], pos: usize) -> Self {
        Parser { b, pos }
    }

    pub(crate) fn err<T>(&self, message: &'static str) -> Result<T> {
        Err(JsonError { pos: self.pos, message })
    }

    #[inline]
    pub(crate) fn ws(&mut self) {
        while let Some(&c) = self.b.get(self.pos) {
            if c == b' ' || c == b'\n' || c == b'\r' || c == b'\t' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    #[inline]
    pub(crate) fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.b.get(self.pos).copied()
    }

    #[inline]
    pub(crate) fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    #[inline]
    pub(crate) fn expect(&mut self, c: u8, message: &'static str) -> Result<()> {
        if self.eat(c) {
            Ok(())
        } else {
            self.err(message)
        }
    }

    pub(crate) fn end(&mut self) -> Result<()> {
        if self.peek().is_some() {
            return self.err("unexpected data after the end");
        }
        Ok(())
    }

    /// Parses a string into `out` (CESU-8), replacing its content.
    pub(crate) fn string_into(&mut self, out: &mut Vec<u8>) -> Result<()> {
        out.clear();
        self.expect(b'"', "expected a string")?;
        loop {
            // Copy a run of plain ASCII and 2-3 byte sequences at once.
            let start = self.pos;
            while let Some(&c) = self.b.get(self.pos) {
                if c == b'"' || c == b'\\' || !(0x20..0xF0).contains(&c) {
                    break;
                }
                self.pos += 1;
            }
            out.extend_from_slice(&self.b[start..self.pos]);
            match self.b.get(self.pos) {
                None => return self.err("unterminated string"),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(());
                }
                Some(b'\\') => {
                    self.pos += 1;
                    let Some(&e) = self.b.get(self.pos) else { return self.err("unterminated string") };
                    self.pos += 1;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0C),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let Some(hex) = self.b.get(self.pos..self.pos + 4) else {
                                return self.err("invalid \\u escape");
                            };
                            let mut unit = 0u16;
                            for &h in hex {
                                let d = match h {
                                    b'0'..=b'9' => h - b'0',
                                    b'a'..=b'f' => h - b'a' + 10,
                                    b'A'..=b'F' => h - b'A' + 10,
                                    _ => return self.err("invalid \\u escape"),
                                };
                                unit = unit << 4 | d as u16;
                            }
                            self.pos += 4;
                            cesu::push_unit(out, unit);
                        }
                        _ => return self.err("invalid escape"),
                    }
                }
                Some(&c) if c < 0x20 => return self.err("control character in string"),
                Some(_) => {
                    // A 4-byte UTF-8 sequence: store it as a surrogate pair.
                    let (cp, len) = cesu::code_point_at(self.b, self.pos);
                    cesu::push_code_point(out, cp);
                    self.pos += len;
                }
            }
        }
    }

    /// Parses a number.
    pub(crate) fn number(&mut self) -> Result<f64> {
        self.ws();
        let start = self.pos;
        while let Some(&c) = self.b.get(self.pos) {
            if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E') {
                self.pos += 1;
            } else {
                break;
            }
        }
        // The run is ASCII by construction.
        let text = std::str::from_utf8(&self.b[start..self.pos]).unwrap_or("");
        match text.parse::<f64>() {
            Ok(v) if !text.is_empty() && !text.starts_with('+') => Ok(v),
            _ => {
                self.pos = start;
                self.err("expected a number")
            }
        }
    }

    /// Parses a number or `null` (as `None`).
    pub(crate) fn number_or_null(&mut self) -> Result<Option<f64>> {
        if self.peek() == Some(b'n') {
            self.literal(b"null")?;
            return Ok(None);
        }
        self.number().map(Some)
    }

    fn literal(&mut self, word: &[u8]) -> Result<()> {
        if self.b[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(())
        } else {
            self.err("invalid literal")
        }
    }

    /// Skips one value (of any depth, without recursion).
    pub(crate) fn skip_value(&mut self) -> Result<()> {
        // Open containers: true for objects, false for arrays.
        let mut stack: Vec<bool> = Vec::new();
        let mut scratch = Vec::new();
        loop {
            // Parse a value (opening containers as needed).
            match self.peek() {
                None => return self.err("unexpected end of input"),
                Some(c @ (b'{' | b'[')) => {
                    self.pos += 1;
                    let is_object = c == b'{';
                    let close = if is_object { b'}' } else { b']' };
                    if self.eat(close) {
                        // Empty container: a complete value.
                    } else {
                        stack.push(is_object);
                        if is_object {
                            self.string_into(&mut scratch)?;
                            self.expect(b':', "expected ':'")?;
                        }
                        continue;
                    }
                }
                Some(b'"') => self.string_into(&mut scratch)?,
                Some(b't') => self.literal(b"true")?,
                Some(b'f') => self.literal(b"false")?,
                Some(b'n') => self.literal(b"null")?,
                Some(_) => {
                    self.number()?;
                }
            }
            // After a value: close containers, or move to the next element.
            loop {
                let Some(&is_object) = stack.last() else { return Ok(()) };
                let close = if is_object { b'}' } else { b']' };
                if self.eat(b',') {
                    if is_object {
                        self.string_into(&mut scratch)?;
                        self.expect(b':', "expected ':'")?;
                    }
                    break;
                } else if self.eat(close) {
                    stack.pop();
                } else {
                    return self.err("expected ',' or a closing bracket");
                }
            }
        }
    }

    /// Iterates the members of an object, calling `f(parser, key)` with the
    /// parser positioned at the value, which `f` must consume.
    pub(crate) fn object(&mut self, mut f: impl FnMut(&mut Self, &[u8]) -> Result<()>) -> Result<()> {
        self.expect(b'{', "expected an object")?;
        if self.eat(b'}') {
            return Ok(());
        }
        let mut key = Vec::new();
        loop {
            self.ws();
            self.string_into(&mut key)?;
            self.expect(b':', "expected ':'")?;
            f(self, &key)?;
            if self.eat(b',') {
                continue;
            }
            return self.expect(b'}', "expected ',' or '}'");
        }
    }

    /// Iterates the elements of an array, calling `f(parser)` with the parser
    /// positioned at each element, which `f` must consume.
    pub(crate) fn array(&mut self, mut f: impl FnMut(&mut Self) -> Result<()>) -> Result<()> {
        self.expect(b'[', "expected an array")?;
        if self.eat(b']') {
            return Ok(());
        }
        loop {
            f(self)?;
            if self.eat(b',') {
                continue;
            }
            return self.expect(b']', "expected ',' or ']'");
        }
    }
}

/// Parses an object key holding a non-negative integer (a short ID or field
/// ID), like `parseInt(key, 10)` on keys written by `JSON.stringify`.
pub(crate) fn parse_id(key: &[u8]) -> Option<u32> {
    if key.is_empty() || key.len() > 10 || !key.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let v = key.iter().fold(0u64, |v, &d| v * 10 + (d - b'0') as u64);
    u32::try_from(v).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_strings_and_escapes() {
        let mut out = Vec::new();
        Parser::new(br#""a\"b\\c\u00e9\ud83d\ude00\ud835 x""#).string_into(&mut out).unwrap();
        let expected = cesu::from_utf16(&"a\"b\\cé😀".encode_utf16().chain([0xD835, 0x20, 0x78]).collect::<Vec<_>>());
        assert_eq!(out, expected);
        Parser::new("\"😀\"".as_bytes()).string_into(&mut out).unwrap();
        assert_eq!(out, cesu::encode("😀").as_ref());
    }

    #[test]
    fn skips_nested_values_without_recursion() {
        let deep = "[".repeat(100_000) + &"]".repeat(100_000);
        let mut p = Parser::new(deep.as_bytes());
        p.skip_value().unwrap();
        p.end().unwrap();
        let mut p = Parser::new(br#"{"a":[1,{"b":"c"},null,true,-1.5e3],"d":{}} "#);
        p.skip_value().unwrap();
        p.end().unwrap();
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        for input in [
            "",
            "{",
            "[1,",
            "\"abc",
            "{\"a\"}",
            "[1 2]",
            "tru",
            "-",
            "\"\\u12\"",
            "{\"a\":1,}",
            "[\"a\":1]",
            "{\"a\":1]",
        ] {
            let mut p = Parser::new(input.as_bytes());
            assert!(p.skip_value().and_then(|_| p.end()).is_err(), "{input}");
        }
    }

    #[test]
    fn parses_numbers() {
        assert_eq!(Parser::new(b"4.912345678").number().unwrap(), 4.912345678);
        assert_eq!(Parser::new(b"-0").number().unwrap(), 0.0);
        assert_eq!(Parser::new(b"null").number_or_null().unwrap(), None);
        assert!(Parser::new(b"+1").number().is_err());
        assert_eq!(parse_id(b"42"), Some(42));
        assert_eq!(parse_id(b"99999999999"), None);
    }
}
