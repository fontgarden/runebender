// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Outline effects: operations that produce a new shape from a contour.
//!
//! Expand a stroke, offset, extrude, roughen, apply a corner component,
//! and bolden by a learned per-point offset.
//! The geometry kernels operate on Kurbo paths; the canonical edits in `LayerEditDraft` call them.

use kurbo::{Affine, BezPath, Cap, Join, PathEl, Point, Vec2};

use crate::outline::glyph_paths::round_units;

/// Line cap style at open contour endpoints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokeCap {
    /// Flat cap terminating directly at the endpoint.
    Butt,
    /// Semicircular cap extending half the stroke width past the endpoint.
    #[default]
    Round,
    /// Flat square cap extending half the stroke width past the endpoint.
    Square,
}

impl StrokeCap {
    fn to_kurbo(self) -> Cap {
        match self {
            Self::Butt => Cap::Butt,
            Self::Round => Cap::Round,
            Self::Square => Cap::Square,
        }
    }
}

/// Corner join style between consecutive segments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokeJoin {
    /// Circular arc join around the vertex.
    #[default]
    Round,
    /// Sharp extended corner capped by `miter_limit`.
    Miter,
    /// Flat chamfered corner.
    Bevel,
}

impl StrokeJoin {
    fn to_kurbo(self) -> Join {
        match self {
            Self::Round => Join::Round,
            Self::Miter => Join::Miter,
            Self::Bevel => Join::Bevel,
        }
    }
}

/// Font-grade stroke expansion parameters supporting monoline, elliptical/calligraphic nibs,
/// inside/center/outside offset placement, independent start/end caps, joins, and overlap cleanup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeStyle {
    /// Primary horizontal nib diameter in font units.
    pub width: f64,
    /// Perpendicular nib diameter in font units (`== width` for a circular pen).
    pub height: f64,
    /// Nib rotation angle in degrees counter-clockwise.
    pub angle: f64,
    /// Offset placement relative to the centerline (`-1.0` left/inside, `0.0` center, `+1.0` right/outside).
    pub position: f64,
    /// Terminal cap at the start of an open path.
    pub start_cap: StrokeCap,
    /// Terminal cap at the end of an open path.
    pub end_cap: StrokeCap,
    /// Corner join style.
    pub join: StrokeJoin,
    /// Miter limit ratio when `join == StrokeJoin::Miter`.
    pub miter_limit: f64,
    /// Union self-intersections and clean winding via `linesweeper`.
    pub remove_overlap: bool,
    /// Round expanded coordinates to integer font units (disable for sub-unit precision icons).
    pub round_coords: bool,
    /// Curve approximation tolerance in pen units.
    pub tolerance: f64,
}

impl StrokeStyle {
    /// Circular monoline stroke with round caps and joins, rounded to integer font units.
    pub fn monoline(width: f64) -> Self {
        Self {
            width,
            height: width,
            angle: 0.0,
            position: 0.0,
            start_cap: StrokeCap::Round,
            end_cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            miter_limit: 4.0,
            remove_overlap: true,
            round_coords: true,
            tolerance: 0.25,
        }
    }

    /// High-precision circular monoline stroke tuned for UI icons (unrounded sub-unit curves).
    pub fn icon(width: f64) -> Self {
        Self {
            round_coords: false,
            tolerance: 0.08,
            ..Self::monoline(width)
        }
    }
}

fn split_subpaths(path: &BezPath) -> Vec<BezPath> {
    let mut paths = Vec::new();
    let mut current = BezPath::new();
    for element in path.elements() {
        if matches!(element, PathEl::MoveTo(_)) && !current.elements().is_empty() {
            paths.push(current);
            current = BezPath::new();
        }
        current.push(*element);
    }
    if !current.elements().is_empty() {
        paths.push(current);
    }
    paths
}

