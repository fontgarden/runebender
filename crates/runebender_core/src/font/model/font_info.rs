// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exact font-info values used by the editor and compiler.
//!
//! This is the canonical subset of UFO `fontinfo.plist` that Runebender currently reads live.
//! Fields outside this subset remain in the UFO preservation template until they gain a typed
//! owner.

use std::fmt;

/// One font-wide or glyph-local UFO guideline, independent of Norad types.
#[derive(Clone, Debug, PartialEq)]
pub struct CanonicalGuideline {
    /// Origin x-coordinate in font units (`None` for purely horizontal guidelines).
    pub x: Option<f64>,
    /// Origin y-coordinate in font units (`None` for purely vertical guidelines).
    pub y: Option<f64>,
    /// Counter-clockwise angle in degrees from horizontal (0 = horizontal, 90 = vertical).
    pub angle: f64,
    /// Optional guideline label.
    pub name: Option<String>,
    /// `true` for font-wide (master) guidelines; `false` for glyph-local guidelines.
    pub is_global: bool,
}

impl CanonicalGuideline {
    /// Convert a Norad UFO guideline at the format boundary.
    pub(in crate::font) fn from_norad(guideline: &norad::Guideline, is_global: bool) -> Self {
        let (x, y, angle) = match guideline.line {
            norad::Line::Horizontal(y) => (None, Some(y), 0.0),
            norad::Line::Vertical(x) => (Some(x), None, 90.0),
            norad::Line::Angle { x, y, degrees } => (Some(x), Some(y), degrees),
        };
        Self {
            x,
            y,
            angle,
            name: guideline.name.as_ref().map(|name| name.as_str().to_owned()),
            is_global,
        }
    }

    /// Convert a canonical guideline back to a Norad UFO guideline at the format boundary.
    pub(in crate::font) fn to_norad(&self) -> Option<norad::Guideline> {
        if self.x.is_some_and(|v| !v.is_finite())
            || self.y.is_some_and(|v| !v.is_finite())
            || !self.angle.is_finite()
        {
            return None;
        }
        let line = match (self.x, self.y) {
            (None, Some(y)) => norad::Line::Horizontal(y),
            (Some(x), None) => norad::Line::Vertical(x),
            (Some(x), Some(y)) => norad::Line::Angle {
                x,
                y,
                degrees: self.angle.rem_euclid(360.0),
            },
            (None, None) => return None,
        };
        let name = match self.name.as_deref() {
            Some(text) if !text.is_empty() => Some(norad::Name::new(text).ok()?),
            Some(_) | None => None,
        };
        Some(norad::Guideline::new(line, name, None, None))
    }

    /// Update a Norad UFO guideline's geometry in place, returning whether it changed.
    pub(in crate::font) fn update_norad_line(
        guideline: &mut norad::Guideline,
        x: Option<f64>,
        y: Option<f64>,
        angle: Option<f64>,
    ) -> bool {
        if x.is_some_and(|v| !v.is_finite())
            || y.is_some_and(|v| !v.is_finite())
            || angle.is_some_and(|v| !v.is_finite())
        {
            return false;
        }
        let next_line = match guideline.line {
            norad::Line::Horizontal(old_y) => {
                let new_y = y.unwrap_or(old_y);
                let new_angle = angle.map(|deg| deg.rem_euclid(360.0));
                if x.is_none() && new_angle.is_none_or(|deg| deg == 0.0) {
                    norad::Line::Horizontal(new_y)
                } else {
                    norad::Line::Angle {
                        x: x.unwrap_or(0.0),
                        y: new_y,
                        degrees: new_angle.unwrap_or(0.0),
                    }
                }
            }
            norad::Line::Vertical(old_x) => {
                let new_x = x.unwrap_or(old_x);
                let new_angle = angle.map(|deg| deg.rem_euclid(360.0));
                if y.is_none() && new_angle.is_none_or(|deg| deg == 90.0) {
                    norad::Line::Vertical(new_x)
                } else {
                    norad::Line::Angle {
                        x: new_x,
                        y: y.unwrap_or(0.0),
                        degrees: new_angle.unwrap_or(90.0),
                    }
                }
            }
            norad::Line::Angle {
                x: old_x,
                y: old_y,
                degrees: old_degrees,
            } => norad::Line::Angle {
                x: x.unwrap_or(old_x),
                y: y.unwrap_or(old_y),
                degrees: angle.map_or(old_degrees, |deg| deg.rem_euclid(360.0)),
            },
        };
        if guideline.line == next_line {
            return false;
        }
        guideline.line = next_line;
        true
    }
}

