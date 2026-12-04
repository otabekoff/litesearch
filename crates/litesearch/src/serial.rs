//! Reading and writing MiniSearch's serialization format (versions 1 and 2),
//! so indexes can be exchanged with MiniSearch in both directions.
//!
//! Loading is resumable ([`Loader`]): the term index can be parsed in batches,
//! so a caller can yield between them. Input is validated as it is read: a
//! corrupt or hostile index yields an error, never a crash or an outsized
//! allocation. `documentIds`, `fieldIds` and `storedFields` hold arbitrary
//! user data and are handed back as raw JSON.

use crate::cesu;
use crate::index::{Index, Postings, TermData, LEN_HOLE, LEN_NULL, MAX_FIELDS, MAX_SHORT_ID};
use crate::jsfmt::{push_json_number, push_json_str};
use crate::json::{parse_id, JsonError, Parser};

/// The parts of a serialized index that are not the term index itself.
#[derive(Debug, Default)]
pub struct LoadedExtras {
    /// Raw JSON of `documentIds` (`{shortId: id}`).
    pub document_ids: Option<Vec<u8>>,
    /// Raw JSON of `fieldIds` (`{fieldName: fieldId}`).
    pub field_ids: Option<Vec<u8>>,
    /// Raw JSON of `storedFields` (`{shortId: {...}}`).
    pub stored_fields: Option<Vec<u8>>,
}

fn invalid(e: JsonError) -> String {
    format!("LiteSearch: invalid serialized index: {} at byte {}", e.message, e.pos)
}

/// Appends CESU-8 bytes as a JSON string, escaped like `JSON.stringify`
/// (including lone surrogates, as `\udXXX`).
pub(crate) fn push_json_cesu(out: &mut String, s: &[u8]) {
    if cesu::is_well_formed(s) {
        push_json_str(out, &cesu::decode(s));
        return;
    }
    out.push('"');
    let mut i = 0;
    while i < s.len() {
        let (cp, len) = cesu::code_point_at(s, i);
        if (0xD800..0xE000).contains(&cp) {
            out.push_str(&format!("\\u{cp:04x}"));
        } else if let Some(c) = char::from_u32(cp) {
            let mut tmp = String::new();
            push_json_str(&mut tmp, c.encode_utf8(&mut [0; 4]));
            out.push_str(&tmp[1..tmp.len() - 1]);
        }
        i += len;
    }
    out.push('"');
}

impl Index {
    /// Writes `{"fieldLength":…,"averageFieldLength":…,"index":…}`, the
    /// computed parts of MiniSearch's `toJSON()` output.
    pub fn to_json_parts(&self) -> String {
        let mut out = String::with_capacity(64 + self.tree.len() * 24);
        out.push_str("{\"fieldLength\":");
        self.write_field_length(&mut out);
        out.push_str(",\"averageFieldLength\":");
        self.write_avg_field_length(&mut out);
        out.push_str(",\"index\":");
        self.write_index(&mut out);
        out.push('}');
        out
    }

    /// Writes the `fieldLength` object of the serialized format.
    pub fn write_field_length(&self, out: &mut String) {
        out.push('{');
        let mut first = true;
        self.field_length.for_each_entry(|id, lengths| {
            if !first {
                out.push(',');
            }
            first = false;
            out.push('"');
            out.push_str(&id.to_string());
            out.push_str("\":[");
            for (i, &len) in lengths.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if len == LEN_HOLE || len == LEN_NULL {
                    out.push_str("null");
                } else {
                    out.push_str(&len.to_string());
                }
            }
            out.push(']');
        });
        out.push('}');
    }

    /// Writes the `averageFieldLength` array of the serialized format.
    pub fn write_avg_field_length(&self, out: &mut String) {
        out.push('[');
        for (i, avg) in self.avg_field_length.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            match avg {
                Some(a) => push_json_number(out, *a),
                None => out.push_str("null"),
            }
        }
        out.push(']');
    }

    /// Writes the `index` array of the serialized format.
    pub fn write_index(&self, out: &mut String) {
        out.push('[');
        let mut first = true;
        let mut fields: Vec<&(u32, Postings)> = Vec::new();
        self.tree.for_each(|term, data| {
            if !first {
                out.push(',');
            }
            first = false;
            out.push('[');
            push_json_cesu(out, term);
            out.push_str(",{");
            // JavaScript orders integer keys ascending.
            fields.clear();
            fields.extend(data.iter());
            fields.sort_unstable_by_key(|(f, _)| *f); // field IDs are unique
            for (i, (field_id, postings)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(&field_id.to_string());
                out.push_str("\":{");
                for (j, (doc, freq)) in postings.iter().enumerate() {
                    if j > 0 {
                        out.push(',');
                    }
                    out.push('"');
                    out.push_str(&doc.to_string());
                    out.push_str("\":");
                    out.push_str(&freq.to_string());
                }
                out.push('}');
            }
            out.push_str("}]");
        });
        out.push(']');
    }

    /// Loads an index serialized by MiniSearch or LiteSearch. Document IDs
    /// are not marked live: call [`Index::set_live_ids`] with the keys of
    /// `documentIds` (returned raw in [`LoadedExtras`]).
    pub fn from_json(json: &str) -> Result<(Index, LoadedExtras), String> {
        let mut loader = Loader::new(json.as_bytes().to_vec())?;
        while !loader.step(usize::MAX)? {}
        Ok(loader.finish())
    }
}

