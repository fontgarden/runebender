// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Font outline contours → kurbo `BezPath`, shared by all Runebender editors.
//!
//! Every entry point reads canonical document layers.
//! The historical UFO conversions used as test oracles are in `crate::testing::ufo_oracle`.

use std::collections::BTreeMap;

use kurbo::{Affine, BezPath, Point};

use crate::font::{ComponentView, ContourView, LayerPointType, LayerShapeView, LayerView};
use crate::outline::drawing::{self, DrawingContour};

/// Render a validated, detached drawing without installing it in a font.
pub fn drawing_contours_to_bezpath(contours: &[DrawingContour]) -> Result<BezPath, String> {
    drawing::validate(contours)?;
    let mut path = BezPath::new();
    for contour in contours {
        append_canonical_points(
            &mut path,
            contour.points.iter().map(|point| {
                (
                    Point::new(point.x, point.y),
                    LayerPointType::from(point.kind),
                )
            }),
            contour.points[0].kind != drawing::DrawingPointType::Move,
        );
    }
    Ok(path)
}

#[cfg(test)]
mod detached_drawing_tests {
    use super::*;
    use kurbo::Shape as _;
    use serde_json::json;

    #[test]
    fn previews_closed_drawing_without_a_font() {
        let contours: Vec<DrawingContour> = serde_json::from_value(json!([{
            "points": [
                {"x": 10.0, "y": 20.0, "type": "line"},
                {"x": 110.0, "y": 20.0, "type": "line"},
                {"x": 110.0, "y": 120.0, "type": "line"},
                {"x": 10.0, "y": 120.0, "type": "line"}
            ]
        }]))
        .unwrap();
        let path = drawing_contours_to_bezpath(&contours).unwrap();
        assert_eq!(
            path.bounding_box(),
            kurbo::Rect::new(10.0, 20.0, 110.0, 120.0)
        );
        assert!(matches!(
            path.elements().last(),
            Some(kurbo::PathEl::ClosePath)
        ));
    }

    #[test]
    fn rejects_invalid_detached_drawing() {
        let contours: Vec<DrawingContour> = serde_json::from_value(json!([{
            "points": [
                {"x": 10.0, "y": 20.0, "type": "move"},
                {"x": 20.0, "y": 30.0, "type": "offcurve"}
            ]
        }]))
        .unwrap();
        assert!(drawing_contours_to_bezpath(&contours).is_err());
    }
}

/// Why canonical component resolution could not produce an outline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComponentResolveError {
    /// A referenced glyph has no layer in the caller's resolution context.
    Missing(String),
    /// A component graph refers back to a glyph already being resolved.
    Cycle(Vec<String>),
    /// A component graph exceeded the defensive recursion limit.
    TooDeep,
    /// A component transform produced a coordinate outside the finite range.
    NonFinite,
}

impl std::fmt::Display for ComponentResolveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(name) => write!(formatter, "missing component base {name}"),
            Self::Cycle(names) => write!(formatter, "component cycle: {}", names.join(" -> ")),
            Self::TooDeep => formatter.write_str("component graph exceeds 64 layers"),
            Self::NonFinite => {
                formatter.write_str("component transform produced nonfinite geometry")
            }
        }
    }
}

impl std::error::Error for ComponentResolveError {}

/// Round a design-space value to whole units.
///
/// Coordinates in a font, and the distances between them, are a few
/// thousand units, so nothing here can leave `i64`. NaN rounds to
/// zero rather than to an arbitrary integer.
pub fn round_units(value: f64) -> i64 {
    if value.is_nan() {
        return 0;
    }
    let clamped = value.round().clamp(i64::MIN as f64, i64::MAX as f64);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped to the range of i64 on the line above"
    )]
    {
        clamped as i64
    }
}

/// Blend drawn outlines with one weight each, point by point.
///
/// `None` when the outlines do not have the same sequence of path elements, which is the case
/// when their contours do not interpolate.
/// With translations as the only varying part of component transforms, this equals the drawing
/// of the interpolated layer, because a drawn point is a linear function of the source values.
/// A hyperbezier contour is blended after its spline solver ran in each source, which is close
/// to, but not the same as, solving the interpolated points.
pub fn blend_paths(paths: &[&BezPath], weights: &[f64]) -> Option<BezPath> {
    use kurbo::PathEl;
    let first = paths.first()?;
    if paths.len() != weights.len()
        || paths
            .iter()
            .any(|path| path.elements().len() != first.elements().len())
    {
        return None;
    }
    let blend = |index: usize, point: usize| -> Point {
        let mut sum = kurbo::Vec2::ZERO;
        for (path, weight) in paths.iter().zip(weights) {
            let at = match path.elements()[index] {
                PathEl::MoveTo(a) | PathEl::LineTo(a) => [a, a, a],
                PathEl::QuadTo(a, b) => [a, b, b],
                PathEl::CurveTo(a, b, c) => [a, b, c],
                PathEl::ClosePath => [Point::ZERO; 3],
            };
            sum += at[point].to_vec2() * *weight;
        }
        sum.to_point()
    };
    let mut out = BezPath::new();
    for (index, element) in first.elements().iter().enumerate() {
        let kind = std::mem::discriminant(element);
        if paths
            .iter()
            .any(|path| std::mem::discriminant(&path.elements()[index]) != kind)
        {
            return None;
        }
        out.push(match element {
            PathEl::MoveTo(_) => PathEl::MoveTo(blend(index, 0)),
            PathEl::LineTo(_) => PathEl::LineTo(blend(index, 0)),
            PathEl::QuadTo(..) => PathEl::QuadTo(blend(index, 0), blend(index, 1)),
            PathEl::CurveTo(..) => {
                PathEl::CurveTo(blend(index, 0), blend(index, 1), blend(index, 2))
            }
            PathEl::ClosePath => PathEl::ClosePath,
        });
    }
    Some(out)
}

#[cfg(test)]
#[test]
fn blended_paths_are_weighted_point_by_point() {
    let mut a = BezPath::new();
    a.move_to((0.0, 0.0));
    a.curve_to((10.0, 0.0), (20.0, 10.0), (20.0, 20.0));
    a.close_path();
    let mut b = BezPath::new();
    b.move_to((100.0, 0.0));
    b.curve_to((110.0, 0.0), (120.0, 30.0), (120.0, 40.0));
    b.close_path();
    let mid = blend_paths(&[&a, &b], &[0.5, 0.5]).unwrap();
    let mut expected = BezPath::new();
    expected.move_to((50.0, 0.0));
    expected.curve_to((60.0, 0.0), (70.0, 20.0), (70.0, 30.0));
    expected.close_path();
    assert_eq!(mid, expected);
    let mut other = BezPath::new();
    other.move_to((0.0, 0.0));
    other.line_to((1.0, 1.0));
    other.close_path();
    assert!(blend_paths(&[&a, &other], &[0.5, 0.5]).is_none());
}

