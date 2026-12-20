// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Lossless UFO codecs and geometry evaluation for Glyphs-style corner and cap components.
//!
//! A `_corner.*` component attaches to one on-curve corner node and aligns to its incoming and
//! outgoing segment tangents so serifs and inktraps follow stem angle and slant automatically.
//! A `_cap.*` component attaches across an edge from one on-curve point to the next and scales
//! to the edge width while orienting perpendicular to the stroke end.

use kurbo::{Affine, BezPath, Point, Vec2};

use crate::font::{LayerPointType, LayerView};

/// UFO glyph-lib key storing attached corner and cap components on a layer.
pub const CORNER_COMPONENTS_KEY: &str = "com.runebender.cornerComponents";

/// Placement mode of an attached corner or cap component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CornerComponentKind {
    /// Glyphs `_corner.*` component attached to one on-curve corner node.
    Corner,
    /// Glyphs `_cap.*` component attached across two consecutive on-curve nodes.
    Cap,
}

impl CornerComponentKind {
    /// Infer the default kind from a Glyphs component glyph name (`_cap.*` vs `_corner.*`).
    pub fn from_glyph_name(name: &str) -> Self {
        if name.starts_with("_cap.") {
            Self::Cap
        } else {
            Self::Corner
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Corner => "corner",
            Self::Cap => "cap",
        }
    }

    fn parse(raw: &str, name: &str) -> Self {
        match raw {
            "cap" => Self::Cap,
            "corner" => Self::Corner,
            _ => Self::from_glyph_name(name),
        }
    }
}

/// Alignment rule of a corner component against its host corner tangents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CornerAlignment {
    /// Align local `+x` along the outgoing segment and `+y` back along the incoming segment.
    #[default]
    Left,
    /// Align local `+x` back along the incoming segment and `+y` along the outgoing segment.
    Right,
    /// Center using an orthonormal frame aligned to the outgoing segment.
    Center,
    /// Keep unrotated upright orientation at the corner point.
    Unaligned,
}

impl CornerAlignment {
    fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Center => "center",
            Self::Unaligned => "unaligned",
        }
    }

    fn parse(raw: &str) -> Self {
        match raw {
            "right" => Self::Right,
            "center" => Self::Center,
            "unaligned" => Self::Unaligned,
            _ => Self::Left,
        }
    }
}

/// One corner or cap component attached to a host contour point.
#[derive(Clone, Debug, PartialEq)]
pub struct CornerComponent {
    /// Base component glyph name (for example `"_corner.serif"` or `"_cap.round"`).
    pub name: String,
    /// Whether this attachment behaves as a corner or a cap.
    pub kind: CornerComponentKind,
    /// Index of the host contour on the layer.
    pub contour_index: usize,
    /// Index of the host on-curve point on that contour.
    pub point_index: usize,
    /// Horizontal and vertical scale factors; negative values mirror the component.
    pub scale: (f64, f64),
    /// Tangent alignment rule for corner components.
    pub alignment: CornerAlignment,
}

impl CornerComponent {
    /// Create a default attachment at `(contour_index, point_index)` with unit scale.
    pub fn new(name: impl Into<String>, contour_index: usize, point_index: usize) -> Self {
        let name = name.into();
        let kind = CornerComponentKind::from_glyph_name(&name);
        Self {
            name,
            kind,
            contour_index,
            point_index,
            scale: (1.0, 1.0),
            alignment: CornerAlignment::Left,
        }
    }

