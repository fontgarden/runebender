// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One numeric review of a glyph layer for agents: stems, ink spans, node
//! continuity, grid fit, mark state, and point-structure compatibility with
//! the other sources. Everything here reads; nothing changes a font.

use std::io::Cursor;

use image::ImageReader;
use kurbo::{Affine, BezPath, CubicBez, PathEl, Point, Shape as _};
use serde_json::{Value, json};

use crate::analysis::{
    curve::{self, GLevel},
    dimensions,
    measure::{self, MeasureKind},
    thickness,
};
use crate::font::LayerView;
pub use crate::font::layer_compatibility as compatibility;
use crate::font::project::Project;
use crate::font::variable::{GlyphLayerAddress, LayerId, SourceId};
use crate::outline::glyph_paths;

/// The grids reported for every contour point, coarsest first.
const GRIDS: [i64; 3] = [8, 4, 2];
const MAX_HANDLE_HEALTH_ENTRIES: usize = 32;
const COLLAPSED_HANDLE_RATIO_LIMIT: f64 = 3.5;
const SHORT_HANDLE_CHORD_MIN: f64 = 24.0;
const MIN_HANDLE_OVER_CHORD_LIMIT: f64 = 0.12;
const BUNCHED_CONTOUR_MIN_DIM: f64 = 80.0;
const BUNCHED_CHORD_LARGE: f64 = 21.0;
const BUNCHED_CHORD_SMALL: f64 = 12.0;
const MAX_UNDERLAY_BYTES: usize = 16 * 1024 * 1024;
const MAX_UNDERLAY_PIXELS: u64 = 4_194_304;
const UNDERLAY_BOUNDARY_ERROR_THRESHOLD: f64 = 12.0;
const MAX_UNDERLAY_MISMATCH_SEGMENTS: usize = 12;
const UNDERLAY_IOU_MISMATCH_THRESHOLD: u32 = 920;
const UNDERLAY_SAMPLE_TS: [f64; 5] = [0.15, 0.3, 0.5, 0.7, 0.85];

/// Review one glyph of a live project: its own numbers, plus how its point
/// structure compares with the same glyph in every other source.
///
/// `layer` selects a named layer in that source, such as a proposal layer;
/// `None` is the source's default layer.
pub fn analyze_project_glyph(
    project: &Project,
    source: SourceId,
    name: &str,
    layer: Option<&str>,
) -> Result<Value, String> {
    analyze_project_glyph_with_width(
        project,
        source,
        name,
        layer,
        thickness::WidthQuery::default(),
    )
}

/// As [`analyze_project_glyph`], with a requested width measurement and optional probe.
pub fn analyze_project_glyph_with_width(
    project: &Project,
    source: SourceId,
    name: &str,
    layer: Option<&str>,
    query: thickness::WidthQuery,
) -> Result<Value, String> {
    let selected = project
        .document_source(source)
        .ok_or("unknown source")?
        .default_layer();
    let selected = layer.map_or(selected, |layer| LayerId {
        source,
        name: layer.to_owned(),
    });
    let view = project
        .document_layer(name, &selected)
        .ok_or_else(|| match layer {
            Some(layer) => format!("no glyph named {name} on layer {layer}"),
            None => format!("no glyph named {name}"),
        })?;
    let mut result = analyze_layer(view);
    result["ok"] = json!(true);
    result["glyph"] = json!(name);
    result["source_id"] = json!(source.0);
    result["layer"] = json!(selected.name);
    let path = project.document_layer_path(&GlyphLayerAddress {
        glyph: name.to_owned(),
        layer: selected,
    });
    add_width_report(&mut result, project, source, path.as_ref().ok(), query);
    if let Ok(path) = path.as_ref()
        && let Some(fit) = analyze_underlay_fit(project, source, view, path)
    {
        result["underlay_fit"] = fit;
    }
    result["sources"] = json!(compare_with_other_sources(project, source, name, view));
    Ok(result)
}

/// Review one experiment layer against the root sources of the project.
pub fn analyze_experiment_glyph(
    project: &Project,
    experiment: &crate::font::experiments::Experiment,
    branch: &str,
    name: &str,
    layer: Option<&str>,
) -> Result<Value, String> {
    analyze_experiment_glyph_with_width(
        project,
        experiment,
        branch,
        name,
        layer,
        thickness::WidthQuery::default(),
    )
}

/// As [`analyze_experiment_glyph`], with a requested width measurement and optional probe.
pub fn analyze_experiment_glyph_with_width(
    project: &Project,
    experiment: &crate::font::experiments::Experiment,
    branch: &str,
    name: &str,
    layer: Option<&str>,
    query: thickness::WidthQuery,
) -> Result<Value, String> {
    let (selected, view) = experiment
        .selected_layer(name, layer)
        .ok_or_else(|| format!("no glyph named {name} in experiment {branch}"))?;
    let mut result = analyze_layer(view);
    result["ok"] = json!(true);
    result["glyph"] = json!(name);
    result["source_id"] = json!(experiment.root.0);
    result["branch"] = json!(branch);
    result["layer"] = json!(selected.name);
    let path = experiment.layer_path(name, &selected);
    add_width_report(
        &mut result,
        project,
        experiment.root,
        path.as_ref().ok(),
        query,
    );
    if let Ok(path) = path.as_ref()
        && let Some(fit) = analyze_underlay_fit(project, experiment.root, view, path)
    {
        result["underlay_fit"] = fit;
    }
    result["sources"] = json!(compare_with_other_sources(
        project,
        experiment.root,
        name,
        view
    ));
    Ok(result)
}

fn add_width_report(
    result: &mut Value,
    project: &Project,
    source: SourceId,
    path: Option<&BezPath>,
    query: thickness::WidthQuery,
) {
    let report = path
        .and_then(|path| query.measure(thickness::WidthScale::for_source(project, source), path))
        .map(|map| map.report_at(query.at))
        .unwrap_or(Value::Null);
    // Keep the summary at the original location for existing agent clients.
    result["thickness"] = report["stats"].clone();
    result[if query.ink {
        "ink_thickness"
    } else {
        "stroke_width"
    }] = report;
}

fn compare_with_other_sources(
    project: &Project,
    source: SourceId,
    name: &str,
    view: LayerView<'_>,
) -> Vec<Value> {
    project
        .document_sources()
        .filter(|other| other.id() != source)
        .map(|other| {
            let id = other.id();
            match project.document_layer(name, &other.default_layer()) {
                Some(layer) => {
                    let (stem, bar) = dimensions::stem_and_bar_from_layer(layer);
                    let reason = compatibility(view, layer).err();
                    json!({
                        "source_id": id.0,
                        "name": other.name(),
                        "present": true,
                        "width": layer.width(),
                        "stem": stem,
                        "bar": bar,
                        "compatible": reason.is_none(),
                        "reason": reason,
                    })
                }
                None => json!({
                    "source_id": id.0,
                    "name": other.name(),
                    "present": false,
                    "compatible": false,
                    "reason": "glyph missing in this source",
                }),
            }
        })
        .collect()
}