/// The integer key a point is found by when a rebuilt contour looks
/// up the flags of the point it came from.
pub fn point_key(x: f64, y: f64) -> (i64, i64) {
    (round_units(x), round_units(y))
}

/// Convert one canonical document layer's contours without constructing a UFO glyph.
///
/// Hyperbezier contours use their spline solver; ordinary cubic and quadratic contours use their
/// point types directly.
pub fn ordinary_layer_contours_to_bezpath(layer: LayerView<'_>) -> BezPath {
    let mut path = BezPath::new();
    for contour in layer.contours() {
        path.extend(ordinary_contour_to_bezpath(contour));
    }
    path
}

/// Convert one canonical contour without constructing a UFO contour.
pub fn ordinary_contour_to_bezpath(contour: ContourView<'_>) -> BezPath {
    let mut path = BezPath::new();
    append_document_contour(&mut path, contour);
    path
}

/// Convert an ordinary canonical layer with recursively resolved components.
///
/// `resolve` selects the layer used for each component base in the caller's source context.
/// Missing references and cycles are errors rather than silently omitted outlines.
/// Hyperbezier contours use the canonical spline conversion; smart components and metaballs remain
/// on their dedicated paths until their typed document metadata is available here.
pub fn ordinary_layer_to_bezpath<'a>(
    layer: LayerView<'a>,
    mut resolve: impl FnMut(&str) -> Option<LayerView<'a>>,
) -> Result<BezPath, ComponentResolveError> {
    let mut path = BezPath::new();
    let mut stack = vec![layer.glyph_name().to_owned()];
    append_document_shapes(&mut path, layer, &mut resolve, &mut stack, Affine::IDENTITY)?;
    Ok(path)
}

/// Render one canonical layer with components, hyperbeziers, metaballs, smart components,
/// and live contour strokes resolved against an optional font/style default stroke.
pub fn canonical_layer_to_bezpath_with_stroke<'a>(
    layer: LayerView<'a>,
    default_stroke: Option<&crate::outline::effects::StrokeStyle>,
    mut resolve: impl FnMut(&str) -> Option<LayerView<'a>>,
    mut layers: impl FnMut(&str) -> Vec<LayerView<'a>>,
) -> Result<BezPath, ComponentResolveError> {
    let mut path = BezPath::new();
    let mut stack = vec![layer.glyph_name().to_owned()];
    append_rendered_layer(
        &mut path,
        layer,
        default_stroke,
        &mut resolve,
        &mut layers,
        &mut stack,
        Affine::IDENTITY,
    )?;
    Ok(path)
}

/// Render one canonical layer with components, hyperbeziers, metaballs and smart components.
///
/// `resolve` selects the base layer for each component in the caller's source/layer context.
/// `layers` supplies every same-source layer of a component base so smart poles can participate.
/// Missing references and cycles remain explicit errors.
pub fn canonical_layer_to_bezpath<'a>(
    layer: LayerView<'a>,
    resolve: impl FnMut(&str) -> Option<LayerView<'a>>,
    layers: impl FnMut(&str) -> Vec<LayerView<'a>>,
) -> Result<BezPath, ComponentResolveError> {
    canonical_layer_to_bezpath_with_stroke(layer, None, resolve, layers)
}

/// Render one top-level canonical component with its containing layer's smart values.
///
/// `root` is the layer that owns `component`; it supplies the component's stable smart-axis values
/// and anchors cycle detection at the containing glyph.
/// `resolve` selects component bases in the caller's source/layer context, while `layers` supplies
/// every same-source layer of a component base so smart poles can participate.
pub fn canonical_component_to_bezpath<'a>(
    root: LayerView<'a>,
    component: ComponentView<'a>,
    mut resolve: impl FnMut(&str) -> Option<LayerView<'a>>,
    mut layers: impl FnMut(&str) -> Vec<LayerView<'a>>,
) -> Result<BezPath, ComponentResolveError> {
    let mut path = BezPath::new();
    let mut stack = vec![root.glyph_name().to_owned()];
    append_rendered_component(
        &mut path,
        root,
        component,
        None,
        &mut resolve,
        &mut layers,
        &mut stack,
        Affine::IDENTITY,
    )?;
    Ok(path)
}

#[derive(Clone)]
struct SmartContour {
    points: Vec<OutlinePoint>,
    closed: bool,
}

fn canonical_smart_contours(
    parent: LayerView<'_>,
    component: ComponentView<'_>,
    base: LayerView<'_>,
    candidates: &[LayerView<'_>],
) -> Option<Vec<SmartContour>> {
    let axes = base.smart_component_axes()?;
    let values: BTreeMap<_, _> = axes
        .axes()
        .iter()
        .filter_map(|axis| {
            parent
                .smart_component_value(component.id(), axis.name())
                .map(|value| (axis.name().to_owned(), value))
        })
        .collect();
    if values.is_empty() {
        return None;
    }
    let base_contours: Vec<_> = base.contours().collect();
    let flat = |layer: LayerView<'_>| -> Option<Vec<(f64, f64)>> {
        let contours: Vec<_> = layer.contours().collect();
        if contours.len() != base_contours.len() {
            return None;
        }
        let mut coords = Vec::new();
        for (base, candidate) in base_contours.iter().zip(contours) {
            if base.points().count() != candidate.points().count() {
                return None;
            }
            coords.extend(
                candidate
                    .points()
                    .map(|point| (point.position().x, point.position().y)),
            );
        }
        Some(coords)
    };
    let default_coords = flat(base)?;
    let mut poles = Vec::new();
    for candidate in candidates {
        let Some(pole) = candidate.smart_component_pole() else {
            continue;
        };
        if let Some(location) = pole.normalized_location(axes) {
            poles.push((location, flat(*candidate)?));
        }
    }
    let coords = axes.interpolate(&values, default_coords, poles)?;
    let mut cursor = 0;
    let mut contours = Vec::with_capacity(base_contours.len());
    for contour in base_contours {
        let points = contour
            .points()
            .map(|point| {
                let (x, y) = coords[cursor];
                cursor += 1;
                OutlinePoint {
                    position: Point::new(x, y),
                    kind: point.point_type(),
                }
            })
            .collect();
        contours.push(SmartContour {
            points,
            closed: contour.is_closed(),
        });
    }
    Some(contours)
}

#[derive(Clone, Copy)]
struct OutlinePoint {
    position: Point,
    kind: LayerPointType,
}