/// Human-readable and OpenType name strings used by the current compiler.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CanonicalFontNames {
    /// UFO family name.
    pub family_name: Option<String>,
    /// UFO style name.
    pub style_name: Option<String>,
    /// Copyright statement.
    pub copyright: Option<String>,
    /// Trademark statement.
    pub trademark: Option<String>,
    /// Designer name.
    pub designer: Option<String>,
    /// Designer URL.
    pub designer_url: Option<String>,
    /// Manufacturer name.
    pub manufacturer: Option<String>,
    /// Manufacturer URL.
    pub manufacturer_url: Option<String>,
    /// OpenType description.
    pub description: Option<String>,
    /// License text.
    pub license: Option<String>,
    /// License URL.
    pub license_url: Option<String>,
    /// OpenType version string.
    pub version: Option<String>,
    /// OpenType unique identifier.
    pub unique_id: Option<String>,
    /// OpenType sample text.
    pub sample_text: Option<String>,
    /// PostScript full name.
    pub full_name: Option<String>,
    /// PostScript font name.
    pub postscript_name: Option<String>,
    /// Preferred typographic family name.
    pub typographic_family: Option<String>,
    /// Preferred typographic subfamily name.
    pub typographic_subfamily: Option<String>,
    /// WWS family name.
    pub wws_family_name: Option<String>,
    /// WWS subfamily name.
    pub wws_subfamily_name: Option<String>,
}

/// Exact source metrics used directly by the editor and compiler.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanonicalFontMetrics {
    /// Units per em, absent when the UFO relies on the editor default.
    pub units_per_em: Option<f64>,
    /// General ascender.
    pub ascender: Option<f64>,
    /// General descender.
    pub descender: Option<f64>,
    /// x-height.
    pub x_height: Option<f64>,
    /// Cap height.
    pub cap_height: Option<f64>,
    /// Italic angle in counter-clockwise degrees.
    pub italic_angle: Option<f64>,
    /// PostScript underline position in font units.
    pub underline_position: Option<f64>,
    /// PostScript underline thickness in font units.
    pub underline_thickness: Option<f64>,
    /// PostScript alignment zones (`postscriptBlueValues`), stored as `[bottom, top]` pairs.
    pub postscript_blue_values: Option<Vec<f64>>,
    /// PostScript secondary alignment zones (`postscriptOtherBlues`), stored as `[bottom, top]` pairs.
    pub postscript_other_blues: Option<Vec<f64>>,
    /// PostScript horizontal stem widths (`postscriptStemSnapH`).
    pub postscript_stem_snap_h: Option<Vec<f64>>,
    /// PostScript vertical stem widths (`postscriptStemSnapV`).
    pub postscript_stem_snap_v: Option<Vec<f64>>,
}

impl CanonicalFontMetrics {
    /// Alignment zones from `postscriptBlueValues` and `postscriptOtherBlues` as `(min_y, max_y)` pairs.
    pub fn alignment_zone_pairs(&self) -> Vec<(f64, f64)> {
        let mut zones = Vec::new();
        for list in [&self.postscript_blue_values, &self.postscript_other_blues]
            .into_iter()
            .flatten()
        {
            for &[a, b] in list.as_chunks::<2>().0 {
                let lo = a.min(b);
                let hi = a.max(b);
                if lo.is_finite() && hi.is_finite() && hi > lo {
                    zones.push((lo, hi));
                }
            }
        }
        zones
    }

