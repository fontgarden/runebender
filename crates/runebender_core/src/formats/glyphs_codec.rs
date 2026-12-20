// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared single-file Glyphs parsing and numeric serialization.

use glyphslib::{Font, Plist};

/// Glyphs 3 sources can retain Glyphs 2 spellings for classes, groups and anchors.
/// Normalize the typed projection only. The writer patches the untouched native record.
pub(super) fn parse(text: &str) -> Result<Font, Box<dyn std::error::Error>> {
    let parsed = Font::load_str(text);
    // Metric records also use position, typically with numeric values.
    // Avoid parsing the entire source twice for those common files.
    let legacy_keys = || {
        text.contains("leftKerningGroup")
            || text.contains("rightKerningGroup")
            || text.match_indices("position").any(|(offset, key)| {
                text[offset + key.len()..]
                    .trim_start_matches('"')
                    .trim_start()
                    .strip_prefix('=')
                    .is_some_and(|v| v.trim_start().starts_with("\"{"))
            })
    };
    if matches!(parsed, Ok(Font::Glyphs2(_))) || (parsed.is_ok() && !legacy_keys()) {
        return parsed;
    }
    let mut raw = Plist::parse(text)?;
    let Plist::Dictionary(root) = &mut raw else {
        return parsed;
    };
    if root.get(".formatVersion").and_then(Plist::as_i64) != Some(3) {
        return parsed;
    }
    let mut changed = false;
    if let Some(Plist::Array(glyphs)) = root.get_mut("glyphs") {
        for glyph in glyphs {
            let Plist::Dictionary(fields) = glyph else {
                continue;
            };
            for (legacy, key) in [
                ("leftKerningGroup", "kernLeft"),
                ("rightKerningGroup", "kernRight"),
            ] {
                if !fields.contains_key(key)
                    && let Some(value) = fields.remove(legacy)
                {
                    fields.insert(key.into(), value);
                    changed = true;
                }
            }
            if let Some(Plist::Array(layers)) = fields.get_mut("layers") {
                for layer in layers {
                    changed |= normalize_anchors(layer)?;
                }
            }
        }
    }
    if let Some(Plist::Array(instances)) = root.get_mut("instances") {
        changed |= normalize_classes(instances);
    }
    if !changed {
        return parsed;
    }
    Font::load_str(&encode_native(&raw))
}

fn normalize_anchors(layer: &mut Plist) -> Result<bool, Box<dyn std::error::Error>> {
    let Plist::Dictionary(fields) = layer else {
        return Ok(false);
    };
    let Some(Plist::Array(anchors)) = fields.get_mut("anchors") else {
        return Ok(false);
    };
    let mut changed = false;
    for anchor in anchors {
        let Plist::Dictionary(fields) = anchor else {
            continue;
        };
        if fields.contains_key("pos") {
            continue;
        }
        let Some(Plist::String(value)) = fields.get("position") else {
            continue;
        };
        let (x, y) = value
            .trim()
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .and_then(|v| v.split_once(','))
            .ok_or("invalid legacy anchor position")?;
        let coords = [x.trim().parse::<f64>()?, y.trim().parse::<f64>()?];
        if !coords.iter().all(|v| v.is_finite()) {
            return Err("nonfinite anchor position".into());
        }
        fields.insert(
            "pos".into(),
            Plist::Array(coords.into_iter().map(Plist::Float).collect()),
        );
        changed = true;
    }
    Ok(changed)
}

fn normalize_classes(instances: &mut [Plist]) -> bool {
    let mut changed = false;
    for instance in instances {
        let Plist::Dictionary(fields) = instance else {
            continue;
        };
        for field in ["weightClass", "widthClass"] {
            let Some(value @ Plist::String(_)) = fields.get_mut(field) else {
                continue;
            };
            let name = value
                .as_str()
                .unwrap_or_default()
                .replace(' ', "")
                .to_ascii_lowercase();
            let number = match (field, name.as_str()) {
                ("weightClass", "thin") => 100,
                ("weightClass", "extralight" | "ultralight") => 200,
                ("weightClass", "light") => 300,
                ("weightClass", "" | "normal" | "regular") => 400,
                ("weightClass", "medium") => 500,
                ("weightClass", "demibold" | "semibold") => 600,
                ("weightClass", "bold") => 700,
                ("weightClass", "ultrabold" | "extrabold") => 800,
                ("weightClass", "black" | "heavy") => 900,
                ("widthClass", "ultracondensed") => 1,
                ("widthClass", "extracondensed") => 2,
                ("widthClass", "condensed") => 3,
                ("widthClass", "semicondensed") => 4,
                ("widthClass", "" | "medium(normal)") => 5,
                ("widthClass", "semiexpanded") => 6,
                ("widthClass", "expanded") => 7,
                ("widthClass", "extraexpanded") => 8,
                ("widthClass", "ultraexpanded") => 9,
                _ => continue,
            };
            *value = Plist::Integer(number);
            changed = true;
        }
    }
    changed
}