fn append_document_contour(path: &mut BezPath, contour: ContourView<'_>) {
    if contour.is_hyper() {
        use crate::outline::path::hyper_model::{Contour, ContourPoint, PointType};
        let closed = contour.is_closed();
        let contour = Contour {
            points: contour
                .points()
                .enumerate()
                .map(|(index, point)| ContourPoint {
                    x: point.position().x,
                    y: point.position().y,
                    smooth: point.is_smooth(),
                    point_type: match point.point_type() {
                        // The hyperbezier conversion reads an open contour from a leading move.
                        _ if index == 0 && !closed => PointType::Move,
                        LayerPointType::Move | LayerPointType::Curve => PointType::Hyper,
                        LayerPointType::Line => PointType::HyperCorner,
                        LayerPointType::OffCurve => PointType::OffCurve,
                        LayerPointType::QCurve => PointType::QCurve,
                    },
                })
                .collect(),
        };
        crate::outline::path::Path::from_contour(&contour).append_to_bezpath(path);
        return;
    }
    let points: Vec<_> = contour
        .points()
        .map(|point| OutlinePoint {
            position: point.position(),
            kind: point.point_type(),
        })
        .collect();
    append_points(path, &points, contour.is_closed());
}

/// Append canonical points of one contour, expanding implied quadratic on-curves.
pub(crate) fn append_canonical_points(
    path: &mut BezPath,
    points: impl IntoIterator<Item = (Point, LayerPointType)>,
    closed: bool,
) {
    let points = points
        .into_iter()
        .map(|(position, kind)| OutlinePoint { position, kind })
        .collect::<Vec<_>>();
    append_points(path, &points, closed);
}

fn append_rendered_layer<'a>(
    path: &mut BezPath,
    layer: LayerView<'a>,
    default_stroke: Option<&crate::outline::effects::StrokeStyle>,
    resolve: &mut impl FnMut(&str) -> Option<LayerView<'a>>,
    layers: &mut impl FnMut(&str) -> Vec<LayerView<'a>>,
    stack: &mut Vec<String>,
    transform: Affine,
) -> Result<(), ComponentResolveError> {
    let by_index = layer.resolved_contour_strokes(default_stroke);
    if by_index.is_empty() {
        for contour in layer.contours() {
            let mut contour_path = BezPath::new();
            append_document_contour(&mut contour_path, contour);
            append_transformed_path(path, transform, contour_path)?;
        }
    } else {
        let raw: Vec<(BezPath, Option<crate::outline::effects::StrokeStyle>)> = layer
            .contours()
            .enumerate()
            .map(|(index, contour)| {
                let mut contour_path = BezPath::new();
                append_document_contour(&mut contour_path, contour);
                (contour_path, by_index.get(&index).copied())
            })
            .collect();
        let refs: Vec<(&BezPath, Option<&crate::outline::effects::StrokeStyle>)> = raw
            .iter()
            .map(|(contour_path, style)| (contour_path, style.as_ref()))
            .collect();
        let expanded = crate::outline::effects::expand_and_merge_strokes(&refs, false);
        append_transformed_path(path, transform, expanded)?;
    }
    append_document_metaballs(path, layer, transform)?;
    append_rendered_components(
        path,
        layer,
        default_stroke,
        resolve,
        layers,
        stack,
        transform,
    )
}

fn append_rendered_components<'a>(
    path: &mut BezPath,
    layer: LayerView<'a>,
    default_stroke: Option<&crate::outline::effects::StrokeStyle>,
    resolve: &mut impl FnMut(&str) -> Option<LayerView<'a>>,
    layers: &mut impl FnMut(&str) -> Vec<LayerView<'a>>,
    stack: &mut Vec<String>,
    transform: Affine,
) -> Result<(), ComponentResolveError> {
    for component in layer.components() {
        append_rendered_component(
            path,
            layer,
            component,
            default_stroke,
            resolve,
            layers,
            stack,
            transform,
        )?;
    }
    Ok(())
}

fn append_rendered_component<'a>(
    path: &mut BezPath,
    parent: LayerView<'a>,
    component: ComponentView<'a>,
    default_stroke: Option<&crate::outline::effects::StrokeStyle>,
    resolve: &mut impl FnMut(&str) -> Option<LayerView<'a>>,
    layers: &mut impl FnMut(&str) -> Vec<LayerView<'a>>,
    stack: &mut Vec<String>,
    transform: Affine,
) -> Result<(), ComponentResolveError> {
    let name = component.reference();
    let combined = transform * component.transform();
    let base = resolve(name);
    enter_component(
        stack,
        name,
        base,
        finite_transform(combined),
        |base, stack| {
            let candidates = layers(name);
            match canonical_smart_contours(parent, component, base, &candidates) {
                Some(contours) => {
                    for contour in contours {
                        let mut contour_path = BezPath::new();
                        append_points(&mut contour_path, &contour.points, contour.closed);
                        append_transformed_path(path, combined, contour_path)?;
                    }
                    append_document_metaballs(path, base, combined)?;
                    append_rendered_components(
                        path,
                        base,
                        default_stroke,
                        resolve,
                        layers,
                        stack,
                        combined,
                    )
                }
                None => append_rendered_layer(
                    path,
                    base,
                    default_stroke,
                    resolve,
                    layers,
                    stack,
                    combined,
                ),
            }
        },
    )
}

/// The deepest chain of nested components a layer may have.
const MAX_COMPONENT_DEPTH: usize = 64;

/// Enter one component reference and visit its base layer with the reference on `stack`.
///
/// `stack` holds the glyph names being resolved, outermost first, and `base` is the caller's
/// resolution of `name`.
/// The checks run in a fixed order: a name already on the stack is a cycle, an unresolved base is
/// missing, then the caller's `ready` result applies, then a stack deeper than
/// `MAX_COMPONENT_DEPTH` is too deep.
pub(crate) fn enter_component<'a, T>(
    stack: &mut Vec<String>,
    name: &str,
    base: Option<LayerView<'a>>,
    ready: Result<(), ComponentResolveError>,
    visit: impl FnOnce(LayerView<'a>, &mut Vec<String>) -> Result<T, ComponentResolveError>,
) -> Result<T, ComponentResolveError> {
    if let Some(start) = stack.iter().position(|entry| entry == name) {
        let mut cycle = stack[start..].to_vec();
        cycle.push(name.to_owned());
        return Err(ComponentResolveError::Cycle(cycle));
    }
    let base = base.ok_or_else(|| ComponentResolveError::Missing(name.to_owned()))?;
    ready?;
    stack.push(name.to_owned());
    let result = if stack.len() > MAX_COMPONENT_DEPTH {
        Err(ComponentResolveError::TooDeep)
    } else {
        visit(base, stack)
    };
    stack.pop();
    result
}

/// Reject a component transform with a nonfinite coefficient.
fn finite_transform(transform: Affine) -> Result<(), ComponentResolveError> {
    if transform.as_coeffs().iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(ComponentResolveError::NonFinite)
    }
}

fn append_document_metaballs(
    path: &mut BezPath,
    layer: LayerView<'_>,
    transform: Affine,
) -> Result<(), ComponentResolveError> {
    let Some(preview) = (|| {
        let source = layer.metaballs().ok()?;
        let mut preview = BezPath::new();
        for group in &source.groups {
            for contour in
                super::metaballs::preview(group, super::metaballs::OutlineOptions::default())
                    .ok()?
            {
                preview.extend(contour);
            }
        }
        Some(preview)
    })() else {
        return Ok(());
    };
    append_transformed_path(path, transform, preview)
}