    /// Resolve the current editor defaults without changing the stored optional values.
    pub fn resolved(&self) -> ResolvedFontMetrics {
        let units_per_em = self.units_per_em.unwrap_or(1000.0);
        ResolvedFontMetrics {
            units_per_em,
            ascender: self.ascender.unwrap_or(units_per_em * 0.8),
            descender: self.descender.unwrap_or(-units_per_em * 0.2),
            x_height: self.x_height.unwrap_or(units_per_em * 0.5),
            cap_height: self.cap_height.unwrap_or(units_per_em * 0.7),
        }
    }
}

/// Fully resolved metrics used for editor layout and previews.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedFontMetrics {
    /// Effective units per em.
    pub units_per_em: f64,
    /// Effective ascender.
    pub ascender: f64,
    /// Effective descender.
    pub descender: f64,
    /// Effective x-height.
    pub x_height: f64,
    /// Effective cap height.
    pub cap_height: f64,
}

/// OpenType OS/2 width class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum OpenTypeWidthClass {
    /// Ultra-condensed.
    UltraCondensed = 1,
    /// Extra-condensed.
    ExtraCondensed = 2,
    /// Condensed.
    Condensed = 3,
    /// Semi-condensed.
    SemiCondensed = 4,
    /// Medium or normal.
    Normal = 5,
    /// Semi-expanded.
    SemiExpanded = 6,
    /// Expanded.
    Expanded = 7,
    /// Extra-expanded.
    ExtraExpanded = 8,
    /// Ultra-expanded.
    UltraExpanded = 9,
}

/// Exact integer metrics supplied to OpenType compiler tables.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CanonicalOpenTypeMetrics {
    /// hhea ascender.
    pub hhea_ascender: Option<i32>,
    /// hhea descender.
    pub hhea_descender: Option<i32>,
    /// hhea line gap.
    pub hhea_line_gap: Option<i32>,
    /// hhea caret slope rise.
    pub hhea_caret_slope_rise: Option<i32>,
    /// hhea caret slope run.
    pub hhea_caret_slope_run: Option<i32>,
    /// hhea caret offset.
    pub hhea_caret_offset: Option<i32>,
    /// vhea vertical typographic ascender.
    pub vhea_ascender: Option<i32>,
    /// vhea vertical typographic descender.
    pub vhea_descender: Option<i32>,
    /// vhea vertical typographic line gap.
    pub vhea_line_gap: Option<i32>,
    /// OS/2 typo ascender.
    pub typo_ascender: Option<i32>,
    /// OS/2 typo descender.
    pub typo_descender: Option<i32>,
    /// OS/2 typo line gap.
    pub typo_line_gap: Option<i32>,
    /// OS/2 subscript horizontal size.
    pub subscript_x_size: Option<i32>,
    /// OS/2 subscript vertical size.
    pub subscript_y_size: Option<i32>,
    /// OS/2 subscript horizontal offset.
    pub subscript_x_offset: Option<i32>,
    /// OS/2 subscript vertical offset.
    pub subscript_y_offset: Option<i32>,
    /// OS/2 superscript horizontal size.
    pub superscript_x_size: Option<i32>,
    /// OS/2 superscript vertical size.
    pub superscript_y_size: Option<i32>,
    /// OS/2 superscript horizontal offset.
    pub superscript_x_offset: Option<i32>,
    /// OS/2 superscript vertical offset.
    pub superscript_y_offset: Option<i32>,
    /// OS/2 strikeout size.
    pub strikeout_size: Option<i32>,
    /// OS/2 strikeout position.
    pub strikeout_position: Option<i32>,
    /// OS/2 Windows ascent.
    pub win_ascent: Option<u32>,
    /// OS/2 Windows descent.
    pub win_descent: Option<u32>,
}

/// A source gasp range with its behavior bits in the authored order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalGaspRange {
    /// Inclusive upper limit, in pixels per em.
    pub max_ppem: u32,
    behavior: Vec<GaspBehavior>,
}

