// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! UFO metadata and Designspace rules supplied to the live compiler.

use super::super::model::font_info::{CanonicalFontInfo, OpenTypeWidthClass};
use super::super::model::glyph_metadata::OpenTypeGlyphCategory;
use icu_properties::{
    CodePointMapData,
    props::{GeneralCategory, GeneralCategoryGroup},
};

// An imported UFO without openTypeHeadCreated must compile identically after every reopen.
// File timestamps and the time at which Babelfont's empty font was constructed are not inputs.
const UNDATED_SOURCE_CREATION_DATE: &str = "2000-01-01T00:00:00Z";

fn valid_ufo_creation_date_shape(raw: &str) -> bool {
    raw.len() == 19
        && raw.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'/',
            10 => byte == b' ',
            13 | 16 => byte == b':',
            _ => byte.is_ascii_digit(),
        })
        && raw[11..13].parse::<u8>().is_ok_and(|hour| hour < 24)
        && raw[14..16].parse::<u8>().is_ok_and(|minute| minute < 60)
        && raw[17..19].parse::<u8>().is_ok_and(|second| second < 60)
}

/// Quantize an exact editable units-per-em value for OpenType compilation.
pub(super) fn units_per_em(value: f64) -> Result<u16, String> {
    if !value.is_finite() {
        return Err("units per em must be finite".into());
    }
    let rounded = value.round();
    if !(16.0..=16384.0).contains(&rounded) {
        return Err("units per em must be between 16 and 16384".into());
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the rounded value was checked against the complete accepted u16 subrange"
    )]
    Ok(rounded as u16)
}

/// Quantize an exact editable metric for Babelfont's integer compiler snapshot.
pub(super) fn metric(name: &str, value: f64) -> Result<i32, String> {
    if !value.is_finite() {
        return Err(format!("{name} must be finite"));
    }
    let rounded = value.round();
    if rounded < f64::from(i32::MIN) || rounded > f64::from(i32::MAX) {
        return Err(format!("{name} is outside the OpenType metric range"));
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the rounded value was checked against the complete i32 range"
    )]
    Ok(rounded as i32)
}

/// Quantize one exact source kerning value for Babelfont's compiler snapshot.
pub(super) fn kerning(value: f64) -> Result<i16, String> {
    if !value.is_finite() {
        return Err("kerning must be finite".into());
    }
    let rounded = value.round();
    if rounded < f64::from(i16::MIN) || rounded > f64::from(i16::MAX) {
        return Err("kerning is outside the OpenType compiler range".into());
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the rounded value was checked against the complete i16 range"
    )]
    Ok(rounded as i16)
}

/// Copy source groups into Babelfont's two compiler-side kerning-group maps.
///
/// The iterator uses owned strings so canonical metadata can feed this immutable snapshot without
/// coupling the compiler adapter to document storage.
pub(super) fn apply_groups(
    font: &mut babelfont::Font,
    groups: impl IntoIterator<Item = (String, Vec<String>)>,
) {
    font.first_kern_groups.clear();
    font.second_kern_groups.clear();
    for (name, members) in groups {
        let destination = if name.starts_with("public.kern1.") {
            &mut font.first_kern_groups
        } else if name.starts_with("public.kern2.") {
            &mut font.second_kern_groups
        } else {
            continue;
        };
        destination.insert(name.into(), members.into_iter().map(Into::into).collect());
    }
}

/// Quantize exact kerning pairs into one immutable Babelfont master.
pub(super) fn apply_kerning(
    master: &mut babelfont::Master,
    pairs: impl IntoIterator<Item = (String, String, f64)>,
) -> Result<(), String> {
    for (left, right, value) in pairs {
        let participant = |name: String| {
            if name.starts_with("public.kern") {
                format!("@{name}")
            } else {
                name
            }
        };
        master.kerning.insert(
            (participant(left).into(), participant(right).into()),
            kerning(value)?,
        );
    }
    Ok(())
}

