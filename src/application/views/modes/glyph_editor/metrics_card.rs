// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Layout, key handling and painting for the floating spacing and Coordinates panels.

use super::*;
use crate::application::design::Space;

/// Layout depends only on the canvas, so changing selection never moves a target.
#[derive(Clone, Copy)]
pub(super) struct CardLayout {
    pub(super) frame: Rect,
    pub(super) glyph: Rect,
    pub(super) selection: Rect,
}

impl CardLayout {
    pub(super) fn contains(self, at: Point) -> bool {
        self.glyph.contains(at) || self.selection.contains(at)
    }

    pub(super) fn picker(self) -> Rect {
        let edge = self.selection.height() - PANEL_HEADER - 2.0 * METRICS_FIELD_GAP;
        let x = self.selection.x0 + PANEL_PAD;
        let y = self.selection.y0 + PANEL_HEADER + METRICS_FIELD_GAP;
        Rect::new(x, y, x + edge, y + edge)
    }

    fn fields(self, pairs: [bool; 2]) -> Vec<(MetricField, Rect)> {
        use MetricField::*;
        let row = |x: f64, y: f64, w: f64| Rect::new(x, y, x + w, y + PANEL_ROW);
        let left = self.glyph.x0 + PANEL_PAD;
        let top = self.glyph.y0 + PANEL_HEADER + PANEL_PAD;
        let gap = METRICS_FIELD_GAP;
        let width = self.glyph.width() - 2.0 * PANEL_PAD;
        let column = (width - 2.0 * gap) / 3.0;
        // Give the longer Width label an extra gap on either side.
        let bearing = column - gap;
        let mut fields = vec![
            (Lsb, row(left, top, bearing)),
            (Width, row(left + column, top, column + 2.0 * gap)),
            (Rsb, row(left + width - bearing, top, bearing)),
        ];
        // Leave the outer two group targets in visual order, even in an RTL run.
        let y = top + PANEL_ROW + gap;
        let group = if pairs.contains(&true) {
            (width - 4.0 * gap) / 5.0
        } else {
            column
        };
        let right = left + width - group;
        let kern = group;
        if pairs[0] {
            fields.push((KernLeft, row(left + group + gap, y, kern)));
        }
        if pairs[1] {
            fields.push((KernRight, row(right - kern - gap, y, kern)));
        }
        fields.push((GroupLeft, row(left, y, group)));
        fields.push((GroupRight, row(right, y, group)));

        let picker = self.picker();
        let x = picker.x1 + PANEL_PAD;
        let w = (self.selection.x1 - PANEL_PAD - x - gap) / 2.0;
        let top = self.selection.y0 + PANEL_HEADER + PANEL_PAD;
        let bottom = self.selection.y1 - PANEL_PAD - PANEL_ROW;
        for (coordinate, x, y) in [
            (Coordinate::X, x, top),
            (Coordinate::Width, x + w + gap, top),
            (Coordinate::Y, x, bottom),
            (Coordinate::Height, x + w + gap, bottom),
        ] {
            fields.push((Coord(coordinate), row(x, y, w)));
        }
        fields
    }
}

impl MetricField {
    pub(super) fn label(self) -> Option<&'static str> {
        match self {
            Self::Lsb => Some("LSB"),
            Self::Width => Some("Width"),
            Self::Rsb => Some("RSB"),
            Self::Coord(Coordinate::X) => Some("X"),
            Self::Coord(Coordinate::Y) => Some("Y"),
            Self::Coord(Coordinate::Width) => Some("W"),
            Self::Coord(Coordinate::Height) => Some("H"),
            _ => None,
        }
    }

    fn enabled(self, bounds: Option<Rect>) -> bool {
        match self {
            Self::Coord(axis) => bounds.is_some_and(|b| axis.enabled(b)),
            _ => true,
        }
    }
}