impl CanonicalGaspRange {
    /// Behavior bit numbers in source order.
    pub fn behavior_bits(&self) -> impl Iterator<Item = u8> + '_ {
        self.behavior.iter().map(|behavior| *behavior as u8)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum GaspBehavior {
    Gridfit = 0,
    DoGray = 1,
    SymmetricGridfit = 2,
    SymmetricSmoothing = 3,
}

impl From<norad::fontinfo::GaspBehavior> for GaspBehavior {
    fn from(behavior: norad::fontinfo::GaspBehavior) -> Self {
        use norad::fontinfo::GaspBehavior as UfoBehavior;
        match behavior {
            UfoBehavior::Gridfit => Self::Gridfit,
            UfoBehavior::DoGray => Self::DoGray,
            UfoBehavior::SymmetricGridfit => Self::SymmetricGridfit,
            UfoBehavior::SymmetricSmoothing => Self::SymmetricSmoothing,
        }
    }
}

impl From<GaspBehavior> for norad::fontinfo::GaspBehavior {
    fn from(behavior: GaspBehavior) -> Self {
        match behavior {
            GaspBehavior::Gridfit => Self::Gridfit,
            GaspBehavior::DoGray => Self::DoGray,
            GaspBehavior::SymmetricGridfit => Self::SymmetricGridfit,
            GaspBehavior::SymmetricSmoothing => Self::SymmetricSmoothing,
        }
    }
}

/// Exact non-metric OpenType values read by the current compiler.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CanonicalOpenTypeInfo {
    /// head table flag bit numbers in source order.
    pub head_flags: Option<Vec<u8>>,
    /// OS/2 embedding flag bit numbers in source order.
    pub fs_type: Option<Vec<u8>>,
    /// OS/2 selection flag bit numbers in source order.
    pub fs_selection: Option<Vec<u8>>,
    /// OS/2 weight class.
    pub weight_class: Option<u32>,
    /// OS/2 width class.
    pub width_class: Option<OpenTypeWidthClass>,
    /// Whether the post table identifies a fixed-pitch font.
    pub is_fixed_pitch: Option<bool>,
    /// Four-byte OS/2 vendor identifier.
    pub vendor_id: Option<String>,
    /// Minimum recommended pixels per em for the head table.
    pub lowest_rec_ppem: Option<u32>,
    /// OS/2 family class and subclass in byte order.
    pub family_class: Option<[u8; 2]>,
    /// OS/2 PANOSE classification in source order.
    pub panose: Option<[u32; 10]>,
    /// Unicode range bit indices in source order.
    pub unicode_ranges: Option<Vec<u8>>,
    /// Code-page range bit indices in source order.
    pub code_page_ranges: Option<Vec<u8>>,
    /// OpenType rasterization preferences by pixel size.
    pub gasp_ranges: Option<Vec<CanonicalGaspRange>>,
}

/// Canonical per-source font information used by current Runebender behavior.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanonicalFontInfo {
    /// Names supplied to the editor and compiler.
    pub names: CanonicalFontNames,
    /// Exact general metrics.
    pub metrics: CanonicalFontMetrics,
    /// Exact OpenType table metrics.
    pub open_type_metrics: CanonicalOpenTypeMetrics,
    /// Exact non-metric OpenType values.
    pub open_type: CanonicalOpenTypeInfo,
    /// Exact UFO `openTypeHeadCreated` value, absent when the source has no creation date.
    pub open_type_head_created: Option<String>,
    /// Arbitrary source note, preserving absent versus empty.
    pub note: Option<String>,
    /// Major version number.
    pub version_major: Option<i32>,
    /// Minor version number.
    pub version_minor: Option<u32>,
}

/// A rejected canonical font-info boundary value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CanonicalFontInfoError {
    /// A floating-point field was NaN or infinite.
    NonFinite(&'static str),
    /// Units per em was negative.
    NegativeUnitsPerEm,
}

impl fmt::Display for CanonicalFontInfoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFinite(field) => write!(formatter, "{field} must be finite"),
            Self::NegativeUnitsPerEm => formatter.write_str("units per em must not be negative"),
        }
    }
}

impl std::error::Error for CanonicalFontInfoError {}

impl CanonicalFontInfo {
    /// Validate editable numeric values without constructing a UFO projection.
    pub fn validate(&self) -> Result<(), CanonicalFontInfoError> {
        validate_metrics(&self.metrics)
    }