fn append_transformed_path(
    path: &mut BezPath,
    transform: Affine,
    source: BezPath,
) -> Result<(), ComponentResolveError> {
    let transformed = transform * source;
    if !transformed.elements().iter().all(path_element_is_finite) {
        return Err(ComponentResolveError::NonFinite);
    }
    path.extend(transformed.elements().iter().copied());
    Ok(())
}

fn append_document_shapes<'a>(
    path: &mut BezPath,
    layer: LayerView<'a>,
    resolve: &mut impl FnMut(&str) -> Option<LayerView<'a>>,
    stack: &mut Vec<String>,
    transform: Affine,
) -> Result<(), ComponentResolveError> {
    for shape in layer.shapes() {
        match shape {
            LayerShapeView::Contour(contour) => {
                let mut contour_path = BezPath::new();
                append_document_contour(&mut contour_path, contour);
                append_transformed_path(path, transform, contour_path)?;
            }
            LayerShapeView::Component(component) => {
                let name = component.reference();
                let combined = transform * component.transform();
                let base = resolve(name);
                enter_component(
                    stack,
                    name,
                    base,
                    finite_transform(combined),
                    |base, stack| append_document_shapes(path, base, resolve, stack, combined),
                )?;
            }
        }
    }
    Ok(())
}

fn path_element_is_finite(element: &kurbo::PathEl) -> bool {
    let point_is_finite = |point: &Point| point.x.is_finite() && point.y.is_finite();
    match element {
        kurbo::PathEl::MoveTo(point) | kurbo::PathEl::LineTo(point) => point_is_finite(point),
        kurbo::PathEl::QuadTo(first, second) => point_is_finite(first) && point_is_finite(second),
        kurbo::PathEl::CurveTo(first, second, third) => {
            point_is_finite(first) && point_is_finite(second) && point_is_finite(third)
        }
        kurbo::PathEl::ClosePath => true,
    }
}

fn append_points(path: &mut BezPath, points: &[OutlinePoint], closed: bool) {
    if points.is_empty() {
        return;
    }
    let Some(start_idx) = points
        .iter()
        .position(|point| point.kind != LayerPointType::OffCurve)
    else {
        if closed {
            let start = points[points.len() - 1]
                .position
                .midpoint(points[0].position);
            path.move_to(start);
            for (index, point) in points.iter().enumerate() {
                let next = points[(index + 1) % points.len()].position;
                path.quad_to(point.position, point.position.midpoint(next));
            }
            path.close_path();
        }
        return;
    };
    let rotated: Vec<_> = points[start_idx..]
        .iter()
        .chain(points[..start_idx].iter())
        .copied()
        .collect();

    path.move_to(rotated[0].position);

    let mut off_curves: Vec<Point> = Vec::with_capacity(2);
    // For a closed contour the segment list wraps around to the start
    // point; for an open one it ends at the last point.
    let n = rotated.len();
    let idx_range: Vec<usize> = if closed {
        (1..=n).map(|i| i % n).collect()
    } else {
        (1..n).collect()
    };
    for i in idx_range {
        let p = rotated[i];
        match p.kind {
            LayerPointType::OffCurve => off_curves.push(p.position),
            LayerPointType::Line | LayerPointType::Move => {
                off_curves.clear();
                path.line_to(p.position);
            }
            LayerPointType::Curve => {
                match off_curves.len() {
                    2 => path.curve_to(off_curves[0], off_curves[1], p.position),
                    1 => path.quad_to(off_curves[0], p.position),
                    _ => path.line_to(p.position),
                }
                off_curves.clear();
            }
            LayerPointType::QCurve => {
                // Expand implied on-curves between consecutive quad
                // off-curves.
                let target = p.position;
                match off_curves.len() {
                    0 => path.line_to(target),
                    1 => path.quad_to(off_curves[0], target),
                    _ => {
                        for w in 0..off_curves.len() - 1 {
                            let a = off_curves[w];
                            let b = off_curves[w + 1];
                            let mid = a.midpoint(b);
                            path.quad_to(a, mid);
                        }
                        if let Some(last) = off_curves.last() {
                            path.quad_to(*last, target);
                        }
                    }
                }
                off_curves.clear();
            }
        }
    }
    if closed {
        path.close_path();
    }
}

#[cfg(test)]
mod canonical_render_tests {
    use super::*;
    use crate::font::model::glyph_metadata::{Metaball, MetaballGroup, Metaballs};
    use crate::font::model::smart_components::{
        SMART_COMPONENT_AXES_KEY, SMART_COMPONENT_POLE_KEY, SMART_COMPONENT_VALUES_KEY,
    };
    use crate::font::project::Project;
    use crate::font::source::SourceInput;
    use crate::font::variable::{GlyphLayerAddress, LayerId, SourceId};
    use crate::formats::metadata::metaballs::write_metaballs;
    use crate::testing::ufo_oracle::{contours_to_bezpath, glyph_to_bezpath};
    use kurbo::Shape;
    use norad::{AffineTransform, Component, Name};
    use norad::{Contour, ContourPoint, Font, Glyph, PointType};

    fn rectangle(name: &str, x1: f64, y1: f64) -> Glyph {
        let mut glyph = Glyph::new(name);
        glyph.contours.push(Contour::new(
            vec![
                ContourPoint::new(0.0, 0.0, PointType::Line, false, None, None),
                ContourPoint::new(x1, 0.0, PointType::Line, false, None, None),
                ContourPoint::new(x1, y1, PointType::Line, false, None, None),
                ContourPoint::new(0.0, y1, PointType::Line, false, None, None),
            ],
            None,
        ));
        glyph
    }

    fn component(base: &str, transform: AffineTransform) -> Component {
        Component::new(Name::new(base).unwrap(), transform, None)
    }

    fn canonical_path(project: &Project, glyph: &str, layer: &LayerId) -> BezPath {
        ordinary_layer_to_bezpath(project.document_layer(glyph, layer).unwrap(), |name| {
            project.document_layer(name, layer)
        })
        .unwrap()
    }

    fn canonical_full_result(
        project: &Project,
        glyph: &str,
        selected: &LayerId,
    ) -> Result<BezPath, ComponentResolveError> {
        project.document_layer_path(&GlyphLayerAddress {
            glyph: glyph.into(),
            layer: selected.clone(),
        })
    }

    fn canonical_full_path(project: &Project, glyph: &str, selected: &LayerId) -> BezPath {
        canonical_full_result(project, glyph, selected).unwrap()
    }