/// Resolve a compiler category from canonical explicit data or inferred layer values.
pub(crate) fn glyph_category_from_values<'a>(
    glyph_name: &str,
    explicit: Option<&OpenTypeGlyphCategory>,
    codepoints: impl IntoIterator<Item = char>,
    anchor_names: impl IntoIterator<Item = &'a str>,
) -> Result<babelfont::GlyphCategory, String> {
    use babelfont::GlyphCategory;
    match explicit {
        Some(OpenTypeGlyphCategory::Base) => return Ok(GlyphCategory::Base),
        Some(OpenTypeGlyphCategory::Mark) => return Ok(GlyphCategory::Mark),
        Some(OpenTypeGlyphCategory::Ligature) => return Ok(GlyphCategory::Ligature),
        Some(category @ (OpenTypeGlyphCategory::Unassigned | OpenTypeGlyphCategory::Component)) => {
            return Ok(GlyphCategory::Custom(category.as_source().to_owned()));
        }
        Some(category) => {
            return Err(format!(
                "{glyph_name}: unsupported OpenType category {}",
                category.as_source()
            ));
        }
        None => (),
    }
    // Spacing accents may carry alignment anchors copied from their combining forms.
    // A real combining codepoint or an explicit class still takes precedence.
    let mut spacing_accent = false;
    for codepoint in codepoints {
        if GeneralCategoryGroup::Mark
            .contains(CodePointMapData::<GeneralCategory>::new().get(codepoint))
        {
            return Ok(GlyphCategory::Mark);
        }
        spacing_accent |= matches!(
            codepoint,
            '^' | '`'
                | '~'
                | '¨'
                | '¯'
                | '´'
                | '¸'
                | 'ˆ'
                | 'ˇ'
                | 'ˉ'
                | '˘'
                | '˙'
                | '˚'
                | '˛'
                | '˜'
                | '˝'
        );
    }
    let mut ligature = false;
    for name in anchor_names {
        if !spacing_accent && name.starts_with('_') {
            return Ok(GlyphCategory::Mark);
        }
        ligature |= name
            .rsplit_once('_')
            .is_some_and(|(_, suffix)| suffix.parse::<usize>().is_ok_and(|index| index > 0));
    }
    Ok(if ligature {
        GlyphCategory::Ligature
    } else {
        GlyphCategory::Base
    })
}

pub(super) const FONT_INFO_OVERRIDES_KEY: &str = "com.runebender.compiler.fontInfoOverrides";

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(super) struct FontInfoOverrides {
    pub(super) short_vendor: Option<String>,
    is_fixed_pitch: Option<bool>,
    lowest_rec_ppem: Option<u16>,
    family_class: Option<i16>,
    panose: Option<fontir::ir::Panose>,
    unicode_range_bits: Option<std::collections::BTreeSet<u32>>,
    codepage_range_bits: Option<std::collections::BTreeSet<u32>>,
    gasp: Vec<write_fonts::tables::gasp::GaspRange>,
}

impl FontInfoOverrides {
    fn new(info: &CanonicalFontInfo) -> Result<Option<Self>, String> {
        use write_fonts::tables::gasp::{GaspRange, GaspRangeBehavior};

        // The OS/2 tag is padded to four bytes. A generated name ID 3 uses
        // the source vendor string, while an authored identifier stays intact.
        let short_vendor = info
            .open_type
            .vendor_id
            .as_ref()
            .filter(|id| info.names.unique_id.is_none() && !id.trim().is_empty() && id.len() < 4)
            .cloned();
        let info = &info.open_type;
        if short_vendor.is_none()
            && info.is_fixed_pitch.is_none()
            && info.lowest_rec_ppem.is_none()
            && info.family_class.is_none()
            && info.panose.is_none()
            && info.unicode_ranges.is_none()
            && info.code_page_ranges.is_none()
            && info.gasp_ranges.is_none()
        {
            return Ok(None);
        }
        let panose = info
            .panose
            .map(panose)
            .transpose()
            .map_err(|_| "OS/2 PANOSE value exceeds one byte")?;
        let gasp = info
            .gasp_ranges
            .iter()
            .flatten()
            .map(|range| {
                let limit = u16::try_from(range.max_ppem)
                    .map_err(|_| "gasp range exceeds the OpenType limit")?;
                let mask = range.behavior_bits().fold(0, |mask, bit| mask | (1 << bit));
                Ok::<_, String>(GaspRange::new(
                    limit,
                    GaspRangeBehavior::from_bits_truncate(mask),
                ))
            })
            .collect::<Result<_, _>>()?;
        Ok(Some(Self {
            short_vendor,
            is_fixed_pitch: info.is_fixed_pitch,
            lowest_rec_ppem: info
                .lowest_rec_ppem
                .map(u16::try_from)
                .transpose()
                .map_err(|_| "head lowest recommended PPEM exceeds the OpenType limit")?,
            family_class: info.family_class.map(i16::from_be_bytes),
            panose,
            unicode_range_bits: range_bits(info.unicode_ranges.as_deref(), 128)?,
            codepage_range_bits: range_bits(info.code_page_ranges.as_deref(), 64)?,
            gasp,
        }))
    }

