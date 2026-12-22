// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The glyph-grid sidebar's language and filter data, shared by all
//! Runebender editors.
//!
//! The Google Fonts glyphsets come from `assets/data/gf-glyphsets.json`,
//! generated from google/fonts glyphsets by the web repo's script. A
//! port of runebender-web's glyphSidebarData.ts and the matching
//! functions in Runebender.vue.

use std::collections::HashSet;
use std::sync::OnceLock;

use glyphs_reader::glyphdata::{GlyphData, Subcategory};
use icu_properties::{
    CodePointMapData,
    props::{GeneralCategory, JoiningType, Script},
    script::ScriptWithExtensions,
};
use serde::Deserialize;

/// One Google Fonts glyphset (`GF_Latin_Core`, …).
#[derive(Debug, Deserialize)]
pub struct GfGlyphset {
    /// Glyphset identifier, such as `GF_Latin_Core`.
    pub id: String,
    /// Human-readable name shown in the sidebar.
    pub label: String,
    /// Script the glyphset belongs to, such as `Latin` or `Arabic`.
    pub script: String,
    #[serde(default)]
    /// Longer description from the glyphset definition; empty when absent.
    pub description: String,
    #[serde(rename = "glyphNames")]
    /// Glyph names the set expects the font to contain.
    pub glyph_names: Vec<String>,
    #[serde(rename = "expectedCount")]
    /// Total number of glyphs in the set, used for coverage counts.
    pub expected_count: usize,
}

/// The full GF glyphset list, parsed once.
pub fn gf_glyphsets() -> &'static [GfGlyphset] {
    static SETS: OnceLock<Vec<GfGlyphset>> = OnceLock::new();
    SETS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../assets/data/gf-glyphsets.json"))
            .expect("gf-glyphsets.json parses")
    })
}

/// A glyph a filter expects: name plus codepoint, so a differently
/// named glyph still counts when its codepoint matches.
#[derive(Debug, Clone)]
pub struct GlyphTarget {
    /// Expected glyph name.
    pub name: String,
    /// Codepoint that also satisfies the target when the name differs.
    pub unicode: u32,
}

#[derive(Debug)]
/// One row under a script: a set of glyphs matched by name list,
/// target list, or codepoint ranges. This is the web's
/// `SidebarCharacterFilter`.
pub struct CharacterFilter {
    /// Stable identifier for the filter.
    pub id: String,
    /// Label shown in the sidebar row.
    pub label: String,
    /// Glyph names that match this filter.
    pub glyph_names: Vec<String>,
    /// Name-plus-codepoint targets that match this filter.
    pub targets: Vec<GlyphTarget>,
    /// Inclusive codepoint ranges that match this filter.
    pub ranges: Vec<(u32, u32)>,
    /// Ordered `(name, unicode)` requirements for missing-glyph display and generation.
    pub entries: Vec<(String, Option<u32>)>,
    /// The full size of the set, for "present/expected" coverage.
    pub expected_count: Option<usize>,
}

impl CharacterFilter {
    /// Count covered targets once, even if multiple source glyphs share their codepoint.
    pub fn covered_targets(&self, names: &HashSet<&str>, codepoints: &HashSet<u32>) -> usize {
        if !self.entries.is_empty() {
            return self
                .entries
                .iter()
                .filter(|(name, unicode)| {
                    names.contains(name.as_str())
                        || unicode.is_some_and(|cp| codepoints.contains(&cp))
                })
                .count();
        }
        self.glyph_names
            .iter()
            .filter(|name| names.contains(name.as_str()))
            .count()
            + self
                .targets
                .iter()
                .filter(|target| {
                    names.contains(target.name.as_str()) || codepoints.contains(&target.unicode)
                })
                .count()
    }

    /// Missing requirements in their canonical display order.
    ///
    /// Codepoint aliases already present in the font are skipped.
    pub fn missing_targets(
        &self,
        names: &HashSet<&str>,
        codepoints: &HashSet<u32>,
    ) -> Vec<(String, Option<u32>)> {
        let mut seen_codepoints = codepoints.clone();
        if !self.entries.is_empty() {
            return self
                .entries
                .iter()
                .filter(|(name, unicode)| {
                    if names.contains(name.as_str()) {
                        return false;
                    }
                    match unicode {
                        Some(cp) => seen_codepoints.insert(*cp),
                        None => true,
                    }
                })
                .cloned()
                .collect();
        }
        self.targets
            .iter()
            .filter(|target| {
                !names.contains(target.name.as_str()) && seen_codepoints.insert(target.unicode)
            })
            .map(|target| (target.name.clone(), Some(target.unicode)))
            .chain(
                self.glyph_names
                    .iter()
                    .filter(|name| !names.contains(name.as_str()))
                    .map(|name| (name.clone(), None)),
            )
            .collect()
    }
}

/// Text preview for a missing glyph row (encoded character or shaped Arabic positional form).
pub fn glyph_preview_text(name: &str, unicode: Option<u32>) -> String {
    let printable = |cp: u32| char::from_u32(cp).filter(|c| !c.is_control() && !c.is_whitespace());
    if let Some(ch) = unicode.and_then(printable) {
        return ch.to_string();
    }
    let data = GlyphData::default();
    if let Some((base, suffix)) = name.rsplit_once('.') {
        if base == "lam_alef-ar" && suffix == "fina" {
            return "\u{200D}\u{0644}\u{0627}".into();
        }
        if let Some(ch) = data
            .query(base, None)
            .and_then(|info| info.codepoint)
            .and_then(printable)
        {
            return match suffix {
                "fina" => format!("\u{200D}{ch}"),
                "medi" => format!("\u{200D}{ch}\u{200D}"),
                "init" => format!("{ch}\u{200D}"),
                _ => ch.to_string(),
            };
        }
    }
    if name == "lam_alef-ar" {
        return "\u{0644}\u{0627}".into();
    }
    if let Some(ch) = data
        .query(name, None)
        .and_then(|info| info.codepoint)
        .and_then(printable)
    {
        return ch.to_string();
    }
    String::new()
}

#[derive(Debug)]
/// A script group in the Global Scripts section.
pub struct LanguageGroup {
    /// Stable identifier for the group.
    pub id: String,
    /// Label shown on the group row.
    pub label: String,
    /// Glyph-name suffix for forms with no codepoint (`beh-ar.init`).
    pub name_suffix: Option<String>,
    /// The sub-filter rows listed under this group.
    pub filters: Vec<CharacterFilter>,
}

#[derive(Debug)]
/// A row in the Filters section. This is the web's
/// `SidebarBuiltinFilter`.
pub struct BuiltinFilter {
    /// Stable identifier for the filter.
    pub id: String,
    /// Label shown in the sidebar row.
    pub label: String,
    /// `None` for a Runebender builtin such as exporting or
    /// incompatible; `Some` for a GF glyphset promoted into the
    /// Filters list.
    pub glyphset: Option<CharacterFilter>,
}

fn character_filter_for_glyphset(set: &GfGlyphset) -> CharacterFilter {
    let data = GlyphData::default();
    let mut glyph_names = Vec::new();
    let mut targets = Vec::new();
    let mut entries = Vec::with_capacity(set.glyph_names.len());
    for name in &set.glyph_names {
        let unicode = data.query(name, None).and_then(|info| info.codepoint);
        if let Some(unicode) = unicode {
            targets.push(named_target(unicode, name));
        } else {
            glyph_names.push(name.clone());
        }
        entries.push((name.clone(), unicode));
    }
    CharacterFilter {
        id: set.id.clone(),
        label: set.label.clone(),
        glyph_names,
        targets,
        ranges: Vec::new(),
        entries,
        expected_count: Some(set.expected_count),
    }
}

