// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Regression tests for the canonical project model.

#![cfg(test)]

use super::*;
use crate::analysis::measure::joining_band;
use crate::testing::fonts;

#[test]
fn designspace_loads_with_masters() {
    let project = Project::load(&fonts::designspace()).expect("designspace loads");
    assert_eq!(project.document_sources().count(), 2, "regular + bold");
    assert!(project.master_names.iter().any(|n| n.contains("Bold")));
    // Active master is the default location (Regular).
    assert!(!project.master_names[project.active].contains("Bold"));
    // Named instances come along, normalized: the extremes sit on
    // the axis ends.
    assert_eq!(project.instances.len(), 4, "four named instances");
    let bold = project
        .instances
        .iter()
        .find(|(name, _)| name.as_ref() == "Bold")
        .expect("a Bold instance");
    let weight = bold.1.values().next().copied().unwrap_or(0.0);
    assert!((weight - 1.0).abs() < 1e-6, "Bold sits at the axis max");
}

#[test]
fn designspace_roundtrip_and_instance_edit() {
    // The saved document must equal the loaded one: instance
    // editing rewrites the whole file, so nothing may be lost.
    let path = fonts::designspace();
    let doc = norad::designspace::DesignSpaceDocument::load(&path).expect("designspace loads");
    let tmp = std::env::temp_dir().join("rb-ds-roundtrip.designspace");
    doc.save(&tmp).expect("designspace saves");
    let doc2 =
        norad::designspace::DesignSpaceDocument::load(&tmp).expect("saved designspace loads");
    assert_eq!(doc, doc2, "designspace round-trips losslessly");
    std::fs::remove_file(&tmp).ok();

    // Upsert against the project: renaming at an existing
    // location, adding at a fresh one, deleting.
    let mut project = Project::load(&path).expect("designspace loads");
    let before = project.instances.len();
    let instance = project.document_designspace().unwrap().instances()[0].id();
    assert!(project.remove_instance(instance).unwrap());
    assert_eq!(project.instances.len(), before - 1);
    assert!(
        project
            .undo_sources(crate::font::history::HistoryDirection::Undo)
            .unwrap()
    );
    assert_eq!(project.instances.len(), before);
    assert!(
        project
            .undo_sources(crate::font::history::HistoryDirection::Redo)
            .unwrap()
    );
    assert_eq!(project.instances.len(), before - 1);
}

#[test]
fn brace_layer_refines_interpolation() {
    let mut project = Project::load(&fonts::designspace()).expect("loads");
    // Freeze n's Regular outline into a {500} brace layer, then
    // nudge its first point +40: at wght 500 the interpolation
    // must hit the brace exactly, not the linear blend.
    let name = "n";
    let loc_500 = {
        let axis = &project.axes[0];
        let mut l = Location::new();
        l.insert(
            axis.name.clone(),
            crate::font::var_model::normalize_value(500.0, axis.min, axis.default, axis.max),
        );
        l
    };
    let source = project.source_id(0).unwrap();
    let default = project.document_source(source).unwrap().default_layer();
    let layer = project.add_glyph_layer(name, &default, "{500}").unwrap();
    let point = project
        .document_layer(name, &layer)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap();
    let position = point.position();
    let orig = position.x;
    let point = point.id();
    project
        .edit_document_layer(name, &layer, |draft| {
            draft.set_point_position(point, kurbo::Point::new(orig + 40.0, position.y))?;
            Ok(())
        })
        .unwrap();
    project.add_sparse_source(&layer, &loc_500).unwrap();
    project.location = loc_500.clone();
    let refined = project
        .encode_current_interpolated_ufo(name)
        .expect("interpolates");
    assert!(
        (refined.contours[0].points[0].x - (orig + 40.0)).abs() < 0.6,
        "brace layer pins the outline at its location: {} vs {}",
        refined.contours[0].points[0].x,
        orig + 40.0,
    );
    assert!(
        project
            .undo_sources(crate::font::history::HistoryDirection::Undo)
            .unwrap()
    );
    let linear = project
        .try_encode_interpolated_ufo_at(name, &loc_500)
        .unwrap_or_else(|error| panic!("interpolates without the sparse source: {error}"));
    assert!((linear.contours[0].points[0].x - (orig + 40.0)).abs() > 1.0);
    assert!(
        project
            .undo_sources(crate::font::history::HistoryDirection::Redo)
            .unwrap()
    );
    let restored = project
        .try_encode_interpolated_ufo_at(name, &loc_500)
        .unwrap_or_else(|error| panic!("interpolates with the restored sparse source: {error}"));
    assert!((restored.contours[0].points[0].x - (orig + 40.0)).abs() < 0.6);
}