    /// Decode the exact live subset from a UFO boundary value.
    pub fn from_ufo(info: &norad::FontInfo) -> Result<Self, CanonicalFontInfoError> {
        let metrics = CanonicalFontMetrics {
            units_per_em: info.units_per_em.map(|value| value.as_f64()),
            ascender: info.ascender,
            descender: info.descender,
            x_height: info.x_height,
            cap_height: info.cap_height,
            italic_angle: info.italic_angle,
            underline_position: info.postscript_underline_position,
            underline_thickness: info.postscript_underline_thickness,
            postscript_blue_values: info.postscript_blue_values.clone(),
            postscript_other_blues: info.postscript_other_blues.clone(),
            postscript_stem_snap_h: info.postscript_stem_snap_h.clone(),
            postscript_stem_snap_v: info.postscript_stem_snap_v.clone(),
        };
        validate_metrics(&metrics)?;
        Ok(Self {
            names: CanonicalFontNames {
                family_name: info.family_name.clone(),
                style_name: info.style_name.clone(),
                copyright: info.copyright.clone(),
                trademark: info.trademark.clone(),
                designer: info.open_type_name_designer.clone(),
                designer_url: info.open_type_name_designer_url.clone(),
                manufacturer: info.open_type_name_manufacturer.clone(),
                manufacturer_url: info.open_type_name_manufacturer_url.clone(),
                description: info.open_type_name_description.clone(),
                license: info.open_type_name_license.clone(),
                license_url: info.open_type_name_license_url.clone(),
                version: info.open_type_name_version.clone(),
                unique_id: info.open_type_name_unique_id.clone(),
                sample_text: info.open_type_name_sample_text.clone(),
                full_name: info.postscript_full_name.clone(),
                postscript_name: info.postscript_font_name.clone(),
                typographic_family: info.open_type_name_preferred_family_name.clone(),
                typographic_subfamily: info.open_type_name_preferred_subfamily_name.clone(),
                wws_family_name: info.open_type_name_wws_family_name.clone(),
                wws_subfamily_name: info.open_type_name_wws_subfamily_name.clone(),
            },
            metrics,
            open_type_metrics: CanonicalOpenTypeMetrics {
                hhea_ascender: info.open_type_hhea_ascender,
                hhea_descender: info.open_type_hhea_descender,
                hhea_line_gap: info.open_type_hhea_line_gap,
                hhea_caret_slope_rise: info.open_type_hhea_caret_slope_rise,
                hhea_caret_slope_run: info.open_type_hhea_caret_slope_run,
                hhea_caret_offset: info.open_type_hhea_caret_offset,
                vhea_ascender: info.open_type_vhea_vert_typo_ascender,
                vhea_descender: info.open_type_vhea_vert_typo_descender,
                vhea_line_gap: info.open_type_vhea_vert_typo_line_gap,
                typo_ascender: info.open_type_os2_typo_ascender,
                typo_descender: info.open_type_os2_typo_descender,
                typo_line_gap: info.open_type_os2_typo_line_gap,
                subscript_x_size: info.open_type_os2_subscript_x_size,
                subscript_y_size: info.open_type_os2_subscript_y_size,
                subscript_x_offset: info.open_type_os2_subscript_x_offset,
                subscript_y_offset: info.open_type_os2_subscript_y_offset,
                superscript_x_size: info.open_type_os2_superscript_x_size,
                superscript_y_size: info.open_type_os2_superscript_y_size,
                superscript_x_offset: info.open_type_os2_superscript_x_offset,
                superscript_y_offset: info.open_type_os2_superscript_y_offset,
                strikeout_size: info.open_type_os2_strikeout_size,
                strikeout_position: info.open_type_os2_strikeout_position,
                win_ascent: info.open_type_os2_win_ascent,
                win_descent: info.open_type_os2_win_descent,
            },
            open_type: CanonicalOpenTypeInfo {
                head_flags: info.open_type_head_flags.clone(),
                fs_type: info.open_type_os2_type.clone(),
                fs_selection: info.open_type_os2_selection.clone(),
                weight_class: info.open_type_os2_weight_class,
                width_class: info.open_type_os2_width_class.map(width_class_from_ufo),
                is_fixed_pitch: info.postscript_is_fixed_pitch,
                vendor_id: info.open_type_os2_vendor_id.clone(),
                lowest_rec_ppem: info.open_type_head_lowest_rec_ppem,
                family_class: info
                    .open_type_os2_family_class
                    .map(|class| [class.class_id, class.subclass_id]),
                panose: info.open_type_os2_panose.map(|panose| {
                    [
                        panose.family_type,
                        panose.serif_style,
                        panose.weight,
                        panose.proportion,
                        panose.contrast,
                        panose.stroke_variation,
                        panose.arm_style,
                        panose.letterform,
                        panose.midline,
                        panose.x_height,
                    ]
                }),
                unicode_ranges: info.open_type_os2_unicode_ranges.clone(),
                code_page_ranges: info.open_type_os2_code_page_ranges.clone(),
                gasp_ranges: info.open_type_gasp_range_records.as_ref().map(|ranges| {
                    ranges
                        .iter()
                        .map(|range| CanonicalGaspRange {
                            max_ppem: range.range_max_ppem,
                            behavior: range
                                .range_gasp_behavior
                                .iter()
                                .copied()
                                .map(Into::into)
                                .collect(),
                        })
                        .collect()
                }),
            },
            open_type_head_created: info.open_type_head_created.clone(),
            note: info.note.clone(),
            version_major: info.version_major,
            version_minor: info.version_minor,
        })
    }