fn glyphset_filters_for_script(script: &str) -> Vec<CharacterFilter> {
    gf_glyphsets()
        .iter()
        .filter(|set| set.script == script)
        .map(character_filter_for_glyphset)
        .collect()
}

// ---- Arabic name lists (Glyphs' two most-used Arabic filters, by
// glyph name: the positional forms carry no Unicode of their own) ----

const ARABIC_BASIC_SHAPE_BASES: &[&str] = &[
    "hamza-ar",
    "alef-ar",
    "behDotless-ar",
    "hah-ar",
    "dal-ar",
    "reh-ar",
    "seen-ar",
    "sad-ar",
    "tah-ar",
    "ain-ar",
    "fehDotless-ar",
    "qafDotless-ar",
    "kaf-ar",
    "lam-ar",
    "meem-ar",
    "noonghunna-ar",
    "heh-ar",
    "waw-ar",
    "alefMaksura-ar",
    "lam_alef-ar",
];

/// Dots and marks: components, so they have no positional forms.
const ARABIC_SHAPE_PARTS: &[&str] = &[
    "dotabove-ar",
    "dotbelow-ar",
    "dotcenter-ar",
    "twodotshorizontalabove-ar",
    "twodotshorizontalbelow-ar",
    "twodotsverticalabove-ar",
    "twodotsverticalbelow-ar",
    "threedotsupabove-ar",
    "threedotsupbelow-ar",
    "threedotsupcenter-ar",
    "threedotsdownabove-ar",
    "threedotsdownbelow-ar",
    "threedotsdowncenter-ar",
    "miniKeheh-ar",
    "gafsarkashabove-ar",
    "gafsarkashcenter-ar",
    "doublestroke-ar",
];

const ARABIC_BASIC_EXTRA_BASES: &[&str] = &[
    "beh-ar",
    "teh-ar",
    "theh-ar",
    "jeem-ar",
    "khah-ar",
    "thal-ar",
    "zain-ar",
    "sheen-ar",
    "dad-ar",
    "zah-ar",
    "ghain-ar",
    "feh-ar",
    "qaf-ar",
    "noon-ar",
    "yeh-ar",
    "yehHamzaabove-ar",
    "tehMarbuta-ar",
    "alefHamzaabove-ar",
    "alefHamzabelow-ar",
    "alefMadda-ar",
    "alefWasla-ar",
    "wawHamzaabove-ar",
    "alefMaksura-ar",
    "kashida-ar",
];

/// Named Arabic requirements. Only joining letters have positional forms.
fn arabic_filter(id: &str, label: &str, bases: &[&str]) -> CharacterFilter {
    let data = GlyphData::default();
    let mut glyph_names = Vec::new();
    let mut targets = Vec::new();
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for &base in bases {
        if !seen.insert(base) {
            continue;
        }
        let unicode = data.query(base, None).and_then(|entry| entry.codepoint);
        if let Some(cp) = unicode {
            targets.push(named_target(cp, base));
        } else {
            glyph_names.push(base.to_owned());
        }
        entries.push((base.to_owned(), unicode));
        let joining = unicode
            .and_then(char::from_u32)
            .map(|ch| CodePointMapData::<JoiningType>::new().get(ch));
        let forms: &[&str] = match (base, joining) {
            ("lam_alef-ar", _) | (_, Some(JoiningType::RightJoining)) => &["fina"],
            (_, Some(JoiningType::DualJoining)) => &["fina", "medi", "init"],
            (_, Some(JoiningType::LeftJoining)) => &["init"],
            _ => &[],
        };
        for form in forms {
            let positional = format!("{base}.{form}");
            glyph_names.push(positional.clone());
            entries.push((positional, None));
        }
    }
    for part in ARABIC_SHAPE_PARTS {
        glyph_names.push((*part).to_string());
        entries.push(((*part).to_string(), None));
    }
    CharacterFilter {
        id: id.into(),
        label: label.into(),
        expected_count: Some(entries.len()),
        glyph_names,
        targets,
        ranges: Vec::new(),
        entries,
    }
}

// ---- Hebrew targets ----

const HEBREW_LETTER_NAMES: &[(u32, &str)] = &[
    (0x05d0, "alef-hb"),
    (0x05d1, "bet-hb"),
    (0x05d2, "gimel-hb"),
    (0x05d3, "dalet-hb"),
    (0x05d4, "he-hb"),
    (0x05d5, "vav-hb"),
    (0x05d6, "zayin-hb"),
    (0x05d7, "het-hb"),
    (0x05d8, "tet-hb"),
    (0x05d9, "yod-hb"),
    (0x05da, "finalkaf-hb"),
    (0x05db, "kaf-hb"),
    (0x05dc, "lamed-hb"),
    (0x05dd, "finalmem-hb"),
    (0x05de, "mem-hb"),
    (0x05df, "finalnun-hb"),
    (0x05e0, "nun-hb"),
    (0x05e1, "samekh-hb"),
    (0x05e2, "ayin-hb"),
    (0x05e3, "finalpe-hb"),
    (0x05e4, "pe-hb"),
    (0x05e5, "finaltsadi-hb"),
    (0x05e6, "tsadi-hb"),
    (0x05e7, "qof-hb"),
    (0x05e8, "resh-hb"),
    (0x05e9, "shin-hb"),
    (0x05ea, "tav-hb"),
    (0x05ef, "yodtriangle-hb"),
    (0x05f0, "vavvav-hb"),
    (0x05f1, "vavyod-hb"),
    (0x05f2, "yodyod-hb"),
    (0x05f3, "geresh-hb"),
    (0x05f4, "gershayim-hb"),
];

fn uni_target(codepoint: u32) -> GlyphTarget {
    GlyphTarget {
        name: format!("uni{codepoint:04X}"),
        unicode: codepoint,
    }
}

fn named_target(codepoint: u32, name: &str) -> GlyphTarget {
    GlyphTarget {
        name: name.to_string(),
        unicode: codepoint,
    }
}

fn assigned_targets(start: u32, end: u32) -> impl Iterator<Item = GlyphTarget> {
    let categories = CodePointMapData::<GeneralCategory>::new();
    (start..=end)
        .filter(move |&cp| {
            char::from_u32(cp).is_some_and(|ch| categories.get(ch) != GeneralCategory::Unassigned)
        })
        .map(uni_target)
}

fn hebrew_letter_targets() -> Vec<GlyphTarget> {
    let categories = CodePointMapData::<GeneralCategory>::new();
    HEBREW_LETTER_NAMES
        .iter()
        .filter(|&&(cp, _)| {
            char::from_u32(cp).is_some_and(|ch| categories.get(ch) == GeneralCategory::OtherLetter)
        })
        .map(|&(unicode, name)| named_target(unicode, name))
        .collect()
}

fn hebrew_points_and_marks_targets() -> Vec<GlyphTarget> {
    let categories = CodePointMapData::<GeneralCategory>::new();
    assigned_targets(0x0591, 0x05c7)
        .filter(|target| {
            char::from_u32(target.unicode).is_some_and(|ch| {
                matches!(
                    categories.get(ch),
                    GeneralCategory::NonspacingMark
                        | GeneralCategory::SpacingMark
                        | GeneralCategory::EnclosingMark
                )
            })
        })
        .collect()
}