fn finish_closed_path(path: &BezPath, round_coords: bool) -> BezPath {
    let mut output = BezPath::new();
    let mut last_pt: Option<Point> = None;
    let map_pt = |pt: Point| if round_coords { pt.round() } else { pt };
    let eps = if round_coords { 0.25 } else { 1e-4 };
    for element in path.elements() {
        match *element {
            PathEl::MoveTo(point) => {
                let p = map_pt(point);
                output.move_to(p);
                last_pt = Some(p);
            }
            PathEl::LineTo(point) => {
                let p = map_pt(point);
                if last_pt.is_none_or(|prev| prev.distance(p) > eps) {
                    output.line_to(p);
                    last_pt = Some(p);
                }
            }
            PathEl::QuadTo(control, point) => {
                let c = map_pt(control);
                let p = map_pt(point);
                output.quad_to(c, p);
                last_pt = Some(p);
            }
            PathEl::CurveTo(first, second, point) => {
                let c1 = map_pt(first);
                let c2 = map_pt(second);
                let p = map_pt(point);
                output.curve_to(c1, c2, p);
                last_pt = Some(p);
            }
            PathEl::ClosePath => output.close_path(),
        }
    }
    if !output.is_empty() && !matches!(output.elements().last(), Some(PathEl::ClosePath)) {
        output.close_path();
    }
    output
}

fn rounded_closed_path(path: &BezPath) -> BezPath {
    finish_closed_path(path, true)
}

fn path_is_closed(path: &BezPath) -> bool {
    matches!(path.elements().last(), Some(PathEl::ClosePath))
}

fn union_clean_path(path: &BezPath) -> Option<BezPath> {
    if path.is_empty() {
        return Some(BezPath::new());
    }
    let result = linesweeper::binary_op(
        path,
        &BezPath::new(),
        linesweeper::FillRule::NonZero,
        linesweeper::BinaryOp::Union,
    )
    .ok()?;
    let mut combined = BezPath::new();
    for contour in result.contours() {
        combined.extend(contour.path.elements().iter().copied());
    }
    Some(combined)
}

fn offset_single_closed(path: &BezPath, delta: f64, style: &StrokeStyle) -> Option<BezPath> {
    if delta.abs() <= 1e-6 {
        return Some(path.clone());
    }
    let band_style = kurbo::Stroke::new(delta.abs() * 2.0)
        .with_join(style.join.to_kurbo())
        .with_miter_limit(style.miter_limit);
    let band = kurbo::stroke(
        path.elements().iter().copied(),
        &band_style,
        &kurbo::StrokeOpts::default(),
        style.tolerance,
    );
    let op = if delta > 0.0 {
        linesweeper::BinaryOp::Union
    } else {
        linesweeper::BinaryOp::Difference
    };
    let result = linesweeper::binary_op(path, &band, linesweeper::FillRule::NonZero, op).ok()?;
    let mut combined = BezPath::new();
    for contour in result.contours() {
        combined.extend(contour.path.elements().iter().copied());
    }
    Some(combined)
}

/// Shift an open centerline laterally by `offset` along its left unit normal.
fn offset_open_centerline(path: &BezPath, offset: f64, tolerance: f64) -> BezPath {
    if offset.abs() <= 1e-6 {
        return path.clone();
    }
    let mut out = BezPath::new();
    for seg in path.segments() {
        match seg {
            kurbo::PathSeg::Line(line) => {
                let dir = line.p1 - line.p0;
                let len = dir.hypot();
                if len <= 1e-9 {
                    continue;
                }
                let n = Vec2::new(-dir.y / len, dir.x / len) * offset;
                let p0 = line.p0 + n;
                let p1 = line.p1 + n;
                if out.is_empty() {
                    out.move_to(p0);
                } else {
                    out.line_to(p0);
                }
                out.line_to(p1);
            }
            kurbo::PathSeg::Quad(quad) => {
                let cubic = quad.raise();
                offset_cubic_safe(&mut out, cubic, offset, tolerance);
            }
            kurbo::PathSeg::Cubic(cubic) => {
                offset_cubic_safe(&mut out, cubic, offset, tolerance);
            }
        }
    }
    out
}

