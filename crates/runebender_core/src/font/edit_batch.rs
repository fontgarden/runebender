// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Validated, revision-checked glyph edits offered as one proposal batch.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::formats::ufo::{glyph_from_layer, glyph_revision};
#[cfg(test)]
use norad::{Font, Glyph};

use crate::font::babelfont::{LayerEditDraft, LayerPointType, LayerView};
use crate::font::project::Project;
use crate::font::proposal::{self, ProposalSummary};
use crate::font::variable::{LayerId, SourceId};

/// Opaque SHA-256 revision of a canonical layer encoded through the external GLIF contract.
///
/// The UFO value is a transient compatibility codec result, never editable document state.
pub fn canonical_glyph_revision(layer: LayerView<'_>) -> Result<String, String> {
    glyph_revision(&glyph_from_layer(layer))
}

/// A batch starts from the foreground and writes a new, uniquely named proposal.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditBatch {
    /// Unique proposal task name; existing tasks are never overwritten.
    pub task: String,
    /// Human-readable design intent, persisted with every proposed glyph.
    pub reason: String,
    /// Glyphs to edit, each exactly once. Empty batches are rejected.
    pub edits: Vec<GlyphEdit>,
}

/// Ordered edits to one glyph, based on a revision returned by `read_glyph`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlyphEdit {
    /// Foreground glyph name.
    pub glyph: String,
    /// Revision read before deciding the edit.
    pub expected_revision: String,
    /// Operations applied in order to a private copy.
    pub operations: Vec<Operation>,
}

/// Which adjacent cubic handle(s) of an on-curve node to adjust.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandleSide {
    /// Incoming off-curve handle preceding the on-curve node.
    In,
    /// Outgoing off-curve handle following the on-curve node.
    Out,
    /// Both incoming and outgoing off-curve handles.
    Both,
}

/// Target tangent direction for [`Operation::EnforceTangent`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TangentSpec {
    /// Horizontal tangent (`dy = 0`).
    Horizontal,
    /// Vertical tangent (`dx = 0`).
    Vertical,
    /// Explicit counter-clockwise angle in degrees from the positive x-axis.
    Degrees(f64),
}

/// Deterministic boolean path operation for [`Operation::BooleanContours`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BooleanOpKind {
    /// Union all contours on the layer and remove overlaps.
    Union,
    /// Subtract contours `1..N` from contour `0`.
    Subtract,
    /// Intersect contour `0` with contours `1..N`.
    Intersect,
    /// Symmetric difference (XOR) of contour `0` and contours `1..N`.
    Exclude,
}

/// An exact edit in font units. Only `SetOutline`, `BooleanContours`, `ExpandStrokes`, and
/// `CleanupHandles` change contour or point order. Coordinates must be finite. Point indices
/// are zero-based and revision-scoped; named node selectors use stable `source_id` or point
/// names from `read_glyph`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    /// Replace every contour with an explicit drawing in font units. Components are
    /// removed when `clear_components` is true; anchors, encoding, marks and width stay.
    SetOutline {
        /// Complete replacement contours in UFO point order.
        contours: Vec<crate::outline::drawing::DrawingContour>,
        /// Explicitly remove components when replacing a composite with drawn outlines.
        #[serde(default)]
        clear_components: bool,
    },
    /// Set the intended smooth flag on an existing on-curve point.
    SetSmooth {
        /// Contour index.
        contour: usize,
        /// Point index within the contour.
        point: usize,
        /// Intended smoothness; use curve analysis to measure actual continuity.
        smooth: bool,
    },
    /// Change the advance, leaving the outline in place.
    SetWidth {
        /// Nonnegative advance in font units.
        width: f64,
    },
    /// Move one point, including an off-curve control point, to an exact location.
    SetPoint {
        /// Contour index from `read_glyph`.
        contour: usize,
        /// Point index within the contour.
        point: usize,
        /// New x coordinate.
        x: f64,
        /// New y coordinate.
        y: f64,
    },
    /// Move an on-curve named node by `(dx, dy)` in font units, optionally carrying its
    /// attached incoming and outgoing off-curve handles by the same delta.
    MoveNode {
        /// Stable node selector (such as `"outer.right"` or a unique point name).
        node: String,
        /// Horizontal displacement in font units.
        dx: f64,
        /// Vertical displacement in font units.
        dy: f64,
        /// Translate attached incoming and outgoing off-curve handles together with `node`.
        #[serde(default = "default_true")]
        carry_handles: bool,
    },
    /// Move a named on-curve point or attached handle (`"<node>.in"` / `"<node>.out"`) to an exact location.
    SetNamedPoint {
        /// Stable point or handle selector (such as `"outer.right"` or `"outer.right.out"`).
        node: String,
        /// New x coordinate in font units.
        x: f64,
        /// New y coordinate in font units.
        y: f64,
    },
    /// Scale the incoming and/or outgoing cubic handle distance relative to its parent on-curve node.
    ScaleHandle {
        /// Stable on-curve node selector (such as `"outer.right"`).
        node: String,
        /// Which adjacent handle(s) to scale.
        side: HandleSide,
        /// Finite nonnegative scale factor applied to handle distance from `node`.
        ratio: f64,
    },
    /// Project attached off-curve handles of a named on-curve node onto a horizontal, vertical,
    /// or explicit degree tangent line through the node while preserving each handle's length.
    EnforceTangent {
        /// Stable on-curve node selector (such as `"outer.top"`).
        node: String,
        /// Target tangent direction.
        tangent: TangentSpec,
    },
    /// Move, and optionally scale, a chosen set of existing points, keeping point
    /// count and order. Choose points by `points` (pairs of contour index and point
    /// index from `read_glyph`), by `nodes` (stable node or `.in`/`.out` handle
    /// selectors), by a region in font units (`x_min`, `x_max`, `y_min`, `y_max`, each
    /// optional and inclusive), or any combination; a point is chosen when it matches any
    /// selector. Off-curve control points are points too: to move a stem, take its
    /// on-curve points and their handles together, usually with a region that covers the
    /// whole stem. Scaling is about (`origin_x`, `origin_y`) and happens before the move.
    /// Anchors and components stay; use `adjust_width` or `set_width` for the advance.
    /// This is the edit for widening, narrowing, or shifting part of a glyph: say which
    /// structure moves and by how much, never redraw.
    TransformPoints {
        /// Pairs of contour index and point index to move, from `read_glyph`.
        #[serde(default)]
        points: Vec<[usize; 2]>,
        /// Stable named node or `.in`/`.out` handle selectors to move, from `read_glyph`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        nodes: Vec<String>,
        /// Lowest x of the region, inclusive.
        #[serde(default)]
        x_min: Option<f64>,
        /// Highest x of the region, inclusive.
        #[serde(default)]
        x_max: Option<f64>,
        /// Lowest y of the region, inclusive.
        #[serde(default)]
        y_min: Option<f64>,
        /// Highest y of the region, inclusive.
        #[serde(default)]
        y_max: Option<f64>,
        /// Horizontal move, in font units.
        #[serde(default)]
        dx: f64,
        /// Vertical move, in font units.
        #[serde(default)]
        dy: f64,
        /// Horizontal scale about the origin; 1 leaves x alone.
        #[serde(default = "one")]
        scale_x: f64,
        /// Vertical scale about the origin; 1 leaves y alone.
        #[serde(default = "one")]
        scale_y: f64,
        /// Scale origin x.
        #[serde(default)]
        origin_x: f64,
        /// Scale origin y.
        #[serde(default)]
        origin_y: f64,
    },
    /// Add `delta` to the advance width, keeping the outline where it is; negative
    /// narrows. After moving one side of a glyph outward by a distance, add that
    /// distance here so the far sidebearing stays what it was.
    AdjustWidth {
        /// Change to the advance, in font units.
        delta: f64,
    },
    /// Translate all outline points, component offsets, and anchors; keep the advance.
    Translate {
        /// Horizontal displacement.
        dx: f64,
        /// Vertical displacement.
        dy: f64,
    },
    /// Move an existing uniquely named anchor, or add it if absent.
    SetAnchor {
        /// Nonempty anchor name, such as `top` or `_top`.
        name: String,
        /// New x coordinate.
        x: f64,
        /// New y coordinate.
        y: f64,
    },
    /// Combine contours on the layer using a deterministic boolean path operation.
    BooleanContours {
        /// Boolean path operation (`union`, `subtract`, `intersect`, or `exclude`).
        #[serde(rename = "operation")]
        op: BooleanOpKind,
    },
    /// Expand live contour strokes on the layer (or stroke every contour using an explicit
    /// `width`) into closed non-overlapping outlines.
    ExpandStrokes {
        /// Optional monoline stroke width in font units; when omitted, expands contours that
        /// carry live stroke metadata.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<f64>,
        /// Merge non-stroked filled contours together with expanded strokes.
        #[serde(default)]
        merge_filled: bool,
    },
    /// Retract degenerate zero-length cubic handle pairs into lines and remove duplicate
    /// zero-length line endpoints across the glyph layer.
    CleanupHandles {
        /// Also harmonize smooth cubic joins after cleaning degenerate handles.
        #[serde(default)]
        harmonize: bool,
    },
}

fn one() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

fn drawing_contour_eq(
    left: &crate::outline::drawing::DrawingContour,
    right: &crate::outline::drawing::DrawingContour,
) -> bool {
    left.points.len() == right.points.len()
        && left
            .points
            .iter()
            .zip(&right.points)
            .all(|(a, b)| a.x == b.x && a.y == b.y && a.kind == b.kind && a.smooth == b.smooth)
}