fn hebrew_presentation_form_targets() -> Vec<GlyphTarget> {
    assigned_targets(0xfb1d, 0xfb4f).collect()
}

fn gf_hebrew_subset_targets() -> Vec<GlyphTarget> {
    let mut targets = vec![
        named_target(0x0000, ".null"),
        named_target(0x000d, "nonmarkingreturn"),
        named_target(0x0020, "space"),
        named_target(0x002d, "hyphen"),
        named_target(0x00a0, "nbspace"),
        named_target(0x0307, "dotaccentcomb"),
        named_target(0x0308, "dieresiscomb"),
    ];
    targets.extend(assigned_targets(0x0591, 0x05c7));
    targets.extend(
        HEBREW_LETTER_NAMES
            .iter()
            .map(|&(cp, name)| named_target(cp, name)),
    );
    targets.extend(assigned_targets(0x200b, 0x200f));
    targets.push(uni_target(0x2010));
    targets.push(uni_target(0x20aa));
    targets.push(named_target(0x25cc, "dottedCircle"));
    targets.extend(hebrew_presentation_form_targets());
    targets
}

fn named_targets_filter(id: &str, label: &str, targets: Vec<GlyphTarget>) -> CharacterFilter {
    let entries = targets
        .iter()
        .map(|target| (target.name.clone(), Some(target.unicode)))
        .collect();
    CharacterFilter {
        id: id.into(),
        label: label.into(),
        glyph_names: Vec::new(),
        expected_count: Some(targets.len()),
        targets,
        ranges: Vec::new(),
        entries,
    }
}

fn range_targets_filter(id: &str, label: &str, ranges: &[(u32, u32)]) -> CharacterFilter {
    let targets: Vec<GlyphTarget> = ranges
        .iter()
        .flat_map(|&(start, end)| assigned_targets(start, end))
        .collect();
    let entries = targets
        .iter()
        .map(|target| (target.name.clone(), Some(target.unicode)))
        .collect();
    CharacterFilter {
        id: id.into(),
        label: label.into(),
        glyph_names: Vec::new(),
        expected_count: Some(targets.len()),
        targets,
        ranges: ranges.to_vec(),
        entries,
    }
}

// ---- Devanagari and Thai Unicode coverage ranges ----

const DEVANAGARI_CORE_RANGES: &[(u32, u32)] =
    &[(0x0901, 0x0939), (0x093C, 0x094D), (0x0964, 0x096F)];
const DEVANAGARI_LETTER_RANGES: &[(u32, u32)] = &[(0x0904, 0x0939)];
const DEVANAGARI_MARK_RANGES: &[(u32, u32)] = &[(0x0901, 0x0903), (0x093C, 0x094D)];
const DEVANAGARI_DIGIT_RANGES: &[(u32, u32)] = &[(0x0964, 0x096F)];

const THAI_CORE_RANGES: &[(u32, u32)] = &[(0x0E01, 0x0E3A), (0x0E3F, 0x0E5B)];
const THAI_CONSONANT_RANGES: &[(u32, u32)] = &[(0x0E01, 0x0E2E)];
const THAI_VOWEL_MARK_RANGES: &[(u32, u32)] = &[(0x0E2F, 0x0E3A), (0x0E40, 0x0E4E)];
const THAI_DIGIT_SYMBOL_RANGES: &[(u32, u32)] = &[(0x0E3F, 0x0E3F), (0x0E4F, 0x0E5B)];

// ---- Japanese targets (Hiragana, Katakana, and essential punctuation) ----

const HIRAGANA_NAMES: &[(u32, &str)] = &[
    (0x3041, "asmall-hira"),
    (0x3042, "a-hira"),
    (0x3043, "ismall-hira"),
    (0x3044, "i-hira"),
    (0x3045, "usmall-hira"),
    (0x3046, "u-hira"),
    (0x3047, "esmall-hira"),
    (0x3048, "e-hira"),
    (0x3049, "osmall-hira"),
    (0x304A, "o-hira"),
    (0x304B, "ka-hira"),
    (0x304C, "ga-hira"),
    (0x304D, "ki-hira"),
    (0x304E, "gi-hira"),
    (0x304F, "ku-hira"),
    (0x3050, "gu-hira"),
    (0x3051, "ke-hira"),
    (0x3052, "ge-hira"),
    (0x3053, "ko-hira"),
    (0x3054, "go-hira"),
    (0x3055, "sa-hira"),
    (0x3056, "za-hira"),
    (0x3057, "si-hira"),
    (0x3058, "zi-hira"),
    (0x3059, "su-hira"),
    (0x305A, "zu-hira"),
    (0x305B, "se-hira"),
    (0x305C, "ze-hira"),
    (0x305D, "so-hira"),
    (0x305E, "zo-hira"),
    (0x305F, "ta-hira"),
    (0x3060, "da-hira"),
    (0x3061, "ti-hira"),
    (0x3062, "di-hira"),
    (0x3063, "tusmall-hira"),
    (0x3064, "tu-hira"),
    (0x3065, "du-hira"),
    (0x3066, "te-hira"),
    (0x3067, "de-hira"),
    (0x3068, "to-hira"),
    (0x3069, "do-hira"),
    (0x306A, "na-hira"),
    (0x306B, "ni-hira"),
    (0x306C, "nu-hira"),
    (0x306D, "ne-hira"),
    (0x306E, "no-hira"),
    (0x306F, "ha-hira"),
    (0x3070, "ba-hira"),
    (0x3071, "pa-hira"),
    (0x3072, "hi-hira"),
    (0x3073, "bi-hira"),
    (0x3074, "pi-hira"),
    (0x3075, "hu-hira"),
    (0x3076, "bu-hira"),
    (0x3077, "pu-hira"),
    (0x3078, "he-hira"),
    (0x3079, "be-hira"),
    (0x307A, "pe-hira"),
    (0x307B, "ho-hira"),
    (0x307C, "bo-hira"),
    (0x307D, "po-hira"),
    (0x307E, "ma-hira"),
    (0x307F, "mi-hira"),
    (0x3080, "mu-hira"),
    (0x3081, "me-hira"),
    (0x3082, "mo-hira"),
    (0x3083, "yasmall-hira"),
    (0x3084, "ya-hira"),
    (0x3085, "yusmall-hira"),
    (0x3086, "yu-hira"),
    (0x3087, "yosmall-hira"),
    (0x3088, "yo-hira"),
    (0x3089, "ra-hira"),
    (0x308A, "ri-hira"),
    (0x308B, "ru-hira"),
    (0x308C, "re-hira"),
    (0x308D, "ro-hira"),
    (0x308E, "wasmall-hira"),
    (0x308F, "wa-hira"),
    (0x3090, "wi-hira"),
    (0x3091, "we-hira"),
    (0x3092, "wo-hira"),
    (0x3093, "n-hira"),
    (0x3094, "vu-hira"),
    (0x3095, "kasmall-hira"),
    (0x3096, "kesmall-hira"),
    (0x3099, "voicedcomb-kana"),
    (0x309A, "semivoicedcomb-kana"),
    (0x309B, "voiced-kana"),
    (0x309C, "semivoiced-kana"),
    (0x309D, "iteration-hira"),
    (0x309E, "voicediteration-hira"),
    (0x309F, "uni309F"),
];