fn offset_cubic_safe(out: &mut BezPath, cubic: kurbo::CubicBez, offset: f64, tolerance: f64) {
    let chord = cubic.p3 - cubic.p0;
    let chord_len = chord.hypot();
    let d1 = (cubic.p1 - cubic.p0).cross(chord).abs();
    let d2 = (cubic.p2 - cubic.p0).cross(chord).abs();
    if chord_len <= 1e-9 || (d1 <= 1e-6 * chord_len && d2 <= 1e-6 * chord_len) {
        if chord_len > 1e-9 {
            let n = Vec2::new(-chord.y / chord_len, chord.x / chord_len) * offset;
            let p0 = cubic.p0 + n;
            let p1 = cubic.p3 + n;
            if out.is_empty() {
                out.move_to(p0);
            } else {
                out.line_to(p0);
            }
            out.line_to(p1);
        }
        return;
    }
    let mut fitted = BezPath::new();
    kurbo::offset::offset_cubic(cubic, offset, tolerance, &mut fitted);
    append_open_subpath(out, &fitted);
}

fn append_open_subpath(dst: &mut BezPath, src: &BezPath) {
    for el in src.elements() {
        match *el {
            PathEl::MoveTo(pt) => {
                if dst.is_empty() {
                    dst.move_to(pt);
                } else {
                    dst.line_to(pt);
                }
            }
            PathEl::ClosePath => {}
            other => dst.push(other),
        }
    }
}

/// Expand one contour path using full font-grade [`StrokeStyle`] parameters.
pub fn expand_stroke_paths_styled(path: &BezPath, style: &StrokeStyle) -> Vec<BezPath> {
    if !style.width.is_finite()
        || !style.height.is_finite()
        || !style.angle.is_finite()
        || !style.position.is_finite()
        || !style.miter_limit.is_finite()
        || style.width <= 0.0
        || style.height <= 0.0
        || path.is_empty()
    {
        return Vec::new();
    }
    let ratio = style.height / style.width;
    let is_elliptical = (ratio - 1.0).abs() > 1e-6 || style.angle.abs() > 1e-6;
    let (to_pen, from_pen) = if is_elliptical {
        let rad = style.angle.to_radians();
        let from_pen = Affine::rotate(rad) * Affine::scale_non_uniform(1.0, ratio);
        let to_pen = Affine::scale_non_uniform(1.0, 1.0 / ratio) * Affine::rotate(-rad);
        (to_pen, from_pen)
    } else {
        (Affine::IDENTITY, Affine::IDENTITY)
    };
    let pen_path = if is_elliptical {
        to_pen * path.clone()
    } else {
        path.clone()
    };
    let pos = style.position.clamp(-1.0, 1.0);
    let closed = path_is_closed(&pen_path);
    let tolerance = style.tolerance.clamp(0.01, 2.0);
    let pen_expanded = if closed && pos.abs() > 1e-6 {
        // Asymmetric inside/outside stroke on a closed contour:
        // outer = offset(d + w/2), inner = offset(d - w/2), band = outer \ inner.
        let shift = pos * (style.width * 0.5);
        let outer_delta = shift + style.width * 0.5;
        let inner_delta = shift - style.width * 0.5;
        let outer = offset_single_closed(&pen_path, outer_delta, style);
        let inner = offset_single_closed(&pen_path, inner_delta, style);
        match (outer, inner) {
            (Some(outer), Some(inner)) => linesweeper::binary_op(
                &outer,
                &inner,
                linesweeper::FillRule::NonZero,
                linesweeper::BinaryOp::Difference,
            )
            .ok()
            .map(|res| {
                let mut combined = BezPath::new();
                for contour in res.contours() {
                    combined.extend(contour.path.elements().iter().copied());
                }
                combined
            })
            .unwrap_or_else(|| {
                let kstyle = kurbo::Stroke::new(style.width)
                    .with_start_cap(style.start_cap.to_kurbo())
                    .with_end_cap(style.end_cap.to_kurbo())
                    .with_join(style.join.to_kurbo())
                    .with_miter_limit(style.miter_limit);
                kurbo::stroke(
                    pen_path.elements().iter().copied(),
                    &kstyle,
                    &kurbo::StrokeOpts::default(),
                    tolerance,
                )
            }),
            _ => BezPath::new(),
        }
    } else {
        let work_path = if !closed && pos.abs() > 1e-6 {
            offset_open_centerline(&pen_path, pos * (style.width * 0.5), tolerance)
        } else {
            pen_path
        };
        let kstyle = kurbo::Stroke::new(style.width)
            .with_start_cap(style.start_cap.to_kurbo())
            .with_end_cap(style.end_cap.to_kurbo())
            .with_join(style.join.to_kurbo())
            .with_miter_limit(style.miter_limit);
        kurbo::stroke(
            work_path.elements().iter().copied(),
            &kstyle,
            &kurbo::StrokeOpts::default(),
            tolerance,
        )
    };
    let world = if is_elliptical {
        from_pen * pen_expanded
    } else {
        pen_expanded
    };
    let cleaned = if style.remove_overlap {
        union_clean_path(&world).unwrap_or(world)
    } else {
        world
    };
    split_subpaths(&cleaned)
        .iter()
        .map(|sub| finish_closed_path(sub, style.round_coords))
        .filter(|sub| !sub.is_empty())
        .collect()
}

