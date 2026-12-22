// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Cleanup, fitting, path effects, and contour replacement commands.

use super::*;
use crate::font::model::font_info::CanonicalGuideline;

/// Target edge or center line for [`LayerEditDraft::align_selected`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignAxis {
    /// Align to the minimum x-coordinate of the selection bounding box.
    Left,
    /// Align to the horizontal center of the selection bounding box.
    CenterX,
    /// Align to the maximum x-coordinate of the selection bounding box.
    Right,
    /// Align to the maximum y-coordinate of the selection bounding box.
    Top,
    /// Align to the vertical center of the selection bounding box.
    CenterY,
    /// Align to the minimum y-coordinate of the selection bounding box.
    Bottom,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SelectedTarget {
    Point(u64),
    Anchor(u64),
}

impl LayerEditDraft {
    /// Remove duplicate zero-length line endpoints while retaining every surviving object.
    ///
    /// Returns the number of removed points.
    pub fn tidy_contours(&mut self) -> usize {
        let mut removed = 0_usize;
        for shape in &mut self.layer.shapes {
            let Shape::Path(path) = shape else {
                continue;
            };
            let contour_id =
                ContourId(read_id(&path.format_specific).expect("canonical contour identity"));
            let preserved = self
                .preserved
                .contours
                .iter_mut()
                .find(|candidate| candidate.id == contour_id)
                .expect("canonical contour preservation");
            let mut index = 1;
            while index < path.nodes.len() {
                let previous = &path.nodes[index - 1];
                let point = &path.nodes[index];
                let duplicate = point.nodetype == NodeType::Line
                    && previous.nodetype != NodeType::OffCurve
                    && (point.x - previous.x).abs() < 0.01
                    && (point.y - previous.y).abs() < 0.01;
                if duplicate {
                    path.nodes.remove(index);
                    preserved.points.remove(index);
                    removed += 1;
                } else {
                    index += 1;
                }
            }
            if path.closed && path.nodes.len() > 2 {
                let first = &path.nodes[0];
                let last = path.nodes.last().expect("closed contour has nodes");
                if last.nodetype == NodeType::Line
                    && first.nodetype != NodeType::OffCurve
                    && (last.x - first.x).abs() < 0.01
                    && (last.y - first.y).abs() < 0.01
                {
                    path.nodes.pop();
                    preserved.points.pop();
                    removed += 1;
                }
            }
        }
        removed
    }

    /// Move contour points to the nearest intersection of a square grid with `spacing` units
    /// between lines and a line through the origin.
    ///
    /// With an empty `selected`, every point moves; otherwise only the selected points, on-curve
    /// or off-curve, move. Points already on the grid stay put, and a spacing that is not
    /// positive moves nothing. Returns whether any point moved.
    pub fn snap_points_to_grid(
        &mut self,
        selected: &[PointId],
        spacing: f64,
    ) -> Result<bool, DocumentEditError> {
        for id in selected {
            if self.node(*id).is_none() {
                return Err(DocumentEditError::MissingPoint(*id));
            }
        }
        if spacing.is_nan() || spacing <= 0.0 {
            return Ok(false);
        }
        let selected: HashSet<_> = selected.iter().map(|id| id.0).collect();
        let snap = |value| crate::outline::point_ops::snap_to_spacing(value, spacing);
        let mut moved = false;
        for node in self
            .layer
            .shapes
            .iter_mut()
            .filter_map(Shape::as_path_mut)
            .flat_map(|path| &mut path.nodes)
        {
            if !selected.is_empty()
                && !selected
                    .contains(&read_id(&node.format_specific).expect("canonical point identity"))
            {
                continue;
            }
            let snapped = (snap(node.x), snap(node.y));
            if (node.x, node.y) != snapped {
                (node.x, node.y) = snapped;
                moved = true;
            }
        }
        Ok(moved)
    }

    /// Round every canonical contour point to integer coordinates.
    ///
    /// Stable identities and source metadata remain attached to their points. Returns the number
    /// of points that moved.
    pub fn round_coordinates(&mut self) -> usize {
        let mut moved = 0_usize;
        for node in self
            .layer
            .shapes
            .iter_mut()
            .filter_map(Shape::as_path_mut)
            .flat_map(|path| &mut path.nodes)
        {
            let rounded = (node.x.round(), node.y.round());
            if (node.x, node.y) != rounded {
                node.x = rounded.0;
                node.y = rounded.1;
                moved += 1;
            }
        }
        moved
    }

    /// Rewind canonical contours to counterclockwise outers and clockwise holes.
    ///
    /// Contours and points retain their stable identities and source metadata. Returns the number
    /// of contours reversed.
    pub fn correct_path_directions(&mut self) -> Result<usize, DocumentEditError> {
        self.correct_contour_winding(false)
    }

    /// Normalize closed outlines to the selected exterior winding in font coordinates.
    pub fn correct_contour_winding(&mut self, clockwise: bool) -> Result<usize, DocumentEditError> {
        use kurbo::Shape as _;

        let layer = self.view();
        let contours: Vec<_> = layer
            .contours()
            .filter(|contour| contour.is_closed())
            .collect();
        let paths: Vec<_> = contours
            .iter()
            .map(|contour| crate::outline::glyph_paths::ordinary_contour_to_bezpath(*contour))
            .collect();
        let mut selected = Vec::new();
        for (index, contour) in contours.iter().enumerate() {
            let Some(first) = contour.points().next() else {
                continue;
            };
            let Some(start) = paths[index].segments().next().map(|seg| seg.start()) else {
                continue;
            };
            let depth = paths
                .iter()
                .enumerate()
                .filter(|(other, path)| *other != index && path.contains(start))
                .count();
            let area = paths[index].area();
            let wants_counterclockwise = (depth % 2 == 0) != clockwise;
            if (wants_counterclockwise && area < 0.0) || (!wants_counterclockwise && area > 0.0) {
                selected.push(first.id());
            }
        }
        if selected.is_empty() {
            return Ok(0);
        }
        self.reverse_contours(&selected)?;
        Ok(selected.len())
    }

    /// Reorder the layer's path shapes according to `order`, where `order[new] = old`.
    ///
    /// Component slots keep their positions and every contour/point retains its stable identity
    /// and preserved metadata. Returns whether the contour order changed.
    pub fn reorder_contours(&mut self, order: &[usize]) -> Result<bool, DocumentEditError> {
        let path_slots: Vec<usize> = self
            .layer
            .shapes
            .iter()
            .enumerate()
            .filter_map(|(index, shape)| matches!(shape, Shape::Path(_)).then_some(index))
            .collect();
        let count = path_slots.len();
        if order.len() != count {
            return Ok(false);
        }
        let mut seen = vec![false; count];
        for &old_index in order {
            if old_index >= count || seen[old_index] {
                return Ok(false);
            }
            seen[old_index] = true;
        }
        if order
            .iter()
            .enumerate()
            .all(|(new_i, &old_i)| new_i == old_i)
        {
            return Ok(false);
        }
        let old_paths: Vec<Shape> = path_slots
            .iter()
            .map(|&slot| self.layer.shapes[slot].clone())
            .collect();
        for (&slot, &old_index) in path_slots.iter().zip(order) {
            self.layer.shapes[slot] = old_paths[old_index].clone();
        }
        let ordered_ids: Vec<ContourId> = self
            .layer
            .shapes
            .iter()
            .filter_map(Shape::as_path)
            .filter_map(|path| read_id(&path.format_specific).map(ContourId))
            .collect();
        let mut preserved = std::mem::take(&mut self.preserved.contours);
        let mut reordered = Vec::with_capacity(preserved.len());
        for id in ordered_ids {
            if let Some(pos) = preserved.iter().position(|entry| entry.id == id) {
                reordered.push(preserved.remove(pos));
            }
        }
        reordered.extend(preserved);
        self.preserved.contours = reordered;
        Ok(true)
    }

    /// Align this layer's contour order, closed-contour winding directions, and closed start points
    /// to best match `reference`, preserving all object identities and source metadata.
    ///
    /// Returns the number of structural adjustments made (reorders, reversals, and start rotations).
    pub fn match_contour_structure_to(
        &mut self,
        reference: LayerView<'_>,
    ) -> Result<usize, DocumentEditError> {
        use kurbo::Shape as _;

        let ref_contours: Vec<_> = reference.contours().collect();
        let cur_contours: Vec<_> = self.view().contours().collect();
        let count = ref_contours.len();
        if count == 0 || count != cur_contours.len() {
            return Ok(0);
        }

        let metrics = |contour: ContourView<'_>| {
            let pts: Vec<_> = contour.points().map(|p| p.position()).collect();
            let n = pts.len().max(1) as f64;
            let cx = pts.iter().map(|p| p.x).sum::<f64>() / n;
            let cy = pts.iter().map(|p| p.y).sum::<f64>() / n;
            let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
            for p in &pts {
                min_x = min_x.min(p.x);
                max_x = max_x.max(p.x);
                min_y = min_y.min(p.y);
                max_y = max_y.max(p.y);
            }
            let width = if pts.is_empty() { 0.0 } else { max_x - min_x };
            let height = if pts.is_empty() { 0.0 } else { max_y - min_y };
            (
                (contour.is_closed(), contour.is_hyper(), pts.len()),
                kurbo::Point::new(cx, cy),
                width,
                height,
            )
        };
        let ref_meta: Vec<_> = ref_contours.iter().copied().map(metrics).collect();
        let cur_meta: Vec<_> = cur_contours.iter().copied().map(metrics).collect();

        let pair_cost = |r: usize, c: usize| -> Option<f64> {
            if ref_meta[r].0 != cur_meta[c].0 {
                return None;
            }
            let dc = ref_meta[r].1 - cur_meta[c].1;
            let dw = ref_meta[r].2 - cur_meta[c].2;
            let dh = ref_meta[r].3 - cur_meta[c].3;
            Some(dc.hypot2() + dw * dw + dh * dh)
        };

        let mut changes = 0_usize;
        if let Some(order) = best_contour_assignment(count, &pair_cost)
            && self.reorder_contours(&order)?
        {
            changes += 1;
        }

