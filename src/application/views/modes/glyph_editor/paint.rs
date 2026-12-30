// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The paint pass of the editor widget, from the canvas background to the metrics card.

use runebender::analysis::curve::CombSample;

use super::tools::label::LabelDrag;
use super::*;
use crate::application::design::point_marker::{self, PointKind};

impl EditorWidget {
    /// The other parts' outlines, handles and points, for View > Components.
    ///
    /// They use the open glyph's markers without the grid window or start arrows, so the
    /// glyph being edited stays the most detailed thing on the canvas.
    fn paint_part_points(&self, painter: &mut Painter<'_>, sort_affine: Affine) {
        let pal = &self.palette;
        let widths = point_marker::widths(self.session.viewport.zoom);
        for part in self
            .session
            .parts
            .iter()
            .filter(|part| part.owner != PartOwner::Fixed)
        {
            painter
                .stroke(
                    &(sort_affine * part.outline.clone()),
                    &Stroke::new(pal.stroke),
                    pal.role("pathStroke"),
                )
                .draw();
            for line in &part.handles {
                point_marker::paint_handle(painter, pal, sort_affine * *line);
            }
            for point in &part.points {
                let kind = PointKind::of(point.on_curve, point.smooth);
                let ink = kind.ink(pal, false, pal.canvas);
                let shape = point_marker_shape(
                    sort_affine * point.point,
                    kind.radius() * widths.scale,
                    kind.is_square(),
                );
                point_marker::paint(painter, &shape, ink, point_marker::halo(pal), widths);
            }
        }
    }

    /// Paint the canvas.
    /// [`Widget::paint`] calls this.
    /// Each step paints one layer over the steps before it.
    pub(super) fn paint_canvas(&mut self, painter: &mut Painter<'_>) {
        self.heat.get_mut().begin_frame();
        let pal = self.palette.clone();
        let ground = if self.preview_mode {
            pal.canvas
        } else {
            pal.edit_canvas
        };
        painter.fill_rect(self.size.to_rect(), ground);

        // Holding Space is both the temporary Hand tool and the standard font
        // editor preview: show the filled design without nodes, handles, grid,
        // metrics, analyses, underlays, or other editing chrome. GPUI and Web
        // use this same press/release lifecycle, so panning never changes the
        // persistent tool and releasing Space restores the normal drawing.
        if self.preview_mode {
            self.paint_preview(painter, &pal);
            return;
        }

        if self.tool == Tool::Interpolation {
            self.paint_interpolation(painter);
            return;
        }

        // A text composition outlives the Text tool. With Text active every
        // sort is a fill and the caret is visible; with an outline tool the
        // active sort is omitted here and the editable glyph chrome below is
        // drawn at that sort's origin. This is the GPUI/Web state model.
        if let Some(text) = &self.text
            && !self.paint_text_line(painter, &pal, text)
        {
            return;
        }

        let affine = self.glyph_affine();
        self.paint_underlay(painter, &pal, affine);
        self.paint_layer_ghosts(painter, &pal, affine);
        self.paint_design_grid(painter, &pal, affine, 1.0);
        self.paint_metric_frame(painter, &pal);
        self.paint_guidelines(painter, &pal);

        // Editing affordances only render on a master. Off a master the view
        // shows the read-only interpolated instance instead (web/Glyphs
        // behavior): swap the outline, don't ghost it behind an editable one.
        let ink_bounds = if self.interp.is_none() {
            self.paint_composite_parts(painter, &pal, affine);
            let bounds = self.paint_outline(painter, &pal, affine);
            self.paint_points(painter, &pal, affine);
            self.paint_pen_previews(painter, &pal, affine);
            self.paint_anchors(painter, &pal, affine);
            bounds
        } else if let Some(interp) = &self.interp {
            self.paint_instance(painter, &pal, affine, interp);
            None
        } else {
            None
        };
        self.paint_tool_overlays(painter, &pal, affine);
        self.paint_metrics(painter, ink_bounds);
    }

    /// Paint the filled design alone, for the preview that Space shows.
    fn paint_preview(&self, painter: &mut Painter<'_>, pal: &Palette) {
        let view_affine = self.session.viewport.affine();
        if let Some(data) = &self.hoi {
            painter
                .fill(&*data.preview, pal.editor_ink())
                .transform(view_affine)
                .draw();
        } else if let Some(text) = &self.text {
            for sort in text.placed() {
                painter
                    .fill(&*sort.outline, pal.editor_ink())
                    .transform(view_affine * Affine::translate(sort.origin.to_vec2()))
                    .draw();
            }
        } else if let Some(interp) = &self.interp {
            painter
                .fill(&*interp.outline, pal.editor_ink())
                .transform(view_affine)
                .draw();
        } else {
            painter
                .fill(self.session.outline(), pal.editor_ink())
                .transform(view_affine)
                .draw();
            if !self.session.components.elements().is_empty() {
                painter
                    .fill(&self.session.components, pal.editor_ink())
                    .transform(view_affine)
                    .draw();
            }
        }
    }