/// Audit one whole source: every glyph through [`analyze_layer`], reduced
/// to counts and the worst offenders, at most `limit` names per list.
///
/// Stems are compared within three groups, uppercase, lowercase and other,
/// because a face sets its capitals heavier by design. The lists are sorted
/// worst first and each entry says which glyph, so a reader can follow up
/// with `analyze_glyph`.
pub fn analyze_project_font(
    project: &Project,
    source: SourceId,
    limit: usize,
) -> Result<Value, String> {
    let selected = project.document_source(source).ok_or("unknown source")?;
    let default = selected.default_layer();
    let theme = crate::ui::theme::load_theme("dark").ok_or("missing built-in theme")?;
    let limit = limit.clamp(1, 100);

    let mut total = 0_usize;
    let mut empty = 0_usize;
    let mut marks = std::collections::BTreeMap::<String, usize>::new();
    let mut points = 0_usize;
    let mut off_8_points = 0_usize;
    let mut off_2_points = 0_usize;
    let mut off_grid = Vec::<(usize, usize, String)>::new();
    let mut width_off_8 = Vec::<String>::new();
    let mut joins = Vec::<(usize, usize, String)>::new();
    let mut glyphs_with_collapsed = 0_usize;
    let mut glyphs_with_bunched = 0_usize;
    let mut glyphs_with_self_intersections = 0_usize;
    let mut glyphs_with_magic_triangle = 0_usize;
    let mut glyphs_with_excess_quadrant_nodes = 0_usize;
    let mut glyphs_with_flat_ripple_nodes = 0_usize;
    let mut handle_issues = Vec::<(usize, usize, usize, usize, usize, usize, String)>::new();
    let mut glyphs_with_underlay = 0_usize;
    let mut underlay_mismatches = Vec::<UnderlayMismatchSummary>::new();
    let mut stems = [Vec::<(i64, String)>::new(), Vec::new(), Vec::new()];
    let others: Vec<_> = project
        .document_sources()
        .filter(|other| other.id() != source)
        .map(|other| (other.id(), other.name().to_owned(), other.default_layer()))
        .collect();
    let mut missing = vec![Vec::<String>::new(); others.len()];
    let mut incompatible = vec![Vec::<(String, String)>::new(); others.len()];

    for name in project.glyph_names() {
        let Some(layer) = project.document_layer(name, &default) else {
            continue;
        };
        total += 1;
        if let Some(label) = crate::ui::theme::mark_label_for_values(
            layer.mark_label().ok().flatten(),
            layer
                .mark_color()
                .ok()
                .flatten()
                .map(crate::font::model::glyph_metadata::MarkColor::rgb),
            &theme,
        ) {
            *marks.entry(label).or_default() += 1;
        }
        if layer.contours().next().is_none() && layer.components().next().is_none() {
            empty += 1;
            continue;
        }
        let report = layer_summary(layer, &curve::cubics_from_layer(layer));
        let count = |path: &[&str]| -> usize {
            let mut value = &report;
            for key in path {
                value = &value[*key];
            }
            usize::try_from(value.as_u64().unwrap_or_default()).unwrap_or(usize::MAX)
        };
        let glyph_points = count(&["grid", "points"]);
        let off = glyph_points.saturating_sub(count(&["grid", "on_8"]));
        let off_2 = glyph_points.saturating_sub(count(&["grid", "on_2"]));
        points += glyph_points;
        off_8_points += off;
        off_2_points += off_2;
        if off > 0 {
            off_grid.push((off, glyph_points, name.to_owned()));
        }
        if report["width_on_8"] == false {
            width_off_8.push(name.to_owned());
        }
        let (kink, g1) = (count(&["nodes", "kink"]), count(&["nodes", "g1"]));
        if kink + g1 > 0 {
            joins.push((kink, g1, name.to_owned()));
        }
        let collapsed = count(&["handle_health", "collapsed_count"]);
        let bunched = count(&["handle_health", "bunched_count"]);
        let self_intersections = count(&["handle_health", "self_intersection_count"]);
        let magic_triangle = count(&["handle_health", "magic_triangle_violation_count"]);
        let excess_quadrant = count(&["handle_health", "excess_quadrant_node_count"]);
        let flat_ripple = count(&["handle_health", "flat_ripple_node_count"]);
        if collapsed > 0 {
            glyphs_with_collapsed += 1;
        }
        if bunched > 0 {
            glyphs_with_bunched += 1;
        }
        if self_intersections > 0 {
            glyphs_with_self_intersections += 1;
        }
        if magic_triangle > 0 {
            glyphs_with_magic_triangle += 1;
        }
        if excess_quadrant > 0 {
            glyphs_with_excess_quadrant_nodes += 1;
        }
        if flat_ripple > 0 {
            glyphs_with_flat_ripple_nodes += 1;
        }
        if collapsed + bunched + self_intersections + magic_triangle + excess_quadrant + flat_ripple
            > 0
        {
            handle_issues.push((
                self_intersections,
                magic_triangle,
                collapsed,
                bunched,
                excess_quadrant,
                flat_ripple,
                name.to_owned(),
            ));
        }
        if layer.image().is_some()
            && let Ok(path) = project.document_layer_path(&GlyphLayerAddress {
                glyph: name.to_owned(),
                layer: default.clone(),
            })
            && let Some(fit) = analyze_underlay_fit(project, source, layer, &path)
        {
            glyphs_with_underlay += 1;
            let iou_permille = fit["iou_permille"].as_u64().unwrap_or(1000);
            let max_boundary_error_units = fit["max_boundary_error_units"].as_f64().unwrap_or(0.0);
            let mismatch_segments = fit["mismatch_segments"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if !mismatch_segments.is_empty()
                || iou_permille < u64::from(UNDERLAY_IOU_MISMATCH_THRESHOLD)
            {
                underlay_mismatches.push(UnderlayMismatchSummary {
                    glyph: name.to_owned(),
                    iou_permille,
                    max_boundary_error_units,
                    mismatch_segments,
                });
            }
        }
        if let Some(stem) = report["stem"].as_i64().filter(|stem| *stem > 0) {
            let group = match layer.codepoints().next() {
                Some(c) if c.is_uppercase() => 0,
                Some(c) if c.is_lowercase() => 1,
                _ => 2,
            };
            stems[group].push((stem, name.to_owned()));
        }
        for (index, (_, _, other_default)) in others.iter().enumerate() {
            match project.document_layer(name, other_default) {
                None => missing[index].push(name.to_owned()),
                Some(other) => {
                    if let Err(reason) = compatibility(layer, other) {
                        incompatible[index].push((name.to_owned(), reason));
                    }
                }
            }
        }
    }

    off_grid.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    joins.sort_by(|a, b| (b.0 + b.1).cmp(&(a.0 + a.1)).then_with(|| a.2.cmp(&b.2)));
    handle_issues.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| (b.1 + b.2 + b.3 + b.4 + b.5).cmp(&(a.1 + a.2 + a.3 + a.4 + a.5)))
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.6.cmp(&b.6))
    });
    underlay_mismatches.sort_by(|a, b| {
        b.max_boundary_error_units
            .total_cmp(&a.max_boundary_error_units)
            .then_with(|| a.iou_permille.cmp(&b.iou_permille))
            .then_with(|| a.glyph.cmp(&b.glyph))
    });
    let stem_groups: Vec<Value> = ["uppercase", "lowercase", "other"]
        .iter()
        .zip(stems.iter_mut())
        .filter(|(_, group)| !group.is_empty())
        .map(|(label, group)| {
            group.sort_by_key(|(stem, _)| *stem);
            let median = group[group.len() / 2].0;
            // The stem is the narrowest vertical ink span. A glyph with no
            // vertical stem, such as W, Z or S, reports a span many times
            // wider than its neighbours; those are listed apart so the
            // farthest list shows real weight differences.
            let ceiling = median.saturating_mul(5) / 2;
            let no_vertical_stem: Vec<_> = group
                .iter()
                .filter(|(stem, _)| *stem > ceiling)
                .map(|(_, name)| name)
                .collect();
            let mut outliers: Vec<_> = group
                .iter()
                .filter(|(stem, _)| *stem <= ceiling)
                .map(|(stem, name)| ((stem - median).abs(), *stem, name))
                .filter(|(away, _, _)| *away > 0)
                .collect();
            outliers.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(b.2)));
            json!({
                "group": label,
                "glyphs": group.len(),
                "median": median,
                "min": group.first().map(|(stem, _)| *stem),
                "max": group.last().map(|(stem, _)| *stem),
                "farthest": outliers.iter().take(limit).map(|(away, stem, name)| {
                    json!({"glyph": name, "stem": stem, "from_median": away})
                }).collect::<Vec<_>>(),
                "no_vertical_stem": no_vertical_stem.iter().take(limit).collect::<Vec<_>>(),
            })
        })
        .collect();

    Ok(json!({
        "ok": true,
        "source_id": source.0,
        "source": selected.name(),
        "layer": default.name,
        "limit": limit,
        "glyphs": {"total": total, "drawn": total - empty, "empty": empty},
        "marks": marks,
        "grid": {
            "points": points,
            "off_8": off_8_points,
            "off_2": off_2_points,
            "glyphs_off_8": off_grid.len(),
            "worst": off_grid.iter().take(limit).map(|(off, all, name)| {
                json!({"glyph": name, "off_8": off, "points": all})
            }).collect::<Vec<_>>(),
        },
        "width_off_8": {
            "count": width_off_8.len(),
            "glyphs": width_off_8.iter().take(limit).collect::<Vec<_>>(),
        },
        "joins": {
            "glyphs_with_issues": joins.len(),
            "worst": joins.iter().take(limit).map(|(kink, g1, name)| {
                json!({"glyph": name, "kink": kink, "g1": g1})
            }).collect::<Vec<_>>(),
        },
        "handle_health": {
            "glyphs_with_self_intersections": glyphs_with_self_intersections,
            "glyphs_with_magic_triangle_violations": glyphs_with_magic_triangle,
            "glyphs_with_collapsed_handles": glyphs_with_collapsed,
            "glyphs_with_bunched_nodes": glyphs_with_bunched,
            "glyphs_with_excess_quadrant_nodes": glyphs_with_excess_quadrant_nodes,
            "glyphs_with_flat_ripple_nodes": glyphs_with_flat_ripple_nodes,
            "worst": handle_issues.iter().take(limit).map(|(sx, mt, collapsed, bunched, excess, ripple, name)| {
                json!({
                    "glyph": name,
                    "self_intersections": sx,
                    "magic_triangle_violations": mt,
                    "collapsed_handles": collapsed,
                    "bunched_smooth_nodes": bunched,
                    "excess_quadrant_nodes": excess,
                    "flat_ripple_nodes": ripple,
                })
            }).collect::<Vec<_>>(),
        },
        "underlay_fit": {
            "glyphs_with_underlay": glyphs_with_underlay,
            "glyphs_with_mismatch": underlay_mismatches.len(),
            "worst": underlay_mismatches.iter().take(limit).map(|entry| {
                json!({
                    "glyph": entry.glyph,
                    "iou_permille": entry.iou_permille,
                    "max_boundary_error_units": round_1(entry.max_boundary_error_units),
                    "mismatch_segments": entry.mismatch_segments,
                })
            }).collect::<Vec<_>>(),
        },
        "stems": stem_groups,
        "sources": others.iter().enumerate().map(|(index, (id, other_name, _))| {
            json!({
                "source_id": id.0,
                "name": other_name,
                "missing": {
                    "count": missing[index].len(),
                    "glyphs": missing[index].iter().take(limit).collect::<Vec<_>>(),
                },
                "incompatible": {
                    "count": incompatible[index].len(),
                    "glyphs": incompatible[index].iter().take(limit).map(|(name, reason)| {
                        json!({"glyph": name, "reason": reason})
                    }).collect::<Vec<_>>(),
                },
            })
        }).collect::<Vec<_>>(),
    }))
}

/// How many points the layer's contours have, on and off the curve.
fn point_counts(layer: LayerView<'_>) -> Value {
    let (mut on, mut off) = (0_usize, 0_usize);
    for point in layer.contours().flat_map(|contour| contour.points()) {
        if point.point_type() == crate::font::LayerPointType::OffCurve {
            off += 1;
        } else {
            on += 1;
        }
    }
    json!({"total": on + off, "on_curve": on, "off_curve": off})
}

/// The numbers of one layer on its own.
pub fn analyze_layer(layer: LayerView<'_>) -> Value {
    let cubics = curve::cubics_from_layer(layer);
    let mut result = layer_summary(layer, &cubics);
    let profile = curve::CurvatureProfile::new(&cubics);
    let encode = |f: &curve::Feature| {
        json!({
            "kind": f.kind, "contour": f.contour, "segment": f.segment,
            "t": f.t, "at": [f.at.x, f.at.y], "kappa": f.kappa,
        })
    };
    let unresolved = profile
        .features
        .iter()
        .filter(|f| f.kappa.is_none())
        .count();
    // A whole-font audit needs only the summary. Bound the per-glyph detail
    // and put singularities and changes of bend before local extrema.
    let events = ["unresolved", "inflection", "extremum"]
        .into_iter()
        .flat_map(|kind| profile.features.iter().filter(move |f| f.kind == kind));
    let count = events.clone().count();
    result["revision"] = json!(crate::font::edit_batch::canonical_glyph_revision(layer).ok());
    result["max_curvature"] = json!(profile.peak().and_then(|f| f.kappa).unwrap_or(0.));
    result["curvature"] = json!({
        "units": "1/font_unit", "reference": profile.reference(),
        "peak": profile.peak().map(encode), "unresolved_segments": unresolved,
        "events": events.take(32).map(encode).collect::<Vec<_>>(),
        "omitted_events": count.saturating_sub(32),
    });
    result
}