const KATAKANA_NAMES: &[(u32, &str)] = &[
    (0x30A0, "uni30A0"),
    (0x30A1, "asmall-kata"),
    (0x30A2, "a-kata"),
    (0x30A3, "ismall-kata"),
    (0x30A4, "i-kata"),
    (0x30A5, "usmall-kata"),
    (0x30A6, "u-kata"),
    (0x30A7, "esmall-kata"),
    (0x30A8, "e-kata"),
    (0x30A9, "osmall-kata"),
    (0x30AA, "o-kata"),
    (0x30AB, "ka-kata"),
    (0x30AC, "ga-kata"),
    (0x30AD, "ki-kata"),
    (0x30AE, "gi-kata"),
    (0x30AF, "ku-kata"),
    (0x30B0, "gu-kata"),
    (0x30B1, "ke-kata"),
    (0x30B2, "ge-kata"),
    (0x30B3, "ko-kata"),
    (0x30B4, "go-kata"),
    (0x30B5, "sa-kata"),
    (0x30B6, "za-kata"),
    (0x30B7, "si-kata"),
    (0x30B8, "zi-kata"),
    (0x30B9, "su-kata"),
    (0x30BA, "zu-kata"),
    (0x30BB, "se-kata"),
    (0x30BC, "ze-kata"),
    (0x30BD, "so-kata"),
    (0x30BE, "zo-kata"),
    (0x30BF, "ta-kata"),
    (0x30C0, "da-kata"),
    (0x30C1, "ti-kata"),
    (0x30C2, "di-kata"),
    (0x30C3, "tusmall-kata"),
    (0x30C4, "tu-kata"),
    (0x30C5, "du-kata"),
    (0x30C6, "te-kata"),
    (0x30C7, "de-kata"),
    (0x30C8, "to-kata"),
    (0x30C9, "do-kata"),
    (0x30CA, "na-kata"),
    (0x30CB, "ni-kata"),
    (0x30CC, "nu-kata"),
    (0x30CD, "ne-kata"),
    (0x30CE, "no-kata"),
    (0x30CF, "ha-kata"),
    (0x30D0, "ba-kata"),
    (0x30D1, "pa-kata"),
    (0x30D2, "hi-kata"),
    (0x30D3, "bi-kata"),
    (0x30D4, "pi-kata"),
    (0x30D5, "hu-kata"),
    (0x30D6, "bu-kata"),
    (0x30D7, "pu-kata"),
    (0x30D8, "he-kata"),
    (0x30D9, "be-kata"),
    (0x30DA, "pe-kata"),
    (0x30DB, "ho-kata"),
    (0x30DC, "bo-kata"),
    (0x30DD, "po-kata"),
    (0x30DE, "ma-kata"),
    (0x30DF, "mi-kata"),
    (0x30E0, "mu-kata"),
    (0x30E1, "me-kata"),
    (0x30E2, "mo-kata"),
    (0x30E3, "yasmall-kata"),
    (0x30E4, "ya-kata"),
    (0x30E5, "yusmall-kata"),
    (0x30E6, "yu-kata"),
    (0x30E7, "yosmall-kata"),
    (0x30E8, "yo-kata"),
    (0x30E9, "ra-kata"),
    (0x30EA, "ri-kata"),
    (0x30EB, "ru-kata"),
    (0x30EC, "re-kata"),
    (0x30ED, "ro-kata"),
    (0x30EE, "wasmall-kata"),
    (0x30EF, "wa-kata"),
    (0x30F0, "wi-kata"),
    (0x30F1, "we-kata"),
    (0x30F2, "wo-kata"),
    (0x30F3, "n-kata"),
    (0x30F4, "vu-kata"),
    (0x30F5, "kasmall-kata"),
    (0x30F6, "kesmall-kata"),
    (0x30F7, "va-kata"),
    (0x30F8, "vi-kata"),
    (0x30F9, "ve-kata"),
    (0x30FA, "vo-kata"),
    (0x30FB, "uni30FB"),
    (0x30FC, "prolonged-kana"),
    (0x30FD, "iteration-kata"),
    (0x30FE, "voicediteration-kata"),
    (0x30FF, "uni30FF"),
];

const JAPANESE_PUNCTUATION_NAMES: &[(u32, &str)] = &[
    (0x3000, "uni3000"),
    (0x3001, "uni3001"),
    (0x3002, "uni3002"),
    (0x3003, "uni3003"),
    (0x3005, "uni3005"),
    (0x3006, "uni3006"),
    (0x3007, "zero-han"),
    (0x3008, "uni3008"),
    (0x3009, "uni3009"),
    (0x300A, "uni300A"),
    (0x300B, "uni300B"),
    (0x300C, "uni300C"),
    (0x300D, "uni300D"),
    (0x300E, "uni300E"),
    (0x300F, "uni300F"),
    (0x3010, "uni3010"),
    (0x3011, "uni3011"),
    (0x3014, "uni3014"),
    (0x3015, "uni3015"),
    (0x301C, "uni301C"),
    (0x30FB, "uni30FB"),
    (0x30FC, "prolonged-kana"),
];

fn named_pair_targets(pairs: &[(u32, &str)]) -> Vec<GlyphTarget> {
    pairs
        .iter()
        .map(|&(cp, name)| named_target(cp, name))
        .collect()
}

