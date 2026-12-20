// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Read-only authoring geometry and transient previews for interactive HOI tools.

use kurbo::{BezPath, Point};

use super::{AxisId, HoiTrajectory, LayerId, LayerPointType, Project};
use crate::font::var_model::{Location, normalize_value};

/// Geometric shape presets for cubic HOI point trajectories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoiCurvePreset {
    /// Straight chord with controls at `1/3` and `2/3` between `p0` and `p1`.
    Linear,
    /// Smooth circular-arc-like cubic bowing clockwise (`-perp * 0.27614237`).
    ArcCw,
    /// Smooth circular-arc-like cubic bowing counterclockwise (`+perp * 0.27614237`).
    ArcCcw,
    /// Gentle quadratic-equivalent symmetric outward bulge (`+perp * 0.18`).
    Bulge,
    /// Antisymmetric S-bend (`+perp * 0.20` on `c1`, `-perp * 0.20` on `c2`).
    SCurve,
    /// Mirror `current_controls[0]` across the chord midpoint into `c2`.
    Symmetrize,
}

impl HoiCurvePreset {
    /// All curve presets in inspector display order.
    pub const ALL: [Self; 6] = [
        Self::Linear,
        Self::ArcCw,
        Self::ArcCcw,
        Self::Bulge,
        Self::SCurve,
        Self::Symmetrize,
    ];

    /// Crisp short UI label for this preset.
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::ArcCw => "Arc CW",
            Self::ArcCcw => "Arc CCW",
            Self::Bulge => "Bulge",
            Self::SCurve => "S-Curve",
            Self::Symmetrize => "Symmetrize",
        }
    }
}

/// Compute absolute cubic control points `[c1, c2]` for a trajectory preset between `p0` and `p1`.
///
/// Degenerate or zero-length chords (`dx * dx + dy * dy <= 1e-12`) return `[p0, p1]` cleanly.
pub fn apply_hoi_curve_preset(
    p0: [f64; 2],
    p1: [f64; 2],
    current_controls: [[f64; 2]; 2],
    preset: HoiCurvePreset,
) -> [[f64; 2]; 2] {
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len_sq = dx * dx + dy * dy;
    if !len_sq.is_finite() || len_sq <= 1e-12 {
        return [p0, p1];
    }
    let t1 = [p0[0] + dx / 3.0, p0[1] + dy / 3.0];
    let t2 = [p0[0] + 2.0 * dx / 3.0, p0[1] + 2.0 * dy / 3.0];
    let perp = [-dy, dx];
    match preset {
        HoiCurvePreset::Linear => [t1, t2],
        HoiCurvePreset::ArcCw => {
            const K: f64 = -0.276_142_37;
            [
                [t1[0] + perp[0] * K, t1[1] + perp[1] * K],
                [t2[0] + perp[0] * K, t2[1] + perp[1] * K],
            ]
        }
        HoiCurvePreset::ArcCcw => {
            const K: f64 = 0.276_142_37;
            [
                [t1[0] + perp[0] * K, t1[1] + perp[1] * K],
                [t2[0] + perp[0] * K, t2[1] + perp[1] * K],
            ]
        }
        HoiCurvePreset::Bulge => {
            const K: f64 = 0.18;
            [
                [t1[0] + perp[0] * K, t1[1] + perp[1] * K],
                [t2[0] + perp[0] * K, t2[1] + perp[1] * K],
            ]
        }
        HoiCurvePreset::SCurve => {
            const K: f64 = 0.20;
            [
                [t1[0] + perp[0] * K, t1[1] + perp[1] * K],
                [t2[0] - perp[0] * K, t2[1] - perp[1] * K],
            ]
        }
        HoiCurvePreset::Symmetrize => {
            let c1 = current_controls[0];
            if !c1[0].is_finite() || !c1[1].is_finite() {
                return [t1, t2];
            }
            let rx = c1[0] - p0[0];
            let ry = c1[1] - p0[1];
            let u = (rx * dx + ry * dy) / len_sq;
            let v = (rx * perp[0] + ry * perp[1]) / len_sq;
            let u2 = 1.0 - u;
            let c2 = [p0[0] + u2 * dx + v * perp[0], p0[1] + u2 * dy + v * perp[1]];
            [c1, c2]
        }
    }
}