/// A resumable loader of serialized indexes.
///
/// [`Loader::new`] reads everything but the term index, which
/// [`Loader::step`] then parses a batch of terms at a time.
pub struct Loader {
    json: Vec<u8>,
    /// Position in `json` of the next term-index entry to parse.
    pos: usize,
    started: bool,
    done: bool,
    index: Index,
    extras: LoadedExtras,
    term: Vec<u8>,
}

impl Loader {
    /// Parses and validates a serialized index, except its term index.
    pub fn new(json: Vec<u8>) -> Result<Loader, String> {
        let mut index = Index::default();
        let mut extras = LoadedExtras::default();
        let mut version = None;
        let mut index_pos = None;
        let mut document_count = f64::NAN;
        let mut field_lengths: Vec<(u32, Vec<u32>)> = Vec::new();
        {
            let mut p = Parser::new(&json);
            let raw = |p: &mut Parser<'_>| -> Result<Vec<u8>, JsonError> {
                p.ws();
                let start = p.pos;
                p.skip_value()?;
                Ok(json[start..p.pos].to_vec())
            };
            p.object(|p, key| {
                match key {
                    b"documentCount" => document_count = p.number_or_null()?.unwrap_or(f64::NAN),
                    b"nextId" => {
                        let v = p.number()?;
                        if !(0.0..MAX_SHORT_ID as f64).contains(&v) || v.fract() != 0.0 {
                            return p.err("invalid nextId");
                        }
                        index.next_id = v as u32;
                    }
                    b"dirtCount" => index.dirt_count = p.number_or_null()?.unwrap_or(0.0),
                    b"serializationVersion" => version = p.number_or_null()?,
                    b"documentIds" => extras.document_ids = Some(raw(p)?),
                    b"fieldIds" => extras.field_ids = Some(raw(p)?),
                    b"storedFields" => extras.stored_fields = Some(raw(p)?),
                    b"averageFieldLength" => {
                        let mut avg = Vec::new();
                        p.array(|p| {
                            if avg.len() >= MAX_FIELDS as usize {
                                return p.err("too many fields");
                            }
                            avg.push(p.number_or_null()?);
                            Ok(())
                        })?;
                        index.avg_field_length = avg;
                    }
                    b"fieldLength" => {
                        // Stored once nextId is known (document IDs must be
                        // below it), after the whole object is read.
                        p.object(|p, key| {
                            let Some(doc) = parse_id(key).filter(|&d| d < MAX_SHORT_ID) else {
                                return p.err("invalid document ID in fieldLength");
                            };
                            let mut lengths = Vec::new();
                            p.array(|p| {
                                if lengths.len() >= MAX_FIELDS as usize {
                                    return p.err("too many fields");
                                }
                                lengths.push(match p.number_or_null()? {
                                    None => LEN_NULL,
                                    Some(v) => v.clamp(0.0, (LEN_NULL - 1) as f64) as u32,
                                });
                                Ok(())
                            })?;
                            field_lengths.push((doc, lengths));
                            Ok(())
                        })?;
                    }
                    b"index" => {
                        p.ws();
                        index_pos = Some(p.pos);
                        p.skip_value()?;
                    }
                    _ => p.skip_value()?,
                }
                Ok(())
            })
            .map_err(invalid)?;
            p.end().map_err(invalid)?;
        }
        if version != Some(1.0) && version != Some(2.0) {
            return Err("LiteSearch: cannot deserialize an index created with an incompatible version".into());
        }
        for (doc, lengths) in field_lengths {
            if doc >= index.next_id {
                return Err("LiteSearch: invalid serialized index: document ID beyond nextId in fieldLength".into());
            }
            if index.field_length.try_insert_entry(doc, &lengths).is_err() {
                return Err("LiteSearch: invalid serialized index: too large".into());
            }
        }
        index.document_count = document_count;
        Ok(Loader {
            pos: index_pos.unwrap_or(0),
            started: false,
            done: index_pos.is_none(),
            json,
            index,
            extras,
            term: Vec::new(),
        })
    }

    /// Parses up to `max_terms` terms of the term index. Returns whether the
    /// whole index has been parsed.
    pub fn step(&mut self, max_terms: usize) -> Result<bool, String> {
        if self.done {
            return Ok(true);
        }
        let mut p = Parser::at(&self.json, self.pos);
        if !self.started {
            p.expect(b'[', "expected an array").map_err(invalid)?;
            self.started = true;
            if p.eat(b']') {
                self.done = true;
                return Ok(true);
            }
        }
        let mut parsed = 0;
        while parsed < max_terms {
            let data = parse_entry(&mut p, &mut self.term).map_err(invalid)?;
            self.index.tree.insert(&self.term, data);
            parsed += 1;
            if p.eat(b',') {
                continue;
            }
            p.expect(b']', "expected ',' or ']'").map_err(invalid)?;
            self.done = true;
            break;
        }
        self.pos = p.pos;
        Ok(self.done)
    }

    /// The loaded index (call after [`Loader::step`] returned `true`).
    pub fn finish(self) -> (Index, LoadedExtras) {
        (self.index, self.extras)
    }
}