impl PartialEq for Operation {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::SetOutline {
                    contours: a,
                    clear_components: ca,
                },
                Self::SetOutline {
                    contours: b,
                    clear_components: cb,
                },
            ) => {
                ca == cb
                    && a.len() == b.len()
                    && a.iter().zip(b).all(|(x, y)| drawing_contour_eq(x, y))
            }
            (
                Self::SetSmooth {
                    contour: c1,
                    point: p1,
                    smooth: s1,
                },
                Self::SetSmooth {
                    contour: c2,
                    point: p2,
                    smooth: s2,
                },
            ) => c1 == c2 && p1 == p2 && s1 == s2,
            (Self::SetWidth { width: a }, Self::SetWidth { width: b }) => a == b,
            (
                Self::SetPoint {
                    contour: c1,
                    point: p1,
                    x: x1,
                    y: y1,
                },
                Self::SetPoint {
                    contour: c2,
                    point: p2,
                    x: x2,
                    y: y2,
                },
            ) => c1 == c2 && p1 == p2 && x1 == x2 && y1 == y2,
            (
                Self::MoveNode {
                    node: n1,
                    dx: dx1,
                    dy: dy1,
                    carry_handles: ch1,
                },
                Self::MoveNode {
                    node: n2,
                    dx: dx2,
                    dy: dy2,
                    carry_handles: ch2,
                },
            ) => n1 == n2 && dx1 == dx2 && dy1 == dy2 && ch1 == ch2,
            (
                Self::SetNamedPoint {
                    node: n1,
                    x: x1,
                    y: y1,
                },
                Self::SetNamedPoint {
                    node: n2,
                    x: x2,
                    y: y2,
                },
            ) => n1 == n2 && x1 == x2 && y1 == y2,
            (
                Self::ScaleHandle {
                    node: n1,
                    side: s1,
                    ratio: r1,
                },
                Self::ScaleHandle {
                    node: n2,
                    side: s2,
                    ratio: r2,
                },
            ) => n1 == n2 && s1 == s2 && r1 == r2,
            (
                Self::EnforceTangent {
                    node: n1,
                    tangent: t1,
                },
                Self::EnforceTangent {
                    node: n2,
                    tangent: t2,
                },
            ) => n1 == n2 && t1 == t2,
            (
                Self::TransformPoints {
                    points: p1,
                    nodes: n1,
                    x_min: xmn1,
                    x_max: xmx1,
                    y_min: ymn1,
                    y_max: ymx1,
                    dx: dx1,
                    dy: dy1,
                    scale_x: sx1,
                    scale_y: sy1,
                    origin_x: ox1,
                    origin_y: oy1,
                },
                Self::TransformPoints {
                    points: p2,
                    nodes: n2,
                    x_min: xmn2,
                    x_max: xmx2,
                    y_min: ymn2,
                    y_max: ymx2,
                    dx: dx2,
                    dy: dy2,
                    scale_x: sx2,
                    scale_y: sy2,
                    origin_x: ox2,
                    origin_y: oy2,
                },
            ) => {
                p1 == p2
                    && n1 == n2
                    && xmn1 == xmn2
                    && xmx1 == xmx2
                    && ymn1 == ymn2
                    && ymx1 == ymx2
                    && dx1 == dx2
                    && dy1 == dy2
                    && sx1 == sx2
                    && sy1 == sy2
                    && ox1 == ox2
                    && oy1 == oy2
            }
            (Self::AdjustWidth { delta: a }, Self::AdjustWidth { delta: b }) => a == b,
            (Self::Translate { dx: dx1, dy: dy1 }, Self::Translate { dx: dx2, dy: dy2 }) => {
                dx1 == dx2 && dy1 == dy2
            }
            (
                Self::SetAnchor {
                    name: n1,
                    x: x1,
                    y: y1,
                },
                Self::SetAnchor {
                    name: n2,
                    x: x2,
                    y: y2,
                },
            ) => n1 == n2 && x1 == x2 && y1 == y2,
            (Self::BooleanContours { op: a }, Self::BooleanContours { op: b }) => a == b,
            (
                Self::ExpandStrokes {
                    width: w1,
                    merge_filled: m1,
                },
                Self::ExpandStrokes {
                    width: w2,
                    merge_filled: m2,
                },
            ) => w1 == w2 && m1 == m2,
            (Self::CleanupHandles { harmonize: a }, Self::CleanupHandles { harmonize: b }) => {
                a == b
            }
            _ => false,
        }
    }
}

fn neighbor_index(index: usize, len: usize, closed: bool, step: isize) -> Option<usize> {
    if len < 2 {
        return None;
    }
    if step < 0 {
        if index > 0 {
            Some(index - 1)
        } else if closed {
            Some(len - 1)
        } else {
            None
        }
    } else if step > 0 {
        if index + 1 < len {
            Some(index + 1)
        } else if closed {
            Some(0)
        } else {
            None
        }
    } else {
        Some(index)
    }
}

fn resolve_base_named_point(
    layer: LayerView<'_>,
    selector: &str,
) -> Result<((usize, usize), crate::font::PointId), String> {
    let mut exact_ids = Vec::new();
    let mut qualified_names = Vec::new();
    let mut bare_names = Vec::new();
    for (ci, contour) in layer.contours().enumerate() {
        let contour_id = contour.source_identifier();
        for (pi, point) in contour.points().enumerate() {
            if point.source_identifier() == Some(selector) {
                exact_ids.push(((ci, pi), point.id()));
            }
            if let (Some(c_id), Some(p_name)) = (contour_id, point.name())
                && selector
                    .strip_prefix(c_id)
                    .and_then(|rest| rest.strip_prefix('.'))
                    == Some(p_name)
            {
                qualified_names.push(((ci, pi), point.id()));
            }
            if point.name() == Some(selector) {
                bare_names.push(((ci, pi), point.id()));
            }
        }
    }
    for matches in [exact_ids, qualified_names, bare_names] {
        match matches.as_slice() {
            [only] => return Ok(*only),
            [] => {}
            many => {
                return Err(format!(
                    "node selector {selector:?} is ambiguous ({} matches)",
                    many.len()
                ));
            }
        }
    }
    Err(format!("unknown node selector {selector:?}"))
}

/// Resolve a stable named node or handle selector on a canonical layer.
///
/// Matches exact point `source_identifier` (such as `"outer.right"`), `"<base>.in"` /
/// `"<base>.out"` adjacent off-curve handles, `"{contour_id}.{point_name}"`, or a unique
/// `point.name()`. Returns `((contour_index, point_index), PointId)` or a descriptive error.
pub fn resolve_named_point(
    layer: LayerView<'_>,
    target: &str,
) -> Result<((usize, usize), crate::font::PointId), String> {
    if target.is_empty() {
        return Err("node selector must not be empty".into());
    }
    // Check an exact source_identifier before interpreting `.in` / `.out` suffixes.
    let mut exact = Vec::new();
    for (ci, contour) in layer.contours().enumerate() {
        for (pi, point) in contour.points().enumerate() {
            if point.source_identifier() == Some(target) {
                exact.push(((ci, pi), point.id()));
            }
        }
    }
    match exact.as_slice() {
        [only] => return Ok(*only),
        [] => {}
        many => {
            return Err(format!(
                "node selector {target:?} is ambiguous ({} matches)",
                many.len()
            ));
        }
    }
    if let Some((base, step, label)) = target
        .strip_suffix(".in")
        .map(|base| (base, -1_isize, "incoming"))
        .or_else(|| {
            target
                .strip_suffix(".out")
                .map(|base| (base, 1_isize, "outgoing"))
        })
    {
        let ((ci, pi), _) = resolve_base_named_point(layer, base)?;
        let contour = layer
            .contours()
            .nth(ci)
            .ok_or_else(|| format!("contour {ci} disappeared"))?;
        let points: Vec<_> = contour.points().collect();
        if points[pi].point_type() == LayerPointType::OffCurve {
            return Err(format!(
                "node {base:?} is off-curve and has no attached handles"
            ));
        }
        let handle_idx = neighbor_index(pi, points.len(), contour.is_closed(), step)
            .filter(|&idx| points[idx].point_type() == LayerPointType::OffCurve)
            .ok_or_else(|| format!("node {base:?} has no {label} off-curve handle"))?;
        return Ok(((ci, handle_idx), points[handle_idx].id()));
    }
    resolve_base_named_point(layer, target)
}

fn resolve_on_curve_named_node(
    layer: LayerView<'_>,
    selector: &str,
) -> Result<(usize, usize, crate::font::PointId), String> {
    let ((ci, pi), id) = resolve_named_point(layer, selector)?;
    let point = layer
        .contours()
        .nth(ci)
        .and_then(|contour| contour.points().nth(pi))
        .ok_or_else(|| format!("unknown node selector {selector:?}"))?;
    if point.point_type() == LayerPointType::OffCurve {
        return Err(format!(
            "node selector {selector:?} resolves to an off-curve point; expected an on-curve node"
        ));
    }
    Ok((ci, pi, id))
}

type AdjacentHandle = Option<(crate::font::PointId, kurbo::Point)>;

fn adjacent_handles_on_layer(
    layer: LayerView<'_>,
    ci: usize,
    pi: usize,
) -> (AdjacentHandle, AdjacentHandle) {
    let Some(contour) = layer.contours().nth(ci) else {
        return (None, None);
    };
    let points: Vec<_> = contour.points().collect();
    let len = points.len();
    let closed = contour.is_closed();
    let incoming = neighbor_index(pi, len, closed, -1)
        .filter(|&idx| points[idx].point_type() == LayerPointType::OffCurve)
        .map(|idx| (points[idx].id(), points[idx].position()));
    let outgoing = neighbor_index(pi, len, closed, 1)
        .filter(|&idx| {
            points[idx].point_type() == LayerPointType::OffCurve
                && Some(points[idx].id()) != incoming.map(|(id, _)| id)
        })
        .map(|idx| (points[idx].id(), points[idx].position()));
    (incoming, outgoing)
}

fn tangent_unit_vector(tangent: TangentSpec) -> Result<kurbo::Vec2, String> {
    match tangent {
        TangentSpec::Horizontal => Ok(kurbo::Vec2::new(1.0, 0.0)),
        TangentSpec::Vertical => Ok(kurbo::Vec2::new(0.0, 1.0)),
        TangentSpec::Degrees(degrees) => {
            finite(&[degrees])?;
            let (sin, cos) = degrees.to_radians().sin_cos();
            Ok(kurbo::Vec2::new(cos, sin))
        }
    }
}

fn project_handle_onto_tangent(
    anchor: kurbo::Point,
    handle: kurbo::Point,
    unit: kurbo::Vec2,
    fallback_sign: f64,
) -> Option<kurbo::Point> {
    let offset = handle - anchor;
    let length = offset.hypot();
    if length <= 1e-9 {
        return None;
    }
    let dot = offset.dot(unit);
    let sign = if dot.abs() > 1e-9 {
        dot.signum()
    } else {
        fallback_sign
    };
    Some(anchor + unit * (sign * length))
}

