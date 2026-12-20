// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Adapter for `lilufo` font sources (`.lilufo/` directories, `.lilufo.json`, and `.lilufo.jsonl`).
//!
//! Opening a `lilufo` source lowers its authored masters through the reference `lilufo` crate into a
//! `DesignSpace` 5 and UFO 3 working copy inside Runebender's managed cache directory and bridges
//! `lilufo` `trajectories` directly into Runebender's native `com.runebender.hoiTrajectories`
//! records so live editing, `Edit Interpolation (I)`, axis scrubbing, Designspace Map inspection,
//! and `fontc` preview compilation work immediately without cluttering the master list.

use std::path::Path;

use lilufo::model::SampleInterpolation;
use lilufo::model::hoi::{
    HandlePolicy, TrajectoryCurve, TrajectoryFrame, TrajectoryTiming, chord_to_world,
    circular_arc_sweep, circular_arc_to_cubic, nonlinear_deviations, quad_to_cubic_controls,
};

use super::glyphs_import::{ConversionResult, ConvertedFile};
use crate::font::LayerPointType;
use crate::font::model::hoi_trajectories::{HoiEasing, HoiTrajectory, write_trajectories};
use crate::font::project::Project;

/// Convert a `.lilufo/` directory, `.lilufo.json`, or `.lilufo.jsonl` source to UFO files
/// and, when it defines axes or multiple masters, a `DesignSpace` 5 document with native HOI
/// trajectories bridged from `lilufo`.
pub fn to_ufo_files(path: &Path) -> Result<ConversionResult, String> {
    let doc = lilufo::load_path(path)?;
    let family_name = doc.font.family_name.primary().to_owned();
    let has_axes = doc.axes.as_ref().is_some_and(|axes| !axes.axes.is_empty());

    let temporary = crate::helper_process::TemporaryDirectory::new("runebender-lilufo")
        .map_err(|error| error.to_string())?;
    let scratch = temporary.path();

    let report = lilufo::export_designspace_masters_only(&doc, None, scratch)?;

    let mut warnings = Vec::new();
    // Single-master static fonts open directly as one UFO without a DesignSpace wrapper.
    if !has_axes && report.master_count <= 1 {
        let _ = std::fs::remove_file(&report.designspace_path);
    } else {
        let bridged = bridge_lilufo_trajectories(&doc, &report.designspace_path, &mut warnings)?;
        if bridged > 0 {
            warnings.push(format!(
                "Loaded {bridged} native Higher-Order Interpolation (HOI) node trajectories (press I in the glyph editor to inspect and edit)."
            ));
        }
    }

    if let Some(specimens) = &doc.specimens
        && !specimens.sheets.is_empty()
    {
        warnings.push(format!(
            "Source includes {} calibrated specimen sheet(s) in specimens.json.",
            specimens.sheets.len()
        ));
    }

    let files = collect_text_files(scratch)?;
    Ok(ConversionResult {
        family_name,
        files,
        warnings,
    })
}