    pub(super) fn apply_to(&self, misc: &mut fontir::ir::MiscMetadata) {
        if let Some(fixed) = self.is_fixed_pitch {
            misc.is_fixed_pitch = Some(fixed);
        }
        if let Some(lowest_rec_ppem) = self.lowest_rec_ppem {
            misc.lowest_rec_ppm = lowest_rec_ppem;
        }
        misc.family_class = self.family_class;
        misc.panose.clone_from(&self.panose);
        misc.unicode_range_bits = self
            .unicode_range_bits
            .as_ref()
            .map(|bits| bits.iter().copied().collect());
        misc.codepage_range_bits = self
            .codepage_range_bits
            .as_ref()
            .map(|bits| bits.iter().copied().collect());
        misc.gasp.clone_from(&self.gasp);
    }
}

fn panose(values: [u32; 10]) -> Result<fontir::ir::Panose, std::num::TryFromIntError> {
    let [
        family_type,
        serif_style,
        weight,
        proportion,
        contrast,
        stroke_variation,
        arm_style,
        letterform,
        midline,
        x_height,
    ] = values.map(u8::try_from);
    Ok(fontir::ir::Panose {
        family_type: family_type?,
        serif_style: serif_style?,
        weight: weight?,
        proportion: proportion?,
        contrast: contrast?,
        stroke_variation: stroke_variation?,
        arm_style: arm_style?,
        letterform: letterform?,
        midline: midline?,
        x_height: x_height?,
    })
}

fn range_bits(
    values: Option<&[u8]>,
    limit: u8,
) -> Result<Option<std::collections::BTreeSet<u32>>, String> {
    values
        .map(|bits| {
            bits.iter()
                .map(|&bit| {
                    if bit >= limit {
                        return Err(format!("OS/2 range bit {bit} is outside 0..{limit}"));
                    }
                    Ok(u32::from(bit))
                })
                .collect()
        })
        .transpose()
}

pub(super) fn apply(font: &mut babelfont::Font, info: &CanonicalFontInfo) -> Result<(), String> {
    font.date = match &info.open_type_head_created {
        Some(raw) => {
            if !valid_ufo_creation_date_shape(raw) {
                return Err(format!("invalid UFO openTypeHeadCreated {raw:?}"));
            }
            let iso = format!("{}Z", raw.replace('/', "-").replace(' ', "T"));
            iso.parse()
                .map_err(|_| format!("invalid UFO openTypeHeadCreated {raw:?}"))?
        }
        None => UNDATED_SOURCE_CREATION_DATE
            .parse()
            .expect("the fixed undated-source creation date is valid"),
    };
    macro_rules! names {
        ($($target:ident => $source:ident),* $(,)?) => {
            $(font.names.$target = info.names.$source.as_ref().map_or_else(
                Default::default,
                |value| value.as_str().into(),
            );)*
        };
    }
    names! {
        copyright => copyright, trademark => trademark, designer => designer,
        designer_url => designer_url, manufacturer => manufacturer,
        manufacturer_url => manufacturer_url, description => description,
        license => license, license_url => license_url, version => version,
        unique_id => unique_id, sample_text => sample_text, full_name => full_name,
        postscript_name => postscript_name, typographic_family => typographic_family,
        wws_family_name => wws_family_name,
        wws_subfamily_name => wws_subfamily_name,
    }
    font.names.typographic_subfamily = info
        .names
        .typographic_subfamily
        .as_deref()
        .or(info.names.style_name.as_deref())
        .map_or_else(Default::default, Into::into);
    if let Some(overrides) = FontInfoOverrides::new(info)? {
        font.format_specific.insert(
            FONT_INFO_OVERRIDES_KEY.into(),
            serde_json::to_value(overrides).map_err(|error| error.to_string())?,
        );
    }
    font.note.clone_from(&info.note);
    font.version = (
        u16::try_from(info.version_major.unwrap_or(1)).map_err(|_| "invalid major version")?,
        u16::try_from(info.version_minor.unwrap_or(0)).map_err(|_| "invalid minor version")?,
    );
    let bits = |values: &Option<Vec<u8>>| -> Option<u16> {
        values.as_ref().map(|bits| {
            bits.iter()
                .filter(|bit| **bit < 16)
                .fold(0, |value, bit| value | (1 << bit))
        })
    };
    font.custom_ot_values.head_flags = bits(&info.open_type.head_flags);
    font.custom_ot_values.os2_fs_type = bits(&info.open_type.fs_type);
    font.custom_ot_values.os2_fs_selection = bits(&info.open_type.fs_selection);
    font.custom_ot_values.os2_us_weight_class = info
        .open_type
        .weight_class
        .map(u16::try_from)
        .transpose()
        .map_err(|_| "weight class outside OpenType range")?;
    font.custom_ot_values.os2_us_width_class =
        info.open_type.width_class.map(|value| match value {
            OpenTypeWidthClass::UltraCondensed => 1,
            OpenTypeWidthClass::ExtraCondensed => 2,
            OpenTypeWidthClass::Condensed => 3,
            OpenTypeWidthClass::SemiCondensed => 4,
            OpenTypeWidthClass::Normal => 5,
            OpenTypeWidthClass::SemiExpanded => 6,
            OpenTypeWidthClass::Expanded => 7,
            OpenTypeWidthClass::ExtraExpanded => 8,
            OpenTypeWidthClass::UltraExpanded => 9,
        });
    // Match fontc. Blank IDs mean unset, and shorter IDs are space-padded only in the binary.
    font.custom_ot_values.os2_vendor_id = info
        .open_type
        .vendor_id
        .as_deref()
        .filter(|vendor| !vendor.trim().is_empty())
        .map(|vendor| {
            vendor
                .parse()
                .map_err(|error| format!("invalid vendor ID {vendor:?}: {error}"))
        })
        .transpose()?;
    Ok(())
}