    /// Decode all attached corner and cap components from a UFO glyph lib dictionary.
    pub fn from_lib(lib: &plist::Dictionary) -> Vec<Self> {
        let Some(entries) = lib
            .get(CORNER_COMPONENTS_KEY)
            .and_then(plist::Value::as_array)
        else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| {
                let dict = entry.as_dictionary()?;
                let name = dict.get("name")?.as_string()?.trim();
                if name.is_empty() {
                    return None;
                }
                let contour_index = dict.get("contour")?.as_unsigned_integer()? as usize;
                let point_index = dict.get("point")?.as_unsigned_integer()? as usize;
                let kind = dict
                    .get("kind")
                    .and_then(plist::Value::as_string)
                    .map_or_else(
                        || CornerComponentKind::from_glyph_name(name),
                        |raw| CornerComponentKind::parse(raw, name),
                    );
                let sx = read_f64(dict.get("scaleX")).unwrap_or(1.0);
                let sy = read_f64(dict.get("scaleY")).unwrap_or(1.0);
                if !sx.is_finite() || !sy.is_finite() {
                    return None;
                }
                let alignment = dict
                    .get("alignment")
                    .and_then(plist::Value::as_string)
                    .map_or(CornerAlignment::Left, CornerAlignment::parse);
                Some(Self {
                    name: name.to_owned(),
                    kind,
                    contour_index,
                    point_index,
                    scale: (sx, sy),
                    alignment,
                })
            })
            .collect()
    }

    /// Encode attached corner and cap components into a UFO glyph lib dictionary.
    ///
    /// Removes the lib key when `items` is empty.
    pub fn write_to_lib(items: &[Self], lib: &mut plist::Dictionary) {
        if items.is_empty() {
            lib.remove(CORNER_COMPONENTS_KEY);
            return;
        }
        let array: Vec<plist::Value> = items
            .iter()
            .map(|item| {
                let mut dict = plist::Dictionary::new();
                dict.insert("name".into(), plist::Value::String(item.name.clone()));
                dict.insert(
                    "kind".into(),
                    plist::Value::String(item.kind.as_str().into()),
                );
                dict.insert(
                    "contour".into(),
                    plist::Value::Integer((item.contour_index as u64).into()),
                );
                dict.insert(
                    "point".into(),
                    plist::Value::Integer((item.point_index as u64).into()),
                );
                dict.insert("scaleX".into(), plist_number(item.scale.0));
                dict.insert("scaleY".into(), plist_number(item.scale.1));
                dict.insert(
                    "alignment".into(),
                    plist::Value::String(item.alignment.as_str().into()),
                );
                plist::Value::Dictionary(dict)
            })
            .collect();
        lib.insert(CORNER_COMPONENTS_KEY.into(), plist::Value::Array(array));
    }
}

/// Whether `name` follows the Glyphs `_corner.*` or `_cap.*` naming convention.
pub fn is_corner_or_cap_glyph_name(name: &str) -> bool {
    name.starts_with("_corner.") || name.starts_with("_cap.")
}

/// Compute the placement transform mapping a `_corner.*` or `_cap.*` base layer into `host`.
pub fn evaluate_corner_component_transform(
    host: LayerView<'_>,
    item: &CornerComponent,
    base: LayerView<'_>,
) -> Option<Affine> {
    let contour = host.contours().nth(item.contour_index)?;
    let pts: Vec<_> = contour.points().collect();
    let n = pts.len();
    if n < 2 || item.point_index >= n {
        return None;
    }
    if pts[item.point_index].point_type() == LayerPointType::OffCurve {
        return None;
    }
    let origin_anchor = base
        .anchors()
        .find(|a| a.name() == "origin")
        .map_or(Point::ZERO, |a| a.position());
    let host_pt = pts[item.point_index].position();

    match item.kind {
        CornerComponentKind::Corner => {
            let prev = (item.point_index + n - 1) % n;
            let next = (item.point_index + 1) % n;
            let back_in = pts[prev].position() - host_pt;
            let fwd_out = pts[next].position() - host_pt;
            let d_in = normalize_or_default(back_in, Vec2::new(0.0, 1.0));
            let d_out = normalize_or_default(fwd_out, Vec2::new(1.0, 0.0));
            let (mut u, mut v) = match item.alignment {
                CornerAlignment::Left => (d_out, d_in),
                CornerAlignment::Right => (d_in, d_out),
                CornerAlignment::Center => (d_out, Vec2::new(-d_out.y, d_out.x)),
                CornerAlignment::Unaligned => (Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)),
            };
            // Avoid a degenerate transform when incoming and outgoing edges are collinear.
            if u.cross(v).abs() < 0.05 {
                v = Vec2::new(-u.y, u.x);
            }
            u *= item.scale.0;
            v *= item.scale.1;
            let basis = Affine::new([u.x, u.y, v.x, v.y, host_pt.x, host_pt.y]);
            Some(basis * Affine::translate(-origin_anchor.to_vec2()))
        }
        CornerComponentKind::Cap => {
            let next_on = (1..n)
                .map(|step| (item.point_index + step) % n)
                .find(|&idx| pts[idx].point_type() != LayerPointType::OffCurve)?;
            let host_end = pts[next_on].position();
            let span = host_end - host_pt;
            let span_len = span.hypot();
            if span_len < 1e-3 {
                return None;
            }
            let right_anchor = base
                .anchors()
                .find(|a| a.name() == "right")
                .map_or_else(|| Point::new(base.width().max(1.0), 0.0), |a| a.position());
            let local_span = (right_anchor - origin_anchor).hypot().max(1.0);
            let u = (span / local_span) * item.scale.0;
            let unit_dir = span / span_len;
            let v = Vec2::new(-unit_dir.y, unit_dir.x) * item.scale.1;
            let basis = Affine::new([u.x, u.y, v.x, v.y, host_pt.x, host_pt.y]);
            Some(basis * Affine::translate(-origin_anchor.to_vec2()))
        }
    }
}

