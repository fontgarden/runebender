// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Complete the Babelfont IR source with UFO classes, instance names and Designspace substitutions.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc;

use super::metadata::{FONT_INFO_OVERRIDES_KEY, FontInfoOverrides};
use crate::font::model::contour_strokes::{ContourStroke, DefaultStrokeSpec};
use crate::font::model::corner_components::{
    CornerAlignment, CornerComponent, CornerComponentKind,
};
use crate::outline::effects::{StrokeCap, StrokeJoin, StrokeStyle, expand_and_merge_strokes};
use babelfont::convertors::fontir::{BabelfontIrSource, CompilationOptions};
use fontdrasil::{coords::NormalizedLocation, orchestration::Work, types::GlyphName};
use fontir::{
    error::Error,
    ir::VariableFeature,
    orchestration::{Context, Flags, IrWork, WorkId},
    source::Source,
};
use kurbo::{Affine, BezPath, PathEl, Point, Vec2};
use write_fonts::{
    tables::{gdef::GlyphClassDef, os2::SelectionFlags},
    types::NameId,
};

pub(super) fn global_metrics_at(
    font: &babelfont::Font,
    location: &crate::font::var_model::Location,
) -> Result<
    (
        std::sync::Arc<fontir::ir::GlobalMetrics>,
        NormalizedLocation,
    ),
    String,
> {
    let vertical_metrics = super::vertical::SourceMetrics::capture(font);
    let source = BabelfontIrSource::new(font.clone(), CompilationOptions::default());
    let context = Context::new_root(source.compilation_flags());
    for work in [
        source.create_static_metadata_work(),
        source
            .create_global_metric_work()
            .map(|work| vertical_metrics.global_work(work)),
    ] {
        let work = work.map_err(|error| error.to_string())?;
        let local = context.copy_for_work(work.read_access(), work.write_access());
        work.exec(&local).map_err(|error| error.to_string())?;
    }
    let context = context.read_only();
    let position = context
        .static_metadata
        .get()
        .all_source_axes
        .iter()
        .map(|axis| {
            let value = location.get(&axis.name).copied().unwrap_or_default();
            (axis.tag, fontdrasil::coords::NormalizedCoord::new(value))
        })
        .collect();
    Ok((context.global_metrics.get(), position))
}

/// Compiler-only metadata that travels with serialized worker snapshots.
pub(super) const VARIATIONS_KEY: &str = "com.runebender.compiler.featureVariations";
pub(super) const STATIC_RULES_KEY: &str = "com.runebender.compiler.staticRules";
pub(super) const INSTANCE_STYLE_KEY: &str = "com.runebender.compiler.instanceStyle";
pub(super) const CORNER_COMPONENTS_KEY: &str = "com.runebender.compiler.cornerComponents";
pub(super) const CONTOUR_STROKES_KEY: &str = "com.runebender.compiler.contourStrokes";

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
enum CompilerStrokeCap {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
enum CompilerStrokeJoin {
    Round,
    Miter,
    Bevel,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct CompilerContourStroke {
    contour_index: usize,
    width: f64,
    height: f64,
    angle: f64,
    position: f64,
    start_cap: CompilerStrokeCap,
    end_cap: CompilerStrokeCap,
    join: CompilerStrokeJoin,
    miter_limit: f64,
    remove_overlap: bool,
}

impl CompilerContourStroke {
    fn from_resolved(contour_index: usize, style: StrokeStyle) -> Self {
        let map_cap = |cap| match cap {
            StrokeCap::Butt => CompilerStrokeCap::Butt,
            StrokeCap::Round => CompilerStrokeCap::Round,
            StrokeCap::Square => CompilerStrokeCap::Square,
        };
        Self {
            contour_index,
            width: style.width,
            height: style.height,
            angle: style.angle,
            position: style.position,
            start_cap: map_cap(style.start_cap),
            end_cap: map_cap(style.end_cap),
            join: match style.join {
                StrokeJoin::Round => CompilerStrokeJoin::Round,
                StrokeJoin::Miter => CompilerStrokeJoin::Miter,
                StrokeJoin::Bevel => CompilerStrokeJoin::Bevel,
            },
            miter_limit: style.miter_limit,
            remove_overlap: style.remove_overlap,
        }
    }