pub(super) fn metrics(
    master: &mut babelfont::Master,
    info: &CanonicalFontInfo,
) -> Result<(), String> {
    master.metrics.clear();
    macro_rules! metrics {
        ($($target:ident => $source:ident),* $(,)?) => {
            $(if let Some(value) = info.open_type_metrics.$source {
                master.metrics.insert(babelfont::MetricType::$target, value);
            })*
        };
    }
    metrics! {
        HheaAscender => hhea_ascender, HheaDescender => hhea_descender,
        HheaLineGap => hhea_line_gap, HheaCaretSlopeRise => hhea_caret_slope_rise,
        HheaCaretSlopeRun => hhea_caret_slope_run, HheaCaretOffset => hhea_caret_offset,
        TypoAscender => typo_ascender, TypoDescender => typo_descender,
        TypoLineGap => typo_line_gap, SubscriptXSize => subscript_x_size,
        SubscriptYSize => subscript_y_size, SubscriptXOffset => subscript_x_offset,
        SubscriptYOffset => subscript_y_offset, SuperscriptXSize => superscript_x_size,
        SuperscriptYSize => superscript_y_size, SuperscriptXOffset => superscript_x_offset,
        SuperscriptYOffset => superscript_y_offset, StrikeoutSize => strikeout_size,
        StrikeoutPosition => strikeout_position, VheaAscender => vhea_ascender,
        VheaDescender => vhea_descender, VheaLineGap => vhea_line_gap,
    }
    for (key, value) in [
        (
            babelfont::MetricType::UnderlinePosition,
            info.metrics.underline_position,
        ),
        (
            babelfont::MetricType::UnderlineThickness,
            info.metrics.underline_thickness,
        ),
    ] {
        if let Some(value) = value {
            let value = metric(&format!("{key:?}"), value)?;
            master.metrics.insert(key, value);
        }
    }
    for (key, value) in [
        (
            babelfont::MetricType::WinAscent,
            info.open_type_metrics.win_ascent,
        ),
        (
            babelfont::MetricType::WinDescent,
            info.open_type_metrics.win_descent,
        ),
    ] {
        if let Some(value) = value {
            master.metrics.insert(
                key,
                i32::try_from(value).map_err(|_| "metric outside OpenType range")?,
            );
        }
    }
    Ok(())
}