    fn canonical_component_result(
        project: &Project,
        glyph: &str,
        selected: &LayerId,
        index: usize,
    ) -> Result<BezPath, ComponentResolveError> {
        let root = project.document_layer(glyph, selected).unwrap();
        let component = root.components().nth(index).unwrap();
        let default_layer = project
            .document_source(selected.source)
            .map(crate::font::project::SourceView::default_layer);
        canonical_component_to_bezpath(
            root,
            component,
            |name| {
                project.document_layer(name, selected).or_else(|| {
                    default_layer
                        .as_ref()
                        .and_then(|layer| project.document_layer(name, layer))
                })
            },
            |name| {
                project
                    .document_glyph(name)
                    .map(|glyph| {
                        glyph
                            .layer_ids()
                            .filter(|layer| layer.source == selected.source)
                            .filter_map(|layer| glyph.layer(layer))
                            .collect()
                    })
                    .unwrap_or_default()
            },
        )
    }

    fn canonical_component_path(
        project: &Project,
        glyph: &str,
        selected: &LayerId,
        index: usize,
    ) -> BezPath {
        canonical_component_result(project, glyph, selected, index).unwrap()
    }

    fn assert_path_and_bounds(actual: &BezPath, expected: &BezPath) {
        assert_eq!(actual, expected);
        assert_eq!(actual.bounding_box(), expected.bounding_box());
    }

    fn smart_axis(name: &str) -> plist::Value {
        let mut axis = plist::Dictionary::new();
        axis.insert("name".into(), plist::Value::String(name.into()));
        axis.insert("bottomValue".into(), plist::Value::Real(0.0));
        axis.insert("topValue".into(), plist::Value::Real(100.0));
        plist::Value::Dictionary(axis)
    }

    fn smart_pole(names: &[&str]) -> plist::Value {
        let mut pole = plist::Dictionary::new();
        for name in names {
            pole.insert((*name).into(), plist::Value::Integer(2_u64.into()));
        }
        plist::Value::Dictionary(pole)
    }

    fn smart_values(values: &[(&str, f64)]) -> plist::Value {
        let mut entry = plist::Dictionary::new();
        for (name, value) in values {
            entry.insert((*name).into(), plist::Value::Real(*value));
        }
        plist::Value::Array(vec![plist::Value::Dictionary(entry)])
    }

    #[test]
    fn canonical_hyperbezier_matches_the_ufo_boundary() {
        let mut glyph = Glyph::new("hyper");
        glyph.contours.push(Contour::new(
            vec![
                ContourPoint::new(0.0, 0.0, PointType::Curve, true, None, None),
                ContourPoint::new(100.0, 200.0, PointType::Curve, true, None, None),
                ContourPoint::new(200.0, 0.0, PointType::Line, false, None, None),
            ],
            Some(norad::Identifier::new("hyper-canonical-parity").unwrap()),
        ));
        let mut font = Font::default();
        font.default_layer_mut().insert_glyph(glyph.clone());
        let mut user = Glyph::new("hyper.user");
        user.components.push(component(
            "hyper",
            AffineTransform {
                x_scale: 1.25,
                xy_scale: 0.125,
                yx_scale: -0.25,
                y_scale: 0.875,
                x_offset: 37.0,
                y_offset: -19.0,
            },
        ));
        let expected = glyph_to_bezpath(&user, &font);
        font.default_layer_mut().insert_glyph(user);
        let project = Project::from_source(SourceInput::from_font(font, "Hyper.ufo".into()))
            .expect("valid source fixture");
        let id = project
            .document_source(SourceId(0))
            .expect("default source")
            .default_layer();
        let canonical = project.document_layer("hyper", &id).expect("hyper layer");

        assert_eq!(
            ordinary_layer_contours_to_bezpath(canonical),
            contours_to_bezpath(&glyph)
        );
        assert_path_and_bounds(
            &canonical_component_path(&project, "hyper.user", &id, 0),
            &expected,
        );
    }

    #[test]
    fn open_hyperbezier_contour_renders_open() {
        use kurbo::ParamCurve as _;
        let mut glyph = Glyph::new("hyper");
        glyph.contours.push(Contour::new(
            vec![
                ContourPoint::new(0.0, 0.0, PointType::Move, false, None, None),
                ContourPoint::new(100.0, 200.0, PointType::Curve, true, None, None),
                ContourPoint::new(200.0, 0.0, PointType::Curve, true, None, None),
                ContourPoint::new(300.0, 150.0, PointType::Line, false, None, None),
            ],
            Some(norad::Identifier::new("hyper-open").unwrap()),
        ));
        let mut font = Font::default();
        font.default_layer_mut().insert_glyph(glyph);
        let project = Project::from_source(SourceInput::from_font(font, "Hyper.ufo".into()))
            .expect("valid source fixture");
        let id = project
            .document_source(SourceId(0))
            .expect("default source")
            .default_layer();
        let canonical = project.document_layer("hyper", &id).expect("hyper layer");
        let contour = canonical.contours().next().expect("hyper contour");
        assert!(contour.is_hyper());
        assert!(!contour.is_closed());

        let path = ordinary_layer_contours_to_bezpath(canonical);
        assert!(
            !path
                .elements()
                .iter()
                .any(|element| matches!(element, kurbo::PathEl::ClosePath)),
            "an open hyperbezier contour must not close: {path:?}"
        );
        assert_eq!(
            path.elements().first(),
            Some(&kurbo::PathEl::MoveTo((0.0, 0.0).into()))
        );
        assert_eq!(
            path.segments().last().map(|segment| segment.end()),
            Some((300.0, 150.0).into())
        );
    }

    #[test]
    fn canonical_nested_full_affines_match_the_ufo_boundary() {
        let base = rectangle("base", 120.25, 70.75);
        let mut middle = rectangle("middle", 33.0, 44.0);
        middle.components.push(component(
            "base",
            AffineTransform {
                x_scale: 1.25,
                xy_scale: 0.375,
                yx_scale: -0.625,
                y_scale: 0.875,
                x_offset: 17.5,
                y_offset: -23.25,
            },
        ));
        let mut top = Glyph::new("top");
        top.components.push(component(
            "middle",
            AffineTransform {
                x_scale: -0.75,
                xy_scale: 0.2,
                yx_scale: 0.45,
                y_scale: 1.5,
                x_offset: 411.125,
                y_offset: 92.625,
            },
        ));
        let mut font = Font::default();
        for glyph in [base, middle, top] {
            font.default_layer_mut().insert_glyph(glyph);
        }
        let expected = glyph_to_bezpath(font.get_glyph("top").unwrap(), &font);
        let project = Project::from_source(SourceInput::from_font(font, "Affine.ufo".into()))
            .expect("valid source fixture");
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        let actual = canonical_path(&project, "top", &layer);

        assert_path_and_bounds(&actual, &expected);
        assert_path_and_bounds(
            &canonical_component_path(&project, "top", &layer, 0),
            &expected,
        );
    }

