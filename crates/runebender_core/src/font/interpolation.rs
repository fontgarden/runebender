// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Checked interpolation of glyph-local sources, retaining exact UFO payloads.
//!
//! Advances, vertical advances, points, anchors and affine component coefficients
//! interpolate as f64 values. Non-varying metadata comes from the default layer,
//! never the currently selected editor source.

use super::babelfont::{
    AnchorId, ComponentId, ContourId, LayerPointType, LayerShapeView, LayerView, PointId,
};
use super::var_model::{Location, VariationModel};

/// One interpolated canonical layer, retaining the default layer's object identities.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InterpolatedLayer {
    pub(super) glyph_name: String,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) codepoints: Vec<char>,
    pub(super) note: Option<String>,
    pub(super) shapes: Vec<InterpolatedShape>,
    pub(super) anchors: Vec<InterpolatedAnchor>,
}

impl InterpolatedLayer {
    pub(super) fn contours(&self) -> impl Iterator<Item = &InterpolatedContour> {
        self.shapes.iter().filter_map(|shape| match shape {
            InterpolatedShape::Contour(contour) => Some(contour),
            InterpolatedShape::Component(_) => None,
        })
    }

    pub(super) fn components(&self) -> impl Iterator<Item = &InterpolatedComponent> {
        self.shapes.iter().filter_map(|shape| match shape {
            InterpolatedShape::Contour(_) => None,
            InterpolatedShape::Component(component) => Some(component),
        })
    }

    pub(super) fn point_at_mut(
        &mut self,
        contour_index: usize,
        point_index: usize,
    ) -> Option<&mut InterpolatedPoint> {
        self.shapes
            .iter_mut()
            .filter_map(|shape| match shape {
                InterpolatedShape::Contour(contour) => Some(contour),
                InterpolatedShape::Component(_) => None,
            })
            .nth(contour_index)?
            .points
            .get_mut(point_index)
    }

    pub(super) fn contours_to_bezpath(&self) -> kurbo::BezPath {
        let mut path = kurbo::BezPath::new();
        for contour in self.contours() {
            if contour.hyper {
                let hyper = crate::outline::path::hyper_model::Contour {
                    points: contour
                        .points
                        .iter()
                        .map(|point| crate::outline::path::hyper_model::ContourPoint {
                            x: point.position.x,
                            y: point.position.y,
                            smooth: point.smooth,
                            point_type: match point.point_type {
                                LayerPointType::Move | LayerPointType::Curve => {
                                    crate::outline::path::hyper_model::PointType::Hyper
                                }
                                LayerPointType::Line => {
                                    crate::outline::path::hyper_model::PointType::HyperCorner
                                }
                                LayerPointType::OffCurve => {
                                    crate::outline::path::hyper_model::PointType::OffCurve
                                }
                                LayerPointType::QCurve => {
                                    crate::outline::path::hyper_model::PointType::QCurve
                                }
                            },
                        })
                        .collect(),
                };
                crate::outline::path::Path::from_contour(&hyper).append_to_bezpath(&mut path);
                continue;
            }
            crate::outline::glyph_paths::append_canonical_points(
                &mut path,
                contour
                    .points
                    .iter()
                    .map(|point| (point.position, point.point_type)),
                contour.closed,
            );
        }
        path
    }
}

/// One contour or component in canonical paint order.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum InterpolatedShape {
    Contour(InterpolatedContour),
    Component(InterpolatedComponent),
}

/// One contour in an interpolated canonical layer.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct InterpolatedContour {
    pub(super) id: ContourId,
    pub(super) closed: bool,
    pub(super) hyper: bool,
    pub(super) points: Vec<InterpolatedPoint>,
}

/// One point in an interpolated canonical contour.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct InterpolatedPoint {
    pub(super) id: PointId,
    pub(super) position: kurbo::Point,
    pub(super) point_type: LayerPointType,
    pub(super) smooth: bool,
    pub(super) name: Option<String>,
}

/// One component in an interpolated canonical layer.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct InterpolatedComponent {
    pub(super) id: ComponentId,
    pub(super) reference: String,
    pub(super) transform: kurbo::Affine,
}