fn bezpath_to_generated_contours(
    path: &kurbo::BezPath,
) -> Result<Vec<crate::font::generated::GeneratedContour>, String> {
    use crate::font::generated::{GeneratedContour, GeneratedPoint};

    let mut subpaths = Vec::new();
    let mut current = kurbo::BezPath::new();
    for element in path.elements() {
        if matches!(element, kurbo::PathEl::MoveTo(_)) && !current.elements().is_empty() {
            subpaths.push(current);
            current = kurbo::BezPath::new();
        }
        current.push(*element);
    }
    if !current.elements().is_empty() {
        subpaths.push(current);
    }

    let mut contours = Vec::with_capacity(subpaths.len());
    for subpath in subpaths {
        let converted = babelfont::Path::from(subpath);
        let mut points = Vec::with_capacity(converted.nodes.len());
        let mut on_curve_count = 0_usize;
        for node in &converted.nodes {
            finite(&[node.x, node.y])?;
            let point_type = match node.nodetype {
                babelfont::NodeType::Move => LayerPointType::Move,
                babelfont::NodeType::Line => LayerPointType::Line,
                babelfont::NodeType::OffCurve => LayerPointType::OffCurve,
                babelfont::NodeType::Curve => LayerPointType::Curve,
                babelfont::NodeType::QCurve => LayerPointType::QCurve,
                _ => return Err("unsupported node type in expanded stroke".into()),
            };
            if point_type != LayerPointType::OffCurve {
                on_curve_count += 1;
            }
            points.push(GeneratedPoint {
                position: kurbo::Point::new(node.x, node.y),
                point_type,
                smooth: node.smooth,
            });
        }
        if on_curve_count >= if converted.closed { 1 } else { 2 } {
            contours.push(GeneratedContour { points });
        }
    }
    Ok(contours)
}

fn point_on_chord(p0: kurbo::Point, p3: kurbo::Point, candidate: kurbo::Point) -> bool {
    let chord = p3 - p0;
    let len_sq = chord.hypot2();
    if len_sq <= 1e-12 {
        return candidate.distance(p0) < 1e-6;
    }
    let rel = candidate - p0;
    let perp = rel.cross(chord).abs() / len_sq.sqrt();
    let t = rel.dot(chord) / len_sq;
    perp < 1e-6 && (-1e-6..=1.0 + 1e-6).contains(&t)
}

fn degenerate_cubic_handle_ids(layer: LayerView<'_>) -> Vec<crate::font::PointId> {
    let mut retract = Vec::new();
    for contour in layer.contours() {
        if contour.is_hyper() {
            continue;
        }
        let points: Vec<_> = contour.points().collect();
        let len = points.len();
        if len < 4 {
            continue;
        }
        let closed = contour.is_closed();
        let start_limit = if closed { len } else { len.saturating_sub(3) };
        for start in 0..start_limit {
            let c1 = (start + 1) % len;
            let c2 = (start + 2) % len;
            let end = (start + 3) % len;
            if points[start].point_type() == LayerPointType::OffCurve
                || points[c1].point_type() != LayerPointType::OffCurve
                || points[c2].point_type() != LayerPointType::OffCurve
                || points[end].point_type() != LayerPointType::Curve
            {
                continue;
            }
            let p0 = points[start].position();
            let p1 = points[c1].position();
            let p2 = points[c2].position();
            let p3 = points[end].position();
            let c1_zero = p1.distance(p0) < 1e-6;
            let c2_zero = p2.distance(p3) < 1e-6;
            let degenerate = (c1_zero && c2_zero)
                || ((c1_zero || c2_zero)
                    && point_on_chord(p0, p3, p1)
                    && point_on_chord(p0, p3, p2));
            if degenerate {
                retract.push(points[c1].id());
                retract.push(points[c2].id());
            }
        }
    }
    retract
}

/// The points a `transform_points` chooses, as (contour, point) indices, and
/// where each one goes. Shared by the canonical and the file paths so the two
/// cannot disagree.
/// A chosen point by (contour, point) index, and where it goes.
type MovedPoint = ((usize, usize), kurbo::Point);

fn transformed_points(
    positions: &[Vec<kurbo::Point>],
    points: &[[usize; 2]],
    region: [Option<f64>; 4],
    delta: kurbo::Vec2,
    scale: (f64, f64),
    origin: kurbo::Point,
) -> Result<Vec<MovedPoint>, String> {
    finite(&[delta.x, delta.y, scale.0, scale.1, origin.x, origin.y])?;
    finite(&region.iter().flatten().copied().collect::<Vec<_>>())?;
    if scale.0 == 0.0 || scale.1 == 0.0 {
        return Err("scale must not be zero".into());
    }
    for [contour, point] in points {
        if positions
            .get(*contour)
            .and_then(|c| c.get(*point))
            .is_none()
        {
            return Err(format!("no point {contour}:{point}"));
        }
    }
    let [x_min, x_max, y_min, y_max] = region;
    let has_region = region.iter().any(Option::is_some);
    let mut moved = Vec::new();
    for (ci, contour) in positions.iter().enumerate() {
        for (pi, position) in contour.iter().enumerate() {
            let listed = points.contains(&[ci, pi]);
            let inside = has_region
                && x_min.is_none_or(|v| position.x >= v)
                && x_max.is_none_or(|v| position.x <= v)
                && y_min.is_none_or(|v| position.y >= v)
                && y_max.is_none_or(|v| position.y <= v);
            if listed || inside {
                let scaled = kurbo::Point::new(
                    origin.x + (position.x - origin.x) * scale.0,
                    origin.y + (position.y - origin.y) * scale.1,
                );
                moved.push(((ci, pi), scaled + delta));
            }
        }
    }
    if moved.is_empty() {
        return Err(
            "transform_points chose no points; check the indices or region against read_glyph"
                .into(),
        );
    }
    Ok(moved)
}

fn finite(values: &[f64]) -> Result<(), String> {
    if values.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err("coordinates and widths must be finite".into())
    }
}

pub(crate) fn validate_batch(batch: &EditBatch) -> Result<(), String> {
    if !proposal::is_task_name(&batch.task) {
        return Err(proposal::TASK_NAME_RULE.into());
    }
    if batch.reason.trim().is_empty() || batch.edits.is_empty() {
        return Err("reason and edits must not be empty".into());
    }
    let mut seen = HashSet::new();
    for edit in &batch.edits {
        if !seen.insert(&edit.glyph) || edit.operations.is_empty() {
            return Err(format!(
                "{}: duplicate glyph or empty operations",
                edit.glyph
            ));
        }
    }
    Ok(())
}

fn point_at(
    layer: LayerView<'_>,
    contour: usize,
    point: usize,
) -> Result<crate::font::PointId, String> {
    layer
        .contours()
        .nth(contour)
        .and_then(|contour| contour.points().nth(point))
        .map(|point| point.id())
        .ok_or_else(|| format!("no point {contour}:{point}"))
}