impl EditorWidget {
    pub(super) fn metrics_layout(&self) -> Option<CardLayout> {
        if self.preview_mode || self.session.neural || self.tool == Tool::Interpolation {
            return None;
        }
        let available = self.size.width - 2.0 * PANEL_PAD;
        let row_width = 2.0 * PANEL_WIDTH + METRICS_CARD_GAP;
        let stacked = available < row_width;
        let (width, height) = if stacked {
            (PANEL_WIDTH, PANEL_HEIGHT * 2.0 + METRICS_CARD_GAP)
        } else {
            (row_width, PANEL_HEIGHT)
        };
        let top = self.size.height - height - METRICS_CARD_BOTTOM;
        if top < 0.0 || width > available {
            return None;
        }
        let x = (self.size.width - width) / 2.0;
        let frame = Rect::new(x, top, x + width, top + height);
        let glyph = Rect::new(x, top, x + PANEL_WIDTH, top + PANEL_HEIGHT);
        let selection = if stacked {
            Rect::new(x, glyph.y1 + METRICS_CARD_GAP, frame.x1, frame.y1)
        } else {
            Rect::new(glyph.x1 + METRICS_CARD_GAP, top, frame.x1, frame.y1)
        };
        Some(CardLayout {
            frame,
            glyph,
            selection,
        })
    }

    fn card_pairs(&self) -> [bool; 2] {
        [MetricField::KernLeft, MetricField::KernRight].map(|field| self.kern_pair(field).is_some())
    }

    /// Include only editable targets in pointer hit tests and keyboard traversal.
    pub(super) fn metric_boxes(&self) -> Option<Vec<(MetricField, Rect)>> {
        let mut fields = self.metrics_layout()?.fields(self.card_pairs());
        let bounds = self.session.selection_bounds();
        fields.retain(|(field, _)| field.enabled(bounds));
        Some(fields)
    }

    pub(super) fn card_field_at(&self, at: Point) -> Option<MetricField> {
        if self.read_only_instance || !self.metrics_layout()?.contains(at) {
            return None;
        }
        self.metric_boxes()?
            .into_iter()
            .find(|(_, rect)| rect.contains(at))
            .map(|(field, _)| field)
    }