/// One named anchor in an interpolated canonical layer.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct InterpolatedAnchor {
    pub(super) id: AnchorId,
    pub(super) name: String,
    pub(super) position: kurbo::Point,
}

/// Why two layers would not interpolate, in one sentence, or `Ok` when their
/// shapes, point types, component references and anchor names line up.
pub fn layer_compatibility(first: LayerView<'_>, second: LayerView<'_>) -> Result<(), String> {
    let a: Vec<_> = first.shapes().collect();
    let b: Vec<_> = second.shapes().collect();
    if a.len() != b.len() {
        return Err(format!("{} shapes against {}", a.len(), b.len()));
    }
    for (index, (x, y)) in a.iter().zip(&b).enumerate() {
        match (*x, *y) {
            (LayerShapeView::Contour(x), LayerShapeView::Contour(y)) => {
                if x.is_closed() != y.is_closed() {
                    return Err(format!("contour {index} is closed in one layer only"));
                }
                if x.is_hyper() != y.is_hyper() {
                    return Err(format!(
                        "contour {index} is a hyperbezier in one layer only"
                    ));
                }
                let xs: Vec<_> = x.points().map(|p| p.point_type()).collect();
                let ys: Vec<_> = y.points().map(|p| p.point_type()).collect();
                if xs.len() != ys.len() {
                    return Err(format!(
                        "contour {index} has {} points against {}",
                        xs.len(),
                        ys.len()
                    ));
                }
                if let Some(at) = xs.iter().zip(&ys).position(|(p, q)| p != q) {
                    return Err(format!(
                        "contour {index} point {at} is {:?} against {:?}",
                        xs[at], ys[at]
                    ));
                }
            }
            (LayerShapeView::Component(x), LayerShapeView::Component(y)) => {
                if x.reference() != y.reference() {
                    return Err(format!(
                        "component {index} references {} against {}",
                        x.reference(),
                        y.reference()
                    ));
                }
            }
            _ => return Err(format!("shape {index} is a contour in one layer only")),
        }
    }
    let anchors_a = first.anchors().count();
    let anchors_b = second.anchors().count();
    if anchors_a != anchors_b {
        return Err(format!("{anchors_a} anchors against {anchors_b}"));
    }
    for anchor in first.anchors() {
        if second
            .anchors()
            .filter(|o| o.name() == anchor.name())
            .count()
            != 1
        {
            return Err(format!("anchor {} has no single match", anchor.name()));
        }
    }
    Ok(())
}

/// One smooth on-curve node whose handle ratio diverges across two compatible masters
/// enough to bend midpoint interpolation out of collinearity.
#[derive(Clone, Debug, PartialEq)]
pub struct InterpolationKink {
    /// Index of the contour containing the smooth node.
    pub contour_index: usize,
    /// Index of the smooth node inside that contour.
    pub point_index: usize,
    /// Position of the node in the reference layer.
    pub position: kurbo::Point,
    /// Perpendicular deviation of the midpoint node from its interpolated handle chord, in font units.
    pub deviation: f64,
    /// Incoming handle ratio `d_in / (d_in + d_out)` in the reference layer.
    pub reference_ratio: f64,
    /// Incoming handle ratio `d_in / (d_in + d_out)` in the other layer.
    pub other_ratio: f64,
}