fn layer_summary(layer: LayerView<'_>, cubics: &[Vec<curve::Cubic>]) -> Value {
    let (stem, bar) = dimensions::stem_and_bar_from_layer(layer);
    let filled = glyph_paths::ordinary_layer_contours_to_bezpath(layer);
    let mut spans: Vec<Value> = measure::ordinary_layer_measurements(layer)
        .iter()
        .filter(|m| matches!(m.kind, MeasureKind::Horizontal | MeasureKind::Vertical))
        .map(|m| {
            let midpoint = Point::new((m.a.x + m.b.x) / 2.0, (m.a.y + m.b.y) / 2.0);
            json!({
                "axis": if m.kind == MeasureKind::Horizontal { "horizontal" } else { "vertical" },
                "length": m.length,
                "ink": filled.contains(midpoint),
                "from": [m.a.x, m.a.y],
                "to": [m.b.x, m.b.y],
            })
        })
        .collect();
    spans.sort_by_key(|span| span["length"].as_i64().unwrap_or_default());
    spans.truncate(64);

    let nodes = curve::node_continuity(cubics);
    let count = |level: GLevel| nodes.iter().filter(|n| n.level == level).count();
    let issues: Vec<Value> = nodes
        .iter()
        .filter(|n| matches!(n.level, GLevel::Kink | GLevel::G1))
        .map(|n| {
            json!({
                "x": n.at.x,
                "y": n.at.y,
                "level": level_name(n.level),
                "curvature_jump": (n.jump * 1000.0).round() / 1000.0,
            })
        })
        .collect();

    let mut points = 0_usize;
    let mut on_grid = [0_usize; GRIDS.len()];
    let mut off_integer = 0_usize;
    for contour in layer.contours() {
        for point in contour.points() {
            points += 1;
            let p = point.position();
            let (Some(x), Some(y)) = (integer_units(p.x), integer_units(p.y)) else {
                off_integer += 1;
                continue;
            };
            for (slot, grid) in on_grid.iter_mut().zip(GRIDS) {
                if x % grid == 0 && y % grid == 0 {
                    *slot += 1;
                }
            }
        }
    }
    let mut grid = serde_json::Map::new();
    grid.insert("points".into(), json!(points));
    for (slot, g) in on_grid.iter().zip(GRIDS) {
        grid.insert(format!("on_{g}"), json!(slot));
    }
    grid.insert("off_integer".into(), json!(off_integer));

    let width = layer.width();
    let bounds = (!filled.is_empty()).then(|| {
        let b = filled.bounding_box();
        [round_1(b.x0), round_1(b.y0), round_1(b.x1), round_1(b.y1)]
    });
    let short_line_segments = filled
        .segments()
        .filter(|seg| {
            matches!(seg, kurbo::PathSeg::Line(line) if {
                let len = line.p0.distance(line.p1);
                len > 0.0 && len < 6.0
            })
        })
        .count();
    let handle_health = analyze_handle_health(cubics);
    json!({
        "width": width,
        "width_on_8": integer_units(width).is_some_and(|w| w % 8 == 0),
        "bounds": bounds,
        "stem": stem,
        "bar": bar,
        "spans": spans,
        "contours": layer.contours().count(),
        "short_line_segments": short_line_segments,
        // Counted here so a model answers "how many off-curve points" from
        // a number instead of counting a point list, which small models get wrong.
        "points": point_counts(layer),
        "components": layer.components().count(),
        "anchors": layer.anchors().count(),
        "nodes": {
            "total": nodes.len(),
            "corner": count(GLevel::Corner),
            "kink": count(GLevel::Kink),
            "g1_line": count(GLevel::G1Line),
            "g1": count(GLevel::G1),
            "g2": count(GLevel::G2),
            "g3": count(GLevel::G3),
            "issues": issues,
        },
        "handle_health": handle_health,
        "grid": grid,
        "mark": layer.mark_label().ok().flatten(),
        "mark_color": layer.mark_color().ok().flatten().map(|c| [c.red, c.green, c.blue, c.alpha]),
    })
}

struct CollapsedHandle {
    contour: usize,
    segment: usize,
    at: Point,
    handle_ratio: f64,
    min_handle_over_chord: f64,
}

struct BunchedSmoothNode {
    contour: usize,
    segment: usize,
    from: Point,
    to: Point,
    chord: f64,
}

struct SelfIntersection {
    contour: usize,
    segment_a: usize,
    segment_b: usize,
    at: Point,
    kind: &'static str,
}

struct MagicTriangleViolation {
    contour: usize,
    segment: usize,
    at: Point,
    reason: &'static str,
}

struct ExcessQuadrantNode {
    contour: usize,
    segment: usize,
    at: Point,
}

struct FlatRippleNode {
    contour: usize,
    segment: usize,
    at: Point,
    band: &'static str,
}

struct UnderlayMismatchSummary {
    glyph: String,
    iou_permille: u64,
    max_boundary_error_units: f64,
    mismatch_segments: Vec<Value>,
}

struct MismatchSegment {
    contour: usize,
    segment: usize,
    at: Point,
    error_units: f64,
}

fn record_collapsed_handle(
    collapsed: &mut Vec<CollapsedHandle>,
    contour: usize,
    segment: usize,
    at: Point,
    prefer_segment: bool,
    handle_ratio: f64,
    min_handle_over_chord: f64,
) {
    if let Some(existing) = collapsed
        .iter_mut()
        .find(|entry| entry.contour == contour && entry.at.distance(at) < 0.01)
    {
        if prefer_segment {
            existing.segment = segment;
        }
        existing.handle_ratio = existing.handle_ratio.max(handle_ratio);
        existing.min_handle_over_chord = existing.min_handle_over_chord.min(min_handle_over_chord);
        return;
    }
    collapsed.push(CollapsedHandle {
        contour,
        segment,
        at,
        handle_ratio,
        min_handle_over_chord,
    });
}

fn cross2(a: kurbo::Vec2, b: kurbo::Vec2) -> f64 {
    a.x * b.y - a.y * b.x
}

fn segment_intersection_point(a0: Point, a1: Point, b0: Point, b1: Point) -> Option<Point> {
    if a0.x.max(a1.x) < b0.x.min(b1.x) - 1e-6
        || b0.x.max(b1.x) < a0.x.min(a1.x) - 1e-6
        || a0.y.max(a1.y) < b0.y.min(b1.y) - 1e-6
        || b0.y.max(b1.y) < a0.y.min(a1.y) - 1e-6
    {
        return None;
    }
    let r = a1 - a0;
    let s = b1 - b0;
    let denom = cross2(r, s);
    let qmp = b0 - a0;
    if denom.abs() > 1e-9 {
        let t = cross2(qmp, s) / denom;
        let u = cross2(qmp, r) / denom;
        if t > 1e-4 && t < 1.0 - 1e-4 && u > 1e-4 && u < 1.0 - 1e-4 {
            return Some(a0 + r * t);
        }
        return None;
    }
    // Collinear overlap check (catches zero-width 180-degree collinear folds).
    let r_len = r.hypot();
    let s_len = s.hypot();
    if r_len < 1e-6 || s_len < 1e-6 {
        return None;
    }
    let perp = cross2(qmp, r).abs() / r_len;
    if perp > 1e-2 {
        return None;
    }
    let u_dir = r / r_len;
    let tb0 = (b0 - a0).dot(u_dir);
    let tb1 = (b1 - a0).dot(u_dir);
    let lo = tb0.min(tb1).max(0.0);
    let hi = tb0.max(tb1).min(r_len);
    if hi - lo > 0.5 {
        Some(a0 + u_dir * (0.5 * (lo + hi)))
    } else {
        None
    }
}

fn intra_cubic_loop_or_cusp(seg: &curve::Cubic) -> Option<Point> {
    if seg.straight {
        return None;
    }
    let p0 = seg.p0.to_vec2();
    let p1 = seg.p1.to_vec2();
    let p2 = seg.p2.to_vec2();
    let p3 = seg.p3.to_vec2();
    let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
    let b = 3.0 * p0 - 6.0 * p1 + 3.0 * p2;
    let c = -3.0 * p0 + 3.0 * p1;
    let ab = cross2(a, b);
    if ab.abs() <= 1e-9 {
        return None;
    }
    let ac = cross2(a, c);
    let bc = cross2(b, c);
    let s = -ac / ab;
    let p = s * s - bc / ab;
    let disc = s * s - 4.0 * p;
    if disc > 1e-9 {
        let sq = disc.sqrt();
        let t1 = 0.5 * (s - sq);
        let t2 = 0.5 * (s + sq);
        if t1 > 1e-3 && t2 < 1.0 - 1e-3 && (t2 - t1) > 1e-3 {
            return Some(seg.eval(t1));
        }
    } else if disc >= -1e-7 {
        let tc = 0.5 * s;
        if tc > 1e-3 && tc < 1.0 - 1e-3 {
            let chord = seg.p0.distance(seg.p3);
            let deriv = 3.0 * a * tc * tc + 2.0 * b * tc + c;
            if deriv.hypot() < 1e-3 * chord.max(1.0) {
                return Some(seg.eval(tc));
            }
        }
    }
    None
}

fn magic_triangle_violation(seg: &curve::Cubic) -> Option<&'static str> {
    if seg.straight {
        return None;
    }
    let chord = seg.p3 - seg.p0;
    let chord_len = chord.hypot();
    if chord_len < 2.0 {
        return None;
    }
    let u1 = seg.p1 - seg.p0;
    let u2 = seg.p2 - seg.p3;
    let l1 = u1.hypot();
    let l2 = u2.hypot();
    // 1. Crossed handles: (p0 -> p1) strictly crosses (p3 -> p2).
    let denom = cross2(u1, -u2);
    if denom.abs() > 1e-9 {
        let qmp = seg.p2 - seg.p0;
        let t = cross2(qmp, -u2) / denom;
        let u = cross2(qmp, u1) / denom;
        if t > 0.02 && t < 0.98 && u > 0.02 && u < 0.98 {
            return Some("crossed_handles");
        }
    }
    // 2. Retrograde handle pointing strongly backward against segment chord.
    if (l1 >= 2.0 && u1.dot(chord) < -0.25 * l1 * chord_len)
        || (l2 >= 2.0 && (-u2).dot(chord) < -0.25 * l2 * chord_len)
    {
        return Some("retrograde_handle");
    }
    // 3. Single-sign arc tangent-apex overshoot (Magic Triangle).
    let s1 = cross2(chord, u1);
    let s2 = cross2(chord, u2);
    if s1 * s2 > 0.0 {
        let ray_denom = cross2(u1, u2);
        if ray_denom.abs() > 1e-9 {
            let alpha = cross2(chord, u2) / ray_denom;
            let beta = cross2(chord, u1) / ray_denom;
            if alpha > 0.0
                && beta > 0.0
                && ((alpha < 0.98 && (1.0 - alpha) * l1 > 1.0)
                    || (beta < 0.98 && (1.0 - beta) * l2 > 1.0))
            {
                return Some("tangent_overshoot");
            }
        }
    }
    None
}

