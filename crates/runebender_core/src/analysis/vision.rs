// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Deterministic, labeled source geometry for model-facing Designbot proofs.

use kurbo::{Affine, BezPath, Circle, Line, Point, Rect, Shape as _, Stroke, stroke};
use serde_json::{Value, json};

use super::{
    category::GlyphCategory,
    collisions, curve,
    thickness::{Measurement, WidthMap, WidthScale},
};
use crate::font::LayerView;
use crate::font::compiler::proof::vision::{Annotation, Comparison, VisionOptions};
use crate::font::experiments::Experiment;
use crate::font::model::font_info::ResolvedFontMetrics;
use crate::font::project::Project;
use crate::font::variable::{GlyphLayerAddress, LayerId, SourceId};
use crate::text::buffer::{TextDirection, strong_direction};
use crate::text::layout_tables::{LayoutInputs, build_shaping_font};
use crate::ui::color::output::proof;
use crate::ui::theme::{WidthColors, load_theme_checked};

const MAX_GLYPHS: usize = 24;
const CELL: usize = 400;

struct Drawing<'a> {
    name: String,
    layer: LayerView<'a>,
    path: BezPath,
    origin: Point,
    cluster: usize,
    mark: bool,
}

struct Page {
    comb_reference: Option<f64>,
    widths: Option<(WidthScale, Measurement, WidthColors)>,
    paths: Vec<Value>,
    labels: Vec<Value>,
    occupied: Vec<Rect>,
}

impl Page {
    fn path(&mut self, outline: BezPath, color: [u8; 3]) {
        if !outline.is_empty() {
            self.paths.push(json!({"d":outline.to_svg(),"color":color}));
        }
    }

    fn line(&mut self, start: Point, end: Point, color: [u8; 3]) {
        self.path(
            stroke(
                Line::new(start, end).path_elements(0.1),
                &Stroke::new(1.2),
                &kurbo::StrokeOpts::default(),
                0.1,
            ),
            color,
        );
    }

    fn label(&mut self, text: &str, at: Point, size: f64) {
        self.labels
            .push(json!({"text":text, "x":at.x,"y":at.y,"size":size}));
    }

    fn mark(&mut self, at: Point, text: &str, color: [u8; 3], cell: Rect) -> Result<(), String> {
        let width = 6.8 * text.len() as f64 + 4.0;
        if self.labels.len() >= 510 || width > cell.width() - 8.0 {
            return Err(
                "too many or oversized labels for this image; request fewer glyphs or annotations"
                    .into(),
            );
        }
        let x = (at.x + 5.0).clamp(cell.x0 + 3.0, cell.x1 - width - 3.0);
        let y = (at.y + 3.0).clamp(cell.y0 + 24.0, cell.y1 - 18.0);
        let mut box_at = None;
        for row in 0..32 {
            let shift = f64::from((row + 1) / 2) * if row % 2 == 0 { -15.0 } else { 15.0 };
            for left in [x, (at.x - width - 5.0).max(cell.x0 + 3.0)] {
                let rect = Rect::new(left, y + shift, left + width, y + shift + 13.0);
                if cell.contains_rect(rect)
                    && self.occupied.iter().all(|other| !rect.overlaps(*other))
                {
                    box_at = Some(rect);
                    break;
                }
            }
            if box_at.is_some() {
                break;
            }
        }
        let rect = box_at.ok_or("point labels do not fit; request fewer annotations")?;
        self.occupied.push(rect);
        self.line(at, rect.center(), color);
        self.path(rect.to_path(0.1), proof::PAPER);
        self.path(Circle::new(at, 2.6).to_path(0.1), color);
        self.label(text, Point::new(rect.x0 + 2.0, rect.y0 + 2.0), 10.0);
        Ok(())
    }