/// Parses one `[term, {fieldId: postings}]` entry into `term` and its data.
fn parse_entry(p: &mut Parser<'_>, term: &mut Vec<u8>) -> Result<TermData, JsonError> {
    p.expect(b'[', "expected a [term, data] entry")?;
    p.ws();
    p.string_into(term)?;
    p.expect(b',', "expected ','")?;
    let mut data = TermData::new();
    p.object(|p, field_key| {
        let Some(field_id) = parse_id(field_key).filter(|&f| f < MAX_FIELDS) else {
            return p.err("invalid field ID");
        };
        let mut postings = Postings::new();
        parse_postings(p, &mut postings)?;
        postings.sort_unstable_by_key(|&(doc, _)| doc);
        postings.dedup_by_key(|&mut (doc, _)| doc);
        postings.shrink_to_fit();
        data.push((field_id, postings));
        Ok(())
    })?;
    // Ignore anything after the data, like MiniSearch.
    while p.eat(b',') {
        p.skip_value()?;
    }
    p.expect(b']', "expected ']'")?;
    // Object.keys() enumerates integer keys in ascending order.
    data.sort_unstable_by_key(|(f, _)| *f);
    data.dedup_by_key(|(f, _)| *f);
    Ok(data)
}

/// Postings: `{shortId: freq}`, or `{"ds": {shortId: freq}}` in version 1.
fn parse_postings(p: &mut Parser<'_>, postings: &mut Postings) -> Result<(), JsonError> {
    p.object(|p, k| {
        if k == b"ds" {
            postings.clear();
            // Version 1 nests one level; deeper nesting is invalid.
            return p.object(|p, k| match parse_id(k) {
                Some(doc) if doc < MAX_SHORT_ID => {
                    let freq = p.number()?;
                    postings.push((doc, freq.clamp(0.0, u32::MAX as f64) as u32));
                    Ok(())
                }
                _ => p.skip_value(),
            });
        }
        match parse_id(k) {
            Some(doc) if doc < MAX_SHORT_ID => {
                let freq = p.number()?;
                postings.push((doc, freq.clamp(0.0, u32::MAX as f64) as u32));
                Ok(())
            }
            _ => p.skip_value(),
        }
    })
}