/// One supported neighboring interval for a glyph on a continuous axis slice.
#[derive(Clone, Debug, PartialEq)]
pub struct HoiInterval {
    /// Stable axis identity.
    pub axis: AxisId,
    /// Axis name used by normalized locations.
    pub axis_name: String,
    /// Lower contributing glyph layer, including authored sparse layers.
    pub lower: LayerId,
    /// Upper contributing glyph layer.
    pub upper: LayerId,
    /// Lower mapped design coordinate.
    pub lower_location: f64,
    /// Upper mapped design coordinate.
    pub upper_location: f64,
}

impl Project {
    /// List neighboring intervals without modifying the source drawings or authoring data.
    pub fn hoi_intervals(&self, glyph: &str) -> Result<Vec<HoiInterval>, String> {
        let ds = self
            .document_designspace()
            .ok_or("Interpolation editing needs a Designspace")?;
        if ds.axes().is_empty() {
            return Err("Interpolation editing needs a continuous axis".into());
        }
        let mut intervals = Vec::new();
        for axis in ds.axes() {
            self.hoi_axis(axis.id())?;
            for (_, sources) in self.hoi_slices(glyph, axis)? {
                for pair in sources.windows(2) {
                    intervals.push(HoiInterval {
                        axis: axis.id(),
                        axis_name: axis.coordinates.name.clone(),
                        lower: pair[0].0.clone(),
                        upper: pair[1].0.clone(),
                        lower_location: pair[0].1,
                        upper_location: pair[1].1,
                    });
                }
            }
        }
        Ok(intervals)
    }

    /// All on-curve connections in an interval, using stored curves where they still bind.
    /// Straight connections returned here are not added to the document until edited.
    pub fn hoi_connections(
        &self,
        glyph: &str,
        interval: &HoiInterval,
    ) -> Result<Vec<HoiTrajectory>, String> {
        let axis = self.hoi_axis(interval.axis)?;
        self.hoi_interval(glyph, axis, &interval.lower, &interval.upper)?;
        let records = self.hoi_trajectories()?;
        self.require_evaluable_hoi(Some(glyph))?;
        let layer = self
            .document_layer(glyph, &interval.lower)
            .ok_or("Missing lower glyph")?;
        let mut result = Vec::new();
        for contour in layer.contours() {
            for point in contour
                .points()
                .filter(|point| point.point_type() != LayerPointType::OffCurve)
            {
                let straight = self.prepare_hoi_trajectory(
                    glyph,
                    interval.axis,
                    &interval.lower,
                    &interval.upper,
                    point.id(),
                )?;
                result.push(
                    records
                        .iter()
                        .find(|record| record.same_scope(&straight))
                        .cloned()
                        .unwrap_or(straight),
                );
            }
        }
        Ok(result)
    }

    /// Resolve the four geometric cubic points of a validated trajectory.
    pub fn hoi_trajectory_geometry(&self, record: &HoiTrajectory) -> Result<[Point; 4], String> {
        self.hoi_curve_points(record)
    }

    /// Convert interval progress to a normalized design location, without applying a user map twice.
    pub fn hoi_location(&self, interval: &HoiInterval, progress: f64) -> Result<Location, String> {
        if !progress.is_finite() || !(0.0..=1.0).contains(&progress) {
            return Err("Interpolation progress must be between zero and one".into());
        }
        let ds = self
            .document_designspace()
            .ok_or("HOI needs a Designspace")?;
        let axis = self.hoi_axis(interval.axis)?;
        let lower_loc = self.hoi_layer_location(ds, &interval.lower)?;
        let mut location = lower_loc.to_normalized(ds.axes())?;
        let design = interval.lower_location
            + progress * (interval.upper_location - interval.lower_location);
        location.insert(
            axis.coordinates.name.clone(),
            normalize_value(
                design,
                axis.design_minimum(),
                axis.design_default(),
                axis.design_maximum(),
            ),
        );
        Ok(location)
    }

    /// User-space orthogonal axis coordinates `(tag, user_value)` for an interval's slice.
    pub fn hoi_interval_orthogonal_user_coords(
        &self,
        interval: &HoiInterval,
    ) -> Result<Vec<(String, f64)>, String> {
        let ds = self
            .document_designspace()
            .ok_or("HOI needs a Designspace")?;
        let lower_loc = self.hoi_layer_location(ds, &interval.lower)?;
        let mut coords = Vec::with_capacity(ds.axes().len().saturating_sub(1));
        for axis in ds.axes() {
            if axis.id() == interval.axis {
                continue;
            }
            let user = axis.coordinates.design_to_user(lower_loc.design(axis));
            coords.push((axis.coordinates.tag.clone(), user));
        }
        Ok(coords)
    }