    // Lock the scale to the first curved reference on a sheet. For an
    // onion skin only the inspected comb is drawn, to keep the teeth legible.
    fn comb(&mut self, curves: &[Vec<curve::Cubic>], affine: Affine, cell: Rect, draw: bool) {
        let profile = curve::CurvatureProfile::new(curves);
        let reference = self.comb_reference.unwrap_or_else(|| profile.reference());
        if reference <= 0. {
            return;
        }
        self.comb_reference = Some(reference);
        if !draw {
            return;
        }
        let mut teeth = BezPath::new();
        let zoom = affine.as_coeffs()[0].abs();
        for sample in profile
            .comb(zoom, reference, true, false)
            .into_iter()
            .flatten()
        {
            let outer = affine * sample.outer;
            teeth.move_to(affine * sample.on);
            teeth.line_to(Point::new(
                outer.x.clamp(cell.x0, cell.x1),
                outer.y.clamp(cell.y0, cell.y1),
            ));
        }
        self.path(
            stroke(teeth, &Stroke::new(1.0), &kurbo::StrokeOpts::default(), 0.1),
            proof::COMB,
        );
    }

    fn overlays(
        &mut self,
        drawing: &Drawing<'_>,
        affine: Affine,
        cell: Rect,
        metrics: ResolvedFontMetrics,
        options: &VisionOptions,
    ) -> Result<(), String> {
        let has = |lens| options.annotate.contains(&lens);
        if let Some((scale, mode, colors)) = self.widths
            && let Some(map) = scale.measure(&drawing.path, mode)
        {
            self.heatmap(&map, affine, colors);
        }
        if has(Annotation::Metrics) {
            for y in [metrics.ascender, 0.0, metrics.descender] {
                self.line(
                    affine * Point::new(0.0, y),
                    affine * Point::new(drawing.layer.width(), y),
                    proof::METRICS,
                );
            }
            for x in [0.0, drawing.layer.width()] {
                self.line(
                    affine * Point::new(x, metrics.descender),
                    affine * Point::new(x, metrics.ascender),
                    proof::METRICS,
                );
            }
        }
        if has(Annotation::Curvature) || has(Annotation::Continuity) {
            let curves = curve::cubics_from_layer(drawing.layer);
            if has(Annotation::Curvature) {
                self.comb(&curves, affine, cell, true);
            }
            if has(Annotation::Continuity) {
                for node in curve::node_continuity(&curves) {
                    self.mark(
                        affine * node.at,
                        &format!("{:?}", node.level),
                        proof::CONTINUITY,
                        cell,
                    )?;
                }
            }
        }
        if has(Annotation::Points) {
            for point in drawing.layer.contours().flat_map(|c| c.points()) {
                self.mark(
                    affine * point.position(),
                    &point.id().to_wire(),
                    proof::POINT,
                    cell,
                )?;
            }
        }
        if has(Annotation::Anchors) {
            for anchor in drawing.layer.anchors() {
                self.mark(
                    affine * anchor.position(),
                    &format!("{} {}", anchor.name(), anchor.id().to_wire()),
                    proof::ANCHOR,
                    cell,
                )?;
            }
        }
        Ok(())
    }

    // Compress horizontal runs and group by shade to keep vector proofs bounded.
    // Quantize only the display ramp, after measuring at full resolution.
    fn heatmap(&mut self, map: &WidthMap, affine: Affine, colors: WidthColors) {
        let field = &map.field;
        let transform = affine * field.pixel_to_design();
        let mut bands = std::collections::BTreeMap::<_, BezPath>::new();
        let shade = |i: usize| {
            if field.coverage[i] <= 0.0 {
                return None;
            }
            let c = map.color_with(i, colors, |t| (t * 64.).round() / 64.);
            Some([c.r, c.g, c.b])
        };
        for y in 0..field.height {
            let row = y * field.width;
            let mut x = 0;
            while x < field.width {
                let start = x;
                let color = shade(row + x);
                x += 1;
                while x < field.width && shade(row + x) == color {
                    x += 1;
                }
                if let Some(color) = color {
                    let rect = Rect::new(start as f64, y as f64, x as f64, (y + 1) as f64);
                    // Adjacent vector fills must meet on output pixel boundaries.
                    // Fractional boundaries let the underlay show through both antialiased edges.
                    let pixels = transform.transform_rect_bbox(rect).round();
                    if !pixels.is_zero_area() {
                        bands
                            .entry(color)
                            .or_default()
                            .extend(pixels.path_elements(0.1));
                    }
                }
            }
        }
        for (color, path) in bands {
            self.path(path, color);
        }
    }
}