/// Evaluate the transformed outline path of one attached corner or cap component in host coordinates.
pub fn evaluate_corner_component_path(
    host: LayerView<'_>,
    item: &CornerComponent,
    base: LayerView<'_>,
) -> Option<BezPath> {
    let affine = evaluate_corner_component_transform(host, item, base)?;
    let mut out = BezPath::new();
    for contour in base.contours() {
        let mut sub = crate::outline::glyph_paths::ordinary_contour_to_bezpath(contour);
        sub.apply_affine(affine);
        out.extend(sub);
    }
    (!out.elements().is_empty()).then_some(out)
}

fn normalize_or_default(v: Vec2, fallback: Vec2) -> Vec2 {
    let len = v.hypot();
    if len > 1e-6 { v / len } else { fallback }
}

fn read_f64(value: Option<&plist::Value>) -> Option<f64> {
    match value? {
        plist::Value::Real(v) => Some(*v),
        plist::Value::Integer(i) => i.as_signed().map(|v| v as f64),
        _ => None,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "whole-unit scale factors fit safely in i64"
)]
fn plist_number(value: f64) -> plist::Value {
    if (value - value.round()).abs() < 1e-9 {
        plist::Value::Integer((value.round() as i64).into())
    } else {
        plist::Value::Real(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::project::{Project, SourceInput};

    #[test]
    fn corner_component_lib_round_trips_and_clears_when_empty() {
        let mut lib = plist::Dictionary::new();
        let items = vec![
            CornerComponent {
                name: "_corner.serif".into(),
                kind: CornerComponentKind::Corner,
                contour_index: 0,
                point_index: 2,
                scale: (-1.0, 1.0),
                alignment: CornerAlignment::Right,
            },
            CornerComponent::new("_cap.round", 1, 0),
        ];
        CornerComponent::write_to_lib(&items, &mut lib);
        assert_eq!(CornerComponent::from_lib(&lib), items);
        CornerComponent::write_to_lib(&[], &mut lib);
        assert!(!lib.contains_key(CORNER_COMPONENTS_KEY));
    }

    #[test]
    fn corner_component_follows_slanted_stem_and_cap_scales_to_stem_width() {
        let mut font = norad::Font::new();

        // Host glyph I with slanted left edge (100, 700) -> (0, 0) -> (200, 0) -> (300, 700).
        let mut host = norad::Glyph::new("I");
        host.width = 400.0;
        host.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(100.0, 700.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(200.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(300.0, 700.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(host);

        let mut corner = norad::Glyph::new("_corner.serif");
        corner.width = 100.0;
        corner.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(50.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(0.0, 100.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(corner);

        let mut cap = norad::Glyph::new("_cap.flat");
        cap.width = 100.0;
        cap.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(100.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(50.0, 40.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(cap);

        let project =
            Project::from_source(SourceInput::from_font(font, "Corners.ufo".into())).unwrap();
        let layer_id = project
            .document_source(project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let host_view = project.document_layer("I", &layer_id).unwrap();
        let corner_view = project.document_layer("_corner.serif", &layer_id).unwrap();
        let cap_view = project.document_layer("_cap.flat", &layer_id).unwrap();

        // Corner at (0, 0) (point 1): local (0, 100) follows slanted stem toward (100, 700).
        let corner_item = CornerComponent::new("_corner.serif", 0, 1);
        let corner_tf = evaluate_corner_component_transform(host_view, &corner_item, corner_view)
            .expect("corner transform");
        let tip = corner_tf * Point::new(0.0, 100.0);
        assert!(
            tip.x > 10.0 && tip.y > 90.0,
            "expected slanted stem tip, got {tip:?}"
        );

        // Cap across bottom edge (0, 0) -> (200, 0) (point 1 -> point 2): width 100 scales 2x to 200.
        let cap_item = CornerComponent::new("_cap.flat", 0, 1);
        let cap_tf = evaluate_corner_component_transform(host_view, &cap_item, cap_view)
            .expect("cap transform");
        let right = cap_tf * Point::new(100.0, 0.0);
        assert!((right - Point::new(200.0, 0.0)).hypot() < 1e-6, "{right:?}");
        assert!(evaluate_corner_component_path(host_view, &cap_item, cap_view).is_some());
    }
}
