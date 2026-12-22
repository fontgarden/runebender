// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Lossless UFO codecs and resolution for non-destructive live contour strokes.
//!
//! Each glyph layer may attach live stroke parameters to individual open or closed contours via
//! `com.runebender.contourStrokes` in its glyph `lib`.
//! A font or source may define shared defaults in `com.runebender.defaultStroke` so stroked
//! contours can inherit weight, caps, and joins without duplicating values on every path.

use crate::outline::effects::{StrokeCap, StrokeJoin, StrokeStyle};

/// UFO glyph-lib key storing per-contour live stroke parameters on a layer.
pub const CONTOUR_STROKES_KEY: &str = "com.runebender.contourStrokes";

/// UFO font/source or `DesignSpace` `lib` key storing the style's default live stroke.
pub const DEFAULT_STROKE_KEY: &str = "com.runebender.defaultStroke";

/// Style-level default stroke parameters inherited by contours with `inherit = true`.
#[derive(Clone, Debug, PartialEq)]
pub struct DefaultStrokeSpec {
    /// Primary nib width in font units.
    pub width: f64,
    /// Perpendicular nib height in font units; defaults to `width` when omitted.
    pub height: Option<f64>,
    /// Counter-clockwise nib angle in degrees.
    pub angle: f64,
    /// Offset position relative to the centerline (`-1.0` inside/left, `0.0` center, `+1.0` outside/right).
    pub position: f64,
    /// Terminal cap at the start of an open contour.
    pub start_cap: StrokeCap,
    /// Terminal cap at the end of an open contour.
    pub end_cap: StrokeCap,
    /// Corner join style between adjacent segments.
    pub join: StrokeJoin,
    /// Miter limit ratio when `join == StrokeJoin::Miter`.
    pub miter_limit: f64,
    /// Union overlapping stroke geometry when expanding.
    pub remove_overlap: bool,
}

impl Default for DefaultStrokeSpec {
    fn default() -> Self {
        Self {
            width: 72.0,
            height: None,
            angle: 0.0,
            position: 0.0,
            start_cap: StrokeCap::Round,
            end_cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            miter_limit: 4.0,
            remove_overlap: true,
        }
    }
}

impl DefaultStrokeSpec {
    /// Convert this style default into a concrete [`StrokeStyle`] ready for expansion.
    pub fn to_stroke_style(&self) -> StrokeStyle {
        StrokeStyle {
            width: self.width,
            height: self.height.unwrap_or(self.width),
            angle: self.angle,
            position: self.position,
            start_cap: self.start_cap,
            end_cap: self.end_cap,
            join: self.join,
            miter_limit: self.miter_limit,
            remove_overlap: self.remove_overlap,
            round_coords: true,
            tolerance: 0.25,
        }
    }