    /// Paint the sorts, metric marks and caret of the text composition.
    /// Returns whether the editable glyph chrome is painted after it, at the active sort.
    fn paint_text_line(
        &self,
        painter: &mut Painter<'_>,
        pal: &Palette,
        text: &crate::application::controller::features::text::TextState,
    ) -> bool {
        let view_affine = self.session.viewport.affine();
        let m = &self.session.metrics;
        let ink = pal.editor_ink();
        let sort_top = m.upm.max(m.ascender);
        let sort_bottom = m.descender;
        let sort_height_px = ((sort_top - sort_bottom) * self.session.viewport.zoom).abs();
        let mark = (sort_height_px * 0.05).clamp(1.5, 24.0);
        let metric_ys = text_sort_metric_ys(m);
        let placed = text.placed();
        let sort_box = |sort: &crate::application::controller::features::text::PlacedSort| {
            let bounds = sort.vertical_cell.unwrap_or_else(|| {
                Rect::new(
                    sort.origin.x,
                    sort_bottom + sort.origin.y,
                    sort.origin.x + sort.nominal_width,
                    sort_top + sort.origin.y,
                )
            });
            view_affine.transform_rect_bbox(bounds)
        };
        let vertical = text.buffer.is_vertical();
        let rule = Stroke::new(DesignStroke::Hairline.px());
        let fixed_scale =
            self.view.thickness && self.interp.is_none() && self.view.thickness_reference.is_some();
        for sort in &placed {
            let box_ = sort_box(sort);
            let kern_target = match self.drag {
                Drag::Kern { grabbed, .. } => Some(grabbed),
                Drag::None if self.tool == Tool::Text && self.kern_alt_down => {
                    self.kern_hover.as_ref().map(|(index, _)| *index)
                }
                _ => None,
            };
            if kern_target == Some(sort.index) {
                painter
                    .fill(box_, pal.mark("orange").unwrap_or(pal.role("selection")))
                    .draw();
                painter.stroke(box_, &rule, pal.outline).draw();
            } else if self.tool == Tool::Text && sort.selected {
                painter
                    .fill(
                        box_,
                        pal.role("selection").with_alpha(pal.opacity.sort_selection),
                    )
                    .draw();
            }
        }
        // Paint every background before any glyph ink, including overhangs.
        for sort in placed.iter().filter(|_| !vertical) {
            let box_ = sort_box(sort);
            if sort.spacing_before.abs() >= 0.5 {
                let x = (view_affine
                    * Point::new(sort.origin.x - sort.spacing_before, sort.origin.y))
                .x;
                let band = Rect::from_points(Point::new(x, box_.y0), Point::new(box_.x0, box_.y1));
                let hue = if sort.spacing_before < 0.0 {
                    "purple"
                } else {
                    "pink"
                };
                painter
                    .fill(
                        band,
                        pal.mark(hue)
                            .unwrap_or(ink)
                            .with_alpha(pal.opacity.underlay),
                    )
                    .draw();
                let suffix = if sort.kern_exception { "!" } else { "" };
                let label = format!("{:+.0}{suffix}", sort.spacing_before);
                let label_ink = if sort.kern_exception {
                    pal.role("warning")
                } else {
                    pal.text
                };
                let body_size = pal.typography.body_size;
                if band.width() >= text_label::width(&label, body_size) + 4.0 {
                    text_label::draw(
                        painter,
                        Point::new(band.center().x, band.y0 + f64::from(body_size)),
                        &label,
                        body_size,
                        label_ink,
                        Anchor::Middle,
                    );
                } else if self.tool == Tool::Text && mark >= 2.0 {
                    let caption_size = pal.typography.caption_size;
                    text_label::draw(
                        painter,
                        Point::new(band.center().x, band.y0 + f64::from(caption_size)),
                        &label,
                        caption_size,
                        label_ink,
                        Anchor::Middle,
                    );
                }
            }
            if mark >= 3.0 && !sort.active {
                let quiet = pal.role("metricQuiet");
                for x in [box_.x0, box_.x1] {
                    painter
                        .stroke(Line::new((x, box_.y0), (x, box_.y1)), &rule, quiet)
                        .draw();
                }
                for &y in &metric_ys {
                    let sy = (view_affine * Point::new(sort.origin.x, sort.origin.y + y)).y;
                    painter
                        .stroke(Line::new((box_.x0, sy), (box_.x1, sy)), &rule, quiet)
                        .draw();
                }
            }
        }
        let hover = self.proof_hover.filter(|_| {
            self.tool == Tool::Text
                && matches!(self.drag, Drag::None)
                && !self.kern_alt_down
                && self.interp.is_none()
                && text.preedit.is_empty()
        });
        for sort in &placed {
            if !sort.active || self.tool == Tool::Text {
                let affine = view_affine * Affine::translate(sort.origin.to_vec2());
                let hovered = hover == Some((sort.index, sort.cluster_glyph));
                let fill = if hovered { pal.role("selection") } else { ink };
                painter.fill(&*sort.outline, fill).transform(affine).draw();
                if fixed_scale && !hovered {
                    let _ = self.paint_heat(painter, &sort.outline, affine, false);
                }
            }
        }
        if self.tool == Tool::Text && placed.len() > 1 {
            self.paint_text_mark_collisions(painter, pal, view_affine, &placed, &text.buffer);
        }
        // Draw crosses over every sort's quiet rules, including shared
        // boundaries. Only the Text tool draws marks on the active sort.
        if mark >= 3.0 && !vertical {
            for sort in placed.iter().filter(|sort| !sort.active).chain(
                placed
                    .iter()
                    .filter(|sort| sort.active && self.tool == Tool::Text),
            ) {
                let x0 = (view_affine * sort.origin).x;
                let x1 =
                    (view_affine * Point::new(sort.origin.x + sort.nominal_width, sort.origin.y)).x;
                let ys = metric_ys
                    .iter()
                    .map(|&y| (view_affine * Point::new(sort.origin.x, sort.origin.y + y)).y);
                let top = (view_affine * Point::new(0.0, sort.origin.y + sort_top)).y;
                let bottom = (view_affine * Point::new(0.0, sort.origin.y + sort_bottom)).y;
                paint_metric_crosses(painter, [x0, x1], [top, bottom], ys, mark, pal.outline);
            }
        }
        if self.tool == Tool::Text && self.cursor_visible && !matches!(self.drag, Drag::Kern { .. })
        {
            // The caret follows GPUI and Web: a full sort-height rule with
            // inward triangular caps scaled from its on-screen height. It
            // uses the same single outline stroke as the sort corners.
            let caret = text.caret();
            let cursor = pal.role("textCursor");
            if vertical {
                let half_width = text.line_height * 0.5;
                let left = view_affine * Point::new(caret.x - half_width, caret.y);
                let right = view_affine * Point::new(caret.x + half_width, caret.y);
                painter.stroke(Line::new(left, right), &rule, cursor).draw();
                self.paint_metrics(painter, None);
                return false;
            }
            let top = view_affine * Point::new(caret.x, caret.y + sort_top);
            let bottom = view_affine * Point::new(caret.x, caret.y + sort_bottom);
            painter
                .stroke(
                    Line::new(top, bottom),
                    &Stroke::new(DesignStroke::Hairline.px()),
                    cursor,
                )
                .draw();
            let triangle_width = (sort_height_px * TEXT_CURSOR_CAP_FRACTION)
                .clamp(TEXT_CURSOR_CAP_MIN, TEXT_CURSOR_CAP_MAX);
            let triangle_height = triangle_width * (2.0 / 3.0);
            let mut top_cap = kurbo::BezPath::new();
            top_cap.move_to((top.x - triangle_width / 2.0, top.y));
            top_cap.line_to((top.x + triangle_width / 2.0, top.y));
            top_cap.line_to((top.x, top.y + triangle_height));
            top_cap.close_path();
            painter.fill(&top_cap, cursor).draw();
            let mut bottom_cap = kurbo::BezPath::new();
            bottom_cap.move_to((bottom.x - triangle_width / 2.0, bottom.y));
            bottom_cap.line_to((bottom.x + triangle_width / 2.0, bottom.y));
            bottom_cap.line_to((bottom.x, bottom.y - triangle_height));
            bottom_cap.close_path();
            painter.fill(&bottom_cap, cursor).draw();

            self.paint_metrics(painter, None);
            return false;
        }
        if self.tool == Tool::Text {
            self.paint_metrics(painter, None);
            return false;
        }
        text.active_origin().is_some()
    }