    /// Evaluate a transient authoring draft, including components, without history, revision, or writes.
    pub fn preview_hoi_trajectories(
        &self,
        glyph: &str,
        location: &Location,
        records: &[HoiTrajectory],
    ) -> Result<BezPath, String> {
        for (index, record) in records.iter().enumerate() {
            if records[..index]
                .iter()
                .any(|other| record.same_scope(other))
            {
                return Err("Duplicate HOI trajectory in preview".into());
            }
        }
        crate::font::project::resolve_component_outline(glyph, &mut |name| {
            self.try_interpolated_layer_with_hoi(name, location, records)
        })
    }
}

#[cfg(test)]
mod tests {
    use kurbo::{CubicBez, ParamCurve as _, Point};

    use super::{HoiCurvePreset, apply_hoi_curve_preset};
    use crate::font::hoi::tests::{files, fixture, root, saved_files};

    fn project_chord_frame(p0: [f64; 2], p1: [f64; 2], q: [f64; 2]) -> (f64, f64) {
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len_sq = dx * dx + dy * dy;
        let rx = q[0] - p0[0];
        let ry = q[1] - p0[1];
        let u = (rx * dx + ry * dy) / len_sq;
        let v = (rx * (-dy) + ry * dx) / len_sq;
        (u, v)
    }