    /// Encode this subset into a UFO boundary value atomically.
    ///
    /// Fields outside the canonical subset remain byte-for-byte equivalent values in `info`.
    pub fn write_to_ufo(&self, info: &mut norad::FontInfo) -> Result<bool, CanonicalFontInfoError> {
        self.validate()?;
        let mut output = info.clone();
        output.family_name.clone_from(&self.names.family_name);
        output.style_name.clone_from(&self.names.style_name);
        output.copyright.clone_from(&self.names.copyright);
        output.trademark.clone_from(&self.names.trademark);
        output
            .open_type_name_designer
            .clone_from(&self.names.designer);
        output
            .open_type_name_designer_url
            .clone_from(&self.names.designer_url);
        output
            .open_type_name_manufacturer
            .clone_from(&self.names.manufacturer);
        output
            .open_type_name_manufacturer_url
            .clone_from(&self.names.manufacturer_url);
        output
            .open_type_name_description
            .clone_from(&self.names.description);
        output
            .open_type_name_license
            .clone_from(&self.names.license);
        output
            .open_type_name_license_url
            .clone_from(&self.names.license_url);
        output
            .open_type_name_version
            .clone_from(&self.names.version);
        output
            .open_type_name_unique_id
            .clone_from(&self.names.unique_id);
        output
            .open_type_name_sample_text
            .clone_from(&self.names.sample_text);
        output
            .postscript_full_name
            .clone_from(&self.names.full_name);
        output
            .postscript_font_name
            .clone_from(&self.names.postscript_name);
        output
            .open_type_name_preferred_family_name
            .clone_from(&self.names.typographic_family);
        output
            .open_type_name_preferred_subfamily_name
            .clone_from(&self.names.typographic_subfamily);
        output
            .open_type_name_wws_family_name
            .clone_from(&self.names.wws_family_name);
        output
            .open_type_name_wws_subfamily_name
            .clone_from(&self.names.wws_subfamily_name);

        output.units_per_em = self
            .metrics
            .units_per_em
            .map(norad::fontinfo::NonNegativeIntegerOrFloat::try_from)
            .transpose()
            .map_err(|_| CanonicalFontInfoError::NegativeUnitsPerEm)?;
        output.ascender = self.metrics.ascender;
        output.descender = self.metrics.descender;
        output.x_height = self.metrics.x_height;
        output.cap_height = self.metrics.cap_height;
        output.italic_angle = self.metrics.italic_angle;
        output.postscript_underline_position = self.metrics.underline_position;
        output.postscript_underline_thickness = self.metrics.underline_thickness;
        output
            .postscript_blue_values
            .clone_from(&self.metrics.postscript_blue_values);
        output
            .postscript_other_blues
            .clone_from(&self.metrics.postscript_other_blues);
        output
            .postscript_stem_snap_h
            .clone_from(&self.metrics.postscript_stem_snap_h);
        output
            .postscript_stem_snap_v
            .clone_from(&self.metrics.postscript_stem_snap_v);

        let metrics = &self.open_type_metrics;
        output.open_type_hhea_ascender = metrics.hhea_ascender;
        output.open_type_hhea_descender = metrics.hhea_descender;
        output.open_type_hhea_line_gap = metrics.hhea_line_gap;
        output.open_type_hhea_caret_slope_rise = metrics.hhea_caret_slope_rise;
        output.open_type_hhea_caret_slope_run = metrics.hhea_caret_slope_run;
        output.open_type_hhea_caret_offset = metrics.hhea_caret_offset;
        output.open_type_vhea_vert_typo_ascender = metrics.vhea_ascender;
        output.open_type_vhea_vert_typo_descender = metrics.vhea_descender;
        output.open_type_vhea_vert_typo_line_gap = metrics.vhea_line_gap;
        output.open_type_os2_typo_ascender = metrics.typo_ascender;
        output.open_type_os2_typo_descender = metrics.typo_descender;
        output.open_type_os2_typo_line_gap = metrics.typo_line_gap;
        output.open_type_os2_subscript_x_size = metrics.subscript_x_size;
        output.open_type_os2_subscript_y_size = metrics.subscript_y_size;
        output.open_type_os2_subscript_x_offset = metrics.subscript_x_offset;
        output.open_type_os2_subscript_y_offset = metrics.subscript_y_offset;
        output.open_type_os2_superscript_x_size = metrics.superscript_x_size;
        output.open_type_os2_superscript_y_size = metrics.superscript_y_size;
        output.open_type_os2_superscript_x_offset = metrics.superscript_x_offset;
        output.open_type_os2_superscript_y_offset = metrics.superscript_y_offset;
        output.open_type_os2_strikeout_size = metrics.strikeout_size;
        output.open_type_os2_strikeout_position = metrics.strikeout_position;
        output.open_type_os2_win_ascent = metrics.win_ascent;
        output.open_type_os2_win_descent = metrics.win_descent;

        output
            .open_type_head_flags
            .clone_from(&self.open_type.head_flags);
        output
            .open_type_os2_type
            .clone_from(&self.open_type.fs_type);
        output
            .open_type_os2_selection
            .clone_from(&self.open_type.fs_selection);
        output.open_type_head_lowest_rec_ppem = self.open_type.lowest_rec_ppem;
        output.open_type_os2_family_class =
            self.open_type.family_class.map(|[class_id, subclass_id]| {
                norad::fontinfo::Os2FamilyClass {
                    class_id,
                    subclass_id,
                }
            });
        output.open_type_os2_panose = self.open_type.panose.map(
            |[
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
            ]| norad::fontinfo::Os2Panose {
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
            },
        );
        output
            .open_type_os2_unicode_ranges
            .clone_from(&self.open_type.unicode_ranges);
        output
            .open_type_os2_code_page_ranges
            .clone_from(&self.open_type.code_page_ranges);
        output.open_type_gasp_range_records = self.open_type.gasp_ranges.as_ref().map(|ranges| {
            ranges
                .iter()
                .map(|range| norad::fontinfo::GaspRangeRecord {
                    range_max_ppem: range.max_ppem,
                    range_gasp_behavior: range.behavior.iter().copied().map(Into::into).collect(),
                })
                .collect()
        });

        output.postscript_is_fixed_pitch = self.open_type.is_fixed_pitch;
        output.open_type_os2_weight_class = self.open_type.weight_class;
        output.open_type_os2_width_class = self.open_type.width_class.map(width_class_to_ufo);
        output
            .open_type_os2_vendor_id
            .clone_from(&self.open_type.vendor_id);
        output
            .open_type_head_created
            .clone_from(&self.open_type_head_created);
        output.note.clone_from(&self.note);
        output.version_major = self.version_major;
        output.version_minor = self.version_minor;

        if *info == output {
            return Ok(false);
        }
        *info = output;
        Ok(true)
    }
}