use std::collections::{BTreeMap, HashMap, HashSet};

/// Exact integer boundary of IEEE 754 `f64` (`2^53`).
const MAX_EXACT_F64_INT: f64 = 9_007_199_254_740_992.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArrayStyle {
    Multiline,
    Compact,
    Nodes,
}

fn key_array_style(key: &str) -> ArrayStyle {
    match key {
        "nodes" => ArrayStyle::Nodes,
        "pos" | "scale" | "origin" | "target" | "unicode" => ArrayStyle::Compact,
        _ => ArrayStyle::Multiline,
    }
}

/// Compare two native `Plist` values, treating integral floats and integers as equal.
///
/// `OpenStep` plists carry no separate integer/float tag; Glyphs writes whole numbers without `.0`.
pub(super) fn same_native_value(left: &Plist, right: &Plist) -> bool {
    match (left, right) {
        (Plist::Float(a), Plist::Float(b)) => a == b,
        (Plist::Float(a), Plist::Integer(b)) | (Plist::Integer(b), Plist::Float(a)) => {
            #[expect(
                clippy::cast_precision_loss,
                reason = "bounded to exact f64 integer range <= 2^53"
            )]
            {
                a.is_finite()
                    && a.fract() == 0.0
                    && a.abs() <= MAX_EXACT_F64_INT
                    && (*b as f64) == *a
            }
        }
        (Plist::Array(a), Plist::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_native_value(a, b))
        }
        (Plist::Dictionary(a), Plist::Dictionary(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, value)| {
                    b.get(key)
                        .is_some_and(|other| same_native_value(value, other))
                })
        }
        _ => left == right,
    }
}

/// The `OpenStep` serializer rounds all floats to four decimal places.
/// Keep its escaping rules for strings and data, emit real numbers at full precision without `.0`
/// on whole numbers, and format arrays in Glyphs App's canonical multiline/compact layout.
pub(super) fn encode_native(raw: &Plist) -> String {
    let mut encoded = String::new();
    encode_value(raw, ArrayStyle::Multiline, &mut encoded);
    encoded.push('\n');
    encoded
}

fn encode_value(value: &Plist, style: ArrayStyle, text: &mut String) {
    match value {
        Plist::Float(number) => {
            if number.is_finite() && number.fract() == 0.0 && number.abs() <= MAX_EXACT_F64_INT {
                let whole = if *number == 0.0 {
                    0_i64
                } else {
                    *number as i64
                };
                text.push_str(&whole.to_string());
            } else {
                text.push_str(&number.to_string());
            }
        }
        Plist::Integer(number) => text.push_str(&number.to_string()),
        Plist::Array(items) => {
            if items.is_empty() {
                text.push_str("(\n)");
                return;
            }
            if style == ArrayStyle::Compact {
                text.push('(');
                for (i, item) in items.iter().enumerate() {
                    if i != 0 {
                        text.push(',');
                    }
                    encode_value(item, ArrayStyle::Multiline, text);
                }
                text.push(')');
                return;
            }
            let item_style = if style == ArrayStyle::Nodes {
                ArrayStyle::Compact
            } else {
                ArrayStyle::Multiline
            };
            text.push_str("(\n");
            for (i, item) in items.iter().enumerate() {
                if i != 0 {
                    text.push_str(",\n");
                }
                encode_value(item, item_style, text);
            }
            text.push_str("\n)");
        }
        Plist::Dictionary(entries) => {
            text.push_str("{\n");
            for (key, item) in entries {
                text.push_str(&Plist::String(key.to_string()).to_string());
                text.push_str(" = ");
                encode_value(item, key_array_style(key), text);
                text.push_str(";\n");
            }
            text.push('}');
        }
        Plist::String(_) | Plist::Data(_) => text.push_str(&value.to_string()),
    }
}