    fn assert_pair_close(actual: [f64; 2], expected: [f64; 2], context: &str) {
        assert!(
            (actual[0] - expected[0]).abs() <= 1e-9 && (actual[1] - expected[1]).abs() <= 1e-9,
            "{context}: expected {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn curve_preset_labels_match_ui_names() {
        let labels: Vec<&str> = HoiCurvePreset::ALL
            .into_iter()
            .map(HoiCurvePreset::label)
            .collect();
        assert_eq!(
            labels,
            [
                "Linear",
                "Arc CW",
                "Arc CCW",
                "Bulge",
                "S-Curve",
                "Symmetrize",
            ],
            "preset labels must stay crisp and ordered"
        );
    }

    #[test]
    fn curve_presets_produce_expected_geometry() {
        let p0 = [100.0, 50.0];
        let p1 = [400.0, 250.0];
        let unused = [p0, p1];

        let linear = apply_hoi_curve_preset(p0, p1, unused, HoiCurvePreset::Linear);
        let (u1, v1) = project_chord_frame(p0, p1, linear[0]);
        let (u2, v2) = project_chord_frame(p0, p1, linear[1]);
        assert_pair_close([u1, v1], [1.0 / 3.0, 0.0], "Linear c1");
        assert_pair_close([u2, v2], [2.0 / 3.0, 0.0], "Linear c2");

        let arc_cw = apply_hoi_curve_preset(p0, p1, unused, HoiCurvePreset::ArcCw);
        let arc_ccw = apply_hoi_curve_preset(p0, p1, unused, HoiCurvePreset::ArcCcw);
        for (i, expected_u) in [1.0 / 3.0, 2.0 / 3.0].into_iter().enumerate() {
            let (cw_u, cw_v) = project_chord_frame(p0, p1, arc_cw[i]);
            let (ccw_u, ccw_v) = project_chord_frame(p0, p1, arc_ccw[i]);
            assert_pair_close([cw_u, cw_v], [expected_u, -0.276_142_37], "ArcCw");
            assert_pair_close([ccw_u, ccw_v], [expected_u, 0.276_142_37], "ArcCcw");
            assert!(
                (cw_v + ccw_v).abs() <= 1e-12 && cw_v < 0.0 && ccw_v > 0.0,
                "ArcCw and ArcCcw must have opposite perpendicular signs"
            );
        }

        let bulge = apply_hoi_curve_preset(p0, p1, unused, HoiCurvePreset::Bulge);
        let (bu1, bv1) = project_chord_frame(p0, p1, bulge[0]);
        let (bu2, bv2) = project_chord_frame(p0, p1, bulge[1]);
        assert_pair_close([bu1, bv1], [1.0 / 3.0, 0.18], "Bulge c1");
        assert_pair_close([bu2, bv2], [2.0 / 3.0, 0.18], "Bulge c2");

        let s_curve = apply_hoi_curve_preset(p0, p1, unused, HoiCurvePreset::SCurve);
        let (su1, sv1) = project_chord_frame(p0, p1, s_curve[0]);
        let (su2, sv2) = project_chord_frame(p0, p1, s_curve[1]);
        assert_pair_close([su1, sv1], [1.0 / 3.0, 0.20], "SCurve c1");
        assert_pair_close([su2, sv2], [2.0 / 3.0, -0.20], "SCurve c2");
        let mid = CubicBez::new(
            Point::new(p0[0], p0[1]),
            Point::new(s_curve[0][0], s_curve[0][1]),
            Point::new(s_curve[1][0], s_curve[1][1]),
            Point::new(p1[0], p1[1]),
        )
        .eval(0.5);
        assert_pair_close(
            [mid.x, mid.y],
            [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5],
            "SCurve midpoint must pass through (p0 + p1) / 2",
        );
    }

    #[test]
    fn symmetrize_mirrors_chord_frame_and_is_idempotent() {
        let p0 = [20.0, -40.0];
        let p1 = [220.0, 110.0];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let u = 0.25;
        let v = 0.31;
        let c1 = [p0[0] + u * dx - v * dy, p0[1] + u * dy + v * dx];
        let asymmetric = [c1, [-500.0, 900.0]];

        let once = apply_hoi_curve_preset(p0, p1, asymmetric, HoiCurvePreset::Symmetrize);
        assert_pair_close(once[0], c1, "Symmetrize preserves c1");
        let (u2, v2) = project_chord_frame(p0, p1, once[1]);
        assert_pair_close([u2, v2], [1.0 - u, v], "Symmetrize mirrors (u, v)");

        let twice = apply_hoi_curve_preset(p0, p1, once, HoiCurvePreset::Symmetrize);
        assert_pair_close(twice[0], once[0], "Symmetrize is idempotent on c1");
        assert_pair_close(twice[1], once[1], "Symmetrize is idempotent on c2");

        let fallback = apply_hoi_curve_preset(
            p0,
            p1,
            [[f64::NAN, 0.0], [0.0, 0.0]],
            HoiCurvePreset::Symmetrize,
        );
        let linear = apply_hoi_curve_preset(p0, p1, [p0, p1], HoiCurvePreset::Linear);
        assert_pair_close(fallback[0], linear[0], "Non-finite c1 falls back to Linear");
        assert_pair_close(fallback[1], linear[1], "Non-finite c1 falls back to Linear");
    }

    #[test]
    fn curve_presets_handle_degenerate_and_zero_length_chords_safely() {
        let cases = [
            ([120.0, 340.0], [120.0, 340.0]),
            ([120.0, 340.0], [120.0 + 1e-7, 340.0 - 1e-7]),
        ];
        for (p0, p1) in cases {
            for preset in HoiCurvePreset::ALL {
                let controls =
                    apply_hoi_curve_preset(p0, p1, [[999.0, -999.0], [0.0, 0.0]], preset);
                assert_eq!(
                    controls,
                    [p0, p1],
                    "degenerate chord for {preset:?} must return [p0, p1]"
                );
                assert!(
                    controls.iter().flatten().all(|value| value.is_finite()),
                    "degenerate chord for {preset:?} must stay finite"
                );
            }
        }
    }

    #[test]
    fn authoring_preview_has_no_revision_history_or_source_side_effects() {
        let mut memory = fixture();
        let project = &mut memory.project;
        let interval = &project.hoi_intervals("dot").unwrap()[0];
        let connections = project.hoi_connections("dot", interval).unwrap();
        assert_eq!(connections.len(), 4, "only on-curve points are connections");
        let mut record = connections[0].clone();
        record.controls[0][1] += 80.0;
        record.controls[1][1] += 120.0;
        let location = project.hoi_location(interval, 0.37).unwrap();
        let revision = project.document_revision();
        let preview = project
            .preview_hoi_trajectories("dot", &location, &[record.clone()])
            .unwrap();
        assert_ne!(
            preview,
            project
                .preview_hoi_trajectories("dot", &location, &[])
                .unwrap()
        );
        assert_eq!(project.document_revision(), revision);
        assert!(!project.is_modified());
        assert!(project.hoi_trajectories().unwrap().is_empty());
        assert!(
            project
                .preview_hoi_trajectories("dot", &location, &[record.clone(), record.clone()])
                .is_err()
        );
        project.set_hoi_trajectories(&[record.clone()]).unwrap();
        assert_eq!(
            project
                .preview_hoi_trajectories("dot", &location, &[record])
                .unwrap(),
            preview
        );
        let original = files(&root());
        let saved = saved_files(&memory, original.clone());
        for (name, bytes) in original.iter().filter(|(name, _)| name.ends_with(".glif")) {
            assert_eq!(&saved[name], bytes, "{name}");
        }
    }
}