    #[test]
    fn selected_auxiliary_layer_falls_back_to_the_source_default_for_components() {
        let mut font = Font::default();
        font.default_layer_mut()
            .insert_glyph(rectangle("base", 80.0, 50.0));
        let proposal = font
            .layers
            .new_layer("com.runebender.proposal.test")
            .unwrap();
        let mut top = Glyph::new("top");
        top.components.push(component(
            "base",
            AffineTransform {
                x_scale: 0.8,
                xy_scale: 0.25,
                yx_scale: -0.1,
                y_scale: 1.2,
                x_offset: 123.0,
                y_offset: 45.0,
            },
        ));
        proposal.insert_glyph(top.clone());
        let expected = glyph_to_bezpath(&top, &font);
        let project = Project::from_source(SourceInput::from_font(font, "Overlay.ufo".into()))
            .expect("valid source fixture");
        let selected = LayerId {
            source: SourceId(0),
            name: "com.runebender.proposal.test".into(),
        };
        let actual = project
            .document_layer_path(&GlyphLayerAddress {
                glyph: "top".into(),
                layer: selected.clone(),
            })
            .unwrap();

        assert_path_and_bounds(&actual, &expected);
        assert_path_and_bounds(
            &canonical_component_path(&project, "top", &selected, 0),
            &expected,
        );
    }

    #[test]
    fn canonical_component_render_rejects_nonfinite_transforms() {
        let mut top = Glyph::new("top");
        top.components.push(component(
            "base",
            AffineTransform {
                x_scale: f64::INFINITY,
                ..AffineTransform::default()
            },
        ));
        let mut font = Font::default();
        font.default_layer_mut()
            .insert_glyph(rectangle("base", 80.0, 50.0));
        font.default_layer_mut().insert_glyph(top);
        let project = Project::from_source(SourceInput::from_font(font, "NonFinite.ufo".into()))
            .expect("valid source fixture");
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();

        assert_eq!(
            ordinary_layer_to_bezpath(project.document_layer("top", &layer).unwrap(), |name| {
                project.document_layer(name, &layer)
            }),
            Err(ComponentResolveError::NonFinite)
        );
        assert_eq!(
            canonical_component_result(&project, "top", &layer, 0),
            Err(ComponentResolveError::NonFinite)
        );
    }

    #[test]
    fn canonical_direct_and_nested_metaballs_match_the_ufo_boundary() {
        let mut blob = Glyph::new("blob");
        write_metaballs(
            &mut blob,
            &Metaballs {
                version: 2,
                groups: vec![MetaballGroup {
                    id: 1,
                    threshold: 0.5,
                    balls: vec![Metaball {
                        id: 1,
                        x: 40.0,
                        y: 55.0,
                        radius: 45.0,
                        reach: 2.0_f64.sqrt(),
                        weight: 0.5,
                    }],
                }],
            },
        )
        .unwrap();
        let mut middle = Glyph::new("middle");
        middle.components.push(component(
            "blob",
            AffineTransform {
                x_scale: 0.9,
                xy_scale: 0.2,
                yx_scale: -0.15,
                y_scale: 1.1,
                x_offset: 17.0,
                y_offset: -9.0,
            },
        ));
        let mut top = Glyph::new("top");
        top.components.push(component(
            "middle",
            AffineTransform {
                x_scale: 1.2,
                xy_scale: -0.1,
                yx_scale: 0.3,
                y_scale: 0.8,
                x_offset: 200.0,
                y_offset: 75.0,
            },
        ));
        let mut font = Font::default();
        for glyph in [blob, middle, top] {
            font.default_layer_mut().insert_glyph(glyph);
        }
        let direct_expected = glyph_to_bezpath(font.get_glyph("blob").unwrap(), &font);
        let nested_expected = glyph_to_bezpath(font.get_glyph("top").unwrap(), &font);
        let project = Project::from_source(SourceInput::from_font(font, "Metaballs.ufo".into()))
            .expect("valid source fixture");
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();

        assert_path_and_bounds(
            &canonical_full_path(&project, "blob", &layer),
            &direct_expected,
        );
        assert_path_and_bounds(
            &canonical_full_path(&project, "top", &layer),
            &nested_expected,
        );
        assert_path_and_bounds(
            &canonical_component_path(&project, "top", &layer, 0),
            &nested_expected,
        );
    }

    #[test]
    fn canonical_one_axis_smart_component_matches_the_ufo_boundary() {
        let mut part = rectangle("_part.bar", 200.0, 100.0);
        part.lib.insert(
            SMART_COMPONENT_AXES_KEY.into(),
            plist::Value::Array(vec![smart_axis("Width")]),
        );
        let mut wide = rectangle("_part.bar", 500.0, 100.0);
        wide.lib
            .insert(SMART_COMPONENT_POLE_KEY.into(), smart_pole(&["Width"]));
        let mut user = Glyph::new("smartdemo");
        user.components.push(component(
            "_part.bar",
            AffineTransform {
                x_scale: 1.1,
                xy_scale: 0.2,
                yx_scale: -0.1,
                y_scale: 0.9,
                x_offset: 31.0,
                y_offset: 17.0,
            },
        ));
        user.lib.insert(
            SMART_COMPONENT_VALUES_KEY.into(),
            smart_values(&[("Width", 50.0)]),
        );
        let mut font = Font::default();
        font.default_layer_mut().insert_glyph(part);
        font.layers
            .get_or_create_layer("proposal.smart")
            .unwrap()
            .insert_glyph(user.clone());
        font.layers
            .get_or_create_layer("part.top")
            .unwrap()
            .insert_glyph(wide);
        let expected = glyph_to_bezpath(&user, &font);
        let project = Project::from_source(SourceInput::from_font(font, "SmartOne.ufo".into()))
            .expect("valid source fixture");
        let layer = LayerId {
            source: SourceId(0),
            name: "proposal.smart".into(),
        };

        assert_path_and_bounds(
            &canonical_full_path(&project, "smartdemo", &layer),
            &expected,
        );
        assert_path_and_bounds(
            &canonical_component_path(&project, "smartdemo", &layer, 0),
            &expected,
        );
    }

    #[test]
    fn varc_outline_matches_live_smart_component_geometry() {
        assert_varc_outline(false, 50.0, 350.0);
        assert_varc_outline(true, -25.0, 150.0);
    }

