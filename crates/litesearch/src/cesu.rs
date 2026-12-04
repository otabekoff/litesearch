//! CESU-8: UTF-8, except that characters outside the Basic Multilingual Plane
//! are stored as two 3-byte UTF-16 surrogates instead of one 4-byte sequence.
//!
//! MiniSearch compares keys by UTF-16 code unit (JavaScript strings), so its
//! radix tree can split an emoji's surrogate pair across two nodes, and its
//! edit distances count such characters as 2. Storing tree keys in CESU-8 gives
//! every UTF-16 code unit its own byte sequence, so the Rust tree behaves the
//! same way. For text without such characters, CESU-8 and UTF-8 are the same
//! bytes, and conversion is free.

use std::borrow::Cow;

/// Encodes a string as CESU-8.
#[inline]
pub fn encode(s: &str) -> Cow<'_, [u8]> {
    let bytes = s.as_bytes();
    if !bytes.iter().any(|&b| b >= 0xF0) {
        return Cow::Borrowed(bytes);
    }
    let mut out = Vec::with_capacity(bytes.len() + 4);
    let mut buf = [0u16; 2];
    for c in s.chars() {
        if (c as u32) < 0x10000 {
            let mut tmp = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut tmp).as_bytes());
        } else {
            for &unit in c.encode_utf16(&mut buf).iter() {
                push_unit(&mut out, unit);
            }
        }
    }
    Cow::Owned(out)
}

/// Encodes UTF-16 code units (possibly with lone surrogates) as CESU-8.
pub fn from_utf16(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len() + 8);
    for &u in units {
        push_unit(&mut out, u);
    }
    out
}

/// Appends one UTF-16 code unit as CESU-8.
#[inline]
pub fn push_unit(out: &mut Vec<u8>, unit: u16) {
    let u = unit as u32;
    if u < 0x80 {
        out.push(u as u8);
    } else if u < 0x800 {
        out.push(0xC0 | (u >> 6) as u8);
        out.push(0x80 | (u & 0x3F) as u8);
    } else {
        out.push(0xE0 | (u >> 12) as u8);
        out.push(0x80 | ((u >> 6) & 0x3F) as u8);
        out.push(0x80 | (u & 0x3F) as u8);
    }
}

/// Whether CESU-8 bytes contain an encoded surrogate (so are not UTF-8).
#[inline]
fn has_surrogates(b: &[u8]) -> bool {
    b.windows(2).any(|w| w[0] == 0xED && w[1] >= 0xA0)
}

/// Decodes CESU-8 bytes produced by [`encode`] (or a concatenation of whole
/// units of them) back to a string. A lone surrogate becomes U+FFFD.
#[inline]
pub fn decode(b: &[u8]) -> Cow<'_, str> {
    if !has_surrogates(b) {
        // SAFETY: CESU-8 without surrogates is UTF-8, and keys are only ever
        // built from whole code units of valid input.
        return Cow::Borrowed(unsafe { std::str::from_utf8_unchecked(b) });
    }
    let units: Vec<u16> = Units::new(b).collect();
    Cow::Owned(String::from_utf16_lossy(&units))
}

/// Converts UTF-8 or CESU-8 bytes to CESU-8 (4-byte UTF-8 sequences become
/// surrogate pairs). Borrows when there is nothing to convert.
#[inline]
pub fn normalize(b: &[u8]) -> Cow<'_, [u8]> {
    if !b.iter().any(|&x| x >= 0xF0) {
        return Cow::Borrowed(b);
    }
    let mut out = Vec::with_capacity(b.len() + 4);
    let mut i = 0;
    while i < b.len() {
        let (cp, len) = code_point_at(b, i);
        push_code_point(&mut out, cp);
        i += len.max(1);
    }
    Cow::Owned(out)
}

/// Whether `i` is a code unit boundary of `b`.
#[inline]
pub fn is_boundary(b: &[u8], i: usize) -> bool {
    i >= b.len() || (b[i] & 0xC0) != 0x80
}

/// Decodes the first UTF-16 code unit of `b` (CESU-8, or UTF-8 whose 4-byte
/// sequences yield their high surrogate). Never panics: empty or truncated
/// input decodes as best it can.
#[inline]
pub fn unit_at(b: &[u8]) -> u16 {
    if b.is_empty() {
        return 0;
    }
    let (cp, _) = code_point_at(b, 0);
    if cp >= 0x10000 {
        (0xD800 + ((cp - 0x10000) >> 10)) as u16
    } else {
        cp as u16
    }
}

/// Length in bytes of the common prefix of `a` and `b`, at a unit boundary.
#[inline]
pub fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let mut n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !is_boundary(a, n) {
        n -= 1;
    }
    n
}

/// Decodes the code point starting at `b[i]`, from UTF-8 or CESU-8 (a CESU-8
/// surrogate pair yields one code point; a lone surrogate yields itself).
/// Returns the code point and its byte length. Never panics: truncated input
/// yields U+FFFD for the remaining bytes.
#[inline]
pub fn code_point_at(b: &[u8], i: usize) -> (u32, usize) {
    let b0 = b[i] as u32;
    if b0 < 0x80 {
        return (b0, 1);
    }
    let cont = |k: usize| b.get(i + k).map_or(0, |&x| x as u32 & 0x3F);
    let avail = b.len() - i;
    if b0 < 0xE0 {
        if avail < 2 {
            return (0xFFFD, avail);
        }
        (((b0 & 0x1F) << 6) | cont(1), 2)
    } else if b0 < 0xF0 {
        if avail < 3 {
            return (0xFFFD, avail);
        }
        let cp = ((b0 & 0x0F) << 12) | (cont(1) << 6) | cont(2);
        if (0xD800..0xDC00).contains(&cp) && avail >= 6 && b[i + 3] == 0xED {
            let lo = ((b[i + 3] as u32 & 0x0F) << 12) | (cont(4) << 6) | cont(5);
            if (0xDC00..0xE000).contains(&lo) {
                return (0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00), 6);
            }
        }
        (cp, 3)
    } else {
        if avail < 4 {
            return (0xFFFD, avail);
        }
        (((b0 & 0x07) << 18) | (cont(1) << 12) | (cont(2) << 6) | cont(3), 4)
    }
}