fn bridge_lilufo_trajectories(
    doc: &lilufo::Document,
    designspace_path: &Path,
    warnings: &mut Vec<String>,
) -> Result<usize, String> {
    let Some((_, _, _, glyphs)) = doc.style_entries().into_iter().next() else {
        return Ok(0);
    };

    let has_pass_through = glyphs.values().any(|glyph| {
        glyph
            .samples
            .iter()
            .any(|sample| sample.interpolation == SampleInterpolation::HoiPassThrough)
    });
    if has_pass_through {
        warnings.push(
            "Source uses hoi_pass_through samples; interactive preview uses linear knot interpolation while CLI lilufo export lowers full Catmull-Rom splines.".into(),
        );
    }

    let has_trajectories = glyphs
        .values()
        .any(|glyph| glyph.trajectories.iter().any(|t| t.suspended.is_none()));
    if !has_trajectories {
        return Ok(0);
    }

    let project = Project::load(designspace_path).map_err(|error| error.to_string())?;
    let ds = project
        .document_designspace()
        .ok_or("staged lilufo DesignSpace is missing")?;
    let axes_doc = doc.axes.as_ref();

    let mut records: Vec<HoiTrajectory> = Vec::new();
    let mut skipped_non_neighbor = 0_usize;
    let mut skipped_large_arc = 0_usize;
    let mut approx_cubic_timing = 0_usize;
    let mut approx_handle_policy = 0_usize;

    for (glyph_name, glyph) in glyphs {
        if glyph.trajectories.iter().all(|t| t.suspended.is_some()) {
            continue;
        }
        let Ok(intervals) = project.hoi_intervals(glyph_name) else {
            continue;
        };

        for traj in &glyph.trajectories {
            if traj.suspended.is_some() {
                continue;
            }
            if traj.handle_policy != HandlePolicy::FollowNode {
                approx_handle_policy += 1;
            }
            let Some(ds_axis) = ds
                .axes()
                .iter()
                .find(|axis| axis.coordinates.tag == traj.axis)
            else {
                continue;
            };
            let l0 = traj.span[0].resolve(axes_doc)?;
            let l1 = traj.span[1].resolve(axes_doc)?;
            let u0 = l0
                .get(&traj.axis)
                .copied()
                .unwrap_or(ds_axis.coordinates.default);
            let u1 = l1
                .get(&traj.axis)
                .copied()
                .unwrap_or(ds_axis.coordinates.default);
            let d0 = ds_axis.coordinates.user_to_design(u0);
            let d1 = ds_axis.coordinates.user_to_design(u1);
            if (d1 - d0).abs() < 1e-6 {
                continue;
            }
            let (lo_d, hi_d, reversed) = if d0 <= d1 {
                (d0, d1, false)
            } else {
                (d1, d0, true)
            };
            let easing = map_timing(&traj.timing, reversed, &mut approx_cubic_timing);

            let matching_intervals: Vec<_> = intervals
                .iter()
                .filter(|interval| {
                    interval.axis == ds_axis.id()
                        && (interval.lower_location - lo_d).abs() <= 1e-4
                        && (interval.upper_location - hi_d).abs() <= 1e-4
                })
                .collect();
            if matching_intervals.is_empty() {
                skipped_non_neighbor += 1;
                continue;
            }

            for interval in matching_intervals {
                let orth_coords = project.hoi_interval_orthogonal_user_coords(interval)?;
                let mut s_perp = 1.0;
                for (orth_tag, &[min, peak, max]) in &traj.support {
                    if let Some((_, val)) = orth_coords.iter().find(|(tag, _)| tag == orth_tag) {
                        s_perp *= tent_scalar(min, peak, max, *val);
                    }
                }
                if s_perp <= 1e-6 {
                    continue;
                }

                let (Some(lower_layer), Some(upper_layer)) = (
                    project.document_layer(glyph_name, &interval.lower),
                    project.document_layer(glyph_name, &interval.upper),
                ) else {
                    continue;
                };

                // Collect every on-curve node with its UFO identifier and endpoint coordinates.
                let mut nodes = Vec::new();
                for (lower_contour, upper_contour) in
                    lower_layer.contours().zip(upper_layer.contours())
                {
                    for (lower_pt, upper_pt) in lower_contour.points().zip(upper_contour.points()) {
                        if lower_pt.point_type() == LayerPointType::OffCurve {
                            continue;
                        }
                        if let Some(ident) = lower_pt.source_identifier() {
                            let p0 = [lower_pt.position().x, lower_pt.position().y];
                            let p1 = [upper_pt.position().x, upper_pt.position().y];
                            nodes.push((ident.to_owned(), lower_pt.id(), p0, p1));
                        }
                    }
                }

                struct BridgedControl {
                    point_id: crate::font::PointId,
                    p0: [f64; 2],
                    p1: [f64; 2],
                    c1: [f64; 2],
                    c2: [f64; 2],
                }

                let mut target_controls: Vec<BridgedControl> = Vec::new();
                match &traj.curve {
                    TrajectoryCurve::CubicBezier { controls } => {
                        for (pattern, [ctrl1, ctrl2]) in controls {
                            for (ident, point_id, p0, p1) in &nodes {
                                if !matches_pattern(ident, pattern) {
                                    continue;
                                }
                                let (p_start, p_end) =
                                    if reversed { (*p1, *p0) } else { (*p0, *p1) };
                                let (c1_src, c2_src) = match traj.frame {
                                    TrajectoryFrame::World => (*ctrl1, *ctrl2),
                                    TrajectoryFrame::Chord => (
                                        chord_to_world(p_start, p_end, *ctrl1),
                                        chord_to_world(p_start, p_end, *ctrl2),
                                    ),
                                };
                                let (c1_w, c2_w) = if reversed {
                                    (c2_src, c1_src)
                                } else {
                                    (c1_src, c2_src)
                                };
                                target_controls.push(BridgedControl {
                                    point_id: *point_id,
                                    p0: *p0,
                                    p1: *p1,
                                    c1: c1_w,
                                    c2: c2_w,
                                });
                            }
                        }
                    }
                    TrajectoryCurve::QuadraticBezier { controls } => {
                        for (pattern, ctrl) in controls {
                            for (ident, point_id, p0, p1) in &nodes {
                                if !matches_pattern(ident, pattern) {
                                    continue;
                                }
                                let (p_start, p_end) =
                                    if reversed { (*p1, *p0) } else { (*p0, *p1) };
                                let q_w = match traj.frame {
                                    TrajectoryFrame::World => *ctrl,
                                    TrajectoryFrame::Chord => chord_to_world(p_start, p_end, *ctrl),
                                };
                                let (c1_src, c2_src) = quad_to_cubic_controls(p_start, q_w, p_end);
                                let (c1_w, c2_w) = if reversed {
                                    (c2_src, c1_src)
                                } else {
                                    (c1_src, c2_src)
                                };
                                target_controls.push(BridgedControl {
                                    point_id: *point_id,
                                    p0: *p0,
                                    p1: *p1,
                                    c1: c1_w,
                                    c2: c2_w,
                                });
                            }
                        }
                    }
                    TrajectoryCurve::CircularArc {
                        center,
                        direction,
                        sweep_deg,
                    } => {
                        let cw = direction == "cw";
                        for (ident, point_id, p0, p1) in &nodes {
                            if !traj.targets.iter().any(|pat| matches_pattern(ident, pat)) {
                                continue;
                            }
                            let (p_start, p_end) = if reversed { (*p1, *p0) } else { (*p0, *p1) };
                            let sweep = circular_arc_sweep(p_start, p_end, *center, cw, *sweep_deg);
                            if sweep.abs() > std::f64::consts::FRAC_PI_2 + 1e-3
                                || sweep_deg.is_some_and(|deg| deg.abs() > 90.5)
                            {
                                skipped_large_arc += 1;
                                continue;
                            }
                            let (c1_src, c2_src, _) =
                                circular_arc_to_cubic(p_start, p_end, *center, cw);
                            let (c1_w, c2_w) = if reversed {
                                (c2_src, c1_src)
                            } else {
                                (c1_src, c2_src)
                            };
                            target_controls.push(BridgedControl {
                                point_id: *point_id,
                                p0: *p0,
                                p1: *p1,
                                c1: c1_w,
                                c2: c2_w,
                            });
                        }
                    }
                }

                for BridgedControl {
                    point_id,
                    p0,
                    p1,
                    c1: c1_w,
                    c2: c2_w,
                } in target_controls
                {
                    let (dc1, dc2) = nonlinear_deviations(p0, c1_w, c2_w, p1);
                    let t1 = [
                        (2.0 / 3.0) * p0[0] + (1.0 / 3.0) * p1[0],
                        (2.0 / 3.0) * p0[1] + (1.0 / 3.0) * p1[1],
                    ];
                    let t2 = [
                        (1.0 / 3.0) * p0[0] + (2.0 / 3.0) * p1[0],
                        (1.0 / 3.0) * p0[1] + (2.0 / 3.0) * p1[1],
                    ];
                    let c1 = [t1[0] + s_perp * dc1[0], t1[1] + s_perp * dc1[1]];
                    let c2 = [t2[0] + s_perp * dc2[0], t2[1] + s_perp * dc2[1]];
                    let Ok(mut record) = project.prepare_hoi_trajectory(
                        glyph_name,
                        interval.axis,
                        &interval.lower,
                        &interval.upper,
                        point_id,
                    ) else {
                        continue;
                    };
                    record.controls = [c1, c2];
                    record.easing = easing;
                    if record.validate().is_err() {
                        continue;
                    }
                    if let Some(existing) = records.iter_mut().find(|old| old.same_scope(&record)) {
                        existing.controls[0][0] += s_perp * dc1[0];
                        existing.controls[0][1] += s_perp * dc1[1];
                        existing.controls[1][0] += s_perp * dc2[0];
                        existing.controls[1][1] += s_perp * dc2[1];
                    } else {
                        records.push(record);
                    }
                }
            }
        }
    }

    if skipped_non_neighbor > 0 {
        warnings.push(format!(
            "{skipped_non_neighbor} lilufo HOI trajectory span(s) do not match a single neighboring master interval and were skipped."
        ));
    }
    if skipped_large_arc > 0 {
        warnings.push(format!(
            "{skipped_large_arc} circular-arc node target(s) sweep >90 deg and cannot be represented by a single cubic HOI curve in the editor."
        ));
    }
    if approx_cubic_timing > 0 {
        warnings.push(format!(
            "{approx_cubic_timing} custom cubic_1d timing curve(s) approximated as ease-in-out in Runebender."
        ));
    }
    if approx_handle_policy > 0 {
        warnings.push(format!(
            "{approx_handle_policy} trajectory record(s) use non-default handle_policy; Runebender applies follow_node handle movement."
        ));
    }

    if !records.is_empty() {
        let mut ds_doc = crate::font::persistence::designspace::load(designspace_path)
            .map_err(|error| error.to_string())?;
        write_trajectories(&mut ds_doc.lib, &records)?;
        let xml = crate::font::persistence::designspace::to_xml(&ds_doc)?;
        std::fs::write(designspace_path, xml)
            .map_err(|error| format!("{}: {error}", designspace_path.display()))?;
    }

    Ok(records.len())
}

