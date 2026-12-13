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

/// The `OpenStep` serializer rounds all floats to four decimal places.
/// Keep its escaping rules for strings and data but emit real numbers at full precision.
pub(super) fn encode_native(raw: &Plist) -> String {
    fn encode(value: &Plist, text: &mut String) {
        match value {
            Plist::Float(number) => {
                text.push_str(&number.to_string());
                if number.fract() == 0.0 {
                    text.push_str(".0");
                }
            }
            Plist::Integer(number) => text.push_str(&number.to_string()),
            Plist::Array(items) => {
                text.push('(');
                for (i, item) in items.iter().enumerate() {
                    if i != 0 {
                        text.push(',');
                    }
                    encode(item, text);
                }
                text.push(')');
            }
            Plist::Dictionary(entries) => {
                text.push_str("{\n");
                for (key, item) in entries {
                    text.push_str(&Plist::String(key.to_string()).to_string());
                    text.push_str(" = ");
                    encode(item, text);
                    text.push_str(";\n");
                }
                text.push('}');
            }
            Plist::String(_) | Plist::Data(_) => text.push_str(&value.to_string()),
        }
    }
    let mut encoded = String::new();
    encode(raw, &mut encoded);
    encoded.push('\n');
    encoded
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
}