    /// The warning for a kerning pair, by UFO glyph or group names, that the kerning writer of
    /// fontc leaves out of the exported font because its glyphs have mixed or ambiguous
    /// direction, such as reh and an Arabic-Indic digit or reh and a Latin letter.
    pub(super) fn kern_export_warning(&self, first: &str, second: &str) -> Option<&'static str> {
        use runebender::text::kern_direction::KernDirection;
        match self.text.as_ref()?.kern_direction(first, second)? {
            KernDirection::Dropped => Some("not exported"),
            KernDirection::PartlyDropped => Some("partly exported"),
            KernDirection::LeftToRight | KernDirection::RightToLeft => None,
        }
    }

    pub(super) fn kern_pair(&self, field: MetricField) -> Option<(&str, &str, f64)> {
        let text = self.text.as_ref()?;
        // Another glyph of a cluster, such as the dots of a decomposed letter, has no pair of
        // its own: kerning is between sorts.
        if text.buffer.active_cluster_glyph().is_some() {
            return None;
        }
        let active = text.buffer.active_glyph_name()?;
        if active != self.session.glyph_name || self.session.host.is_some() {
            return None;
        }
        text.buffer
            .active_visual_kern(field == MetricField::KernLeft)
    }

    fn kern_target(
        &self,
        field: MetricField,
        scope: [bool; 2],
    ) -> Option<(&str, &str, Option<f64>)> {
        let (a, b, _) = self.kern_pair(field)?;
        let buffer = &self.text.as_ref()?.buffer;
        let [ga, gb] = buffer.pair_groups(a, b);
        let a = if scope[0] { ga? } else { a };
        let b = if scope[1] { gb? } else { b };
        Some((a, b, buffer.stored_kern(a, b)))
    }

    fn scope_index(&self, field: MetricField) -> usize {
        let rtl = self
            .text
            .as_ref()
            .and_then(|t| t.buffer.active_run_is_rtl())
            .unwrap_or(false);
        usize::from((field == MetricField::GroupRight) != rtl)
    }

    pub(super) fn toggle_kern_scope(&mut self, button: MetricField) -> bool {
        let Some(field @ (MetricField::KernLeft | MetricField::KernRight)) = self.field else {
            return false;
        };
        if !matches!(button, MetricField::GroupLeft | MetricField::GroupRight) {
            return false;
        }
        let mut scope = self.kern_groups;
        let i = self.scope_index(button);
        scope[i] = !scope[i];
        if let Some((_, _, stored)) = self.kern_target(field, scope) {
            self.kern_groups = scope;
            if !self.field_typed {
                self.field_buf = stored.map(|v| v.to_string()).unwrap_or_default();
            }
        }
        true
    }

    fn card_group(&self, field: MetricField) -> (bool, &str) {
        let rtl = self
            .text
            .as_ref()
            .and_then(|t| t.buffer.active_run_is_rtl())
            .unwrap_or(false);
        let first = (field == MetricField::GroupLeft) == rtl;
        let name = if first {
            &self.groups.0
        } else {
            &self.groups.1
        };
        (
            first,
            name.strip_prefix("public.kern1.")
                .or_else(|| name.strip_prefix("public.kern2."))
                .unwrap_or(name),
        )
    }

    pub(super) fn commit_card_field(&mut self, ctx: &mut EventCtx<'_>) -> bool {
        // Focusing and leaving a rounded display value must never round the drawing.
        if !self.field_typed {
            return false;
        }
        if let Some(field @ (MetricField::GroupLeft | MetricField::GroupRight)) = self.field {
            let (first, current) = self.card_group(field);
            if current != self.field_buf {
                ctx.submit_action::<EditorEvent>(EditorEvent::KernGroup(
                    first,
                    self.field_buf.clone(),
                ));
            }
            return false;
        }
        if let Some(field @ (MetricField::KernLeft | MetricField::KernRight)) = self.field {
            if let Some((a, b, stored)) = self.kern_target(field, self.kern_groups) {
                if self.field_buf.is_empty() && stored.is_some() {
                    ctx.submit_action::<EditorEvent>(EditorEvent::RemoveKernPair(
                        a.into(),
                        b.into(),
                    ));
                } else if let Ok(v) = self.field_buf.parse::<i32>()
                    && Some(f64::from(v)) != stored
                {
                    ctx.submit_action::<EditorEvent>(EditorEvent::KernPair(
                        a.into(),
                        b.into(),
                        v.into(),
                    ));
                }
            }
            return false;
        }
        if let Some(field @ (MetricField::Lsb | MetricField::Rsb | MetricField::Width)) = self.field
            && self.field_buf.trim().starts_with('=')
        {
            let slot = match field {
                MetricField::Lsb => 0,
                MetricField::Rsb => 1,
                _ => 2,
            };
            ctx.submit_action::<EditorEvent>(EditorEvent::MetricsKey(
                slot,
                self.field_buf.trim().to_owned(),
            ));
            return false;
        }
        self.commit_metric()
    }

    pub(super) fn metric_key(
        &mut self,
        ctx: &mut EventCtx<'_>,
        key: &masonry::core::KeyboardEvent,
    ) -> (bool, bool) {
        let Some(field) = self.field else {
            return (false, false);
        };
        match &key.key {
            Key::Character(typed) => {
                for character in typed.chars() {
                    let allow_formula = matches!(
                        field,
                        MetricField::Lsb | MetricField::Width | MetricField::Rsb
                    ) && (character.is_ascii_alphanumeric()
                        || matches!(
                            character,
                            '=' | '|' | '@' | '+' | '-' | '*' | '/' | '.' | '_'
                        ));
                    if matches!(field, MetricField::GroupLeft | MetricField::GroupRight)
                        || allow_formula
                        || character.is_ascii_digit()
                        || character == '-'
                        || (matches!(field, MetricField::Coord(_)) && character == '.')
                    {
                        if !self.field_typed {
                            self.field_buf.clear();
                            self.field_typed = true;
                        }
                        self.field_buf.push(character);
                    }
                }
                (false, true)
            }
            Key::Named(NamedKey::Backspace) => {
                if !self.field_typed {
                    self.field_buf.clear();
                    self.field_typed = true;
                } else {
                    self.field_buf.pop();
                }
                (false, true)
            }
            Key::Named(NamedKey::Escape) => {
                self.field = None;
                (false, true)
            }
            Key::Named(NamedKey::Tab) => {
                let fields = self.metric_boxes().unwrap_or_default();
                let Some(at) = fields.iter().position(|(f, _)| *f == field) else {
                    return (false, true);
                };
                let step = if key.modifiers.shift() {
                    fields.len() - 1
                } else {
                    1
                };
                let next = fields[(at + step) % fields.len()].0;
                let edited = self.commit_card_field(ctx);
                self.focus_metric(next);
                (edited, true)
            }
            Key::Named(NamedKey::Enter) => {
                let edited = self.commit_card_field(ctx);
                self.field = None;
                (edited, true)
            }
            _ => (false, false),
        }
    }

    /// Put the caret in a box and seed it with the value it shows.
    pub(super) fn focus_metric(&mut self, field: MetricField) {
        self.field_typed = false;
        self.field_buf = match (field, self.session.side_bearings()) {
            (MetricField::Coord(axis), _) => {
                let Some(bounds) = self.session.selection_bounds().filter(|b| axis.enabled(*b))
                else {
                    self.field = None;
                    return;
                };
                axis.display(bounds, self.coord_reference)
            }
            (MetricField::GroupLeft | MetricField::GroupRight, _) => {
                self.card_group(field).1.to_owned()
            }
            (MetricField::KernLeft | MetricField::KernRight, _) => {
                self.kern_groups = self
                    .kern_pair(field)
                    .map(|(a, b, _)| self.text.as_ref().unwrap().buffer.kern_scope(a, b))
                    .unwrap_or_default();
                self.kern_target(field, self.kern_groups)
                    .and_then(|(_, _, v)| v)
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            }
            (MetricField::Lsb, Some(sb)) => sb.lsb.to_string(),
            (MetricField::Width, Some(sb)) => format!("{:.0}", sb.advance),
            (MetricField::Rsb, Some(sb)) => sb.rsb.to_string(),
            // A blank glyph has no ink bounds, so its sidebearings are
            // undefined. Keep the controls usable: width remains its stored
            // advance, while a right sidebearing is the full advance from the
            // origin to the right margin.
            (MetricField::Lsb, None) => "0".into(),
            (MetricField::Width | MetricField::Rsb, None) => {
                format!("{:.0}", self.session.advance())
            }
        };
        self.field = Some(field);
    }

    /// Apply what was typed. The sidebearing rules are the ones the
    /// inspector's fields use: the left one moves the outline, the right
    /// one moves the advance.
    pub(super) fn commit_metric(&mut self) -> bool {
        let Some(field) = self.field else {
            return false;
        };
        let Ok(value) = self.field_buf.trim().parse::<f64>() else {
            return false;
        };
        if !value.is_finite() {
            return false;
        }
        match field {
            MetricField::Coord(axis) => {
                return self
                    .session
                    .selection_bounds()
                    .and_then(|bounds| axis.edit(bounds, self.coord_reference, value))
                    .is_some_and(|edit| edit.apply(&mut self.session));
            }
            MetricField::GroupLeft
            | MetricField::GroupRight
            | MetricField::KernLeft
            | MetricField::KernRight => return false,
            MetricField::Lsb => {
                if let Some(sb) = self.session.side_bearings() {
                    self.session.shift_glyph(value - sb.min_x);
                } else {
                    return false;
                }
            }
            MetricField::Width => self.session.set_advance(value),
            MetricField::Rsb => {
                let width = self
                    .session
                    .side_bearings()
                    .map_or(value, |sb| sb.max_x + value);
                self.session.set_advance(width);
            }
        }
        true
    }

    pub(super) fn paint_metrics(&self, painter: &mut Painter<'_>, ink_bounds: Option<Rect>) {
        let Some(card) = self.metrics_layout() else {
            return;
        };
        let pal = &self.palette;
        let rounded = crate::application::design::rounded_rect_path;
        let stroke = Stroke::new(DesignStroke::Hairline.px());
        let header = |section: Rect| {
            Rect::new(
                section.x0,
                section.y0,
                section.x1,
                section.y0 + PANEL_HEADER,
            )
        };
        let glyph = header(card.glyph);
        let selection = header(card.selection);
        for (panel, title) in [(card.glyph, glyph), (card.selection, selection)] {
            let frame = rounded(panel, pal.corner_radius);
            painter.fill(&frame, pal.panel).draw();
            painter.with_fill_clip(&frame, |painter| {
                painter.fill(title, pal.floating_pane_header_bg()).draw();
                let rule = Rect::new(title.x0, title.y1 - pal.divider_stroke, title.x1, title.y1);
                painter.fill(rule, pal.divider).draw();
            });
            painter.stroke(&frame, &stroke, pal.outline).draw();
        }
        self.paint_glyph_header(painter, glyph, pal.floating_header_ink(self.mark));

        let bounds = self.session.selection_bounds();
        let selected = self.session.selection.len();
        let total = self.session.point_count();
        let delta = self.session.selected_handle_delta();
        let length = match (delta, selected, bounds) {
            (Some(v), _, _) => Some(v.hypot()),
            (None, 2, Some(b)) => Some(b.width().hypot(b.height())),
            _ => None,
        };
        let count = if let Some(length) = length {
            format!("Length {length:.1} · {selected}/{total}")
        } else {
            format!(
                "{selected} of {total} {}",
                if total == 1 { "point" } else { "points" }
            )
        };
        let size = pal.typography.body_size;
        let caption = pal.typography.caption_size;
        text_label::draw(
            painter,
            Point::new(selection.x0 + PANEL_PAD, selection.center().y),
            "Coordinates",
            size,
            pal.floating_header_ink(None),
            Anchor::Start,
        );
        let available =
            selection.width() - 3.0 * PANEL_PAD - text_label::width("Coordinates", size);
        text_label::draw_elided(
            painter,
            Point::new(selection.x1 - PANEL_PAD, selection.center().y),
            &count,
            caption,
            if selected > 0 {
                pal.metrics_value()
            } else {
                pal.text_muted
            },
            Anchor::End,
            available,
        );
        let picker = card.picker();
        paint_input(painter, pal, picker, false, false);
        crate::application::design::recipes::paint_reference_picker(
            painter,
            pal,
            picker,
            self.coord_reference,
        );

        let pairs = self.card_pairs();
        text_label::draw(
            painter,
            Point::new(
                glyph.center().x,
                card.glyph.y1 - PANEL_PAD - PANEL_ROW / 2.0,
            ),
            if pairs.contains(&true) {
                "Kern"
            } else {
                "Kern groups"
            },
            caption,
            pal.text_muted,
            Anchor::Middle,
        );
        let bearings = ink_bounds
            .map(|bbox| {
                let advance = self.session.advance();
                runebender::analysis::measure::SideBearings {
                    advance,
                    lsb: runebender::outline::glyph_paths::round_units(bbox.x0),
                    rsb: runebender::outline::glyph_paths::round_units(advance - bbox.x1),
                    min_x: bbox.x0,
                    max_x: bbox.x1,
                    y_left: 0.0,
                    y_right: 0.0,
                }
            })
            .or_else(|| self.session.side_bearings());
        for (field, cell) in card.fields(pairs) {
            // Single-point bounds have no editable size. Use that space for the handle offset.
            let offset = match (field, delta) {
                (MetricField::Coord(Coordinate::Width), Some(v)) => Some(("X", v.x)),
                (MetricField::Coord(Coordinate::Height), Some(v)) => Some(("Y", v.y)),
                _ => None,
            };
            if let Some((axis, value)) = offset {
                paint_handle_offset(painter, pal, cell, axis, value);
                continue;
            }
            let focused = self.field == Some(field);
            let enabled = field.enabled(bounds);
            let mut ink = if enabled {
                pal.metrics_value()
            } else {
                pal.text_subdued
            };
            let value = if focused {
                self.field_buf.clone()
            } else {
                match (field, bearings) {
                    (MetricField::Coord(axis), _) => bounds
                        .map_or_else(|| "—".to_owned(), |b| axis.display(b, self.coord_reference)),
                    (MetricField::GroupLeft | MetricField::GroupRight, _) => {
                        if matches!(
                            self.field,
                            Some(MetricField::KernLeft | MetricField::KernRight)
                        ) {
                            if self.kern_groups[self.scope_index(field)] {
                                "Group".into()
                            } else {
                                "Glyph".into()
                            }
                        } else {
                            let name = self.card_group(field).1;
                            if name.is_empty() {
                                ink = pal.placeholder_ink();
                                if pairs.contains(&true) {
                                    "Group".into()
                                } else {
                                    "—".into()
                                }
                            } else {
                                name.to_owned()
                            }
                        }
                    }
                    (MetricField::KernLeft | MetricField::KernRight, _) => self
                        .kern_pair(field)
                        .map(|(_, _, v)| {
                            if v == 0.0
                                && ![[false, false], [false, true], [true, false], [true, true]]
                                    .into_iter()
                                    .any(|scope| {
                                        self.kern_target(field, scope)
                                            .is_some_and(|(_, _, v)| v.is_some())
                                    })
                            {
                                ink = pal.placeholder_ink();
                                "—".into()
                            } else {
                                format!("{v}")
                            }
                        })
                        .unwrap_or_default(),
                    (MetricField::Lsb, Some(sb)) => sb.lsb.to_string(),
                    (MetricField::Width, Some(sb)) => format!("{:.0}", sb.advance),
                    (MetricField::Rsb, Some(sb)) => sb.rsb.to_string(),
                    (MetricField::Lsb, None) => "0".into(),
                    (MetricField::Width | MetricField::Rsb, None) => {
                        format!("{:.0}", self.session.advance())
                    }
                }
            };
            let mut rect = cell;
            if let Some(label) = field.label() {
                let width = match field {
                    MetricField::Coord(_) => crate::application::design::COORD_LABEL_WIDTH,
                    _ => text_label::width(label, caption),
                };
                // Keep each label with its value, even for single-digit bearings.
                let inline = !matches!(field, MetricField::Coord(_)) && !focused;
                let spare =
                    (cell.width() - width - PANEL_PAD - text_label::width(&value, size)).max(0.0);
                let end = cell.x0 + width + if inline { spare / 2.0 } else { 0.0 };
                text_label::draw(
                    painter,
                    Point::new(end, cell.center().y),
                    label,
                    caption,
                    pal.text,
                    Anchor::End,
                );
                rect.x0 = end + Space::Sm.px();
                if inline {
                    rect.x1 -= spare / 2.0;
                }
            }
            let hovered = enabled && self.card_hover == Some(field);
            if focused || hovered || matches!(field, MetricField::Coord(_)) {
                paint_input(painter, pal, rect, focused, hovered);
            }
            let available =
                if field.label().is_some() && !matches!(field, MetricField::Coord(_)) && !focused {
                    rect.width()
                } else {
                    rect.width() - 2.0 * Space::Sm.px()
                };
            if focused {
                // Keep the insertion point visible as a long name is typed.
                let mut visible = value.as_str();
                while text_label::width(visible, size) > available {
                    let Some(first) = visible.chars().next() else {
                        break;
                    };
                    visible = &visible[first.len_utf8()..];
                }
                text_label::draw(painter, rect.center(), visible, size, ink, Anchor::Middle);
                let end = rect.center().x + text_label::width(visible, size) / 2.0;
                painter
                    .fill(
                        Rect::new(
                            end,
                            rect.y0 + Space::Sm.px(),
                            end + DesignStroke::Hairline.px(),
                            rect.y1 - Space::Sm.px(),
                        ),
                        ink,
                    )
                    .draw();
            } else {
                text_label::draw_elided(
                    painter,
                    rect.center(),
                    &value,
                    size,
                    ink,
                    Anchor::Middle,
                    available,
                );
            }
        }
    }

    fn paint_glyph_header(&self, painter: &mut Painter<'_>, glyph: Rect, header_ink: xilem::Color) {
        const PAD: f64 = PANEL_PAD;
        let pal = &self.palette;
        let left = glyph.x0;
        let top = glyph.y0;
        let width = glyph.width();
        let header_text = |painter: &mut Painter<'_>, x: f64, s: &str, size: f32, anchor| {
            text_label::draw(
                painter,
                Point::new(left + x, top + PANEL_HEADER / 2.0),
                s,
                size,
                header_ink,
                anchor,
            );
        };
        // Inside a component, the header says which composite it is open in.
        let title = match self.field {
            Some(field @ (MetricField::KernLeft | MetricField::KernRight)) => {
                self.kern_pair(field).map(|(a, b, _)| {
                    let pair = if self.scope_index(MetricField::GroupLeft) == 1 {
                        format!("{b} · {a}")
                    } else {
                        format!("{a} · {b}")
                    };
                    let warning = self
                        .kern_target(field, self.kern_groups)
                        .and_then(|(first, second, _)| self.kern_export_warning(first, second));
                    match warning {
                        Some(warning) => format!("{pair} · {warning}"),
                        None => pair,
                    }
                })
            }
            _ => None,
        }
        .unwrap_or_else(|| match &self.session.host {
            Some(host) => format!("{} in {}", self.session.glyph_name, host.root),
            None => self.session.glyph_name.clone(),
        });
        let feedback = match &self.drag {
            Drag::Kern {
                first,
                second,
                rtl,
                value,
                ..
            } => {
                let trim = |n: &String| {
                    n.trim_start_matches("public.kern1.")
                        .trim_start_matches("public.kern2.")
                        .to_string()
                };
                let (left, right) = if *rtl {
                    (second, first)
                } else {
                    (first, second)
                };
                // The pair as stored, in visual order, and whether the export keeps it.
                let value = match self.kern_export_warning(first, second) {
                    Some(warning) => format!("{value:+.0} · {warning}"),
                    None => format!("{value:+.0}"),
                };
                Some((format!("{} · {}", trim(left), trim(right)), value))
            }
            _ if self.tool == Tool::Text && self.field.is_none() => self
                .kern_hover
                .as_ref()
                .map(|(_, pair)| (pair.clone(), "Option-drag to kern".into())),
            _ => None,
        };
        if let Some((pair, hint)) = &feedback {
            let size = pal.typography.body_size;
            text_label::draw_elided(
                painter,
                Point::new(left + PAD, top + PANEL_HEADER / 2.0),
                pair,
                size,
                header_ink,
                Anchor::Start,
                (width - 3.0 * PAD - text_label::width(hint, size)).max(0.0),
            );
            header_text(painter, width - PAD, hint, size, Anchor::End);
        } else {
            // Reserve the Unicode label before fitting long glyph names and kerning pairs.
            let size = pal.typography.body_size;
            let mut available = width - 2.0 * PAD;
            if !matches!(
                self.field,
                Some(MetricField::KernLeft | MetricField::KernRight)
            ) && let Some(codepoint) = self.session.codepoint()
            {
                let code = format!("U+{:04X}", codepoint as u32);
                available -= text_label::width(&code, size) + PAD;
                header_text(painter, width - PAD, &code, size, Anchor::End);
            }
            text_label::draw_elided(
                painter,
                Point::new(left + PAD, glyph.center().y),
                &title,
                size,
                header_ink,
                Anchor::Start,
                available.max(0.0),
            );
        }
    }
}

