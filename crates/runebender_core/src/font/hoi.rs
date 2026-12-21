// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Guarded correspondence and document operations for scoped HOI authoring.
//!
//! Preview and export share exact cubic trajectories with local easing and connected handles.
//! Compilation samples these trajectories into disposable glyph-local sources.
//! Legacy glyph-level midpoint metadata keeps its separate existing behavior.

mod authoring;
mod evaluate;
pub use authoring::{HoiCurvePreset, HoiInterval, apply_hoi_curve_preset};
pub(super) use evaluate::curvature_bound;

use super::history::{HistoryDirection, HistoryReplayError, HistoryReplayOutcome};
use sha2::{Digest, Sha256};

use super::model::designspace::{AxisId, CanonicalAxis};
use super::model::hoi_trajectories::{HoiAxis, HoiEasing, HoiEndpoint, HoiTrajectory};
use super::project::Project;
use super::variable::LayerId;
use super::{ContourView, LayerPointType, LayerView, PointId};

/// One orthogonal axis slice `(orthogonal_coords, sorted_axis_sources)` for a glyph.
pub(in crate::font) type HoiSlice = (Vec<(AxisId, f64)>, Vec<(LayerId, f64)>);

/// Session-local addresses recovered from a validated persistent trajectory record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundHoiTrajectory {
    /// Current canonical axis identity.
    pub axis: AxisId,
    /// Current lower endpoint layer.
    pub lower_layer: LayerId,
    /// Current upper endpoint layer.
    pub upper_layer: LayerId,
    /// Current lower endpoint point identity.
    pub lower_point: PointId,
    /// Current upper endpoint point identity.
    pub upper_point: PointId,
}

fn axis_guard(axis: &CanonicalAxis) -> HoiAxis {
    HoiAxis {
        tag: axis.coordinates.tag.clone(),
        name: axis.coordinates.name.clone(),
        minimum: axis.coordinates.min,
        default: axis.coordinates.default,
        maximum: axis.coordinates.max,
        mapping: axis.coordinates.map.clone(),
    }
}

fn role(point_type: LayerPointType) -> char {
    match point_type {
        LayerPointType::Move => 'M',
        LayerPointType::Line => 'L',
        LayerPointType::OffCurve => 'O',
        LayerPointType::Curve => 'C',
        LayerPointType::QCurve => 'Q',
    }
}

fn topology(layer: LayerView<'_>) -> Result<Vec<Vec<char>>, String> {
    let mut contours = Vec::new();
    for contour in layer.contours() {
        if !contour.is_closed() || contour.is_hyper() {
            return Err("HOI v1 authoring supports closed cubic/line contours".into());
        }
        let points: Vec<_> = contour.points().collect();
        let roles: Vec<_> = points
            .iter()
            .map(|point| role(point.point_type()))
            .collect();
        if roles.is_empty()
            || roles.iter().all(|r| *r == 'O')
            || roles.iter().any(|r| matches!(r, 'Q' | 'M'))
            || points.iter().any(|p| !p.position().is_finite())
        {
            return Err(
                "HOI v1 needs finite explicit cubic/line nodes; quadratic controls are unsupported"
                    .into(),
            );
        }
        for (index, r) in roles.iter().enumerate().filter(|(_, r)| **r != 'O') {
            let controls = (1..roles.len())
                .take_while(|back| roles[(index + roles.len() - back) % roles.len()] == 'O')
                .count();
            if controls != if *r == 'C' { 2 } else { 0 } {
                return Err("HOI endpoint has invalid cubic control connectivity".into());
            }
        }
        contours.push(roles);
    }
    Ok(contours)
}

fn contour_winding_sign(contour: ContourView<'_>) -> i8 {
    let points: Vec<_> = contour.points().map(|point| point.position()).collect();
    if points.len() < 3 {
        return 0;
    }
    let mut area2 = 0.0_f64;
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        area2 += a.x * b.y - b.x * a.y;
    }
    if area2 > 1e-6 {
        1
    } else if area2 < -1e-6 {
        -1
    } else {
        0
    }
}