/// Partition rule regions on OpenType's `F2Dot14` lattice.
/// `FeatureVariations` chooses the first matching record, so overlapping records
/// must contain all active rule lookups in document order.
#[expect(
    clippy::cast_possible_truncation,
    reason = "normalized coordinates are bounded to F2Dot14"
)]
pub(super) fn rules(
    structure: Option<&super::super::model::designspace::CanonicalCompilerStructure>,
    font: &mut babelfont::Font,
) -> Result<(), String> {
    use fontdrasil::coords::DesignCoord;
    use fontdrasil::types::GlyphName;
    use fontir::ir::{Condition, Rule, Substitution, VariableFeature};
    use std::collections::BTreeMap;
    let Some(structure) = structure else {
        return Ok(());
    };
    if structure.rules.is_empty() {
        return Ok(());
    }
    let domains: Vec<(i32, i32)> = structure
        .axes
        .iter()
        .map(|axis| {
            (
                if axis.design_minimum() < axis.design_default() {
                    -16384
                } else {
                    0
                },
                if axis.design_maximum() > axis.design_default() {
                    16384
                } else {
                    0
                },
            )
        })
        .collect();
    let mut cuts: Vec<std::collections::BTreeSet<i32>> = domains
        .iter()
        .map(|(lo, hi)| [*lo, hi + 1].into())
        .collect();
    let mut regions = Vec::new();
    for rule in &structure.rules {
        let mut sets = Vec::new();
        for set in &rule.condition_sets {
            let mut bounds = domains.clone();
            for condition in &set.conditions {
                let index = structure
                    .axes
                    .iter()
                    .position(|axis| axis.id() == condition.axis)
                    .ok_or("rule refers to an unknown axis")?;
                let axis = &structure.axes[index];
                let min = condition.minimum.unwrap_or_else(|| axis.design_minimum());
                let max = condition.maximum.unwrap_or_else(|| axis.design_maximum());
                if !min.is_finite() || !max.is_finite() || min > max {
                    return Err("invalid Designspace rule bounds".into());
                }
                let lo = (axis.coordinates.design_to_normalized(min) * 16384.0).round() as i32;
                let hi = (axis.coordinates.design_to_normalized(max) * 16384.0).round() as i32;
                bounds[index].0 = bounds[index].0.max(lo);
                bounds[index].1 = bounds[index].1.min(hi);
            }
            if bounds.iter().any(|(lo, hi)| lo > hi) {
                continue;
            }
            for (index, (lo, hi)) in bounds.iter().enumerate() {
                cuts[index].extend([*lo, hi + 1]);
            }
            sets.push(bounds);
        }
        regions.push(sets);
    }
    let mut cells = vec![Vec::<(i32, i32)>::new()];
    for axis_cuts in cuts {
        let values: Vec<_> = axis_cuts.into_iter().collect();
        let segments = values.len().saturating_sub(1);
        if cells.len().saturating_mul(segments) > 65536 {
            return Err("Designspace rules create more than 65536 distinct compile regions".into());
        }
        cells = cells
            .into_iter()
            .flat_map(|cell| {
                values.windows(2).map(move |pair| {
                    let mut next = cell.clone();
                    next.push((pair[0], pair[1] - 1));
                    next
                })
            })
            .collect();
    }
    // Preserve document order in overlapping regions by composing the active maps.
    // Typed IR references glyph names directly, including FEA keywords and leading digits.
    let mut grouped = BTreeMap::<BTreeMap<&str, &str>, Vec<fontir::ir::ConditionSet>>::new();
    for cell in cells {
        let mut substitutions = BTreeMap::new();
        for (rule, sets) in structure.rules.iter().zip(&regions) {
            if !sets.iter().any(|bounds| {
                bounds
                    .iter()
                    .zip(&cell)
                    .all(|((lo, hi), (point, _))| lo <= point && point <= hi)
            }) {
                continue;
            }
            let step: BTreeMap<_, _> = rule
                .substitutions
                .iter()
                .map(|sub| (sub.name.as_str(), sub.replacement.as_str()))
                .collect();
            compose_rule_substitutions(&mut substitutions, step);
        }
        substitutions.retain(|from, to| from != to);
        if substitutions.is_empty() {
            continue;
        }
        let conditions = structure
            .axes
            .iter()
            .zip(&cell)
            .map(|(axis, (lo, hi))| {
                let design = |value| {
                    DesignCoord::new(super::super::var_model::denormalize_value(
                        f64::from(value) / 16384.0,
                        axis.design_minimum(),
                        axis.design_default(),
                        axis.design_maximum(),
                    ))
                };
                Ok(Condition::new(
                    axis.coordinates
                        .tag
                        .parse()
                        .map_err(|_| "invalid rule axis tag")?,
                    Some(design(*lo)),
                    Some(design(*hi)),
                ))
            })
            .collect::<Result<_, String>>()?;
        grouped.entry(substitutions).or_default().push(conditions);
    }
    let feature = rule_feature(structure.rule_processing);
    let variations = VariableFeature {
        features: vec![feature],
        rules: grouped
            .into_iter()
            .map(|(map, conditions)| Rule {
                conditions,
                substitutions: map
                    .into_iter()
                    .map(|(from, to)| Substitution {
                        replace: GlyphName::new(from),
                        with: GlyphName::new(to),
                    })
                    .collect(),
            })
            .collect(),
    };
    font.format_specific.insert(
        super::source::VARIATIONS_KEY.into(),
        serde_json::to_value(variations).map_err(|error| error.to_string())?,
    );
    Ok(())
}