    fn assert_varc_outline(bipolar: bool, placement: f64, width: f64) {
        use crate::font::compiler::{CompiledFont, ExportCompileOptions};
        use skrifa::raw::TableProvider as _;
        let mut part = rectangle("part", 200.0, 100.0);
        let mut axis = smart_axis("Width");
        if bipolar {
            let bounds = axis.as_dictionary_mut().unwrap();
            bounds.insert("bottomValue".into(), (-100.0).into());
            bounds.insert("defaultValue".into(), 0.0.into());
        }
        part.lib.insert(
            SMART_COMPONENT_AXES_KEY.into(),
            plist::Value::Array(vec![axis]),
        );
        let mut wide = rectangle("part", 500.0, 100.0);
        wide.lib
            .insert(SMART_COMPONENT_POLE_KEY.into(), smart_pole(&["Width"]));
        let mut user = Glyph::new("composite");
        user.width = 600.0;
        let mut placed = component(
            "part",
            AffineTransform {
                x_offset: 31.0,
                y_offset: if bipolar { -3.0 } else { 17.0 },
                y_scale: if bipolar { 2.0 } else { 1.0 },
                ..Default::default()
            },
        );
        if bipolar {
            crate::formats::metadata::lib_keys::write_fontra_component(
                &mut placed,
                &serde_json::json!({
                    "name": "part",
                    "transformation": {"tCenterX":24,"tCenterY":20,"scaleY":2,"translateX":31,"translateY":17}
                }),
            );
        }
        user.components.push(placed);
        user.lib.insert(
            SMART_COMPONENT_VALUES_KEY.into(),
            smart_values(&[("Width", placement)]),
        );
        let mut font = Font::default();
        font.default_layer_mut().insert_glyph(part);
        font.default_layer_mut().insert_glyph(user);
        font.layers.new_layer("wide").unwrap().insert_glyph(wide);
        if bipolar {
            let mut mid = rectangle("part", 100.0, 100.0);
            let mut location = plist::Dictionary::new();
            let mut at = plist::Dictionary::new();
            at.insert("coordinate".into(), (-50.0).into());
            location.insert("Width".into(), at.into());
            mid.lib
                .insert(SMART_COMPONENT_POLE_KEY.into(), location.into());
            font.layers.new_layer("narrow").unwrap().insert_glyph(mid);
        }
        let project = Project::from_source(SourceInput::from_font(
            font,
            "VariableComponents.ufo".into(),
        ))
        .unwrap();
        let layer = project.document_sources().next().unwrap().default_layer();
        let expected = canonical_full_path(&project, "composite", &layer);
        let flat = CompiledFont::export(
            project.babelfont_snapshot().unwrap(),
            ExportCompileOptions::default(),
        )
        .unwrap();
        assert!(skrifa::FontRef::new(&flat.bytes).unwrap().varc().is_err());
        assert_eq!(
            flat.outline("composite", &[])
                .unwrap()
                .unwrap()
                .bounding_box(),
            expected.bounding_box()
        );
        let exported = CompiledFont::export(
            project.babelfont_snapshot().unwrap(),
            ExportCompileOptions {
                produce_varc_table: true,
                ..ExportCompileOptions::default()
            },
        )
        .unwrap();
        let raw = skrifa::FontRef::new(&exported.bytes).unwrap();
        let varc = raw.varc().unwrap();
        let glyph = varc.glyph(0).unwrap();
        let part = glyph.components().next().unwrap().unwrap();
        assert!(
            part.flags()
                .contains(skrifa::raw::tables::varc::VarcFlags::RESET_UNSPECIFIED_AXES)
        );
        if bipolar {
            assert_eq!(part.transform().center_x(), 24.0);
            assert_eq!(part.transform().center_y(), 20.0);
        }
        let actual = exported.outline("composite", &[]).unwrap().unwrap();
        assert_eq!(actual.bounding_box(), expected.bounding_box());
        assert_eq!(actual.bounding_box().width(), width);
        // TrueType can reverse a contour or choose a different start point.
        for point in [
            Point::new(50.0, 50.0),
            Point::new(350.0, 90.0),
            Point::new(400.0, 90.0),
        ] {
            assert_eq!(actual.winding(point).abs(), expected.winding(point).abs());
        }
    }

    #[test]
    fn canonical_two_axis_smart_component_matches_the_ufo_boundary() {
        let mut part = rectangle("_part.box", 100.0, 100.0);
        part.lib.insert(
            SMART_COMPONENT_AXES_KEY.into(),
            plist::Value::Array(vec![smart_axis("Width"), smart_axis("Height")]),
        );
        let mut font = Font::default();
        font.default_layer_mut().insert_glyph(part);
        for (layer, width, height, tops) in [
            ("box.w", 400.0, 100.0, vec!["Width"]),
            ("box.h", 100.0, 300.0, vec!["Height"]),
            ("box.wh", 500.0, 350.0, vec!["Width", "Height"]),
        ] {
            let mut pole = rectangle("_part.box", width, height);
            pole.lib
                .insert(SMART_COMPONENT_POLE_KEY.into(), smart_pole(&tops));
            font.layers
                .get_or_create_layer(layer)
                .unwrap()
                .insert_glyph(pole);
        }
        let mut user = Glyph::new("boxdemo");
        user.components
            .push(component("_part.box", AffineTransform::default()));
        user.lib.insert(
            SMART_COMPONENT_VALUES_KEY.into(),
            smart_values(&[("Width", 50.0), ("Height", 50.0)]),
        );
        font.default_layer_mut().insert_glyph(user);
        let expected = glyph_to_bezpath(font.get_glyph("boxdemo").unwrap(), &font);
        let project = Project::from_source(SourceInput::from_font(font, "SmartTwo.ufo".into()))
            .expect("valid source fixture");
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();

        assert_path_and_bounds(&canonical_full_path(&project, "boxdemo", &layer), &expected);
    }

    #[test]
    fn canonical_smart_component_chain_obeys_the_ordinary_depth_limit() {
        let mut font = Font::default();
        for index in 0..=65 {
            let name = format!("smart-{index}");
            let mut glyph = rectangle(&name, 100.0, 100.0);
            if index != 0 {
                glyph.lib.insert(
                    SMART_COMPONENT_AXES_KEY.into(),
                    plist::Value::Array(vec![smart_axis("Width")]),
                );
                let mut pole = rectangle(&name, 200.0, 100.0);
                pole.lib
                    .insert(SMART_COMPONENT_POLE_KEY.into(), smart_pole(&["Width"]));
                font.layers
                    .get_or_create_layer("smart.top")
                    .unwrap()
                    .insert_glyph(pole);
            }
            if index < 65 {
                glyph.components.push(component(
                    &format!("smart-{}", index + 1),
                    AffineTransform::default(),
                ));
                glyph.lib.insert(
                    SMART_COMPONENT_VALUES_KEY.into(),
                    smart_values(&[("Width", 50.0)]),
                );
            }
            font.default_layer_mut().insert_glyph(glyph);
        }
        let project = Project::from_source(SourceInput::from_font(font, "SmartDepth.ufo".into()))
            .expect("valid source fixture");
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        let ordinary =
            ordinary_layer_to_bezpath(project.document_layer("smart-0", &layer).unwrap(), |name| {
                project.document_layer(name, &layer)
            });
        let rendered = canonical_full_result(&project, "smart-0", &layer);
        let component = canonical_component_result(&project, "smart-0", &layer, 0);

        assert_eq!(ordinary, Err(ComponentResolveError::TooDeep));
        assert_eq!(rendered, Err(ComponentResolveError::TooDeep));
        assert_eq!(component, Err(ComponentResolveError::TooDeep));
    }