fn paint_handle_offset(
    painter: &mut Painter<'_>,
    pal: &Palette,
    cell: Rect,
    axis: &str,
    value: f64,
) {
    // The bundled interface font lacks Δ, and browser builds have no system fallback.
    let caption = pal.typography.caption_size;
    let side = text_label::width("X", caption);
    let y = cell.center().y;
    let x = cell.x0;
    let mut delta = kurbo::BezPath::new();
    delta.move_to((x + side / 2.0, y - side / 2.0));
    delta.line_to((x, y + side / 2.0));
    delta.line_to((x + side, y + side / 2.0));
    delta.close_path();
    painter
        .stroke(&delta, &Stroke::new(DesignStroke::Hairline.px()), pal.text)
        .draw();
    let label = Point::new(x + side + Space::Xs.px(), y);
    text_label::draw(painter, label, axis, caption, pal.text, Anchor::Start);
    let left = label.x + side + Space::Sm.px();
    text_label::draw_elided(
        painter,
        Point::new((left + cell.x1) / 2.0, y),
        &Coordinate::format_value(value),
        pal.typography.body_size,
        pal.metrics_value(),
        Anchor::Middle,
        cell.x1 - left,
    );
}

fn paint_input(painter: &mut Painter<'_>, pal: &Palette, rect: Rect, focused: bool, hovered: bool) {
    let rounded = crate::application::design::rounded_rect_path;
    let fill = if hovered && !focused {
        pal.button_hover
    } else {
        pal.field()
    };
    painter.fill(rounded(rect, pal.control_radius), fill).draw();
    let (border, width) = pal.field_border(focused);
    let half = width / 2.0;
    painter
        .stroke(
            rounded(rect.inset(-half), (pal.control_radius - half).max(0.0)),
            &Stroke::new(width),
            border,
        )
        .draw();
}