    /// Paint the layer picture, the reference glyph, the background layer and the proposals under the glyph.
    fn paint_underlay(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        // Underlay, drawn first so everything else sits on top of it. The
        // reference glyph is a quiet fill (it is a shape to match), the
        // background layer is a quiet outline (it is a trace to follow).
        if let Some(image) = &self.underlay.image {
            let height = f64::from(image.data.height);
            let to_glyph = self.image_preview.map_or(image.to_glyph, |transform| {
                transform * Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, height])
            });
            painter.draw_image(&image.data, affine * to_glyph);
            if self.session.image_selected
                && let Some((transform, width, height)) = self.image_frame(true)
            {
                let locked = self.session.image_locked();
                let transform = self.image_preview.unwrap_or(transform);
                let frame = affine * transform * Rect::new(0.0, 0.0, width, height).to_path(0.1);
                // A locked picture shows that it is selected, but offers no handles.
                let selection = if locked {
                    pal.text_muted
                } else {
                    pal.role("selection")
                };
                painter
                    .stroke(&frame, &Stroke::new(pal.stroke), selection)
                    .draw();
                for (corner, _) in Self::image_corners(transform, width, height)
                    .into_iter()
                    .filter(|_| !locked)
                {
                    let at = affine * corner;
                    painter
                        .fill(Rect::from_center_size(at, (7.0, 7.0)), pal.canvas)
                        .draw();
                    painter
                        .stroke(
                            Rect::from_center_size(at, (7.0, 7.0)),
                            &Stroke::new(pal.stroke),
                            selection,
                        )
                        .draw();
                }
            }
        }
        if let Some(reference) = &self.underlay.reference {
            painter
                .fill(
                    &**reference,
                    pal.text_muted.with_alpha(pal.opacity.reference),
                )
                .transform(affine)
                .draw();
        }
        if let Some(background) = &self.underlay.background {
            painter
                .stroke(
                    &(affine * (**background).clone()),
                    &Stroke::new(pal.stroke),
                    pal.text_muted.with_alpha(pal.opacity.preview_ground),
                )
                .draw();
        }
        for mark in &self.underlay.mark_cloud {
            painter
                .fill(
                    &**mark,
                    pal.role("component").with_alpha(pal.opacity.faint_overlay),
                )
                .transform(affine)
                .draw();
        }
        if let Some(proposal) = &self.underlay.proposal {
            let path = affine * (**proposal).clone();
            painter
                .fill(&path, pal.role("warning").with_alpha(pal.opacity.proposal))
                .draw();
            painter
                .stroke(
                    &path,
                    &Stroke::new(crate::application::design::areas::editor::INSTANCE_RULE),
                    pal.role("warning").with_alpha(pal.opacity.preview_line),
                )
                .draw();
        }
        if let Some(candidate) = &self.underlay.brush_candidate {
            let path = affine * (**candidate).clone();
            painter
                .fill(&path, pal.role("warning").with_alpha(pal.opacity.ghost))
                .draw();
            painter
                .stroke(
                    &path,
                    &Stroke::new(pal.stroke_emphasis),
                    pal.role("warning"),
                )
                .draw();
        }
        if let Some(preview) = &self.underlay.offset_preview {
            let path = affine * (**preview).clone();
            painter
                .fill(&path, pal.role("accent").with_alpha(pal.opacity.underlay))
                .draw();
            painter
                .stroke(
                    &path,
                    &Stroke::new(pal.stroke_emphasis).with_dashes(0.0, [5.0, 4.0]),
                    pal.role("accent"),
                )
                .draw();
        }
    }

    /// Paint the outlines of the other layers and masters whose eye is on.
    fn paint_layer_ghosts(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        // Other layers and masters whose eye is on, as outlines behind the edited layer.
        for ghost in self.ghosts.iter() {
            painter
                .stroke(
                    &(affine * (**ghost).clone()),
                    &Stroke::new(pal.stroke),
                    pal.layer_outline(),
                )
                .draw();
        }
        let radius = POINT_CURVE_RADIUS
            * point_marker::widths(self.session.viewport.zoom).scale
            * ANCHOR_DIAMOND_SCALE;
        for anchor in &self.underlay.comparison_anchors {
            painter
                .stroke(
                    anchor_diamond(affine * *anchor, radius),
                    &Stroke::new(pal.stroke),
                    pal.layer_outline(),
                )
                .draw();
        }
    }

    /// Paint the design grid, as dots or lines according to View > Grid.
    pub(super) fn paint_design_grid(
        &self,
        painter: &mut Painter<'_>,
        pal: &Palette,
        affine: Affine,
        strength: f64,
    ) {
        // 8-unit intersection once the zoom passes 0.6x, and a finer
        // 2-unit dot past 8x. Dot sizes share the point-marker scale,
        // keeping the colored space inside markers proportional at every zoom.
        let zoom = self.session.viewport.zoom;
        let (mid, close) = grid_alphas(zoom, self.view.grid_lines);
        if mid > 0.0 {
            let inv = affine.inverse();
            let a = inv * Point::new(0.0, 0.0);
            let b = inv * Point::new(self.size.width, self.size.height);
            let (min_x, max_x) = (a.x.min(b.x), a.x.max(b.x));
            let (min_y, max_y) = (a.y.min(b.y), a.y.max(b.y));
            let mut level = |spacing: f64, skip_every: i64, size: f64, alpha: f64| {
                let mut marks = kurbo::BezPath::new();
                let (iy0, iy1) = (
                    grid_index((min_y / spacing).floor()),
                    grid_index((max_y / spacing).ceil()),
                );
                if self.view.grid_lines {
                    let italic_angle = self.session.metrics.italic_angle;
                    let slope = if italic_angle.abs() >= 1e-6 {
                        -italic_angle.to_radians().tan()
                    } else {
                        0.0
                    };
                    let (ext_min_x, ext_max_x) = if slope != 0.0 {
                        let s0 = min_y * slope;
                        let s1 = max_y * slope;
                        (min_x - s0.max(s1), max_x - s0.min(s1))
                    } else {
                        (min_x, max_x)
                    };
                    let (gx0, gx1) = (
                        grid_index((ext_min_x / spacing).floor()),
                        grid_index((ext_max_x / spacing).ceil()),
                    );
                    for ix in gx0..=gx1 {
                        if skip_every == 0 || ix % skip_every != 0 {
                            let x_base = ix as f64 * spacing;
                            if slope != 0.0 {
                                let p0 = affine * Point::new(x_base + min_y * slope, min_y);
                                let p1 = affine * Point::new(x_base + max_y * slope, max_y);
                                marks.move_to(p0);
                                marks.line_to(p1);
                            } else {
                                let x = (affine * Point::new(x_base, 0.0)).x;
                                marks.move_to(Point::new(x, 0.0));
                                marks.line_to(Point::new(x, self.size.height));
                            }
                        }
                    }
                    for iy in iy0..=iy1 {
                        if skip_every == 0 || iy % skip_every != 0 {
                            let y = (affine * Point::new(0.0, iy as f64 * spacing)).y;
                            marks.move_to(Point::new(0.0, y));
                            marks.line_to(Point::new(self.size.width, y));
                        }
                    }
                }
                let color = pal
                    .role("designGridCoarse")
                    .with_alpha(crate::application::views::render::px32(alpha * strength));
                if self.view.grid_lines {
                    painter
                        .stroke(
                            &marks,
                            &Stroke::new(crate::application::design::areas::editor::GRID_RULE),
                            color,
                        )
                        .draw();
                    return;
                }
                // The dots are periodic, so at normal/medium zooms paint one repeating
                // supersampled tile instead of submitting tens of thousands of cubic curves
                // to Vello on every drag frame. At extreme zooms, fall back to a cached path.
                let [scale_x, _, _, scale_y, origin_x, origin_y] = affine.as_coeffs();
                let (period_x, period_y) = (spacing * scale_x.abs(), spacing * scale_y.abs());
                let rgba = color.to_rgba8();
                let color_key = [rgba.r, rgba.g, rgba.b, rgba.a];
                let tile_key = (
                    period_x.to_bits(),
                    period_y.to_bits(),
                    size.to_bits(),
                    skip_every,
                    color_key,
                );
                let mut cache = self.grid_dots.borrow_mut();
                let slot = &mut cache[usize::from(skip_every > 0)];
                let tile_hit = matches!(
                    slot.as_ref(),
                    Some(GridDotsCache::Tile { key, .. }) if *key == tile_key
                );
                if !tile_hit
                    && let Some((image, sx, sy)) =
                        grid_dots_tile(period_x, period_y, size, skip_every, color)
                {
                    *slot = Some(GridDotsCache::Tile {
                        key: tile_key,
                        image,
                        scale_x: sx,
                        scale_y: sy,
                    });
                }
                if let Some(GridDotsCache::Tile {
                    key,
                    image,
                    scale_x: sx,
                    scale_y: sy,
                }) = slot.as_ref()
                    && *key == tile_key
                {
                    let brush = masonry::peniko::ImageBrush::new(image.clone())
                        .with_extend(masonry::peniko::Extend::Repeat);
                    let brush_transform = Affine::translate((
                        origin_x - 0.5 * period_x,
                        origin_y - 0.5 * period_y,
                    )) * Affine::scale_non_uniform(*sx, *sy);
                    painter
                        .fill(self.size.to_rect(), &brush)
                        .brush_transform(Some(brush_transform))
                        .draw();
                    return;
                }
                let path_key = (
                    period_x.to_bits(),
                    period_y.to_bits(),
                    size.to_bits(),
                    self.size.width.to_bits(),
                    self.size.height.to_bits(),
                    skip_every,
                );
                let path_hit = matches!(
                    slot.as_ref(),
                    Some(GridDotsCache::Path { key, .. }) if *key == path_key
                );
                if !path_hit {
                    let field = grid_dots_field(
                        period_x,
                        period_y,
                        size,
                        self.size.width,
                        self.size.height,
                        skip_every,
                    );
                    *slot = Some(GridDotsCache::Path {
                        key: path_key,
                        field,
                    });
                }
                if let Some(GridDotsCache::Path { field, .. }) = slot.as_ref() {
                    let offset = (
                        grid_dots_offset(origin_x, period_x, skip_every),
                        grid_dots_offset(origin_y, period_y, skip_every),
                    );
                    painter
                        .fill(field, color)
                        .transform(Affine::translate(offset))
                        .draw();
                }
            };
            let (coarse, fine) = point_grid_dot_sizes(zoom);
            let spacing = runebender::outline::point_ops::DOT_GRID_SPACING;
            level(spacing, 0, coarse, mid);
            if close > 0.0 {
                level(spacing / 4.0, 4, fine, close);
            }
        }
    }

    /// Paint the metric lines of the active glyph frame.
    fn paint_metric_frame(&self, painter: &mut Painter<'_>, pal: &Palette) {
        let m = &self.session.metrics;
        // Inside a component, the frame is the composite's: its sort, its advance.
        let frame_affine = self.sort_affine();
        // Metrics belong to this glyph's advance, not the whole workspace.
        // Include the full em even when its top lies above the ascender.
        let frame = pal.metrics_line();
        let rule = DesignStroke::Hairline.px();
        let box_top = m.upm.max(m.ascender);
        let x0 = (frame_affine * Point::new(0.0, 0.0)).x;
        let x1 = (frame_affine * Point::new(self.session.frame_advance(), 0.0)).x;
        let levels = text_sort_metric_ys(m);
        // A neural item is not set in a box: no advance, ascender, or descender.
        // One baseline at y = 0 runs across the whole canvas as the anchor
        // between positive and negative heights.
        let neural = self.session.neural;
        if neural {
            let sy = (frame_affine * Point::new(0.0, 0.0)).y;
            painter.fill_rect(horizontal_rule_rect(0.0, self.size.width, sy, rule), frame);
        }
        let slope = if m.italic_angle.abs() >= 1e-6 {
            -m.italic_angle.to_radians().tan()
        } else {
            0.0
        };
        let advance = self.session.frame_advance();
        // Paint subtle PostScript alignment zone bands behind the metric frame.
        if !neural && !self.underlay.alignment_zones.is_empty() {
            let zone_fill = pal.metrics_line().with_alpha(pal.opacity.underlay);
            for &(lo, hi) in &self.underlay.alignment_zones {
                if slope != 0.0 {
                    let mut band = kurbo::BezPath::new();
                    band.move_to(frame_affine * Point::new(lo * slope, lo));
                    band.line_to(frame_affine * Point::new(advance + lo * slope, lo));
                    band.line_to(frame_affine * Point::new(advance + hi * slope, hi));
                    band.line_to(frame_affine * Point::new(hi * slope, hi));
                    band.close_path();
                    painter.fill(&band, zone_fill).draw();
                } else {
                    let y_top = (frame_affine * Point::new(0.0, hi)).y;
                    let y_bot = (frame_affine * Point::new(0.0, lo)).y;
                    let rect =
                        Rect::new(x0.min(x1), y_top.min(y_bot), x0.max(x1), y_top.max(y_bot));
                    painter.fill_rect(rect, zone_fill);
                }
            }
        }
        // Paint CJKV em-box and ICF (Ideographic Character Face) optical reference guides.
        if !neural && self.underlay.cjkv_em_box && advance > 0.0 && m.upm > 0.0 {
            let em_top = m.ascender;
            let em_bot = em_top - m.upm;
            let inset_x = advance * 0.06;
            let inset_y = m.upm * 0.06;
            let icf_color = pal.role("metricQuiet").with_alpha(pal.opacity.icf_guide);
            let p_tl = frame_affine * Point::new(inset_x, em_top - inset_y);
            let p_br = frame_affine * Point::new(advance - inset_x, em_bot + inset_y);
            let icf_rect = Rect::new(
                p_tl.x.min(p_br.x),
                p_tl.y.min(p_br.y),
                p_tl.x.max(p_br.x),
                p_tl.y.max(p_br.y),
            );
            painter
                .stroke(icf_rect, &Stroke::new(rule), icf_color)
                .draw();
            // Subtle em-box center crosshair axes.
            let cx = (frame_affine * Point::new(advance * 0.5, 0.0)).x;
            let cy = (frame_affine * Point::new(0.0, (em_top + em_bot) * 0.5)).y;
            let em_top_px = (frame_affine * Point::new(0.0, em_top)).y;
            let em_bot_px = (frame_affine * Point::new(0.0, em_bot)).y;
            let center_color = pal.role("metricQuiet").with_alpha(pal.opacity.underlay);
            painter.fill_rect(
                vertical_rule_rect(cx, em_top_px, em_bot_px, rule),
                center_color,
            );
            painter.fill_rect(horizontal_rule_rect(x0, x1, cy, rule), center_color);
        }
        // Paint authored CJKV vertical origin and vertical advance guides (with live drag override).
        let active_vertical = match self.drag {
            Drag::VerticalOriginLine { value } => {
                let v_adv = self.underlay.vertical_metrics.map_or(0.0, |(a, _)| a);
                Some((v_adv, Some(value)))
            }
            Drag::VerticalAdvanceLine { origin_y, value } => Some((value, Some(origin_y))),
            _ => self.underlay.vertical_metrics,
        };
        if !neural && let Some((v_adv, v_org)) = active_vertical {
            let v_color = pal.role("metricQuiet");
            let origin_y = v_org.unwrap_or(m.ascender);
            let ys = if v_adv > 0.0 {
                vec![origin_y, origin_y - v_adv]
            } else {
                vec![origin_y]
            };
            for y in ys {
                let sy = (frame_affine * Point::new(0.0, y)).y;
                painter.fill_rect(horizontal_rule_rect(x0, x1, sy, rule), v_color);
                // Small grab ticks on the frame edges indicate the line is draggable.
                let tick = 5.0;
                painter.fill_rect(
                    Rect::new(x0.min(x1) - tick, sy - 1.5, x0.min(x1), sy + 1.5),
                    v_color,
                );
                painter.fill_rect(
                    Rect::new(x0.max(x1), sy - 1.5, x0.max(x1) + tick, sy + 1.5),
                    v_color,
                );
            }
        }
        for &y in levels.iter().filter(|_| !neural) {
            let x_shift = y * slope;
            let sy = (frame_affine * Point::new(0.0, y)).y;
            let lx0 = (frame_affine * Point::new(x_shift, y)).x;
            let lx1 = (frame_affine * Point::new(advance + x_shift, y)).x;
            painter.fill_rect(horizontal_rule_rect(lx0, lx1, sy, rule), frame);
        }
        if !neural {
            if slope != 0.0 {
                let mut sides = kurbo::BezPath::new();
                for x_base in [0.0, advance] {
                    let p0 = frame_affine * Point::new(x_base + m.descender * slope, m.descender);
                    let p1 = frame_affine * Point::new(x_base + box_top * slope, box_top);
                    sides.move_to(p0);
                    sides.line_to(p1);
                }
                painter.stroke(&sides, &Stroke::new(rule), frame).draw();
            } else {
                let top = (frame_affine * Point::new(0.0, box_top)).y;
                let bottom = (frame_affine * Point::new(0.0, m.descender)).y;
                for x in [x0, x1] {
                    painter.fill_rect(vertical_rule_rect(x, top, bottom, rule), frame);
                }
            }
        }
    }

    /// Paint font-wide (global) and glyph-local UFO guidelines.
    fn paint_guidelines(&self, painter: &mut Painter<'_>, pal: &Palette) {
        if self.underlay.guidelines.is_empty() || self.session.neural {
            return;
        }
        let frame_affine = self.sort_affine();
        let rule = DesignStroke::Hairline.px();
        let extent = self.size.width.hypot(self.size.height).max(1.0);
        let global_color = pal.guideline(true);
        let local_color = pal.guideline(false);
        for guide in &self.underlay.guidelines {
            let color = if guide.is_global {
                global_color
            } else {
                local_color
            };
            match (guide.x, guide.y) {
                (None, Some(y)) => {
                    let sy = (frame_affine * Point::new(0.0, y)).y;
                    painter.fill_rect(horizontal_rule_rect(0.0, self.size.width, sy, rule), color);
                }
                (Some(x), None) => {
                    let sx = (frame_affine * Point::new(x, 0.0)).x;
                    painter.fill_rect(vertical_rule_rect(sx, 0.0, self.size.height, rule), color);
                }
                (Some(x), Some(y)) => {
                    let rad = guide.angle.to_radians();
                    let origin = frame_affine * Point::new(x, y);
                    let tip = frame_affine * Point::new(x + rad.cos(), y + rad.sin());
                    let delta = tip - origin;
                    let len = delta.hypot();
                    if len > 1e-6 {
                        let unit = delta / len;
                        let mut line = kurbo::BezPath::new();
                        line.move_to(origin - unit * extent);
                        line.line_to(origin + unit * extent);
                        painter.stroke(&line, &Stroke::new(rule), color).draw();
                        painter
                            .stroke(Circle::new(origin, 3.0), &Stroke::new(rule), color)
                            .draw();
                    }
                }
                (None, None) => {}
            }
        }
    }

    /// Paint the rest of the composite around an open component, and the components of the glyph.
    fn paint_composite_parts(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        // Inside a component, the rest of the composite sits around it: its own contours
        // in the edit fill, its other components in the component tint.
        let sort_affine = self.sort_affine();
        if self.session.host.is_some() {
            for part in self.session.parts.iter() {
                let fill = if part.owner == PartOwner::Root {
                    pal.outline_fill()
                } else {
                    pal.component_fill()
                };
                let outline = sort_affine * part.outline.clone();
                painter.fill(&outline, fill).draw();
                // The outline without its points, as the open glyph has with them.
                painter
                    .stroke(&outline, &Stroke::new(pal.stroke), pal.role("pathStroke"))
                    .draw();
            }
        }
        if !self.session.components.elements().is_empty() {
            let components = affine * self.session.components.clone();
            painter.fill(&components, pal.component_fill()).draw();
            painter
                .stroke(
                    &components,
                    &Stroke::new(pal.stroke),
                    pal.role("pathStroke"),
                )
                .draw();
            if let Some(selected) = self.session.selected_component_path() {
                painter
                    .stroke(
                        &(affine * selected.clone()),
                        &Stroke::new(pal.stroke_emphasis),
                        pal.role("selection"),
                    )
                    .draw();
            }
        }
        for corner in &self.underlay.corner_previews {
            let outline = affine * (**corner).clone();
            painter.fill(&outline, pal.component_fill()).draw();
            painter
                .stroke(&outline, &Stroke::new(pal.stroke), pal.role("pathStroke"))
                .draw();
        }
    }

    fn sync_curve_cache(&mut self) -> bool {
        let Some(layer) = self.session.current_layer() else {
            return false;
        };
        let curves = runebender::analysis::curve::cubics_from_layer(layer);
        if self.comb.curves != curves {
            self.comb.curves = curves;
            self.comb.profile_current = false;
            self.comb.continuity_current = false;
        }
        true
    }

    #[cfg(test)]
    pub(super) fn comb_samples(&mut self) -> Vec<Vec<CombSample>> {
        self.comb_samples_in(None)
    }

    fn comb_samples_in(&mut self, visible: Option<Rect>) -> Vec<Vec<CombSample>> {
        if !self.sync_curve_cache() {
            return Vec::new();
        }
        if !self.comb.profile_current {
            self.comb.profile.update(&self.comb.curves);
            self.comb.profile_current = true;
        }
        let profile = &self.comb.profile;
        // Keep the scale steady through a drag, even if its peak moves.
        let reference = self.comb.reference.unwrap_or_else(|| profile.reference());
        if reference > 0. {
            self.comb.reference = Some(reference);
        }
        profile.comb_in_rect(
            self.session.viewport.zoom,
            reference,
            false,
            self.view.comb_flipped,
            visible,
        )
    }

    /// Draw above the ink and heat field so both sides remain visible.
    fn paint_curvature_comb(&mut self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        if self.view.comb {
            let visible = (self.size.width > 0.0 && self.size.height > 0.0)
                .then(|| affine.inverse().transform_rect_bbox(self.size.to_rect()));
            let strips = self.comb_samples_in(visible);
            let Some(maxk) = self.comb.reference else {
                return;
            };
            // Quantize the comb fill ramp into 32 color buckets so Vello draws at most 32
            // batched fill paths instead of 1,400+ individual quad paths per frame.
            const BUCKETS: usize = 32;
            let mut buckets: [Option<kurbo::BezPath>; BUCKETS] = [const { None }; BUCKETS];
            // Follow the tooth tips within each strip. The glyph outline supplies the base.
            let mut edges = kurbo::BezPath::new();
            for strip in strips {
                let Some(first) = strip.first() else {
                    continue;
                };
                edges.move_to(affine * first.outer);
                for pair in strip.windows(2) {
                    let k = (pair[0].kappa.abs() + pair[1].kappa.abs()) * 0.5 / maxk;
                    // Reserve pink for peaks and spread the lower half across blue.
                    let t = (k * k).clamp(0.0, 1.0);
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "t is clamped to [0.0, 1.0] and scaled into 0..BUCKETS"
                    )]
                    let bucket = ((t * (BUCKETS - 1) as f64).round() as usize).min(BUCKETS - 1);
                    let path = buckets[bucket].get_or_insert_with(kurbo::BezPath::new);
                    let on0 = affine * pair[0].on;
                    let on1 = affine * pair[1].on;
                    let out1 = affine * pair[1].outer;
                    let out0 = affine * pair[0].outer;
                    path.move_to(on0);
                    path.line_to(on1);
                    path.line_to(out1);
                    path.line_to(out0);
                    path.close_path();
                    edges.line_to(out1);
                }
                for sample in strip {
                    edges.move_to(affine * sample.on);
                    edges.line_to(affine * sample.outer);
                }
            }
            for (index, bucket) in buckets.into_iter().enumerate() {
                if let Some(path) = bucket {
                    let t = index as f64 / (BUCKETS - 1) as f64;
                    painter.fill(&path, pal.comb_fill(t)).draw();
                }
            }
            painter
                .stroke(&edges, &Stroke::new(pal.stroke), pal.comb_keyline())
                .draw();
        }
    }

    /// Paint the editable outline: its fill, the thickness field and its stroke.
    /// Returns the combined design-space ink bounds for the floating metrics card.
    fn paint_outline(
        &mut self,
        painter: &mut Painter<'_>,
        pal: &Palette,
        affine: Affine,
    ) -> Option<Rect> {
        let ink_model = self.session.outline();
        let mut ink_bounds = (!ink_model.elements().is_empty()).then(|| ink_model.bounding_box());
        if !self.session.components.elements().is_empty() {
            let comp_bounds = self.session.components.bounding_box();
            ink_bounds = Some(match ink_bounds {
                Some(bounds) => bounds.union(comp_bounds),
                None => comp_bounds,
            });
        }
        // An open component keeps its tint, so it still reads as a component.
        let fill = if self.session.host.is_some() {
            pal.component_fill()
        } else {
            pal.outline_fill()
        };
        painter.fill(&ink_model, fill).transform(affine).draw();
        let probe = if self.view.thickness && self.interp.is_none() {
            let mut ink = ink_model.clone();
            ink.extend(self.session.components.elements().iter().copied());
            self.paint_heat(painter, &ink, affine, true)
        } else {
            None
        };
        self.paint_curvature_comb(painter, pal, affine);
        let outline = affine * ink_model;
        if self.session.has_live_strokes() {
            // Paint live stroke-expanded contours in the derived-geometry color so they
            // stay visually distinct from the real editable contours and centerlines.
            painter
                .stroke(&outline, &Stroke::new(pal.stroke), pal.role("component"))
                .draw();
            let editable = affine * self.session.raw_outline();
            painter
                .stroke(&editable, &Stroke::new(pal.stroke), pal.role("pathStroke"))
                .draw();
        } else {
            painter
                .stroke(&outline, &Stroke::new(pal.stroke), pal.role("pathStroke"))
                .draw();
        }
        // Keep both ends of a measurement above the comb and below editable points.
        if let Some(map) = probe {
            self.paint_width_guides(painter, affine, &map);
        }
        if self.tool == Tool::Select
            && self.session.selection.len() >= 2
            && let Some(layer) = self.session.current_layer()
        {
            for segment in runebender::outline::segment_ops::ordinary_layer_segments(layer) {
                if segment
                    .point_ids()
                    .iter()
                    .all(|id| self.session.selection.contains(id))
                {
                    painter
                        .stroke(
                            affine * segment.seg.to_path(0.1),
                            &Stroke::new(pal.stroke),
                            pal.role("pathSelected"),
                        )
                        .draw();
                }
            }
        }
        ink_bounds
    }

    /// Paint the handles and point markers of the open glyph and, for View > Components, of the other parts.
    fn paint_points(&mut self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        // Labeling reads the ink as a whole; points and handles would only hide it.
        let point_chrome = self.tool != Tool::Label;
        if point_chrome && self.view.components {
            self.paint_part_points(painter, self.sort_affine());
        }
        if point_chrome {
            let mut handles = kurbo::BezPath::new();
            let handle_cull = (self.size.width > 0.0 && self.size.height > 0.0)
                .then(|| self.size.to_rect().inflate(4.0, 4.0));
            for line in self.session.handle_lines() {
                let p0 = affine * line.p0;
                let p1 = affine * line.p1;
                if let Some(rect) = handle_cull
                    && (p0.x.max(p1.x) < rect.x0
                        || p0.x.min(p1.x) > rect.x1
                        || p0.y.max(p1.y) < rect.y0
                        || p0.y.min(p1.y) > rect.y1)
                {
                    continue;
                }
                handles.move_to(p0);
                handles.line_to(p1);
            }
            if !handles.elements().is_empty() {
                painter
                    .stroke(&handles, &Stroke::new(pal.stroke), pal.handle_line)
                    .draw();
            }
            self.paint_tunni_lines(painter, pal, affine);
        }
        // Keep analysis lines above the handles and beneath their endpoint markers.
        self.paint_colorize(painter, pal, affine);
        self.paint_measurements(painter, pal, affine);
        let widths = point_marker::widths(self.session.viewport.zoom);
        let cull_rect = (self.size.width > 0.0 && self.size.height > 0.0).then(|| {
            let margin =
                (POINT_CURVE_RADIUS + POINT_SELECTED_GROW) * widths.scale + widths.halo + 8.0;
            self.size.to_rect().inflate(margin, margin)
        });
        if self.view.continuity && self.sync_curve_cache() {
            if !self.comb.continuity_current {
                self.comb.continuity =
                    runebender::analysis::curve::node_continuity(&self.comb.curves);
                self.comb.continuity_current = true;
            }
            for node in &self.comb.continuity {
                let at = affine * node.at;
                if cull_rect.is_none_or(|rect| rect.contains(at)) {
                    point_marker::paint_continuity(painter, pal, at, widths, node.level);
                }
            }
        }
        let marker_scale = widths.scale;
        if point_chrome {
            let inv_affine = affine.inverse();
            let start_markers = self.start_markers();
            let Some(layer) = self.session.current_layer() else {
                return;
            };
            for contour in layer.contours() {
                for point in contour.points() {
                    let sp = affine * point.position();
                    if cull_rect.is_some_and(|rect| !rect.contains(sp)) {
                        continue;
                    }
                    let id = point.id();
                    let on_curve = point.point_type() != runebender::font::LayerPointType::OffCurve;
                    let smooth = point.is_smooth();
                    let selected = self.session.selection.contains(&id);
                    let kind = PointKind::of(on_curve, smooth);
                    let ink = kind.ink(pal, selected, pal.canvas);
                    let square = kind.is_square();
                    let r = (kind.radius() + if selected { POINT_SELECTED_GROW } else { 0.0 })
                        * marker_scale;
                    let shape = start_markers
                        .iter()
                        .find(|(start_id, _, _)| *start_id == id)
                        .and_then(|(_, from, to)| direction_marker_shape(*from, *to, r, smooth))
                        .unwrap_or_else(|| point_marker_shape(sp, r, square));
                    point_marker::paint_ground(
                        painter,
                        &shape,
                        ink.interior,
                        point_marker::halo(pal),
                        widths,
                    );

                    self.paint_marker_grid(
                        painter,
                        affine,
                        inv_affine,
                        sp,
                        r,
                        if square {
                            marks::GridWindow::Square
                        } else {
                            marks::GridWindow::Circle
                        },
                        ink.ring,
                    );
                    point_marker::paint_ring(painter, &shape, ink.ring, ink.separator, widths);
                }
            }
            if self.view.continuity && !self.underlay.interpolation_kinks.is_empty() {
                let kink_color = pal.role("continuityKink");
                let ring_r = widths.scale * PointKind::Smooth.radius() + widths.ring * 2.0;
                for &kink_pos in &self.underlay.interpolation_kinks {
                    let screen = affine * kink_pos;
                    if cull_rect.is_some_and(|rect| !rect.contains(screen)) {
                        continue;
                    }
                    painter
                        .stroke(
                            Circle::new(screen, ring_r),
                            &Stroke::new(widths.ring),
                            kink_color,
                        )
                        .draw();
                }
            }
        }
    }

    /// Paint the handles of the ordinary pen that are not committed, and the point a pen click would add.
    fn paint_pen_previews(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        let widths = point_marker::widths(self.session.viewport.zoom);
        let marker_scale = widths.scale;
        // The ordinary pen's initial incoming and current outgoing
        // handles remain session-local until close or the next segment
        // commits them. Paint their nodes separately so smooth points
        // retain the same visible feedback as committed off-curves.
        for (_, handle) in self.session.pen_handle_previews() {
            let kind = PointKind::OffCurve;
            let ink = kind.ink(pal, false, pal.canvas);
            let shape = point_marker_shape(affine * handle, kind.radius() * marker_scale, false);
            point_marker::paint(painter, &shape, ink, point_marker::halo(pal), widths);
        }

        // The point a pen click would add to the segment under the
        // cursor: a faint corner on a line, a faint smooth point on a curve.
        if let Some((position, curve)) = self.insert_preview.filter(|_| self.tool == Tool::Pen) {
            let kind = PointKind::of(true, curve);
            let ink = kind.ink(pal, false, pal.canvas);
            let shape = point_marker_shape(
                affine * position,
                kind.radius() * marker_scale,
                kind.is_square(),
            );
            painter
                .fill(&shape, ink.interior.with_alpha(pal.opacity.preview_ground))
                .draw();
            point_marker::paint_ring(
                painter,
                &shape,
                ink.ring.with_alpha(pal.opacity.insert_ring),
                None,
                widths,
            );
        }
    }

    fn paint_marker_grid(
        &self,
        painter: &mut Painter<'_>,
        affine: Affine,
        inv_affine: Affine,
        sp: Point,
        r: f64,
        window: marks::GridWindow,
        grid_color: xilem::Color,
    ) {
        let (coarse_alpha, fine_alpha) =
            grid_alphas(self.session.viewport.zoom, self.view.grid_lines);
        let (coarse_dot, fine_dot) = point_grid_dot_sizes(self.session.viewport.zoom);
        for (spacing, alpha, dot_size, line_width) in [
            (8.0, coarse_alpha, coarse_dot, POINT_GRID_COARSE_LINE_WIDTH),
            (2.0, fine_alpha, fine_dot, POINT_GRID_FINE_LINE_WIDTH),
        ] {
            if alpha <= 0.0 {
                continue;
            }
            let marks = marks::point_grid_marks_with_inv(
                affine,
                inv_affine,
                sp,
                r,
                window,
                spacing,
                dot_size,
                self.view.grid_lines,
            );
            if marks.is_empty() {
                continue;
            }
            let color = grid_color.with_alpha(crate::application::views::render::px32(alpha));
            if self.view.grid_lines {
                painter
                    .stroke(&marks, &Stroke::new(line_width), color)
                    .draw();
            } else {
                painter.fill(&marks, color).draw();
            }
        }
    }

    /// Paint the anchors of the open glyph.
    fn paint_anchors(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        let widths = point_marker::widths(self.session.viewport.zoom);
        let marker_scale = widths.scale;
        let Some(layer) = self.session.current_layer() else {
            return;
        };
        let inv_affine = affine.inverse();
        for anchor in layer.anchors() {
            let p = affine * anchor.position();
            let selected = self.session.selected_anchors.contains(&anchor.id());
            let ink = point_marker::anchor_ink(pal, selected);
            let r = (POINT_CURVE_RADIUS + if selected { POINT_SELECTED_GROW } else { 0.0 })
                * marker_scale
                * ANCHOR_DIAMOND_SCALE;
            let diamond = anchor_diamond(p, r);
            let halo = point_marker::halo(pal);
            point_marker::paint_ground(painter, &diamond, ink.interior, halo, widths);
            self.paint_marker_grid(
                painter,
                affine,
                inv_affine,
                p,
                r,
                marks::GridWindow::Diamond,
                ink.ring,
            );
            point_marker::paint_ring(painter, &diamond, ink.ring, ink.separator, widths);
            if selected {
                let size = pal.typography.body_size;
                let gap = r + 4.0;
                let (x, align) =
                    if p.x + gap + text_label::width(anchor.name(), size) <= self.size.width {
                        (p.x + gap, Anchor::Start)
                    } else {
                        (p.x - gap, Anchor::End)
                    };
                text_label::draw(
                    painter,
                    Point::new(x, p.y - gap),
                    anchor.name(),
                    size,
                    pal.text,
                    align,
                );
            }
        }
    }

    /// Paint the read-only interpolated instance in place of the editable outline.
    fn paint_instance(
        &self,
        painter: &mut Painter<'_>,
        pal: &Palette,
        affine: Affine,
        interp: &InstanceGeometry,
    ) {
        // Read-only interpolated instance in warm amber, filled and
        // stroked, standing in for the editable outline.
        let path = affine * (*interp.outline).clone();
        painter
            .fill(
                &path,
                pal.role("warning").with_alpha(pal.opacity.preview_fill),
            )
            .draw();
        painter
            .stroke(
                &path,
                &Stroke::new(crate::application::design::areas::editor::INSTANCE_RULE),
                pal.role("warning").with_alpha(pal.opacity.preview_line),
            )
            .draw();
        point_marker::paint_contours(
            painter,
            pal,
            &interp.contours,
            affine,
            pal.canvas,
            point_marker::widths(self.session.viewport.zoom).scale,
        );
    }

    /// Paint the outline and its handles in colors by segment length.
    fn paint_colorize(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        // Colorize: tint the outline and its handles by segment length,
        // the web editor's mode for spotting odd measurements.
        if self.view.colorize && self.interp.is_none() {
            for stroke in self.session.colored_strokes() {
                let color = pal.popcount(stroke.popcount);
                let width = if stroke.wide { 2.0 } else { 1.0 };
                painter
                    .stroke(&(affine * stroke.path), &Stroke::new(width), color)
                    .draw();
            }
        }
    }

    /// Paint the measure overlay: segment and handle lengths, segment sizes and side bearings.
    fn paint_measurements(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        // Measure overlay: segment and handle lengths, and side bearings.
        if self.view.measures() && self.interp.is_none() {
            let zoom = self.session.viewport.zoom;
            for m in self.session.measurements() {
                use runebender::analysis::measure::MeasureKind;
                let wanted = match m.kind {
                    MeasureKind::Handle => self.view.handles,
                    MeasureKind::Segment => self.view.segments,
                    MeasureKind::Horizontal | MeasureKind::Vertical => self.view.spans,
                };
                if !wanted {
                    continue;
                }
                let a = affine * m.a;
                let b = affine * m.b;
                let color = match m.kind {
                    MeasureKind::Handle => pal.role("pointOffcurve"),
                    MeasureKind::Segment => pal.tool_feedback(),
                    _ => pal.role("selection"),
                };
                painter
                    .stroke(Line::new(a, b), &Stroke::new(pal.stroke), color)
                    .draw();
                let mid = Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                let text = self.view.label(m.length);
                text_label::draw(painter, mid, &text, 11.0, color, Anchor::Middle);
            }
            if self.view.sizes {
                for bounds in self.session.segment_bounds() {
                    if bounds.width() < 1.0 && bounds.height() < 1.0 {
                        continue;
                    }
                    let a = affine * Point::new(bounds.x0, bounds.y0);
                    let b = affine * Point::new(bounds.x1, bounds.y1);
                    let screen = Rect::from_points(a, b);
                    painter
                        .stroke(screen, &Stroke::new(pal.stroke), pal.role("metricQuiet"))
                        .draw();
                    let label = format!("{:.0}×{:.0}", bounds.width(), bounds.height());
                    text_label::draw(
                        painter,
                        screen.center(),
                        &label,
                        11.0,
                        pal.text,
                        Anchor::Middle,
                    );
                }
            }
            if let Some(sb) = self.session.side_bearings().filter(|_| self.view.bearings) {
                let quiet = pal.role("metricQuiet");
                let y = (affine
                    * Point::new(0.0, sb.y_left.min(sb.y_right) - 40.0 / zoom.max(0.001)))
                .y;
                let l = affine * Point::new(0.0, 0.0);
                let ink_l = affine * Point::new(sb.min_x, 0.0);
                let ink_r = affine * Point::new(sb.max_x, 0.0);
                let adv = affine * Point::new(sb.advance, 0.0);
                painter
                    .stroke(
                        Line::new((l.x, y), (ink_l.x, y)),
                        &Stroke::new(pal.stroke),
                        quiet,
                    )
                    .draw();
                painter
                    .stroke(
                        Line::new((ink_r.x, y), (adv.x, y)),
                        &Stroke::new(pal.stroke),
                        quiet,
                    )
                    .draw();
                let (lsb, rsb) = (self.view.label(sb.lsb), self.view.label(sb.rsb));
                text_label::draw(
                    painter,
                    Point::new((l.x + ink_l.x) / 2.0, y - 8.0),
                    &lsb,
                    11.0,
                    quiet,
                    Anchor::Middle,
                );
                text_label::draw(
                    painter,
                    Point::new((ink_r.x + adv.x) / 2.0, y - 8.0),
                    &rsb,
                    11.0,
                    quiet,
                    Anchor::Middle,
                );
            }
        }
    }

    /// Paint the Tunni connector line and interactive midpoint dot for selected cubic segments.
    fn paint_tunni_lines(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        if self.tool != Tool::Select || self.interp.is_some() {
            return;
        }
        let widths = point_marker::widths(self.session.viewport.zoom);
        let dot_radius = POINT_CORNER_RADIUS
            * crate::application::design::INSPECTOR_PREVIEW_POINT_SCALE
            * widths.scale;
        let stroke = Stroke::new(DesignStroke::Hairline.px());
        for seg in self.session.selected_cubic_segments() {
            if seg.c1.distance(seg.c2) < 1e-6 {
                continue;
            }
            let sc1 = affine * seg.c1;
            let sc2 = affine * seg.c2;
            let active = matches!(
                self.drag,
                Drag::Tunni { c1_id, c2_id, .. } if c1_id == seg.c1_id && c2_id == seg.c2_id
            );
            let line_color = if active {
                pal.role("pathSelected")
            } else {
                pal.handle_line
            };
            let dot_fill = if active {
                pal.role("pointSelected")
            } else {
                pal.canvas
            };
            painter
                .stroke(Line::new(sc1, sc2), &stroke, line_color)
                .draw();
            let mid = sc1.midpoint(sc2);
            let dot = Circle::new(mid, dot_radius);
            painter.fill(dot, dot_fill).draw();
            painter.stroke(dot, &stroke, line_color).draw();
        }
    }

    /// Paint active smart-snap alignment guides and any named metric labels.
    fn paint_snap_guides(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        if self.snap_guides.is_empty() || self.interp.is_some() {
            return;
        }
        let color = pal.role("selection");
        let rule = DesignStroke::Hairline.px();
        let label_size = pal.typography.caption_size;
        let inset = crate::application::design::Space::Md.px();
        let label_height = f64::from(label_size);
        for guide in &self.snap_guides {
            if guide.horizontal {
                let sy = (affine * Point::new(0.0, guide.coord)).y;
                painter.fill_rect(horizontal_rule_rect(0.0, self.size.width, sy, rule), color);
                if let Some(label) = &guide.label {
                    text_label::draw(
                        painter,
                        Point::new(inset, (sy - label_height).max(label_height)),
                        label,
                        label_size,
                        color,
                        Anchor::Start,
                    );
                }
            } else {
                let sx = (affine * Point::new(guide.coord, 0.0)).x;
                painter.fill_rect(vertical_rule_rect(sx, 0.0, self.size.height, rule), color);
                if let Some(label) = &guide.label {
                    text_label::draw(
                        painter,
                        Point::new(sx + inset, inset + label_height),
                        label,
                        label_size,
                        color,
                        Anchor::Start,
                    );
                }
            }
        }
    }

    /// Paint what the active tool and the current drag show over the glyph, in order.
    fn paint_tool_overlays(&mut self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        self.paint_snap_guides(painter, pal, affine);
        if (self.tool == Tool::Measure || (self.tool == Tool::Select && self.hover.is_some()))
            && self.interp.is_none()
        {
            self.paint_ruler(painter, affine);
        }
        self.paint_metaballs(painter, pal, affine);
        self.paint_marquee(painter, pal);
        if self.tool == Tool::Label {
            self.paint_labels(painter, affine);
        }
        self.paint_freehand_path(painter, pal);
        self.paint_shape_preview(painter, pal, affine);
        self.paint_ai_shape(painter, affine, pal);
        self.paint_sketch(painter, pal);
    }

    /// Paint the metaballs and their reach, for the Select and Metaball tools.
    fn paint_metaballs(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        if matches!(self.tool, Tool::Select | Tool::Metaball)
            && let Ok(source) = self.session.metaball_data()
        {
            let widths = point_marker::widths(self.session.viewport.zoom);
            for group in source.groups {
                for ball in group.balls {
                    let center = affine * Point::new(ball.x, ball.y);
                    let selected = self
                        .session
                        .metaballs
                        .selected
                        .contains(&(group.id, ball.id));
                    let ink = if selected {
                        point_marker::selected_ink(pal)
                    } else {
                        point_marker::Ink {
                            ring: pal.editor_control_ink(),
                            interior: pal.canvas,
                            separator: None,
                        }
                    };
                    let marker_ring = ink.ring;
                    let support = Circle::new(
                        center,
                        ball.radius * ball.reach * self.session.viewport.zoom,
                    );
                    if selected {
                        let keyline = pal.mark("orange").unwrap_or(marker_ring);
                        painter
                            .stroke(
                                support,
                                &Stroke::new(DesignStroke::Hairline.px() * 3.0),
                                keyline,
                            )
                            .draw();
                        painter
                            .stroke(
                                support,
                                &Stroke::new(DesignStroke::Hairline.px()),
                                pal.role("pointSelected"),
                            )
                            .draw();
                    } else {
                        painter
                            .stroke(
                                support,
                                &Stroke::new(DesignStroke::Hairline.px()),
                                marker_ring.with_alpha(pal.opacity.ghost),
                            )
                            .draw();
                    }
                    let radius = (POINT_CURVE_RADIUS
                        + if selected { POINT_SELECTED_GROW } else { 0.0 })
                        * widths.scale;
                    let marker = Circle::new(center, radius);
                    point_marker::paint(painter, &marker, ink, point_marker::halo(pal), widths);
                }
            }
        }
    }

    /// Paint the marquee rectangle of a selection drag.
    fn paint_marquee(&self, painter: &mut Painter<'_>, pal: &Palette) {
        // Marquee rectangle.
        if let Drag::Marquee { start, current, .. } = &self.drag {
            let rect = Rect::from_points(*start, *current);
            painter
                .fill(
                    rect,
                    pal.role("selection").with_alpha(pal.opacity.selection_fill),
                )
                .draw();
            painter
                .stroke(
                    rect,
                    &Stroke::new(pal.stroke),
                    pal.role("selection").with_alpha(pal.opacity.selection_line),
                )
                .draw();
        }
    }

    /// Paint the freehand path of a lasso or label drag.
    fn paint_freehand_path(&self, painter: &mut Painter<'_>, pal: &Palette) {
        if let Drag::Lasso { points, .. } | Drag::Label(LabelDrag::Freehand { points }) = &self.drag
            && let Some(first) = points.first()
        {
            let mut path = kurbo::BezPath::new();
            path.move_to(*first);
            for point in &points[1..] {
                path.line_to(*point);
            }
            if points.len() >= 3 {
                path.close_path();
                painter
                    .fill(
                        &path,
                        pal.role("selection").with_alpha(pal.opacity.selection_fill),
                    )
                    .draw();
            }
            painter
                .stroke(
                    &path,
                    &Stroke::new(pal.stroke),
                    pal.role("selection").with_alpha(pal.opacity.selection_line),
                )
                .draw();
        }
    }

    /// Paint the preview of a rectangle, ellipse, knife or AI shapes drag.
    fn paint_shape_preview(&self, painter: &mut Painter<'_>, pal: &Palette, affine: Affine) {
        // Shape preview.
        if let Drag::Shape { start, current } = &self.drag {
            let p0 = affine * *start;
            let p1 = affine * *current;
            let accent = pal.tool_feedback();
            match self.tool {
                Tool::Knife => {
                    let danger = pal.role("danger");
                    painter
                        .stroke(Line::new(p0, p1), &Stroke::new(pal.stroke), danger)
                        .draw();
                    for hit in self.session.knife_hits(*start, *current) {
                        let sp = affine * hit;
                        painter.fill(Circle::new(sp, 3.5), danger).draw();
                    }
                }
                Tool::Ellipse => {
                    let c = ((p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0);
                    let rr = ((p1.x - p0.x).abs() / 2.0, (p1.y - p0.y).abs() / 2.0);
                    let e = kurbo::Ellipse::new(c, rr, 0.0);
                    painter.stroke(e, &Stroke::new(pal.stroke), accent).draw();
                }
                _ => {
                    painter
                        .stroke(Rect::from_points(p0, p1), &Stroke::new(pal.stroke), accent)
                        .draw();
                }
            }
        }
    }

    /// Paint the session ink of the brush tool.
    fn paint_sketch(&mut self, painter: &mut Painter<'_>, pal: &Palette) {
        if self.tool == Tool::Sketch {
            let sketch = self
                .sketch
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if sketch.matches(&self.session.glyph_name, self.sketch_source) && sketch.has_ink() {
                let alpha: f32 = if self.underlay.brush_candidate.is_some() {
                    pal.opacity.reference
                } else {
                    pal.opacity.sketch
                };
                let key = (sketch.revision(), alpha.to_bits());
                let image = match &self.sketch_image {
                    Some((revision, alpha_bits, image)) if (*revision, *alpha_bits) == key => {
                        image.clone()
                    }
                    _ => {
                        let image = ImageData {
                            data: Blob::new(Arc::new(
                                sketch.display_rgba(pal.tool_feedback().with_alpha(alpha)),
                            )),
                            format: ImageFormat::Rgba8,
                            alpha_type: ImageAlphaType::Alpha,
                            width: 512,
                            height: 512,
                        };
                        self.sketch_image = Some((key.0, key.1, image.clone()));
                        image
                    }
                };
                let pixel_to_glyph = Affine::new([2.0, 0.0, 0.0, -2.0, sketch.left(), 800.0]);
                painter.draw_image(&image, self.glyph_affine() * pixel_to_glyph);
            }
        }
    }

    /// Highlight mark-to-neighbor outline collisions while composing text.
    fn paint_text_mark_collisions(
        &self,
        painter: &mut Painter<'_>,
        pal: &Palette,
        view_affine: Affine,
        placed: &[crate::application::controller::features::text::PlacedSort],
        buffer: &runebender::text::buffer::TextBuffer,
    ) {
        let regions = text_mark_collision_regions(placed, buffer, self.session.metrics.upm);
        if regions.is_empty() {
            return;
        }
        let danger = pal.role("danger");
        let danger_fill = danger.with_alpha(pal.opacity.underlay);
        let hairline_px = DesignStroke::Hairline.px();
        let rule = Stroke::new(hairline_px);
        for region in regions {
            let mut rect = view_affine.transform_rect_bbox(region);
            if rect.width() < hairline_px {
                rect = rect.inflate(hairline_px, 0.0);
            }
            if rect.height() < hairline_px {
                rect = rect.inflate(0.0, hairline_px);
            }
            painter.fill(rect, danger_fill).draw();
            painter.stroke(rect, &rule, danger).draw();
        }
    }
}