fn replace_outline_canonically(
    draft: &mut LayerEditDraft,
    contours: &[crate::outline::drawing::DrawingContour],
    clear_components: bool,
) -> Result<(), String> {
    let contours = crate::formats::ufo::decode_drawing_contours(contours)?;
    draft
        .replace_imported_contours(contours)
        .map_err(|error| error.to_string())?;
    if clear_components {
        let components = draft
            .view()
            .components()
            .map(|component| component.id())
            .collect::<Vec<_>>();
        for component in components {
            draft
                .remove_component(component)
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// Apply one revision-scoped batch operation to a canonical layer draft.
///
/// Ordinary point, component, anchor and metric changes use stable canonical identities.
/// Complete outline replacement decodes the public UFO drawing payload once, then replaces
/// canonical contours directly.
pub fn apply_canonical_operation(
    draft: &mut LayerEditDraft,
    operation: &Operation,
) -> Result<(), String> {
    match operation {
        Operation::SetOutline {
            contours,
            clear_components,
        } => replace_outline_canonically(draft, contours, *clear_components),
        Operation::SetSmooth {
            contour,
            point,
            smooth,
        } => {
            let view = draft.view();
            let target = view
                .contours()
                .nth(*contour)
                .and_then(|contour| contour.points().nth(*point))
                .ok_or("unknown point")?;
            if target.point_type() == LayerPointType::OffCurve {
                return Err("off-curve point cannot be smooth".into());
            }
            draft
                .set_point_smooth(target.id(), *smooth)
                .map_err(|error| error.to_string())?;
            Ok(())
        }
        Operation::SetWidth { width } => {
            finite(&[*width])?;
            if *width < 0.0 {
                return Err("advance must be nonnegative".into());
            }
            draft.set_width(*width).map_err(|error| error.to_string())?;
            Ok(())
        }
        Operation::SetPoint {
            contour,
            point,
            x,
            y,
        } => {
            finite(&[*x, *y])?;
            let id = point_at(draft.view(), *contour, *point)?;
            draft
                .set_point_position(id, kurbo::Point::new(*x, *y))
                .map_err(|error| error.to_string())?;
            Ok(())
        }
        Operation::MoveNode {
            node,
            dx,
            dy,
            carry_handles,
        } => {
            finite(&[*dx, *dy])?;
            let view = draft.view();
            let (ci, pi, id) = resolve_on_curve_named_node(view, node)?;
            let anchor = view
                .contours()
                .nth(ci)
                .and_then(|contour| contour.points().nth(pi))
                .map(|point| point.position())
                .ok_or_else(|| format!("unknown node selector {node:?}"))?;
            let delta = kurbo::Vec2::new(*dx, *dy);
            let mut updates = vec![(id, anchor + delta)];
            if *carry_handles {
                let (incoming, outgoing) = adjacent_handles_on_layer(view, ci, pi);
                if let Some((handle_id, pos)) = incoming {
                    updates.push((handle_id, pos + delta));
                }
                if let Some((handle_id, pos)) = outgoing {
                    updates.push((handle_id, pos + delta));
                }
            }
            for (point_id, position) in updates {
                finite(&[position.x, position.y])?;
                draft
                    .set_point_position(point_id, position)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        Operation::SetNamedPoint { node, x, y } => {
            finite(&[*x, *y])?;
            let (_, id) = resolve_named_point(draft.view(), node)?;
            draft
                .set_point_position(id, kurbo::Point::new(*x, *y))
                .map_err(|error| error.to_string())?;
            Ok(())
        }
        Operation::ScaleHandle { node, side, ratio } => {
            finite(&[*ratio])?;
            if *ratio < 0.0 {
                return Err("scale_handle ratio must be nonnegative".into());
            }
            let view = draft.view();
            let (ci, pi, _) = resolve_on_curve_named_node(view, node)?;
            let anchor = view
                .contours()
                .nth(ci)
                .and_then(|contour| contour.points().nth(pi))
                .map(|point| point.position())
                .ok_or_else(|| format!("unknown node selector {node:?}"))?;
            let (incoming, outgoing) = adjacent_handles_on_layer(view, ci, pi);
            let mut updates = Vec::new();
            match side {
                HandleSide::In => {
                    let (id, pos) = incoming
                        .ok_or_else(|| format!("node {node:?} has no incoming off-curve handle"))?;
                    updates.push((id, anchor + (pos - anchor) * *ratio));
                }
                HandleSide::Out => {
                    let (id, pos) = outgoing
                        .ok_or_else(|| format!("node {node:?} has no outgoing off-curve handle"))?;
                    updates.push((id, anchor + (pos - anchor) * *ratio));
                }
                HandleSide::Both => {
                    if let Some((id, pos)) = incoming {
                        updates.push((id, anchor + (pos - anchor) * *ratio));
                    }
                    if let Some((id, pos)) = outgoing {
                        updates.push((id, anchor + (pos - anchor) * *ratio));
                    }
                    if updates.is_empty() {
                        return Err(format!("node {node:?} has no attached off-curve handles"));
                    }
                }
            }
            for (point_id, position) in updates {
                finite(&[position.x, position.y])?;
                draft
                    .set_point_position(point_id, position)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        Operation::EnforceTangent { node, tangent } => {
            let unit = tangent_unit_vector(*tangent)?;
            let view = draft.view();
            let (ci, pi, _) = resolve_on_curve_named_node(view, node)?;
            let anchor = view
                .contours()
                .nth(ci)
                .and_then(|contour| contour.points().nth(pi))
                .map(|point| point.position())
                .ok_or_else(|| format!("unknown node selector {node:?}"))?;
            let (incoming, outgoing) = adjacent_handles_on_layer(view, ci, pi);
            if incoming.is_none() && outgoing.is_none() {
                return Err(format!("node {node:?} has no attached off-curve handles"));
            }
            let mut updates = Vec::new();
            if let Some((id, pos)) = incoming
                && let Some(projected) = project_handle_onto_tangent(anchor, pos, unit, -1.0)
            {
                updates.push((id, projected));
            }
            if let Some((id, pos)) = outgoing
                && let Some(projected) = project_handle_onto_tangent(anchor, pos, unit, 1.0)
            {
                updates.push((id, projected));
            }
            for (point_id, position) in updates {
                finite(&[position.x, position.y])?;
                draft
                    .set_point_position(point_id, position)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        Operation::TransformPoints {
            points,
            nodes,
            x_min,
            x_max,
            y_min,
            y_max,
            dx,
            dy,
            scale_x,
            scale_y,
            origin_x,
            origin_y,
        } => {
            // A small model writes the selection and forgets the move;
            // accepting that would record a proposal that changes nothing.
            if *dx == 0.0 && *dy == 0.0 && *scale_x == 1.0 && *scale_y == 1.0 {
                return Err(
                    "transform_points moves nothing: it chose points but gave no dx, dy, \
                     scale_x or scale_y. To move the chosen points 64 units to the right, \
                     add \"dx\": 64 to this same operation, for example {\"op\": \
                     \"transform_points\", \"x_min\": 340, \"dx\": 64}. Do not use \
                     translate, which moves the whole glyph and leaves its width as it is."
                        .into(),
                );
            }
            let view = draft.view();
            let mut resolved_points = points.clone();
            for selector in nodes {
                let ((ci, pi), _) = resolve_named_point(view, selector)?;
                resolved_points.push([ci, pi]);
            }
            let ids: Vec<Vec<(crate::font::PointId, kurbo::Point)>> = view
                .contours()
                .map(|contour| {
                    contour
                        .points()
                        .map(|point| (point.id(), point.position()))
                        .collect()
                })
                .collect();
            let positions: Vec<Vec<kurbo::Point>> = ids
                .iter()
                .map(|contour| contour.iter().map(|(_, p)| *p).collect())
                .collect();
            let moved = transformed_points(
                &positions,
                &resolved_points,
                [*x_min, *x_max, *y_min, *y_max],
                kurbo::Vec2::new(*dx, *dy),
                (*scale_x, *scale_y),
                kurbo::Point::new(*origin_x, *origin_y),
            )?;
            for ((ci, pi), position) in moved {
                finite(&[position.x, position.y])?;
                draft
                    .set_point_position(ids[ci][pi].0, position)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        Operation::AdjustWidth { delta } => {
            finite(&[*delta])?;
            let width = draft.view().width() + delta;
            if width < 0.0 {
                return Err("advance must be nonnegative".into());
            }
            draft.set_width(width).map_err(|error| error.to_string())?;
            Ok(())
        }
        Operation::Translate { dx, dy } => {
            finite(&[*dx, *dy])?;
            let points = draft
                .view()
                .contours()
                .flat_map(|contour| contour.points())
                .map(|point| (point.id(), point.position()))
                .collect::<Vec<_>>();
            let components = draft
                .view()
                .components()
                .map(|component| (component.id(), component.transform()))
                .collect::<Vec<_>>();
            let anchors = draft
                .view()
                .anchors()
                .map(|anchor| (anchor.id(), anchor.position()))
                .collect::<Vec<_>>();
            for (id, position) in points {
                draft
                    .set_point_position(id, position + kurbo::Vec2::new(*dx, *dy))
                    .map_err(|error| error.to_string())?;
            }
            for (id, transform) in components {
                let mut coefficients = transform.as_coeffs();
                coefficients[4] += dx;
                coefficients[5] += dy;
                finite(&coefficients)?;
                draft
                    .set_component_transform(id, kurbo::Affine::new(coefficients))
                    .map_err(|error| error.to_string())?;
            }
            for (id, position) in anchors {
                draft
                    .set_anchor_position(id, position + kurbo::Vec2::new(*dx, *dy))
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        Operation::SetAnchor { name, x, y } => {
            finite(&[*x, *y])?;
            if name.is_empty() {
                return Err("anchor name must not be empty".into());
            }
            let matches = draft
                .view()
                .anchors()
                .filter(|anchor| anchor.name() == name)
                .map(|anchor| anchor.id())
                .collect::<Vec<_>>();
            match matches.as_slice() {
                [] => {
                    draft
                        .add_anchor(name.clone(), kurbo::Point::new(*x, *y))
                        .map_err(|error| error.to_string())?;
                }
                [id] => {
                    draft
                        .set_anchor_position(*id, kurbo::Point::new(*x, *y))
                        .map_err(|error| error.to_string())?;
                }
                _ => return Err(format!("anchor {name} is ambiguous")),
            }
            Ok(())
        }
        Operation::BooleanContours { op } => {
            let count = draft.view().contours().count();
            match op {
                BooleanOpKind::Union => {
                    if count == 0 {
                        return Err("boolean_contours requires at least 1 contour".into());
                    }
                    draft.remove_overlap().map_err(|error| error.to_string())?;
                }
                BooleanOpKind::Subtract | BooleanOpKind::Intersect | BooleanOpKind::Exclude => {
                    if count < 2 {
                        return Err(
                            "boolean_contours requires at least 2 contours for subtract, intersect, or exclude"
                                .into(),
                        );
                    }
                    let binary_op = match op {
                        BooleanOpKind::Subtract => linesweeper::BinaryOp::Difference,
                        BooleanOpKind::Intersect => linesweeper::BinaryOp::Intersection,
                        BooleanOpKind::Exclude => linesweeper::BinaryOp::Xor,
                        BooleanOpKind::Union => unreachable!("handled above"),
                    };
                    draft
                        .boolean_contours(binary_op)
                        .map_err(|error| error.to_string())?;
                }
            }
            Ok(())
        }
        Operation::ExpandStrokes {
            width,
            merge_filled,
        } => {
            let paths: Vec<kurbo::BezPath> = draft
                .view()
                .contours()
                .map(|contour| {
                    crate::outline::path::Path::from_document_contour(contour).to_bezpath()
                })
                .collect();
            if paths.is_empty() {
                return Err("expand_strokes requires at least 1 contour".into());
            }
            let merged = if let Some(width) = width {
                finite(&[*width])?;
                if *width <= 0.0 {
                    return Err("expand_strokes width must be positive".into());
                }
                let style = crate::outline::effects::StrokeStyle::monoline(*width);
                let items: Vec<(
                    &kurbo::BezPath,
                    Option<&crate::outline::effects::StrokeStyle>,
                )> = paths.iter().map(|path| (path, Some(&style))).collect();
                crate::outline::effects::expand_and_merge_strokes(&items, *merge_filled)
            } else {
                let resolved = draft.view().resolved_contour_strokes(None);
                if resolved.is_empty() {
                    return Err(
                        "expand_strokes found no live contour strokes; pass width to stroke all contours"
                            .into(),
                    );
                }
                let items: Vec<(
                    &kurbo::BezPath,
                    Option<&crate::outline::effects::StrokeStyle>,
                )> = paths
                    .iter()
                    .enumerate()
                    .map(|(index, path)| (path, resolved.get(&index)))
                    .collect();
                crate::outline::effects::expand_and_merge_strokes(&items, *merge_filled)
            };
            let generated = bezpath_to_generated_contours(&merged)?;
            if generated.is_empty() {
                return Err("expand_strokes produced no contours".into());
            }
            draft
                .replace_generated_contours(&generated)
                .map_err(|error| error.to_string())?;
            let _ = draft.set_contour_strokes(&[]);
            Ok(())
        }
        Operation::CleanupHandles { harmonize } => {
            let retract_ids = degenerate_cubic_handle_ids(draft.view());
            if !retract_ids.is_empty() {
                draft
                    .delete_points(&retract_ids)
                    .map_err(|error| error.to_string())?;
            }
            let _ = draft.tidy_contours();
            if *harmonize {
                draft
                    .harmonize_handles(&[])
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
    }
}

pub(super) fn proposal_draft(
    foreground: LayerEditDraft,
    proposal_layer: &LayerId,
    edit: &GlyphEdit,
    reason: &str,
) -> Result<LayerEditDraft, String> {
    if canonical_glyph_revision(foreground.view())? != edit.expected_revision {
        return Err(format!(
            "{}: stale revision; read the glyph again",
            edit.glyph
        ));
    }
    let original = foreground.clone();
    let (foreground_layer, foreground_preserved) = foreground.into_parts();
    let (layer, preserved) = crate::font::babelfont::copy_layer(
        &foreground_layer,
        &foreground_preserved,
        proposal_layer,
    );
    let mut draft = LayerEditDraft::new(layer, preserved);
    for operation in &edit.operations {
        apply_canonical_operation(&mut draft, operation)
            .map_err(|error| format!("{}: {error}", edit.glyph))?;
    }
    if crate::font::babelfont::glyph_transactions::proposal_payload_eq(
        original.view(),
        draft.view(),
    ) {
        return Err(format!("{}: operations make no change", edit.glyph));
    }
    crate::font::babelfont::glyph_transactions::set_proposal_base(
        &mut draft,
        &edit.expected_revision,
        reason,
    );
    Ok(draft)
}

#[cfg(test)]
fn apply(glyph: &mut Glyph, operation: &Operation) -> Result<(), String> {
    let mut font = Font::new();
    let glyph_name = glyph.name().to_string();
    font.default_layer_mut().insert_glyph(glyph.clone());
    let project = Project::from_source(crate::font::project::SourceInput::from_font(
        font,
        std::path::PathBuf::from("test-apply.ufo"),
    ))
    .map_err(|error| error.to_string())?;
    let source = project.source_id(0).ok_or("missing source")?;
    let layer = project
        .document_source(source)
        .ok_or("missing source")?
        .default_layer();
    let address = crate::font::variable::GlyphLayerAddress {
        glyph: glyph_name,
        layer,
    };
    let mut tx = project
        .begin_document_layer_transaction(&address)
        .map_err(|error| error.to_string())?;
    apply_canonical_operation(tx.draft_mut(), operation)?;
    *glyph = glyph_from_layer(tx.draft().view());
    Ok(())
}

/// Validate every edit on private glyph copies, then create a proposal layer.
/// Errors leave `font` unchanged. Never edits the foreground or saves files.
/// Existing proposal tasks, duplicate glyphs, stale revisions, and empty edits fail.
#[cfg(test)]
pub fn propose(font: &mut Font, batch: &EditBatch) -> Result<ProposalSummary, String> {
    validate_batch(batch)?;
    if font
        .layers
        .get(&proposal::layer_name(&batch.task))
        .is_some()
    {
        return Err("proposal task already exists; use a new task name".into());
    }
    let mut proposed = Vec::new();
    for edit in &batch.edits {
        let original = font
            .get_glyph(&edit.glyph)
            .ok_or_else(|| format!("no glyph named {}", edit.glyph))?;
        if glyph_revision(original)? != edit.expected_revision {
            return Err(format!(
                "{}: stale revision; read the glyph again",
                edit.glyph
            ));
        }
        let mut glyph = original.clone();
        for operation in &edit.operations {
            apply(&mut glyph, operation).map_err(|e| format!("{}: {e}", edit.glyph))?;
        }
        if glyph == *original {
            return Err(format!("{}: operations make no change", edit.glyph));
        }
        crate::formats::metadata::lib_keys::write_proposal_base(
            &mut glyph,
            &edit.expected_revision,
            &batch.reason,
        );
        proposed.push(glyph);
    }
    proposal::write(font, &batch.task, proposed).map_err(|e| e.to_string())
}

/// Validate and create a proposal in one stable source's canonical auxiliary layers.
///
/// The complete batch is staged before any layer is created. Foreground layers are read only;
/// proposal metadata and the GLIF SHA revision remain the explicit external UFO contract.
pub fn propose_project(
    project: &mut Project,
    source: SourceId,
    batch: &EditBatch,
) -> Result<ProposalSummary, String> {
    validate_batch(batch)?;
    if proposal::find_project(project, source, &batch.task).is_ok() {
        return Err("proposal task already exists; use a new task name".into());
    }
    let foreground = project
        .document_source(source)
        .ok_or("unknown source")?
        .default_layer();
    let proposed = LayerId {
        source,
        name: proposal::layer_name(&batch.task),
    };
    let mut staged = Vec::with_capacity(batch.edits.len());
    for edit in &batch.edits {
        let address = crate::font::variable::GlyphLayerAddress {
            glyph: edit.glyph.clone(),
            layer: foreground.clone(),
        };
        let snapshot = project
            .capture_document_layer(&address)
            .ok_or_else(|| format!("no glyph named {}", edit.glyph))?;
        let (layer, preserved) = snapshot.into_parts();
        staged.push((
            edit.glyph.clone(),
            proposal_draft(
                LayerEditDraft::new(layer, preserved),
                &proposed,
                edit,
                &batch.reason,
            )?,
        ));
    }

    let transaction = project.begin_proposal_transaction(source, &foreground, &proposed, staged)?;
    project.commit_proposal_transaction(transaction)?;
    proposal::find_project(project, source, &batch.task).map_err(|error| error.to_string())
}

/// Create a proposal on disk without rewriting foreground GLIFs or font metadata.
/// Validates the complete batch, writes its new layer, then atomically replaces
/// `layercontents.plist`. Rechecks glyph revisions and the layer index before publication.
/// Other applications do not participate in this writer's lock: callers must coordinate
/// external saves. The revision checks do not provide a cross-process filesystem transaction.
#[cfg(test)]
pub fn save_proposal(
    source: &std::path::Path,
    batch: &EditBatch,
) -> Result<ProposalSummary, String> {
    use std::fs;
    let lock_path = source.join(".runebender-proposal.lock");
    let lock = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .map_err(|e| format!("cannot acquire proposal writer lock: {e}"))?;
    let result = (|| -> Result<ProposalSummary, String> {
        let index_path = source.join("layercontents.plist");
        let index_before = fs::read(&index_path).map_err(|e| e.to_string())?;
        let mut font = Font::load(source).map_err(|e| e.to_string())?;
        let summary = propose(&mut font, batch)?;
        let layer = font
            .layers
            .get(&summary.layer)
            .ok_or("proposal layer missing")?;
        let directory = source.join(layer.path());
        fs::create_dir(&directory).map_err(|e| e.to_string())?;
        let index_temp = source.join(".runebender-layercontents.plist");
        let publish = (|| -> Result<(), String> {
            let mut contents = plist::Dictionary::new();
            for glyph in layer.iter() {
                let path = layer.get_path(glyph.name()).ok_or("glyph path missing")?;
                fs::write(
                    directory.join(path),
                    glyph.encode_xml().map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
                contents.insert(
                    glyph.name().to_string(),
                    path.to_string_lossy().to_string().into(),
                );
            }
            plist::Value::Dictionary(contents)
                .to_file_xml(directory.join("contents.plist"))
                .map_err(|e| e.to_string())?;
            let layers = font
                .iter_layers()
                .map(|l| {
                    plist::Value::Array(vec![
                        l.name().to_string().into(),
                        l.path().to_string_lossy().to_string().into(),
                    ])
                })
                .collect();
            plist::Value::Array(layers)
                .to_file_xml(&index_temp)
                .map_err(|e| e.to_string())?;
            let latest = Font::load(source).map_err(|e| e.to_string())?;
            for edit in &batch.edits {
                let glyph = latest
                    .get_glyph(&edit.glyph)
                    .ok_or("foreground glyph removed")?;
                if glyph_revision(glyph)? != edit.expected_revision {
                    return Err(format!(
                        "{} changed while preparing the proposal",
                        edit.glyph
                    ));
                }
            }
            if fs::read(&index_path).map_err(|e| e.to_string())? != index_before {
                return Err("layer index changed while preparing the proposal".into());
            }
            fs::rename(&index_temp, &index_path).map_err(|e| e.to_string())
        })();
        if publish.is_err() {
            let _ = fs::remove_dir_all(&directory);
            let _ = fs::remove_file(&index_temp);
        }
        publish?;
        Ok(summary)
    })();
    drop(lock);
    let _ = fs::remove_file(lock_path);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::font::history::HistoryDirection;
    use crate::font::variable::GlyphLayerAddress;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "runebender-canonical-proposal-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn transform_points_moves_a_chosen_region_and_adjust_width_follows() {
        let project = Project::new_font("canonical.ufo".into());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer,
        };
        let mut transaction = project.begin_document_layer_transaction(&address).unwrap();
        let width = transaction.draft().view().width();
        use crate::outline::drawing::{DrawingContour, DrawingPoint, DrawingPointType};
        let square = DrawingContour {
            points: [(100.0, 0.0), (400.0, 0.0), (400.0, 700.0), (100.0, 700.0)]
                .into_iter()
                .map(|(x, y)| DrawingPoint {
                    x,
                    y,
                    kind: DrawingPointType::Line,
                    smooth: false,
                })
                .collect(),
        };
        apply_canonical_operation(
            transaction.draft_mut(),
            &Operation::SetOutline {
                contours: vec![square],
                clear_components: false,
            },
        )
        .unwrap();
        // Widen: everything at or right of x=300 moves 64, the advance follows.
        let widen: Operation = serde_json::from_value(serde_json::json!({
            "op": "transform_points", "x_min": 300, "dx": 64
        }))
        .unwrap();
        apply_canonical_operation(transaction.draft_mut(), &widen).unwrap();
        apply_canonical_operation(
            transaction.draft_mut(),
            &Operation::AdjustWidth { delta: 64.0 },
        )
        .unwrap();
        let view = transaction.draft().view();
        let xs: Vec<f64> = view
            .contours()
            .flat_map(|c| c.points())
            .map(|p| p.position().x)
            .collect();
        assert_eq!(xs, [100.0, 464.0, 464.0, 100.0]);
        assert_eq!(view.width(), width + 64.0);
        // Scale about an origin, by listed indices, before the move.
        let scale: Operation = serde_json::from_value(serde_json::json!({
            "op": "transform_points", "points": [[0, 0]], "scale_x": 2, "origin_x": 50, "dy": 10
        }))
        .unwrap();
        apply_canonical_operation(transaction.draft_mut(), &scale).unwrap();
        let first = transaction
            .draft()
            .view()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position();
        assert_eq!((first.x, first.y), (150.0, 10.0));
        // A selection with no move is refused: a model that forgets dx
        // must hear so, not get a proposal that changes nothing.
        let still: Operation = serde_json::from_value(serde_json::json!({
            "op": "transform_points", "x_min": 300
        }))
        .unwrap();
        assert!(
            apply_canonical_operation(transaction.draft_mut(), &still)
                .unwrap_err()
                .contains("moves nothing")
        );
        // An empty choice and a bad index are refused, not silently ignored.
        let nothing: Operation = serde_json::from_value(serde_json::json!({
            "op": "transform_points", "x_min": 9000, "dx": 1
        }))
        .unwrap();
        assert!(
            apply_canonical_operation(transaction.draft_mut(), &nothing)
                .unwrap_err()
                .contains("chose no points")
        );
        let missing: Operation = serde_json::from_value(serde_json::json!({
            "op": "transform_points", "points": [[0, 9]], "dx": 1
        }))
        .unwrap();
        assert_eq!(
            apply_canonical_operation(transaction.draft_mut(), &missing).unwrap_err(),
            "no point 0:9"
        );
        // The file path applies the same arithmetic.
        let mut glyph = Glyph::new("A");
        let mut contour = norad::Contour::default();
        for (x, y) in [(100.0, 0.0), (400.0, 0.0)] {
            contour.points.push(norad::ContourPoint::new(
                x,
                y,
                norad::PointType::Line,
                false,
                None,
                None,
            ));
        }
        glyph.contours.push(contour);
        glyph.width = 500.0;
        apply(&mut glyph, &widen).unwrap();
        apply(&mut glyph, &Operation::AdjustWidth { delta: 64.0 }).unwrap();
        assert_eq!(glyph.contours[0].points[1].x, 464.0);
        assert_eq!(glyph.width, 564.0);
    }

    fn fixture() -> (Font, EditBatch) {
        let mut font = Font::new();
        font.default_layer_mut().insert_glyph(Glyph::new("n"));
        let batch = EditBatch {
            task: "spacing-1".into(),
            reason: "Test spacing".into(),
            edits: vec![GlyphEdit {
                glyph: "n".into(),
                expected_revision: glyph_revision(font.get_glyph("n").unwrap()).unwrap(),
                operations: vec![Operation::SetWidth { width: 600.0 }],
            }],
        };
        (font, batch)
    }

    #[test]
    fn canonical_outline_replacement_preserves_unrelated_state_and_clears_components_explicitly() {
        use crate::outline::drawing::{DrawingContour, DrawingPoint, DrawingPointType};

        let project = Project::new_font("canonical.ufo".into());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer: layer.clone(),
        };
        let mut transaction = project.begin_document_layer_transaction(&address).unwrap();
        let width = transaction.draft().view().width();
        transaction
            .draft_mut()
            .add_component("B".into(), kurbo::Affine::translate((12.0, 34.0)))
            .unwrap();
        transaction
            .draft_mut()
            .add_anchor("top".into(), kurbo::Point::new(100.0, 700.0))
            .unwrap();
        let contour = DrawingContour {
            points: [(0.0, 0.0), (400.0, 0.0), (400.0, 700.0), (0.0, 700.0)]
                .into_iter()
                .map(|(x, y)| DrawingPoint {
                    x,
                    y,
                    kind: DrawingPointType::Line,
                    smooth: false,
                })
                .collect(),
        };
        apply_canonical_operation(
            transaction.draft_mut(),
            &Operation::SetOutline {
                contours: vec![contour.clone()],
                clear_components: false,
            },
        )
        .unwrap();
        let view = transaction.draft().view();
        assert_eq!(view.contours().count(), 1);
        assert_eq!(view.components().count(), 1);
        assert_eq!(view.anchors().count(), 1);
        assert_eq!(view.width(), width);
        assert_eq!(view.codepoints().collect::<Vec<_>>(), ['A']);

        let invalid = DrawingContour {
            points: vec![DrawingPoint {
                x: 0.0,
                y: 0.0,
                kind: DrawingPointType::Line,
                smooth: false,
            }],
        };
        assert!(
            apply_canonical_operation(
                transaction.draft_mut(),
                &Operation::SetOutline {
                    contours: vec![invalid],
                    clear_components: true,
                },
            )
            .is_err()
        );
        assert_eq!(transaction.draft().view().components().count(), 1);

        apply_canonical_operation(
            transaction.draft_mut(),
            &Operation::SetOutline {
                contours: vec![contour],
                clear_components: true,
            },
        )
        .unwrap();
        let view = transaction.draft().view();
        assert_eq!(view.components().count(), 0);
        assert_eq!(view.anchors().count(), 1);
        assert_eq!(view.width(), width);
        assert_eq!(view.codepoints().collect::<Vec<_>>(), ['A']);
    }

    #[test]
    fn canonical_project_proposal_installs_with_guarded_history() {
        let mut project = Project::new_font("canonical.ufo".into());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer: layer.clone(),
        };
        let original = project.document_layer("A", &layer).unwrap().width();
        let revision = canonical_glyph_revision(project.document_layer("A", &layer).unwrap())
            .expect("canonical GLIF revision");
        let batch = EditBatch {
            task: "canonical-spacing".into(),
            reason: "verify canonical proposal flow".into(),
            edits: vec![GlyphEdit {
                glyph: "A".into(),
                expected_revision: revision,
                operations: vec![Operation::SetWidth {
                    width: original + 31.0,
                }],
            }],
        };

        let summary = propose_project(&mut project, source, &batch).unwrap();
        assert_eq!(summary.glyphs, ["A"]);
        assert_eq!(
            project.document_layer("A", &layer).unwrap().width(),
            original
        );
        let installed =
            proposal::install_project(&mut project, source, &batch.task, None, true).unwrap();
        assert_eq!(installed.installed.installed, ["A"]);
        assert_eq!(installed.affected, std::slice::from_ref(&address));
        assert_eq!(installed.changes.len(), 1);
        assert_eq!(
            project.document_layer("A", &layer).unwrap().width(),
            original + 31.0
        );
        assert!(proposal::find_project(&project, source, &batch.task).is_err());
        project
            .replay_document_layer_history(&address, HistoryDirection::Undo)
            .unwrap();
        assert_eq!(
            project.document_layer("A", &layer).unwrap().width(),
            original
        );
    }

    #[test]
    fn last_install_removes_the_proposal_layer_from_save_and_reopen() {
        let scratch = Scratch::new();
        let path = scratch.0.join("Canonical.ufo");
        let mut project = Project::new_font(path.clone());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let batch = EditBatch {
            task: "saved-cleanly".into(),
            reason: "verify the empty layer container is removed".into(),
            edits: vec![GlyphEdit {
                glyph: "A".into(),
                expected_revision: canonical_glyph_revision(
                    project.document_layer("A", &layer).unwrap(),
                )
                .unwrap(),
                operations: vec![Operation::SetWidth { width: 701.0 }],
            }],
        };
        propose_project(&mut project, source, &batch).unwrap();
        let installed = proposal::install_project(&mut project, source, &batch.task, None, true)
            .unwrap()
            .installed;
        assert!(installed.layer_removed);
        project.save().unwrap();

        let saved = Font::load(&path).unwrap();
        assert!(
            saved
                .layers
                .get(&proposal::layer_name(&batch.task))
                .is_none()
        );
        let reopened = Project::load(&path).unwrap();
        assert!(proposal::list_project(&reopened, reopened.source_id(0).unwrap()).is_empty());
    }

    #[test]
    fn stale_canonical_install_keeps_the_proposal_and_does_not_mutate() {
        let mut project = Project::new_font("canonical.ufo".into());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let original = project.document_layer("A", &layer).unwrap().width();
        let batch = EditBatch {
            task: "stale-canonical".into(),
            reason: "verify stale guard".into(),
            edits: vec![GlyphEdit {
                glyph: "A".into(),
                expected_revision: canonical_glyph_revision(
                    project.document_layer("A", &layer).unwrap(),
                )
                .unwrap(),
                operations: vec![Operation::SetWidth {
                    width: original + 20.0,
                }],
            }],
        };
        propose_project(&mut project, source, &batch).unwrap();
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(original + 1.0)?;
                Ok(())
            })
            .unwrap();
        let before = project.document_revision();
        let installed =
            proposal::install_project(&mut project, source, &batch.task, None, true).unwrap();
        assert!(installed.installed.installed.is_empty());
        assert!(installed.installed.skipped[0].1.contains("stale"));
        assert_eq!(project.document_revision(), before);
        assert_eq!(
            project.document_layer("A", &layer).unwrap().width(),
            original + 1.0
        );
        assert!(proposal::find_project(&project, source, &batch.task).is_ok());
    }

    #[test]
    fn invalid_canonical_batch_does_not_publish_earlier_glyphs() {
        let mut project = Project::new_font("canonical.ufo".into());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let original_a = project.document_layer("A", &layer).unwrap().width();
        let revision = project.document_revision();
        let batch = EditBatch {
            task: "atomic-canonical".into(),
            reason: "verify complete staging".into(),
            edits: vec![
                GlyphEdit {
                    glyph: "A".into(),
                    expected_revision: canonical_glyph_revision(
                        project.document_layer("A", &layer).unwrap(),
                    )
                    .unwrap(),
                    operations: vec![Operation::SetWidth {
                        width: original_a + 20.0,
                    }],
                },
                GlyphEdit {
                    glyph: "B".into(),
                    expected_revision: canonical_glyph_revision(
                        project.document_layer("B", &layer).unwrap(),
                    )
                    .unwrap(),
                    operations: vec![Operation::SetPoint {
                        contour: usize::MAX,
                        point: 0,
                        x: 1.0,
                        y: 2.0,
                    }],
                },
            ],
        };

        assert!(propose_project(&mut project, source, &batch).is_err());
        assert_eq!(project.document_revision(), revision);
        assert_eq!(
            project.document_layer("A", &layer).unwrap().width(),
            original_a
        );
        assert!(proposal::list_project(&project, source).is_empty());
    }

    #[test]
    fn adopted_external_proposals_without_a_revision_fail_closed() {
        let mut project = Project::new_font("canonical.ufo".into());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let original = project.document_layer("A", &layer).unwrap().width();
        let mut external = Font::new();
        let snapshot = project.encode_ufo_source(source).unwrap();
        let mut proposed = snapshot.get_glyph("A").unwrap().clone();
        proposed.width = original + 90.0;
        proposal::write(&mut external, "external", [proposed]).unwrap();
        let external = Project::from_source(crate::font::project::SourceInput::from_font(
            external,
            PathBuf::from("external.ufo"),
        ))
        .expect("valid source fixture");
        let external_source = external.source_id(0).unwrap();

        let before_invalid = project.document_revision();
        assert!(
            proposal::adopt_external_project(
                &mut project,
                source,
                &external,
                external_source,
                "bad task",
            )
            .unwrap_err()
            .to_string()
            .contains("task must contain")
        );
        assert_eq!(project.document_revision(), before_invalid);

        proposal::adopt_external_project(
            &mut project,
            source,
            &external,
            external_source,
            "external",
        )
        .unwrap();
        let before = project.document_revision();
        let installed = proposal::install_project(&mut project, source, "external", None, true)
            .unwrap()
            .installed;
        assert!(installed.installed.is_empty());
        assert!(installed.skipped[0].1.contains("unguarded"));
        assert_eq!(project.document_revision(), before);
        assert_eq!(
            project.document_layer("A", &layer).unwrap().width(),
            original
        );
    }

    #[test]
    fn isolated_versions_hold_and_install_canonical_proposals() {
        let mut project = Project::new_font("canonical.ufo".into());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let original = project.document_layer("A", &layer).unwrap().width();
        crate::font::experiments::fork(&mut project, source, "branch", None, "test").unwrap();
        let batch = EditBatch {
            task: "branch-spacing".into(),
            reason: "verify isolated proposal".into(),
            edits: vec![GlyphEdit {
                glyph: "A".into(),
                expected_revision: canonical_glyph_revision(
                    project.experiments.versions["branch"]
                        .layer(&project.experiments.versions["branch"].default_address("A"))
                        .unwrap(),
                )
                .unwrap(),
                operations: vec![Operation::SetWidth {
                    width: original + 45.0,
                }],
            }],
        };
        let version = project.experiments.versions.get_mut("branch").unwrap();
        version.propose(&batch).unwrap();
        assert_eq!(version.proposals()[0].glyphs, ["A"]);
        assert_eq!(
            version
                .install_proposal(&batch.task, None, true)
                .unwrap()
                .installed,
            ["A"]
        );
        assert_eq!(
            version
                .layer(&version.default_address("A"))
                .unwrap()
                .width(),
            original + 45.0
        );
        assert_eq!(
            project.document_layer("A", &layer).unwrap().width(),
            original
        );
    }

    #[test]
    fn translation_moves_components_and_anchors_and_point_edits_are_exact() {
        let (mut font, mut batch) = fixture();
        let glyph = font.get_glyph_mut("n").unwrap();
        glyph.contours.push(norad::Contour::new(
            vec![norad::ContourPoint::new(
                10.0,
                20.0,
                norad::PointType::Move,
                false,
                None,
                None,
            )],
            None,
        ));
        glyph.components.push(norad::Component::new(
            norad::Name::new("base").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        glyph.anchors.push(norad::Anchor::new(
            5.0,
            6.0,
            Some(norad::Name::new("top").unwrap()),
            None,
            None,
        ));
        batch.edits[0].expected_revision = glyph_revision(glyph).unwrap();
        batch.edits[0].operations = vec![
            Operation::Translate { dx: 12.0, dy: 3.0 },
            Operation::SetPoint {
                contour: 0,
                point: 0,
                x: 23.0,
                y: 24.0,
            },
            Operation::SetAnchor {
                name: "bottom".into(),
                x: 0.0,
                y: -10.0,
            },
        ];
        propose(&mut font, &batch).unwrap();
        let proposed = font
            .layers
            .get(&proposal::layer_name(&batch.task))
            .unwrap()
            .get_glyph("n")
            .unwrap();
        assert_eq!(
            (
                proposed.contours[0].points[0].x,
                proposed.contours[0].points[0].y
            ),
            (23.0, 24.0)
        );
        assert_eq!(
            (
                proposed.components[0].transform.x_offset,
                proposed.components[0].transform.y_offset
            ),
            (12.0, 3.0)
        );
        assert_eq!((proposed.anchors[0].x, proposed.anchors[0].y), (17.0, 9.0));
        assert_eq!(proposed.anchors.len(), 2);
        assert_eq!(proposed.width, 0.0);
        assert_eq!(font.get_glyph("n").unwrap().contours[0].points[0].x, 10.0);
    }

    #[test]
    fn batch_is_atomic_and_requires_fresh_reads() {
        let (mut font, mut batch) = fixture();
        batch.edits[0].operations.push(Operation::SetPoint {
            contour: 99,
            point: 0,
            x: 1.0,
            y: 2.0,
        });
        assert!(propose(&mut font, &batch).is_err());
        assert!(proposal::list(&font).is_empty());
        assert_eq!(font.get_glyph("n").unwrap().width, 0.0);
        batch.edits[0].operations.pop();
        font.get_glyph_mut("n").unwrap().width = 5.0;
        assert!(propose(&mut font, &batch).unwrap_err().contains("stale"));
    }

    #[test]
    fn proposal_is_reviewable_and_stale_install_is_skipped() {
        let (mut font, batch) = fixture();
        propose(&mut font, &batch).unwrap();
        assert_eq!(font.get_glyph("n").unwrap().width, 0.0);
        assert!(propose(&mut font, &batch).is_err());
        font.get_glyph_mut("n").unwrap().width = 20.0;
        let installed =
            proposal::install(&mut font, &batch.task, None, true, &mut |_, _| {}).unwrap();
        assert!(installed.installed.is_empty());
        assert!(installed.skipped[0].1.contains("stale"));
        assert_eq!(font.get_glyph("n").unwrap().width, 20.0);
    }

    #[test]
    fn canonical_install_preserves_object_identity_metadata_and_undo() {
        let mut font = Font::new();
        font.default_layer_mut().insert_glyph(Glyph::new("base"));
        let mut glyph = Glyph::new("A");
        glyph.width = 500.125;
        glyph.codepoints.insert('A');
        glyph.note = Some("retain note".into());
        glyph
            .lib
            .insert("future.key".into(), plist::Value::String("exact".into()));
        glyph.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(100.0, 0.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        glyph.components.push(norad::Component::new(
            norad::Name::new("base").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        glyph.anchors.push(norad::Anchor::new(
            50.0,
            100.0,
            Some(norad::Name::new("top").unwrap()),
            None,
            None,
        ));
        font.default_layer_mut().insert_glyph(glyph);
        let mut project = Project::from_source(crate::font::project::SourceInput::from_font(
            font,
            PathBuf::from("IdentityProposal.ufo"),
        ))
        .expect("valid source fixture");
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer: layer.clone(),
        };
        let before = project.document_layer("A", &layer).unwrap();
        let contour_id = before.contours().next().unwrap().id();
        let point_ids = before
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>();
        let component_id = before.components().next().unwrap().id();
        let anchor_id = before.anchors().next().unwrap().id();
        let batch = EditBatch {
            task: "identity".into(),
            reason: "preserve canonical identities".into(),
            edits: vec![GlyphEdit {
                glyph: "A".into(),
                expected_revision: canonical_glyph_revision(before).unwrap(),
                operations: vec![Operation::Translate { dx: 12.0, dy: 3.0 }],
            }],
        };
        propose_project(&mut project, source, &batch).unwrap();
        proposal::install_project(&mut project, source, &batch.task, None, true).unwrap();

        let installed = project.document_layer("A", &layer).unwrap();
        assert_eq!(installed.contours().next().unwrap().id(), contour_id);
        assert_eq!(
            installed
                .contours()
                .next()
                .unwrap()
                .points()
                .map(|point| point.id())
                .collect::<Vec<_>>(),
            point_ids
        );
        assert_eq!(installed.components().next().unwrap().id(), component_id);
        assert_eq!(installed.anchors().next().unwrap().id(), anchor_id);
        assert_eq!(
            installed
                .contours()
                .next()
                .unwrap()
                .points()
                .next()
                .unwrap()
                .position(),
            kurbo::Point::new(12.0, 3.0)
        );
        let projected = project.encode_ufo_source(source).unwrap();
        let projected = projected.get_glyph("A").unwrap();
        assert_eq!(projected.note.as_deref(), Some("retain note"));
        assert_eq!(
            projected.lib.get("future.key"),
            Some(&plist::Value::String("exact".into()))
        );
        assert_eq!(projected.codepoints.iter().collect::<Vec<_>>(), ['A']);

        project
            .replay_document_layer_history(&address, HistoryDirection::Undo)
            .unwrap();
        assert_eq!(
            project
                .document_layer("A", &layer)
                .unwrap()
                .contours()
                .next()
                .unwrap()
                .points()
                .next()
                .unwrap()
                .position(),
            kurbo::Point::ZERO
        );
    }

    #[test]
    fn fresh_install_preserves_metadata_and_invalid_numbers_fail() {
        let (mut font, mut batch) = fixture();
        batch.edits[0].operations[0] = Operation::SetWidth { width: f64::NAN };
        assert!(propose(&mut font, &batch).is_err());
        batch.edits[0].operations[0] = Operation::SetWidth { width: 600.0 };
        propose(&mut font, &batch).unwrap();
        let installed =
            proposal::install(&mut font, &batch.task, None, true, &mut |_, _| {}).unwrap();
        assert_eq!(installed.installed, ["n"]);
        assert_eq!(font.get_glyph("n").unwrap().width, 600.0);
        assert!(font.get_glyph("n").unwrap().lib.is_empty());
    }

    fn named_cubic_oval_project() -> (Project, GlyphLayerAddress) {
        let mut font = Font::new();
        let mut glyph = Glyph::new("O");
        glyph.width = 700.0;
        let pt = |x, y, typ, smooth, name: Option<&str>, ident: Option<&str>| {
            norad::ContourPoint::new(
                x,
                y,
                typ,
                smooth,
                name.map(|n| norad::Name::new(n).unwrap()),
                ident.map(|id| norad::Identifier::new(id).unwrap()),
            )
        };
        // Closed 4-node cubic oval: bottom, right, top, left.
        glyph.contours.push(norad::Contour::new(
            vec![
                pt(
                    350.0,
                    0.0,
                    norad::PointType::Curve,
                    true,
                    Some("bottom"),
                    Some("outer.bottom"),
                ),
                pt(500.0, 0.0, norad::PointType::OffCurve, false, None, None),
                pt(600.0, 150.0, norad::PointType::OffCurve, false, None, None),
                pt(
                    600.0,
                    350.0,
                    norad::PointType::Curve,
                    true,
                    Some("right"),
                    Some("outer.right"),
                ),
                pt(600.0, 550.0, norad::PointType::OffCurve, false, None, None),
                pt(500.0, 700.0, norad::PointType::OffCurve, false, None, None),
                pt(
                    350.0,
                    700.0,
                    norad::PointType::Curve,
                    true,
                    Some("top"),
                    None,
                ),
                pt(200.0, 700.0, norad::PointType::OffCurve, false, None, None),
                pt(100.0, 550.0, norad::PointType::OffCurve, false, None, None),
                pt(
                    100.0,
                    350.0,
                    norad::PointType::Curve,
                    true,
                    Some("left"),
                    None,
                ),
                pt(100.0, 150.0, norad::PointType::OffCurve, false, None, None),
                pt(200.0, 0.0, norad::PointType::OffCurve, false, None, None),
            ],
            Some(norad::Identifier::new("outer").unwrap()),
        ));
        font.default_layer_mut().insert_glyph(glyph);
        let project = Project::from_source(crate::font::project::SourceInput::from_font(
            font,
            PathBuf::from("NamedOval.ufo"),
        ))
        .expect("valid oval fixture");
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        (
            project,
            GlyphLayerAddress {
                glyph: "O".into(),
                layer,
            },
        )
    }

    #[test]
    fn named_node_move_set_transform_and_scale_handle_work() {
        let (project, address) = named_cubic_oval_project();
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();

        // MoveNode carries incoming and outgoing handles by default.
        let move_op: Operation = serde_json::from_value(serde_json::json!({
            "op": "move_node",
            "node": "outer.right",
            "dx": 20.0,
            "dy": -10.0
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &move_op).unwrap();
        let pts: Vec<_> = tx
            .draft()
            .view()
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.position())
            .collect();
        assert_eq!(pts[2], kurbo::Point::new(620.0, 140.0));
        assert_eq!(pts[3], kurbo::Point::new(620.0, 340.0));
        assert_eq!(pts[4], kurbo::Point::new(620.0, 540.0));

        // MoveNode with carry_handles=false leaves handles put; supports contour.name fallback.
        let move_only: Operation = serde_json::from_value(serde_json::json!({
            "op": "move_node",
            "node": "outer.top",
            "dx": 0.0,
            "dy": 15.0,
            "carry_handles": false
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &move_only).unwrap();
        let pts: Vec<_> = tx
            .draft()
            .view()
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.position())
            .collect();
        assert_eq!(pts[5], kurbo::Point::new(500.0, 700.0));
        assert_eq!(pts[6], kurbo::Point::new(350.0, 715.0));
        assert_eq!(pts[7], kurbo::Point::new(200.0, 700.0));

        // SetNamedPoint addresses `.out` handle directly and unique bare point name.
        let set_out: Operation = serde_json::from_value(serde_json::json!({
            "op": "set_named_point",
            "node": "outer.right.out",
            "x": 620.0,
            "y": 500.0
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &set_out).unwrap();
        assert_eq!(
            tx.draft()
                .view()
                .contours()
                .next()
                .unwrap()
                .points()
                .nth(4)
                .unwrap()
                .position(),
            kurbo::Point::new(620.0, 500.0)
        );

        // ScaleHandle scales incoming handle relative to outer.right (620, 340):
        // incoming was (620, 140) -> vector (0, -200) * 0.5 = (0, -100) -> (620, 240).
        let scale_in: Operation = serde_json::from_value(serde_json::json!({
            "op": "scale_handle",
            "node": "outer.right",
            "side": "in",
            "ratio": 0.5
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &scale_in).unwrap();
        assert_eq!(
            tx.draft()
                .view()
                .contours()
                .next()
                .unwrap()
                .points()
                .nth(2)
                .unwrap()
                .position(),
            kurbo::Point::new(620.0, 240.0)
        );

        // TransformPoints accepts named nodes including `.in` handles and bare unique names.
        let transform_named: Operation = serde_json::from_value(serde_json::json!({
            "op": "transform_points",
            "nodes": ["left", "left.in"],
            "dx": -12.0
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &transform_named).unwrap();
        let pts: Vec<_> = tx
            .draft()
            .view()
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.position())
            .collect();
        assert_eq!(pts[8], kurbo::Point::new(88.0, 550.0));
        assert_eq!(pts[9], kurbo::Point::new(88.0, 350.0));

        // Negative ratio and unknown selector fail cleanly.
        assert!(
            apply_canonical_operation(
                tx.draft_mut(),
                &Operation::ScaleHandle {
                    node: "outer.right".into(),
                    side: HandleSide::Both,
                    ratio: -0.5,
                },
            )
            .is_err()
        );
        assert!(
            apply_canonical_operation(
                tx.draft_mut(),
                &Operation::MoveNode {
                    node: "missing.node".into(),
                    dx: 1.0,
                    dy: 0.0,
                    carry_handles: true,
                },
            )
            .unwrap_err()
            .contains("unknown node selector")
        );
    }

    #[test]
    fn enforce_tangent_projects_handles_preserving_length() {
        let (project, address) = named_cubic_oval_project();
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();

        // Skew outer.right handles off vertical: in at (660, 270) [len 100], out at (540, 430) [len 100].
        apply_canonical_operation(
            tx.draft_mut(),
            &Operation::SetNamedPoint {
                node: "outer.right.in".into(),
                x: 660.0,
                y: 270.0,
            },
        )
        .unwrap();
        apply_canonical_operation(
            tx.draft_mut(),
            &Operation::SetNamedPoint {
                node: "outer.right.out".into(),
                x: 540.0,
                y: 430.0,
            },
        )
        .unwrap();

        let enforce_v: Operation = serde_json::from_value(serde_json::json!({
            "op": "enforce_tangent",
            "node": "outer.right",
            "tangent": "vertical"
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &enforce_v).unwrap();
        let pts: Vec<_> = tx
            .draft()
            .view()
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.position())
            .collect();
        assert!((pts[2].x - 600.0).abs() < 1e-6);
        assert!((pts[2].y - 250.0).abs() < 1e-6);
        assert!((pts[4].x - 600.0).abs() < 1e-6);
        assert!((pts[4].y - 450.0).abs() < 1e-6);

        // Enforce an explicit 45-degree tangent on outer.bottom.
        let enforce_45: Operation = serde_json::from_value(serde_json::json!({
            "op": "enforce_tangent",
            "node": "outer.bottom",
            "tangent": {"degrees": 45.0}
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &enforce_45).unwrap();
        let pts: Vec<_> = tx
            .draft()
            .view()
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.position())
            .collect();
        let out_vec = pts[1] - pts[0];
        assert!((out_vec.hypot() - 150.0).abs() < 1e-6);
        assert!((out_vec.x - out_vec.y).abs() < 1e-6);
    }

    #[test]
    fn boolean_contours_expand_strokes_and_cleanup_handles_work() {
        use crate::outline::drawing::{DrawingContour, DrawingPoint, DrawingPointType};
        use kurbo::Shape as _;

        let project = Project::new_font("GeometryOps.ufo".into());
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer,
        };
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();

        let rect = |x: f64| DrawingContour {
            points: [(x, 0.0), (x + 100.0, 0.0), (x + 100.0, 100.0), (x, 100.0)]
                .into_iter()
                .map(|(px, py)| DrawingPoint {
                    x: px,
                    y: py,
                    kind: DrawingPointType::Line,
                    smooth: false,
                })
                .collect(),
        };
        apply_canonical_operation(
            tx.draft_mut(),
            &Operation::SetOutline {
                contours: vec![rect(0.0), rect(50.0)],
                clear_components: false,
            },
        )
        .unwrap();

        // Union two overlapping 100x100 squares shifted by 50 -> single 150x100 contour (area 15000).
        let union_op: Operation = serde_json::from_value(serde_json::json!({
            "op": "boolean_contours",
            "operation": "union"
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &union_op).unwrap();
        assert_eq!(tx.draft().view().contours().count(), 1);
        let area =
            crate::outline::glyph_paths::ordinary_layer_contours_to_bezpath(tx.draft().view())
                .area()
                .abs();
        assert!(
            (area - 15_000.0).abs() < 1.0,
            "expected area 15000, got {area}"
        );

        // Expand crossing open centerlines into one merged non-overlapping outline.
        let h_bar = DrawingContour {
            points: vec![
                DrawingPoint {
                    x: 100.0,
                    y: 300.0,
                    kind: DrawingPointType::Move,
                    smooth: false,
                },
                DrawingPoint {
                    x: 500.0,
                    y: 300.0,
                    kind: DrawingPointType::Line,
                    smooth: false,
                },
            ],
        };
        let v_bar = DrawingContour {
            points: vec![
                DrawingPoint {
                    x: 300.0,
                    y: 100.0,
                    kind: DrawingPointType::Move,
                    smooth: false,
                },
                DrawingPoint {
                    x: 300.0,
                    y: 500.0,
                    kind: DrawingPointType::Line,
                    smooth: false,
                },
            ],
        };
        apply_canonical_operation(
            tx.draft_mut(),
            &Operation::SetOutline {
                contours: vec![h_bar, v_bar],
                clear_components: false,
            },
        )
        .unwrap();
        let expand_op: Operation = serde_json::from_value(serde_json::json!({
            "op": "expand_strokes",
            "width": 60.0
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &expand_op).unwrap();
        assert_eq!(tx.draft().view().contours().count(), 1);
        assert!(tx.draft().view().contours().next().unwrap().is_closed());

        // CleanupHandles retracts degenerate zero-length cubic handle pairs into lines.
        let degenerate = DrawingContour {
            points: vec![
                DrawingPoint {
                    x: 0.0,
                    y: 0.0,
                    kind: DrawingPointType::Line,
                    smooth: false,
                },
                DrawingPoint {
                    x: 0.0,
                    y: 0.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 200.0,
                    y: 0.0,
                    kind: DrawingPointType::Offcurve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 200.0,
                    y: 0.0,
                    kind: DrawingPointType::Curve,
                    smooth: false,
                },
                DrawingPoint {
                    x: 200.0,
                    y: 200.0,
                    kind: DrawingPointType::Line,
                    smooth: false,
                },
            ],
        };
        apply_canonical_operation(
            tx.draft_mut(),
            &Operation::SetOutline {
                contours: vec![degenerate],
                clear_components: false,
            },
        )
        .unwrap();
        assert_eq!(
            tx.draft()
                .view()
                .contours()
                .next()
                .unwrap()
                .points()
                .count(),
            5
        );
        let cleanup_op: Operation = serde_json::from_value(serde_json::json!({
            "op": "cleanup_handles"
        }))
        .unwrap();
        apply_canonical_operation(tx.draft_mut(), &cleanup_op).unwrap();
        let cleaned_points: Vec<_> = tx
            .draft()
            .view()
            .contours()
            .next()
            .unwrap()
            .points()
            .collect();
        assert_eq!(cleaned_points.len(), 3);
        assert!(
            cleaned_points
                .iter()
                .all(|point| point.point_type() == LayerPointType::Line)
        );
    }
}