    fn to_stroke_style(&self) -> StrokeStyle {
        let map_cap = |cap| match cap {
            CompilerStrokeCap::Butt => StrokeCap::Butt,
            CompilerStrokeCap::Round => StrokeCap::Round,
            CompilerStrokeCap::Square => StrokeCap::Square,
        };
        StrokeStyle {
            width: self.width,
            height: self.height,
            angle: self.angle,
            position: self.position,
            start_cap: map_cap(self.start_cap),
            end_cap: map_cap(self.end_cap),
            join: match self.join {
                CompilerStrokeJoin::Round => StrokeJoin::Round,
                CompilerStrokeJoin::Miter => StrokeJoin::Miter,
                CompilerStrokeJoin::Bevel => StrokeJoin::Bevel,
            },
            miter_limit: self.miter_limit,
            remove_overlap: self.remove_overlap,
            round_coords: true,
            tolerance: 0.25,
        }
    }
}

type ContourStrokeMap = BTreeMap<String, BTreeMap<String, Vec<CompilerContourStroke>>>;

/// Attach resolved per-layer live contour strokes to a compiler snapshot.
pub(super) fn attach_contour_strokes(
    font: &mut babelfont::Font,
    attachments: &BTreeMap<String, BTreeMap<String, Vec<ContourStroke>>>,
    default_stroke: Option<&DefaultStrokeSpec>,
) -> Result<(), String> {
    if attachments.is_empty() {
        return Ok(());
    }
    let mut encoded: ContourStrokeMap = BTreeMap::new();
    for (glyph, layers) in attachments {
        let mut layer_map = BTreeMap::new();
        for (layer_key, items) in layers {
            let resolved: Vec<CompilerContourStroke> = items
                .iter()
                .filter_map(|item| {
                    item.resolve(default_stroke).map(|style| {
                        CompilerContourStroke::from_resolved(item.contour_index, style)
                    })
                })
                .collect();
            if !resolved.is_empty() {
                layer_map.insert(layer_key.clone(), resolved);
            }
        }
        if !layer_map.is_empty() {
            encoded.insert(glyph.clone(), layer_map);
        }
    }
    if encoded.is_empty() {
        return Ok(());
    }
    font.format_specific.insert(
        CONTOUR_STROKES_KEY.into(),
        serde_json::to_value(encoded).map_err(|error| error.to_string())?,
    );
    Ok(())
}

/// Interpolate resolved per-contour live strokes at a normalized target location.
fn interpolate_compiler_strokes(
    samples: &[(crate::font::var_model::Location, Vec<CompilerContourStroke>)],
    target: &crate::font::var_model::Location,
) -> Result<Vec<CompilerContourStroke>, String> {
    let Some((_, default_items)) = samples
        .iter()
        .find(|(loc, _)| loc.values().all(|value| value.abs() < 1e-9))
        .or_else(|| samples.first())
    else {
        return Ok(Vec::new());
    };
    if samples.len() <= 1 {
        return Ok(default_items.clone());
    }

    let mut out = Vec::with_capacity(default_items.len());
    for base in default_items {
        let mut locs = Vec::new();
        let mut vals = Vec::new();
        for (loc, items) in samples {
            if let Some(item) = items
                .iter()
                .find(|candidate| candidate.contour_index == base.contour_index)
            {
                locs.push(loc.clone());
                vals.push(vec![
                    item.width,
                    item.height,
                    item.angle,
                    item.position,
                    item.miter_limit,
                ]);
            }
        }
        if locs.len() <= 1 {
            out.push(base.clone());
            continue;
        }
        let interpolated =
            crate::font::var_model::VariationModel::new(&locs)?.interpolate(&vals, target)?;
        out.push(CompilerContourStroke {
            contour_index: base.contour_index,
            width: interpolated[0].max(0.01),
            height: interpolated[1].max(0.01),
            angle: interpolated[2],
            position: interpolated[3].clamp(-1.0, 1.0),
            start_cap: base.start_cap,
            end_cap: base.end_cap,
            join: base.join,
            miter_limit: interpolated[4].max(1.0),
            remove_overlap: base.remove_overlap,
        });
    }
    Ok(out)
}

/// Interpolate a glyph's resolved live contour strokes at `target` for static instance export.
pub(super) fn interpolate_static_glyph_strokes(
    sources: &[(crate::font::var_model::Location, Vec<ContourStroke>)],
    default_stroke: Option<&DefaultStrokeSpec>,
    target: &crate::font::var_model::Location,
) -> Result<Vec<ContourStroke>, String> {
    let samples: Vec<(crate::font::var_model::Location, Vec<CompilerContourStroke>)> = sources
        .iter()
        .filter_map(|(loc, items)| {
            let resolved: Vec<CompilerContourStroke> = items
                .iter()
                .filter_map(|item| {
                    item.resolve(default_stroke).map(|style| {
                        CompilerContourStroke::from_resolved(item.contour_index, style)
                    })
                })
                .collect();
            (!resolved.is_empty()).then_some((loc.clone(), resolved))
        })
        .collect();
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    let interpolated = interpolate_compiler_strokes(&samples, target)?;
    Ok(interpolated
        .into_iter()
        .map(|item| {
            let style = item.to_stroke_style();
            ContourStroke {
                contour_index: item.contour_index,
                inherit: false,
                width: Some(style.width),
                height: Some(style.height),
                angle: Some(style.angle),
                position: Some(style.position),
                start_cap: Some(style.start_cap),
                end_cap: Some(style.end_cap),
                join: Some(style.join),
                miter_limit: Some(style.miter_limit),
                remove_overlap: Some(style.remove_overlap),
            }
        })
        .collect())
}

fn babelfont_axis_user_to_design(axis: &babelfont::Axis, user: f64) -> f64 {
    let Some(map) = axis.map.as_ref().filter(|pairs| !pairs.is_empty()) else {
        return user;
    };
    if user <= map[0].0.to_f64() {
        return map[0].1.to_f64();
    }
    for window in map.windows(2) {
        let (u0, d0) = (window[0].0.to_f64(), window[0].1.to_f64());
        let (u1, d1) = (window[1].0.to_f64(), window[1].1.to_f64());
        if user <= u1 {
            if (u1 - u0).abs() <= 1e-12 {
                return d1;
            }
            return d0 + (user - u0) / (u1 - u0) * (d1 - d0);
        }
    }
    map.last().map_or(user, |(_, design)| design.to_f64())
}

fn babelfont_design_to_normalized(
    axes: &[babelfont::Axis],
    design: &fontdrasil::coords::DesignLocation,
) -> crate::font::var_model::Location {
    let mut loc = crate::font::var_model::Location::new();
    for axis in axes {
        let Some(name) = axis
            .name
            .get_default()
            .filter(|name| !name.is_empty())
            .cloned()
            .or_else(|| Some(axis.tag.to_string()))
        else {
            continue;
        };
        let min_u = axis.min.map_or(0.0, |v| v.to_f64());
        let def_u = axis.default.map_or(min_u, |v| v.to_f64());
        let max_u = axis.max.map_or(def_u, |v| v.to_f64());
        let min_d = babelfont_axis_user_to_design(axis, min_u);
        let def_d = babelfont_axis_user_to_design(axis, def_u);
        let max_d = babelfont_axis_user_to_design(axis, max_u);
        let coord = design.get(axis.tag).map_or(def_d, |v| v.to_f64());
        let normalized = crate::font::var_model::normalize_value(coord, min_d, def_d, max_d);
        loc.insert(name, normalized);
    }
    loc
}

/// Expand live contour strokes on every layer into closed TrueType/CFF-compatible outlines.
pub(super) fn expand_live_strokes(font: &mut babelfont::Font) -> Result<(), String> {
    let Some(raw) = font.format_specific.remove(CONTOUR_STROKES_KEY) else {
        return Ok(());
    };
    let attachments: ContourStrokeMap =
        serde_json::from_value(raw).map_err(|error| error.to_string())?;
    if attachments.is_empty() {
        return Ok(());
    }
    let default_master_id = font.default_master().map(|master| master.id.clone());
    let master_locations: HashMap<String, fontdrasil::coords::DesignLocation> = font
        .masters
        .iter()
        .map(|master| (master.id.clone(), master.location.clone()))
        .collect();
    let axes = font.axes.clone();
    for glyph in &mut font.glyphs.0 {
        let Some(layer_map) = attachments.get(glyph.name.as_str()) else {
            continue;
        };
        let default_items = default_master_id.as_deref().and_then(|master_id| {
            glyph
                .layers
                .iter()
                .find(|layer| {
                    !layer.is_background
                        && matches!(
                            &layer.master,
                            babelfont::LayerType::DefaultForMaster(id) if id == master_id
                        )
                })
                .and_then(|layer| layer.id.as_deref())
                .and_then(|id| layer_map.get(id))
                .cloned()
        });
        let authored_stroke_samples: Vec<(
            crate::font::var_model::Location,
            Vec<CompilerContourStroke>,
        )> = glyph
            .layers
            .iter()
            .filter(|layer| {
                !layer.is_background
                    && !layer
                        .id
                        .as_deref()
                        .is_some_and(|id| id.starts_with("runebender-hoi-sample-"))
            })
            .filter_map(|layer| {
                let items = layer.id.as_deref().and_then(|id| layer_map.get(id))?;
                let design_loc = layer.location.as_ref().or_else(|| match &layer.master {
                    babelfont::LayerType::DefaultForMaster(id) => master_locations.get(id),
                    _ => None,
                })?;
                Some((
                    babelfont_design_to_normalized(&axes, design_loc),
                    items.clone(),
                ))
            })
            .collect();
        for layer in &mut glyph.layers {
            if layer.is_background {
                continue;
            }
            let interpolated_hoi_items = if layer
                .id
                .as_deref()
                .is_some_and(|id| id.starts_with("runebender-hoi-sample-"))
                && layer
                    .id
                    .as_deref()
                    .and_then(|id| layer_map.get(id))
                    .is_none()
            {
                if let Some(design_loc) = layer.location.as_ref()
                    && authored_stroke_samples.len() > 1
                {
                    let target = babelfont_design_to_normalized(&axes, design_loc);
                    Some(interpolate_compiler_strokes(
                        &authored_stroke_samples,
                        &target,
                    )?)
                } else {
                    default_items.clone()
                }
            } else {
                None
            };
            let items = layer
                .id
                .as_deref()
                .and_then(|id| layer_map.get(id))
                .or(interpolated_hoi_items.as_ref());
            let Some(items) = items else {
                continue;
            };
            let by_index: BTreeMap<usize, StrokeStyle> = items
                .iter()
                .map(|item| (item.contour_index, item.to_stroke_style()))
                .collect();
            let mut components = Vec::new();
            let mut raw_paths: Vec<(BezPath, Option<StrokeStyle>)> = Vec::new();
            let mut path_index = 0_usize;
            for shape in std::mem::take(&mut layer.shapes) {
                match shape {
                    babelfont::Shape::Path(path) => {
                        let bez = babelfont_path_to_bezpath(&path);
                        let stroke = by_index.get(&path_index).copied();
                        raw_paths.push((bez, stroke));
                        path_index += 1;
                    }
                    other => {
                        components.push(other);
                    }
                }
            }
            let refs: Vec<(&BezPath, Option<&StrokeStyle>)> = raw_paths
                .iter()
                .map(|(bez, style)| (bez, style.as_ref()))
                .collect();
            let expanded = expand_and_merge_strokes(&refs, false);
            let mut shapes: Vec<babelfont::Shape> = bezpath_to_babelfont_paths(&expanded)
                .into_iter()
                .map(babelfont::Shape::Path)
                .collect();
            shapes.extend(components);
            layer.shapes = shapes;
        }
    }
    Ok(())
}

fn babelfont_path_to_bezpath(path: &babelfont::Path) -> BezPath {
    let mut out = BezPath::new();
    let nodes = &path.nodes;
    if nodes.is_empty() {
        return out;
    }
    let closed = path.closed && nodes[0].nodetype != babelfont::NodeType::Move;
    let Some(start) = nodes
        .iter()
        .position(|node| node.nodetype != babelfont::NodeType::OffCurve)
    else {
        return out;
    };
    let rotated: Vec<&babelfont::Node> =
        nodes[start..].iter().chain(nodes[..start].iter()).collect();
    out.move_to(Point::new(rotated[0].x, rotated[0].y));
    let mut handles: Vec<Point> = Vec::with_capacity(2);
    let end = if closed {
        rotated.len() + 1
    } else {
        rotated.len()
    };
    for index in 1..end {
        let node = rotated[index % rotated.len()];
        let pt = Point::new(node.x, node.y);
        match node.nodetype {
            babelfont::NodeType::OffCurve => handles.push(pt),
            babelfont::NodeType::Move | babelfont::NodeType::Line => {
                handles.clear();
                out.line_to(pt);
            }
            babelfont::NodeType::Curve => {
                match handles.as_slice() {
                    [c1, c2] => out.curve_to(*c1, *c2, pt),
                    [c1] => out.quad_to(*c1, pt),
                    _ => out.line_to(pt),
                }
                handles.clear();
            }
            babelfont::NodeType::QCurve => {
                for pair in handles.windows(2) {
                    out.quad_to(pair[0], pair[0].midpoint(pair[1]));
                }
                if let Some(last) = handles.last() {
                    out.quad_to(*last, pt);
                } else {
                    out.line_to(pt);
                }
                handles.clear();
            }
            _ => {
                handles.clear();
                out.line_to(pt);
            }
        }
    }
    if closed {
        out.close_path();
    }
    out
}

fn bezpath_to_babelfont_paths(path: &BezPath) -> Vec<babelfont::Path> {
    let mut out = Vec::new();
    let mut nodes: Vec<babelfont::Node> = Vec::new();
    let mut start: Option<Point> = None;

    let flush = |nodes: &mut Vec<babelfont::Node>,
                 start: &mut Option<Point>,
                 closed: bool,
                 out: &mut Vec<babelfont::Path>| {
        if nodes.is_empty() {
            *start = None;
            return;
        }
        if closed
            && nodes.len() >= 2
            && let Some(first_pt) = *start
            && let Some(last) = nodes.last()
            && last.nodetype != babelfont::NodeType::OffCurve
            && Point::new(last.x, last.y).distance(first_pt) <= 1e-4
        {
            let closing_type = last.nodetype;
            nodes.pop();
            nodes[0].nodetype = closing_type;
        } else if closed && nodes[0].nodetype == babelfont::NodeType::Move {
            nodes[0].nodetype = babelfont::NodeType::Line;
        }
        out.push(babelfont::Path {
            nodes: std::mem::take(nodes),
            closed,
            ..babelfont::Path::default()
        });
        *start = None;
    };

    for el in path.elements() {
        match *el {
            PathEl::MoveTo(pt) => {
                flush(&mut nodes, &mut start, false, &mut out);
                start = Some(pt);
                nodes.push(babelfont::Node {
                    x: pt.x,
                    y: pt.y,
                    nodetype: babelfont::NodeType::Move,
                    ..babelfont::Node::default()
                });
            }
            PathEl::LineTo(pt) => {
                nodes.push(babelfont::Node {
                    x: pt.x,
                    y: pt.y,
                    nodetype: babelfont::NodeType::Line,
                    ..babelfont::Node::default()
                });
            }
            PathEl::QuadTo(c, pt) => {
                nodes.push(babelfont::Node {
                    x: c.x,
                    y: c.y,
                    nodetype: babelfont::NodeType::OffCurve,
                    ..babelfont::Node::default()
                });
                nodes.push(babelfont::Node {
                    x: pt.x,
                    y: pt.y,
                    nodetype: babelfont::NodeType::QCurve,
                    ..babelfont::Node::default()
                });
            }
            PathEl::CurveTo(c1, c2, pt) => {
                nodes.push(babelfont::Node {
                    x: c1.x,
                    y: c1.y,
                    nodetype: babelfont::NodeType::OffCurve,
                    ..babelfont::Node::default()
                });
                nodes.push(babelfont::Node {
                    x: c2.x,
                    y: c2.y,
                    nodetype: babelfont::NodeType::OffCurve,
                    ..babelfont::Node::default()
                });
                nodes.push(babelfont::Node {
                    x: pt.x,
                    y: pt.y,
                    nodetype: babelfont::NodeType::Curve,
                    ..babelfont::Node::default()
                });
            }
            PathEl::ClosePath => {
                flush(&mut nodes, &mut start, true, &mut out);
            }
        }
    }
    flush(&mut nodes, &mut start, false, &mut out);
    out
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
enum CompilerCornerKind {
    Corner,
    Cap,
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
enum CompilerCornerAlignment {
    Left,
    Right,
    Center,
    Unaligned,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct CompilerCornerComponent {
    name: String,
    kind: CompilerCornerKind,
    contour_index: usize,
    point_index: usize,
    scale: (f64, f64),
    alignment: CompilerCornerAlignment,
}

impl From<&CornerComponent> for CompilerCornerComponent {
    fn from(item: &CornerComponent) -> Self {
        Self {
            name: item.name.clone(),
            kind: match item.kind {
                CornerComponentKind::Corner => CompilerCornerKind::Corner,
                CornerComponentKind::Cap => CompilerCornerKind::Cap,
            },
            contour_index: item.contour_index,
            point_index: item.point_index,
            scale: item.scale,
            alignment: match item.alignment {
                CornerAlignment::Left => CompilerCornerAlignment::Left,
                CornerAlignment::Right => CompilerCornerAlignment::Right,
                CornerAlignment::Center => CompilerCornerAlignment::Center,
                CornerAlignment::Unaligned => CompilerCornerAlignment::Unaligned,
            },
        }
    }
}

type CornerComponentMap = BTreeMap<String, BTreeMap<String, Vec<CompilerCornerComponent>>>;

/// Attach serialized corner and cap component metadata to a compiler snapshot.
pub(super) fn attach_corner_components(
    font: &mut babelfont::Font,
    attachments: &BTreeMap<String, BTreeMap<String, Vec<CornerComponent>>>,
) -> Result<(), String> {
    if attachments.is_empty() {
        return Ok(());
    }
    let encoded: CornerComponentMap = attachments
        .iter()
        .map(|(glyph, layers)| {
            let layer_map = layers
                .iter()
                .map(|(layer_key, items)| {
                    (
                        layer_key.clone(),
                        items.iter().map(CompilerCornerComponent::from).collect(),
                    )
                })
                .collect();
            (glyph.clone(), layer_map)
        })
        .collect();
    font.format_specific.insert(
        CORNER_COMPONENTS_KEY.into(),
        serde_json::to_value(encoded).map_err(|error| error.to_string())?,
    );
    Ok(())
}

/// Auto-decompose attached corner and cap components into each layer's paths for compilation.
///
/// This runs before unexported `_corner.*` and `_cap.*` base glyphs are stripped from `font`.
/// Each master evaluates its own matching base layer so variable fonts interpolate smoothly.
pub(super) fn decompose_corner_components(font: &mut babelfont::Font) -> Result<(), String> {
    let Some(raw) = font.format_specific.remove(CORNER_COMPONENTS_KEY) else {
        return Ok(());
    };
    let attachments: CornerComponentMap =
        serde_json::from_value(raw).map_err(|error| error.to_string())?;
    if attachments.is_empty() {
        return Ok(());
    }
    let default_master_id = font.default_master().map(|master| master.id.clone());
    let mut additions: Vec<(usize, usize, Vec<babelfont::Path>)> = Vec::new();
    for (glyph_index, glyph) in font.glyphs.iter().enumerate() {
        let Some(layer_map) = attachments.get(glyph.name.as_str()) else {
            continue;
        };
        let default_layer_items = default_master_id.as_deref().and_then(|master_id| {
            glyph
                .layers
                .iter()
                .find(|layer| {
                    !layer.is_background
                        && matches!(
                            &layer.master,
                            babelfont::LayerType::DefaultForMaster(id) if id == master_id
                        )
                })
                .and_then(|layer| layer.id.as_deref())
                .and_then(|id| layer_map.get(id))
        });
        for (layer_index, host_layer) in glyph.layers.iter().enumerate() {
            if host_layer.is_background {
                continue;
            }
            let items = host_layer
                .id
                .as_deref()
                .and_then(|id| layer_map.get(id))
                .or_else(|| {
                    host_layer
                        .id
                        .as_deref()
                        .is_some_and(|id| id.starts_with("runebender-hoi-sample-"))
                        .then_some(default_layer_items)
                        .flatten()
                });
            let Some(items) = items else {
                continue;
            };
            let mut baked = Vec::new();
            for item in items {
                let Some(base_glyph) = font.glyphs.get(item.name.as_str()) else {
                    continue;
                };
                let Some(base_layer) =
                    resolve_corner_base_layer(base_glyph, host_layer, default_master_id.as_deref())
                else {
                    continue;
                };
                let Some(affine) =
                    evaluate_babelfont_corner_transform(host_layer, item, base_layer)
                else {
                    continue;
                };
                let mut source_paths: Vec<babelfont::Path> = base_layer.paths().cloned().collect();
                if base_layer.has_components() {
                    source_paths.extend(base_layer.decomposed_components(font));
                }
                for path in &source_paths {
                    baked.push(transform_babelfont_path(path, affine)?);
                }
            }
            if !baked.is_empty() {
                additions.push((glyph_index, layer_index, baked));
            }
        }
    }
    for (glyph_index, layer_index, paths) in additions {
        font.glyphs.0[glyph_index].layers[layer_index]
            .shapes
            .extend(paths.into_iter().map(babelfont::Shape::Path));
    }
    Ok(())
}

fn resolve_corner_base_layer<'a>(
    base_glyph: &'a babelfont::Glyph,
    host_layer: &babelfont::Layer,
    default_master_id: Option<&str>,
) -> Option<&'a babelfont::Layer> {
    if let Some(id) = host_layer.id.as_deref()
        && let Some(layer) = base_glyph
            .layers
            .iter()
            .find(|layer| !layer.is_background && layer.id.as_deref() == Some(id))
    {
        return Some(layer);
    }
    if let babelfont::LayerType::DefaultForMaster(master_id) = &host_layer.master
        && let Some(layer) = base_glyph.layers.iter().find(|layer| {
            !layer.is_background
                && matches!(
                    &layer.master,
                    babelfont::LayerType::DefaultForMaster(id) if id == master_id
                )
        })
    {
        return Some(layer);
    }
    if let Some(location) = &host_layer.location
        && let Some(layer) = base_glyph
            .layers
            .iter()
            .find(|layer| !layer.is_background && layer.location.as_ref() == Some(location))
    {
        return Some(layer);
    }
    if let babelfont::LayerType::AssociatedWithMaster(master_id) = &host_layer.master
        && let Some(layer) = base_glyph.layers.iter().find(|layer| {
            !layer.is_background
                && matches!(
                    &layer.master,
                    babelfont::LayerType::DefaultForMaster(id) if id == master_id
                )
        })
    {
        return Some(layer);
    }
    if host_layer
        .id
        .as_deref()
        .is_some_and(|id| id.starts_with("runebender-hoi-sample-"))
        && let Some(master_id) = default_master_id
    {
        return base_glyph.layers.iter().find(|layer| {
            !layer.is_background
                && matches!(
                    &layer.master,
                    babelfont::LayerType::DefaultForMaster(id) if id == master_id
                )
        });
    }
    None
}

fn evaluate_babelfont_corner_transform(
    host: &babelfont::Layer,
    item: &CompilerCornerComponent,
    base: &babelfont::Layer,
) -> Option<Affine> {
    let contour = host.paths().nth(item.contour_index)?;
    let pts = &contour.nodes;
    let n = pts.len();
    if n < 2 || item.point_index >= n {
        return None;
    }
    if pts[item.point_index].nodetype == babelfont::NodeType::OffCurve {
        return None;
    }
    let origin_anchor = base
        .anchors
        .iter()
        .find(|anchor| anchor.name == "origin")
        .map_or(Point::ZERO, |anchor| Point::new(anchor.x, anchor.y));
    let host_pt = Point::new(pts[item.point_index].x, pts[item.point_index].y);

    match item.kind {
        CompilerCornerKind::Corner => {
            let prev = (item.point_index + n - 1) % n;
            let next = (item.point_index + 1) % n;
            let back_in = Point::new(pts[prev].x, pts[prev].y) - host_pt;
            let fwd_out = Point::new(pts[next].x, pts[next].y) - host_pt;
            let d_in = normalize_or_default(back_in, Vec2::new(0.0, 1.0));
            let d_out = normalize_or_default(fwd_out, Vec2::new(1.0, 0.0));
            let (mut u, mut v) = match item.alignment {
                CompilerCornerAlignment::Left => (d_out, d_in),
                CompilerCornerAlignment::Right => (d_in, d_out),
                CompilerCornerAlignment::Center => (d_out, Vec2::new(-d_out.y, d_out.x)),
                CompilerCornerAlignment::Unaligned => (Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)),
            };
            // Avoid a degenerate transform when incoming and outgoing edges are collinear.
            if u.cross(v).abs() < 0.05 {
                v = Vec2::new(-u.y, u.x);
            }
            u *= item.scale.0;
            v *= item.scale.1;
            let basis = Affine::new([u.x, u.y, v.x, v.y, host_pt.x, host_pt.y]);
            Some(basis * Affine::translate(-origin_anchor.to_vec2()))
        }
        CompilerCornerKind::Cap => {
            let next_on = (1..n)
                .map(|step| (item.point_index + step) % n)
                .find(|&idx| pts[idx].nodetype != babelfont::NodeType::OffCurve)?;
            let host_end = Point::new(pts[next_on].x, pts[next_on].y);
            let span = host_end - host_pt;
            let span_len = span.hypot();
            if span_len < 1e-3 {
                return None;
            }
            let right_anchor = base
                .anchors
                .iter()
                .find(|anchor| anchor.name == "right")
                .map_or_else(
                    || Point::new(f64::from(base.width).max(1.0), 0.0),
                    |anchor| Point::new(anchor.x, anchor.y),
                );
            let local_span = (right_anchor - origin_anchor).hypot().max(1.0);
            let u = (span / local_span) * item.scale.0;
            let unit_dir = span / span_len;
            let v = Vec2::new(-unit_dir.y, unit_dir.x) * item.scale.1;
            let basis = Affine::new([u.x, u.y, v.x, v.y, host_pt.x, host_pt.y]);
            Some(basis * Affine::translate(-origin_anchor.to_vec2()))
        }
    }
}

fn normalize_or_default(v: Vec2, fallback: Vec2) -> Vec2 {
    let len = v.hypot();
    if len > 1e-6 { v / len } else { fallback }
}

fn transform_babelfont_path(
    path: &babelfont::Path,
    affine: Affine,
) -> Result<babelfont::Path, String> {
    let mut out = path.clone();
    for node in &mut out.nodes {
        let pt = affine * Point::new(node.x, node.y);
        if !pt.x.is_finite() || !pt.y.is_finite() {
            return Err("corner component transform produced non-finite coordinates".into());
        }
        node.x = pt.x;
        node.y = pt.y;
    }
    if affine.determinant() < 0.0 {
        reverse_babelfont_path(&mut out);
    }
    Ok(out)
}

fn reverse_babelfont_path(path: &mut babelfont::Path) {
    if path.nodes.is_empty() {
        return;
    }
    path.nodes.reverse();
    if path.closed {
        path.nodes.rotate_right(1);
    }
    let on_curve: Vec<usize> = path
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| {
            (node.nodetype != babelfont::NodeType::OffCurve).then_some(index)
        })
        .collect();
    if on_curve.is_empty() {
        return;
    }
    let old_types: Vec<babelfont::NodeType> = on_curve
        .iter()
        .map(|&index| path.nodes[index].nodetype)
        .collect();
    let count = old_types.len();
    for (position, index) in on_curve.into_iter().enumerate() {
        path.nodes[index].nodetype = if !path.closed && position == 0 {
            babelfont::NodeType::Move
        } else {
            old_types[(position + count - 1) % count]
        };
    }
}

pub(super) fn materialize_static_rules(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use skrifa::raw::{FontRef, TableProvider as _};
    use write_fonts::{FontBuilder, from_obj::ToOwnedTable as _, tables::gsub::Gsub};

    // Let fontc assign lookup numbers and script/language coverage as it does for variable rules.
    // The one unconditional alternate then becomes part of the normal GSUB feature list.
    let font = FontRef::new(bytes).map_err(|error| error.to_string())?;
    let raw = font.gsub().map_err(|error| error.to_string())?;
    let mut gsub: Gsub = raw.to_owned_table();
    let variations = std::mem::take(&mut gsub.feature_variations)
        .into_inner()
        .ok_or("compiled static rules are missing")?;
    let [record] = variations.feature_variation_records.as_slice() else {
        return Err("expected exactly one unconditional static Designspace rule".into());
    };
    if record
        .condition_set
        .as_ref()
        .is_some_and(|set| !set.conditions.is_empty())
    {
        return Err("compiled static Designspace rule still has conditions".into());
    }
    let table = record
        .feature_table_substitution
        .as_ref()
        .ok_or("compiled static rule has no alternate features")?;
    let feature_list = gsub
        .feature_list
        .as_mut()
        .ok_or("compiled static rule is missing a GSUB feature list")?;
    for replacement in &table.substitutions {
        let feature = feature_list
            .feature_records
            .get_mut(usize::from(replacement.feature_index))
            .ok_or("compiled static rule references a missing feature")?;
        feature.feature = replacement.alternate_feature.as_ref().clone().into();
    }
    let mut builder = FontBuilder::new();
    builder
        .add_table(&gsub)
        .map_err(|error| error.to_string())?;
    builder.copy_missing_tables(font);
    Ok(builder.build())
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(super) struct InstanceStyle {
    pub(super) family_suffix: String,
    pub(super) linked_family: Option<String>,
    pub(super) linked_style: String,
    pub(super) typographic_style: String,
    pub(super) weight: Option<u16>,
    pub(super) width: Option<u16>,
    pub(super) selection: u16,
}

type GlyphOrderOutput = fontir::orchestration::ContextItem<WorkId, fontir::ir::GlyphOrder>;

pub(super) const CONFIGURED_FAMILY_KEY: &str = "com.runebender.compiler.configuredFamily";

pub(super) struct CompilerSource {
    inner: BabelfontIrSource,
    classes: Vec<(GlyphName, Option<GlyphClassDef>)>,
    variations: Option<VariableFeature>,
    instance_style: Option<(String, InstanceStyle)>,
    configured_family: Option<(String, String)>,
    font_info: Option<FontInfoOverrides>,
    stat_plan: Option<super::stat::StatPlan>,
    selection: Option<u16>,
    vertical_metrics: super::vertical::SourceMetrics,
    glyph_order_output: Option<mpsc::Sender<GlyphOrderOutput>>,
}

impl CompilerSource {
    /// Retain only the final glyph-order output for VARC to read after fontc finishes.
    pub(super) fn capture_glyph_order(&mut self) -> mpsc::Receiver<GlyphOrderOutput> {
        let (send, receive) = mpsc::channel();
        self.glyph_order_output = Some(send);
        receive
    }

    pub(super) fn from_snapshot(
        mut font: babelfont::Font,
        options: CompilationOptions,
    ) -> Result<Self, String> {
        decompose_corner_components(&mut font)?;
        let configured_family =
            font.format_specific
                .remove(CONFIGURED_FAMILY_KEY)
                .and_then(|value| {
                    let family = value.as_str()?;
                    let style = font.default_master()?.name.get_default()?;
                    Some((family.to_owned(), style.clone()))
                });
        let variations: Option<VariableFeature> = font
            .format_specific
            .remove(VARIATIONS_KEY)
            .or_else(|| font.format_specific.remove(STATIC_RULES_KEY))
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| error.to_string())?;
        let font_info = font
            .format_specific
            .remove(FONT_INFO_OVERRIDES_KEY)
            .map(serde_json::from_value::<FontInfoOverrides>)
            .transpose()
            .map_err(|error| error.to_string())?;
        let stat_plan = font
            .format_specific
            .remove(super::stat::STAT_PLAN_KEY)
            .map(serde_json::from_value::<super::stat::StatPlan>)
            .transpose()
            .map_err(|error| error.to_string())?;
        let instance_style = font
            .format_specific
            .remove(INSTANCE_STYLE_KEY)
            .map(serde_json::from_value::<InstanceStyle>)
            .transpose()
            .map_err(|error| error.to_string())?
            .map(|style| {
                let family = font.names.family_name.get_default();
                (family.cloned().unwrap_or_default(), style)
            });
        if let Some(variations) = &variations {
            let names: HashSet<_> = font
                .glyphs
                .iter()
                .map(|glyph| glyph.name.as_str())
                .collect();
            for rule in &variations.rules {
                for sub in &rule.substitutions {
                    for name in [&sub.replace, &sub.with] {
                        if !names.contains(name.as_str()) {
                            return Err(format!(
                                "unknown exported glyph {name} in Designspace rule"
                            ));
                        }
                    }
                }
                for condition in rule.conditions.iter().flatten() {
                    if !font.axes.iter().any(|axis| axis.tag == condition.axis) {
                        return Err(format!(
                            "unknown axis {} in Designspace rule",
                            condition.axis
                        ));
                    }
                }
            }
        }
        let classes = font
            .glyphs
            .iter()
            .filter_map(|glyph| {
                let babelfont::GlyphCategory::Custom(category) = &glyph.category else {
                    return None;
                };
                let class = match category.as_str() {
                    "component" => Some(GlyphClassDef::Component),
                    "unassigned" => None,
                    _ => return None,
                };
                Some((GlyphName::new(&glyph.name), class))
            })
            .collect();
        let vertical_metrics = super::vertical::SourceMetrics::capture(&font);
        Ok(Self {
            selection: font.custom_ot_values.os2_fs_selection,
            inner: BabelfontIrSource::new(font, options),
            classes,
            variations,
            instance_style,
            configured_family,
            font_info,
            stat_plan,
            vertical_metrics,
            glyph_order_output: None,
        })
    }
}

#[derive(Debug)]
struct MetadataWork {
    inner: Box<IrWork>,
    classes: Vec<(GlyphName, Option<GlyphClassDef>)>,
    variations: Option<VariableFeature>,
    instance_style: Option<(String, InstanceStyle)>,
    configured_family: Option<(String, String)>,
    font_info: Option<FontInfoOverrides>,
    stat_plan: Option<super::stat::StatPlan>,
    selection: Option<u16>,
    build_vertical: bool,
    glyph_order_output: Option<mpsc::Sender<GlyphOrderOutput>>,
}

impl Work<Context, WorkId, Error> for MetadataWork {
    fn id(&self) -> WorkId {
        self.inner.id()
    }
    fn also_completes(&self) -> Vec<WorkId> {
        self.inner.also_completes()
    }
    fn exec(&self, context: &Context) -> Result<(), Error> {
        self.inner.exec(context)?;
        if let Some(output) = &self.glyph_order_output {
            // The order is populated later in compilation, after glyph generation and reordering.
            let _ = output.send(context.read_only().glyph_order);
        }
        // Read back only the outputs of the just-completed synchronous work item.
        let produced = context.copy_for_work(
            self.inner.write_access(),
            fontdrasil::orchestration::Access::None,
        );
        if !self.classes.is_empty() {
            let mut gdef = produced.preliminary_gdef_categories.get().as_ref().clone();
            for (name, class) in &self.classes {
                if let Some(class) = class {
                    gdef.categories.insert(name.clone(), *class);
                } else {
                    gdef.categories.remove(name);
                }
            }
            context.preliminary_gdef_categories.set(gdef);
        }
        if self.variations.is_some()
            || self.instance_style.is_some()
            || self.configured_family.is_some()
            || self.font_info.is_some()
            || self.stat_plan.is_some()
            || self.selection.is_some()
            || self.build_vertical
        {
            let mut metadata = produced.static_metadata.get().as_ref().clone();
            metadata.build_vertical |= self.build_vertical;
            if let Some(variations) = &self.variations {
                metadata.variations = Some(variations.clone());
            }
            if let Some(font_info) = &self.font_info {
                font_info.apply_to(&mut metadata.misc);
                if let Some(vendor) = &font_info.short_vendor {
                    let padded = format!(";{vendor:<4};");
                    for (key, value) in &mut metadata.names {
                        if key.name_id == NameId::UNIQUE_ID {
                            *value = value.replacen(&padded, &format!(";{vendor};"), 1);
                        }
                    }
                }
            }
            // Babelfont infers style bits but omits the authored OS/2 metrics policy.
            if let Some(selection) = self.selection {
                let flag = SelectionFlags::USE_TYPO_METRICS;
                metadata.misc.selection_flags.remove(flag);
                metadata.misc.selection_flags |=
                    SelectionFlags::from_bits_truncate(selection) & flag;
            }
            // Babelfont joins the full master name to the family. Use fontir's
            // style linking for name ID 1, preserving the typographic names.
            if let Some((family, style)) = &self.configured_family {
                let linked = fontir::ir::NameBuilder::style_map_family_name(
                    family,
                    style,
                    metadata.misc.selection_flags,
                );
                metadata
                    .names
                    .insert(fontir::ir::NameKey::new(NameId::FAMILY_NAME), linked);
            }
            if let Some((family, style)) = &self.instance_style {
                let inferred_family = || {
                    [family.as_str(), style.family_suffix.as_str()]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                let linked_family = style.linked_family.clone().unwrap_or_else(inferred_family);
                let record_typographic =
                    &linked_family != family || style.linked_style != style.typographic_style;
                for (id, name) in [
                    (NameId::FAMILY_NAME, Some(linked_family.as_str())),
                    (NameId::SUBFAMILY_NAME, Some(style.linked_style.as_str())),
                    (
                        NameId::TYPOGRAPHIC_FAMILY_NAME,
                        record_typographic.then_some(family.as_str()),
                    ),
                    (
                        NameId::TYPOGRAPHIC_SUBFAMILY_NAME,
                        record_typographic.then_some(style.typographic_style.as_str()),
                    ),
                ] {
                    metadata.names.retain(|other, _| other.name_id != id);
                    if let Some(name) = name {
                        metadata
                            .names
                            .insert(fontir::ir::NameKey::new(id), name.to_owned());
                    }
                }
                metadata.misc.us_weight_class = style.weight;
                metadata.misc.us_width_class = style.width;
                let style_bits = SelectionFlags::BOLD
                    | SelectionFlags::ITALIC
                    | SelectionFlags::REGULAR
                    | SelectionFlags::OBLIQUE;
                metadata.misc.selection_flags.remove(style_bits);
                metadata.misc.selection_flags |=
                    SelectionFlags::from_bits_truncate(style.selection);
            }
            if let Some(stat_plan) = &self.stat_plan {
                super::stat::apply_to_metadata(stat_plan, &mut metadata)?;
            }
            context.static_metadata.set(metadata);
        }
        Ok(())
    }
}

impl Source for CompilerSource {
    fn create_static_metadata_work(&self) -> Result<Box<IrWork>, Error> {
        let inner = self.inner.create_static_metadata_work()?;
        let build_vertical = self.vertical_metrics.is_authored();
        if self.classes.is_empty()
            && self.variations.is_none()
            && self.instance_style.is_none()
            && self.configured_family.is_none()
            && self.font_info.is_none()
            && self.stat_plan.is_none()
            && self.selection.is_none()
            && self.glyph_order_output.is_none()
            && !build_vertical
        {
            return Ok(inner);
        }
        Ok(Box::new(MetadataWork {
            inner,
            classes: self.classes.clone(),
            variations: self.variations.clone(),
            instance_style: self.instance_style.clone(),
            configured_family: self.configured_family.clone(),
            font_info: self.font_info.clone(),
            stat_plan: self.stat_plan.clone(),
            selection: self.selection,
            build_vertical,
            glyph_order_output: self.glyph_order_output.clone(),
        }))
    }
    fn create_global_metric_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner
            .create_global_metric_work()
            .map(|work| self.vertical_metrics.global_work(work))
    }
    fn create_glyph_ir_work(&self) -> Result<Vec<Box<IrWork>>, Error> {
        self.inner.create_glyph_ir_work().map(|work| {
            work.into_iter()
                .map(|item| self.vertical_metrics.glyph_work(item))
                .collect()
        })
    }
    fn create_feature_ir_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_feature_ir_work()
    }
    fn create_kerning_locations_ir_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_kerning_locations_ir_work()
    }
    fn create_kerning_instance_ir_work(
        &self,
        at: NormalizedLocation,
    ) -> Result<Box<IrWork>, Error> {
        self.inner.create_kerning_instance_ir_work(at)
    }
    fn create_color_palette_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_color_palette_work()
    }
    fn create_color_glyphs_work(&self) -> Result<Box<IrWork>, Error> {
        self.inner.create_color_glyphs_work()
    }
    fn compilation_flags(&self) -> Flags {
        self.inner.compilation_flags()
    }
}

