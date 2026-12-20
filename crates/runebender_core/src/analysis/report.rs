// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One numeric review of a glyph layer for agents: stems, ink spans, node
//! continuity, grid fit, mark state, and point-structure compatibility with
//! the other sources. Everything here reads; nothing changes a font.

use kurbo::Shape as _;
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
    path: Option<&kurbo::BezPath>,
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
            let midpoint = kurbo::Point::new((m.a.x + m.b.x) / 2.0, (m.a.y + m.b.y) / 2.0);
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
        let round_1 = |v: f64| (v * 10.0).round() / 10.0;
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
        "grid": grid,
        "mark": layer.mark_label().ok().flatten(),
        "mark_color": layer.mark_color().ok().flatten().map(|c| [c.red, c.green, c.blue, c.alpha]),
    })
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
}