/// Expand all stroked contours in a mixed glyph (stroked centerlines + regular filled contours)
/// and union overlapping strokes into one clean non-overlapping [`BezPath`].
///
/// Crossing strokes with `remove_overlap = true` are merged via `linesweeper` so translucent
/// fills never exhibit double-alpha intersection blobs.
pub fn expand_and_merge_strokes(
    items: &[(&BezPath, Option<&StrokeStyle>)],
    merge_filled_with_strokes: bool,
) -> BezPath {
    let mut mergeable_strokes = BezPath::new();
    let mut unmerged_strokes = BezPath::new();
    let mut filled = BezPath::new();
    let mut round_merged = false;
    for &(path, stroke) in items {
        match stroke {
            Some(style) => {
                // Expand without per-contour union when we will run one combined union across
                // all mergeable strokes in the glyph.
                let mut per_contour = *style;
                if style.remove_overlap {
                    per_contour.remove_overlap = false;
                    per_contour.round_coords = false;
                    round_merged |= style.round_coords;
                }
                for sub in expand_stroke_paths_styled(path, &per_contour) {
                    if style.remove_overlap {
                        mergeable_strokes.extend(sub.elements().iter().copied());
                    } else {
                        unmerged_strokes.extend(sub.elements().iter().copied());
                    }
                }
            }
            None => {
                filled.extend(path.elements().iter().copied());
            }
        }
    }

    let mut out = BezPath::new();
    if merge_filled_with_strokes {
        let mut all = mergeable_strokes;
        all.extend(filled.elements().iter().copied());
        let merged = union_clean_path(&all).unwrap_or(all);
        for sub in split_subpaths(&merged) {
            let cleaned = finish_closed_path(&sub, round_merged);
            out.extend(cleaned.elements().iter().copied());
        }
        out.extend(unmerged_strokes.elements().iter().copied());
    } else {
        if !mergeable_strokes.is_empty() {
            let merged = union_clean_path(&mergeable_strokes).unwrap_or(mergeable_strokes);
            for sub in split_subpaths(&merged) {
                let cleaned = finish_closed_path(&sub, round_merged);
                out.extend(cleaned.elements().iter().copied());
            }
        }
        out.extend(unmerged_strokes.elements().iter().copied());
        out.extend(filled.elements().iter().copied());
    }
    out
}

/// Return the closed subpaths produced by stroking one path with a centered round monoline pen.
pub fn expanded_stroke_paths(path: &BezPath, width: f64) -> Vec<BezPath> {
    expand_stroke_paths_styled(path, &StrokeStyle::monoline(width))
}