#[test]
fn reinterpolate_rebuilds_a_master_from_the_others() {
    let mut project = Project::load(&fonts::designspace()).expect("loads");
    // Two masters: rebuilding the active one from "the others"
    // must reproduce the other master exactly.
    assert_eq!(project.document_sources().count(), 2);
    project.active = 0;
    let expected_source = project.source_id(1).expect("second source identity");
    let expected_layer = project
        .document_source(expected_source)
        .expect("second source")
        .default_layer();
    let expected = project
        .document_layer("H", &expected_layer)
        .expect("bold has H");
    let expected_width = expected.width();
    let expected_contours = expected
        .contours()
        .map(|contour| {
            contour
                .points()
                .map(|point| point.position())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let source = project.source_id(0).expect("first source identity");
    let address = GlyphLayerAddress {
        glyph: "H".into(),
        layer: project.document_source(source).unwrap().default_layer(),
    };
    let before = project
        .capture_document_layer(&address)
        .expect("target layer snapshot");
    let outcome = project
        .reinterpolate_document_layer("H", source)
        .expect("canonical re-interpolation commits");
    assert!(matches!(outcome, DocumentEditOutcome::Changed { .. }));
    let installed = project
        .document_layer("H", &address.layer)
        .expect("installed canonical layer");
    assert_eq!(installed.width(), expected_width);
    let installed_contours = installed
        .contours()
        .map(|contour| {
            contour
                .points()
                .map(|point| point.position())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(installed_contours.len(), expected_contours.len());
    for (installed, expected) in installed_contours.iter().zip(&expected_contours) {
        for (installed, expected) in installed.iter().zip(expected) {
            assert!((installed.x - expected.x).abs() < 1e-6);
            assert!((installed.y - expected.y).abs() < 1e-6);
        }
    }
    assert_eq!(
        project
            .document_layer_history_depth(&address, super::super::history::HistoryDirection::Undo,),
        1
    );
    assert!(matches!(
        project
            .replay_document_layer_history(&address, super::super::history::HistoryDirection::Undo,)
            .expect("canonical re-interpolation undoes"),
        DocumentHistoryReplayOutcome::Changed { .. }
    ));
    assert_eq!(project.capture_document_layer(&address), Some(before));
    // A glyph missing everywhere else reports, not panics.
    assert!(
        project
            .reinterpolate_document_layer("no.such.glyph", source)
            .is_err()
    );
}

#[test]
fn joining_bands_measure_the_connecting_stroke() {
    use norad::{Contour, ContourPoint, PointType};
    let stroke = Contour::new(
        [(0.0, 40.0), (200.0, 40.0), (200.0, 120.0), (0.0, 120.0)]
            .iter()
            .map(|&(x, y)| ContourPoint::new(x, y, PointType::Line, false, None, None))
            .collect(),
        None,
    );
    let mut glyph = norad::Glyph::new("joined");
    glyph.contours = vec![stroke];
    let path = crate::testing::ufo_oracle::contour_to_bezpath(&glyph.contours[0]);
    assert_eq!(joining_band(&path, 200.0, true, 2.0), Some((40.0, 120.0)));
    assert_eq!(joining_band(&path, 200.0, false, 2.0), Some((40.0, 120.0)));
    // Pull the ink off the edge: no band.
    for p in glyph.contours[0].points.iter_mut() {
        p.x += 10.0;
    }
    let moved = crate::testing::ufo_oracle::contour_to_bezpath(&glyph.contours[0]);
    assert_eq!(joining_band(&moved, 200.0, true, 2.0), None);
}

#[cfg(feature = "integration-fonts")]
#[test]
fn virtua_medial_beh_joins_both_edges() {
    // Real Arabic composites must resolve before measuring their joining bands.
    let project = Project::load(&fonts::virtua_designspace()).expect("loads");
    let source = project.source_id(project.active).unwrap();
    let glyph = project
        .document_source_glyph_entry(source, "beh-ar.medi")
        .unwrap()
        .expect("Virtua contains medial beh");
    assert!(
        joining_band(glyph.outline(), glyph.advance(), true, 2.0).is_some(),
        "medial joins left"
    );
    assert!(
        joining_band(glyph.outline(), glyph.advance(), false, 2.0).is_some(),
        "medial joins right"
    );
}

#[test]
fn metrics_keys_sync_roundtrip() {
    // n's LSB copied onto h in both masters through the lib key.
    let mut project = Project::load(&fonts::designspace()).expect("loads");
    let layers = project
        .document_sources()
        .map(|source| source.default_layer())
        .collect::<Vec<_>>();
    for layer in &layers {
        project
            .edit_document_layer("h", layer, |draft| {
                draft.set_metrics_key(true, Some("=n+10".into()))?;
                Ok(())
            })
            .unwrap();
    }
    // Emulate command_sync_metrics' inner pass directly.
    for layer in layers {
        let n = GlyphLayerAddress {
            glyph: "n".into(),
            layer: layer.clone(),
        };
        let h = GlyphLayerAddress {
            glyph: "h".into(),
            layer: layer.clone(),
        };
        let target = project.document_layer_path(&n).unwrap().bounding_box().x0 + 10.0;
        let delta = (target - project.document_layer_path(&h).unwrap().bounding_box().x0).round();
        project
            .edit_document_layer("h", &layer, |draft| {
                draft.shift_points_and_anchors_x(delta)?;
                Ok(())
            })
            .unwrap();
        let lsb = project.document_layer_path(&h).unwrap().bounding_box().x0;
        assert!(
            (lsb - target).abs() < 1.0,
            "h LSB follows n+10: {lsb} vs {target}"
        );
        let back = project
            .document_layer("h", &layer)
            .unwrap()
            .metrics_key(true)
            .unwrap();
        assert_eq!(back, Some("=n+10"));
    }
}

#[test]
fn trajectories_sample_the_axis_and_bend_with_braces() {
    let mut project = Project::load(&fonts::designspace()).expect("loads");
    let name = "n";
    let tracks = project
        .trajectory_samples(name, 10)
        .expect("samples with plain masters");
    let source = project.source_id(0).unwrap();
    let layer = project.document_source(source).unwrap().default_layer();
    let first_point = project
        .document_layer(name, &layer)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap()
        .position();
    // The t=0 end of every track is the Regular master exactly.
    assert!(
        (tracks[0][0].x - first_point.x).abs() < 1e-6
            && (tracks[0][0].y - first_point.y).abs() < 1e-6
    );
    // Straight interpolation: the midpoint sample is the average
    // of the ends.
    let mid_linear = tracks[0][5].x;
    let expected = (tracks[0][0].x + tracks[0][10].x) / 2.0;
    assert!((mid_linear - expected).abs() < 1.0, "linear before braces");
    // A brace at wght 550 (the axis midpoint) pushing the point
    // +60 bends the track's middle away from the straight line.
    let axis = project.axes[0].clone();
    let mut loc = Location::new();
    loc.insert(
        axis.name.clone(),
        crate::font::var_model::normalize_value(550.0, axis.min, axis.default, axis.max),
    );
    let source = project.source_id(0).unwrap();
    let default = project.document_source(source).unwrap().default_layer();
    let layer = project.add_glyph_layer(name, &default, "{550}").unwrap();
    let point = project
        .document_layer(name, &layer)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap();
    let position = point.position();
    let point = point.id();
    project
        .edit_document_layer(name, &layer, |draft| {
            draft.set_point_position(point, kurbo::Point::new(position.x + 60.0, position.y))?;
            Ok(())
        })
        .unwrap();
    project.add_sparse_source(&layer, &loc).unwrap();
    let bent = project.trajectory_samples(name, 10).expect("still samples");
    assert!(
        (bent[0][5].x - mid_linear).abs() > 20.0,
        "brace bends the middle: {} vs {}",
        bent[0][5].x,
        mid_linear
    );
}

#[test]
fn rule_substitute_switches_past_the_condition() {
    let mut project = Project::load(&fonts::designspace()).expect("loads");
    let axis = project.axes[0].clone();
    let mut doc = project
        .document_designspace()
        .expect("designspace kept canonically")
        .to_norad()
        .unwrap();
    doc.rules.rules.push(norad::designspace::Rule {
        name: Some("a bold".into()),
        condition_sets: vec![norad::designspace::ConditionSet {
            conditions: vec![norad::designspace::Condition {
                name: axis.name.clone(),
                minimum: Some(500.0),
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "designspace axis values are written as f32"
                )]
                maximum: Some(axis.max as f32),
            }],
        }],
        substitutions: vec![norad::designspace::Substitution {
            name: norad::Name::new("a").unwrap(),
            with: norad::Name::new("a.bold").unwrap(),
        }],
    });
    let identities = project
        .document_sources()
        .map(|source| (source.id(), source.default_layer()))
        .collect::<Vec<_>>();
    let canonical =
        crate::font::model::designspace::CanonicalDesignspace::from_norad_with_source_identities(
            &doc, identities,
        )
        .unwrap();
    project.variable.install_designspace(canonical);
    let at = |project: &mut Project, design: f64| {
        let axis = &project.axes[0];
        let normalized =
            crate::font::var_model::normalize_value(design, axis.min, axis.default, axis.max);
        let name = axis.name.clone();
        project.location.insert(name, normalized);
    };
    at(&mut project, 450.0);
    assert_eq!(project.rule_substitute("a"), None, "below the switch");
    at(&mut project, 600.0);
    assert_eq!(
        project.rule_substitute("a").as_deref(),
        Some("a.bold"),
        "past the switch"
    );
    assert_eq!(project.rule_substitute("b"), None, "other glyphs untouched");
}

#[test]
fn measures_reference_stems() {
    use crate::analysis::measure::{self, MeasureKind};
    use crate::outline::path::hyper_model::Contour as WContour;
    // Measured straight from the test font's H, the same path the
    // Dimensions section walks.
    let project = Project::load(&fonts::designspace()).expect("loads");
    let source = project.source_id(project.active).unwrap();
    let layer = project.document_source(source).unwrap().default_layer();
    let glyph = project.encode_ufo_layer("H", &layer).expect("has H");
    let paths: Vec<crate::outline::path::Path> = glyph
        .contours
        .iter()
        .map(|contour| crate::outline::path::Path::from_contour(&WContour::from_norad(contour)))
        .collect();
    let stems: Vec<i64> = measure::glyph_measurements(&paths)
        .into_iter()
        .filter(|m| m.kind == MeasureKind::Horizontal)
        .map(|m| m.length)
        .collect();
    assert!(!stems.is_empty(), "H yields horizontal spans");
    let narrowest = stems.iter().min().copied().unwrap();
    assert!(
        (10..400).contains(&narrowest),
        "stem in a plausible range: {narrowest}"
    );
}

#[test]
fn interpolation_at_midpoint() {
    let mut project = Project::load(&fonts::designspace()).expect("designspace");
    assert!(project.model.is_some(), "two masters, model expected");
    // Move every axis to its normalized midpoint toward max.
    let axis_names: Vec<String> = project.axes.iter().map(|a| a.name.clone()).collect();
    for name in &axis_names {
        project.location.insert(name.clone(), 0.5);
    }
    let (path, advance) = project
        .interpolated_glyph("n")
        .expect("compatible masters interpolate");
    assert!(!path.elements().is_empty());
    // The interpolated advance sits between the two masters'.
    let width = |index| {
        let source = project.source_id(index).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        project.document_layer("n", &layer).unwrap().width()
    };
    let a0 = width(0);
    let a1 = width(1);
    let (lo, hi) = (a0.min(a1), a0.max(a1));
    assert!(
        advance >= lo - 1e-6 && advance <= hi + 1e-6,
        "advance {advance} outside [{lo}, {hi}]"
    );
    // Default location yields no ghost.
    for name in &axis_names {
        project.location.insert(name.clone(), 0.0);
    }
    assert!(project.interpolated_glyph("n").is_none());
}

#[test]
fn compat_map_flags_structure_changes() {
    let mut project = Project::load(&fonts::designspace()).expect("designspace");
    // Demo masters are interpolation-compatible for letters.
    assert_eq!(project.compat.get("n"), Some(&true));
    // Break compatibility in one master and recheck.
    let layer = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let rect = Rect::new(0.0, 0.0, 50.0, 50.0);
    project
        .edit_document_layer("n", &layer, |draft| {
            draft.add_shape_contour(rect, false)?;
            Ok(())
        })
        .unwrap();
    project.recheck_compat("n");
    assert_eq!(project.compat.get("n"), Some(&false));
}