/// Explicit glyph order or a shaped line of text.
#[derive(Debug)]
pub enum Subject<'a> {
    /// One or more named glyphs.
    Glyphs(&'a [String]),
    /// A single reading sample, shaped with source features and positioned marks.
    Text(&'a str),
}

/// Build one bounded, data-only scene from exact source layers and their canonical identifiers.
pub fn scene<'a>(
    project: &'a Project,
    source: SourceId,
    branch: Option<&'a Experiment>,
    layer: Option<&str>,
    subject: Subject<'_>,
    options: &VisionOptions,
) -> Result<Value, String> {
    if options.reference_glyph.is_some() && options.compare_overlay.is_none() {
        return Err("reference_glyph requires compare_overlay".into());
    }
    if options.compare_overlay.is_some()
        && options.reference_glyph.is_none()
        && layer.is_none()
        && branch.is_none()
    {
        return Err(
            "compare_overlay requires reference_glyph or a proposal layer or experiment".into(),
        );
    }
    let metrics = project
        .document_font_info(source)
        .ok_or("unknown source")?
        .metrics
        .resolved();
    let default = project
        .document_source(source)
        .ok_or("unknown source")?
        .default_layer();
    let read = |name: &str, layer: Option<&str>, experiment: Option<&'a Experiment>| {
        read_drawing(project, source, &default, name, layer, experiment)
    };
    let mut drawings = Vec::new();
    let mut pen = 0.0;
    let reading = matches!(subject, Subject::Text(_)) && !options.contact_sheet;
    match subject {
        Subject::Glyphs(names) => {
            if !(1..=MAX_GLYPHS).contains(&names.len()) {
                return Err("vision proofs require 1 to 24 glyphs".into());
            }
            for name in names {
                let mut drawing = read(name, layer, branch)?;
                drawing.origin.x = pen;
                drawing.cluster = drawings.len();
                pen += drawing.layer.width();
                drawings.push(drawing);
            }
        }
        Subject::Text(text) => {
            if text.is_empty() || text.len() > 256 || text.chars().any(char::is_control) {
                return Err("vision specimens require one line of up to 256 UTF-8 bytes".into());
            }
            if branch.is_some() || layer.is_some() {
                return Err("shaped vision specimens require a foreground source; use proof for isolated proposal or experiment glyphs".into());
            }
            let font = build_shaping_font(&LayoutInputs::from_project(project, source)?)?;
            let rtl = text.chars().find_map(strong_direction) == Some(TextDirection::RightToLeft);
            let shaped = font.shape(text, rtl)?;
            if !(1..=MAX_GLYPHS).contains(&shaped.len()) {
                return Err("vision specimens require 1 to 24 shaped glyphs".into());
            }
            for item in shaped {
                let name = font
                    .glyph_name(item.glyph_id)
                    .ok_or("unknown shaped glyph")?;
                let mut drawing = read(name, None, None)?;
                drawing.origin = Point::new(pen + item.x_offset, item.y_offset);
                drawing.cluster = item.cluster as usize;
                drawing.mark |= font.glyph_class(name) == Some(3);
                pen += item.x_advance;
                drawings.push(drawing);
            }
        }
    }
    let paired = options.compare_overlay == Some(Comparison::SideBySide);
    let groups = if reading { 1 } else { drawings.len() };
    let cols = groups.min(if paired { 3 } else { 5 });
    let width = cols * CELL * (1 + usize::from(paired));
    let height = groups.div_ceil(cols) * CELL;
    let show_width = options.annotate.contains(&Annotation::StrokeWidth)
        || options.annotate.contains(&Annotation::Thickness);
    let ink = options.annotate.contains(&Annotation::InkThickness);
    if show_width && ink {
        return Err("choose either stroke_width or ink_thickness for a proof".into());
    }
    let mut page = Page {
        comb_reference: None,
        widths: if show_width || ink {
            Some((
                WidthScale::for_source(project, source),
                if ink {
                    Measurement::InkThickness
                } else {
                    Measurement::StrokeWidth
                },
                load_theme_checked("gray")?.width_colors(),
            ))
        } else {
            None
        },
        paths: vec![],
        labels: vec![],
        occupied: vec![],
    };
    let mut transforms = Vec::new();
    let mut underlays = Vec::new();
    for group in 0..groups {
        let range = if reading {
            0..drawings.len()
        } else {
            group..group + 1
        };
        let x = (group % cols * CELL * (1 + usize::from(paired))) as f64;
        let y = (height - (group / cols + 1) * CELL) as f64;
        let cell = Rect::new(x, y, x + CELL as f64, y + CELL as f64);
        let inspected = cell + kurbo::Vec2::new(if paired { CELL as f64 } else { 0.0 }, 0.0);
        let mut bounds = Rect::new(0.0, metrics.descender, 0.0, metrics.ascender);
        let mut refs = Vec::new();
        for item in &drawings[range.clone()] {
            let origin = if reading {
                item.origin.to_vec2()
            } else {
                kurbo::Vec2::ZERO
            };
            bounds = bounds
                .union(item.path.bounding_box() + origin)
                .union_pt(Point::new(item.layer.width(), 0.0) + origin);
            let reference = options
                .compare_overlay
                .map(|_| {
                    read(
                        options.reference_glyph.as_deref().unwrap_or(&item.name),
                        None,
                        None,
                    )
                })
                .transpose()?;
            if let Some(r) = &reference {
                bounds = bounds.union(r.path.bounding_box() + origin);
            }
            refs.push(reference);
        }
        let scale = (332.0 / bounds.width().max(1.0)).min(306.0 / bounds.height().max(1.0));
        let base = Affine::translate((x + 34.0, y + 48.0))
            * Affine::scale(scale)
            * Affine::translate((-bounds.x0, -bounds.y0));
        let translate = Affine::translate((inspected.x0 - cell.x0, 0.0));
        let caption = drawings[range.clone()]
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        page.label(&caption, Point::new(inspected.x0 + 12.0, y + 12.0), 13.0);
        if paired {
            page.label(
                options.reference_glyph.as_deref().unwrap_or("Foreground"),
                Point::new(x + 12.0, y + 12.0),
                13.0,
            );
        }
        for (drawing, reference) in drawings[range].iter().zip(refs) {
            let affine = if reading {
                base * Affine::translate(drawing.origin.to_vec2())
            } else {
                base
            };
            let current = translate * affine;
            if options.annotate.contains(&Annotation::Underlay)
                && let Some(layer_image) = drawing.layer.image()
                && let Some(bytes) = project.document_source_image(source, layer_image.file_name())
            {
                use base64::Engine as _;

                let image_to_scene = current * layer_image.transform();
                underlays.push(json!({
                    "cell": [inspected.x0, inspected.y0, inspected.x1, inspected.y1],
                    "image_to_scene": image_to_scene.as_coeffs(),
                    "bytes_base64": base64::engine::general_purpose::STANDARD.encode(bytes.as_ref()),
                }));
            }
            let ink = if options.compare_overlay.is_some() {
                proof::CURRENT
            } else {
                proof::GLYPH
            };
            if let Some(r) = &reference {
                page.path(affine * r.path.clone(), proof::REFERENCE);
                if options.annotate.contains(&Annotation::Curvature)
                    && (paired || page.comb_reference.is_none())
                {
                    page.comb(&curve::cubics_from_layer(r.layer), affine, cell, paired);
                }
            }
            page.path(current * drawing.path.clone(), ink);
            if let Some(r) = reference.filter(|_| !paired)
                && !r.path.is_empty()
                && !drawing.path.is_empty()
            {
                let overlap = linesweeper::binary_op(
                    &r.path,
                    &drawing.path,
                    linesweeper::FillRule::NonZero,
                    linesweeper::BinaryOp::Intersection,
                )
                .map_err(|e| format!("could not compare outlines: {e:?}"))?;
                let mut common = BezPath::new();
                for contour in overlap.contours() {
                    common.extend(contour.path.elements().iter().copied());
                }
                page.path(current * common, proof::COMMON);
            }
            page.overlays(drawing, current, inspected, metrics, options)?;
            transforms.push(current);
        }
    }
    if options.annotate.contains(&Annotation::Collisions) {
        let mut config = collisions::CollisionOptions::for_units_per_em(metrics.units_per_em);
        config.dot_to_own_body = true;
        config.mark_to_own_base = true;
        let placed = drawings
            .iter()
            .map(|d| collisions::PlacedGlyph {
                key: (),
                outline: &d.path,
                origin: d.origin,
                cluster: d.cluster,
                is_mark: d.mark,
            })
            .collect::<Vec<_>>();
        for contact in collisions::find_collisions(&placed, &config) {
            for (i, point) in [
                (contact.first, contact.points[0]),
                (contact.second, contact.points[1]),
            ] {
                let at = transforms[i] * (point - drawings[i].origin.to_vec2());
                let ring = Circle::new(at, 7.0);
                page.path(
                    stroke(
                        ring.path_elements(0.1),
                        &Stroke::new(2.0),
                        &kurbo::StrokeOpts::default(),
                        0.1,
                    ),
                    proof::CONTACT,
                );
            }
        }
    }
    if page.paths.len() > 4096 || page.labels.len() > 512 {
        return Err("proof exceeds the renderer limit; request fewer glyphs or annotations".into());
    }
    let mut result =
        json!({"version":1,"width":width,"height":height,"paths":page.paths,"labels":page.labels});
    if !underlays.is_empty() {
        result["underlays"] = Value::Array(underlays);
    }
    Ok(result)
}