/// Offset a set of paths by unioning or subtracting their stroke band.
///
/// `Some` reports a successful geometry operation, including a valid empty result.
pub fn offset_paths(paths: &[BezPath], delta: f64) -> Option<Vec<BezPath>> {
    if !delta.is_finite() || delta == 0.0 || paths.is_empty() {
        return None;
    }
    let mut combined = BezPath::new();
    let mut band = BezPath::new();
    // A miter join keeps a corner a corner. The default round join replaced each one with
    // an arc of radius `delta`.
    let style = kurbo::Stroke::new(delta.abs() * 2.0).with_join(Join::Miter);
    let opts = kurbo::StrokeOpts::default();
    for path in paths {
        band.extend(
            kurbo::stroke(path.elements().iter().copied(), &style, &opts, 0.25)
                .elements()
                .iter()
                .copied(),
        );
        combined.extend(path.elements().iter().copied());
    }
    let operation = if delta > 0.0 {
        linesweeper::BinaryOp::Union
    } else {
        linesweeper::BinaryOp::Difference
    };
    let result =
        linesweeper::binary_op(&combined, &band, linesweeper::FillRule::NonZero, operation).ok()?;
    Some(
        result
            .contours()
            .map(|contour| rounded_closed_path(&contour.path))
            .collect(),
    )
}

/// Sweep paths along an angle and return the resulting silhouette or side faces.
///
/// `Some` reports a successful geometry operation, including a valid empty result.
pub fn extruded_paths(
    paths: &[BezPath],
    offset: f64,
    angle_degrees: f64,
    keep_front: bool,
) -> Option<Vec<BezPath>> {
    if !offset.is_finite() || !angle_degrees.is_finite() || offset <= 0.0 || paths.is_empty() {
        return None;
    }
    let (sin, cos) = (-angle_degrees).to_radians().sin_cos();
    let delta = Vec2::new(offset * cos, offset * sin);
    let mut combined = BezPath::new();
    let mut front = BezPath::new();
    for path in paths {
        front.extend(path.elements().iter().copied());
        combined.extend(path.elements().iter().copied());
        combined.extend((Affine::translate(delta) * path).elements().iter().copied());
        let mut walls = BezPath::new();
        for segment in path.segments() {
            use kurbo::ParamCurve as _;
            let (a, b) = (segment.eval(0.0), segment.eval(1.0));
            let (a2, b2) = (a + delta, b + delta);
            let area = (b.x - a.x) * (b2.y - a.y) - (b2.x - a.x) * (b.y - a.y);
            let quad = if area >= 0.0 {
                [a, b, b2, a2]
            } else {
                [a, a2, b2, b]
            };
            walls.move_to(quad[0]);
            walls.line_to(quad[1]);
            walls.line_to(quad[2]);
            walls.line_to(quad[3]);
            walls.close_path();
        }
        combined.extend(walls.elements().iter().copied());
    }
    let silhouette = linesweeper::binary_op(
        &combined,
        &BezPath::new(),
        linesweeper::FillRule::NonZero,
        linesweeper::BinaryOp::Union,
    )
    .ok()?;
    let mut merged = BezPath::new();
    for contour in silhouette.contours() {
        merged.extend(contour.path.elements().iter().copied());
    }
    if keep_front {
        return Some(
            split_subpaths(&merged)
                .iter()
                .map(rounded_closed_path)
                .collect(),
        );
    }
    let result = linesweeper::binary_op(
        &merged,
        &front,
        linesweeper::FillRule::NonZero,
        linesweeper::BinaryOp::Difference,
    )
    .ok()?;
    Some(
        result
            .contours()
            .map(|contour| rounded_closed_path(&contour.path))
            .collect(),
    )
}