        for (index, &ref_contour) in ref_contours.iter().enumerate() {
            if !ref_contour.is_closed() || ref_contour.is_hyper() {
                continue;
            }
            let area_ref =
                crate::outline::glyph_paths::ordinary_contour_to_bezpath(ref_contour).area();
            let needs_reverse = {
                let Some(cur_contour) = self.view().contours().nth(index) else {
                    continue;
                };
                if !cur_contour.is_closed() || cur_contour.is_hyper() {
                    continue;
                }
                let area_cur =
                    crate::outline::glyph_paths::ordinary_contour_to_bezpath(cur_contour).area();
                if area_ref.abs() >= 1e-3
                    && area_cur.abs() >= 1e-3
                    && (area_ref > 0.0) != (area_cur > 0.0)
                {
                    cur_contour.points().next().map(|point| point.id())
                } else {
                    None
                }
            };
            if let Some(first_id) = needs_reverse {
                self.reverse_contours(&[first_id])?;
                changes += 1;
            }

            let best_start = {
                let Some(cur_contour) = self.view().contours().nth(index) else {
                    continue;
                };
                let ref_pts: Vec<_> = ref_contour
                    .points()
                    .map(|p| (p.position(), p.point_type()))
                    .collect();
                let cur_pts: Vec<_> = cur_contour
                    .points()
                    .map(|p| (p.id(), p.position(), p.point_type()))
                    .collect();
                let m = ref_pts.len();
                if m == 0 || cur_pts.len() != m {
                    None
                } else {
                    let centroid = |iter: &[(kurbo::Point, LayerPointType)]| {
                        let sum = iter
                            .iter()
                            .fold(kurbo::Vec2::ZERO, |acc, (p, _)| acc + p.to_vec2());
                        (sum / m as f64).to_point()
                    };
                    let c_ref = centroid(&ref_pts);
                    let c_cur = (cur_pts
                        .iter()
                        .fold(kurbo::Vec2::ZERO, |acc, (_, p, _)| acc + p.to_vec2())
                        / m as f64)
                        .to_point();
                    let mut best: Option<(usize, f64)> = None;
                    for shift in 0..m {
                        if cur_pts[shift].2 == LayerPointType::OffCurve {
                            continue;
                        }
                        if (0..m).any(|k| cur_pts[(shift + k) % m].2 != ref_pts[k].1) {
                            continue;
                        }
                        let score: f64 = (0..m)
                            .map(|k| {
                                let a = cur_pts[(shift + k) % m].1 - c_cur;
                                let b = ref_pts[k].0 - c_ref;
                                (a - b).hypot2()
                            })
                            .sum();
                        if best.is_none_or(|(_, best_score)| score < best_score - 1e-6) {
                            best = Some((shift, score));
                        }
                    }
                    best.and_then(|(shift, _)| (shift != 0).then_some(cur_pts[shift].0))
                }
            };
            if let Some(start_id) = best_start
                && self.set_contour_start(start_id)?
            {
                changes += 1;
            }
        }
        Ok(changes)
    }

    /// Harmonize smooth-node handle proportions on this layer to match `reference`, eliminating
    /// cross-master interpolation kinks without moving any on-curve points.
    ///
    /// Returns the number of kinks harmonized.
    pub fn harmonize_interpolation_kinks(
        &mut self,
        reference: LayerView<'_>,
    ) -> Result<usize, DocumentEditError> {
        let kinks = crate::font::contour_interpolation_kinks(reference, self.view());
        if kinks.is_empty() {
            return Ok(0);
        }
        let mut replacements: HashMap<u64, kurbo::Point> = HashMap::new();
        let mut fixed = 0_usize;
        let contours: Vec<_> = self.view().contours().collect();
        for kink in kinks {
            let Some(&contour) = contours.get(kink.contour_index) else {
                continue;
            };
            let pts: Vec<_> = contour.points().collect();
            let n = pts.len();
            if n < 3 || kink.point_index >= n {
                continue;
            }
            let prev = (kink.point_index + n - 1) % n;
            let next = (kink.point_index + 1) % n;
            let p = pts[kink.point_index].position();
            let p_in = pts[prev].position();
            let p_out = pts[next].position();
            let prev_off = pts[prev].point_type() == LayerPointType::OffCurve;
            let next_off = pts[next].point_type() == LayerPointType::OffCurve;
            let d_in = (p - p_in).hypot();
            let d_out = (p_out - p).hypot();
            let span = d_in + d_out;
            let r = kink.reference_ratio.clamp(0.05, 0.95);
            if span < 1e-3 {
                continue;
            }
            let tangent = p_out - p_in;
            let t_len = tangent.hypot();
            if t_len < 1e-6 {
                continue;
            }
            let dir = tangent / t_len;
            match (prev_off, next_off) {
                (true, true) => {
                    let new_in = p - dir * (span * r);
                    let new_out = p + dir * (span * (1.0 - r));
                    ensure_finite(&[new_in.x, new_in.y, new_out.x, new_out.y])?;
                    replacements.insert(pts[prev].id().0, new_in);
                    replacements.insert(pts[next].id().0, new_out);
                    fixed += 1;
                }
                (false, true) => {
                    let target_out = (d_in * (1.0 - r) / r).clamp(d_out * 0.1, d_out * 10.0);
                    let new_out = p + dir * target_out;
                    ensure_finite(&[new_out.x, new_out.y])?;
                    replacements.insert(pts[next].id().0, new_out);
                    fixed += 1;
                }
                (true, false) => {
                    let target_in = (d_out * r / (1.0 - r)).clamp(d_in * 0.1, d_in * 10.0);
                    let new_in = p - dir * target_in;
                    ensure_finite(&[new_in.x, new_in.y])?;
                    replacements.insert(pts[prev].id().0, new_in);
                    fixed += 1;
                }
                (false, false) => {}
            }
        }
        if replacements.is_empty() {
            return Ok(0);
        }
        for node in self
            .layer
            .shapes
            .iter_mut()
            .filter_map(Shape::as_path_mut)
            .flat_map(|path| &mut path.nodes)
        {
            let id = read_id(&node.format_specific).expect("canonical point identity");
            if let Some(position) = replacements.get(&id) {
                node.x = position.x;
                node.y = position.y;
            }
        }
        Ok(fixed)
    }

    /// Scale selected cubic handles to a fraction of their tangent-intersection maximum.
    ///
    /// An empty selection fits every cubic segment. Existing point identities and source metadata
    /// remain attached to moved controls. Returns whether any control moved.
    pub fn fit_curve_handles(
        &mut self,
        selected: &[PointId],
        fraction: f64,
    ) -> Result<bool, DocumentEditError> {
        if !(0.01..=1.5).contains(&fraction) {
            return Ok(false);
        }
        for id in selected {
            if self.node(*id).is_none() {
                return Err(DocumentEditError::MissingPoint(*id));
            }
        }
        let selected: HashSet<_> = selected.iter().map(|id| id.0).collect();
        let fit_all = selected.is_empty();
        let cross =
            |first: kurbo::Vec2, second: kurbo::Vec2| first.x * second.y - first.y * second.x;
        let mut replacements = HashMap::new();
        for path in self.layer.paths() {
            let count = path.nodes.len();
            if count < 4 {
                continue;
            }
            for end in 0..count {
                if path.nodes[end].nodetype != NodeType::Curve {
                    continue;
                }
                let second_control = (end + count - 1) % count;
                let first_control = (end + count - 2) % count;
                let start = (end + count - 3) % count;
                if path.nodes[first_control].nodetype != NodeType::OffCurve
                    || path.nodes[second_control].nodetype != NodeType::OffCurve
                    || path.nodes[start].nodetype == NodeType::OffCurve
                {
                    continue;
                }
                if !fit_all
                    && ![start, first_control, second_control, end]
                        .iter()
                        .any(|index| {
                            read_id(&path.nodes[*index].format_specific)
                                .is_some_and(|id| selected.contains(&id))
                        })
                {
                    continue;
                }
                let start_point = kurbo::Point::new(path.nodes[start].x, path.nodes[start].y);
                let first_point =
                    kurbo::Point::new(path.nodes[first_control].x, path.nodes[first_control].y);
                let second_point =
                    kurbo::Point::new(path.nodes[second_control].x, path.nodes[second_control].y);
                let end_point = kurbo::Point::new(path.nodes[end].x, path.nodes[end].y);
                let first_direction = first_point - start_point;
                let second_direction = second_point - end_point;
                if first_direction.hypot() < 1e-9 || second_direction.hypot() < 1e-9 {
                    continue;
                }
                let first_direction = first_direction / first_direction.hypot();
                let second_direction = second_direction / second_direction.hypot();
                let denominator = cross(first_direction, second_direction);
                if denominator.abs() < 1e-9 {
                    continue;
                }
                let between = end_point - start_point;
                let first_maximum = cross(between, second_direction) / denominator;
                let second_maximum = cross(between, first_direction) / denominator;
                if first_maximum <= 0.0 || second_maximum <= 0.0 {
                    continue;
                }
                let first = start_point + first_direction * (first_maximum * fraction);
                let second = end_point + second_direction * (second_maximum * fraction);
                let first = kurbo::Point::new(first.x.round(), first.y.round());
                let second = kurbo::Point::new(second.x.round(), second.y.round());
                ensure_finite(&[first.x, first.y, second.x, second.y])?;
                if first != first_point {
                    replacements.insert(
                        read_id(&path.nodes[first_control].format_specific)
                            .expect("canonical point identity"),
                        first,
                    );
                }
                if second != second_point {
                    replacements.insert(
                        read_id(&path.nodes[second_control].format_specific)
                            .expect("canonical point identity"),
                        second,
                    );
                }
            }
        }
        if replacements.is_empty() {
            return Ok(false);
        }
        for node in self
            .layer
            .shapes
            .iter_mut()
            .filter_map(Shape::as_path_mut)
            .flat_map(|path| &mut path.nodes)
        {
            let id = read_id(&node.format_specific).expect("canonical point identity");
            if let Some(position) = replacements.get(&id) {
                node.x = position.x;
                node.y = position.y;
            }
        }
        Ok(true)
    }

    /// Insert missing extrema on ordinary cubic and quadratic segments, including implied endpoints.
    ///
    /// Subdivision retains full precision and surviving point identities.
    /// An empty selection considers the whole layer.
    pub fn add_extreme_points(&mut self, selected: &[PointId]) -> Result<bool, DocumentEditError> {
        use kurbo::ParamCurveExtrema as _;

        for id in selected {
            if self.node(*id).is_none() {
                return Err(DocumentEditError::MissingPoint(*id));
            }
        }
        let selected: HashSet<_> = selected.iter().copied().collect();
        let mut staged = self.clone();
        staged.set_grid_spacing(0.0);
        for inserted in 0..=crate::font::generated::MAX_GENERATED_POINTS {
            let candidate = crate::outline::segment_ops::ordinary_layer_segments(staged.view())
                .into_iter()
                .find_map(|segment| {
                    if !selected.is_empty()
                        && !segment.point_ids().iter().any(|id| selected.contains(id))
                    {
                        return None;
                    }
                    // Roots extremely close to a stored endpoint are subdivision roundoff.
                    let t = segment
                        .seg
                        .extrema()
                        .into_iter()
                        .find(|t| (1e-8..1.0 - 1e-8).contains(t))?;
                    Some((segment, t))
                });
            let Some((segment, t)) = candidate else {
                if inserted > 0 {
                    staged.grid_spacing = self.grid_spacing;
                    *self = staged;
                }
                return Ok(inserted > 0);
            };
            match (segment.start, segment.controls.as_slice(), segment.end) {
                (start, [control], end) => {
                    staged.insert_point_on_quadratic_segment(start, *control, end, t)?;
                }
                (
                    DocumentSegmentEndpoint::Point(start),
                    [_, _],
                    DocumentSegmentEndpoint::Point(end),
                ) => {
                    staged.insert_point_on_segment(start, end, t)?;
                }
                _ => {
                    return Err(DocumentEditError::InvalidGeneratedContour(
                        "unsupported extrema segment",
                    ));
                }
            }
        }
        Err(DocumentEditError::InvalidGeneratedContour(
            "too many extrema",
        ))
    }

    /// Push every canonical contour point along its anisotropic outward normal.
    ///
    /// Point order, roles, stable identities and source metadata remain unchanged. Returns whether
    /// any point moved.
    pub fn embolden(
        &mut self,
        offset: crate::outline::embolden::Offset,
    ) -> Result<bool, DocumentEditError> {
        ensure_finite(&[offset.x, offset.y])?;
        if offset.x == 0.0 && offset.y == 0.0 {
            return Ok(false);
        }
        let mut replacements = HashMap::new();
        for path in self.layer.paths() {
            let positions: Vec<_> = path
                .nodes
                .iter()
                .map(|node| kurbo::Point::new(node.x, node.y))
                .collect();
            for (node, (normal_x, normal_y)) in
                path.nodes
                    .iter()
                    .zip(crate::outline::embolden::outward_normals_for_points(
                        &positions,
                    ))
            {
                let position =
                    kurbo::Point::new(node.x + normal_x * offset.x, node.y + normal_y * offset.y);
                ensure_finite(&[position.x, position.y])?;
                if position != kurbo::Point::new(node.x, node.y) {
                    replacements.insert(
                        read_id(&node.format_specific).expect("canonical point identity"),
                        position,
                    );
                }
            }
        }
        self.apply_point_replacements(&replacements)
    }

    /// Apply model-predicted integer point deltas in outline-reader order.
    ///
    /// The extra closing delta after each contour is consumed to match the model's reader. Point
    /// order, roles, stable identities and source metadata remain unchanged. Returns whether any
    /// point moved.
    pub fn apply_bolden_deltas(
        &mut self,
        deltas: &[(i32, i32)],
        center: (i32, i32),
    ) -> Result<bool, DocumentEditError> {
        let mut next = deltas.iter();
        let mut replacements = HashMap::new();
        for path in self.layer.paths() {
            let count = path.nodes.len();
            let start = path
                .nodes
                .iter()
                .position(|node| node.nodetype != NodeType::OffCurve)
                .unwrap_or(0);
            for step in 0..count {
                let Some((delta_x, delta_y)) = next.next().copied() else {
                    break;
                };
                let index = (start + step) % count;
                let node = &path.nodes[index];
                let position = kurbo::Point::new(
                    node.x + f64::from(delta_x) + f64::from(center.0),
                    node.y + f64::from(delta_y) + f64::from(center.1),
                );
                ensure_finite(&[position.x, position.y])?;
                if position != kurbo::Point::new(node.x, node.y) {
                    replacements.insert(
                        read_id(&node.format_specific).expect("canonical point identity"),
                        position,
                    );
                }
            }
            next.next();
        }
        self.apply_point_replacements(&replacements)
    }

    /// Replace every component with pre-resolved canonical contours.
    ///
    /// Existing contours and anchors retain their identities and exact metadata. Decomposed
    /// contours preserve source names and libraries while receiving fresh document and UFO
    /// identities. Smart values bound to removed components are discarded.
    /// Returns whether components were replaced.
    pub fn decompose_components(
        &mut self,
        resolved: &[CopiedContour],
    ) -> Result<bool, DocumentEditError> {
        if self.layer.components().next().is_none() {
            return Ok(false);
        }
        self.paste_contours(resolved)?;
        self.layer
            .shapes
            .retain(|shape| !matches!(shape, Shape::Component(_)));
        self.preserved.components.clear();
        self.preserved.smart_component_values = None;
        Ok(true)
    }

    pub(super) fn apply_point_replacements(
        &mut self,
        replacements: &HashMap<u64, kurbo::Point>,
    ) -> Result<bool, DocumentEditError> {
        if replacements.is_empty() {
            return Ok(false);
        }
        for node in self
            .layer
            .shapes
            .iter_mut()
            .filter_map(Shape::as_path_mut)
            .flat_map(|path| &mut path.nodes)
        {
            let id = read_id(&node.format_specific).expect("canonical point identity");
            if let Some(position) = replacements.get(&id) {
                node.x = position.x;
                node.y = position.y;
            }
        }
        Ok(true)
    }

    pub(super) fn selected_contour_ids(
        &self,
        selected: &[PointId],
    ) -> Result<HashSet<ContourId>, DocumentEditError> {
        for id in selected {
            if self.node(*id).is_none() {
                return Err(DocumentEditError::MissingPoint(*id));
            }
        }
        if selected.is_empty() {
            return Ok(self.view().contours().map(ContourView::id).collect());
        }
        let selected: HashSet<_> = selected.iter().copied().collect();
        Ok(self
            .view()
            .contours()
            .filter(|contour| contour.points().any(|point| selected.contains(&point.id())))
            .map(ContourView::id)
            .collect())
    }

    /// Replace or clear the live contour strokes stored on this layer.
    pub fn set_contour_strokes(
        &mut self,
        items: &[crate::font::model::contour_strokes::ContourStroke],
    ) -> bool {
        use crate::font::model::contour_strokes::ContourStroke;

        let current = ContourStroke::from_lib(&self.preserved.lib);
        if current == items {
            return false;
        }
        ContourStroke::write_to_lib(items, &mut self.preserved.lib);
        true
    }

    /// Replace selected contours with stroked outlines using full [`StrokeStyle`] parameters.
    ///
    /// An empty selection targets every contour.
    /// Replaced contours receive fresh identities and have any live stroke metadata cleared.
    /// Untargeted contours, components, and anchors remain unchanged.
    pub fn expand_stroke_styled(
        &mut self,
        selected: &[PointId],
        style: &crate::outline::effects::StrokeStyle,
    ) -> Result<bool, DocumentEditError> {
        ensure_finite(&[
            style.width,
            style.height,
            style.angle,
            style.position,
            style.miter_limit,
        ])?;
        if style.width <= 0.0 || style.height <= 0.0 {
            return Ok(false);
        }
        let selected = self.selected_contour_ids(selected)?;
        let existing_strokes =
            crate::font::model::contour_strokes::ContourStroke::from_lib(&self.preserved.lib);
        let mut replacements: HashMap<_, Vec<kurbo::BezPath>> = HashMap::new();
        let mut remapped_strokes = Vec::new();
        let mut next_index = 0_usize;
        for (old_index, contour) in self.view().contours().enumerate() {
            if selected.contains(&contour.id()) {
                let path = crate::outline::path::Path::from_document_contour(contour).to_bezpath();
                let paths = crate::outline::effects::expand_stroke_paths_styled(&path, style);
                if !paths.is_empty() {
                    next_index += paths.len();
                    replacements.insert(contour.id(), paths);
                    continue;
                }
            }
            for stroke in &existing_strokes {
                if stroke.contour_index == old_index {
                    let mut moved = stroke.clone();
                    moved.contour_index = next_index;
                    remapped_strokes.push(moved);
                }
            }
            next_index += 1;
        }
        let changed = self.replace_selected_contours_with_paths(&replacements)?;
        if changed && !existing_strokes.is_empty() {
            crate::font::model::contour_strokes::ContourStroke::write_to_lib(
                &remapped_strokes,
                &mut self.preserved.lib,
            );
        }
        Ok(changed)
    }

    /// Replace selected contours with stroked outlines.
    ///
    /// An empty selection targets every contour. Replaced contours receive fresh identities and
    /// empty source metadata; untargeted contours, components and anchors remain unchanged.
    pub fn expand_stroke(
        &mut self,
        selected: &[PointId],
        width: f64,
    ) -> Result<bool, DocumentEditError> {
        ensure_finite(&[width])?;
        if width <= 0.0 {
            return Ok(false);
        }
        self.expand_stroke_styled(
            selected,
            &crate::outline::effects::StrokeStyle::monoline(width),
        )
    }

    /// Offset every canonical contour outward or inward.
    ///
    /// All output contours receive fresh identities and empty source metadata. Components and
    /// anchors remain unchanged. A successful empty result removes every contour.
    pub fn offset_contours(&mut self, delta: f64) -> Result<bool, DocumentEditError> {
        ensure_finite(&[delta])?;
        let paths: Vec<_> = self
            .view()
            .contours()
            .map(|contour| crate::outline::path::Path::from_document_contour(contour).to_bezpath())
            .collect();
        let Some(paths) = crate::outline::effects::offset_paths(&paths, delta) else {
            return Ok(false);
        };
        self.replace_contours_with_paths(&paths)
    }

    /// Extrude every canonical contour along an angle.
    ///
    /// All output contours receive fresh identities and empty source metadata. Components and
    /// anchors remain unchanged. A successful empty result removes every contour.
    pub fn extrude_contours(
        &mut self,
        offset: f64,
        angle_degrees: f64,
        keep_front: bool,
    ) -> Result<bool, DocumentEditError> {
        ensure_finite(&[offset, angle_degrees])?;
        let paths: Vec<_> = self
            .view()
            .contours()
            .map(|contour| crate::outline::path::Path::from_document_contour(contour).to_bezpath())
            .collect();
        let Some(paths) =
            crate::outline::effects::extruded_paths(&paths, offset, angle_degrees, keep_front)
        else {
            return Ok(false);
        };
        self.replace_contours_with_paths(&paths)
    }

    /// Flatten and jitter selected canonical contours deterministically.
    ///
    /// An empty selection targets every contour. Replaced contours receive fresh identities and
    /// empty source metadata; untargeted contours, components and anchors remain unchanged.
    pub fn roughen_contours(
        &mut self,
        selected: &[PointId],
        segment_length: f64,
        horizontal: f64,
        vertical: f64,
        seed: u64,
    ) -> Result<bool, DocumentEditError> {
        ensure_finite(&[segment_length, horizontal, vertical])?;
        if segment_length < 1.0 {
            return Ok(false);
        }
        let selected = self.selected_contour_ids(selected)?;
        let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let mut replacements = HashMap::new();
        for contour in self.view().contours() {
            if !selected.contains(&contour.id()) {
                continue;
            }
            let path = crate::outline::path::Path::from_document_contour(contour).to_bezpath();
            if let Some(path) = crate::outline::effects::roughened_path(
                &path,
                segment_length,
                horizontal,
                vertical,
                &mut state,
            ) {
                replacements.insert(contour.id(), vec![path]);
            }
        }
        self.replace_selected_contours_with_paths(&replacements)
    }

    /// Apply a boolean operation to canonical contours and replace their topology.
    ///
    /// Union combines every contour. Other operations use the first contour as the left operand
    /// and the remaining contours as the right operand. Replacement contours receive fresh stable
    /// identities and empty source metadata. Returns whether replacement succeeded.
    pub fn boolean_contours(
        &mut self,
        operation: linesweeper::BinaryOp,
    ) -> Result<bool, DocumentEditError> {
        let paths: Vec<_> = self
            .view()
            .contours()
            .map(crate::outline::glyph_paths::ordinary_contour_to_bezpath)
            .collect();
        if paths.len() < 2 {
            return Ok(false);
        }
        let (left, right) = if operation == linesweeper::BinaryOp::Union {
            let mut combined = kurbo::BezPath::new();
            for path in &paths {
                combined.extend(path.elements().iter().copied());
            }
            (combined, kurbo::BezPath::new())
        } else {
            let mut paths = paths.into_iter();
            let left = paths
                .next()
                .expect("boolean input has at least two contours");
            let mut right = kurbo::BezPath::new();
            for path in paths {
                right.extend(path.elements().iter().copied());
            }
            (left, right)
        };
        let Ok(result) =
            linesweeper::binary_op(&left, &right, linesweeper::FillRule::NonZero, operation)
        else {
            return Ok(false);
        };
        self.replace_boolean_result(&result)
    }

    fn replace_boolean_result(
        &mut self,
        result: &linesweeper::topology::Contours,
    ) -> Result<bool, DocumentEditError> {
        let paths: Vec<_> = result
            .contours()
            .map(|contour| contour.path.clone())
            .collect();
        self.replace_contours_with_paths(&paths)
    }

    /// Union every canonical contour and replace their topology.
    ///
    /// Replacement contours receive fresh stable identities and empty source metadata. Returns
    /// whether overlap removal succeeded.
    pub fn remove_overlap(&mut self) -> Result<bool, DocumentEditError> {
        let combined = crate::outline::glyph_paths::ordinary_layer_contours_to_bezpath(self.view());
        if combined.is_empty() {
            return Ok(false);
        }
        let Ok(result) = linesweeper::binary_op(
            &combined,
            &kurbo::BezPath::new(),
            linesweeper::FillRule::NonZero,
            linesweeper::BinaryOp::Union,
        ) else {
            return Ok(false);
        };
        self.replace_boolean_result(&result)
    }

    /// Union ordinary closed contours while keeping an already normalized boundary and its identities.
    pub(in crate::font) fn remove_overlaps_if_needed(&mut self) -> Result<bool, DocumentEditError> {
        let combined = crate::outline::glyph_paths::ordinary_layer_contours_to_bezpath(self.view());
        if combined.is_empty() {
            return Ok(false);
        }
        use kurbo::Shape as _;
        if self
            .view()
            .contours()
            .any(|c| !c.is_closed() || c.is_hyper())
        {
            return Err(DocumentEditError::InvalidGeneratedContour(
                "union requires ordinary closed contours",
            ));
        }
        let bounds = combined.bounding_box();
        let magnitude = bounds
            .x0
            .abs()
            .max(bounds.x1.abs())
            .max(bounds.y0.abs())
            .max(bounds.y1.abs());
        let eps = (magnitude * f64::EPSILON * 64.0).max(1e-6);
        let topology_for = |path: &kurbo::BezPath| {
            linesweeper::topology::Topology::from_path(path, eps)
                .map_err(|_| DocumentEditError::InvalidGeneratedContour("invalid union input"))
        };
        let topology = topology_for(&combined)?;
        // Either source winding can already trace the union boundary.
        if topology.has_normal_contours(())
            || topology_for(&combined.reverse_subpaths())?.has_normal_contours(())
        {
            return Ok(false);
        }
        self.replace_boolean_result(&topology.contours(|winding| *winding != 0))
    }

    /// Permanently subtract contours marked as masks from the other canonical contours.
    ///
    /// Mask indices are decoded only at this explicit UFO-key boundary. Successful replacement
    /// clears the key and assigns fresh identities and empty source metadata to the result.
    pub fn bake_masks(&mut self) -> Result<bool, DocumentEditError> {
        let masks_key = crate::formats::metadata::lib_keys::MASKS_KEY;
        let Some(values) = self
            .preserved
            .lib
            .get(masks_key)
            .and_then(plist::Value::as_array)
        else {
            return Ok(false);
        };
        let contour_count = self.view().contours().count();
        let masks: HashSet<_> = values
            .iter()
            .filter_map(plist::Value::as_unsigned_integer)
            .filter_map(|value| usize::try_from(value).ok())
            .filter(|index| *index < contour_count)
            .collect();
        if masks.is_empty() || masks.len() == contour_count {
            return Ok(false);
        }
        let mut keep = kurbo::BezPath::new();
        let mut cut = kurbo::BezPath::new();
        for (index, contour) in self.view().contours().enumerate() {
            let path = crate::outline::path::Path::from_document_contour(contour).to_bezpath();
            let destination = if masks.contains(&index) {
                &mut cut
            } else {
                &mut keep
            };
            destination.extend(path.elements().iter().copied());
        }
        let Ok(result) = linesweeper::binary_op(
            &keep,
            &cut,
            linesweeper::FillRule::NonZero,
            linesweeper::BinaryOp::Difference,
        ) else {
            return Ok(false);
        };
        let paths = result
            .contours()
            .map(|contour| contour.path.clone())
            .collect::<Vec<_>>();
        let changed = self.replace_contours_with_paths(&paths)?;
        if changed {
            self.preserved.lib.remove(masks_key);
        }
        Ok(changed)
    }

    /// Cut canonical contours along the line from `p0` to `p1`.
    ///
    /// Missed contours retain their stable identities and exact source metadata. Every contour
    /// whose topology changes receives fresh identities and empty source metadata. A sliced
    /// hyperbezier becomes explicit cubic geometry, matching the existing knife behavior.
    /// Returns whether any topology changed.
    pub fn knife_cut(
        &mut self,
        p0: kurbo::Point,
        p1: kurbo::Point,
    ) -> Result<bool, DocumentEditError> {
        let originals: Vec<_> = self
            .view()
            .contours()
            .map(|contour| {
                let path = crate::outline::path::Path::from_document_contour(contour);
                (path.entity_id(), contour.id(), path)
            })
            .collect();
        if originals.is_empty() {
            return Ok(false);
        }
        let input: Vec<_> = originals.iter().map(|(_, _, path)| path.clone()).collect();
        let sliced = crate::outline::knife::slice_paths(&input, kurbo::Line::new(p0, p1));
        if sliced.len() == input.len()
            && sliced.iter().all(|path| {
                originals
                    .iter()
                    .any(|(entity_id, _, _)| *entity_id == path.entity_id())
            })
        {
            return Ok(false);
        }
        self.replace_contours_after_knife(&sliced, &originals)
    }

    /// Convert selected editable hyperbezier contours to explicit cubic topology.
    ///
    /// An empty selection converts every hyperbezier contour. Converted topology receives fresh
    /// identities and empty source metadata, while ordinary and unselected contours remain exact.
    pub fn convert_hyper_to_cubic(
        &mut self,
        selected: &[PointId],
    ) -> Result<bool, DocumentEditError> {
        for id in selected {
            if !self.layer.paths().flat_map(|path| &path.nodes).any(|node| {
                read_id(&node.format_specific).is_some_and(|candidate| candidate == id.0)
            }) {
                return Err(DocumentEditError::MissingPoint(*id));
            }
        }
        let selected: HashSet<_> = selected.iter().copied().collect();
        let convert_all = selected.is_empty();
        let replacement_paths = self
            .view()
            .contours()
            .filter(|contour| {
                contour.is_hyper()
                    && (convert_all || contour.points().any(|point| selected.contains(&point.id())))
            })
            .map(|contour| {
                let path = crate::outline::path::Path::from_document_contour(contour);
                let crate::outline::path::Path::Hyper(hyper) = path else {
                    unreachable!("canonical hyperbezier contour produces a hyper path")
                };
                (
                    contour.id(),
                    crate::outline::path::Path::Bezier(hyper.to_cubic()),
                )
            })
            .collect::<Vec<_>>();
        if replacement_paths.is_empty() {
            return Ok(false);
        }
        let replacements = replacement_paths
            .iter()
            .map(|(id, path)| Ok((*id, Self::replacement_contour_from_outline_path(path)?)))
            .collect::<Result<HashMap<_, _>, DocumentEditError>>()?;
        let mut shapes = Vec::with_capacity(self.layer.shapes.len());
        let mut preserved = Vec::with_capacity(self.preserved.contours.len());
        for shape in &self.layer.shapes {
            let Shape::Path(path) = shape else {
                shapes.push(shape.clone());
                continue;
            };
            let contour_id =
                ContourId(read_id(&path.format_specific).expect("canonical contour identity"));
            if let Some((replacement, metadata)) = replacements.get(&contour_id) {
                shapes.push(replacement.clone());
                preserved.push(metadata.clone());
            } else {
                shapes.push(shape.clone());
                preserved.push(
                    self.preserved
                        .contours
                        .iter()
                        .find(|candidate| candidate.id == contour_id)
                        .expect("canonical contour preservation")
                        .clone(),
                );
            }
        }
        self.layer.shapes = shapes;
        self.preserved.contours = preserved;
        Ok(true)
    }

    /// Align selected points and anchors to an edge or center of their combined bounding box.
    ///
    /// When a selected on-curve point moves, adjacent unselected off-curve handles shift by the
    /// same delta so smooth tangents and curve shapes stay intact.
    /// Selections with fewer than two distinct targets are unchanged.
    /// All point and anchor identities and source metadata remain attached.
    /// Returns whether any coordinate changed.
    pub fn align_selected(
        &mut self,
        points: &[PointId],
        anchors: &[AnchorId],
        axis: AlignAxis,
    ) -> Result<bool, DocumentEditError> {
        self.validate_selection(points, anchors)?;
        let selected_points: HashSet<u64> = points.iter().map(|id| id.0).collect();
        let selected_anchors: HashSet<u64> = anchors.iter().map(|id| id.0).collect();
        if selected_points.len() + selected_anchors.len() < 2 {
            return Ok(false);
        }

        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for node in self.layer.paths().flat_map(|path| &path.nodes) {
            let id = read_id(&node.format_specific).expect("canonical point identity");
            if selected_points.contains(&id) {
                min_x = min_x.min(node.x);
                max_x = max_x.max(node.x);
                min_y = min_y.min(node.y);
                max_y = max_y.max(node.y);
            }
        }
        for anchor in &self.layer.anchors {
            let id = read_id(&anchor.format_specific).expect("canonical anchor identity");
            if selected_anchors.contains(&id) {
                min_x = min_x.min(anchor.x);
                max_x = max_x.max(anchor.x);
                min_y = min_y.min(anchor.y);
                max_y = max_y.max(anchor.y);
            }
        }
        if !min_x.is_finite() {
            return Ok(false);
        }

        let (align_x, target) = match axis {
            AlignAxis::Left => (true, min_x),
            AlignAxis::CenterX => (true, min_x * 0.5 + max_x * 0.5),
            AlignAxis::Right => (true, max_x),
            AlignAxis::Top => (false, max_y),
            AlignAxis::CenterY => (false, min_y * 0.5 + max_y * 0.5),
            AlignAxis::Bottom => (false, min_y),
        };
        ensure_finite(&[target])?;

        let mut point_deltas = HashMap::with_capacity(selected_points.len());
        for node in self.layer.paths().flat_map(|path| &path.nodes) {
            let id = read_id(&node.format_specific).expect("canonical point identity");
            if selected_points.contains(&id) {
                let delta = if align_x {
                    kurbo::Vec2::new(target - node.x, 0.0)
                } else {
                    kurbo::Vec2::new(0.0, target - node.y)
                };
                point_deltas.insert(id, delta);
            }
        }
        let mut anchor_deltas = HashMap::with_capacity(selected_anchors.len());
        for anchor in &self.layer.anchors {
            let id = read_id(&anchor.format_specific).expect("canonical anchor identity");
            if selected_anchors.contains(&id) {
                let delta = if align_x {
                    kurbo::Vec2::new(target - anchor.x, 0.0)
                } else {
                    kurbo::Vec2::new(0.0, target - anchor.y)
                };
                anchor_deltas.insert(id, delta);
            }
        }
        self.apply_selected_deltas(&point_deltas, &anchor_deltas)
    }

    /// Distribute three or more selected points and anchors evenly along the horizontal or
    /// vertical axis between their outer extremes.
    ///
    /// Adjacent unselected off-curve handles shift with their selected on-curve parent so smooth
    /// tangents stay intact.
    /// Selections with fewer than three distinct targets are unchanged.
    /// All point and anchor identities and source metadata remain attached.
    /// Returns whether any coordinate changed.
    pub fn distribute_selected(
        &mut self,
        points: &[PointId],
        anchors: &[AnchorId],
        horizontal: bool,
    ) -> Result<bool, DocumentEditError> {
        self.validate_selection(points, anchors)?;
        let selected_points: HashSet<u64> = points.iter().map(|id| id.0).collect();
        let selected_anchors: HashSet<u64> = anchors.iter().map(|id| id.0).collect();
        let total = selected_points.len() + selected_anchors.len();
        if total < 3 {
            return Ok(false);
        }

        let mut items: Vec<(SelectedTarget, f64, f64)> = Vec::with_capacity(total);
        for node in self.layer.paths().flat_map(|path| &path.nodes) {
            let id = read_id(&node.format_specific).expect("canonical point identity");
            if selected_points.contains(&id) {
                let (primary, secondary) = if horizontal {
                    (node.x, node.y)
                } else {
                    (node.y, node.x)
                };
                items.push((SelectedTarget::Point(id), primary, secondary));
            }
        }
        for anchor in &self.layer.anchors {
            let id = read_id(&anchor.format_specific).expect("canonical anchor identity");
            if selected_anchors.contains(&id) {
                let (primary, secondary) = if horizontal {
                    (anchor.x, anchor.y)
                } else {
                    (anchor.y, anchor.x)
                };
                items.push((SelectedTarget::Anchor(id), primary, secondary));
            }
        }
        if items.len() < 3 {
            return Ok(false);
        }
        items.sort_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then_with(|| a.2.total_cmp(&b.2))
                .then_with(|| a.0.cmp(&b.0))
        });

        let first = items[0].1;
        let last = items[items.len() - 1].1;
        let span = last - first;
        let steps = (items.len() - 1) as f64;
        ensure_finite(&[first, last, span])?;

        let mut point_deltas = HashMap::with_capacity(selected_points.len());
        let mut anchor_deltas = HashMap::with_capacity(selected_anchors.len());
        for (index, &(kind, coord, _)) in items.iter().enumerate() {
            let target = if index == 0 {
                first
            } else if index + 1 == items.len() {
                last
            } else {
                first + (span * index as f64) / steps
            };
            ensure_finite(&[target])?;
            let shift = target - coord;
            let delta = if horizontal {
                kurbo::Vec2::new(shift, 0.0)
            } else {
                kurbo::Vec2::new(0.0, shift)
            };
            match kind {
                SelectedTarget::Point(id) => {
                    point_deltas.insert(id, delta);
                }
                SelectedTarget::Anchor(id) => {
                    anchor_deltas.insert(id, delta);
                }
            }
        }
        self.apply_selected_deltas(&point_deltas, &anchor_deltas)
    }

    /// Rotate selected points and anchors counter-clockwise by `degrees` about `center`, or about
    /// the center of their combined bounding box when `center` is `None`.
    ///
    /// When both `points` and `anchors` are empty, every point and anchor on the layer rotates.
    /// All point and anchor identities and source metadata remain attached.
    /// Returns whether any coordinate changed.
    pub fn rotate_selected(
        &mut self,
        points: &[PointId],
        anchors: &[AnchorId],
        degrees: f64,
        center: Option<kurbo::Point>,
    ) -> Result<bool, DocumentEditError> {
        ensure_finite(&[degrees])?;
        if let Some(pivot) = center {
            ensure_finite(&[pivot.x, pivot.y])?;
        }
        self.validate_selection(points, anchors)?;
        let normalized = degrees.rem_euclid(360.0);
        let (sin, cos) = if normalized == 0.0 {
            return Ok(false);
        } else if normalized == 90.0 {
            (1.0, 0.0)
        } else if normalized == 180.0 {
            (0.0, -1.0)
        } else if normalized == 270.0 {
            (-1.0, 0.0)
        } else {
            degrees.to_radians().sin_cos()
        };
        let linear = kurbo::Affine::new([cos, sin, -sin, cos, 0.0, 0.0]);
        self.apply_affine_to_selected(points, anchors, linear, center)
    }

    /// Scale selected points and anchors by `(sx, sy)` about `center`, or about the center of
    /// their combined bounding box when `center` is `None`.
    ///
    /// Scale factors are dimensionless ratios (`1.0` leaves coordinates unchanged).
    /// When both `points` and `anchors` are empty, every point and anchor on the layer scales.
    /// All point and anchor identities and source metadata remain attached.
    /// Returns whether any coordinate changed.
    pub fn scale_selected(
        &mut self,
        points: &[PointId],
        anchors: &[AnchorId],
        sx: f64,
        sy: f64,
        center: Option<kurbo::Point>,
    ) -> Result<bool, DocumentEditError> {
        ensure_finite(&[sx, sy])?;
        if let Some(pivot) = center {
            ensure_finite(&[pivot.x, pivot.y])?;
        }
        self.validate_selection(points, anchors)?;
        if sx == 1.0 && sy == 1.0 {
            return Ok(false);
        }
        let linear = kurbo::Affine::scale_non_uniform(sx, sy);
        self.apply_affine_to_selected(points, anchors, linear, center)
    }

    /// Append a glyph-local guideline to this layer.
    ///
    /// At least one coordinate (`x` or `y`) must be present, all supplied coordinates and `angle`
    /// must be finite, and any non-empty name must be a valid UFO name.
    /// Returns whether the guideline was added.
    pub fn add_guideline(&mut self, guideline: CanonicalGuideline) -> bool {
        let Some(ufo) = guideline.to_norad() else {
            return false;
        };
        self.preserved.guidelines.push(ufo);
        true
    }

    /// Move or rotate an existing glyph-local guideline by index.
    ///
    /// Supplied `x`, `y`, and `angle` values update the guideline in place while preserving its
    /// name, color, identifier, and library.
    /// Returns `false` when `index` is out of bounds, an input is non-finite, or nothing changed.
    pub fn move_guideline(
        &mut self,
        index: usize,
        x: Option<f64>,
        y: Option<f64>,
        angle: Option<f64>,
    ) -> bool {
        let Some(guideline) = self.preserved.guidelines.get_mut(index) else {
            return false;
        };
        CanonicalGuideline::update_norad_line(guideline, x, y, angle)
    }

    /// Remove a glyph-local guideline by index.
    ///
    /// Returns `false` when `index` is out of bounds.
    pub fn remove_guideline(&mut self, index: usize) -> bool {
        if index >= self.preserved.guidelines.len() {
            return false;
        }
        self.preserved.guidelines.remove(index);
        true
    }

    fn validate_selection(
        &self,
        points: &[PointId],
        anchors: &[AnchorId],
    ) -> Result<(), DocumentEditError> {
        let present_points: HashSet<u64> = self
            .layer
            .paths()
            .flat_map(|path| &path.nodes)
            .filter_map(|node| read_id(&node.format_specific))
            .collect();
        for id in points {
            if !present_points.contains(&id.0) {
                return Err(DocumentEditError::MissingPoint(*id));
            }
        }
        let present_anchors: HashSet<u64> = self
            .layer
            .anchors
            .iter()
            .filter_map(|anchor| read_id(&anchor.format_specific))
            .collect();
        for id in anchors {
            if !present_anchors.contains(&id.0) {
                return Err(DocumentEditError::MissingAnchor(*id));
            }
        }
        Ok(())
    }

    fn apply_selected_deltas(
        &mut self,
        point_deltas: &HashMap<u64, kurbo::Vec2>,
        anchor_deltas: &HashMap<u64, kurbo::Vec2>,
    ) -> Result<bool, DocumentEditError> {
        let mut point_replacements = HashMap::new();
        for path in self.layer.paths() {
            let len = path.nodes.len();
            let ids: Vec<u64> = path
                .nodes
                .iter()
                .map(|node| read_id(&node.format_specific).expect("canonical point identity"))
                .collect();
            let mut carried: HashMap<usize, (kurbo::Vec2, usize)> = HashMap::new();
            for (index, node) in path.nodes.iter().enumerate() {
                let id = ids[index];
                let Some(&delta) = point_deltas.get(&id) else {
                    continue;
                };
                let pos = kurbo::Point::new(node.x + delta.x, node.y + delta.y);
                ensure_finite(&[pos.x, pos.y])?;
                if pos != kurbo::Point::new(node.x, node.y) {
                    point_replacements.insert(id, pos);
                }
                if node.nodetype != NodeType::OffCurve {
                    for direction in [-1_isize, 1] {
                        if let Some(neighbor) = crate::outline::point_ops::step_index(
                            index,
                            len,
                            path.closed,
                            direction,
                        ) && path.nodes[neighbor].nodetype == NodeType::OffCurve
                            && !point_deltas.contains_key(&ids[neighbor])
                        {
                            let entry = carried.entry(neighbor).or_insert((kurbo::Vec2::ZERO, 0));
                            entry.0 += delta;
                            entry.1 += 1;
                        }
                    }
                }
            }
            for (neighbor, (sum, count)) in carried {
                let avg = sum / count as f64;
                let node = &path.nodes[neighbor];
                let pos = kurbo::Point::new(node.x + avg.x, node.y + avg.y);
                ensure_finite(&[pos.x, pos.y])?;
                if pos != kurbo::Point::new(node.x, node.y) {
                    point_replacements.insert(ids[neighbor], pos);
                }
            }
        }
        let mut anchor_replacements = HashMap::new();
        for anchor in &self.layer.anchors {
            let id = read_id(&anchor.format_specific).expect("canonical anchor identity");
            let Some(&delta) = anchor_deltas.get(&id) else {
                continue;
            };
            let pos = kurbo::Point::new(anchor.x + delta.x, anchor.y + delta.y);
            ensure_finite(&[pos.x, pos.y])?;
            if pos != kurbo::Point::new(anchor.x, anchor.y) {
                anchor_replacements.insert(id, pos);
            }
        }
        if point_replacements.is_empty() && anchor_replacements.is_empty() {
            return Ok(false);
        }
        self.apply_point_replacements(&point_replacements)?;
        for anchor in &mut self.layer.anchors {
            let id = read_id(&anchor.format_specific).expect("canonical anchor identity");
            if let Some(pos) = anchor_replacements.get(&id) {
                anchor.x = pos.x;
                anchor.y = pos.y;
            }
        }
        Ok(true)
    }

    fn apply_affine_to_selected(
        &mut self,
        points: &[PointId],
        anchors: &[AnchorId],
        linear: kurbo::Affine,
        center: Option<kurbo::Point>,
    ) -> Result<bool, DocumentEditError> {
        let transform_all = points.is_empty() && anchors.is_empty();
        let selected_points: HashSet<u64> = points.iter().map(|id| id.0).collect();
        let selected_anchors: HashSet<u64> = anchors.iter().map(|id| id.0).collect();
        let target_point = |node: &Node| {
            transform_all
                || read_id(&node.format_specific).is_some_and(|id| selected_points.contains(&id))
        };
        let target_anchor = |anchor: &Anchor| {
            transform_all
                || read_id(&anchor.format_specific).is_some_and(|id| selected_anchors.contains(&id))
        };

        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for node in self.layer.paths().flat_map(|path| &path.nodes) {
            if target_point(node) {
                min_x = min_x.min(node.x);
                max_x = max_x.max(node.x);
                min_y = min_y.min(node.y);
                max_y = max_y.max(node.y);
            }
        }
        for anchor in &self.layer.anchors {
            if target_anchor(anchor) {
                min_x = min_x.min(anchor.x);
                max_x = max_x.max(anchor.x);
                min_y = min_y.min(anchor.y);
                max_y = max_y.max(anchor.y);
            }
        }
        if !min_x.is_finite() {
            return Ok(false);
        }
        let pivot = center.unwrap_or_else(|| {
            kurbo::Point::new(min_x * 0.5 + max_x * 0.5, min_y * 0.5 + max_y * 0.5)
        });
        ensure_finite(&[pivot.x, pivot.y])?;
        let transform = kurbo::Affine::translate((pivot.x, pivot.y))
            * linear
            * kurbo::Affine::translate((-pivot.x, -pivot.y));
        ensure_finite(&transform.as_coeffs())?;

        let mut point_replacements = HashMap::new();
        for node in self.layer.paths().flat_map(|path| &path.nodes) {
            if !target_point(node) {
                continue;
            }
            let pos = transform * kurbo::Point::new(node.x, node.y);
            ensure_finite(&[pos.x, pos.y])?;
            if pos != kurbo::Point::new(node.x, node.y) {
                point_replacements.insert(
                    read_id(&node.format_specific).expect("canonical point identity"),
                    pos,
                );
            }
        }
        let mut anchor_replacements = HashMap::new();
        for anchor in &self.layer.anchors {
            if !target_anchor(anchor) {
                continue;
            }
            let pos = transform * kurbo::Point::new(anchor.x, anchor.y);
            ensure_finite(&[pos.x, pos.y])?;
            if pos != kurbo::Point::new(anchor.x, anchor.y) {
                anchor_replacements.insert(
                    read_id(&anchor.format_specific).expect("canonical anchor identity"),
                    pos,
                );
            }
        }
        if point_replacements.is_empty() && anchor_replacements.is_empty() {
            return Ok(false);
        }
        self.apply_point_replacements(&point_replacements)?;
        for anchor in &mut self.layer.anchors {
            let id = read_id(&anchor.format_specific).expect("canonical anchor identity");
            if let Some(pos) = anchor_replacements.get(&id) {
                anchor.x = pos.x;
                anchor.y = pos.y;
            }
        }
        Ok(true)
    }
}