fn analyze_handle_health(cubics: &[Vec<curve::Cubic>]) -> Value {
    use std::collections::BTreeSet;

    let mut collapsed = Vec::<CollapsedHandle>::new();
    let mut bunched = Vec::<BunchedSmoothNode>::new();
    let mut self_intersections = Vec::<SelfIntersection>::new();
    let mut magic_violations = Vec::<MagicTriangleViolation>::new();
    let mut excess_quadrant_nodes = Vec::<ExcessQuadrantNode>::new();
    let mut flat_ripple_nodes = Vec::<FlatRippleNode>::new();

    for (contour_idx, segments) in cubics.iter().enumerate() {
        let n = segments.len();
        if n == 0 {
            continue;
        }
        let mut bbox = CubicBez::new(
            segments[0].p0,
            segments[0].p1,
            segments[0].p2,
            segments[0].p3,
        )
        .bounding_box();
        for seg in &segments[1..] {
            bbox = bbox.union(CubicBez::new(seg.p0, seg.p1, seg.p2, seg.p3).bounding_box());
        }
        let max_dim = bbox.width().max(bbox.height());
        let bunched_threshold = if max_dim >= BUNCHED_CONTOUR_MIN_DIM {
            BUNCHED_CHORD_LARGE
        } else {
            BUNCHED_CHORD_SMALL
        };

        // Subdivide each contour into a 16-samples-per-cubic polyline ring for crossing checks.
        let mut seen_pairs = BTreeSet::<(usize, usize)>::new();
        let mut ring_edges: Vec<(usize, Point, Point)> = Vec::with_capacity(n * 16);
        for (seg_idx, seg) in segments.iter().enumerate() {
            if let Some(at) = intra_cubic_loop_or_cusp(seg)
                && seen_pairs.insert((seg_idx, seg_idx))
            {
                self_intersections.push(SelfIntersection {
                    contour: contour_idx,
                    segment_a: seg_idx,
                    segment_b: seg_idx,
                    at,
                    kind: "intra_cubic_loop",
                });
            }
            if let Some(reason) = magic_triangle_violation(seg) {
                magic_violations.push(MagicTriangleViolation {
                    contour: contour_idx,
                    segment: seg_idx,
                    at: seg.eval(0.5),
                    reason,
                });
            }
            if seg.straight {
                if seg.p0.distance_squared(seg.p3) > 1e-10 {
                    ring_edges.push((seg_idx, seg.p0, seg.p3));
                }
            } else {
                let mut prev_pt = seg.p0;
                for step in 1..=16_u32 {
                    let cur_pt = seg.eval(f64::from(step) / 16.0);
                    if prev_pt.distance_squared(cur_pt) > 1e-10 {
                        ring_edges.push((seg_idx, prev_pt, cur_pt));
                        prev_pt = cur_pt;
                    }
                }
            }
        }
        let m = ring_edges.len();
        for (i, &(seg_a, a0, a1)) in ring_edges.iter().enumerate() {
            for (j, &(seg_b, b0, b1)) in ring_edges.iter().enumerate().skip(i + 1) {
                if j == i + 1 || (i == 0 && j + 1 == m) {
                    continue;
                }
                let key = (seg_a.min(seg_b), seg_a.max(seg_b));
                if seen_pairs.contains(&key) {
                    continue;
                }
                if let Some(at) = segment_intersection_point(a0, a1, b0, b1) {
                    seen_pairs.insert(key);
                    self_intersections.push(SelfIntersection {
                        contour: contour_idx,
                        segment_a: key.0,
                        segment_b: key.1,
                        at,
                        kind: if key.0 == key.1 {
                            "intra_cubic_loop"
                        } else {
                            "crossing"
                        },
                    });
                }
            }
        }

        for (seg_idx, seg) in segments.iter().enumerate() {
            let prev = &segments[(seg_idx + n - 1) % n];
            let next = &segments[(seg_idx + 1) % n];
            let joined_prev = prev.p3.distance(seg.p0) < 0.01;
            let joined_next = seg.p3.distance(next.p0) < 0.01;

            if joined_prev && seg.start_smooth && !prev.straight && !seg.straight {
                let l_in = prev.p3.distance(prev.p2);
                let l_out = seg.p1.distance(seg.p0);
                let ratio = l_in.max(l_out) / l_in.min(l_out).max(0.5);
                if ratio > COLLAPSED_HANDLE_RATIO_LIMIT {
                    let prev_chord = prev.p0.distance(prev.p3);
                    let seg_chord = seg.p0.distance(seg.p3);
                    let rel_in = if prev_chord > 1e-9 {
                        l_in / prev_chord
                    } else {
                        1.0
                    };
                    let rel_out = if seg_chord > 1e-9 {
                        l_out / seg_chord
                    } else {
                        1.0
                    };
                    if rel_in.min(rel_out) < 0.25 {
                        record_collapsed_handle(
                            &mut collapsed,
                            contour_idx,
                            seg_idx,
                            seg.p0,
                            true,
                            ratio,
                            rel_in.min(rel_out),
                        );
                    }
                }
            }

            if !seg.straight {
                let chord = seg.p0.distance(seg.p3);
                if chord >= SHORT_HANDLE_CHORD_MIN {
                    let l1 = seg.p1.distance(seg.p0);
                    let l2 = seg.p3.distance(seg.p2);
                    let rel1 = l1 / chord;
                    let rel2 = l2 / chord;
                    if rel1 < MIN_HANDLE_OVER_CHORD_LIMIT {
                        let ratio = if joined_prev && seg.start_smooth && !prev.straight {
                            let l_in = prev.p3.distance(prev.p2);
                            l_in.max(l1) / l_in.min(l1).max(0.5)
                        } else {
                            1.0
                        };
                        record_collapsed_handle(
                            &mut collapsed,
                            contour_idx,
                            seg_idx,
                            seg.p0,
                            true,
                            ratio,
                            rel1,
                        );
                    }
                    if rel2 < MIN_HANDLE_OVER_CHORD_LIMIT {
                        let ratio = if joined_next && next.start_smooth && !next.straight {
                            let l_out = next.p1.distance(next.p0);
                            l2.max(l_out) / l2.min(l_out).max(0.5)
                        } else {
                            1.0
                        };
                        record_collapsed_handle(
                            &mut collapsed,
                            contour_idx,
                            seg_idx,
                            seg.p3,
                            false,
                            ratio,
                            rel2,
                        );
                    }
                }
            }

            if n >= 2 && joined_next && seg.start_smooth && next.start_smooth {
                let chord = seg.p0.distance(seg.p3);
                if chord < bunched_threshold {
                    bunched.push(BunchedSmoothNode {
                        contour: contour_idx,
                        segment: seg_idx,
                        from: seg.p0,
                        to: seg.p3,
                        chord,
                    });
                }
            }

            // Excess quadrant node: smooth non-extremum node where both adjacent curves move
            // monotonically in the same (sign(dx), sign(dy)) quadrant without an inflection.
            if joined_prev && seg.start_smooth && !prev.straight && !seg.straight {
                let p = seg.p0;
                let c_in = p - prev.p0;
                let c_out = seg.p3 - p;
                let same_quadrant = c_in.x * c_out.x > 0.0
                    && c_in.y * c_out.y > 0.0
                    && c_in.x.abs() >= 1.0
                    && c_out.x.abs() >= 1.0
                    && c_in.y.abs() >= 1.0
                    && c_out.y.abs() >= 1.0;
                if same_quadrant {
                    let d_in = p - prev.p2;
                    let d_out = seg.p1 - p;
                    let l_in = d_in.hypot();
                    let l_out = d_out.hypot();
                    let avg = if l_in > 1e-6 && l_out > 1e-6 {
                        d_in / l_in + d_out / l_out
                    } else {
                        c_in + c_out
                    };
                    let hv_tol_tan = 8.0_f64.to_radians().tan();
                    let near_hv = avg.x.abs() <= avg.y.abs() * hv_tol_tan
                        || avg.y.abs() <= avg.x.abs() * hv_tol_tan;
                    let k_in = curve::curvature_end(prev.p0, prev.p1, prev.p2, prev.p3);
                    let k_out = curve::curvature_start(seg.p0, seg.p1, seg.p2, seg.p3);
                    let same_curvature_sign =
                        k_in * k_out > 0.0 && k_in.abs() >= 1e-5 && k_out.abs() >= 1e-5;
                    if !near_hv && same_curvature_sign {
                        excess_quadrant_nodes.push(ExcessQuadrantNode {
                            contour: contour_idx,
                            segment: seg_idx,
                            at: p,
                        });
                    }
                }
            }

            // Flat-ripple node: consecutive smooth on-curve nodes within <= 10.0 u in Y near
            // min_y / max_y (or <= 6.0 u in X near min_x / max_x) creating baseline/top/stem ripples.
            if n >= 4 && seg.start_smooth && bbox.width() >= 20.0 && bbox.height() >= 20.0 {
                let p_prev = prev.p0;
                let p = seg.p0;
                let p_next = seg.p3;
                let is_band_ripple = |val_prev: f64,
                                      val: f64,
                                      val_next: f64,
                                      h1_val: f64,
                                      h2_val: f64,
                                      in_band: fn(f64, f64, f64) -> bool,
                                      limit: f64,
                                      tol: f64|
                 -> bool {
                    if !in_band(val, limit, tol) {
                        return false;
                    }
                    let triple_in_band = joined_prev
                        && joined_next
                        && prev.start_smooth
                        && next.start_smooth
                        && in_band(val_prev, limit, tol)
                        && in_band(val_next, limit, tol);
                    let wobbly_pair = joined_next
                        && next.start_smooth
                        && !seg.straight
                        && in_band(val_next, limit, tol)
                        && (val - val_next).abs() <= tol
                        && ((val - val_next).abs() > 0.5
                            || (h1_val - val).abs() > 0.5
                            || (h2_val - val_next).abs() > 0.5);
                    triple_in_band || wobbly_pair
                };
                let near_lo = |v: f64, lo: f64, tol: f64| v <= lo + tol;
                let near_hi = |v: f64, hi: f64, tol: f64| v >= hi - tol;
                let band = if is_band_ripple(
                    p_prev.y, p.y, p_next.y, seg.p1.y, seg.p2.y, near_lo, bbox.y0, 10.0,
                ) {
                    Some("bottom")
                } else if is_band_ripple(
                    p_prev.y, p.y, p_next.y, seg.p1.y, seg.p2.y, near_hi, bbox.y1, 10.0,
                ) {
                    Some("top")
                } else if is_band_ripple(
                    p_prev.x, p.x, p_next.x, seg.p1.x, seg.p2.x, near_lo, bbox.x0, 6.0,
                ) {
                    Some("left")
                } else if is_band_ripple(
                    p_prev.x, p.x, p_next.x, seg.p1.x, seg.p2.x, near_hi, bbox.x1, 6.0,
                ) {
                    Some("right")
                } else {
                    None
                };
                if let Some(band) = band {
                    flat_ripple_nodes.push(FlatRippleNode {
                        contour: contour_idx,
                        segment: seg_idx,
                        at: p,
                        band,
                    });
                }
            }
        }
    }

    let collapsed_count = collapsed.len();
    collapsed.sort_by(|a, b| {
        b.handle_ratio
            .total_cmp(&a.handle_ratio)
            .then_with(|| a.min_handle_over_chord.total_cmp(&b.min_handle_over_chord))
            .then_with(|| a.contour.cmp(&b.contour))
            .then_with(|| a.segment.cmp(&b.segment))
    });
    collapsed.truncate(MAX_HANDLE_HEALTH_ENTRIES);

    let bunched_count = bunched.len();
    bunched.sort_by(|a, b| {
        a.chord
            .total_cmp(&b.chord)
            .then_with(|| a.contour.cmp(&b.contour))
            .then_with(|| a.segment.cmp(&b.segment))
    });
    bunched.truncate(MAX_HANDLE_HEALTH_ENTRIES);

    let self_intersection_count = self_intersections.len();
    self_intersections.truncate(MAX_HANDLE_HEALTH_ENTRIES);

    let magic_triangle_violation_count = magic_violations.len();
    magic_violations.truncate(MAX_HANDLE_HEALTH_ENTRIES);

    let excess_quadrant_node_count = excess_quadrant_nodes.len();
    excess_quadrant_nodes.truncate(MAX_HANDLE_HEALTH_ENTRIES);

    let flat_ripple_node_count = flat_ripple_nodes.len();
    flat_ripple_nodes.truncate(MAX_HANDLE_HEALTH_ENTRIES);

    json!({
        "self_intersection_count": self_intersection_count,
        "magic_triangle_violation_count": magic_triangle_violation_count,
        "collapsed_count": collapsed_count,
        "bunched_count": bunched_count,
        "excess_quadrant_node_count": excess_quadrant_node_count,
        "flat_ripple_node_count": flat_ripple_node_count,
        "self_intersections": self_intersections.iter().map(|entry| {
            json!({
                "contour": entry.contour,
                "segment_a": entry.segment_a,
                "segment_b": entry.segment_b,
                "at": [round_1(entry.at.x), round_1(entry.at.y)],
                "kind": entry.kind,
            })
        }).collect::<Vec<_>>(),
        "magic_triangle_violations": magic_violations.iter().map(|entry| {
            json!({
                "contour": entry.contour,
                "segment": entry.segment,
                "at": [round_1(entry.at.x), round_1(entry.at.y)],
                "reason": entry.reason,
            })
        }).collect::<Vec<_>>(),
        "collapsed_handles": collapsed.iter().map(|entry| {
            json!({
                "contour": entry.contour,
                "segment": entry.segment,
                "at": [entry.at.x, entry.at.y],
                "handle_ratio": round_2(entry.handle_ratio),
                "min_handle_over_chord": round_3(entry.min_handle_over_chord),
            })
        }).collect::<Vec<_>>(),
        "bunched_smooth_nodes": bunched.iter().map(|entry| {
            json!({
                "contour": entry.contour,
                "segment": entry.segment,
                "from": [entry.from.x, entry.from.y],
                "to": [entry.to.x, entry.to.y],
                "chord": round_1(entry.chord),
            })
        }).collect::<Vec<_>>(),
        "excess_quadrant_nodes": excess_quadrant_nodes.iter().map(|entry| {
            json!({
                "contour": entry.contour,
                "segment": entry.segment,
                "at": [round_1(entry.at.x), round_1(entry.at.y)],
            })
        }).collect::<Vec<_>>(),
        "flat_ripple_nodes": flat_ripple_nodes.iter().map(|entry| {
            json!({
                "contour": entry.contour,
                "segment": entry.segment,
                "at": [round_1(entry.at.x), round_1(entry.at.y)],
                "band": entry.band,
            })
        }).collect::<Vec<_>>(),
    })
}