#[cfg(test)]
mod tests {
    use kurbo::Shape as _;

    use crate::font::{
        model::corner_components::{CornerAlignment, CornerComponent, CornerComponentKind},
        project::{Project, SourceInput},
        var_model::Location,
    };

    #[test]
    fn corner_component_auto_decomposes_into_compiled_ttf() {
        let mut font = norad::Font::new();
        font.font_info.family_name = Some("CornerCompile".into());
        font.font_info.style_name = Some("Regular".into());
        font.font_info.units_per_em = Some(1000_u32.into());
        font.font_info.ascender = Some(800.0);
        font.font_info.descender = Some(-200.0);

        let mut notdef = norad::Glyph::new(".notdef");
        notdef.width = 500.0;
        font.default_layer_mut().insert_glyph(notdef);

        let mut host = norad::Glyph::new("I");
        host.width = 200.0;
        host.codepoints = ['I'].into_iter().collect();
        host.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(50.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(150.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(150.0, 700.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(50.0, 700.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(host);

        let mut corner = norad::Glyph::new("_corner.serif");
        corner.width = 100.0;
        corner.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(60.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(0.0, 80.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(corner);

        let mut project =
            Project::from_source(SourceInput::from_font(font, "CornerCompile.ufo".into())).unwrap();
        let layer_id = project
            .document_source(project.source_id(0).unwrap())
            .unwrap()
            .default_layer();

        let without_corner = project.compile().unwrap();
        let base_bounds = without_corner
            .outline("I", &[])
            .unwrap()
            .expect("compiled glyph I without corner")
            .bounding_box();
        assert!(
            (base_bounds.x0 - 50.0).abs() < 1.0 && (base_bounds.x1 - 150.0).abs() < 1.0,
            "unexpected base glyph bounds: {base_bounds:?}"
        );

        let attached = CornerComponent {
            name: "_corner.serif".into(),
            kind: CornerComponentKind::Corner,
            contour_index: 0,
            point_index: 0,
            scale: (-1.0, 1.0),
            alignment: CornerAlignment::Left,
        };
        project
            .edit_document_layer("I", &layer_id, |draft| {
                draft.set_corner_components(std::slice::from_ref(&attached));
                Ok(())
            })
            .unwrap();

        for compiled in [
            project.compile().unwrap(),
            project.compile_static(&Location::new()).unwrap(),
        ] {
            let outline = compiled
                .outline("I", &[])
                .unwrap()
                .expect("compiled glyph I with corner");
            let bounds = outline.bounding_box();
            assert!(
                !outline.elements().is_empty(),
                "compiled outline with corner must be non-empty"
            );
            assert!(
                bounds.x0 < base_bounds.x0 - 40.0,
                "expected serif to extend left past base stem: base={base_bounds:?}, got={bounds:?}"
            );
            assert!(
                bounds.width() > base_bounds.width() + 40.0,
                "expected larger bounding box than I alone: base={base_bounds:?}, got={bounds:?}"
            );
        }

        let source_layer = project.document_layer("I", &layer_id).unwrap();
        assert_eq!(source_layer.contours().count(), 1);
        assert_eq!(source_layer.corner_components(), vec![attached]);
    }

    #[test]
    fn variable_font_interpolates_corner_components_across_masters() {
        let source = r#"{
.appVersion = "3260";
.formatVersion = 3;
axes = (
{
name = Weight;
tag = wght;
}
);
familyName = "CornerVar";
fontMaster = (
{
axesValues = (
400
);
id = m01;
name = Regular;
},
{
axesValues = (
700
);
id = m02;
name = Bold;
}
);
glyphs = (
{
export = 0;
glyphname = _corner.serif;
layers = (
{
layerId = m01;
shapes = (
{
closed = 1;
nodes = (
(0,0,l),
(40,0,l),
(0,60,l)
);
}
);
width = 100;
},
{
layerId = m02;
shapes = (
{
closed = 1;
nodes = (
(0,0,l),
(100,0,l),
(0,90,l)
);
}
);
width = 100;
}
);
},
{
glyphname = I;
layers = (
{
hints = (
{
name = _corner.serif;
origin = (0,0);
scale = (-1,1);
type = Corner;
}
);
layerId = m01;
shapes = (
{
closed = 1;
nodes = (
(50,0,l),
(150,0,l),
(150,700,l),
(50,700,l)
);
}
);
width = 200;
},
{
hints = (
{
name = _corner.serif;
origin = (0,0);
scale = (-1,1);
type = Corner;
}
);
layerId = m02;
shapes = (
{
closed = 1;
nodes = (
(50,0,l),
(150,0,l),
(150,700,l),
(50,700,l)
);
}
);
width = 200;
}
);
unicode = 73;
}
);
unitsPerEm = 1000;
}
"#;
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("CornerVar.glyphs");
        std::fs::write(&path, source).unwrap();

        let project = Project::load(&path).unwrap();
        let compiled = project.compile().unwrap();
        assert_eq!(compiled.axis_tags, ["wght"]);
        assert!(
            !compiled
                .glyph_order
                .iter()
                .any(|name| name == "_corner.serif"),
            "non-exporting corner glyph should not be emitted into the compiled font"
        );

        let regular = compiled
            .outline("I", &[0.0])
            .unwrap()
            .unwrap()
            .bounding_box();
        let mid = compiled
            .outline("I", &[0.5])
            .unwrap()
            .unwrap()
            .bounding_box();
        let bold = compiled
            .outline("I", &[1.0])
            .unwrap()
            .unwrap()
            .bounding_box();
        assert!(
            (regular.x0 - 10.0).abs() < 1.0,
            "expected Regular serif x0 near 10.0, got {regular:?}"
        );
        assert!(
            (mid.x0 - (-20.0)).abs() < 1.0,
            "expected interpolated midpoint serif x0 near -20.0, got {mid:?}"
        );
        assert!(
            (bold.x0 - (-50.0)).abs() < 1.0,
            "expected Bold serif x0 near -50.0, got {bold:?}"
        );
    }
}