/// Find a low-cost permutation mapping `ref_index -> cur_index` among compatible contour pairs.
fn best_contour_assignment(
    count: usize,
    pair_cost: &dyn Fn(usize, usize) -> Option<f64>,
) -> Option<Vec<usize>> {
    if count <= 8 {
        fn search(
            r: usize,
            count: usize,
            pair_cost: &dyn Fn(usize, usize) -> Option<f64>,
            used: &mut [bool],
            current: &mut Vec<usize>,
            acc: f64,
            best: &mut Option<(f64, Vec<usize>)>,
        ) {
            if let Some((best_cost, _)) = best
                && acc >= *best_cost
            {
                return;
            }
            if r == count {
                *best = Some((acc, current.clone()));
                return;
            }
            for c in 0..count {
                if used[c] {
                    continue;
                }
                let Some(cost) = pair_cost(r, c) else {
                    continue;
                };
                used[c] = true;
                current.push(c);
                search(r + 1, count, pair_cost, used, current, acc + cost, best);
                current.pop();
                used[c] = false;
            }
        }
        let mut used = vec![false; count];
        let mut current = Vec::with_capacity(count);
        let mut best = None;
        search(0, count, pair_cost, &mut used, &mut current, 0.0, &mut best);
        best.map(|(_, order)| order)
    } else {
        let mut used = vec![false; count];
        let mut order = Vec::with_capacity(count);
        for r in 0..count {
            let mut best: Option<(usize, f64)> = None;
            for (c, &is_used) in used.iter().enumerate() {
                if is_used {
                    continue;
                }
                let Some(cost) = pair_cost(r, c) else {
                    continue;
                };
                if best.is_none_or(|(_, best_cost)| cost < best_cost) {
                    best = Some((c, cost));
                }
            }
            let (chosen, _) = best?;
            used[chosen] = true;
            order.push(chosen);
        }
        Some(order)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::AlignAxis;
    use crate::font::DocumentEditError;
    use crate::font::history::HistoryDirection;
    use crate::font::model::font_info::CanonicalGuideline;
    use crate::font::model::smart_components::{
        SMART_COMPONENT_AXES_KEY, SMART_COMPONENT_POLE_KEY, SMART_COMPONENT_VALUES_KEY,
    };
    use crate::font::project::{DocumentEditOutcome, Project};
    use crate::font::source::SourceInput;
    use crate::font::variable::GlyphLayerAddress;
    use crate::outline::component_ops::resolved_document_component_contours;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "runebender-smart-decomposition-{}-{}",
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

    fn smart_component_font() -> norad::Font {
        let axes = plist::Value::Array(vec![plist::Value::Dictionary(
            [
                ("name".to_owned(), plist::Value::String("Width".into())),
                (
                    "bottomValue".to_owned(),
                    plist::Value::Integer(0_i64.into()),
                ),
                ("topValue".to_owned(), plist::Value::Real(100.0)),
            ]
            .into_iter()
            .collect(),
        )]);
        let mut base = norad::Glyph::new("part");
        base.contours.push(norad::Contour::new(
            [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)]
                .into_iter()
                .map(|(x, y)| {
                    norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None)
                })
                .collect(),
            None,
        ));
        base.lib
            .insert(SMART_COMPONENT_AXES_KEY.into(), axes.clone());
        let mut target = norad::Glyph::new("target");
        target.width = 600.5;
        target.note = Some("preserve glyph metadata".into());
        target.codepoints.insert('A');
        target.anchors.push(norad::Anchor::new(
            200.0,
            700.0,
            Some(norad::Name::new("top").unwrap()),
            None,
            None,
        ));
        for x_offset in [20.0, 220.0] {
            target.components.push(norad::Component::new(
                norad::Name::new("part").unwrap(),
                norad::AffineTransform {
                    x_scale: 1.5,
                    y_scale: 2.0,
                    x_offset,
                    y_offset: 10.0,
                    ..norad::AffineTransform::default()
                },
                None,
            ));
        }
        target.lib.insert(SMART_COMPONENT_AXES_KEY.into(), axes);
        target.lib.insert(
            SMART_COMPONENT_POLE_KEY.into(),
            plist::Value::Dictionary(
                [("Width".to_owned(), plist::Value::Integer(2_i64.into()))]
                    .into_iter()
                    .collect(),
            ),
        );
        target.lib.insert(
            SMART_COMPONENT_VALUES_KEY.into(),
            plist::Value::Array(
                [
                    plist::Value::Integer(25_i64.into()),
                    plist::Value::Real(75.0),
                ]
                .into_iter()
                .map(|value| {
                    plist::Value::Dictionary([("Width".to_owned(), value)].into_iter().collect())
                })
                .collect(),
            ),
        );
        target.lib.insert(
            "org.runebender.test.unrelated".into(),
            plist::Value::String("retained".into()),
        );
        let mut font = norad::Font::default();
        font.default_layer_mut().insert_glyph(base);
        font.default_layer_mut().insert_glyph(target);
        font
    }

    #[test]
    fn smart_component_decomposition_preserves_geometry_metadata_and_history() {
        let scratch = Scratch::new();
        let path = scratch.0.join("SmartDecomposition.ufo");
        let mut project =
            Project::from_source(SourceInput::from_font(smart_component_font(), path.clone()))
                .unwrap();
        let source = project.source_id(0).unwrap();
        let layer_id = project.document_source(source).unwrap().default_layer();
        let address = GlyphLayerAddress {
            glyph: "target".into(),
            layer: layer_id.clone(),
        };
        let original = project.encode_ufo_layer("target", &layer_id).unwrap();
        let original_base = project.encode_ufo_layer("part", &layer_id).unwrap();
        let layer = project.document_layer("target", &layer_id).unwrap();
        let component_ids: Vec<_> = layer.components().map(|component| component.id()).collect();
        assert_eq!(
            layer.smart_component_value(component_ids[0], "Width"),
            Some(25.0)
        );
        assert_eq!(
            layer.smart_component_value(component_ids[1], "Width"),
            Some(75.0)
        );
        let resolved = resolved_document_component_contours(layer, |name| {
            project.document_layer(name, &layer_id)
        })
        .unwrap();
        assert_eq!(resolved.len(), 2);
        let mut transaction = project.begin_document_layer_transaction(&address).unwrap();
        assert!(
            transaction
                .draft_mut()
                .decompose_components(&resolved)
                .unwrap()
        );
        assert!(matches!(
            project
                .commit_document_layer_transaction(transaction)
                .unwrap(),
            DocumentEditOutcome::Changed { .. }
        ));
        let decomposed = project.encode_ufo_layer("target", &layer_id).unwrap();
        assert!(decomposed.components.is_empty());
        assert_eq!(decomposed.contours.len(), 2);
        for (contour, x) in decomposed.contours.iter().zip([20.0, 220.0]) {
            assert_eq!(
                contour
                    .points
                    .iter()
                    .map(|point| (point.x, point.y))
                    .collect::<Vec<_>>(),
                [(x, 10.0), (x + 150.0, 10.0), (x + 150.0, 110.0), (x, 110.0)]
            );
        }
        let mut expected_lib = original.lib.clone();
        expected_lib.remove(SMART_COMPONENT_VALUES_KEY);
        assert_eq!(decomposed.lib, expected_lib);
        assert_eq!(decomposed.width, original.width);
        assert_eq!(decomposed.note, original.note);
        assert_eq!(decomposed.codepoints, original.codepoints);
        assert_eq!(decomposed.anchors, original.anchors);
        assert_eq!(
            project.encode_ufo_layer("part", &layer_id).unwrap(),
            original_base
        );
        let layer = project.document_layer("target", &layer_id).unwrap();
        for id in &component_ids {
            assert_eq!(layer.smart_component_value(*id, "Width"), None);
        }

        let revision = project.document_revision();
        let mut transaction = project.begin_document_layer_transaction(&address).unwrap();
        assert!(
            !transaction
                .draft_mut()
                .decompose_components(&resolved)
                .unwrap()
        );
        assert_eq!(
            project
                .commit_document_layer_transaction(transaction)
                .unwrap(),
            DocumentEditOutcome::Unchanged { revision }
        );
        assert_eq!(
            project.document_layer_history_depth(&address, HistoryDirection::Undo),
            1
        );
        project.save().unwrap();
        let reopened = Project::load(&path).unwrap();
        let reopened_layer = reopened
            .document_source(reopened.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        assert_eq!(
            reopened
                .encode_ufo_layer("target", &reopened_layer)
                .unwrap(),
            decomposed
        );
        assert_eq!(
            reopened.encode_ufo_layer("part", &reopened_layer).unwrap(),
            original_base
        );

        project
            .replay_document_layer_history(&address, HistoryDirection::Undo)
            .unwrap();
        assert_eq!(
            project.encode_ufo_layer("target", &layer_id).unwrap(),
            original
        );
        let restored = project.document_layer("target", &layer_id).unwrap();
        assert_eq!(
            restored
                .components()
                .map(|component| component.id())
                .collect::<Vec<_>>(),
            component_ids
        );
        assert_eq!(
            restored.smart_component_value(component_ids[0], "Width"),
            Some(25.0)
        );
        assert_eq!(
            restored.smart_component_value(component_ids[1], "Width"),
            Some(75.0)
        );
        project
            .replay_document_layer_history(&address, HistoryDirection::Redo)
            .unwrap();
        assert_eq!(
            project.encode_ufo_layer("target", &layer_id).unwrap(),
            decomposed
        );
    }

    #[test]
    fn smart_component_decomposition_without_components_is_unchanged() {
        let mut font = smart_component_font();
        let target = font.default_layer_mut().get_glyph_mut("target").unwrap();
        target.components.clear();
        target.lib.insert(
            SMART_COMPONENT_VALUES_KEY.into(),
            plist::Value::Array(Vec::new()),
        );
        let mut project =
            Project::from_source(SourceInput::from_font(font, "Unused.ufo".into())).unwrap();
        let layer_id = project
            .document_source(project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let address = GlyphLayerAddress {
            glyph: "target".into(),
            layer: layer_id.clone(),
        };
        let original = project.encode_ufo_layer("target", &layer_id).unwrap();
        let revision = project.document_revision();
        let mut transaction = project.begin_document_layer_transaction(&address).unwrap();
        assert!(!transaction.draft_mut().decompose_components(&[]).unwrap());
        assert_eq!(
            project
                .commit_document_layer_transaction(transaction)
                .unwrap(),
            DocumentEditOutcome::Unchanged { revision }
        );
        assert_eq!(
            project.encode_ufo_layer("target", &layer_id).unwrap(),
            original
        );
        assert_eq!(
            project.document_layer_history_depth(&address, HistoryDirection::Undo),
            0
        );
    }

    #[test]
    fn match_contour_structure_reorders_rewinds_and_rotates_start_preserving_ids() {
        let mut ref_font = norad::Font::new();
        let mut ref_o = norad::Glyph::new("O");
        ref_o.width = 620.0;
        // Outer CCW starting at bottom-left, inner CW starting at bottom-left.
        ref_o.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(60.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(560.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(560.0, 700.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(60.0, 700.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        ref_o.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(160.0, 100.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(160.0, 600.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(460.0, 600.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(460.0, 100.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        ref_font.default_layer_mut().insert_glyph(ref_o);

        // Second master: inner FIRST (rotated by 2), outer SECOND (reversed CW + rotated by 1).
        let mut bold_font = norad::Font::new();
        let mut bold_o = norad::Glyph::new("O");
        bold_o.width = 660.0;
        bold_o.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(470.0, 590.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(470.0, 110.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(190.0, 110.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(190.0, 590.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        bold_o.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(40.0, 700.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(620.0, 700.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(620.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(40.0, 0.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        bold_font.default_layer_mut().insert_glyph(bold_o);

        let ref_project =
            Project::from_source(SourceInput::from_font(ref_font, "Light.ufo".into())).unwrap();
        let ref_layer_id = ref_project
            .document_source(ref_project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let ref_view = ref_project.document_layer("O", &ref_layer_id).unwrap();

        let mut bold_project =
            Project::from_source(SourceInput::from_font(bold_font, "Bold.ufo".into())).unwrap();
        let bold_layer_id = bold_project
            .document_source(bold_project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let bold_address = GlyphLayerAddress {
            glyph: "O".into(),
            layer: bold_layer_id.clone(),
        };
        let ids_before: HashSet<_> = bold_project
            .document_layer("O", &bold_layer_id)
            .unwrap()
            .contours()
            .flat_map(|c| c.points().map(|p| p.id()))
            .collect();

        let mut tx = bold_project
            .begin_document_layer_transaction(&bold_address)
            .unwrap();
        let changes = tx.draft_mut().match_contour_structure_to(ref_view).unwrap();
        assert!(
            changes >= 3,
            "expected reorder + rewind + start rotations, got {changes}"
        );
        bold_project.commit_document_layer_transaction(tx).unwrap();

        let matched = bold_project.document_layer("O", &bold_layer_id).unwrap();
        assert!(crate::font::layer_compatibility(ref_view, matched).is_ok());
        assert!(crate::font::contour_winding_mismatches(ref_view, matched).is_empty());
        let first_outer = matched
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position();
        assert_eq!(first_outer, kurbo::Point::new(40.0, 0.0));
        let ids_after: HashSet<_> = matched
            .contours()
            .flat_map(|c| c.points().map(|p| p.id()))
            .collect();
        assert_eq!(ids_before, ids_after);
    }

    #[test]
    fn interpolation_kinks_are_detected_and_harmonized_without_moving_on_curve() {
        // Master 0: horizontal tangent at (200, 300), ratio 0.25 (in=50, out=150).
        // Master 1: 45-degree rotated tangent at (200, 300), ratio 0.75 (in=150, out=50).
        let build_glyph = |in_pt: (f64, f64), out_pt: (f64, f64)| {
            let mut font = norad::Font::new();
            let mut glyph = norad::Glyph::new("S");
            glyph.width = 500.0;
            glyph.contours.push(norad::Contour::new(
                vec![
                    norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(
                        50.0,
                        100.0,
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        in_pt.0,
                        in_pt.1,
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        200.0,
                        300.0,
                        norad::PointType::Curve,
                        true,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        out_pt.0,
                        out_pt.1,
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        450.0,
                        500.0,
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        400.0,
                        600.0,
                        norad::PointType::Curve,
                        false,
                        None,
                        None,
                    ),
                ],
                None,
            ));
            font.default_layer_mut().insert_glyph(glyph);
            font
        };
        let d = std::f64::consts::FRAC_1_SQRT_2;
        let light_font = build_glyph((150.0, 300.0), (350.0, 300.0));
        let bold_font = build_glyph(
            (200.0 - 150.0 * d, 300.0 - 150.0 * d),
            (200.0 + 50.0 * d, 300.0 + 50.0 * d),
        );

        let light_project =
            Project::from_source(SourceInput::from_font(light_font, "Light.ufo".into())).unwrap();
        let light_layer_id = light_project
            .document_source(light_project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let light_view = light_project.document_layer("S", &light_layer_id).unwrap();

        let mut bold_project =
            Project::from_source(SourceInput::from_font(bold_font, "Bold.ufo".into())).unwrap();
        let bold_layer_id = bold_project
            .document_source(bold_project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let bold_address = GlyphLayerAddress {
            glyph: "S".into(),
            layer: bold_layer_id.clone(),
        };

        let kinks = crate::font::contour_interpolation_kinks(
            light_view,
            bold_project.document_layer("S", &bold_layer_id).unwrap(),
        );
        assert_eq!(kinks.len(), 1);
        assert_eq!(kinks[0].point_index, 3);
        assert!(
            kinks[0].deviation > 10.0,
            "expected large kink, got {}",
            kinks[0].deviation
        );

        let mut tx = bold_project
            .begin_document_layer_transaction(&bold_address)
            .unwrap();
        let fixed = tx
            .draft_mut()
            .harmonize_interpolation_kinks(light_view)
            .unwrap();
        assert_eq!(fixed, 1);
        bold_project.commit_document_layer_transaction(tx).unwrap();

        let bold_after = bold_project.document_layer("S", &bold_layer_id).unwrap();
        assert!(crate::font::contour_interpolation_kinks(light_view, bold_after).is_empty());
        // On-curve smooth point stayed completely stationary.
        let smooth_pt = bold_after
            .contours()
            .next()
            .unwrap()
            .points()
            .nth(3)
            .unwrap()
            .position();
        assert_eq!(smooth_pt, kurbo::Point::new(200.0, 300.0));
    }

    fn drawing_ergonomics_project() -> (Project, GlyphLayerAddress) {
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 600.0;
        glyph.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(
                    0.0,
                    0.0,
                    norad::PointType::Line,
                    false,
                    Some(norad::Name::new("origin").unwrap()),
                    Some(norad::Identifier::new("pt-origin").unwrap()),
                ),
                norad::ContourPoint::new(0.0, 100.0, norad::PointType::OffCurve, false, None, None),
                norad::ContourPoint::new(
                    50.0,
                    300.0,
                    norad::PointType::OffCurve,
                    false,
                    None,
                    None,
                ),
                norad::ContourPoint::new(
                    100.0,
                    300.0,
                    norad::PointType::Curve,
                    true,
                    Some(norad::Name::new("apex").unwrap()),
                    Some(norad::Identifier::new("pt-apex").unwrap()),
                ),
                norad::ContourPoint::new(
                    150.0,
                    300.0,
                    norad::PointType::OffCurve,
                    false,
                    None,
                    None,
                ),
                norad::ContourPoint::new(
                    200.0,
                    100.0,
                    norad::PointType::OffCurve,
                    false,
                    None,
                    None,
                ),
                norad::ContourPoint::new(200.0, 100.0, norad::PointType::Curve, false, None, None),
            ],
            None,
        ));
        glyph.anchors.push(norad::Anchor::new(
            300.0,
            500.0,
            Some(norad::Name::new("top").unwrap()),
            None,
            Some(norad::Identifier::new("anchor-top").unwrap()),
        ));
        font.default_layer_mut().insert_glyph(glyph);
        let project =
            Project::from_source(SourceInput::from_font(font, "Ergonomics.ufo".into())).unwrap();
        let layer_id = project
            .document_source(project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer: layer_id,
        };
        (project, address)
    }

    #[test]
    fn align_selected_aligns_points_and_anchors_while_carrying_smooth_handles() {
        let (mut project, address) = drawing_ergonomics_project();
        let layer = project.document_layer("A", &address.layer).unwrap();
        let pts: Vec<_> = layer.contours().next().unwrap().points().collect();
        let ids: Vec<_> = pts.iter().map(|p| p.id()).collect();
        let anchor_id = layer.anchors().next().unwrap().id();

        // Fewer than two targets is a no-op.
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        assert!(
            !tx.draft_mut()
                .align_selected(&[ids[0]], &[], AlignAxis::Left)
                .unwrap()
        );
        // Align origin (0, 0), smooth apex (100, 300), and anchor (300, 500) to Top (y = 500).
        assert!(
            tx.draft_mut()
                .align_selected(&[ids[0], ids[3]], &[anchor_id], AlignAxis::Top)
                .unwrap()
        );
        // Repeating the same alignment is a no-op.
        assert!(
            !tx.draft_mut()
                .align_selected(&[ids[0], ids[3]], &[anchor_id], AlignAxis::Top)
                .unwrap()
        );
        project.commit_document_layer_transaction(tx).unwrap();

        let after = project.document_layer("A", &address.layer).unwrap();
        let after_pts: Vec<_> = after.contours().next().unwrap().points().collect();
        assert_eq!(after_pts[0].position(), kurbo::Point::new(0.0, 500.0));
        // Unselected handle adjacent to origin moved with it by +500.
        assert_eq!(after_pts[1].position(), kurbo::Point::new(0.0, 600.0));
        // Smooth apex and both adjacent handles shifted together by +200, keeping collinearity.
        assert_eq!(after_pts[2].position(), kurbo::Point::new(50.0, 500.0));
        assert_eq!(after_pts[3].position(), kurbo::Point::new(100.0, 500.0));
        assert_eq!(after_pts[4].position(), kurbo::Point::new(150.0, 500.0));
        assert_eq!(
            after.anchors().next().unwrap().position(),
            kurbo::Point::new(300.0, 500.0)
        );
        // Align CenterX of origin (x=0) and anchor (x=300) -> x=150.
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        assert!(
            tx.draft_mut()
                .align_selected(&[ids[0]], &[anchor_id], AlignAxis::CenterX)
                .unwrap()
        );
        project.commit_document_layer_transaction(tx).unwrap();
        let after = project.document_layer("A", &address.layer).unwrap();
        assert_eq!(
            after
                .contours()
                .next()
                .unwrap()
                .points()
                .next()
                .unwrap()
                .position()
                .x,
            150.0
        );
        assert_eq!(after.anchors().next().unwrap().position().x, 150.0);
        // All IDs and metadata survive intact.
        let ids_after: Vec<_> = after
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.id())
            .collect();
        assert_eq!(ids_after, ids);
        assert_eq!(after.anchors().next().unwrap().id(), anchor_id);
        assert_eq!(after.anchors().next().unwrap().name(), "top");
    }

    #[test]
    fn distribute_selected_spaces_points_and_anchors_evenly() {
        let (mut project, address) = drawing_ergonomics_project();
        let layer = project.document_layer("A", &address.layer).unwrap();
        let ids: Vec<_> = layer
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.id())
            .collect();
        let anchor_id = layer.anchors().next().unwrap().id();

        // Fewer than three items is a no-op.
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        assert!(
            !tx.draft_mut()
                .distribute_selected(&[ids[0], ids[3]], &[], true)
                .unwrap()
        );
        // Move apex to x=20 first so horizontal distribution over (0, 20, 200, 300) is uneven.
        tx.draft_mut()
            .set_point_position(ids[3], kurbo::Point::new(20.0, 300.0))
            .unwrap();
        tx.draft_mut()
            .set_point_position(ids[2], kurbo::Point::new(-30.0, 300.0))
            .unwrap();
        tx.draft_mut()
            .set_point_position(ids[4], kurbo::Point::new(70.0, 300.0))
            .unwrap();
        // Distribute 4 items horizontally: 0, 20, 200, 300 -> 0, 100, 200, 300.
        assert!(
            tx.draft_mut()
                .distribute_selected(&[ids[0], ids[3], ids[6]], &[anchor_id], true)
                .unwrap()
        );
        // Already evenly spaced -> no-op.
        assert!(
            !tx.draft_mut()
                .distribute_selected(&[ids[0], ids[3], ids[6]], &[anchor_id], true)
                .unwrap()
        );
        project.commit_document_layer_transaction(tx).unwrap();

        let after = project.document_layer("A", &address.layer).unwrap();
        let after_pts: Vec<_> = after.contours().next().unwrap().points().collect();
        assert_eq!(after_pts[0].position().x, 0.0);
        assert_eq!(after_pts[3].position().x, 100.0);
        // Smooth handles adjacent to apex shifted by +80 as well.
        assert_eq!(after_pts[2].position().x, 50.0);
        assert_eq!(after_pts[4].position().x, 150.0);
        assert_eq!(after_pts[6].position().x, 200.0);
        assert_eq!(after.anchors().next().unwrap().position().x, 300.0);

        // Vertical distribution across origin (y=0), p6 (y=100), apex (y=300), anchor (y=500):
        // expect 0, 500/3, 1000/3, 500.
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        assert!(
            tx.draft_mut()
                .distribute_selected(&[ids[0], ids[3], ids[6]], &[anchor_id], false)
                .unwrap()
        );
        project.commit_document_layer_transaction(tx).unwrap();
        let after = project.document_layer("A", &address.layer).unwrap();
        let after_pts: Vec<_> = after.contours().next().unwrap().points().collect();
        assert!((after_pts[6].position().y - 500.0 / 3.0).abs() < 1e-9);
        assert!((after_pts[3].position().y - 1000.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn rotate_and_scale_selected_preserve_ids_and_metadata() {
        let (mut project, address) = drawing_ergonomics_project();
        let layer = project.document_layer("A", &address.layer).unwrap();
        let ids: Vec<_> = layer
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.id())
            .collect();
        let anchor_id = layer.anchors().next().unwrap().id();

        // Rotate whole layer 90° CCW about (100, 100): (0, 0) -> (200, 0), (300, 500) -> (-300, 300).
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        assert!(!tx.draft_mut().rotate_selected(&[], &[], 0.0, None).unwrap());
        assert_eq!(
            tx.draft_mut().rotate_selected(&[], &[], f64::NAN, None),
            Err(DocumentEditError::NonFinite)
        );
        assert!(
            tx.draft_mut()
                .rotate_selected(&[], &[], 90.0, Some(kurbo::Point::new(100.0, 100.0)))
                .unwrap()
        );
        project.commit_document_layer_transaction(tx).unwrap();

        let rotated = project.document_layer("A", &address.layer).unwrap();
        let rotated_pts: Vec<_> = rotated.contours().next().unwrap().points().collect();
        assert_eq!(rotated_pts[0].position(), kurbo::Point::new(200.0, 0.0));
        assert_eq!(rotated_pts[0].name(), Some("origin"));
        assert_eq!(rotated_pts[0].source_identifier(), Some("pt-origin"));
        assert_eq!(
            rotated.anchors().next().unwrap().position(),
            kurbo::Point::new(-300.0, 300.0)
        );

        // Scale only origin (200, 0) and anchor (-300, 300) about their selection center (-50, 150)
        // by (2.0, 0.5) -> origin moves to (450, 75), anchor moves to (-550, 225); apex stays put.
        let apex_before = rotated_pts[3].position();
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        assert!(
            !tx.draft_mut()
                .scale_selected(&[], &[], 1.0, 1.0, None)
                .unwrap()
        );
        assert!(
            tx.draft_mut()
                .scale_selected(&[ids[0]], &[anchor_id], 2.0, 0.5, None)
                .unwrap()
        );
        project.commit_document_layer_transaction(tx).unwrap();

        let scaled = project.document_layer("A", &address.layer).unwrap();
        let scaled_pts: Vec<_> = scaled.contours().next().unwrap().points().collect();
        assert_eq!(scaled_pts[0].position(), kurbo::Point::new(450.0, 75.0));
        assert_eq!(scaled_pts[3].position(), apex_before);
        assert_eq!(
            scaled.anchors().next().unwrap().position(),
            kurbo::Point::new(-550.0, 225.0)
        );
        let ids_after: Vec<_> = scaled_pts.iter().map(|p| p.id()).collect();
        assert_eq!(ids_after, ids);
        assert_eq!(scaled.anchors().next().unwrap().id(), anchor_id);
        assert_eq!(scaled.anchors().next().unwrap().name(), "top");
    }

    #[test]
    fn guideline_add_move_and_remove_round_trip() {
        let (mut project, address) = drawing_ergonomics_project();
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        // Rejects missing coordinates or non-finite values.
        assert!(!tx.draft_mut().add_guideline(CanonicalGuideline {
            x: None,
            y: None,
            angle: 0.0,
            name: None,
            is_global: false,
        }));
        assert!(!tx.draft_mut().add_guideline(CanonicalGuideline {
            x: Some(f64::NAN),
            y: None,
            angle: 90.0,
            name: None,
            is_global: false,
        }));

        assert!(tx.draft_mut().add_guideline(CanonicalGuideline {
            x: None,
            y: Some(500.0),
            angle: 0.0,
            name: Some("x-ref".to_owned()),
            is_global: false,
        }));
        assert!(tx.draft_mut().add_guideline(CanonicalGuideline {
            x: Some(120.0),
            y: None,
            angle: 90.0,
            name: None,
            is_global: false,
        }));
        assert!(tx.draft_mut().add_guideline(CanonicalGuideline {
            x: Some(50.0),
            y: Some(100.0),
            angle: 15.0,
            name: Some("italic".to_owned()),
            is_global: false,
        }));
        assert!(matches!(
            project.commit_document_layer_transaction(tx).unwrap(),
            DocumentEditOutcome::Changed { .. }
        ));

        let guides = project
            .document_layer("A", &address.layer)
            .unwrap()
            .guidelines();
        assert_eq!(guides.len(), 3);
        assert_eq!(guides[0].x, None);
        assert_eq!(guides[0].y, Some(500.0));
        assert_eq!(guides[0].name.as_deref(), Some("x-ref"));
        assert_eq!(guides[1].x, Some(120.0));
        assert_eq!(guides[1].y, None);
        assert_eq!(guides[2].angle, 15.0);

        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        // Move horizontal guide vertically, then rotate it; move vertical and angled guides.
        assert!(tx.draft_mut().move_guideline(0, None, Some(520.0), None));
        assert!(!tx.draft_mut().move_guideline(0, None, Some(520.0), None));
        assert!(tx.draft_mut().move_guideline(0, None, None, Some(30.0)));
        assert!(tx.draft_mut().move_guideline(1, Some(140.0), None, None));
        assert!(
            tx.draft_mut()
                .move_guideline(2, Some(60.0), Some(110.0), Some(-10.0))
        );
        assert!(!tx.draft_mut().move_guideline(9, Some(10.0), None, None));
        project.commit_document_layer_transaction(tx).unwrap();

        let guides = project
            .document_layer("A", &address.layer)
            .unwrap()
            .guidelines();
        assert_eq!(guides[0].x, Some(0.0));
        assert_eq!(guides[0].y, Some(520.0));
        assert_eq!(guides[0].angle, 30.0);
        assert_eq!(guides[0].name.as_deref(), Some("x-ref"));
        assert_eq!(guides[1].x, Some(140.0));
        assert_eq!(guides[1].y, None);
        assert_eq!(guides[1].angle, 90.0);
        assert_eq!(guides[2].x, Some(60.0));
        assert_eq!(guides[2].y, Some(110.0));
        assert_eq!(guides[2].angle, 350.0);

        // Remove the middle guideline and verify UFO projection and undo history.
        let mut tx = project.begin_document_layer_transaction(&address).unwrap();
        assert!(!tx.draft_mut().remove_guideline(5));
        assert!(tx.draft_mut().remove_guideline(1));
        project.commit_document_layer_transaction(tx).unwrap();
        let after_remove = project
            .document_layer("A", &address.layer)
            .unwrap()
            .guidelines();
        assert_eq!(after_remove.len(), 2);
        assert_eq!(after_remove[0].name.as_deref(), Some("x-ref"));
        assert_eq!(after_remove[1].name.as_deref(), Some("italic"));
        assert_eq!(
            project
                .encode_ufo_layer("A", &address.layer)
                .unwrap()
                .guidelines
                .len(),
            2
        );

        project
            .replay_document_layer_history(&address, HistoryDirection::Undo)
            .unwrap();
        assert_eq!(
            project
                .document_layer("A", &address.layer)
                .unwrap()
                .guidelines()
                .len(),
            3
        );
    }
}
