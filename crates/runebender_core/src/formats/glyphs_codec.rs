// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared single-file Glyphs parsing and numeric serialization.

use glyphslib::{Font, Plist};

/// Some Glyphs 3 writers retain named Glyphs 2 classes, as accepted by fontc.
/// Normalize the typed projection only. The writer patches the untouched native record.
pub(super) fn parse(text: &str) -> Result<Font, Box<dyn std::error::Error>> {
    let error = match Font::load_str(text) {
        Ok(font) => return Ok(font),
        Err(error) => error,
    };
    let mut raw = Plist::parse(text)?;
    let Plist::Dictionary(root) = &mut raw else {
        return Err(error);
    };
    if root.get(".formatVersion").and_then(Plist::as_i64) != Some(3) {
        return Err(error);
    }
    let Some(Plist::Array(instances)) = root.get_mut("instances") else {
        return Err(error);
    };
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
    if !changed {
        return Err(error);
    }
    Font::load_str(&encode_native(&raw))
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