    #[test]
    fn canonical_component_render_reports_a_cycle_through_its_root() {
        let mut top = Glyph::new("top");
        top.components
            .push(component("top", AffineTransform::default()));
        let mut font = Font::default();
        font.default_layer_mut().insert_glyph(top);
        let project = Project::from_source(SourceInput::from_font(font, "Cycle.ufo".into()))
            .expect("valid source fixture");
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();

        assert_eq!(
            canonical_component_result(&project, "top", &layer, 0),
            Err(ComponentResolveError::Cycle(vec![
                "top".into(),
                "top".into()
            ]))
        );
    }
}

#[cfg(test)]
mod smart_component_tests {
    use crate::font::project::{Project, SourceInput};
    use crate::font::variable::{GlyphLayerAddress, SourceId};
    use kurbo::{BezPath, Shape as _};
    use norad::{Font, Glyph};

    /// Render one glyph of the font's default layer through the canonical document.
    fn rendered(font: &Font, glyph: &str) -> BezPath {
        let project =
            Project::from_source(SourceInput::from_font(font.clone(), "Smart.ufo".into()))
                .expect("valid source fixture");
        let layer = project
            .document_source(SourceId(0))
            .expect("default source")
            .default_layer();
        project
            .document_layer_path(&GlyphLayerAddress {
                glyph: glyph.into(),
                layer,
            })
            .expect("renders")
    }

    #[test]
    fn smart_component_interpolates_between_poles() {
        use norad::{Contour, ContourPoint, PointType};
        let square = |x1: f64| {
            Contour::new(
                [(100.0, 0.0), (x1, 0.0), (x1, 600.0), (100.0, 600.0)]
                    .iter()
                    .map(|&(x, y)| ContourPoint::new(x, y, PointType::Line, false, None, None))
                    .collect(),
                None,
            )
        };
        let mut font = Font::default();
        // The part: narrow default (bottom pole), wide top-pole layer.
        let mut part = Glyph::new("_part.bar");
        part.contours = vec![square(200.0)];
        let mut axes = plist::Dictionary::new();
        axes.insert("name".into(), plist::Value::String("Width".into()));
        axes.insert("bottomValue".into(), plist::Value::Real(0.0));
        axes.insert("topValue".into(), plist::Value::Real(100.0));
        part.lib.insert(
            "com.schriftgestaltung.Glyphs.smartComponentAxes".into(),
            plist::Value::Array(vec![plist::Value::Dictionary(axes)]),
        );
        font.default_layer_mut().insert_glyph(part);
        let mut wide = Glyph::new("_part.bar");
        wide.contours = vec![square(500.0)];
        let mut pole = plist::Dictionary::new();
        pole.insert("Width".into(), plist::Value::Integer(2_u64.into()));
        wide.lib.insert(
            "com.runebender.partSelection".into(),
            plist::Value::Dictionary(pole),
        );
        font.layers
            .get_or_create_layer("part.top")
            .unwrap()
            .insert_glyph(wide);
        // The user glyph places the part at Width 50.
        let mut user = Glyph::new("smartdemo");
        user.components.push(norad::Component::new(
            norad::Name::new("_part.bar").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        let mut values = plist::Dictionary::new();
        values.insert("Width".into(), plist::Value::Real(50.0));
        user.lib.insert(
            "com.schriftgestaltung.Glyphs.componentsSmartComponentValues".into(),
            plist::Value::Array(vec![plist::Value::Dictionary(values)]),
        );
        let mut plain = user.clone();
        font.default_layer_mut().insert_glyph(user);
        let bbox = rendered(&font, "smartdemo").bounding_box();
        // Halfway between 200 and 500.
        assert!(
            (bbox.x1 - 350.0).abs() < 1.0,
            "interpolated width: {}",
            bbox.x1
        );
        // No value -> the plain narrow base.
        plain
            .lib
            .remove("com.schriftgestaltung.Glyphs.componentsSmartComponentValues");
        font.default_layer_mut().insert_glyph(plain);
        assert!((rendered(&font, "smartdemo").bounding_box().x1 - 200.0).abs() < 1.0);
    }

    #[test]
    fn two_axis_smart_component_blends_bilinearly() {
        use norad::{Contour, ContourPoint, PointType};
        let rect = |w: f64, h: f64| {
            Contour::new(
                [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]
                    .iter()
                    .map(|&(x, y)| ContourPoint::new(x, y, PointType::Line, false, None, None))
                    .collect(),
                None,
            )
        };
        let axis = |name: &str| {
            let mut d = plist::Dictionary::new();
            d.insert("name".into(), plist::Value::String(name.into()));
            d.insert("bottomValue".into(), plist::Value::Real(0.0));
            d.insert("topValue".into(), plist::Value::Real(100.0));
            plist::Value::Dictionary(d)
        };
        let pole = |tops: &[&str]| {
            let mut d = plist::Dictionary::new();
            for name in tops {
                d.insert((*name).into(), plist::Value::Integer(2_u64.into()));
            }
            plist::Value::Dictionary(d)
        };
        let mut font = Font::default();
        // Default 100x100; Width top 400x100; Height top 100x300;
        // corner 500x350 (more than additive, so the corner delta
        // is what proves bilinear).
        let mut part = Glyph::new("_part.box");
        part.contours = vec![rect(100.0, 100.0)];
        part.lib.insert(
            "com.schriftgestaltung.Glyphs.smartComponentAxes".into(),
            plist::Value::Array(vec![axis("Width"), axis("Height")]),
        );
        font.default_layer_mut().insert_glyph(part);
        for (layer, w, h, tops) in [
            ("box.w", 400.0, 100.0, vec!["Width"]),
            ("box.h", 100.0, 300.0, vec!["Height"]),
            ("box.wh", 500.0, 350.0, vec!["Width", "Height"]),
        ] {
            let mut g = Glyph::new("_part.box");
            g.contours = vec![rect(w, h)];
            g.lib
                .insert("com.runebender.partSelection".into(), pole(&tops));
            font.layers
                .get_or_create_layer(layer)
                .unwrap()
                .insert_glyph(g);
        }
        let mut user = Glyph::new("boxdemo");
        user.components.push(norad::Component::new(
            norad::Name::new("_part.box").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        let mut values = plist::Dictionary::new();
        values.insert("Width".into(), plist::Value::Real(50.0));
        values.insert("Height".into(), plist::Value::Real(50.0));
        user.lib.insert(
            "com.schriftgestaltung.Glyphs.componentsSmartComponentValues".into(),
            plist::Value::Array(vec![plist::Value::Dictionary(values)]),
        );
        font.default_layer_mut().insert_glyph(user);
        let bbox = rendered(&font, "boxdemo").bounding_box();
        // Bilinear at (.5,.5): w = 100 + .5*300 + .5*0 + .25*(500-400-100+100)
        //                        = 100 + 150 + 25 = 275
        //                      h = 100 + 0 + .5*200 + .25*(350-100-300+100)
        //                        = 100 + 100 + 12.5 = 212.5
        assert!((bbox.x1 - 275.0).abs() < 0.5, "w: {}", bbox.x1);
        assert!((bbox.y1 - 212.5).abs() < 0.5, "h: {}", bbox.y1);
    }
}