    /// Decode a font/style default stroke from a UFO or `DesignSpace` `lib` dictionary.
    pub fn from_lib(lib: &plist::Dictionary) -> Option<Self> {
        let dict = lib
            .get(DEFAULT_STROKE_KEY)
            .and_then(plist::Value::as_dictionary)?;
        let width = dict.get("width").and_then(plist_f64).filter(|v| *v > 0.0)?;
        let height = dict.get("height").and_then(plist_f64).filter(|v| *v > 0.0);
        let angle = dict.get("angle").and_then(plist_f64).unwrap_or(0.0);
        let position = dict
            .get("position")
            .and_then(plist_f64)
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0);
        let fallback_cap = dict
            .get("cap")
            .and_then(plist::Value::as_string)
            .and_then(parse_cap)
            .unwrap_or(StrokeCap::Round);
        let start_cap = dict
            .get("startCap")
            .and_then(plist::Value::as_string)
            .and_then(parse_cap)
            .unwrap_or(fallback_cap);
        let end_cap = dict
            .get("endCap")
            .and_then(plist::Value::as_string)
            .and_then(parse_cap)
            .unwrap_or(fallback_cap);
        let join = dict
            .get("join")
            .and_then(plist::Value::as_string)
            .and_then(parse_join)
            .unwrap_or(StrokeJoin::Round);
        let miter_limit = dict
            .get("miterLimit")
            .and_then(plist_f64)
            .filter(|v| *v > 0.0)
            .unwrap_or(4.0);
        let remove_overlap = dict
            .get("removeOverlap")
            .and_then(plist::Value::as_boolean)
            .unwrap_or(true);
        Some(Self {
            width,
            height,
            angle,
            position,
            start_cap,
            end_cap,
            join,
            miter_limit,
            remove_overlap,
        })
    }

    /// Write or clear this default stroke in a UFO or `DesignSpace` `lib` dictionary.
    pub fn write_to_lib(spec: Option<&Self>, lib: &mut plist::Dictionary) {
        let Some(spec) = spec else {
            lib.remove(DEFAULT_STROKE_KEY);
            return;
        };
        let mut dict = plist::Dictionary::new();
        dict.insert("width".into(), plist::Value::Real(clean_f64(spec.width)));
        if let Some(height) = spec.height
            && (height - spec.width).abs() > 1e-6
        {
            dict.insert("height".into(), plist::Value::Real(clean_f64(height)));
        }
        if spec.angle.abs() > 1e-6 {
            dict.insert("angle".into(), plist::Value::Real(clean_f64(spec.angle)));
        }
        if spec.position.abs() > 1e-6 {
            dict.insert(
                "position".into(),
                plist::Value::Real(clean_f64(spec.position)),
            );
        }
        dict.insert(
            "startCap".into(),
            plist::Value::String(cap_str(spec.start_cap).into()),
        );
        dict.insert(
            "endCap".into(),
            plist::Value::String(cap_str(spec.end_cap).into()),
        );
        dict.insert(
            "join".into(),
            plist::Value::String(join_str(spec.join).into()),
        );
        if (spec.miter_limit - 4.0).abs() > 1e-6 {
            dict.insert(
                "miterLimit".into(),
                plist::Value::Real(clean_f64(spec.miter_limit)),
            );
        }
        dict.insert(
            "removeOverlap".into(),
            plist::Value::Boolean(spec.remove_overlap),
        );
        lib.insert(DEFAULT_STROKE_KEY.into(), plist::Value::Dictionary(dict));
    }
}

/// Live stroke specification attached to one contour on a glyph layer.
#[derive(Clone, Debug, PartialEq)]
pub struct ContourStroke {
    /// Zero-based index of the contour in storage order on the host layer.
    pub contour_index: usize,
    /// When true, omitted fields inherit from the style's [`DefaultStrokeSpec`].
    pub inherit: bool,
    /// Primary nib width in font units.
    pub width: Option<f64>,
    /// Perpendicular nib height in font units.
    pub height: Option<f64>,
    /// Counter-clockwise nib angle in degrees.
    pub angle: Option<f64>,
    /// Offset position relative to the centerline (`-1.0..=1.0`).
    pub position: Option<f64>,
    /// Start cap override for open contours.
    pub start_cap: Option<StrokeCap>,
    /// End cap override for open contours.
    pub end_cap: Option<StrokeCap>,
    /// Corner join override.
    pub join: Option<StrokeJoin>,
    /// Miter limit override.
    pub miter_limit: Option<f64>,
    /// Whether overlapping strokes should be unioned on expansion.
    pub remove_overlap: Option<bool>,
}

impl ContourStroke {
    /// Create a live stroke record that inherits all parameters from the style default.
    pub fn inherited(contour_index: usize) -> Self {
        Self {
            contour_index,
            inherit: true,
            width: None,
            height: None,
            angle: None,
            position: None,
            start_cap: None,
            end_cap: None,
            join: None,
            miter_limit: None,
            remove_overlap: None,
        }
    }

    /// Create an explicit live stroke record from a resolved [`StrokeStyle`].
    pub fn from_style(contour_index: usize, style: &StrokeStyle) -> Self {
        Self {
            contour_index,
            inherit: false,
            width: Some(style.width),
            height: ((style.height - style.width).abs() > 1e-6).then_some(style.height),
            angle: (style.angle.abs() > 1e-6).then_some(style.angle),
            position: (style.position.abs() > 1e-6).then_some(style.position),
            start_cap: Some(style.start_cap),
            end_cap: Some(style.end_cap),
            join: Some(style.join),
            miter_limit: ((style.miter_limit - 4.0).abs() > 1e-6).then_some(style.miter_limit),
            remove_overlap: Some(style.remove_overlap),
        }
    }