pub(super) fn static_rules(
    designspace: &crate::font::model::designspace::CanonicalDesignspace,
    normalized: &crate::font::var_model::Location,
    authored: Option<&crate::font::model::designspace::CanonicalLocation>,
    font: &mut babelfont::Font,
) -> Result<(), String> {
    use fontdrasil::types::GlyphName;
    use fontir::ir::{Rule, Substitution, VariableFeature};
    use std::collections::BTreeMap;

    let coordinates: BTreeMap<_, _> = designspace
        .axes()
        .iter()
        .map(|axis| {
            let value = authored.map_or_else(
                || {
                    crate::font::var_model::denormalize_value(
                        normalized
                            .get(&axis.coordinates.name)
                            .copied()
                            .unwrap_or_default(),
                        axis.design_minimum(),
                        axis.design_default(),
                        axis.design_maximum(),
                    )
                },
                |location| location.design(axis),
            );
            (axis.id(), value)
        })
        .collect();
    let mut substitutions = BTreeMap::new();
    for rule in designspace.rules() {
        let active = rule.condition_sets.iter().any(|set| {
            set.conditions.iter().all(|condition| {
                coordinates.get(&condition.axis).is_some_and(|value| {
                    condition.minimum.is_none_or(|min| *value >= min)
                        && condition.maximum.is_none_or(|max| *value <= max)
                })
            })
        });
        if !active {
            continue;
        }
        let mut step = BTreeMap::new();
        for sub in &rule.substitutions {
            step.entry(sub.name.as_str())
                .or_insert(sub.replacement.as_str());
        }
        compose_rule_substitutions(&mut substitutions, step);
    }
    substitutions.retain(|from, to| from != to);
    if substitutions.is_empty() {
        return Ok(());
    }
    let rules = VariableFeature {
        features: vec![rule_feature(designspace.rule_processing())],
        rules: vec![Rule {
            conditions: vec![std::iter::empty().collect()],
            substitutions: substitutions
                .into_iter()
                .map(|(from, to)| Substitution {
                    replace: GlyphName::new(from),
                    with: GlyphName::new(to),
                })
                .collect(),
        }],
    };
    font.format_specific.insert(
        super::source::STATIC_RULES_KEY.into(),
        serde_json::to_value(rules).map_err(|error| error.to_string())?,
    );
    Ok(())
}

fn rule_feature(processing: crate::font::model::designspace::RuleProcessing) -> babelfont::Tag {
    use crate::font::model::designspace::RuleProcessing;

    match processing {
        RuleProcessing::First => babelfont::Tag::new(b"rvrn"),
        RuleProcessing::Last => babelfont::Tag::new(b"rclt"),
    }
}