/// Remove only canonically owned fields from a UFO preservation template.
pub fn clear_canonical_font_info_fields(info: &mut norad::FontInfo) -> bool {
    CanonicalFontInfo::default()
        .write_to_ufo(info)
        .expect("empty canonical font info is valid")
}

fn validate_metrics(metrics: &CanonicalFontMetrics) -> Result<(), CanonicalFontInfoError> {
    for (name, value) in [
        ("units per em", metrics.units_per_em),
        ("ascender", metrics.ascender),
        ("descender", metrics.descender),
        ("x-height", metrics.x_height),
        ("cap height", metrics.cap_height),
        ("italic angle", metrics.italic_angle),
        ("underline position", metrics.underline_position),
        ("underline thickness", metrics.underline_thickness),
    ] {
        if value.is_some_and(|value| !value.is_finite()) {
            return Err(CanonicalFontInfoError::NonFinite(name));
        }
    }
    if metrics.units_per_em.is_some_and(|value| value < 0.0) {
        return Err(CanonicalFontInfoError::NegativeUnitsPerEm);
    }
    Ok(())
}

fn width_class_from_ufo(value: norad::fontinfo::Os2WidthClass) -> OpenTypeWidthClass {
    use norad::fontinfo::Os2WidthClass as Ufo;
    match value {
        Ufo::UltraCondensed => OpenTypeWidthClass::UltraCondensed,
        Ufo::ExtraCondensed => OpenTypeWidthClass::ExtraCondensed,
        Ufo::Condensed => OpenTypeWidthClass::Condensed,
        Ufo::SemiCondensed => OpenTypeWidthClass::SemiCondensed,
        Ufo::Normal => OpenTypeWidthClass::Normal,
        Ufo::SemiExpanded => OpenTypeWidthClass::SemiExpanded,
        Ufo::Expanded => OpenTypeWidthClass::Expanded,
        Ufo::ExtraExpanded => OpenTypeWidthClass::ExtraExpanded,
        Ufo::UltraExpanded => OpenTypeWidthClass::UltraExpanded,
    }
}