/// Compare a glyph's contours against its placed `LayerImage` underlay.
fn analyze_underlay_fit(
    project: &Project,
    source: SourceId,
    view: LayerView<'_>,
    path: &BezPath,
) -> Option<Value> {
    let image = view.image()?;
    let xform = image.transform();
    if !xform.as_coeffs().iter().all(|value| value.is_finite())
        || xform.determinant().abs() <= 1e-12
    {
        return None;
    }
    let bytes = project.document_source_image(source, image.file_name())?;
    let (width, height, luma) = decode_underlay_luma(bytes.as_ref())?;
    let threshold = otsu_ink_threshold(&luma);

    // UFO LayerImage coordinates have origin at bottom-left with y pointing up.
    let pixel_to_font = xform * Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, f64::from(height)]);
    let font_to_pixel = pixel_to_font.inverse();
    let pixel_path = font_to_pixel * path.clone();

    let iou_permille = underlay_iou_permille(
        &luma,
        width as usize,
        height as usize,
        threshold,
        &pixel_path,
    );
    let boundary_points = extract_boundary_points_font(
        &luma,
        width as usize,
        height as usize,
        threshold,
        pixel_to_font,
    );

    let cubics = curve::cubics_from_layer(view);
    let mut max_boundary_error = 0.0_f64;
    let mut mismatches = Vec::<MismatchSegment>::new();
    if !boundary_points.is_empty() {
        for (contour_idx, segments) in cubics.iter().enumerate() {
            for (seg_idx, seg) in segments.iter().enumerate() {
                let mut worst_err = 0.0_f64;
                let mut worst_pt = seg.eval(0.5);
                for t in UNDERLAY_SAMPLE_TS {
                    let pt = seg.eval(t);
                    let err = nearest_point_distance(&boundary_points, pt);
                    if err > worst_err {
                        worst_err = err;
                        worst_pt = pt;
                    }
                }
                max_boundary_error = max_boundary_error.max(worst_err);
                if worst_err > UNDERLAY_BOUNDARY_ERROR_THRESHOLD {
                    mismatches.push(MismatchSegment {
                        contour: contour_idx,
                        segment: seg_idx,
                        at: worst_pt,
                        error_units: worst_err,
                    });
                }
            }
        }
    }
    mismatches.sort_by(|a, b| {
        b.error_units
            .total_cmp(&a.error_units)
            .then_with(|| a.contour.cmp(&b.contour))
            .then_with(|| a.segment.cmp(&b.segment))
    });
    mismatches.truncate(MAX_UNDERLAY_MISMATCH_SEGMENTS);

    Some(json!({
        "image": image.file_name().to_string_lossy(),
        "dimensions": [width, height],
        "threshold": threshold,
        "iou_permille": iou_permille,
        "max_boundary_error_units": round_1(max_boundary_error),
        "mismatch_segments": mismatches.iter().map(|entry| {
            json!({
                "contour": entry.contour,
                "segment": entry.segment,
                "at": [round_1(entry.at.x), round_1(entry.at.y)],
                "error_units": entry.error_units.round() as u32,
            })
        }).collect::<Vec<_>>(),
    }))
}

fn decode_underlay_luma(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.len() > MAX_UNDERLAY_BYTES {
        return None;
    }
    let (w, h) = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_UNDERLAY_PIXELS {
        return None;
    }
    let rgba = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_UNDERLAY_PIXELS {
        return None;
    }
    let mut luma = Vec::with_capacity((w as usize).saturating_mul(h as usize));
    for pixel in rgba.pixels() {
        let [r, g, b, a] = pixel.0;
        let gray =
            (77_u32 * u32::from(r) + 150_u32 * u32::from(g) + 29_u32 * u32::from(b) + 128) >> 8;
        let alpha = u32::from(a);
        let composited = (gray * alpha + 255 * (255 - alpha) + 127) / 255;
        luma.push(composited as u8);
    }
    Some((w, h, luma))
}

fn otsu_ink_threshold(luma: &[u8]) -> u8 {
    if luma.is_empty() {
        return 128;
    }
    let mut hist = [0_u64; 256];
    for &value in luma {
        hist[usize::from(value)] += 1;
    }
    let total = luma.len() as u64;
    let total_sum: u64 = hist
        .iter()
        .enumerate()
        .map(|(value, &count)| (value as u64) * count)
        .sum();
    let mut w_bg = 0_u64;
    let mut sum_bg = 0_u64;
    let mut max_between = -1.0_f64;
    let mut best_start = 127_usize;
    let mut best_end = 127_usize;

    for (t, &count) in hist.iter().enumerate().take(255) {
        w_bg += count;
        if w_bg == 0 {
            continue;
        }
        let w_fg = total - w_bg;
        if w_fg == 0 {
            break;
        }
        sum_bg += (t as u64) * count;
        let mean_bg = sum_bg as f64 / w_bg as f64;
        let mean_fg = (total_sum - sum_bg) as f64 / w_fg as f64;
        let diff = mean_bg - mean_fg;
        let between = (w_bg as f64) * (w_fg as f64) * diff * diff;
        if between > max_between * (1.0 + 1e-12) {
            max_between = between;
            best_start = t;
            best_end = t;
        } else if max_between > 0.0 && between >= max_between * (1.0 - 1e-12) {
            best_end = t;
        }
    }

    if max_between <= 0.0 {
        return 128;
    }
    let midpoint = (best_start + best_end) / 2 + 1;
    (midpoint as u8).clamp(92, 164)
}

fn sample_luma_bilinear(luma: &[u8], w: usize, h: usize, u: f64, v: f64) -> f64 {
    let fx = (u - 0.5).clamp(0.0, (w - 1) as f64);
    let fy = (v - 0.5).clamp(0.0, (h - 1) as f64);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f64;
    let ty = fy - y0 as f64;

    let v00 = f64::from(luma[y0 * w + x0]);
    let v10 = f64::from(luma[y0 * w + x1]);
    let v01 = f64::from(luma[y1 * w + x0]);
    let v11 = f64::from(luma[y1 * w + x1]);
    let top = v00 + (v10 - v00) * tx;
    let bottom = v01 + (v11 - v01) * tx;
    top + (bottom - top) * ty
}