/// The Global Scripts section, built once. This is the web's
/// `SIDEBAR_LANGUAGE_GROUPS`.
pub fn language_groups() -> &'static [LanguageGroup] {
    static GROUPS: OnceLock<Vec<LanguageGroup>> = OnceLock::new();
    GROUPS.get_or_init(|| {
        let mut arabic_basic_bases = ARABIC_BASIC_SHAPE_BASES.to_vec();
        arabic_basic_bases.extend_from_slice(ARABIC_BASIC_EXTRA_BASES);
        let mut groups = vec![
            LanguageGroup {
                id: "Arab".into(),
                label: "Arabic".into(),
                name_suffix: Some("-ar".into()),
                filters: {
                    let mut filters = vec![
                        arabic_filter("Arab_BasicShapes", "Basic Shapes", ARABIC_BASIC_SHAPE_BASES),
                        arabic_filter("Arab_Basic", "Basic", &arabic_basic_bases),
                    ];
                    filters.extend(glyphset_filters_for_script("Arabic"));
                    filters
                },
            },
            LanguageGroup {
                id: "Hans".into(),
                label: "Chinese".into(),
                name_suffix: None,
                filters: vec![CharacterFilter {
                    id: "Hans".into(),
                    label: "Chinese Han".into(),
                    glyph_names: Vec::new(),
                    targets: Vec::new(),
                    ranges: Vec::new(),
                    entries: Vec::new(),
                    expected_count: None,
                }],
            },
            LanguageGroup {
                id: "Cyrl".into(),
                label: "Cyrillic".into(),
                name_suffix: None,
                filters: glyphset_filters_for_script("Cyrillic"),
            },
            LanguageGroup {
                id: "Deva".into(),
                label: "Devanagari".into(),
                name_suffix: Some("-deva".into()),
                filters: vec![
                    range_targets_filter("Deva_Core", "Devanagari Core", DEVANAGARI_CORE_RANGES),
                    range_targets_filter(
                        "Deva_Letters",
                        "Devanagari Vowels and Consonants",
                        DEVANAGARI_LETTER_RANGES,
                    ),
                    range_targets_filter(
                        "Deva_Marks",
                        "Devanagari Matras and Signs",
                        DEVANAGARI_MARK_RANGES,
                    ),
                    range_targets_filter(
                        "Deva_Digits",
                        "Devanagari Digits and Punctuation",
                        DEVANAGARI_DIGIT_RANGES,
                    ),
                ],
            },
            LanguageGroup {
                id: "Grek".into(),
                label: "Greek".into(),
                name_suffix: None,
                filters: glyphset_filters_for_script("Greek"),
            },
            LanguageGroup {
                id: "Hebr".into(),
                label: "Hebrew".into(),
                name_suffix: Some("-hb".into()),
                filters: vec![
                    named_targets_filter(
                        "GF_Hebrew_Subset",
                        "Google Fonts Hebrew",
                        gf_hebrew_subset_targets(),
                    ),
                    named_targets_filter(
                        "Hebrew_Letters",
                        "Hebrew letters",
                        hebrew_letter_targets(),
                    ),
                    named_targets_filter(
                        "Hebrew_Points_Marks",
                        "Hebrew points and marks",
                        hebrew_points_and_marks_targets(),
                    ),
                    named_targets_filter(
                        "Hebrew_Presentation_Forms",
                        "Hebrew presentation forms",
                        hebrew_presentation_form_targets(),
                    ),
                ],
            },
            LanguageGroup {
                id: "Jpan".into(),
                label: "Japanese".into(),
                name_suffix: None,
                filters: vec![
                    named_targets_filter(
                        "Jpan_Hiragana",
                        "Hiragana",
                        named_pair_targets(HIRAGANA_NAMES),
                    ),
                    named_targets_filter(
                        "Jpan_Katakana",
                        "Katakana",
                        named_pair_targets(KATAKANA_NAMES),
                    ),
                    named_targets_filter(
                        "Jpan_Punctuation",
                        "Punctuation",
                        named_pair_targets(JAPANESE_PUNCTUATION_NAMES),
                    ),
                    CharacterFilter {
                        id: "Jpan".into(),
                        label: "Kana + Han".into(),
                        glyph_names: Vec::new(),
                        targets: Vec::new(),
                        ranges: Vec::new(),
                        entries: Vec::new(),
                        expected_count: None,
                    },
                ],
            },
            LanguageGroup {
                id: "Kore".into(),
                label: "Korean".into(),
                name_suffix: None,
                filters: vec![CharacterFilter {
                    id: "Kore".into(),
                    label: "Hangul".into(),
                    glyph_names: Vec::new(),
                    targets: Vec::new(),
                    ranges: Vec::new(),
                    entries: Vec::new(),
                    expected_count: None,
                }],
            },
            LanguageGroup {
                id: "Latn".into(),
                label: "Latin".into(),
                name_suffix: None,
                filters: glyphset_filters_for_script("Latin"),
            },
            LanguageGroup {
                id: "Thai".into(),
                label: "Thai".into(),
                name_suffix: Some("-thai".into()),
                filters: vec![
                    range_targets_filter("Thai_Core", "Thai Core", THAI_CORE_RANGES),
                    range_targets_filter(
                        "Thai_Consonants",
                        "Thai Consonants",
                        THAI_CONSONANT_RANGES,
                    ),
                    range_targets_filter(
                        "Thai_Vowels_Marks",
                        "Thai Vowels and Marks",
                        THAI_VOWEL_MARK_RANGES,
                    ),
                    range_targets_filter(
                        "Thai_Digits_Symbols",
                        "Thai Digits and Symbols",
                        THAI_DIGIT_SYMBOL_RANGES,
                    ),
                ],
            },
        ];
        // Remaining scripts that only exist as glyphsets.
        for (id, label, script) in [
            ("Phon", "Phonetics", "Phonetics"),
            ("Tran", "TransLatin", "TransLatin"),
        ] {
            let filters = glyphset_filters_for_script(script);
            if !filters.is_empty() {
                groups.push(LanguageGroup {
                    id: id.into(),
                    label: label.into(),
                    name_suffix: None,
                    filters,
                });
            }
        }
        // A filter is listed under its script, so its label leaves out the script's name.
        for group in &mut groups {
            for filter in &mut group.filters {
                filter.label = label_within_group(&group.label, &filter.label);
            }
        }
        groups
    })
}