/// Patch `original` in place so unchanged dictionary entries and array records retain their
/// exact original bytes, key order, and formatting.
///
/// Falls back to [`encode_native`] if scanning fails or the patched output does not reparse to
/// the exact same [`Plist`] value as `after`.
pub(super) fn patch_native_text(original: &str, before: &Plist, after: &Plist) -> String {
    if same_native_value(before, after) {
        return original.to_owned();
    }
    if let Some(patched) = try_patch_root(original, before, after)
        && let Ok(decoded) = Plist::parse(&patched)
        && same_native_value(after, &decoded)
    {
        return patched;
    }
    encode_native(after)
}

fn try_patch_root(original: &str, before: &Plist, after: &Plist) -> Option<String> {
    let mut cursor = Scanner::new(original);
    cursor.skip_ws();
    let start = cursor.pos;
    let end = cursor.scan_value()?;
    cursor.skip_ws();
    if cursor.pos != original.len() {
        return None;
    }
    let body = patch_value_span(original, start, end, ArrayStyle::Multiline, before, after)?;
    let mut out = String::with_capacity(original.len().min(body.len() + 64));
    out.push_str(&original[..start]);
    out.push_str(&body);
    out.push_str(&original[end..]);
    Some(out)
}

fn patch_value_span(
    src: &str,
    start: usize,
    end: usize,
    style: ArrayStyle,
    before: &Plist,
    after: &Plist,
) -> Option<String> {
    if same_native_value(before, after) {
        return Some(src[start..end].to_owned());
    }
    match (before, after) {
        (Plist::Dictionary(before_map), Plist::Dictionary(after_map)) => {
            patch_dict_span(src, start, end, before_map, after_map)
        }
        (Plist::Array(before_items), Plist::Array(after_items)) => {
            patch_array_span(src, start, end, style, before_items, after_items)
        }
        _ => {
            let mut out = String::new();
            encode_value(after, style, &mut out);
            Some(out)
        }
    }
}

struct DictEntrySpan {
    key: String,
    key_start: usize,
    value_start: usize,
    value_end: usize,
    semi_end: usize,
}

fn patch_dict_span<K: AsRef<str> + Ord>(
    src: &str,
    start: usize,
    end: usize,
    before: &BTreeMap<K, Plist>,
    after: &BTreeMap<K, Plist>,
) -> Option<String> {
    let before_map: HashMap<&str, &Plist> = before.iter().map(|(k, v)| (k.as_ref(), v)).collect();
    let after_map: HashMap<&str, &Plist> = after.iter().map(|(k, v)| (k.as_ref(), v)).collect();
    let entries = scan_dict_entries(src, start, end)?;
    if entries.len() != before_map.len() {
        return None;
    }
    let mut seen = HashSet::with_capacity(entries.len());
    for entry in &entries {
        if !seen.insert(entry.key.as_str()) || !before_map.contains_key(entry.key.as_str()) {
            return None;
        }
    }

    let mut added: Vec<(&str, &Plist)> = after
        .iter()
        .map(|(k, v)| (k.as_ref(), v))
        .filter(|(key, _)| !before_map.contains_key(*key))
        .collect();
    added.sort_unstable_by_key(|(k, _)| *k);
    let mut next_added = 0;

    let mut out = String::with_capacity((end - start).saturating_add(64));
    out.push('{');
    let mut prev_end = start + 1; // right after '{'

    let emit_added = |key: &str, value: &Plist, out: &mut String| {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&Plist::String(key.to_owned()).to_string());
        out.push_str(" = ");
        encode_value(value, key_array_style(key), out);
        out.push_str(";\n");
    };

    for entry in &entries {
        while next_added < added.len() && added[next_added].0 < entry.key.as_str() {
            let (new_key, new_val) = added[next_added];
            next_added += 1;
            emit_added(new_key, new_val, &mut out);
        }

        let Some(&after_val) = after_map.get(entry.key.as_str()) else {
            // Deleted key: drop its trivia + entry, keeping surrounding newlines clean.
            prev_end = entry.semi_end;
            if src.as_bytes().get(prev_end) == Some(&b'\r') {
                prev_end += 1;
            }
            if src.as_bytes().get(prev_end) == Some(&b'\n') {
                prev_end += 1;
            }
            continue;
        };

        let trivia = &src[prev_end..entry.key_start];
        let &before_val = before_map.get(entry.key.as_str())?;
        if same_native_value(before_val, after_val) {
            if out.ends_with('\n') && trivia.starts_with('\n') {
                out.push_str(&trivia[1..]);
            } else {
                out.push_str(trivia);
            }
            out.push_str(&src[entry.key_start..entry.semi_end]);
        } else {
            let patched_val = patch_value_span(
                src,
                entry.value_start,
                entry.value_end,
                key_array_style(&entry.key),
                before_val,
                after_val,
            )?;
            if out.ends_with('\n') && trivia.starts_with('\n') {
                out.push_str(&trivia[1..]);
            } else {
                out.push_str(trivia);
            }
            out.push_str(&src[entry.key_start..entry.value_start]);
            out.push_str(&patched_val);
            out.push_str(&src[entry.value_end..entry.semi_end]);
        }
        prev_end = entry.semi_end;
    }

    while next_added < added.len() {
        let (new_key, new_val) = added[next_added];
        next_added += 1;
        emit_added(new_key, new_val, &mut out);
    }

    let tail = &src[prev_end..end];
    if out.ends_with('\n') && tail.starts_with('\n') {
        out.push_str(&tail[1..]);
    } else {
        out.push_str(tail);
    }
    Some(out)
}