fn underlay_iou_permille(
    luma: &[u8],
    w: usize,
    h: usize,
    threshold: u8,
    pixel_path: &BezPath,
) -> u32 {
    let sub: usize = if w.max(h) <= 256 { 2 } else { 1 };
    let grid_w = w * sub;
    let grid_h = h * sub;
    let scaled = Affine::scale(sub as f64) * pixel_path.clone();

    let mut edges = Vec::<(Point, Point)>::new();
    let mut start = Point::ZERO;
    let mut current = Point::ZERO;
    kurbo::flatten(scaled.elements().iter().copied(), 0.25, |el| match el {
        PathEl::MoveTo(point) => {
            start = point;
            current = point;
        }
        PathEl::LineTo(point) => {
            edges.push((current, point));
            current = point;
        }
        PathEl::ClosePath => {
            if current != start {
                edges.push((current, start));
                current = start;
            }
        }
        PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
    });

    let mut row_xs = vec![Vec::<f64>::new(); grid_h];
    for &(a, b) in &edges {
        if (a.y - b.y).abs() < 1e-12 {
            continue;
        }
        let (p0, p1) = if a.y < b.y { (a, b) } else { (b, a) };
        if p1.y <= 0.5 || p0.y >= grid_h as f64 {
            continue;
        }
        let inv_dy = 1.0 / (p1.y - p0.y);
        let grid_h_f = grid_h as f64;
        let gy_start = (p0.y - 0.5).ceil().clamp(0.0, grid_h_f) as usize;
        let gy_end = (p1.y - 0.5).ceil().clamp(0.0, grid_h_f) as usize;
        for (gy, xs) in row_xs.iter_mut().enumerate().take(gy_end).skip(gy_start) {
            let y = gy as f64 + 0.5;
            if p0.y <= y && y < p1.y {
                xs.push(p0.x + (y - p0.y) * (p1.x - p0.x) * inv_dy);
            }
        }
    }

    let mut intersection = 0_u64;
    let mut union = 0_u64;
    let mut row_mask = vec![false; grid_w];
    let grid_w_f = grid_w as f64;
    let threshold_f = f64::from(threshold);

    for (gy, xs) in row_xs.iter_mut().enumerate() {
        xs.sort_by(f64::total_cmp);
        row_mask.fill(false);
        for &[x0, x1] in xs.as_chunks::<2>().0 {
            if x1 <= x0 {
                continue;
            }
            if x0 < 0.0 {
                let overflow = (-x0).min(x1 - x0);
                union += overflow.round().max(0.0) as u64;
            }
            if x1 > grid_w_f {
                let overflow = (x1 - grid_w_f).min(x1 - x0);
                union += overflow.round().max(0.0) as u64;
            }
            let gx_start = (x0 - 0.5).ceil().clamp(0.0, grid_w_f) as usize;
            let gx_end = (x1 - 0.5).ceil().clamp(0.0, grid_w_f) as usize;
            for (gx, slot) in row_mask.iter_mut().enumerate().take(gx_end).skip(gx_start) {
                let cx = gx as f64 + 0.5;
                if cx >= x0 && cx < x1 {
                    *slot = true;
                }
            }
        }

        if sub == 1 {
            let row = &luma[gy * w..(gy + 1) * w];
            for (gx, &path_ink) in row_mask.iter().enumerate() {
                let img_ink = row[gx] < threshold;
                if img_ink && path_ink {
                    intersection += 1;
                    union += 1;
                } else if img_ink || path_ink {
                    union += 1;
                }
            }
        } else {
            let v = (gy as f64 + 0.5) / sub as f64;
            for (gx, &path_ink) in row_mask.iter().enumerate() {
                let u = (gx as f64 + 0.5) / sub as f64;
                let img_ink = sample_luma_bilinear(luma, w, h, u, v) < threshold_f;
                if img_ink && path_ink {
                    intersection += 1;
                    union += 1;
                } else if img_ink || path_ink {
                    union += 1;
                }
            }
        }
    }

    if union == 0 {
        return 1000;
    }
    ((intersection * 1000 + union / 2) / union).min(1000) as u32
}

fn extract_boundary_points_font(
    luma: &[u8],
    w: usize,
    h: usize,
    threshold: u8,
    pixel_to_font: Affine,
) -> Vec<Point> {
    let mut points = Vec::new();
    let threshold_f = f64::from(threshold);

    for y in 0..h {
        let row = &luma[y * w..(y + 1) * w];
        let cy = y as f64 + 0.5;
        for x in 0..w.saturating_sub(1) {
            let v0 = row[x];
            let v1 = row[x + 1];
            if (v0 < threshold) != (v1 < threshold) {
                let frac = ((threshold_f - f64::from(v0)) / (f64::from(v1) - f64::from(v0)))
                    .clamp(0.0, 1.0);
                points.push(pixel_to_font * Point::new(x as f64 + 0.5 + frac, cy));
            }
        }
        if row[0] < threshold {
            points.push(pixel_to_font * Point::new(0.0, cy));
        }
        if row[w - 1] < threshold {
            points.push(pixel_to_font * Point::new(w as f64, cy));
        }
    }

    for y in 0..h.saturating_sub(1) {
        let row0 = &luma[y * w..(y + 1) * w];
        let row1 = &luma[(y + 1) * w..(y + 2) * w];
        let y0 = y as f64 + 0.5;
        for x in 0..w {
            let v0 = row0[x];
            let v1 = row1[x];
            if (v0 < threshold) != (v1 < threshold) {
                let frac = ((threshold_f - f64::from(v0)) / (f64::from(v1) - f64::from(v0)))
                    .clamp(0.0, 1.0);
                points.push(pixel_to_font * Point::new(x as f64 + 0.5, y0 + frac));
            }
        }
    }
    for x in 0..w {
        let cx = x as f64 + 0.5;
        if luma[x] < threshold {
            points.push(pixel_to_font * Point::new(cx, 0.0));
        }
        if luma[(h - 1) * w + x] < threshold {
            points.push(pixel_to_font * Point::new(cx, h as f64));
        }
    }

    points.sort_by(|a, b| a.x.total_cmp(&b.x));
    points
}

fn nearest_point_distance(sorted_by_x: &[Point], query: Point) -> f64 {
    if sorted_by_x.is_empty() {
        return 0.0;
    }
    let idx = sorted_by_x.partition_point(|point| point.x < query.x);
    let mut best_d2 = f64::INFINITY;
    for point in &sorted_by_x[idx..] {
        let dx = point.x - query.x;
        if dx * dx >= best_d2 {
            break;
        }
        best_d2 = best_d2.min(point.distance_squared(query));
    }
    for point in sorted_by_x[..idx].iter().rev() {
        let dx = query.x - point.x;
        if dx * dx >= best_d2 {
            break;
        }
        best_d2 = best_d2.min(point.distance_squared(query));
    }
    best_d2.sqrt()
}

fn round_1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn round_2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn round_3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// A coordinate as whole font units, or `None` when it carries a fraction or
/// lies outside the range a glyph can use.
fn integer_units(value: f64) -> Option<i64> {
    const LIMIT: f64 = 1_000_000.0;
    (value.fract() == 0.0 && value.abs() <= LIMIT).then(|| {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "checked above: whole and within one million units, so the cast is exact"
        )]
        let units = value as i64;
        units
    })
}