fn width_class_to_ufo(value: OpenTypeWidthClass) -> norad::fontinfo::Os2WidthClass {
    use norad::fontinfo::Os2WidthClass as Ufo;
    match value {
        OpenTypeWidthClass::UltraCondensed => Ufo::UltraCondensed,
        OpenTypeWidthClass::ExtraCondensed => Ufo::ExtraCondensed,
        OpenTypeWidthClass::Condensed => Ufo::Condensed,
        OpenTypeWidthClass::SemiCondensed => Ufo::SemiCondensed,
        OpenTypeWidthClass::Normal => Ufo::Normal,
        OpenTypeWidthClass::SemiExpanded => Ufo::SemiExpanded,
        OpenTypeWidthClass::Expanded => Ufo::Expanded,
        OpenTypeWidthClass::ExtraExpanded => Ufo::ExtraExpanded,
        OpenTypeWidthClass::UltraExpanded => Ufo::UltraExpanded,
    }
}

#[cfg(test)]
mod vertical_tests {
    use super::*;

    #[test]
    fn authored_vertical_header_values_round_trip() {
        let original = norad::FontInfo {
            open_type_vhea_vert_typo_ascender: Some(575),
            open_type_vhea_vert_typo_descender: Some(-425),
            open_type_vhea_vert_typo_line_gap: Some(90),
            ..norad::FontInfo::default()
        };
        let model = CanonicalFontInfo::from_ufo(&original).unwrap();
        assert_eq!(model.open_type_metrics.vhea_ascender, Some(575));
        assert_eq!(model.open_type_metrics.vhea_descender, Some(-425));
        assert_eq!(model.open_type_metrics.vhea_line_gap, Some(90));

        let mut written = norad::FontInfo::default();
        assert!(model.write_to_ufo(&mut written).unwrap());
        assert_eq!(written.open_type_vhea_vert_typo_ascender, Some(575));
        assert_eq!(written.open_type_vhea_vert_typo_descender, Some(-425));
        assert_eq!(written.open_type_vhea_vert_typo_line_gap, Some(90));
    }
}