    /// Resolve this contour stroke against an optional [`StrokeStyle`] default.
    pub fn resolve_with_style(&self, default: Option<&StrokeStyle>) -> Option<StrokeStyle> {
        let base = if self.inherit { default } else { None };
        let width = self
            .width
            .or_else(|| base.map(|d| d.width))
            .filter(|v| v.is_finite() && *v > 0.0)?;
        let height = self
            .height
            .or_else(|| base.map(|d| d.height))
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(width);
        let angle = self
            .angle
            .or_else(|| base.map(|d| d.angle))
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        let position = self
            .position
            .or_else(|| base.map(|d| d.position))
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0);
        let start_cap = self
            .start_cap
            .or_else(|| base.map(|d| d.start_cap))
            .unwrap_or(StrokeCap::Round);
        let end_cap = self
            .end_cap
            .or_else(|| base.map(|d| d.end_cap))
            .unwrap_or(StrokeCap::Round);
        let join = self
            .join
            .or_else(|| base.map(|d| d.join))
            .unwrap_or(StrokeJoin::Round);
        let miter_limit = self
            .miter_limit
            .or_else(|| base.map(|d| d.miter_limit))
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(4.0);
        let remove_overlap = self
            .remove_overlap
            .or_else(|| base.map(|d| d.remove_overlap))
            .unwrap_or(true);
        Some(StrokeStyle {
            width,
            height,
            angle,
            position,
            start_cap,
            end_cap,
            join,
            miter_limit,
            remove_overlap,
            round_coords: true,
            tolerance: 0.25,
        })
    }

    /// Resolve this contour stroke against an optional style default into a concrete [`StrokeStyle`].
    pub fn resolve(&self, default: Option<&DefaultStrokeSpec>) -> Option<StrokeStyle> {
        let base = default.map(DefaultStrokeSpec::to_stroke_style);
        self.resolve_with_style(base.as_ref())
    }

    /// Decode all attached contour strokes from a UFO glyph `lib` dictionary.
    pub fn from_lib(lib: &plist::Dictionary) -> Vec<Self> {
        let Some(entries) = lib
            .get(CONTOUR_STROKES_KEY)
            .and_then(plist::Value::as_array)
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries {
            let Some(dict) = entry.as_dictionary() else {
                continue;
            };
            let Some(contour_index) = dict.get("contourIndex").and_then(plist_usize) else {
                continue;
            };
            let inherit = dict
                .get("inherit")
                .and_then(plist::Value::as_boolean)
                .unwrap_or(false);
            let fallback_cap = dict
                .get("cap")
                .and_then(plist::Value::as_string)
                .and_then(parse_cap);
            out.push(Self {
                contour_index,
                inherit,
                width: dict.get("width").and_then(plist_f64).filter(|v| *v > 0.0),
                height: dict.get("height").and_then(plist_f64).filter(|v| *v > 0.0),
                angle: dict.get("angle").and_then(plist_f64),
                position: dict
                    .get("position")
                    .and_then(plist_f64)
                    .map(|v| v.clamp(-1.0, 1.0)),
                start_cap: dict
                    .get("startCap")
                    .and_then(plist::Value::as_string)
                    .and_then(parse_cap)
                    .or(fallback_cap),
                end_cap: dict
                    .get("endCap")
                    .and_then(plist::Value::as_string)
                    .and_then(parse_cap)
                    .or(fallback_cap),
                join: dict
                    .get("join")
                    .and_then(plist::Value::as_string)
                    .and_then(parse_join),
                miter_limit: dict
                    .get("miterLimit")
                    .and_then(plist_f64)
                    .filter(|v| *v > 0.0),
                remove_overlap: dict.get("removeOverlap").and_then(plist::Value::as_boolean),
            });
        }
        out
    }

    /// Write or clear the attached contour strokes in a UFO glyph `lib` dictionary.
    pub fn write_to_lib(items: &[Self], lib: &mut plist::Dictionary) {
        if items.is_empty() {
            lib.remove(CONTOUR_STROKES_KEY);
            return;
        }
        let array = items
            .iter()
            .map(|item| {
                let mut dict = plist::Dictionary::new();
                dict.insert(
                    "contourIndex".into(),
                    plist::Value::Integer((item.contour_index as u64).into()),
                );
                if item.inherit {
                    dict.insert("inherit".into(), plist::Value::Boolean(true));
                }
                if let Some(width) = item.width {
                    dict.insert("width".into(), plist::Value::Real(clean_f64(width)));
                }
                if let Some(height) = item.height {
                    dict.insert("height".into(), plist::Value::Real(clean_f64(height)));
                }
                if let Some(angle) = item.angle {
                    dict.insert("angle".into(), plist::Value::Real(clean_f64(angle)));
                }
                if let Some(position) = item.position {
                    dict.insert("position".into(), plist::Value::Real(clean_f64(position)));
                }
                if let Some(cap) = item.start_cap {
                    dict.insert("startCap".into(), plist::Value::String(cap_str(cap).into()));
                }
                if let Some(cap) = item.end_cap {
                    dict.insert("endCap".into(), plist::Value::String(cap_str(cap).into()));
                }
                if let Some(join) = item.join {
                    dict.insert("join".into(), plist::Value::String(join_str(join).into()));
                }
                if let Some(miter_limit) = item.miter_limit {
                    dict.insert(
                        "miterLimit".into(),
                        plist::Value::Real(clean_f64(miter_limit)),
                    );
                }
                if let Some(remove_overlap) = item.remove_overlap {
                    dict.insert(
                        "removeOverlap".into(),
                        plist::Value::Boolean(remove_overlap),
                    );
                }
                plist::Value::Dictionary(dict)
            })
            .collect();
        lib.insert(CONTOUR_STROKES_KEY.into(), plist::Value::Array(array));
    }
}