fn level_name(level: GLevel) -> &'static str {
    match level {
        GLevel::Corner => "corner",
        GLevel::Kink => "kink",
        GLevel::G1Line => "g1_line",
        GLevel::G1 => "g1",
        GLevel::G2 => "g2",
        GLevel::G3 => "g3",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::fonts;

    #[test]
    fn fixture_h_reports_stems_and_compares_both_masters() {
        let project = Project::load(&fonts::designspace()).expect("the designspace loads");
        let ids: Vec<_> = project.document_sources().map(|s| s.id()).collect();
        let report = analyze_project_glyph(&project, ids[0], "H", None).unwrap();
        assert_eq!(report["ok"], true);
        assert!(report["stem"].as_i64().unwrap() > 0, "{report}");
        assert!(report["bar"].as_i64().unwrap() > 0, "{report}");
        assert!(report["grid"]["points"].as_u64().unwrap() >= 12);
        let sources = report["sources"].as_array().unwrap();
        assert_eq!(sources.len(), ids.len() - 1);
        assert_eq!(sources[0]["present"], true);
        assert_eq!(sources[0]["compatible"], true, "{}", sources[0]);
        assert!(report["nodes"]["total"].as_u64().unwrap() >= 12);
        let points = &report["points"];
        assert_eq!(
            points["total"].as_u64().unwrap(),
            points["on_curve"].as_u64().unwrap() + points["off_curve"].as_u64().unwrap(),
            "{points}"
        );
        assert!(
            points["on_curve"].as_u64().unwrap() >= 12,
            "H has at least 12 corners"
        );
        assert!(
            report["bounds"].is_array(),
            "H reports ink bounds: {report}"
        );
        assert_eq!(report["short_line_segments"].as_u64(), Some(0));
        let thick = &report["thickness"];
        let widths = &report["stroke_width"];
        assert_eq!(widths["mode"], "stroke_width");
        assert_eq!(&widths["stats"], thick);
        assert_eq!(
            widths["reference"],
            thickness::WidthScale::for_source(&project, ids[0]).reference
        );
        for direction in ["horizontal", "vertical"] {
            assert!(
                widths["sections"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|s| s["stroke_direction"] == direction)
            );
        }
        assert!(
            thick["median"].as_f64().unwrap_or(0.0) > 0.0,
            "H reports 2D stroke thickness stats: {report}"
        );
    }

    #[cfg(feature = "integration-fonts")]
    #[test]
    fn virtua_font_audit_counts_every_glyph_and_names_the_worst() {
        let project = Project::load(&fonts::virtua_designspace()).expect("the designspace loads");
        let id = project.document_sources().next().unwrap().id();
        let started = std::time::Instant::now();
        let audit = analyze_project_font(&project, id, 5).unwrap();
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
        assert_eq!(audit["ok"], true);
        let total = audit["glyphs"]["total"].as_u64().unwrap();
        assert_eq!(total, project.glyph_names().count() as u64);
        assert_eq!(
            audit["glyphs"]["drawn"].as_u64().unwrap() + audit["glyphs"]["empty"].as_u64().unwrap(),
            total
        );
        assert!(audit["grid"]["points"].as_u64().unwrap() > 1000);
        assert!(audit["grid"]["worst"].as_array().unwrap().len() <= 5);
        let stems = audit["stems"].as_array().unwrap();
        let upper = stems.iter().find(|g| g["group"] == "uppercase").unwrap();
        assert!(upper["median"].as_i64().unwrap() > 0, "{upper}");
        assert!(upper["farthest"].as_array().unwrap().len() <= 5);
        let farthest = upper["farthest"].as_array().unwrap();
        assert!(
            farthest.iter().all(|f| f["stem"].as_i64().unwrap() < 300),
            "{upper}"
        );
        assert!(
            upper["no_vertical_stem"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g == "W"),
            "{upper}"
        );
        let sources = audit["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 1);
        assert!(
            sources[0]["incompatible"]["glyphs"]
                .as_array()
                .unwrap()
                .len()
                <= 5
        );
        assert!(analyze_project_font(&project, SourceId(99), 5).is_err());
    }

    #[test]
    fn missing_glyphs_and_layers_are_errors_not_panics() {
        let project = Project::load(&fonts::designspace()).expect("the designspace loads");
        let id = project.document_sources().next().unwrap().id();
        assert!(analyze_project_glyph(&project, id, "nothere", None).is_err());
        assert!(analyze_project_glyph(&project, id, "H", Some("no.such.layer")).is_err());
        assert!(analyze_project_glyph(&project, SourceId(99), "H", None).is_err());
    }

    #[test]
    fn compatibility_names_the_first_difference() {
        let project = Project::load(&fonts::designspace()).expect("the designspace loads");
        let id = project.document_sources().next().unwrap().id();
        let default = project.document_source(id).unwrap().default_layer();
        let h = project.document_layer("H", &default).unwrap();
        let o = project.document_layer("O", &default).unwrap();
        assert_eq!(compatibility(h, h), Ok(()));
        let reason = compatibility(h, o).unwrap_err();
        assert!(
            reason.contains("shapes") || reason.contains("points") || reason.contains("point"),
            "{reason}"
        );
    }

    fn cubic_contour(
        segments: &[(Point, Point, Point)],
    ) -> crate::font::generated::GeneratedContour {
        use crate::font::LayerPointType;
        use crate::font::generated::{GeneratedContour, GeneratedPoint};

        let mut points = Vec::with_capacity(segments.len() * 3);
        for &(c1, c2, end) in segments {
            points.push(GeneratedPoint {
                position: c1,
                point_type: LayerPointType::OffCurve,
                smooth: false,
            });
            points.push(GeneratedPoint {
                position: c2,
                point_type: LayerPointType::OffCurve,
                smooth: false,
            });
            points.push(GeneratedPoint {
                position: end,
                point_type: LayerPointType::Curve,
                smooth: true,
            });
        }
        GeneratedContour { points }
    }

    #[test]
    fn handle_health_flags_collapsed_55_to_1_handle_and_bunched_waist_nodes() {
        let mut project = Project::load(&fonts::designspace()).expect("the designspace loads");
        let source = project.document_sources().next().unwrap().id();
        let default = project.document_source(source).unwrap().default_layer();

        // Closed smooth contour with 0.0-degree collinear tangents at every node:
        // - Left cheek at (74, 590) joins an incoming 110 u handle from (74, 700)
        //   to an outgoing 2 u handle to (74, 588) (55:1 ratio, disguised corner).
        // - Right waist has two smooth nodes (458, 430) -> (458, 446) only 16 u apart.
        let contour = cubic_contour(&[
            (
                Point::new(130.0, 700.0),
                Point::new(74.0, 700.0),
                Point::new(74.0, 590.0),
            ),
            (
                Point::new(74.0, 588.0),
                Point::new(130.0, 0.0),
                Point::new(260.0, 0.0),
            ),
            (
                Point::new(390.0, 0.0),
                Point::new(458.0, 300.0),
                Point::new(458.0, 430.0),
            ),
            (
                Point::new(458.0, 435.0),
                Point::new(458.0, 441.0),
                Point::new(458.0, 446.0),
            ),
            (
                Point::new(458.0, 576.0),
                Point::new(390.0, 700.0),
                Point::new(260.0, 700.0),
            ),
        ]);
        project
            .edit_document_layer("O", &default, |draft| {
                draft.replace_generated_contours(&[contour])?;
                Ok(())
            })
            .expect("replace contours");

        let view = project
            .document_layer("O", &default)
            .expect("edited glyph layer");
        let report = analyze_layer(view);

        assert_eq!(
            report["nodes"]["kink"].as_u64(),
            Some(0),
            "collinear smooth handles must report zero G1 kinks: {report}"
        );
        let health = &report["handle_health"];
        assert!(
            health["collapsed_count"].as_u64().unwrap_or(0) >= 1,
            "collapsed 55:1 handle must be counted: {health}"
        );
        let collapsed = health["collapsed_handles"]
            .as_array()
            .expect("collapsed_handles array");
        let cheek = collapsed
            .iter()
            .find(|entry| entry["at"] == json!([74.0, 590.0]))
            .unwrap_or_else(|| panic!("expected collapsed handle at [74, 590], got {collapsed:?}"));
        assert_eq!(
            cheek["handle_ratio"].as_f64(),
            Some(55.0),
            "expected 110/2 = 55.0 handle ratio: {cheek}"
        );
        assert!(
            cheek["min_handle_over_chord"].as_f64().unwrap_or(1.0) < 0.01,
            "expected collapsed outgoing handle relative to chord < 0.01: {cheek}"
        );

        assert_eq!(
            health["bunched_count"].as_u64(),
            Some(1),
            "expected exactly one bunched waist segment: {health}"
        );
        let bunched = health["bunched_smooth_nodes"]
            .as_array()
            .expect("bunched_smooth_nodes array");
        assert_eq!(bunched.len(), 1, "expected 1 bunched entry: {bunched:?}");
        assert_eq!(bunched[0]["from"], json!([458.0, 430.0]));
        assert_eq!(bunched[0]["to"], json!([458.0, 446.0]));
        assert_eq!(bunched[0]["chord"].as_f64(), Some(16.0));
    }

    #[test]
    fn underlay_fit_detects_chord_cutting_across_placed_layer_image() {
        let mut project = Project::load(&fonts::designspace()).expect("the designspace loads");
        let source = project.document_sources().next().unwrap().id();
        let default = project.document_source(source).unwrap().default_layer();

        // Render a 120x160 grayscale PNG containing a dark ellipse centered at pixel (60, 80)
        // with radii rx=40, ry=60. Placed at 5 font units per pixel, that maps to font-space
        // center (300, 400) with radii rx=200 (x=100..500), ry=300 (y=100..700).
        let mut img = image::GrayImage::from_pixel(120, 160, image::Luma([255_u8]));
        for y in 0..160_u32 {
            let dy = (f64::from(y) + 0.5 - 80.0) / 60.0;
            for x in 0..120_u32 {
                let dx = (f64::from(x) + 0.5 - 60.0) / 40.0;
                if dx * dx + dy * dy <= 1.0 {
                    img.put_pixel(x, y, image::Luma([0_u8]));
                }
            }
        }
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .expect("encode underlay png");

        let file_name = std::path::PathBuf::from("oval-underlay.png");
        project
            .install_document_source_image(source, file_name.clone(), png_bytes)
            .expect("install underlay image");
        let xform = Affine::new([5.0, 0.0, 0.0, 5.0, 0.0, 0.0]);
        let layer_image =
            crate::font::LayerImage::new(file_name, None, xform).expect("valid LayerImage");

        let kappa = 0.552_284_749_8_f64;
        let kx = 200.0 * kappa;
        let ky = 300.0 * kappa;
        let faithful = cubic_contour(&[
            (
                Point::new(300.0 - kx, 700.0),
                Point::new(100.0, 400.0 + ky),
                Point::new(100.0, 400.0),
            ),
            (
                Point::new(100.0, 400.0 - ky),
                Point::new(300.0 - kx, 100.0),
                Point::new(300.0, 100.0),
            ),
            (
                Point::new(300.0 + kx, 100.0),
                Point::new(500.0, 400.0 - ky),
                Point::new(500.0, 400.0),
            ),
            (
                Point::new(500.0, 400.0 + ky),
                Point::new(300.0 + kx, 700.0),
                Point::new(300.0, 700.0),
            ),
        ]);
        project
            .edit_document_layer("O", &default, |draft| {
                draft.replace_generated_contours(&[faithful])?;
                draft.set_image(Some(layer_image.clone()));
                Ok(())
            })
            .expect("install faithful contour and underlay");

        let faithful_report =
            analyze_project_glyph(&project, source, "O", None).expect("analyze faithful glyph");
        let faithful_fit = &faithful_report["underlay_fit"];
        assert!(
            faithful_fit["iou_permille"].as_u64().unwrap_or(0) >= 940,
            "faithful ellipse contour must fit its underlay cleanly: {faithful_fit}"
        );
        assert!(
            faithful_fit["mismatch_segments"]
                .as_array()
                .expect("mismatch_segments array")
                .is_empty(),
            "faithful ellipse must report no mismatching segments: {faithful_fit}"
        );
        let faithful_audit = analyze_project_font(&project, source, 10).expect("audit font");
        assert_eq!(
            faithful_audit["underlay_fit"]["glyphs_with_underlay"].as_u64(),
            Some(1),
            "audit should count the single underlay glyph: {}",
            faithful_audit["underlay_fit"]
        );
        assert_eq!(
            faithful_audit["underlay_fit"]["glyphs_with_mismatch"].as_u64(),
            Some(0),
            "faithful underlay glyph must not be flagged as mismatched: {}",
            faithful_audit["underlay_fit"]
        );

        // Collapse the top-left quadrant handles down to 2 u so the cubic slices > 35 u
        // inside the dark underlay ink while remaining smooth.
        let collapsed = cubic_contour(&[
            (
                Point::new(298.0, 700.0),
                Point::new(100.0, 402.0),
                Point::new(100.0, 400.0),
            ),
            (
                Point::new(100.0, 400.0 - ky),
                Point::new(300.0 - kx, 100.0),
                Point::new(300.0, 100.0),
            ),
            (
                Point::new(300.0 + kx, 100.0),
                Point::new(500.0, 400.0 - ky),
                Point::new(500.0, 400.0),
            ),
            (
                Point::new(500.0, 400.0 + ky),
                Point::new(300.0 + kx, 700.0),
                Point::new(300.0, 700.0),
            ),
        ]);
        project
            .edit_document_layer("O", &default, |draft| {
                draft.replace_generated_contours(&[collapsed])?;
                Ok(())
            })
            .expect("install collapsed contour");

        let bad_report =
            analyze_project_glyph(&project, source, "O", None).expect("analyze bad glyph");
        let bad_fit = &bad_report["underlay_fit"];
        assert!(
            bad_fit["max_boundary_error_units"].as_f64().unwrap_or(0.0) >= 20.0,
            "collapsed chord cutting across ink must report >= 20 u boundary error: {bad_fit}"
        );
        assert!(
            !bad_fit["mismatch_segments"]
                .as_array()
                .expect("mismatch_segments array")
                .is_empty(),
            "collapsed chord must report non-empty mismatch_segments: {bad_fit}"
        );
        assert!(
            bad_report["handle_health"]["collapsed_count"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "collapsed chord handles must also be flagged in handle_health: {bad_report}"
        );

        let bad_audit = analyze_project_font(&project, source, 10).expect("audit bad font");
        let audit_fit = &bad_audit["underlay_fit"];
        assert_eq!(audit_fit["glyphs_with_underlay"].as_u64(), Some(1));
        assert_eq!(audit_fit["glyphs_with_mismatch"].as_u64(), Some(1));
        let worst = audit_fit["worst"]
            .as_array()
            .expect("underlay_fit worst array");
        assert_eq!(worst.len(), 1, "expected 1 mismatched glyph: {worst:?}");
        assert_eq!(worst[0]["glyph"], "O");
        assert!(
            worst[0]["max_boundary_error_units"].as_f64().unwrap_or(0.0) >= 20.0,
            "font audit worst entry must report >= 20 u boundary error: {}",
            worst[0]
        );
        assert!(
            !worst[0]["mismatch_segments"]
                .as_array()
                .expect("font audit mismatch_segments array")
                .is_empty(),
            "font audit worst entry must report non-empty mismatch_segments: {}",
            worst[0]
        );
        assert!(
            bad_audit["handle_health"]["glyphs_with_collapsed_handles"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "font audit must aggregate collapsed handles: {}",
            bad_audit["handle_health"]
        );
    }

    #[test]
    fn handle_health_flags_twisted_b_ear_loop_and_magic_triangle_overshoot() {
        let mut project = Project::load(&fonts::designspace()).expect("the designspace loads");
        let source = project.document_sources().next().unwrap().id();
        let default = project.document_source(source).unwrap().default_layer();

        // Reproduce `B`'s old twisted self-overlapping ear loop with 0.0-degree collinear smooth
        // handles: p0(64,696) -> p1(220,558) -> p2(220,618) -> p3(218,258) -> p4(600,258) -> p5(600,720).
        // `p1 -> p2` shoots straight down `(220, 518)` against an upward chord `+60`, looping back
        // across `seg[0]`.
        let twisted_b = cubic_contour(&[
            (
                Point::new(64.0, 624.0),
                Point::new(220.0, 598.0),
                Point::new(220.0, 558.0),
            ),
            (
                Point::new(220.0, 518.0),
                Point::new(220.0, 658.0),
                Point::new(220.0, 618.0),
            ),
            (
                Point::new(220.0, 480.0),
                Point::new(218.0, 380.0),
                Point::new(218.0, 258.0),
            ),
            (
                Point::new(218.0, 180.0),
                Point::new(500.0, 180.0),
                Point::new(600.0, 258.0),
            ),
            (
                Point::new(680.0, 330.0),
                Point::new(680.0, 650.0),
                Point::new(600.0, 720.0),
            ),
            (
                Point::new(450.0, 760.0),
                Point::new(64.0, 760.0),
                Point::new(64.0, 696.0),
            ),
        ]);
        project
            .edit_document_layer("B", &default, |draft| {
                draft.replace_generated_contours(&[twisted_b])?;
                Ok(())
            })
            .expect("install twisted B");

        let report = analyze_project_glyph(&project, source, "B", None).expect("analyze twisted B");
        let health = &report["handle_health"];
        assert!(
            health["self_intersection_count"].as_u64().unwrap_or(0) >= 1,
            "twisted B ear loop must report self_intersection_count >= 1: {health}"
        );
        assert!(
            !health["self_intersections"]
                .as_array()
                .expect("self_intersections array")
                .is_empty(),
            "twisted B must list self_intersections: {health}"
        );
        assert!(
            health["magic_triangle_violation_count"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "twisted B retrograde handle must trigger magic_triangle_violation_count >= 1: {health}"
        );

        let font_audit = analyze_project_font(&project, source, 10).expect("audit font");
        assert!(
            font_audit["handle_health"]["glyphs_with_self_intersections"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "font audit must aggregate self-intersections: {}",
            font_audit["handle_health"]
        );

        // Clean convex oval reports zero self-intersections and zero Magic Triangle violations.
        let kappa = 0.552_284_749_8_f64;
        let clean = cubic_contour(&[
            (
                Point::new(300.0 - 200.0 * kappa, 700.0),
                Point::new(100.0, 400.0 + 300.0 * kappa),
                Point::new(100.0, 400.0),
            ),
            (
                Point::new(100.0, 400.0 - 300.0 * kappa),
                Point::new(300.0 - 200.0 * kappa, 100.0),
                Point::new(300.0, 100.0),
            ),
            (
                Point::new(300.0 + 200.0 * kappa, 100.0),
                Point::new(500.0, 400.0 - 300.0 * kappa),
                Point::new(500.0, 400.0),
            ),
            (
                Point::new(500.0, 400.0 + 300.0 * kappa),
                Point::new(300.0 + 200.0 * kappa, 700.0),
                Point::new(300.0, 700.0),
            ),
        ]);
        project
            .edit_document_layer("B", &default, |draft| {
                draft.replace_generated_contours(&[clean])?;
                Ok(())
            })
            .expect("install clean contour");

        let clean_report =
            analyze_project_glyph(&project, source, "B", None).expect("analyze clean contour");
        assert_eq!(
            clean_report["handle_health"]["self_intersection_count"].as_u64(),
            Some(0)
        );
        assert_eq!(
            clean_report["handle_health"]["magic_triangle_violation_count"].as_u64(),
            Some(0)
        );
        assert_eq!(
            clean_report["handle_health"]["excess_quadrant_node_count"].as_u64(),
            Some(0)
        );
        assert_eq!(
            clean_report["handle_health"]["flat_ripple_node_count"].as_u64(),
            Some(0)
        );
    }

    #[test]
    fn handle_health_flags_excess_quadrant_nodes_and_clean_oval_reports_zero() {
        use kurbo::ParamCurve as _;

        let mut project = Project::load(&fonts::designspace()).expect("the designspace loads");
        let source = project.document_sources().next().unwrap().id();
        let default = project.document_source(source).unwrap().default_layer();

        let kappa = 0.552_284_749_8_f64;
        let rx = 200.0;
        let ry = 300.0;
        let kx = rx * kappa;
        let ky = ry * kappa;
        let cx = 300.0;
        let cy = 400.0;

        // Clean 4-extremum oval must report 0 excess quadrant nodes and 0 flat ripple nodes.
        let clean_oval = cubic_contour(&[
            (
                Point::new(cx - kx, cy + ry),
                Point::new(cx - rx, cy + ky),
                Point::new(cx - rx, cy),
            ),
            (
                Point::new(cx - rx, cy - ky),
                Point::new(cx - kx, cy - ry),
                Point::new(cx, cy - ry),
            ),
            (
                Point::new(cx + kx, cy - ry),
                Point::new(cx + rx, cy - ky),
                Point::new(cx + rx, cy),
            ),
            (
                Point::new(cx + rx, cy + ky),
                Point::new(cx + kx, cy + ry),
                Point::new(cx, cy + ry),
            ),
        ]);
        project
            .edit_document_layer("O", &default, |draft| {
                draft.replace_generated_contours(&[clean_oval])?;
                Ok(())
            })
            .expect("install clean oval");
        let clean_report =
            analyze_project_glyph(&project, source, "O", None).expect("analyze clean oval");
        assert_eq!(
            clean_report["handle_health"]["excess_quadrant_node_count"].as_u64(),
            Some(0),
            "{clean_report}"
        );
        assert_eq!(
            clean_report["handle_health"]["flat_ripple_node_count"].as_u64(),
            Some(0),
            "{clean_report}"
        );

        // Lumpy 3-node quarter-oval (NW quadrant split into 3 monotonic cubics).
        let nw = CubicBez::new(
            Point::new(cx, cy + ry),
            Point::new(cx - kx, cy + ry),
            Point::new(cx - rx, cy + ky),
            Point::new(cx - rx, cy),
        );
        let q1 = nw.subsegment(0.0..0.33);
        let q2 = nw.subsegment(0.33..0.67);
        let q3 = nw.subsegment(0.67..1.0);
        let lumpy_oval = cubic_contour(&[
            (q1.p1, q1.p2, q1.p3),
            (q2.p1, q2.p2, q2.p3),
            (q3.p1, q3.p2, q3.p3),
            (
                Point::new(cx - rx, cy - ky),
                Point::new(cx - kx, cy - ry),
                Point::new(cx, cy - ry),
            ),
            (
                Point::new(cx + kx, cy - ry),
                Point::new(cx + rx, cy - ky),
                Point::new(cx + rx, cy),
            ),
            (
                Point::new(cx + rx, cy + ky),
                Point::new(cx + kx, cy + ry),
                Point::new(cx, cy + ry),
            ),
        ]);
        project
            .edit_document_layer("O", &default, |draft| {
                draft.replace_generated_contours(&[lumpy_oval])?;
                Ok(())
            })
            .expect("install lumpy oval");
        let lumpy_report =
            analyze_project_glyph(&project, source, "O", None).expect("analyze lumpy oval");
        assert!(
            lumpy_report["handle_health"]["excess_quadrant_node_count"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "lumpy 3-node quarter-oval must report excess_quadrant_node_count >= 1: {}",
            lumpy_report["handle_health"]
        );
        let font_audit = analyze_project_font(&project, source, 10).expect("audit font");
        assert!(
            font_audit["handle_health"]["glyphs_with_excess_quadrant_nodes"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "font audit must aggregate glyphs_with_excess_quadrant_nodes: {}",
            font_audit["handle_health"]
        );
    }
}