/// Detect smooth on-curve nodes whose handle proportions diverge across two compatible layers,
/// causing a visible kink at intermediate variable-font coordinates.
pub fn contour_interpolation_kinks(
    reference: LayerView<'_>,
    other: LayerView<'_>,
) -> Vec<InterpolationKink> {
    const MIN_LEN: f64 = 1e-3;
    const MAX_SINGLE_MASTER_ANGLE_RAD: f64 = 5.0 * std::f64::consts::PI / 180.0;
    const MIN_ROTATION_SIN: f64 = 0.005;
    const MIN_DEVIATION_UNITS: f64 = 0.5;

    if layer_compatibility(reference, other).is_err() {
        return Vec::new();
    }
    let mut kinks = Vec::new();
    for (contour_index, (a, b)) in reference.contours().zip(other.contours()).enumerate() {
        if a.is_hyper() || b.is_hyper() {
            continue;
        }
        let pts_a: Vec<_> = a.points().collect();
        let pts_b: Vec<_> = b.points().collect();
        let n = pts_a.len();
        if n < 3 {
            continue;
        }
        let closed = a.is_closed();
        for i in 0..n {
            if !closed && (i == 0 || i + 1 == n) {
                continue;
            }
            if pts_a[i].point_type() == LayerPointType::OffCurve {
                continue;
            }
            if !pts_a[i].is_smooth() && !pts_b[i].is_smooth() {
                continue;
            }
            let prev = (i + n - 1) % n;
            let next = (i + 1) % n;
            if pts_a[prev].point_type() != LayerPointType::OffCurve
                && pts_a[next].point_type() != LayerPointType::OffCurve
            {
                continue;
            }
            let (p0, in0, out0) = (
                pts_a[i].position(),
                pts_a[prev].position(),
                pts_a[next].position(),
            );
            let (p1, in1, out1) = (
                pts_b[i].position(),
                pts_b[prev].position(),
                pts_b[next].position(),
            );
            let u0 = p0 - in0;
            let v0 = out0 - p0;
            let u1 = p1 - in1;
            let v1 = out1 - p1;
            let (lu0, lv0, lu1, lv1) = (u0.hypot(), v0.hypot(), u1.hypot(), v1.hypot());
            if lu0 < MIN_LEN || lv0 < MIN_LEN || lu1 < MIN_LEN || lv1 < MIN_LEN {
                continue;
            }
            let angle0 = u0.cross(v0).abs().atan2(u0.dot(v0));
            let angle1 = u1.cross(v1).abs().atan2(u1.dot(v1));
            if angle0 > MAX_SINGLE_MASTER_ANGLE_RAD || angle1 > MAX_SINGLE_MASTER_ANGLE_RAD {
                continue;
            }
            let rot_sin = (u0.cross(u1).abs() / (lu0 * lu1)).max(v0.cross(v1).abs() / (lv0 * lv1));
            if rot_sin < MIN_ROTATION_SIN {
                continue;
            }
            let pm = p0.midpoint(p1);
            let am = in0.midpoint(in1);
            let bm = out0.midpoint(out1);
            let chord = bm - am;
            let chord_len = chord.hypot();
            if chord_len < MIN_LEN {
                continue;
            }
            let deviation = chord.cross(pm - am).abs() / chord_len;
            if deviation > MIN_DEVIATION_UNITS {
                kinks.push(InterpolationKink {
                    contour_index,
                    point_index: i,
                    position: p0,
                    deviation,
                    reference_ratio: lu0 / (lu0 + lv0),
                    other_ratio: lu1 / (lu1 + lv1),
                });
            }
        }
    }
    kinks
}

/// Return the indices of closed contours whose signed winding direction disagrees between two
/// structurally aligned layers (a common source of bow-tie artifacts during variable interpolation).
pub fn contour_winding_mismatches(first: LayerView<'_>, second: LayerView<'_>) -> Vec<usize> {
    use kurbo::Shape as _;

    let first_contours = first.contours().collect::<Vec<_>>();
    let second_contours = second.contours().collect::<Vec<_>>();
    if first_contours.len() != second_contours.len() {
        return Vec::new();
    }
    first_contours
        .iter()
        .zip(&second_contours)
        .enumerate()
        .filter_map(|(index, (a, b))| {
            if !a.is_closed() || !b.is_closed() {
                return None;
            }
            let area_a = crate::outline::glyph_paths::ordinary_contour_to_bezpath(*a).area();
            let area_b = crate::outline::glyph_paths::ordinary_contour_to_bezpath(*b).area();
            if area_a.abs() < 1e-3 || area_b.abs() < 1e-3 {
                return None;
            }
            ((area_a > 0.0) != (area_b > 0.0)).then_some(index)
        })
        .collect()
}