/// Parse a compact stroke specification string from an inspector field.
///
/// Supports `width` (monoline), `width,height` (elliptical nib), `width,height,angle`
/// (calligraphic nib in degrees), and `width,height,angle,position` (`-1..=1`).
/// Optional trailing cap/join keywords (`butt`, `round`, `square`, `miter`, `bevel`) override
/// the default round cap and join.
pub fn parse_stroke_input(raw: &str) -> Option<StrokeStyle> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut nums: Vec<f64> = Vec::new();
    let mut cap_override: Option<StrokeCap> = None;
    let mut join_override: Option<StrokeJoin> = None;
    for token in trimmed.split([',', ' ']).filter(|part| !part.is_empty()) {
        if let Ok(value) = token.parse::<f64>() {
            if !value.is_finite() {
                return None;
            }
            nums.push(value);
        } else if let Some(cap) = parse_cap(token) {
            cap_override = Some(cap);
        } else {
            join_override = Some(parse_join(token)?);
        }
    }
    let width = *nums.first()?;
    if width <= 0.0 || width > 400.0 {
        return None;
    }
    let height = nums.get(1).copied().unwrap_or(width);
    if height <= 0.0 || height > 400.0 {
        return None;
    }
    let angle = nums.get(2).copied().unwrap_or(0.0);
    let position = nums.get(3).copied().unwrap_or(0.0).clamp(-1.0, 1.0);
    let cap = cap_override.unwrap_or(StrokeCap::Round);
    let join = join_override.unwrap_or(StrokeJoin::Round);
    Some(StrokeStyle {
        width,
        height,
        angle,
        position,
        start_cap: cap,
        end_cap: cap,
        join,
        miter_limit: 4.0,
        remove_overlap: true,
        round_coords: true,
        tolerance: 0.25,
    })
}

fn cap_str(cap: StrokeCap) -> &'static str {
    match cap {
        StrokeCap::Butt => "butt",
        StrokeCap::Round => "round",
        StrokeCap::Square => "square",
    }
}

fn parse_cap(raw: &str) -> Option<StrokeCap> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "butt" | "flat" => Some(StrokeCap::Butt),
        "round" => Some(StrokeCap::Round),
        "square" => Some(StrokeCap::Square),
        _ => None,
    }
}