fn is_whitespace_sort(buffer: &runebender::text::buffer::TextBuffer, index: usize) -> bool {
    buffer.sort(index).is_some_and(|sort| {
        matches!(
            sort.kind,
            runebender::text::buffer::TextSortKind::Glyph {
                codepoint: Some(character),
                ..
            } if character.is_whitespace()
        )
    })
}

fn mark_base_cluster(buffer: &runebender::text::buffer::TextBuffer, index: usize) -> usize {
    if !buffer.is_mark_sort(index) {
        return index;
    }
    for candidate in (0..index).rev() {
        let Some(sort) = buffer.sort(candidate) else {
            continue;
        };
        if matches!(sort.kind, runebender::text::buffer::TextSortKind::LineBreak) {
            break;
        }
        if !sort.is_absorbed() && !buffer.is_mark_sort(candidate) {
            return candidate;
        }
    }
    index
}

fn rect_is_finite(rect: Rect) -> bool {
    rect.x0.is_finite() && rect.y0.is_finite() && rect.x1.is_finite() && rect.y1.is_finite()
}

/// Find design-space intersection boxes where a mark outline collides with a neighbor.
fn text_mark_collision_regions(
    placed: &[crate::application::controller::features::text::PlacedSort],
    buffer: &runebender::text::buffer::TextBuffer,
    upm: f64,
) -> Vec<Rect> {
    use runebender::analysis::collisions::{
        CollisionKind, CollisionOptions, IslandRole, PlacedGlyph, find_collisions,
    };

    struct Candidate {
        placed_index: usize,
        bounds: Rect,
        cluster: usize,
        is_mark: bool,
    }

    if placed.len() < 2 {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    let mut has_mark = false;
    for (placed_index, sort) in placed.iter().enumerate() {
        if sort.outline.elements().is_empty() || is_whitespace_sort(buffer, sort.index) {
            continue;
        }
        let bounds = sort.outline.bounding_box() + sort.origin.to_vec2();
        if !rect_is_finite(bounds) {
            continue;
        }
        let is_mark = buffer.is_mark_sort(sort.index);
        has_mark |= is_mark;
        candidates.push(Candidate {
            placed_index,
            bounds,
            cluster: mark_base_cluster(buffer, sort.index),
            is_mark,
        });
    }
    if !has_mark || candidates.len() < 2 {
        return Vec::new();
    }
    let mut involved = vec![false; candidates.len()];
    let mut any_overlap = false;
    for (i, first) in candidates.iter().enumerate() {
        if !first.is_mark {
            continue;
        }
        for (j, second) in candidates.iter().enumerate() {
            if i == j || (!second.is_mark && first.cluster == second.cluster) {
                continue;
            }
            if first.bounds.x0 <= second.bounds.x1
                && second.bounds.x0 <= first.bounds.x1
                && first.bounds.y0 <= second.bounds.y1
                && second.bounds.y0 <= first.bounds.y1
            {
                involved[i] = true;
                involved[j] = true;
                any_overlap = true;
            }
        }
    }
    if !any_overlap {
        return Vec::new();
    }
    let items: Vec<PlacedGlyph<'_, usize>> = candidates
        .iter()
        .enumerate()
        .filter(|(i, _)| involved[*i])
        .map(|(i, candidate)| {
            let sort = &placed[candidate.placed_index];
            PlacedGlyph {
                key: i,
                outline: &sort.outline,
                origin: sort.origin,
                cluster: candidate.cluster,
                is_mark: candidate.is_mark,
            }
        })
        .collect();
    let units_per_em = if upm.is_finite() && upm > 0.0 {
        upm
    } else {
        1000.0
    };
    let mut options = CollisionOptions::for_units_per_em(units_per_em);
    options.clearance = 0.0;
    find_collisions(&items, &options)
        .into_iter()
        .filter(|collision| {
            matches!(
                collision.kind,
                CollisionKind::Overlap | CollisionKind::Containment
            ) && (collision.first_role == IslandRole::Mark
                || collision.second_role == IslandRole::Mark)
                && rect_is_finite(collision.region)
        })
        .map(|collision| collision.region)
        .collect()
}

fn anchor_diamond(p: Point, r: f64) -> kurbo::BezPath {
    kurbo::BezPath::from_vec(vec![
        kurbo::PathEl::MoveTo(Point::new(p.x, p.y - r)),
        kurbo::PathEl::LineTo(Point::new(p.x + r, p.y)),
        kurbo::PathEl::LineTo(Point::new(p.x, p.y + r)),
        kurbo::PathEl::LineTo(Point::new(p.x - r, p.y)),
        kurbo::PathEl::ClosePath,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::controller::features::text::PlacedSort;
    use runebender::text::buffer::TextBuffer;

    fn placed_box(index: usize, rect: Rect, origin: Point) -> PlacedSort {
        PlacedSort {
            nominal_width: rect.width(),
            spacing_before: 0.0,
            kern_exception: false,
            vertical_cell: None,
            index,
            cluster_glyph: None,
            outline: Arc::new(rect.to_path(0.1)),
            origin,
            advance: rect.width(),
            active: false,
            selected: false,
        }
    }

    #[test]
    fn mark_collision_regions_detect_mark_overlapping_neighbor_and_ignore_own_base_and_spaces() {
        let mut buffer = TextBuffer::new();
        buffer.insert_glyph("a", Some('a'), 500.0);
        buffer.insert_glyph("acutecomb", Some('\u{0301}'), 0.0);
        buffer.insert_glyph("space", Some(' '), 250.0);
        buffer.insert_glyph("b", Some('b'), 500.0);

        let base_a = placed_box(0, Rect::new(0.0, 0.0, 200.0, 500.0), Point::new(0.0, 0.0));
        let space = placed_box(2, Rect::new(0.0, 0.0, 250.0, 500.0), Point::new(250.0, 0.0));
        let base_b = placed_box(3, Rect::new(0.0, 0.0, 200.0, 500.0), Point::new(600.0, 0.0));

        // Overlapping its own base does not trigger a neighbor collision.
        let own_base_mark = placed_box(
            1,
            Rect::new(0.0, 0.0, 150.0, 100.0),
            Point::new(50.0, 450.0),
        );
        assert!(
            text_mark_collision_regions(&[base_a, own_base_mark, space, base_b], &buffer, 1000.0)
                .is_empty(),
            "mark overlapping only its own base should not be reported"
        );

        // Overlapping only a whitespace sort is ignored.
        let base_a = placed_box(0, Rect::new(0.0, 0.0, 200.0, 500.0), Point::new(0.0, 0.0));
        let space = placed_box(2, Rect::new(0.0, 0.0, 250.0, 500.0), Point::new(250.0, 0.0));
        let base_b = placed_box(3, Rect::new(0.0, 0.0, 200.0, 500.0), Point::new(600.0, 0.0));
        let space_mark = placed_box(
            1,
            Rect::new(0.0, 0.0, 100.0, 100.0),
            Point::new(300.0, 200.0),
        );
        assert!(
            text_mark_collision_regions(&[base_a, space_mark, space, base_b], &buffer, 1000.0)
                .is_empty(),
            "mark overlapping a whitespace glyph should not be reported"
        );

        // Overlapping a neighboring non-space glyph reports its intersection box.
        let base_a = placed_box(0, Rect::new(0.0, 0.0, 200.0, 500.0), Point::new(0.0, 0.0));
        let space = placed_box(2, Rect::new(0.0, 0.0, 250.0, 500.0), Point::new(250.0, 0.0));
        let base_b = placed_box(3, Rect::new(0.0, 0.0, 200.0, 500.0), Point::new(600.0, 0.0));
        let colliding_mark = placed_box(
            1,
            Rect::new(0.0, 0.0, 150.0, 100.0),
            Point::new(550.0, 450.0),
        );
        let regions =
            text_mark_collision_regions(&[base_a, colliding_mark, space, base_b], &buffer, 1000.0);
        assert_eq!(
            regions.len(),
            1,
            "mark intersecting a neighboring glyph should produce one collision box"
        );
        let hit = regions[0];
        assert!(
            (hit.x0 - 600.0).abs() < 1.0
                && (hit.x1 - 700.0).abs() < 1.0
                && (hit.y0 - 450.0).abs() < 1.0
                && (hit.y1 - 500.0).abs() < 1.0,
            "collision region should match the mark-neighbor intersection box, got {hit:?}"
        );
    }
}