fn map_timing(
    timing: &TrajectoryTiming,
    reversed: bool,
    approx_cubic_timing: &mut usize,
) -> HoiEasing {
    let base = match timing {
        TrajectoryTiming::Linear => HoiEasing::Linear,
        TrajectoryTiming::Preset(name) => match name.as_str() {
            "ease_in" => HoiEasing::EaseIn,
            "ease_out" => HoiEasing::EaseOut,
            "ease_in_out" => HoiEasing::EaseInOut,
            _ => HoiEasing::Linear,
        },
        TrajectoryTiming::Cubic1d { .. } => {
            *approx_cubic_timing += 1;
            HoiEasing::EaseInOut
        }
    };
    if !reversed {
        return base;
    }
    match base {
        HoiEasing::EaseIn => HoiEasing::EaseOut,
        HoiEasing::EaseOut => HoiEasing::EaseIn,
        other => other,
    }
}

fn matches_pattern(ident: &str, pattern: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        ident.starts_with(prefix)
    } else {
        ident == pattern
    }
}

fn tent_scalar(min: f64, peak: f64, max: f64, value: f64) -> f64 {
    if (value - peak).abs() < 1e-9 {
        return 1.0;
    }
    if value <= min || value >= max {
        return 0.0;
    }
    if value < peak {
        if (peak - min).abs() < 1e-9 {
            1.0
        } else {
            ((value - min) / (peak - min)).clamp(0.0, 1.0)
        }
    } else if (max - peak).abs() < 1e-9 {
        1.0
    } else {
        ((max - value) / (max - peak)).clamp(0.0, 1.0)
    }
}