/// Flatten and jitter one path using a deterministic shared random state.
pub fn roughened_path(
    path: &BezPath,
    segment_length: f64,
    horizontal: f64,
    vertical: f64,
    state: &mut u64,
) -> Option<BezPath> {
    use kurbo::ParamCurve as _;
    use kurbo::ParamCurveArclen as _;

    if !segment_length.is_finite()
        || !horizontal.is_finite()
        || !vertical.is_finite()
        || segment_length < 1.0
    {
        return None;
    }
    let mut jitter = |amount: f64| {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let unit = (*state >> 11) as f64 / (1_u64 << 53) as f64;
        (unit * 2.0 - 1.0) * amount
    };
    let mut points = Vec::new();
    for segment in path.segments() {
        let length = segment.arclen(0.5);
        let steps =
            usize::try_from(round_units((length / segment_length).ceil().max(1.0))).unwrap_or(1);
        for step in 0..steps {
            let parameter = step as f64 / steps as f64;
            let point = segment.eval(parameter);
            points.push(Point::new(
                (point.x + jitter(horizontal)).round(),
                (point.y + jitter(vertical)).round(),
            ));
        }
    }
    if points.len() < 3 {
        return None;
    }
    let mut output = BezPath::new();
    output.move_to(points[0]);
    for point in &points[1..] {
        output.line_to(*point);
    }
    output.close_path();
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;

    fn square() -> BezPath {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((100.0, 0.0));
        path.line_to((100.0, 100.0));
        path.line_to((0.0, 100.0));
        path.close_path();
        path
    }

    fn bounds(paths: &[BezPath]) -> kurbo::Rect {
        paths
            .iter()
            .map(|path| path.bounding_box())
            .reduce(|a, b| a.union(b))
            .expect("at least one path")
    }

    #[test]
    fn extrude_and_roughen_transform_a_square() {
        // Extrude right-down at 30° by 40: the box grows +40·cos30 in
        // x and −40·sin30 in y, and the front face is cut away.
        let extruded = extruded_paths(&[square()], 40.0, 30.0, false).expect("extrudes");
        let bbox = bounds(&extruded);
        assert!((bbox.x1 - (100.0 + 40.0 * (30_f64).to_radians().cos())).abs() <= 2.0);
        assert!((bbox.y0 - (-40.0 * (30_f64).to_radians().sin())).abs() <= 2.0);

        // Roughen: many short jittered segments replace the four.
        let mut state = 7_u64.wrapping_mul(6364136223846793005).wrapping_add(1);
        let rough = roughened_path(&square(), 10.0, 4.0, 4.0, &mut state).expect("roughens");
        assert!(
            rough.segments().count() >= 30,
            "flattened into short segments: {}",
            rough.segments().count()
        );
        // Different seed, different rough.
        let mut other_state = 8_u64.wrapping_mul(6364136223846793005).wrapping_add(1);
        let other = roughened_path(&square(), 10.0, 4.0, 4.0, &mut other_state).expect("roughens");
        assert_ne!(rough, other);
    }

    #[test]
    fn offset_bolder_and_lighter() {
        let bolder = offset_paths(&[square()], 10.0).expect("offsets outward");
        let bbox = bounds(&bolder);
        assert!(
            (bbox.width() - 120.0).abs() <= 2.0 && (bbox.height() - 120.0).abs() <= 2.0,
            "bolder grows: {}x{}",
            bbox.width(),
            bbox.height()
        );
        // A square with sharp corners has the full area; round corners lose 86 units of it.
        let area: f64 = bolder.iter().map(|path| path.area().abs()).sum();
        assert!(
            (area - 14_400.0).abs() <= 20.0,
            "corners stay sharp: {area}"
        );
        let lighter = offset_paths(&[square()], -10.0).expect("offsets inward");
        let bbox = bounds(&lighter);
        assert!(
            (bbox.width() - 80.0).abs() <= 2.0 && (bbox.height() - 80.0).abs() <= 2.0,
            "lighter shrinks: {}x{}",
            bbox.width(),
            bbox.height()
        );
    }

    #[test]
    fn expand_stroke_makes_outlines() {
        // An open two-point skeleton line from (0,0) to (100,0).
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((100.0, 0.0));
        let outlines = expanded_stroke_paths(&line, 40.0);
        // The skeleton became a closed outline that spans the stroke:
        // 100 long plus round caps of radius 20 each side, 40 tall.
        assert_eq!(outlines.len(), 1);
        assert!(matches!(
            outlines[0].elements().last(),
            Some(PathEl::ClosePath)
        ));
        let bbox = outlines[0].bounding_box();
        assert!((bbox.height() - 40.0).abs() <= 2.0, "stroke height ~40");
        assert!((bbox.width() - 140.0).abs() <= 2.0, "length plus caps ~140");
        // Width zero and an empty path refuse.
        assert!(expanded_stroke_paths(&line, 0.0).is_empty());
        assert!(expanded_stroke_paths(&BezPath::new(), 40.0).is_empty());
    }

    #[test]
    fn styled_stroke_supports_caps_calligraphic_nib_position_and_union() {
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((100.0, 0.0));

        // Independent start (Butt) and end (Round) caps -> 100 + 20 = 120 wide, 40 tall.
        let cap_style = StrokeStyle {
            start_cap: StrokeCap::Butt,
            end_cap: StrokeCap::Round,
            ..StrokeStyle::monoline(40.0)
        };
        let cap_box = bounds(&expand_stroke_paths_styled(&line, &cap_style));
        assert!((cap_box.x0 - 0.0).abs() <= 1.0);
        assert!((cap_box.x1 - 120.0).abs() <= 1.0);
        assert!((cap_box.height() - 40.0).abs() <= 1.0);

        // Calligraphic elliptical nib (width=80, height=20, angle=0) on a horizontal line:
        // vertical thickness is 20, horizontal round caps extend 40 each side -> 180x20.
        let nib_style = StrokeStyle {
            width: 80.0,
            height: 20.0,
            angle: 0.0,
            ..StrokeStyle::monoline(80.0)
        };
        let nib_box = bounds(&expand_stroke_paths_styled(&line, &nib_style));
        assert!(
            (nib_box.height() - 20.0).abs() <= 2.0,
            "nib height ~20: {nib_box:?}"
        );
        assert!(
            (nib_box.width() - 180.0).abs() <= 2.0,
            "nib width ~180: {nib_box:?}"
        );

        // Closed square with inside stroke (position = -1.0, width = 20): outer bbox stays 100x100.
        let inside_style = StrokeStyle {
            position: -1.0,
            join: StrokeJoin::Miter,
            ..StrokeStyle::monoline(20.0)
        };
        let inside = expand_stroke_paths_styled(&square(), &inside_style);
        assert_eq!(inside.len(), 2, "outer and inner ring contours");
        let inside_box = bounds(&inside);
        assert!(
            (inside_box.width() - 100.0).abs() <= 2.0 && (inside_box.height() - 100.0).abs() <= 2.0,
            "inside stroke keeps outer 100x100 bounds: {inside_box:?}"
        );

        // Crossing '+' strokes unioned via expand_and_merge_strokes produce 1 non-overlapping contour
        // with winding == 1 (never 2!) at the center intersection.
        let mut v_bar = BezPath::new();
        v_bar.move_to((384.0, 144.0));
        v_bar.line_to((384.0, 624.0));
        let mut h_bar = BezPath::new();
        h_bar.move_to((144.0, 384.0));
        h_bar.line_to((624.0, 384.0));
        let icon_stroke = StrokeStyle::icon(72.0);
        let merged = expand_and_merge_strokes(
            &[(&v_bar, Some(&icon_stroke)), (&h_bar, Some(&icon_stroke))],
            false,
        );
        assert_eq!(
            split_subpaths(&merged).len(),
            1,
            "crossing plus bars merge into a single contour"
        );
        assert_eq!(
            merged.winding(Point::new(384.0, 384.0)).abs(),
            1,
            "center crossing has single non-overlapping winding"
        );
    }
}
