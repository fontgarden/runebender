// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Canonical File > New Font input data.
//!
//! The GF Latin Core template is decoded into typed font information and empty glyph-layer
//! records, then installed directly into a canonical Project.

use std::sync::OnceLock;

use serde::Deserialize;

use super::model::font_info::{CanonicalFontInfo, CanonicalFontNames};
use super::standard::DesignStandard;

/// Units per em for a new font under the default [`DesignStandard::FontGarden`] standard.
pub const UPM: f64 = 1024.0;
/// Default ascender for a new font, in font units.
pub const ASCENDER: f64 = 768.0;
/// Default descender for a new font, in font units. Negative, below the baseline.
pub const DESCENDER: f64 = -256.0;
/// Default cap height for a new font, in font units.
pub const CAP_HEIGHT: f64 = 768.0;
/// Default x-height for a new font, in font units.
pub const X_HEIGHT: f64 = 576.0;
/// Placeholder advance width for new glyphs, in font units. A
/// starting point, not a design.
pub const DEFAULT_WIDTH: f64 = 640.0;
/// Placeholder advance width of the space glyph, in font units.
pub const SPACE_WIDTH: f64 = 256.0;

#[derive(Deserialize)]
struct TemplateGlyph {
    name: String,
    #[serde(default)]
    unicode: Option<String>,
}

fn template_glyphs() -> &'static [TemplateGlyph] {
    static GLYPHS: OnceLock<Vec<TemplateGlyph>> = OnceLock::new();
    GLYPHS.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../../assets/data/new-font-template.json"
        ))
        .expect("new-font-template.json parses")
    })
}

/// One empty canonical glyph in the new-font template.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NewFontGlyph {
    pub(super) name: String,
    pub(super) width: f64,
    pub(super) codepoint: Option<char>,
}

/// Complete typed input for constructing a new canonical document.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NewFontSpecification {
    pub(super) font_info: CanonicalFontInfo,
    pub(super) glyphs: Vec<NewFontGlyph>,
}

/// Decode the checked-in template for the default [`DesignStandard::FontGarden`] standard.
#[cfg(test)]
pub(super) fn specification(
    family: &str,
    style: &str,
    weight_class: u32,
) -> Result<NewFontSpecification, String> {
    specification_with_standard(family, style, weight_class, DesignStandard::default())
}

/// Decode the checked-in template for an explicit [`DesignStandard`] without constructing a UFO.
pub(super) fn specification_with_standard(
    family: &str,
    style: &str,
    weight_class: u32,
    standard: DesignStandard,
) -> Result<NewFontSpecification, String> {
    let spec = standard.spec();
    let mut font_info = CanonicalFontInfo {
        names: CanonicalFontNames {
            family_name: Some(family.to_owned()),
            style_name: Some(style.to_owned()),
            ..CanonicalFontNames::default()
        },
        open_type: super::model::font_info::CanonicalOpenTypeInfo {
            weight_class: Some(weight_class.max(1)),
            ..super::model::font_info::CanonicalOpenTypeInfo::default()
        },
        ..CanonicalFontInfo::default()
    };
    standard.apply_to_font_info(&mut font_info);
    font_info.validate().map_err(|error| error.to_string())?;
    let default_width = f64::from(spec.default_width);
    let space_width = f64::from(spec.space_width);
    let glyphs = template_glyphs()
        .iter()
        .map(|entry| {
            let codepoint = entry
                .unicode
                .as_deref()
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .and_then(char::from_u32);
            if entry.unicode.is_some() && codepoint.is_none() {
                return Err(format!("{} has an invalid Unicode scalar", entry.name));
            }
            Ok(NewFontGlyph {
                name: entry.name.clone(),
                width: if entry.name == "space" {
                    space_width
                } else {
                    default_width
                },
                codepoint,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(NewFontSpecification { font_info, glyphs })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_specification_carries_the_template() {
        let specification = specification("Untitled", "Regular", 400).unwrap();
        assert_eq!(specification.glyphs.len(), 324);
        let sets: serde_json::Value =
            serde_json::from_str(include_str!("../../../../assets/data/gf-glyphsets.json"))
                .unwrap();
        let core = sets
            .as_array()
            .unwrap()
            .iter()
            .find(|set| set["id"] == "GF_Latin_Core")
            .expect("bundled GF Latin Core");
        let expected: std::collections::BTreeSet<_> = core["glyphNames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        let actual: std::collections::BTreeSet<_> = specification
            .glyphs
            .iter()
            .map(|glyph| glyph.name.as_str())
            .collect();
        assert_eq!(
            actual, expected,
            "new fonts start with the complete GF Latin Core set"
        );
        assert!(
            specification
                .glyphs
                .iter()
                .any(|glyph| glyph.name == ".notdef")
        );
        let space = specification
            .glyphs
            .iter()
            .find(|glyph| glyph.name == "space")
            .unwrap();
        assert_eq!(space.width, SPACE_WIDTH);
        assert_eq!(space.codepoint, Some(' '));
        let a = specification
            .glyphs
            .iter()
            .find(|glyph| glyph.name == "A")
            .unwrap();
        assert_eq!(a.width, DEFAULT_WIDTH);
        assert_eq!(a.codepoint, Some('A'));
        assert_eq!(
            specification.font_info.names.family_name.as_deref(),
            Some("Untitled")
        );
        assert_eq!(specification.font_info.metrics.units_per_em, Some(1024.0));
        assert_eq!(specification.font_info.metrics.cap_height, Some(768.0));
        assert_eq!(specification.font_info.metrics.x_height, Some(576.0));
        assert_eq!(specification.font_info.metrics.descender, Some(-256.0));
        assert_eq!(
            specification.font_info.open_type_metrics.typo_ascender,
            Some(1024)
        );
        assert_eq!(
            specification.font_info.open_type_metrics.typo_descender,
            Some(-256)
        );
        assert_eq!(
            specification.font_info.open_type.vendor_id.as_deref(),
            Some("FGDN")
        );
        assert_eq!(
            specification.font_info.open_type.fs_selection.as_deref(),
            Some(&[7_u8][..])
        );
    }

    #[test]
    fn google_fonts_specification_uses_1000_upm_and_gf_metrics() {
        let specification =
            specification_with_standard("Untitled", "Regular", 400, DesignStandard::GoogleFonts)
                .unwrap();
        assert_eq!(specification.font_info.metrics.units_per_em, Some(1000.0));
        assert_eq!(specification.font_info.metrics.ascender, Some(800.0));
        assert_eq!(specification.font_info.metrics.descender, Some(-200.0));
        assert_eq!(specification.font_info.metrics.cap_height, Some(700.0));
        assert_eq!(specification.font_info.metrics.x_height, Some(500.0));
        assert_eq!(
            specification.font_info.open_type_metrics.typo_ascender,
            Some(800)
        );
        assert_eq!(specification.font_info.open_type.vendor_id, None);
        let space = specification
            .glyphs
            .iter()
            .find(|glyph| glyph.name == "space")
            .unwrap();
        assert_eq!(space.width, 260.0);
        let a = specification
            .glyphs
            .iter()
            .find(|glyph| glyph.name == "A")
            .unwrap();
        assert_eq!(a.width, 600.0);
    }
}