/// A filter label shown under the group `group`: the group's name removed wherever it is a
/// whole word, with the first letter capitalized. A label that is only the group's name stays.
fn label_within_group(group: &str, label: &str) -> String {
    let words: Vec<&str> = label
        .split_whitespace()
        .filter(|word| *word != group)
        .collect();
    if words.is_empty() {
        return label.to_owned();
    }
    let joined = words.join(" ");
    let mut chars = joined.chars();
    chars.next().map_or(joined.clone(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The Filters section: two Runebender builtins plus the headline GF
/// glyphsets. This is the web's `SIDEBAR_FILTERS`.
pub fn builtin_filters() -> &'static [BuiltinFilter] {
    static FILTERS: OnceLock<Vec<BuiltinFilter>> = OnceLock::new();
    FILTERS.get_or_init(|| {
        let mut filters = vec![
            BuiltinFilter {
                id: "exporting".into(),
                label: "Exporting glyphs".into(),
                glyphset: None,
            },
            BuiltinFilter {
                id: "incompatible".into(),
                label: "Incompatible masters".into(),
                glyphset: None,
            },
        ];
        for id in [
            "GF_Arabic_Core",
            "GF_Cyrillic_Core",
            "GF_Greek_Core",
            "GF_Latin_Core",
            "GF_Latin_Plus",
        ] {
            if let Some(set) = gf_glyphsets().iter().find(|s| s.id == id) {
                filters.push(BuiltinFilter {
                    id: set.id.clone(),
                    label: set.label.clone(),
                    glyphset: Some(character_filter_for_glyphset(set)),
                });
            }
        }
        filters
    })
}

/// Report whether a glyph, by name or codepoint, belongs to a
/// character filter. This is the web's
/// `glyphMatchesCharacterFilter`.
pub fn glyph_matches_character_filter(
    name: &str,
    codepoints: &[u32],
    filter: &CharacterFilter,
) -> bool {
    let scripts = scripts_for_group(&filter.id);
    if !scripts.is_empty() {
        return matches_script(name, codepoints, scripts, None);
    }
    // A glyph usually has one codepoint. Scan the targets without rebuilding
    // an entire membership set for every glyph in a coverage count.
    filter.glyph_names.iter().any(|n| n == name)
        || filter
            .targets
            .iter()
            .any(|target| target.name == name || codepoints.contains(&target.unicode))
        || codepoints.iter().any(|cp| {
            filter
                .ranges
                .iter()
                .any(|&(start, end)| (start..=end).contains(cp))
        })
}

fn scripts_for_group(id: &str) -> &'static [Script] {
    match id {
        "Arab" => &[Script::Arabic],
        "Hans" => &[Script::Han],
        "Cyrl" => &[Script::Cyrillic],
        "Deva" => &[Script::Devanagari],
        "Grek" => &[Script::Greek],
        "Hebr" => &[Script::Hebrew],
        "Jpan" => &[Script::Han, Script::Hiragana, Script::Katakana],
        "Kore" => &[Script::Hangul],
        "Latn" => &[Script::Latin],
        "Thai" => &[Script::Thai],
        _ => &[],
    }
}

fn matches_script(
    name: &str,
    codepoints: &[u32],
    scripts: &[Script],
    suffix: Option<&str>,
) -> bool {
    let properties = ScriptWithExtensions::new();
    let matches = |cp| {
        char::from_u32(cp).is_some_and(|ch| {
            scripts
                .iter()
                .any(|&script| properties.has_script(ch, script))
        })
    };
    if !codepoints.is_empty() {
        return codepoints.iter().copied().any(matches);
    }
    let data = GlyphData::default();
    name.split('.').next().is_some_and(|base| {
        suffix.is_some_and(|suffix| base.ends_with(suffix))
            || base.split('_').any(|part| {
                data.query(part, None)
                    .and_then(|info| info.codepoint)
                    .is_some_and(matches)
            })
    })
}

/// Report whether a Google Fonts glyphset filter has a non-Latin primary script
/// whose glyphs should lead the filtered grid ahead of shared ASCII/punctuation.
pub fn filter_has_non_latin_primary_script(filter_id: &str) -> bool {
    non_latin_script_spec(filter_id).is_some()
}

/// For a non-Latin Google Fonts glyphset filter (such as `GF_Arabic_Core`), report
/// whether a glyph belongs to that glyphset's primary script rather than its shared
/// ASCII/Latin subset. Returns `None` for Latin or non-script filters.
pub fn filter_primary_script_matches(
    name: &str,
    codepoints: &[u32],
    filter_id: &str,
) -> Option<bool> {
    let (scripts, suffix) = non_latin_script_spec(filter_id)?;
    Some(matches_script(name, codepoints, scripts, suffix))
}

fn non_latin_script_spec(filter_id: &str) -> Option<(&'static [Script], Option<&'static str>)> {
    let set = gf_glyphsets().iter().find(|set| set.id == filter_id)?;
    match set.script.as_str() {
        "Arabic" => Some((&[Script::Arabic], Some("-ar"))),
        "Cyrillic" => Some((&[Script::Cyrillic], Some("-cy"))),
        "Devanagari" => Some((&[Script::Devanagari], Some("-deva"))),
        "Greek" => Some((&[Script::Greek], None)),
        "Hebrew" => Some((&[Script::Hebrew], Some("-hb"))),
        "Thai" => Some((&[Script::Thai], Some("-thai"))),
        _ => None,
    }
}

/// Match Unicode script membership, with a name fallback for unencoded glyphs.
/// Specialist groups such as Phonetics use their glyphsets.
pub fn glyph_matches_language_group(name: &str, codepoints: &[u32], group: &LanguageGroup) -> bool {
    let scripts = scripts_for_group(&group.id);
    if !scripts.is_empty() {
        return matches_script(name, codepoints, scripts, group.name_suffix.as_deref());
    }
    group
        .filters
        .iter()
        .any(|filter| glyph_matches_character_filter(name, codepoints, filter))
}

/// The category rows' subfilters, keyed by the category name used in
/// `crate::analysis::category`. This is the web's `CATEGORY_GROUPS`.
pub fn category_subfilters(category: &str) -> &'static [(&'static str, &'static str)] {
    match category {
        "Letter" => &[
            ("uppercase", "Uppercase"),
            ("lowercase", "Lowercase"),
            ("ligature", "Ligature"),
        ],
        "Number" => &[
            ("decimal", "Decimal"),
            ("tabular", "Tabular"),
            ("fraction", "Fraction"),
            ("superior-inferior", "Superior/Inferior"),
        ],
        "Separator" => &[("space", "Space"), ("line", "Line")],
        "Punctuation" => &[
            ("quote", "Quote"),
            ("dash", "Dash"),
            ("paren", "Parenthesis"),
        ],
        "Symbol" => &[
            ("currency", "Currency"),
            ("math", "Math"),
            ("arrow", "Arrow"),
        ],
        "Mark" => &[("nonspacing", "Nonspacing"), ("spacing", "Spacing")],
        _ => &[],
    }
}