fn compose_rule_substitutions<'a>(
    substitutions: &mut std::collections::BTreeMap<&'a str, &'a str>,
    step: std::collections::BTreeMap<&'a str, &'a str>,
) {
    for current in substitutions.values_mut() {
        if let Some(next) = step.get(current) {
            *current = *next;
        }
    }
    for (from, to) in step {
        substitutions.entry(from).or_insert(to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_vendor_ids_are_unset_and_invalid_ids_are_reported() {
        let mut info = CanonicalFontInfo::default();
        let mut font = babelfont::Font::new();
        for blank in ["", " ", "    ", " \t "] {
            info.open_type.vendor_id = Some(blank.into());
            apply(&mut font, &info).unwrap();
            assert_eq!(font.custom_ot_values.os2_vendor_id, None);
        }
        info.open_type.vendor_id = Some("extra".into());
        assert!(
            apply(&mut font, &info)
                .unwrap_err()
                .contains("invalid vendor ID")
        );
    }

    #[test]
    fn exports_authored_ufo_opentype_fields() {
        use norad::fontinfo::{GaspBehavior, GaspRangeRecord, Os2FamilyClass, Os2Panose};
        use skrifa::{MetadataProvider as _, raw::TableProvider as _, string::StringId};

        let original = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/core/Core-Regular.ufo");
        let mut ufo = norad::Font::load(original).unwrap();
        let info = &mut ufo.font_info;
        info.open_type_name_preferred_family_name = Some("Typographic Family".into());
        info.open_type_name_preferred_subfamily_name = Some("Preferred Regular".into());
        info.postscript_is_fixed_pitch = Some(true);
        info.postscript_underline_position = Some(-83.0);
        info.postscript_underline_thickness = Some(44.0);
        info.open_type_head_lowest_rec_ppem = Some(13);
        info.open_type_os2_selection = Some(vec![7]);
        info.open_type_os2_vendor_id = Some("ULA".into());
        info.open_type_os2_family_class = Some(Os2FamilyClass {
            class_id: 8,
            subclass_id: 2,
        });
        let panose = Os2Panose {
            family_type: 2,
            serif_style: 11,
            weight: 5,
            proportion: 3,
            contrast: 2,
            stroke_variation: 2,
            arm_style: 3,
            letterform: 2,
            midline: 2,
            x_height: 4,
        };
        info.open_type_os2_panose = Some(panose);
        info.open_type_os2_unicode_ranges = Some(vec![0, 37, 100]);
        info.open_type_os2_code_page_ranges = Some(vec![9, 63]);
        info.open_type_gasp_range_records = Some(vec![
            GaspRangeRecord {
                range_max_ppem: 15,
                range_gasp_behavior: vec![GaspBehavior::DoGray],
            },
            GaspRangeRecord {
                range_max_ppem: 65_535,
                range_gasp_behavior: vec![GaspBehavior::SymmetricSmoothing, GaspBehavior::Gridfit],
            },
        ]);
        let canonical = CanonicalFontInfo::from_ufo(info).unwrap();
        let mut reconstructed = info.clone();
        crate::font::model::font_info::clear_canonical_font_info_fields(&mut reconstructed);
        canonical.write_to_ufo(&mut reconstructed).unwrap();
        assert_eq!(&reconstructed, &*info);

        let scratch = tempfile::tempdir().unwrap();
        let source = scratch.path().join("Font.ufo");
        ufo.save(&source).unwrap();
        let project = crate::font::project::Project::load(&source).unwrap();
        let compiled = crate::font::compiler::CompiledFont::export(
            project.babelfont_snapshot().unwrap(),
            crate::font::compiler::ExportCompileOptions::default(),
        )
        .unwrap();
        let font = skrifa::FontRef::new(&compiled.bytes).unwrap();
        let os2 = font.os2().unwrap();
        assert_ne!(os2.fs_selection().bits() & (1 << 7), 0);
        assert_eq!(&os2.ach_vend_id().to_be_bytes(), b"ULA ");
        let identifier = font
            .localized_strings(StringId::UNIQUE_ID)
            .english_or_first()
            .unwrap()
            .to_string();
        assert!(identifier.contains(";ULA;"), "{identifier}");
        assert_eq!(os2.s_family_class(), 0x0802);
        assert_eq!(os2.panose_10(), &[2, 11, 5, 3, 2, 2, 3, 2, 2, 4]);
        assert_eq!(os2.ul_unicode_range_1(), 1);
        assert_eq!(os2.ul_unicode_range_2(), 1 << 5);
        assert_eq!(os2.ul_unicode_range_3(), 0);
        assert_eq!(os2.ul_unicode_range_4(), 1 << 4);
        assert_eq!(os2.ul_code_page_range_1(), Some(1 << 9));
        assert_eq!(os2.ul_code_page_range_2(), Some(1 << 31));
        assert_eq!(font.head().unwrap().lowest_rec_ppem(), 13);
        let post = font.post().unwrap();
        assert_eq!(post.is_fixed_pitch(), 1);
        assert_eq!(post.underline_position().to_i16(), -83);
        assert_eq!(post.underline_thickness().to_i16(), 44);
        let gasp = font.gasp().unwrap();
        let ranges = gasp.gasp_ranges();
        assert_eq!(ranges.len(), 2);
        assert_eq!(ranges[0].range_max_ppem(), 15);
        assert_eq!(ranges[0].range_gasp_behavior().bits(), 2);
        assert_eq!(ranges[1].range_max_ppem(), 65_535);
        assert_eq!(ranges[1].range_gasp_behavior().bits(), 9);
        for (id, expected) in [
            (StringId::TYPOGRAPHIC_FAMILY_NAME, "Typographic Family"),
            (StringId::TYPOGRAPHIC_SUBFAMILY_NAME, "Preferred Regular"),
        ] {
            assert_eq!(
                font.localized_strings(id)
                    .english_or_first()
                    .unwrap()
                    .to_string(),
                expected
            );
        }
    }

    #[test]
    fn compiler_quantization_is_checked_and_does_not_change_exact_inputs() {
        let upm = 1000.6;
        let ascender = 812.75;
        let kern = -50.5;
        assert_eq!(units_per_em(upm).unwrap(), 1001);
        assert_eq!(metric("ascender", ascender).unwrap(), 813);
        assert_eq!(kerning(kern).unwrap(), -51);
        assert_eq!(upm, 1000.6);
        assert_eq!(ascender, 812.75);
        assert_eq!(kern, -50.5);

        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(units_per_em(invalid).is_err());
            assert!(metric("metric", invalid).is_err());
            assert!(kerning(invalid).is_err());
        }
        assert!(units_per_em(15.49).is_err());
        assert!(units_per_em(16384.5).is_err());
        assert!(metric("metric", f64::from(i32::MAX) + 1.0).is_err());
        assert!(kerning(f64::from(i16::MIN) - 1.0).is_err());
        assert!(kerning(f64::from(i16::MAX) + 1.0).is_err());
    }

    #[test]
    fn spacing_accents_with_alignment_anchors_keep_their_advance() {
        for accent in ['´', '˝', 'ˇ', '`', '¯'] {
            assert_eq!(
                glyph_category_from_values("accent", None, [accent], ["_top"]).unwrap(),
                babelfont::GlyphCategory::Base
            );
        }
        assert_eq!(
            glyph_category_from_values(
                "accent",
                Some(&OpenTypeGlyphCategory::Mark),
                ['´'],
                ["_top"]
            )
            .unwrap(),
            babelfont::GlyphCategory::Mark
        );
    }

    #[test]
    fn compiler_category_accepts_canonical_values_and_rejects_unknown_explicit_data() {
        use super::super::super::model::glyph_metadata::OpenTypeGlyphCategory;

        assert_eq!(
            glyph_category_from_values("acutecomb", None, ['\u{301}'], std::iter::empty()).unwrap(),
            babelfont::GlyphCategory::Mark
        );
        assert_eq!(
            glyph_category_from_values("f_f", None, [], ["top_1", "top_2"]).unwrap(),
            babelfont::GlyphCategory::Ligature
        );
        assert!(
            glyph_category_from_values(
                "future",
                Some(&OpenTypeGlyphCategory::Other("future-category".into())),
                [],
                std::iter::empty()
            )
            .is_err()
        );
        for category in [
            OpenTypeGlyphCategory::Unassigned,
            OpenTypeGlyphCategory::Component,
        ] {
            assert_eq!(
                glyph_category_from_values("part", Some(&category), [], []).unwrap(),
                babelfont::GlyphCategory::Custom(category.as_source().to_owned())
            );
        }
        // Explicit classes override inference; mark evidence overrides ligature anchors.
        for (explicit, codepoints, anchors, expected) in [
            (
                Some(OpenTypeGlyphCategory::Base),
                vec!['\u{301}'],
                vec!["_top"],
                babelfont::GlyphCategory::Base,
            ),
            (
                None,
                vec![],
                vec!["top_1", "_top"],
                babelfont::GlyphCategory::Mark,
            ),
            (
                None,
                vec![],
                vec!["_top", "top_1"],
                babelfont::GlyphCategory::Mark,
            ),
            (
                None,
                vec!['\u{301}'],
                vec!["top_1"],
                babelfont::GlyphCategory::Mark,
            ),
            (
                None,
                vec!['A'],
                vec!["top_0", "top_x"],
                babelfont::GlyphCategory::Base,
            ),
        ] {
            assert_eq!(
                glyph_category_from_values("test", explicit.as_ref(), codepoints, anchors).unwrap(),
                expected
            );
        }
    }
}