fn read_drawing<'a>(
    project: &'a Project,
    source: SourceId,
    default: &LayerId,
    name: &str,
    layer: Option<&str>,
    experiment: Option<&'a Experiment>,
) -> Result<Drawing<'a>, String> {
    let (layer, path) = if let Some(experiment) = experiment {
        let (id, view) = experiment
            .selected_layer(name, layer)
            .ok_or_else(|| format!("no glyph {name} in requested experiment layer"))?;
        (
            view,
            experiment
                .layer_path(name, &id)
                .map_err(|e| e.to_string())?,
        )
    } else {
        let id = layer.map_or_else(
            || default.clone(),
            |name| LayerId {
                source,
                name: name.to_owned(),
            },
        );
        let view = project
            .document_layer(name, &id)
            .ok_or_else(|| format!("no glyph {name} in layer {}", id.name))?;
        (
            view,
            project
                .document_layer_path(&GlyphLayerAddress {
                    glyph: name.to_owned(),
                    layer: id,
                })
                .map_err(|e| e.to_string())?,
        )
    };
    let mark = layer
        .codepoints()
        .any(|c| GlyphCategory::from_codepoint(c) == GlyphCategory::Mark);
    Ok(Drawing {
        name: name.into(),
        layer,
        path,
        origin: Point::ORIGIN,
        cluster: 0,
        mark,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_proofs_draw_both_combs_at_the_reference_scale() {
        let project = Project::load(&crate::testing::fonts::regular_ufo()).unwrap();
        let source = project.source_id(0).unwrap();
        let picture = scene(
            &project,
            source,
            None,
            None,
            Subject::Glyphs(&["O".into()]),
            &VisionOptions {
                annotate: vec![Annotation::Curvature],
                compare_overlay: Some(Comparison::SideBySide),
                reference_glyph: Some("O".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let paths = picture["paths"].as_array().unwrap();
        assert_eq!(
            paths
                .iter()
                .filter(|p| p["color"] == json!([18, 141, 90]))
                .count(),
            2
        );
        let mut page = Page {
            comb_reference: None,
            widths: None,
            paths: vec![],
            labels: vec![],
            occupied: vec![],
        };
        let mut curves = curve::cubics_from_layer(
            project
                .document_layer(
                    "O",
                    &project.document_source(source).unwrap().default_layer(),
                )
                .unwrap(),
        );
        page.comb(&curves, Affine::IDENTITY, Rect::ZERO, false);
        let reference = page.comb_reference.unwrap();
        curves.truncate(1);
        assert_ne!(curve::CurvatureProfile::new(&curves).reference(), reference);
        page.comb(&curves, Affine::IDENTITY, Rect::ZERO, false);
        assert_eq!(page.comb_reference, Some(reference));
    }

    #[test]
    fn proof_lenses_share_the_default_width_and_reject_mixed_quantities() {
        let project = Project::load(&crate::testing::fonts::regular_ufo()).unwrap();
        let source = project.source_id(0).unwrap();
        let make = |annotate| {
            scene(
                &project,
                source,
                None,
                None,
                Subject::Glyphs(&["H".into()]),
                &VisionOptions {
                    annotate,
                    ..Default::default()
                },
            )
        };
        let width = make(vec![Annotation::StrokeWidth]).unwrap();
        assert_eq!(width, make(vec![Annotation::Thickness]).unwrap());
        let ink = make(vec![Annotation::InkThickness]).unwrap();
        let colors = load_theme_checked("gray").unwrap().width_colors();
        for c in [colors.unpaired, colors.hatch] {
            let has_color = |scene: &Value| {
                scene["paths"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["color"] == json!([c.r, c.g, c.b]))
            };
            assert!(has_color(&width));
            assert!(!has_color(&ink));
        }
        assert!(make(vec![Annotation::InkThickness, Annotation::Thickness]).is_err());
    }

    #[test]
    fn point_ids_onion_skin_and_contact_sheet_render_repeatable_pngs() {
        let project = Project::load(&crate::testing::fonts::regular_ufo()).unwrap();
        let source = project.source_id(0).unwrap();
        let glyphs = vec!["A".into(), "H".into()];
        let options = [
            VisionOptions {
                annotate: vec![Annotation::Points],
                ..Default::default()
            },
            VisionOptions {
                compare_overlay: Some(Comparison::OnionSkin),
                reference_glyph: Some("H".into()),
                ..Default::default()
            },
            VisionOptions {
                contact_sheet: true,
                ..Default::default()
            },
        ];
        let mut previous = Vec::new();
        for options in options {
            let make = || {
                scene(
                    &project,
                    source,
                    None,
                    None,
                    Subject::Glyphs(&glyphs),
                    &options,
                )
                .unwrap()
            };
            let scene = make();
            if options.annotate.contains(&Annotation::Points) {
                let geometry =
                    crate::analysis::glyph::read_project_glyph(&project, source, "A", None);
                for point in geometry["contours"][0].as_array().unwrap() {
                    assert!(
                        scene["labels"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|label| label["text"] == point["id"])
                    );
                }
            }
            let png = crate::formats::designbot::render(&scene, false).unwrap();
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert_eq!(
                png,
                crate::formats::designbot::render(&make(), false).unwrap()
            );
            assert_ne!(png, previous);
            previous = png;
        }
    }

    #[test]
    fn underlay_annotation_renders_smooth_grayscale_with_exact_vertical_orientation() {
        let mut project = Project::load(&crate::testing::fonts::regular_ufo()).unwrap();
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();

        // Build a 20x20 RGBA test image:
        // - Top-left (u < 10, v < 10): solid black (0)
        // - Top-right (u >= 10, v < 10): smooth mid-gray (128)
        // - Bottom half (v >= 10): pure white (255)
        let mut img = image::RgbaImage::new(20, 20);
        for v in 0..20 {
            for u in 0..20 {
                let luma = if v >= 10 {
                    255
                } else if u < 10 {
                    0
                } else {
                    128
                };
                img.put_pixel(u, v, image::Rgba([luma, luma, luma, 255]));
            }
        }
        let mut png_bytes = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();

        let file_name = std::path::PathBuf::from("underlay-orientation-test.png");
        project
            .install_document_source_image(source, file_name.clone(), png_bytes)
            .unwrap();
        // Place the 20x20 image over x=[0, 600], y=[0, 700] in UFO y-up coordinates.
        let image_transform = Affine::new([30.0, 0.0, 0.0, 35.0, 0.0, 0.0]);
        let layer_image = crate::font::LayerImage::new(file_name, None, image_transform).unwrap();
        project
            .edit_document_layer("space", &layer, |draft| {
                draft.set_width(600.0)?;
                draft.set_image(Some(layer_image));
                Ok(())
            })
            .unwrap();

        let plain_scene = scene(
            &project,
            source,
            None,
            None,
            Subject::Glyphs(&["space".into()]),
            &VisionOptions {
                annotate: vec![Annotation::Metrics],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(plain_scene.get("underlays").is_none());

        let underlay_scene = scene(
            &project,
            source,
            None,
            None,
            Subject::Glyphs(&["space".into()]),
            &VisionOptions {
                annotate: vec![Annotation::Underlay],
                ..Default::default()
            },
        )
        .unwrap();
        let underlays = underlay_scene["underlays"].as_array().unwrap();
        assert_eq!(underlays.len(), 1);
        let coeffs: [f64; 6] = underlays[0]["image_to_scene"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_f64().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let image_to_scene = Affine::new(coeffs);

        let png = crate::formats::designbot::render(&underlay_scene, false).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(
            png,
            crate::formats::designbot::render(&underlay_scene, false).unwrap(),
            "underlay proofs must be deterministic"
        );

        let rendered = image::load_from_memory(&png).unwrap().to_rgba8();
        let scene_h = underlay_scene["height"].as_f64().unwrap();
        let sample_at_ufo = |ix: f64, iy: f64| {
            let scene_pt = image_to_scene * Point::new(ix, iy);
            let px = scene_pt.x.floor() as u32;
            let py = (scene_h - scene_pt.y).floor() as u32;
            let [r, g, b, _] = rendered.get_pixel(px, py).0;
            (u16::from(r) + u16::from(g) + u16::from(b)) / 3
        };
        // In UFO image coordinates (y-up): iy=15 is in the TOP half (v=5), iy=5 is in the BOTTOM half (v=15).
        let top_left = sample_at_ufo(5.0, 15.0);
        let top_right = sample_at_ufo(15.0, 15.0);
        let bottom = sample_at_ufo(5.0, 5.0);

        assert!(
            top_left < top_right && top_right < bottom,
            "expected smooth grayscale top_left ({top_left}) < top_right ({top_right}) < bottom ({bottom})"
        );
        assert!(
            (140..=165).contains(&top_left),
            "black scan ink should map to ~150 gray, got {top_left}"
        );
        assert!(
            (190..=215).contains(&top_right),
            "mid-gray scan ink should stay smooth mid-gray (~203), got {top_right}"
        );
        assert!(
            bottom >= 245,
            "white scan paper should remain near-white, got {bottom}"
        );
    }
}