fn layer_values(layer: LayerView<'_>, base: LayerView<'_>) -> Vec<f64> {
    let mut values = vec![layer.width(), layer.height()];
    for shape in layer.shapes() {
        match shape {
            LayerShapeView::Contour(contour) => {
                for point in contour.points() {
                    values.extend([point.position().x, point.position().y]);
                }
            }
            LayerShapeView::Component(component) => {
                values.extend(component.transform().as_coeffs());
            }
        }
    }
    for anchor in base.anchors() {
        let source = layer
            .anchors()
            .find(|candidate| candidate.name() == anchor.name())
            .expect("validated anchors");
        values.extend([source.position().x, source.position().y]);
    }
    values
}

/// Interpolate canonical geometry and exact values without constructing a UFO glyph.
///
/// Topology, point roles, names, smooth state and stable identities come from the default layer.
/// Other sources contribute only the checked numeric values that are allowed to vary.
pub(super) fn interpolate_layers(
    layers: &[LayerView<'_>],
    locations: &[Location],
    target: &Location,
) -> Result<InterpolatedLayer, String> {
    let default = locations
        .iter()
        .position(|location| location.values().all(|value| value.abs() < 1e-9))
        .ok_or("glyph has no layer at the default location")?;
    let base = layers
        .get(default)
        .copied()
        .ok_or("missing default layer")?;
    if layers.len() != locations.len()
        || layers
            .iter()
            .copied()
            .any(|layer| layer_compatibility(base, layer).is_err())
    {
        return Err(format!(
            "{}: incompatible contours, point types, components or anchors",
            base.glyph_name()
        ));
    }
    if locations
        .iter()
        .chain(std::iter::once(target))
        .any(|location| location.values().any(|value| !value.is_finite()))
    {
        return Err("interpolation location must be finite".into());
    }
    for (index, location) in locations.iter().enumerate() {
        if locations[..index]
            .iter()
            .any(|other| same_location(location, other))
        {
            return Err(format!(
                "{}: duplicate glyph-source location",
                base.glyph_name()
            ));
        }
    }
    let values: Vec<_> = layers
        .iter()
        .copied()
        .map(|layer| layer_values(layer, base))
        .collect();
    if values.iter().flatten().any(|value| !value.is_finite()) {
        return Err(format!("{}: non-finite glyph geometry", base.glyph_name()));
    }
    let output = VariationModel::new(locations)?.interpolate(&values, target)?;
    if output.iter().any(|value| !value.is_finite()) {
        return Err("non-finite interpolation result".into());
    }
    let mut values = output.into_iter();
    let mut next = || values.next().expect("validated interpolation dimensions");
    let width = next();
    let height = next();
    let shapes = base
        .shapes()
        .map(|shape| match shape {
            LayerShapeView::Contour(contour) => InterpolatedShape::Contour(InterpolatedContour {
                id: contour.id(),
                closed: contour.is_closed(),
                hyper: contour.is_hyper(),
                points: contour
                    .points()
                    .map(|point| InterpolatedPoint {
                        id: point.id(),
                        position: kurbo::Point::new(next(), next()),
                        point_type: point.point_type(),
                        smooth: point.is_smooth(),
                        name: point.name().map(str::to_owned),
                    })
                    .collect(),
            }),
            LayerShapeView::Component(component) => {
                InterpolatedShape::Component(InterpolatedComponent {
                    id: component.id(),
                    reference: component.reference().to_owned(),
                    transform: kurbo::Affine::new([next(), next(), next(), next(), next(), next()]),
                })
            }
        })
        .collect();
    let anchors = base
        .anchors()
        .map(|anchor| InterpolatedAnchor {
            id: anchor.id(),
            name: anchor.name().to_owned(),
            position: kurbo::Point::new(next(), next()),
        })
        .collect();
    if values.next().is_some() {
        return Err("interpolation produced unexpected output dimensions".into());
    }
    Ok(InterpolatedLayer {
        glyph_name: base.glyph_name().to_owned(),
        width,
        height,
        codepoints: base.codepoints().collect(),
        note: base.note().map(str::to_owned),
        shapes,
        anchors,
    })
}

fn same_location(a: &Location, b: &Location) -> bool {
    a.keys()
        .chain(b.keys())
        .all(|key| a.get(key).copied().unwrap_or(0.0) == b.get(key).copied().unwrap_or(0.0))
}

#[cfg(test)]
mod tests {
    use norad::{Anchor, Component, Contour, ContourPoint, Glyph, Name, PointType};

    use super::*;
    use crate::font::variable::{LayerId, SourceId};

    fn location(weight: f64) -> Location {
        [("Weight".to_owned(), weight)].into()
    }

    fn glyph(offset: f64) -> Glyph {
        let mut glyph = Glyph::new("interpolated");
        glyph.width = 500.123_456_789 + offset;
        glyph.height = 900.987_654_321 + offset * 2.0;
        glyph.note = Some(format!("source {offset}"));
        glyph.codepoints.insert('I');
        glyph.contours.push(Contour::new(
            vec![
                ContourPoint::new(
                    10.25 + offset,
                    20.5 + offset * 2.0,
                    PointType::Move,
                    true,
                    Some(Name::new("origin").unwrap()),
                    None,
                ),
                ContourPoint::new(
                    100.75 + offset,
                    200.125 + offset * 2.0,
                    PointType::Curve,
                    false,
                    None,
                    None,
                ),
            ],
            None,
        ));
        glyph.components.push(Component::new(
            Name::new("base").unwrap(),
            norad::AffineTransform {
                x_scale: 1.0 + offset / 1000.0,
                xy_scale: 0.125 + offset / 500.0,
                yx_scale: -0.25 + offset / 400.0,
                y_scale: 0.875 + offset / 300.0,
                x_offset: 12.5 + offset,
                y_offset: -25.25 + offset * 2.0,
            },
            None,
        ));
        glyph.anchors.push(Anchor::new(
            200.5 + offset,
            700.25 + offset * 2.0,
            Some(Name::new("top").unwrap()),
            None,
            None,
        ));
        glyph.anchors.push(Anchor::new(
            150.25 + offset,
            -20.5 + offset * 2.0,
            Some(Name::new("bottom").unwrap()),
            None,
            None,
        ));
        glyph
    }

    fn hyper_glyph(offset: f64) -> Glyph {
        let mut glyph = Glyph::new("hyper");
        glyph.contours.push(Contour::new(
            vec![
                ContourPoint::new(0.0 + offset, 0.0, PointType::Curve, true, None, None),
                ContourPoint::new(100.0 + offset, 200.0, PointType::Curve, true, None, None),
                ContourPoint::new(200.0 + offset, 0.0, PointType::Line, false, None, None),
            ],
            Some(norad::Identifier::new("hyper-test").unwrap()),
        ));
        glyph
    }

    #[test]
    fn canonical_interpolation_retains_default_structure_and_exact_values() {
        let base_id = LayerId {
            source: SourceId(0),
            name: "public.default".into(),
        };
        let other_id = LayerId {
            source: SourceId(1),
            name: "public.default".into(),
        };
        let (base_layer, base_preserved) =
            crate::font::babelfont::layer_from_ufo(&glyph(0.0), &base_id, true);
        let mut other = glyph(100.0);
        other.anchors.reverse();
        let (other_layer, other_preserved) =
            crate::font::babelfont::layer_from_ufo(&other, &other_id, true);
        let base = LayerView::new(&base_layer, &base_preserved);
        let other = LayerView::new(&other_layer, &other_preserved);
        let mut result = interpolate_layers(
            &[base, other],
            &[location(0.0), location(1.0)],
            &location(0.5),
        )
        .unwrap();

        assert_eq!(result.glyph_name, "interpolated");
        assert_eq!(result.width, 550.123_456_789);
        assert_eq!(result.height, 1_000.987_654_321);
        assert_eq!(result.codepoints, ['I']);
        assert_eq!(result.note.as_deref(), Some("source 0"));
        assert!(matches!(
            result.shapes.first(),
            Some(InterpolatedShape::Contour(_))
        ));
        assert!(matches!(
            result.shapes.get(1),
            Some(InterpolatedShape::Component(_))
        ));
        let contours: Vec<_> = result.contours().collect();
        let components: Vec<_> = result.components().collect();
        assert_eq!(contours[0].id, base.contours().next().unwrap().id());
        assert_eq!(
            contours[0].points[0].id,
            base.contours()
                .next()
                .unwrap()
                .points()
                .next()
                .unwrap()
                .id()
        );
        assert_eq!(contours[0].points[0].point_type, LayerPointType::Move);
        assert!(contours[0].points[0].smooth);
        assert_eq!(contours[0].points[0].name.as_deref(), Some("origin"));
        assert_eq!(contours[0].points[0].position, (60.25, 120.5).into());
        assert_eq!(result.anchors[0].name, "top");
        assert_eq!(result.anchors[0].position, (250.5, 800.25).into());
        assert_eq!(result.anchors[1].name, "bottom");
        assert_eq!(result.anchors[1].position, (200.25, 79.5).into());
        assert_eq!(
            components[0].transform.as_coeffs(),
            [1.05, 0.225, -0.125, 1.041_666_666_666_666_5, 62.5, 74.75,]
        );
        assert_eq!(components[0].id, base.components().next().unwrap().id());
        assert_eq!(components[0].reference, "base");
        assert_eq!(result.anchors[0].id, base.anchors().next().unwrap().id());

        result.point_at_mut(0, 0).unwrap().position = (33.25, 44.75).into();
        let projected =
            crate::font::persistence::ufo_codec::encode_interpolated(&result, base).unwrap();
        assert_eq!(
            (
                projected.contours[0].points[0].x,
                projected.contours[0].points[0].y
            ),
            (33.25, 44.75)
        );
    }

    #[test]
    fn canonical_interpolation_rejects_incompatible_roles_and_locations() {
        let base_id = LayerId {
            source: SourceId(0),
            name: "public.default".into(),
        };
        let other_id = LayerId {
            source: SourceId(1),
            name: "public.default".into(),
        };
        let base_glyph = glyph(0.0);
        let mut incompatible = glyph(100.0);
        incompatible.contours[0].points[1].typ = PointType::Line;
        let (base_layer, base_preserved) =
            crate::font::babelfont::layer_from_ufo(&base_glyph, &base_id, true);
        let (other_layer, other_preserved) =
            crate::font::babelfont::layer_from_ufo(&incompatible, &other_id, true);
        let layers = [
            LayerView::new(&base_layer, &base_preserved),
            LayerView::new(&other_layer, &other_preserved),
        ];

        assert!(
            interpolate_layers(&layers, &[location(0.0), location(1.0)], &location(0.5))
                .unwrap_err()
                .contains("incompatible")
        );
        assert!(
            interpolate_layers(&[layers[0]], &[location(0.0)], &location(f64::NAN))
                .unwrap_err()
                .contains("finite")
        );
    }

    #[test]
    fn canonical_interpolated_path_preserves_hyperbezier_rendering() {
        let base_id = LayerId {
            source: SourceId(0),
            name: "public.default".into(),
        };
        let other_id = LayerId {
            source: SourceId(1),
            name: "public.default".into(),
        };
        let (base_layer, base_preserved) =
            crate::font::babelfont::layer_from_ufo(&hyper_glyph(0.0), &base_id, true);
        let (other_layer, other_preserved) =
            crate::font::babelfont::layer_from_ufo(&hyper_glyph(50.0), &other_id, true);
        let base = LayerView::new(&base_layer, &base_preserved);
        let result = interpolate_layers(
            &[base, LayerView::new(&other_layer, &other_preserved)],
            &[location(0.0), location(1.0)],
            &location(0.5),
        )
        .unwrap();
        let projected =
            crate::font::persistence::ufo_codec::encode_interpolated(&result, base).unwrap();

        assert_eq!(
            result.contours_to_bezpath(),
            crate::testing::ufo_oracle::contours_to_bezpath(&projected)
        );
    }
}