fn patch_array_span(
    src: &str,
    start: usize,
    end: usize,
    style: ArrayStyle,
    before: &[Plist],
    after: &[Plist],
) -> Option<String> {
    let spans = scan_array_items(src, start, end)?;
    if spans.len() != before.len() {
        return None;
    }
    if after.is_empty() {
        return Some("(\n)".into());
    }

    // Match each `after` item to a `before` slot so untouched items retain exact source bytes.
    let mut used = HashSet::with_capacity(before.len());
    let mut slots: Vec<Option<usize>> = Vec::with_capacity(after.len());

    // Pre-index unique identity keys (`glyphname`, `layerId`, `id`, `tag`, `name`) so matching
    // large `glyphs` arrays stays O(n) rather than O(n^2).
    let identity_key = ["glyphname", "layerId", "id", "tag", "name"]
        .into_iter()
        .find(|&key| {
            let all_have = |items: &[Plist]| {
                let mut seen = HashSet::with_capacity(items.len());
                items.iter().all(|item| {
                    item.get(key)
                        .and_then(Plist::as_str)
                        .is_some_and(|val| seen.insert(val))
                })
            };
            !before.is_empty() && all_have(before) && all_have(after)
        });

    if let Some(key) = identity_key {
        let index: HashMap<&str, usize> = before
            .iter()
            .enumerate()
            .filter_map(|(i, item)| Some((item.get(key)?.as_str()?, i)))
            .collect();
        for item in after {
            let slot = item
                .get(key)
                .and_then(Plist::as_str)
                .and_then(|val| index.get(val).copied())
                .filter(|&slot| used.insert(slot));
            slots.push(slot);
        }
    } else if before.len() == after.len() {
        for i in 0..after.len() {
            used.insert(i);
            slots.push(Some(i));
        }
    } else {
        // Small arrays with insertions/deletions: fall back to canonical formatting.
        let mut out = String::new();
        encode_value(&Plist::Array(after.to_vec()), style, &mut out);
        return Some(out);
    }

    let item_style = if style == ArrayStyle::Nodes {
        ArrayStyle::Compact
    } else {
        ArrayStyle::Multiline
    };
    let original_multiline = src[start..end].contains('\n');
    let compact = !original_multiline;

    let mut out = String::with_capacity((end - start).saturating_add(64));
    out.push_str(if compact { "(" } else { "(\n" });
    for (i, (item, slot)) in after.iter().zip(slots).enumerate() {
        if i != 0 {
            out.push_str(if compact { "," } else { ",\n" });
        }
        if let Some(slot) = slot {
            let (item_start, item_end) = spans[slot];
            let patched =
                patch_value_span(src, item_start, item_end, item_style, &before[slot], item)?;
            out.push_str(&patched);
        } else {
            encode_value(item, item_style, &mut out);
        }
    }
    out.push_str(if compact { ")" } else { "\n)" });
    Some(out)
}

struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Scanner<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                b'/' if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                    self.pos += 2;
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                }
                b'/' if self.bytes.get(self.pos + 1) == Some(&b'*') => {
                    self.pos += 2;
                    while self.pos + 1 < self.bytes.len() {
                        if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                            self.pos += 2;
                            break;
                        }
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn scan_string(&mut self) -> Option<usize> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\\' => {
                    self.pos = (self.pos + 2).min(self.bytes.len());
                }
                b'"' => {
                    self.pos += 1;
                    return Some(self.pos);
                }
                _ => self.pos += 1,
            }
        }
        None
    }

    fn scan_data(&mut self) -> Option<usize> {
        if self.peek() != Some(b'<') {
            return None;
        }
        self.pos += 1;
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos] == b'>' {
                self.pos += 1;
                return Some(self.pos);
            }
            self.pos += 1;
        }
        None
    }

    fn scan_bareword(&mut self) -> Option<usize> {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if matches!(
                b,
                b' ' | b'\t'
                    | b'\r'
                    | b'\n'
                    | b'{'
                    | b'}'
                    | b'('
                    | b')'
                    | b'='
                    | b';'
                    | b','
                    | b'"'
                    | b'<'
                    | b'>'
            ) {
                break;
            }
            if b == b'/' && matches!(self.bytes.get(self.pos + 1), Some(b'/' | b'*')) {
                break;
            }
            self.pos += 1;
        }
        (self.pos > start).then_some(self.pos)
    }

    fn scan_dict(&mut self) -> Option<usize> {
        if self.peek() != Some(b'{') {
            return None;
        }
        self.pos += 1;
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Some(self.pos);
            }
            self.scan_key()?;
            self.skip_ws();
            if self.peek() != Some(b'=') {
                return None;
            }
            self.pos += 1;
            self.skip_ws();
            self.scan_value()?;
            self.skip_ws();
            if self.peek() != Some(b';') {
                return None;
            }
            self.pos += 1;
        }
    }

    fn scan_array(&mut self) -> Option<usize> {
        if self.peek() != Some(b'(') {
            return None;
        }
        self.pos += 1;
        loop {
            self.skip_ws();
            if self.peek() == Some(b')') {
                self.pos += 1;
                return Some(self.pos);
            }
            self.scan_value()?;
            self.skip_ws();
            if self.peek() == Some(b',') {
                self.pos += 1;
            } else if self.peek() == Some(b')') {
                self.pos += 1;
                return Some(self.pos);
            } else {
                return None;
            }
        }
    }

    fn scan_key(&mut self) -> Option<(usize, usize)> {
        let start = self.pos;
        let end = if self.peek() == Some(b'"') {
            self.scan_string()?
        } else {
            self.scan_bareword()?
        };
        Some((start, end))
    }

    fn scan_value(&mut self) -> Option<usize> {
        match self.peek()? {
            b'{' => self.scan_dict(),
            b'(' => self.scan_array(),
            b'"' => self.scan_string(),
            b'<' => self.scan_data(),
            _ => self.scan_bareword(),
        }
    }
}

fn decode_dict_key(token: &str) -> Option<String> {
    if !token.starts_with('"') {
        return Some(token.to_owned());
    }
    let Plist::Dictionary(entries) = Plist::parse(&format!("{{{token} = 0;}}")).ok()? else {
        return None;
    };
    (entries.len() == 1)
        .then(|| {
            entries
                .into_keys()
                .next()
                .map(|key| key.as_str().to_owned())
        })
        .flatten()
}

fn scan_dict_entries(src: &str, start: usize, end: usize) -> Option<Vec<DictEntrySpan>> {
    let slice = src.get(start..end)?;
    if !slice.starts_with('{') || !slice.ends_with('}') {
        return None;
    }
    let mut cursor = Scanner {
        bytes: src.as_bytes(),
        pos: start + 1,
    };
    let mut entries = Vec::new();
    loop {
        cursor.skip_ws();
        if cursor.pos == end - 1 && cursor.peek() == Some(b'}') {
            return Some(entries);
        }
        let (key_start, key_end) = cursor.scan_key()?;
        let key = decode_dict_key(&src[key_start..key_end])?;
        cursor.skip_ws();
        if cursor.peek() != Some(b'=') {
            return None;
        }
        cursor.pos += 1;
        cursor.skip_ws();
        let value_start = cursor.pos;
        let value_end = cursor.scan_value()?;
        cursor.skip_ws();
        if cursor.peek() != Some(b';') {
            return None;
        }
        cursor.pos += 1;
        let semi_end = cursor.pos;
        if semi_end >= end {
            return None;
        }
        entries.push(DictEntrySpan {
            key,
            key_start,
            value_start,
            value_end,
            semi_end,
        });
    }
}

