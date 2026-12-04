//! Helpers that reproduce JavaScript formatting and object-key semantics, so
//! serialized output and result ordering match MiniSearch byte for byte.

use std::fmt::Write;

/// Appends `x` formatted like JavaScript `String(x)`.
pub fn push_js_number(out: &mut String, x: f64) {
    if x == 0.0 {
        out.push('0'); // also -0
        return;
    }
    if x.is_nan() {
        out.push_str("NaN");
        return;
    }
    if x.is_infinite() {
        out.push_str(if x > 0.0 { "Infinity" } else { "-Infinity" });
        return;
    }
    let a = x.abs();
    if (1e-6..1e21).contains(&a) {
        let _ = write!(out, "{}", x);
    } else {
        let s = format!("{:e}", x);
        match s.find('e') {
            Some(p) if !s[p + 1..].starts_with('-') => {
                out.push_str(&s[..=p]);
                out.push('+');
                out.push_str(&s[p + 1..]);
            }
            _ => out.push_str(&s),
        }
    }
}

/// Appends `x` like `JSON.stringify(x)`: non-finite numbers become `null`.
pub fn push_json_number(out: &mut String, x: f64) {
    if x.is_finite() {
        push_js_number(out, x)
    } else {
        out.push_str("null")
    }
}

/// Appends `x` as JSON, writing non-finite numbers as the strings `"NaN"`,
/// `"Infinity"` or `"-Infinity"` so they survive the trip to JavaScript.
pub fn push_json_number_lossless(out: &mut String, x: f64) {
    if x.is_finite() {
        push_js_number(out, x)
    } else {
        out.push('"');
        push_js_number(out, x);
        out.push('"');
    }
}

/// Appends `s` as a JSON string literal, escaped like `JSON.stringify`.
pub fn push_json_str(out: &mut String, s: &str) {
    out.reserve(s.len() + 2);
    out.push('"');
    let bytes = s.as_bytes();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc: &str = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0x08 => "\\b",
            0x0c => "\\f",
            0..=0x1f => "",
            _ => continue,
        };
        out.push_str(&s[start..i]);
        if esc.is_empty() {
            let _ = write!(out, "\\u{:04x}", b);
        } else {
            out.push_str(esc);
        }
        start = i + 1;
    }
    out.push_str(&s[start..]);
    out.push('"');
}

/// If `s` is a JavaScript array index (a canonical integer below 2^32 - 1),
/// returns its value. Such keys come first, in ascending order, when a
/// JavaScript object's keys are enumerated.
pub fn array_index(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 10 || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if b.len() > 1 && b[0] == b'0' {
        return None;
    }
    let v: u64 = s.parse().ok()?;
    if v < 4_294_967_295 {
        Some(v as u32)
    } else {
        None
    }
}

/// JavaScript `Math.round`.
#[inline]
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(x: f64) -> String {
        let mut s = String::new();
        push_js_number(&mut s, x);
        s
    }

    #[test]
    fn numbers_like_javascript() {
        assert_eq!(num(100.0), "100");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(num(1e21), "1e+21");
        assert_eq!(num(1e-6), "0.000001");
        assert_eq!(num(1e-7), "1e-7");
        assert_eq!(num(1.5e-8), "1.5e-8");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(123456789012345680000.0), "123456789012345680000");
    }

    #[test]
    fn array_indexes() {
        assert_eq!(array_index("0"), Some(0));
        assert_eq!(array_index("2015"), Some(2015));
        assert_eq!(array_index("01"), None);
        assert_eq!(array_index("4294967295"), None);
        assert_eq!(array_index("abc"), None);
        assert_eq!(array_index(""), None);
    }

    #[test]
    fn json_strings() {
        let mut s = String::new();
        push_json_str(&mut s, "a\"b\\c\n\u{1}é");
        assert_eq!(s, "\"a\\\"b\\\\c\\n\\u0001é\"");
    }
}