/// Appends a code point (or a lone surrogate) as CESU-8.
#[inline]
pub fn push_code_point(out: &mut Vec<u8>, cp: u32) {
    if cp >= 0x10000 {
        let c = cp - 0x10000;
        push_unit(out, (0xD800 + (c >> 10)) as u16);
        push_unit(out, (0xDC00 + (c & 0x3FF)) as u16);
    } else {
        push_unit(out, cp as u16);
    }
}

/// Whether CESU-8 bytes are well-formed (no lone surrogate), so they decode
/// to a string without loss.
pub fn is_well_formed(b: &[u8]) -> bool {
    let mut i = 0;
    while i < b.len() {
        let (cp, len) = code_point_at(b, i);
        if (0xD800..0xE000).contains(&cp) {
            return false;
        }
        i += len;
    }
    true
}

/// Number of UTF-16 code units in UTF-8 or CESU-8 bytes.
#[inline]
pub fn utf16_len(b: &[u8]) -> usize {
    b.iter().map(|&x| ((x & 0xC0) != 0x80) as usize + (x >= 0xF0) as usize).sum()
}

/// Number of UTF-16 code units in CESU-8 bytes.
#[inline]
pub fn unit_count(b: &[u8]) -> usize {
    b.iter().filter(|&&x| (x & 0xC0) != 0x80).count()
}

/// Iterator over the UTF-16 code units of CESU-8 (or UTF-8) bytes. Never
/// panics on truncated input.
pub struct Units<'a> {
    b: &'a [u8],
    pos: usize,
    low: Option<u16>,
}

impl<'a> Units<'a> {
    #[inline]
    pub fn new(b: &'a [u8]) -> Self {
        Units { b, pos: 0, low: None }
    }
}

impl Iterator for Units<'_> {
    type Item = u16;

    #[inline]
    fn next(&mut self) -> Option<u16> {
        if let Some(low) = self.low.take() {
            return Some(low);
        }
        let b = *self.b.get(self.pos)?;
        if b < 0x80 {
            self.pos += 1;
            return Some(b as u16);
        }
        // One CESU-8 unit at a time (a surrogate pair is two units).
        let len = if b < 0xE0 {
            2
        } else if b < 0xF0 {
            3
        } else {
            4
        };
        let end = (self.pos + len).min(self.b.len());
        let (cp, _) = code_point_at(&self.b[..end], self.pos);
        self.pos = end;
        if cp >= 0x10000 {
            let c = cp - 0x10000;
            self.low = Some((0xDC00 + (c & 0x3FF)) as u16);
            Some((0xD800 + (c >> 10)) as u16)
        } else {
            Some(cp as u16)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for s in ["", "abc", "café", "日本語", "a😀b", "😀😁", "𝔘𝔫𝔦"] {
            let e = encode(s);
            assert_eq!(decode(&e), s);
            assert_eq!(unit_count(&e), s.encode_utf16().count(), "{s}");
            assert_eq!(Units::new(&e).collect::<Vec<_>>(), s.encode_utf16().collect::<Vec<_>>());
        }
        assert!(matches!(encode("café"), Cow::Borrowed(_)));
    }

    #[test]
    fn never_panics_on_truncated_or_utf8_input() {
        for b in [&[0xE2u8][..], &[0xE2, 0x82], &[0xF0, 0x9F], &[0xC3], &"😀".as_bytes()[..3], "a😀".as_bytes(), &[]]
        {
            let _: Vec<u16> = Units::new(b).collect();
            let _ = unit_at(b);
            let n = normalize(b);
            let _ = decode(&n);
            let _ = is_well_formed(b);
            let _ = utf16_len(b);
        }
        assert_eq!(Units::new("😀".as_bytes()).collect::<Vec<_>>(), "😀".encode_utf16().collect::<Vec<_>>());
        assert_eq!(normalize("a😀".as_bytes()).as_ref(), encode("a😀").as_ref());
    }

    #[test]
    fn decodes_both_encodings() {
        let utf8 = "a😀é".as_bytes();
        let cesu = encode("a😀é");
        for b in [utf8, &cesu[..]] {
            let mut i = 0;
            let mut cps = Vec::new();
            while i < b.len() {
                let (cp, len) = code_point_at(b, i);
                cps.push(cp);
                i += len;
            }
            assert_eq!(cps, vec!['a' as u32, 0x1F600, 0xE9]);
            assert_eq!(utf16_len(b), 4);
        }
        let lone = from_utf16(&[0x61, 0xD83D]);
        assert!(!is_well_formed(&lone));
        assert_eq!(code_point_at(&lone, 1), (0xD83D, 3));
        assert_eq!(code_point_at(&[0xE2, 0x82], 0), (0xFFFD, 2)); // truncated
    }

    #[test]
    fn surrogate_pairs_can_split() {
        let a = encode("😀");
        let b = encode("😁");
        // Same high surrogate: one shared code unit (3 bytes).
        assert_eq!(common_prefix(&a, &b), 3);
    }
}