/// Report whether a glyph matches a category subfilter. `category`
/// must already match; this refines within it. This is the web's
/// `glyphMatchesCategorySubfilter`.
pub fn glyph_matches_subfilter(name: &str, codepoints: &[u32], subfilter: &str) -> bool {
    let lower = name.to_lowercase();
    let chars = || codepoints.iter().copied().filter_map(char::from_u32);
    let general = CodePointMapData::<GeneralCategory>::new();
    let category = |value| chars().any(|c| general.get(c) == value);
    let base_char = || {
        let base = name.split('.').next()?;
        GlyphData::default()
            .query(base, None)?
            .codepoint
            .and_then(char::from_u32)
    };
    let subcategory = |value| {
        GlyphData::default()
            .query(name, None)
            .and_then(|info| info.subcategory)
            == Some(value)
    };
    let suffix = |names: &[&str]| {
        lower
            .split('.')
            .skip(1)
            .any(|suffix| names.contains(&suffix))
    };
    match subfilter {
        "uppercase" => chars().any(char::is_uppercase)
            || (codepoints.is_empty()
                && (subcategory(Subcategory::Uppercase)
                    || base_char().is_some_and(char::is_uppercase))),
        "lowercase" => chars().any(char::is_lowercase)
            || (codepoints.is_empty()
                && (subcategory(Subcategory::Lowercase)
                    || base_char().is_some_and(char::is_lowercase))),
        "ligature" => name.contains('_') || subcategory(Subcategory::Ligature),
        "decimal" => category(GeneralCategory::DecimalNumber)
            || (codepoints.is_empty()
                && (subcategory(Subcategory::DecimalDigit)
                    || base_char().is_some_and(|c| general.get(c) == GeneralCategory::DecimalNumber))),
        "tabular" => suffix(&["tf", "tnum", "tab", "tabular", "tosf", "tlf"]),
        "fraction" => subcategory(Subcategory::Fraction)
            || chars().any(|c| matches!(c, '¼'..='¾' | '⅐'..='⅟' | '↉')),
        "superior-inferior" => [".sups", ".subs", "superior", "inferior", ".numr", ".dnom"]
            .iter()
            .any(|p| lower.contains(p)) || subcategory(Subcategory::Superscript),
        "space" => category(GeneralCategory::SpaceSeparator)
            || (codepoints.is_empty() && subcategory(Subcategory::Space)),
        "line" => category(GeneralCategory::LineSeparator)
            || category(GeneralCategory::ParagraphSeparator),
        "quote" => {
            ["quote", "quotedbl", "guillemet", "single"]
                .iter()
                .any(|p| lower.contains(p))
                || chars().any(|c| "'\"‘’“”«»".contains(c))
                || subcategory(Subcategory::Quote)
        }
        "dash" => {
            ["dash", "hyphen", "minus"]
                .iter()
                .any(|p| lower.contains(p))
                || category(GeneralCategory::DashPunctuation)
                || subcategory(Subcategory::Dash)
        }
        "paren" => {
            ["paren", "bracket", "brace"]
                .iter()
                .any(|p| lower.contains(p))
                || category(GeneralCategory::OpenPunctuation)
                || category(GeneralCategory::ClosePunctuation)
                || subcategory(Subcategory::Parenthesis)
        }
        "currency" => category(GeneralCategory::CurrencySymbol)
            || (codepoints.is_empty() && subcategory(Subcategory::Currency)),
        "math" => category(GeneralCategory::MathSymbol) || subcategory(Subcategory::Math),
        "arrow" => {
            lower.contains("arrow") || subcategory(Subcategory::Arrow)
                || codepoints.iter().any(|&cp| matches!(cp, 0x2190..=0x21ff | 0x27f0..=0x27ff | 0x2900..=0x297f | 0x1f800..=0x1f8ff))
        }
        "nonspacing" => category(GeneralCategory::NonspacingMark)
            || category(GeneralCategory::EnclosingMark)
            || (codepoints.is_empty() && (subcategory(Subcategory::Nonspacing) || subcategory(Subcategory::Enclosing))),
        "spacing" => category(GeneralCategory::SpacingMark)
            || (codepoints.is_empty() && (subcategory(Subcategory::Spacing) || subcategory(Subcategory::SpacingCombining))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn filter_labels_leave_out_their_script_name() {
        assert_eq!(label_within_group("Hebrew", "Hebrew letters"), "Letters");
        assert_eq!(
            label_within_group("Hebrew", "Google Fonts Hebrew"),
            "Google Fonts"
        );
        assert_eq!(
            label_within_group("Hebrew", "Hebrew points and marks"),
            "Points and marks"
        );
        assert_eq!(label_within_group("Latin", "GF Latin Core"), "GF Core");
        assert_eq!(label_within_group("Devanagari", "Devanagari"), "Devanagari");
        assert_eq!(label_within_group("Japanese", "Kana + Han"), "Kana + Han");
        let hebrew = language_groups()
            .iter()
            .find(|group| group.label == "Hebrew")
            .unwrap();
        assert!(
            hebrew
                .filters
                .iter()
                .all(|filter| !filter.label.contains("Hebrew"))
        );
    }

    use super::*;

    #[cfg(feature = "integration-fonts")]
    fn fixture_glyphs() -> Vec<(String, Vec<u32>)> {
        let font =
            norad::Font::load(crate::testing::fonts::virtua_regular_ufo()).expect("fixture font");
        font.iter_layers()
            .next()
            .expect("default layer")
            .iter()
            .map(|g| {
                (
                    g.name().to_string(),
                    g.codepoints.iter().map(|c| c as u32).collect(),
                )
            })
            .collect()
    }

    #[cfg(feature = "integration-fonts")]
    fn count_filter(glyphs: &[(String, Vec<u32>)], filter: &CharacterFilter) -> usize {
        glyphs
            .iter()
            .filter(|(name, cps)| glyph_matches_character_filter(name, cps, filter))
            .count()
    }

    #[test]
    fn character_filter_matches_any_codepoint_and_keeps_name_and_range_fallbacks() {
        let filter = CharacterFilter {
            id: "test".into(),
            label: "Test".into(),
            glyph_names: vec!["named".into()],
            targets: vec![GlyphTarget {
                name: "A".into(),
                unicode: 0x41,
            }],
            ranges: vec![(0x30, 0x39)],
            entries: Vec::new(),
            expected_count: None,
        };
        assert!(glyph_matches_character_filter(
            "renamed",
            &[0x42, 0x41],
            &filter
        ));
        assert!(glyph_matches_character_filter("named", &[], &filter));
        assert!(glyph_matches_character_filter("digit", &[0x35], &filter));
        assert!(!glyph_matches_character_filter("missing", &[0x42], &filter));
        assert!(glyph_matches_character_filter("A", &[], &filter));
        assert_eq!(
            filter.covered_targets(&HashSet::from(["A", "renamed"]), &HashSet::from([0x41])),
            1
        );
    }

    #[test]
    fn glyphsets_parse_and_expected_counts_hold() {
        let sets = gf_glyphsets();
        assert_eq!(sets.len(), 27);
        for set in sets {
            assert_eq!(set.glyph_names.len(), set.expected_count, "{}", set.id);
        }
    }

    #[cfg(feature = "integration-fonts")]
    #[test]
    fn fixture_font_coverage_includes_the_named_matches_and_bounds_totals() {
        let glyphs = fixture_glyphs();
        let arabic = &language_groups()[0];
        assert_eq!(arabic.id, "Arab");
        // The web sidebar shows Basic Shapes 79 and Basic 152 for
        // Virtua Grotesk.
        let shapes = &arabic.filters[0];
        assert_eq!(shapes.label, "Basic Shapes");
        assert_eq!(count_filter(&glyphs, shapes), 79);
        let basic = &arabic.filters[1];
        assert_eq!(count_filter(&glyphs, basic), 152);
        // Those were the original name-only minima. Unicode aliases may contribute more.
        let arabic_core = arabic
            .filters
            .iter()
            .find(|f| f.id == "GF_Arabic_Core")
            .unwrap();
        let names = glyphs.iter().map(|(name, _)| name.as_str()).collect();
        let codepoints = glyphs
            .iter()
            .flat_map(|(_, values)| values.iter().copied())
            .collect();
        let coverage = arabic_core.covered_targets(&names, &codepoints);
        assert!((360..=383).contains(&coverage), "{coverage}");
        assert_eq!(arabic_core.expected_count, Some(383));
        let latin_core = builtin_filters()
            .iter()
            .find(|f| f.id == "GF_Latin_Core")
            .and_then(|f| f.glyphset.as_ref())
            .unwrap();
        let coverage = latin_core.covered_targets(&names, &codepoints);
        assert!((322..=324).contains(&coverage), "{coverage}");
        assert_eq!(latin_core.expected_count, Some(324));
    }

    #[cfg(feature = "integration-fonts")]
    #[test]
    fn language_group_rows_match_scripts_not_glyphset_latin() {
        let glyphs = fixture_glyphs();
        let arabic = &language_groups()[0];
        // "A" is Latin: the Arabic group row must not claim it even
        // though the GF Arabic glyphsets carry Latin punctuation.
        assert!(!glyph_matches_language_group("A", &[0x41], arabic));
        assert!(glyph_matches_language_group("beh-ar.init", &[], arabic));
        let count = glyphs
            .iter()
            .filter(|(name, cps)| glyph_matches_language_group(name, cps, arabic))
            .count();
        assert!(count > 0, "fixture font has Arabic glyphs");
    }

    #[test]
    fn subfilters_classify() {
        assert!(glyph_matches_subfilter("A", &[0x41], "uppercase"));
        assert!(!glyph_matches_subfilter("a", &[0x61], "uppercase"));
        assert!(glyph_matches_subfilter("f_i", &[], "ligature"));
        assert!(glyph_matches_subfilter("dollar", &[0x24], "currency"));
        assert!(glyph_matches_subfilter("gravecomb", &[0x300], "nonspacing"));
        assert!(glyph_matches_subfilter("anonymous", &[0x0665], "decimal"));
        assert!(glyph_matches_subfilter("zero.tf", &[], "tabular"));
        assert!(glyph_matches_subfilter("zero.tf", &[], "decimal"));
        assert!(glyph_matches_subfilter("A.ss01", &[], "uppercase"));
        assert!(glyph_matches_subfilter("renamed", &[0x20aa], "currency"));
        assert!(glyph_matches_subfilter("anonymous", &[0x0903], "spacing"));
        assert!(!glyph_matches_subfilter("anonymous", &[0x0300], "spacing"));
    }

    #[test]
    fn global_scripts_and_their_subfilters_use_unicode_script_membership() {
        let group = |id| {
            language_groups()
                .iter()
                .find(|group| group.id == id)
                .unwrap()
        };
        assert!(!glyph_matches_language_group(
            "bracketleft",
            &[0x005b],
            group("Latn")
        ));
        assert!(glyph_matches_language_group("A.ss01", &[], group("Latn")));
        assert!(glyph_matches_language_group(
            "beh-ar.init",
            &[],
            group("Arab")
        ));
        assert!(glyph_matches_language_group(
            "renamed",
            &[0x20, 0x05d0],
            group("Hebr")
        ));
        let chinese = group("Hans");
        assert!(glyph_matches_language_group("renamed", &[0x20000], chinese));
        assert!(glyph_matches_character_filter(
            "renamed",
            &[0x20000],
            &chinese.filters[0]
        ));

        let hebrew = group("Hebr");
        assert!(glyph_matches_character_filter(
            "anonymous",
            &[0x0591],
            &hebrew.filters[2]
        ));
        assert!(!glyph_matches_character_filter(
            "maqaf",
            &[0x05be],
            &hebrew.filters[2]
        ));
        assert!(!glyph_matches_character_filter(
            "geresh",
            &[0x05f3],
            &hebrew.filters[1]
        ));
    }

    #[test]
    fn japanese_kana_and_punctuation_filters_match_glyph_data_and_coverage() {
        let data = GlyphData::default();
        let mismatches: Vec<_> = HIRAGANA_NAMES
            .iter()
            .chain(KATAKANA_NAMES)
            .chain(JAPANESE_PUNCTUATION_NAMES)
            .filter_map(|&(cp, name)| {
                let queried = data.query(name, None).and_then(|entry| entry.codepoint);
                (queried != Some(cp)).then_some((cp, name, queried))
            })
            .collect();
        assert!(
            mismatches.is_empty(),
            "Japanese target mismatches: {mismatches:X?}"
        );

        let japanese = language_groups()
            .iter()
            .find(|group| group.id == "Jpan")
            .unwrap();
        let hira = japanese
            .filters
            .iter()
            .find(|f| f.id == "Jpan_Hiragana")
            .unwrap();
        let kata = japanese
            .filters
            .iter()
            .find(|f| f.id == "Jpan_Katakana")
            .unwrap();
        assert_eq!(hira.expected_count, Some(HIRAGANA_NAMES.len()));
        assert_eq!(kata.expected_count, Some(KATAKANA_NAMES.len()));
        // Both Glyphs nice names and raw Unicode codepoints count as covered.
        let names = HashSet::from(["a-hira", "uni3044"]);
        let codepoints = HashSet::from([0x3042, 0x3044]);
        assert_eq!(hira.covered_targets(&names, &codepoints), 2);
        assert_eq!(
            hira.missing_targets(&names, &codepoints).len(),
            HIRAGANA_NAMES.len() - 2
        );
        assert!(glyph_matches_character_filter("a-hira", &[0x3042], hira));
        assert!(!glyph_matches_character_filter("a-kata", &[0x30A2], hira));
        assert!(glyph_matches_character_filter("a-kata", &[0x30A2], kata));
    }

    #[test]
    fn devanagari_thai_cyrillic_and_greek_filters_provide_scaffoldable_targets() {
        let group = |id| {
            language_groups()
                .iter()
                .find(|group| group.id == id)
                .unwrap()
        };

        let deva = group("Deva");
        assert!(
            deva.filters
                .iter()
                .all(|filter| !filter.label.contains("Devanagari"))
        );
        let deva_core = deva.filters.iter().find(|f| f.id == "Deva_Core").unwrap();
        assert_eq!(deva_core.expected_count, Some(87));
        assert_eq!(deva_core.entries.len(), 87);
        assert!(glyph_matches_character_filter(
            "ka-deva",
            &[0x0915],
            deva_core
        ));
        assert!(glyph_matches_character_filter(
            "uni094D",
            &[0x094D],
            deva_core
        ));
        assert!(glyph_matches_character_filter(
            "uni0964",
            &[0x0964],
            deva_core
        ));
        assert!(glyph_matches_character_filter(
            "uni0966",
            &[0x0966],
            deva_core
        ));
        assert!(!glyph_matches_character_filter("A", &[0x0041], deva_core));
        assert!(!glyph_matches_character_filter(
            "uni093A",
            &[0x093A],
            deva_core
        ));
        assert!(glyph_matches_language_group("ka_ssa-deva.half", &[], deva));

        let deva_names = HashSet::from(["ka-deva", "uni094D"]);
        let deva_cps = HashSet::from([0x0915, 0x094D]);
        assert_eq!(deva_core.covered_targets(&deva_names, &deva_cps), 2);
        let deva_missing = deva_core.missing_targets(&deva_names, &deva_cps);
        assert_eq!(deva_missing.len(), 85);
        assert!(!deva_missing.iter().any(|(_, cp)| *cp == Some(0x0915)));
        assert!(deva_missing.iter().any(|(_, cp)| *cp == Some(0x0901)));
        assert_eq!(glyph_preview_text("uni0915", Some(0x0915)), "क");

        let thai = group("Thai");
        assert!(
            thai.filters
                .iter()
                .all(|filter| !filter.label.contains("Thai"))
        );
        let thai_core = thai.filters.iter().find(|f| f.id == "Thai_Core").unwrap();
        assert_eq!(thai_core.expected_count, Some(87));
        assert_eq!(thai_core.entries.len(), 87);
        assert!(glyph_matches_character_filter(
            "koKai-thai",
            &[0x0E01],
            thai_core
        ));
        assert!(glyph_matches_character_filter("baht", &[0x0E3F], thai_core));
        assert!(glyph_matches_character_filter(
            "uni0E50",
            &[0x0E50],
            thai_core
        ));
        assert!(!glyph_matches_character_filter(
            "uni0E3B",
            &[0x0E3B],
            thai_core
        ));
        assert!(glyph_matches_language_group("maiEk-thai.small", &[], thai));

        let thai_names = HashSet::from(["koKai-thai", "baht"]);
        let thai_cps = HashSet::from([0x0E01, 0x0E3F]);
        assert_eq!(thai_core.covered_targets(&thai_names, &thai_cps), 2);
        let thai_missing = thai_core.missing_targets(&thai_names, &thai_cps);
        assert_eq!(thai_missing.len(), 85);
        assert!(thai_missing.iter().any(|(_, cp)| *cp == Some(0x0E48)));
        assert_eq!(glyph_preview_text("uni0E01", Some(0x0E01)), "ก");

        for (group_id, filter_id) in [("Cyrl", "GF_Cyrillic_Core"), ("Grek", "GF_Greek_Core")] {
            let core = group(group_id)
                .filters
                .iter()
                .find(|f| f.id == filter_id)
                .unwrap();
            assert!(core.expected_count.is_some());
            assert!(
                !core
                    .missing_targets(&HashSet::new(), &HashSet::new())
                    .is_empty()
            );
        }

        assert!(filter_has_non_latin_primary_script("GF_Arabic_Core"));
        assert!(!filter_has_non_latin_primary_script("GF_Latin_Core"));
        assert_eq!(
            filter_primary_script_matches("alef-ar", &[0x0627], "GF_Arabic_Core"),
            Some(true)
        );
        assert_eq!(
            filter_primary_script_matches("beh-ar.init", &[], "GF_Arabic_Core"),
            Some(true)
        );
        assert_eq!(
            filter_primary_script_matches("A", &[0x0041], "GF_Arabic_Core"),
            Some(false)
        );
        assert_eq!(
            filter_primary_script_matches("A", &[0x0041], "GF_Latin_Core"),
            None
        );
    }
}