fn collect_text_files(root: &Path) -> Result<Vec<ConvertedFile>, String> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?
        {
            let path = entry
                .map_err(|error| format!("{}: {error}", directory.display()))?
                .path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let text = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            files.push(ConvertedFile {
                path: relative,
                text,
            });
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use crate::font::compiler::HoiBakeOptions;
    use crate::font::project::Project;
    use crate::font::var_model::Location;

    fn minimal_lilufo_json() -> &'static str {
        r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Lilufo Test Sans",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [{"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 700}],
    "bookmarks": {
      "regular": {"at": {"wght": 400}},
      "bold": {"at": {"wght": 700}}
    }
  },
  "style": {
    "name": "Upright",
    "vertical_metrics": {
      "typo_ascender": 800,
      "typo_descender": -200,
      "typo_line_gap": 0,
      "win_ascent": 900,
      "win_descent": 250,
      "hhea_ascender": 800,
      "hhea_descender": -200,
      "hhea_line_gap": 0
    }
  },
  "glyphs": {
    "I": {
      "unicodes": ["U+0049"],
      "origin": {
        "at": "@regular",
        "width": 260,
        "contours": [
          {
            "id": "stem",
            "segments": [
              ["M", "bl", [80, 0]],
              ["L", "br", [180, 0]],
              ["L", "tr", [180, 700]],
              ["L", "tl", [80, 700]],
              ["Z"]
            ]
          }
        ]
      },
      "samples": [
        {
          "id": "bold",
          "at": "@bold",
          "width": 320,
          "contours": {
            "stem": {
              "bl": [[60, 0]],
              "br": [[260, 0]],
              "tr": [[260, 700]],
              "tl": [[60, 700]]
            }
          }
        }
      ]
    }
  }
}"#
    }

    fn multi_axis_hoi_lilufo_json() -> &'static str {
        r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Lilufo HOI Multi",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [
      {"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 900},
      {"tag": "opsz", "name": "Optical Size", "min": 14, "default": 14, "max": 144}
    ],
    "bookmarks": {
      "regular": {"at": {"wght": 400, "opsz": 14}},
      "black": {"at": {"wght": 900, "opsz": 14}},
      "regular_display": {"at": {"wght": 400, "opsz": 144}},
      "black_display": {"at": {"wght": 900, "opsz": 144}}
    }
  },
  "style": {
    "name": "Upright",
    "vertical_metrics": {
      "typo_ascender": 800,
      "typo_descender": -200,
      "typo_line_gap": 0,
      "win_ascent": 900,
      "win_descent": 250,
      "hhea_ascender": 800,
      "hhea_descender": -200,
      "hhea_line_gap": 0
    }
  },
  "glyphs": {
    "a": {
      "unicodes": ["U+0061"],
      "origin": {
        "at": "@regular",
        "width": 500,
        "contours": [
          {
            "id": "outer",
            "segments": [
              ["M", "bl", [100, 0]],
              ["L", "br", [300, 0]],
              ["L", "tr", [300, 500]],
              ["L", "tl", [100, 500]],
              ["Z"]
            ]
          }
        ]
      },
      "samples": [
        {
          "id": "black",
          "at": "@black",
          "width": 600,
          "contours": {
            "outer": {
              "bl": [[60, 0]],
              "br": [[500, 0]],
              "tr": [[500, 500]],
              "tl": [[60, 500]]
            }
          }
        },
        {
          "id": "regular_display",
          "at": "@regular_display",
          "width": 520,
          "contours": {
            "outer": {
              "bl": [[110, 0]],
              "br": [[310, 0]],
              "tr": [[310, 520]],
              "tl": [[110, 520]]
            }
          }
        },
        {
          "id": "black_display",
          "at": "@black_display",
          "width": 620,
          "contours": {
            "outer": {
              "bl": [[70, 0]],
              "br": [[510, 0]],
              "tr": [[510, 520]],
              "tl": [[70, 520]]
            }
          }
        }
      ],
      "trajectories": [
        {
          "id": "tail_curve",
          "axis": "wght",
          "span": ["@regular", "@black"],
          "frame": "chord",
          "handle_policy": "follow_node",
          "curve": {
            "kind": "cubic_bezier",
            "controls": {
              "outer.br": [[0.2, 80], [0.5, 80]]
            }
          },
          "timing": "linear"
        }
      ]
    }
  }
}"#
    }

    #[test]
    fn open_single_file_and_directory_lilufo_in_project() {
        let temp = tempfile::tempdir().expect("tempdir");
        let single = temp.path().join("Test.lilufo.json");
        std::fs::write(&single, minimal_lilufo_json()).expect("write single file");

        let project = Project::load(&single).expect("load .lilufo.json");
        assert!(project.glyph_names().any(|name| name == "I"));
        let single_sources = project.glyph_sources("I").expect("glyph sources").len();
        assert_eq!(single_sources, 2, "expected 2 authored masters");

        let dir = temp.path().join("Test.lilufo");
        let doc = lilufo::load_path(&single).expect("load single");
        lilufo::save_dir(&doc, &dir).expect("save dir");

        let dir_project = Project::load(&dir).expect("load .lilufo directory");
        assert!(dir_project.glyph_names().any(|name| name == "I"));
        assert_eq!(
            dir_project
                .glyph_sources("I")
                .expect("dir glyph sources")
                .len(),
            single_sources
        );
    }

    #[test]
    fn multi_axis_lilufo_bridges_trajectories_natively_without_baking_extra_masters() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("HoiMulti.lilufo.json");
        std::fs::write(&path, multi_axis_hoi_lilufo_json()).expect("write lilufo");

        let project = Project::load(&path).expect("load multi-axis HOI lilufo");
        // Only the 4 authored masters exist — no intermediate HOI_* UFOs.
        assert_eq!(project.glyph_sources("a").expect("sources").len(), 4);

        // Both opsz=14 and opsz=144 Weight slices received native HOI trajectory records.
        let records = project.hoi_trajectories().expect("hoi trajectories");
        assert_eq!(records.len(), 2, "expected 1 record per opsz slice");
        for record in &records {
            project
                .bind_hoi_trajectory(record)
                .expect("bridged record must bind cleanly");
        }

        // Intervals cover both Weight slices and both Optical Size slices.
        let intervals = project.hoi_intervals("a").expect("hoi intervals");
        assert_eq!(intervals.len(), 4);
        assert_eq!(intervals[0].axis_name, "Weight");

        // Preview and variable compilation succeed with the bridged HOI curves.
        let mid_loc = Location::from([("Weight".into(), 0.5), ("Optical Size".into(), 0.0)]);
        let hoi_preview = project
            .preview_hoi_trajectories("a", &mid_loc, &records)
            .expect("hoi preview");
        let linear_preview = project
            .preview_hoi_trajectories("a", &mid_loc, &[])
            .expect("linear preview");
        assert_ne!(hoi_preview, linear_preview, "bridged HOI must bend preview");

        let (_, report) = project
            .babelfont_snapshot_with_hoi(HoiBakeOptions::default())
            .expect("bake multi-axis HOI");
        assert!(report.generated_layers > 0);
        let compiled = project.compile().expect("compile multi-axis HOI font");
        assert_eq!(compiled.axis_tags, ["wght", "opsz"]);
    }
}