fn join_str(join: StrokeJoin) -> &'static str {
    match join {
        StrokeJoin::Round => "round",
        StrokeJoin::Miter => "miter",
        StrokeJoin::Bevel => "bevel",
    }
}

fn parse_join(raw: &str) -> Option<StrokeJoin> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "round" => Some(StrokeJoin::Round),
        "miter" => Some(StrokeJoin::Miter),
        "bevel" => Some(StrokeJoin::Bevel),
        _ => None,
    }
}

fn plist_f64(value: &plist::Value) -> Option<f64> {
    value
        .as_real()
        .or_else(|| value.as_signed_integer().map(|v| v as f64))
        .or_else(|| value.as_unsigned_integer().map(|v| v as f64))
        .filter(|v| v.is_finite())
}

fn plist_usize(value: &plist::Value) -> Option<usize> {
    value
        .as_unsigned_integer()
        .and_then(|v| usize::try_from(v).ok())
        .or_else(|| {
            value
                .as_signed_integer()
                .and_then(|v| usize::try_from(v).ok())
        })
}

fn clean_f64(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contour_strokes_and_defaults_round_trip_through_plist() {
        let mut source_lib = plist::Dictionary::new();
        let default = DefaultStrokeSpec {
            width: 72.0,
            height: Some(54.0),
            angle: 15.0,
            position: 0.0,
            start_cap: StrokeCap::Round,
            end_cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            miter_limit: 3.5,
            remove_overlap: true,
        };
        DefaultStrokeSpec::write_to_lib(Some(&default), &mut source_lib);
        assert_eq!(
            DefaultStrokeSpec::from_lib(&source_lib),
            Some(default.clone())
        );

        let mut glyph_lib = plist::Dictionary::new();
        let items = vec![
            ContourStroke::inherited(0),
            ContourStroke {
                contour_index: 2,
                inherit: false,
                width: Some(48.0),
                height: None,
                angle: None,
                position: Some(-1.0),
                start_cap: Some(StrokeCap::Square),
                end_cap: Some(StrokeCap::Square),
                join: Some(StrokeJoin::Bevel),
                miter_limit: None,
                remove_overlap: Some(false),
            },
        ];
        ContourStroke::write_to_lib(&items, &mut glyph_lib);
        let decoded = ContourStroke::from_lib(&glyph_lib);
        assert_eq!(decoded, items);

        let resolved0 = decoded[0]
            .resolve(Some(&default))
            .expect("inherits default");
        assert!((resolved0.width - 72.0).abs() < 1e-6);
        assert!((resolved0.height - 54.0).abs() < 1e-6);
        assert!((resolved0.angle - 15.0).abs() < 1e-6);
        assert_eq!(resolved0.end_cap, StrokeCap::Butt);
        assert_eq!(resolved0.join, StrokeJoin::Miter);

        let resolved2 = decoded[1].resolve(Some(&default)).expect("explicit stroke");
        assert!((resolved2.width - 48.0).abs() < 1e-6);
        assert!((resolved2.height - 48.0).abs() < 1e-6);
        assert!((resolved2.position - -1.0).abs() < 1e-6);
        assert_eq!(resolved2.join, StrokeJoin::Bevel);
        assert!(!resolved2.remove_overlap);
    }

    #[test]
    fn parse_stroke_input_supports_monoline_calligraphic_and_keywords() {
        let mono = parse_stroke_input("72").expect("monoline");
        assert_eq!(mono.width, 72.0);
        assert_eq!(mono.height, 72.0);
        assert_eq!(mono.start_cap, StrokeCap::Round);

        let calli = parse_stroke_input("80, 24, 30, -0.5, butt, miter").expect("calligraphic");
        assert_eq!(calli.width, 80.0);
        assert_eq!(calli.height, 24.0);
        assert_eq!(calli.angle, 30.0);
        assert_eq!(calli.position, -0.5);
        assert_eq!(calli.start_cap, StrokeCap::Butt);
        assert_eq!(calli.join, StrokeJoin::Miter);

        assert!(parse_stroke_input("0").is_none());
        assert!(parse_stroke_input("bogus").is_none());
    }
}