/// Hash contour topology, winding direction, point roles, and source identifiers without raw coordinates.
fn outline_fingerprint(layer: LayerView<'_>) -> Result<String, String> {
    let outline: Vec<_> = layer
        .contours()
        .map(|contour| {
            (
                contour.source_identifier(),
                contour.is_closed(),
                contour.is_hyper(),
                contour_winding_sign(contour),
                contour
                    .points()
                    .map(|point| (point.source_identifier(), role(point.point_type())))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let bytes = serde_json::to_vec(&outline).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// Legacy v1 coordinate-inclusive fingerprint kept so previously saved records still bind on load.
fn legacy_outline_fingerprint(layer: LayerView<'_>) -> Result<String, String> {
    let outline: Vec<_> = layer
        .contours()
        .map(|contour| {
            (
                contour.source_identifier(),
                contour.is_closed(),
                contour.is_hyper(),
                contour
                    .points()
                    .map(|point| {
                        (
                            point.source_identifier(),
                            role(point.point_type()),
                            point.is_smooth(),
                            point.position().x,
                            point.position().y,
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let bytes = serde_json::to_vec(&outline).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

impl Project {
    fn hoi_axis(&self, id: AxisId) -> Result<&CanonicalAxis, String> {
        let ds = self
            .document_designspace()
            .ok_or("HOI needs a Designspace")?;
        ds.axes()
            .iter()
            .find(|axis| axis.id() == id)
            .ok_or_else(|| "HOI axis no longer exists".into())
    }

    pub(in crate::font) fn hoi_layer_location<'a>(
        &'a self,
        ds: &'a super::model::designspace::CanonicalDesignspace,
        layer: &LayerId,
    ) -> Result<&'a super::model::designspace::CanonicalLocation, String> {
        ds.sparse_sources()
            .iter()
            .find(|candidate| candidate.layer == *layer)
            .map(|candidate| &candidate.location)
            .or_else(|| {
                ds.sources()
                    .iter()
                    .find(|candidate| candidate.default_layer == *layer)
                    .map(|candidate| &candidate.location)
            })
            .ok_or_else(|| "HOI source descriptor is missing".into())
    }

    pub(in crate::font) fn hoi_slices(
        &self,
        glyph: &str,
        axis: &CanonicalAxis,
    ) -> Result<Vec<HoiSlice>, String> {
        let ds = self
            .document_designspace()
            .ok_or("HOI needs a Designspace")?;
        let mut slices: Vec<HoiSlice> = Vec::new();
        for source in self.glyph_sources(glyph)? {
            let location = self.hoi_layer_location(ds, &source.layer)?;
            let value = location.design(axis);
            if !value.is_finite() || value < axis.design_minimum() || value > axis.design_maximum()
            {
                return Err("HOI source lies outside the supported axis range".into());
            }
            let mut orth = Vec::with_capacity(ds.axes().len().saturating_sub(1));
            for other in ds.axes() {
                if other.id() == axis.id() {
                    continue;
                }
                let other_value = location.design(other);
                if !other_value.is_finite()
                    || other_value < other.design_minimum()
                    || other_value > other.design_maximum()
                {
                    return Err("HOI source lies outside the supported axis range".into());
                }
                orth.push((other.id(), other_value));
            }
            if let Some((_, members)) = slices.iter_mut().find(|(coords, _)| {
                coords.len() == orth.len()
                    && coords
                        .iter()
                        .zip(&orth)
                        .all(|((_, a), (_, b))| (a - b).abs() <= 1e-6)
            }) {
                members.push((source.layer, value));
            } else {
                slices.push((orth, vec![(source.layer, value)]));
            }
        }
        for (_, sources) in &mut slices {
            sources.sort_by(|a, b| a.1.total_cmp(&b.1));
            if sources
                .windows(2)
                .any(|pair| (pair[0].1 - pair[1].1).abs() <= 1e-6)
            {
                return Err("HOI has ambiguous glyph sources at the same axis location".into());
            }
        }
        let default_orth: Vec<(AxisId, f64)> = ds
            .axes()
            .iter()
            .filter(|other| other.id() != axis.id())
            .map(|other| (other.id(), other.design_default()))
            .collect();
        let is_default_slice = |coords: &[(AxisId, f64)]| {
            coords.len() == default_orth.len()
                && coords
                    .iter()
                    .zip(&default_orth)
                    .all(|((_, a), (_, b))| (a - b).abs() <= 1e-6)
        };
        slices.sort_by(|(left, _), (right, _)| {
            is_default_slice(right)
                .cmp(&is_default_slice(left))
                .then_with(|| {
                    left.iter()
                        .zip(right)
                        .find_map(|((_, a), (_, b))| {
                            let ord = a.total_cmp(b);
                            (ord != std::cmp::Ordering::Equal).then_some(ord)
                        })
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
        Ok(slices)
    }

    fn hoi_interval(
        &self,
        glyph: &str,
        axis: &CanonicalAxis,
        lower: &LayerId,
        upper: &LayerId,
    ) -> Result<(f64, f64), String> {
        let slices = self.hoi_slices(glyph, axis)?;
        let pair = slices
            .iter()
            .find_map(|(_, sources)| {
                sources
                    .windows(2)
                    .find(|pair| &pair[0].0 == lower && &pair[1].0 == upper)
            })
            .ok_or(
                "HOI endpoints must be neighboring contributing glyph sources on the same orthogonal slice in increasing order",
            )?;
        let a = self
            .document_layer(glyph, lower)
            .ok_or("missing lower HOI glyph")?;
        let b = self
            .document_layer(glyph, upper)
            .ok_or("missing upper HOI glyph")?;
        if topology(a)? != topology(b)? {
            return Err("HOI endpoint contours have incompatible point order or roles".into());
        }
        Ok((pair[0].1, pair[1].1))
    }

    fn capture_hoi_endpoint(
        &self,
        glyph: &str,
        layer_id: &LayerId,
        location: f64,
        contour_index: usize,
        point_index: usize,
    ) -> Result<HoiEndpoint, String> {
        let ds = self
            .document_designspace()
            .ok_or("HOI needs a Designspace")?;
        let source = ds
            .sources()
            .iter()
            .find(|source| source.id() == layer_id.source)
            .ok_or("HOI source is missing")?;
        let layer = self
            .document_layer(glyph, layer_id)
            .ok_or("HOI glyph layer is missing")?;
        let contour = layer
            .contours()
            .nth(contour_index)
            .ok_or("HOI contour is missing")?;
        let point = contour
            .points()
            .nth(point_index)
            .ok_or("HOI point is missing")?;
        if point.point_type() == LayerPointType::OffCurve {
            return Err(
                "HOI authoring selects on-curve nodes; their outline handles follow".into(),
            );
        }
        Ok(HoiEndpoint {
            source: source.filename.clone(),
            layer: layer_id.name.clone(),
            location,
            contour: contour_index,
            point: point_index,
            contour_identifier: contour.source_identifier().map(str::to_owned),
            point_identifier: point.source_identifier().map(str::to_owned),
            outline_sha256: outline_fingerprint(layer)?,
        })
    }

    /// Capture a straight cubic authoring record without changing either endpoint drawing.
    ///
    /// The selected point is in `lower`; the upper correspondence uses validated outline order.
    /// Controls and easing may be adjusted before installing the record with `set_hoi_trajectories`.
    pub fn prepare_hoi_trajectory(
        &self,
        glyph: &str,
        axis: AxisId,
        lower: &LayerId,
        upper: &LayerId,
        point: PointId,
    ) -> Result<HoiTrajectory, String> {
        let axis = self.hoi_axis(axis)?;
        let (lo, hi) = self.hoi_interval(glyph, axis, lower, upper)?;
        let layer = self
            .document_layer(glyph, lower)
            .ok_or("HOI lower glyph is missing")?;
        let (ci, pi, a) = layer
            .contours()
            .enumerate()
            .find_map(|(ci, contour)| {
                contour
                    .points()
                    .enumerate()
                    .find(|(_, candidate)| candidate.id() == point)
                    .map(|(pi, point)| (ci, pi, point.position()))
            })
            .ok_or("selected HOI point is not in the lower source")?;
        let b = self
            .document_layer(glyph, upper)
            .and_then(|layer| layer.contours().nth(ci))
            .and_then(|contour| contour.points().nth(pi))
            .ok_or("upper HOI point is missing")?
            .position();
        let c1 = a.lerp(b, 1.0 / 3.0);
        let c2 = a.lerp(b, 2.0 / 3.0);
        let record = HoiTrajectory {
            glyph: glyph.to_owned(),
            axis: axis_guard(axis),
            lower: self.capture_hoi_endpoint(glyph, lower, lo, ci, pi)?,
            upper: self.capture_hoi_endpoint(glyph, upper, hi, ci, pi)?,
            controls: [[c1.x, c1.y], [c2.x, c2.y]],
            easing: HoiEasing::Linear,
        };
        record.validate()?;
        Ok(record)
    }

    /// Resolve a record to this session's identities, refusing stale or ambiguous correspondence.
    ///
    /// Point coordinate nudges that preserve contour topology, winding, and node identities keep
    /// the trajectory active and re-anchored to the updated master positions.
    /// Topology breaks, contour reversals, identity changes, or axis/location changes suspend the
    /// record rather than retargeting a stored point index to a different node.
    pub fn bind_hoi_trajectory(
        &self,
        record: &HoiTrajectory,
    ) -> Result<BoundHoiTrajectory, String> {
        record.validate()?;
        let ds = self
            .document_designspace()
            .ok_or("HOI needs a Designspace")?;
        let axis = ds
            .axes()
            .iter()
            .find(|axis| axis.coordinates.tag == record.axis.tag)
            .ok_or("HOI axis was removed or renamed")?;
        self.hoi_axis(axis.id())?;
        if axis_guard(axis) != record.axis {
            return Err(
                "HOI axis bounds or mapping changed; reauthor the affected trajectory".into(),
            );
        }
        let layer_id = |endpoint: &HoiEndpoint| -> Result<LayerId, String> {
            let source = ds
                .sources()
                .iter()
                .find(|source| source.filename == endpoint.source)
                .ok_or("HOI source was removed or renamed")?;
            Ok(LayerId {
                source: source.id(),
                name: endpoint.layer.clone(),
            })
        };
        let lower = layer_id(&record.lower)?;
        let upper = layer_id(&record.upper)?;
        let (lo, hi) = self.hoi_interval(&record.glyph, axis, &lower, &upper)?;
        let resolve =
            |endpoint: &HoiEndpoint, layer: &LayerId, location| -> Result<PointId, String> {
                let current = self.capture_hoi_endpoint(
                    &record.glyph,
                    layer,
                    location,
                    endpoint.contour,
                    endpoint.point,
                )?;
                let layer_view = self
                    .document_layer(&record.glyph, layer)
                    .ok_or_else(|| "HOI glyph layer is missing".to_owned())?;
                let same_address = current.source == endpoint.source
                    && current.layer == endpoint.layer
                    && current.location == endpoint.location
                    && current.contour == endpoint.contour
                    && current.point == endpoint.point
                    && current.contour_identifier == endpoint.contour_identifier
                    && current.point_identifier == endpoint.point_identifier;
                let same_topology = current.outline_sha256 == endpoint.outline_sha256
                    || legacy_outline_fingerprint(layer_view)? == endpoint.outline_sha256;
                if !same_address || !same_topology {
                    return Err(
                        "HOI endpoint topology, identity, or location changed; record suspended"
                            .into(),
                    );
                }
                layer_view
                    .contours()
                    .nth(endpoint.contour)
                    .and_then(|contour| contour.points().nth(endpoint.point))
                    .map(|point| point.id())
                    .ok_or_else(|| "HOI point is missing".into())
            };
        Ok(BoundHoiTrajectory {
            axis: axis.id(),
            lower_point: resolve(&record.lower, &lower, lo)?,
            upper_point: resolve(&record.upper, &upper, hi)?,
            lower_layer: lower,
            upper_layer: upper,
        })
    }

    /// Read authoring records, preserving malformed or unknown source payloads in place.
    pub fn hoi_trajectories(&self) -> Result<Vec<HoiTrajectory>, String> {
        self.document_designspace()
            .map_or_else(|| Ok(Vec::new()), |ds| ds.hoi_trajectories())
    }

    /// Install validated records and dirty only Designspace metadata, returning whether it changed.
    ///
    /// Unchanged suspended records may be retained while another record is removed.
    /// Newly added or edited records must rebind successfully. Each change records one undo step.
    pub fn set_hoi_trajectories(&mut self, records: &[HoiTrajectory]) -> Result<bool, String> {
        let before = self
            .document_designspace()
            .ok_or("HOI needs a Designspace")?
            .clone();
        let previous = before.hoi_trajectories()?;
        for record in records {
            if !previous.contains(record) {
                self.bind_hoi_trajectory(record)?;
            }
        }
        let mut after = before.clone();
        if !after.set_hoi_trajectories(records)? {
            return Ok(false);
        }
        self.variable
            .replace_designspace_if_current(&before, after.clone())
            .map_err(|_| "Designspace changed during HOI authoring")?;
        self.variable.revision = self.variable.revision.wrapping_add(1);
        self.ds_dirty = true;
        self.record_hoi_checkpoint(before, after);
        Ok(true)
    }

    /// Install bridged HOI trajectories during document load without recording undo or dirty state.
    pub(crate) fn install_initial_hoi_trajectories(
        &mut self,
        records: &[HoiTrajectory],
    ) -> Result<(), String> {
        let Some(mut designspace) = self.document_designspace().cloned() else {
            return Ok(());
        };
        if designspace.set_hoi_trajectories(records)? {
            self.variable.install_designspace(designspace);
        }
        Ok(())
    }

    /// Replay one guarded authoring transaction without changing any source drawing.
    ///
    /// A Designspace edit makes an older step stale. Restored records must still bind to
    /// their endpoint drawings; a failed replay leaves both the document and history intact.
    pub fn replay_hoi_history(
        &mut self,
        direction: HistoryDirection,
    ) -> Result<HistoryReplayOutcome, HistoryReplayError<String>> {
        self.replay_hoi_checkpoint(direction)
    }

    pub(super) fn restore_hoi_checkpoint(
        &mut self,
        expected: &super::model::designspace::CanonicalDesignspace,
        replacement: &super::model::designspace::CanonicalDesignspace,
    ) -> Result<(), String> {
        for record in replacement.hoi_trajectories()? {
            self.bind_hoi_trajectory(&record)?;
        }
        self.variable
            .replace_designspace_if_current(expected, replacement.clone())
            .map_err(|_| "Designspace changed during HOI history replay".to_owned())?;
        self.variable.revision = self.variable.revision.wrapping_add(1);
        self.ds_dirty = true;
        Ok(())
    }

    /// Validate authoring metadata before rendering or exporting, never silently linearizing it.
    pub(crate) fn require_evaluable_hoi(&self, glyph: Option<&str>) -> Result<(), String> {
        self.require_evaluable_hoi_records(glyph, &self.hoi_trajectories()?)
    }

    pub(crate) fn require_evaluable_hoi_records(
        &self,
        glyph: Option<&str>,
        records: &[HoiTrajectory],
    ) -> Result<(), String> {
        for record in records
            .iter()
            .filter(|record| glyph.is_none_or(|glyph| glyph == record.glyph))
        {
            self.bind_hoi_trajectory(record)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "hoi_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "hoi/evaluation_tests.rs"]
mod evaluation_tests;

#[cfg(test)]
mod resilience_tests {
    use super::tests::{fixture, record};
    use crate::font::var_model::Location;
    use crate::font::variable::GlyphLayerAddress;

    #[test]
    fn point_nudge_keeps_hoi_trajectory_active_and_reanchored() {
        let mut memory = fixture();
        let mut curve = record(&memory.project, "box", 1, 2, 0);
        curve.controls[0][1] += 120.0;
        curve.controls[1][1] += 80.0;
        let bound = memory
            .project
            .bind_hoi_trajectory(&curve)
            .expect("initial HOI binding");
        memory
            .project
            .set_hoi_trajectories(std::slice::from_ref(&curve))
            .expect("install HOI curve");

        let other_point = memory
            .project
            .document_layer("box", &bound.lower_layer)
            .expect("lower layer")
            .contours()
            .next()
            .expect("contour")
            .points()
            .nth(1)
            .expect("second point")
            .id();

        let address = GlyphLayerAddress {
            glyph: "box".into(),
            layer: bound.lower_layer,
        };
        let mut edit = memory
            .project
            .begin_document_layer_transaction(&address)
            .expect("begin edit");
        edit.draft_mut()
            .set_point_position(bound.lower_point, kurbo::Point::new(405.0, 290.0))
            .expect("nudge tracked point");
        edit.draft_mut()
            .set_point_position(other_point, kurbo::Point::new(395.0, 425.0))
            .expect("nudge sibling point");
        memory
            .project
            .commit_document_layer_transaction(edit)
            .expect("commit nudge");

        assert!(
            memory.project.bind_hoi_trajectory(&curve).is_ok(),
            "coordinate nudges preserving topology must keep HOI active"
        );
        let geom = memory
            .project
            .hoi_curve_points(&curve)
            .expect("re-anchored HOI curve points");
        assert_eq!(
            geom[0],
            kurbo::Point::new(405.0, 290.0),
            "HOI curve start must re-anchor to nudged master position"
        );

        let mid = Location::from([("Weight".into(), 0.37)]);
        assert!(
            memory
                .project
                .try_interpolated_layer_at("box", &mid)
                .is_ok(),
            "interpolated preview must remain evaluable after point nudge"
        );
        assert!(
            memory.project.babelfont_snapshot().is_ok(),
            "variable export snapshot must remain evaluable after point nudge"
        );
    }

    #[test]
    fn topology_break_still_suspends_hoi_trajectory() {
        let mut memory = fixture();
        let curve = record(&memory.project, "box", 1, 2, 0);
        let bound = memory
            .project
            .bind_hoi_trajectory(&curve)
            .expect("initial box binding");
        memory
            .project
            .set_hoi_trajectories(std::slice::from_ref(&curve))
            .expect("install box curve");

        let last_point = memory
            .project
            .document_layer("box", &bound.lower_layer)
            .expect("box lower layer")
            .contours()
            .next()
            .expect("box contour")
            .points()
            .nth(3)
            .expect("fourth box point")
            .id();
        let address = GlyphLayerAddress {
            glyph: "box".into(),
            layer: bound.lower_layer,
        };
        let mut edit = memory
            .project
            .begin_document_layer_transaction(&address)
            .expect("begin delete edit");
        edit.draft_mut()
            .delete_points(&[last_point])
            .expect("delete point");
        memory
            .project
            .commit_document_layer_transaction(edit)
            .expect("commit delete");

        assert!(
            memory.project.bind_hoi_trajectory(&curve).is_err(),
            "deleting a point must suspend the HOI trajectory"
        );
    }
}