fn scan_array_items(src: &str, start: usize, end: usize) -> Option<Vec<(usize, usize)>> {
    let slice = src.get(start..end)?;
    if !slice.starts_with('(') || !slice.ends_with(')') {
        return None;
    }
    let mut cursor = Scanner {
        bytes: src.as_bytes(),
        pos: start + 1,
    };
    let mut items = Vec::new();
    loop {
        cursor.skip_ws();
        if cursor.pos == end - 1 && cursor.peek() == Some(b')') {
            return Some(items);
        }
        let item_start = cursor.pos;
        let item_end = cursor.scan_value()?;
        items.push((item_start, item_end));
        cursor.skip_ws();
        if cursor.peek() == Some(b',') {
            cursor.pos += 1;
        } else if cursor.pos == end - 1 && cursor.peek() == Some(b')') {
            return Some(items);
        } else {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_legacy_fields_even_when_the_typed_parser_succeeds() {
        let input = r#"{.formatVersion = 3; familyName = Test; unitsPerEm = 1000; fontMaster = ({id = M; name = Regular;}); glyphs = ({glyphname = A; leftKerningGroup = L; rightKerningGroup = R; layers = ({layerId = M; width = 500; anchors = ({name = top; position = "{12.5, -4}";});});});}"#;
        let Font::Glyphs3(font) = parse(input).unwrap() else {
            panic!("expected Glyphs 3")
        };
        let glyph = &font.glyphs[0];
        assert_eq!(glyph.kern_left.as_deref(), Some("L"));
        assert_eq!(glyph.kern_right.as_deref(), Some("R"));
        assert_eq!(glyph.layers[0].anchors[0].pos, (12.5, -4.));
    }

    #[test]
    fn named_classes_are_read_without_guessing_unknown_values() {
        let input = r#"{.formatVersion = 3; familyName = Test; unitsPerEm = 1000; fontMaster = ({id = M; name = Regular;}); glyphs = (); instances = ({name = Thin; weightClass = Thin; widthClass = "Semi Expanded";});}"#;
        let Font::Glyphs3(font) = parse(input).unwrap() else {
            panic!("expected Glyphs 3")
        };
        assert_eq!(font.instances[0].weight_class, Some(100));
        assert_eq!(font.instances[0].width_class, Some(6));
        assert!(parse(&input.replace("Thin", "Unknown")).is_err());
    }

    #[test]
    fn encode_native_uses_canonical_glyphs_formatting() {
        let input = r#"{
.formatVersion = 3;
customParameters = (
{
name = fsType;
value = (
);
}
);
glyphs = (
{
glyphname = A;
layers = (
{
anchors = (
{
name = top;
pos = (100,200);
}
);
layerId = m01;
shapes = (
{
closed = 1;
nodes = (
(0,0,l),
(500,0,l),
(250,700,cs,{
name = apex;
})
);
},
{
pos = (12.5,-4);
ref = acute;
scale = (0.8,1);
}
);
width = 600;
}
);
unicode = (65,97);
}
);
}
"#;
        let raw = Plist::parse(input).unwrap();
        let encoded = encode_native(&raw);
        assert_eq!(
            encoded, input,
            "canonical Glyphs 3 formatting must round-trip cleanly"
        );
        assert!(
            !encoded.contains(".0"),
            "whole numbers must omit trailing .0"
        );
    }

    #[test]
    fn patch_native_text_preserves_key_order_and_untouched_records() {
        let original = "{\n.formatVersion = 3;\nfamilyName = CustomOrder;\ncustomParameters = (\n{\nname = fsType;\nvalue = (\n);\n}\n);\nglyphs = (\n{\nglyphname = A;\nlayers = (\n{\nlayerId = m01;\nwidth = 500;\n},\n{\nlayerId = m02;\nwidth =   600;\n}\n);\n},\n{\nglyphname = B;\nuserData = { note = kept; };\nlayers = (\n{\nlayerId = m01;\nwidth =   450;\n}\n);\n}\n);\n}";
        let before = Plist::parse(original).unwrap();
        let mut after = before.clone();
        if let Plist::Dictionary(root) = &mut after
            && let Some(Plist::Array(glyphs)) = root.get_mut("glyphs")
            && let Plist::Dictionary(glyph_a) = &mut glyphs[0]
            && let Some(Plist::Array(layers)) = glyph_a.get_mut("layers")
            && let Plist::Dictionary(layer0) = &mut layers[0]
        {
            layer0.insert("width".into(), Plist::Float(777.0));
        }
        let patched = patch_native_text(original, &before, &after);
        assert_eq!(
            patched,
            original.replace("width = 500;", "width = 777;"),
            "patching one layer width must touch only that single line"
        );
    }
}
