// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The info panel's fields, and what typing in them does to the font.

use crate::application::controller::session::{Session, semantic_mark};
use crate::application::state::font_model::FontModel;
use crate::application::state::workspace::{DocumentGroupScope, Mode, Tool, Workspace};
use crate::application::views::modes;
use crate::application::views::modes::glyph_grid::cells_of;
use crate::application::views::panels::sections::metric_bufs;
use runebender::font::AlignAxis;
use runebender::font::AnchorId;
use runebender::font::CanonicalSourceMetadataSnapshot;
use runebender::font::canonical_metadata::{KerningParticipant, KerningSide};
#[cfg(test)]
use runebender::font::history::HistoryDirection;
use runebender::font::model::font_info::{CanonicalGuideline, OpenTypeWidthClass};
use runebender::outline::glyph_paths::round_units;
use runebender::outline::path::Quadrant;
use std::sync::Arc;

/// The inspector and the canvas edit the same bounds in font coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coordinate {
    X,
    Y,
    Width,
    Height,
}

impl Coordinate {
    pub(crate) fn enabled(self, bounds: kurbo::Rect) -> bool {
        match self {
            Self::X | Self::Y => true,
            Self::Width | Self::Height => resizable_extent(bounds, self == Self::Width).is_some(),
        }
    }

    pub(crate) fn display(self, bounds: kurbo::Rect, reference: Quadrant) -> String {
        let value = match self {
            Self::X => reference.point_in_dspace_rect(bounds).x,
            Self::Y => reference.point_in_dspace_rect(bounds).y,
            Self::Width => bounds.width(),
            Self::Height => bounds.height(),
        };
        Self::format_value(value)
    }

    pub(crate) fn format_value(value: f64) -> String {
        // Preserve half-unit centers without filling the input with trailing zeroes.
        format!("{value:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }

    pub(crate) fn edit(
        self,
        bounds: kurbo::Rect,
        reference: Quadrant,
        target: f64,
    ) -> Option<CoordinateEdit> {
        if !target.is_finite() {
            return None;
        }
        let point = reference.point_in_dspace_rect(bounds);
        if matches!(self, Self::X | Self::Y) {
            let (dx, dy) = if self == Self::X {
                (target - point.x, 0.0)
            } else {
                (0.0, target - point.y)
            };
            return (dx.is_finite() && dy.is_finite() && (dx != 0.0 || dy != 0.0))
                .then_some(CoordinateEdit::Move(dx, dy));
        }
        let width = self == Self::Width;
        let scale = target / resizable_extent(bounds, width)?;
        if target <= 0.0 || !scale.is_finite() || (scale - 1.0).abs() < 1e-9 {
            return None;
        }
        // The engine transform is in a frame centered on the selection bounds.
        let offset = point - bounds.center();
        let (sx, sy) = if width { (scale, 1.0) } else { (1.0, scale) };
        Some(CoordinateEdit::Resize(
            kurbo::Affine::translate(-offset)
                .then_scale_non_uniform(sx, sy)
                .then_translate(offset),
        ))
    }
}

pub(crate) enum CoordinateEdit {
    Move(f64, f64),
    Resize(kurbo::Affine),
}

impl CoordinateEdit {
    pub(crate) fn apply(self, session: &mut Session) -> bool {
        match self {
            Self::Move(dx, dy) => session.nudge(dx, dy),
            Self::Resize(transform) => session.transform(transform),
        }
    }
}

fn resizable_extent(bounds: kurbo::Rect, width: bool) -> Option<f64> {
    let extent = if width {
        bounds.width()
    } else {
        bounds.height()
    };
    (extent.is_finite() && extent >= 1e-9).then_some(extent)
}

fn kerning_participant(raw: &str, side: KerningSide) -> Option<KerningParticipant> {
    if let Some(group) = raw.strip_prefix('@') {
        KerningParticipant::group(side, group).ok()
    } else if raw.starts_with(side.prefix()) {
        KerningParticipant::group(side, raw).ok()
    } else {
        KerningParticipant::glyph(raw).ok()
    }
}

fn mark_cloud(
    font: &FontModel,
    base_anchors: &[(String, kurbo::Point)],
) -> Vec<Arc<kurbo::BezPath>> {
    let Some(source) = font.project.source_id(font.active()) else {
        return Vec::new();
    };
    let Some(layer_id) = font
        .project
        .document_source(source)
        .map(|source| source.default_layer())
    else {
        return Vec::new();
    };
    let mut placed = Vec::new();
    'candidates: for entry in &font.glyphs {
        let Some(candidate) = font.project.document_layer(&entry.name, &layer_id) else {
            continue;
        };
        for anchor in candidate.anchors() {
            let Some(mark_name) = anchor.name().strip_prefix('_') else {
                continue;
            };
            let Some((_, target)) = base_anchors.iter().find(|(name, _)| name == mark_name) else {
                continue;
            };
            if entry.outline.elements().is_empty() {
                continue;
            }
            placed.push(Arc::new(
                kurbo::Affine::translate((
                    target.x - anchor.position().x,
                    target.y - anchor.position().y,
                )) * (*entry.outline).clone(),
            ));
            if placed.len() >= 60 {
                break 'candidates;
            }
            continue 'candidates;
        }
    }
    placed
}

impl Workspace {
    fn font_data_history_context(&self) -> CanonicalSourceMetadataSnapshot {
        self.font.project.begin_document_source_metadata_history()
    }

    fn finish_font_data_history(&mut self, before: CanonicalSourceMetadataSnapshot, label: &str) {
        if self
            .font
            .project
            .record_document_source_metadata_history(before)
        {
            self.font.project.name_latest_document_history_group(label);
        }
    }

    /// What sits under the drawing: the background layer if it is turned
    /// on, and the reference glyph if one is named.
    pub(crate) fn underlay(&self) -> modes::glyph_editor::Underlay {
        if !matches!(self.mode, Mode::Editor(_)) {
            return modes::glyph_editor::Underlay::default();
        }
        let background = if self.editing_background_layer() {
            self.font
                .default_layer_address(&self.session.glyph_name)
                .and_then(|address| self.font.layer_outline(&address.glyph, &address.layer))
        } else {
            self.show_background
                .then(|| self.font.background_outline(&self.session.glyph_name))
                .flatten()
                .map(Arc::new)
        };
        let reference = {
            let name = self.inspector.reference_buf.trim();
            (!name.is_empty() && name != self.session.glyph_name)
                .then(|| self.font.glyph_outline(name))
                .flatten()
        };
        #[cfg(unix)]
        let brush_candidate = (self.tool == Tool::Sketch)
            .then(|| self.brush_candidate_outline())
            .flatten()
            .map(Arc::new);
        #[cfg(not(unix))]
        let brush_candidate = None;
        let proposal = self
            .ai_tools
            .ai
            .preview_task
            .as_deref()
            .and_then(|task| self.model_proposal_outline(task, &self.session.glyph_name))
            .map(Arc::new);
        let mark_cloud = if self.show_mark_cloud {
            mark_cloud(&self.font, &self.session.named_anchors())
        } else {
            Vec::new()
        };
        let guidelines = {
            let mut list = Vec::new();
            if let Some(source_id) = self.font.project.source_id(self.font.active()) {
                list.extend(self.font.project.document_font_guidelines(source_id));
                if let Some(address) = self.session.canonical_address()
                    && let Some(layer) = self
                        .font
                        .project
                        .document_layer(&address.glyph, &address.layer)
                {
                    list.extend(layer.guidelines());
                } else if let Some(source) = self.font.project.document_source(source_id)
                    && let Some(layer) = self
                        .font
                        .project
                        .document_layer(&self.session.glyph_name, &source.default_layer())
                {
                    list.extend(layer.guidelines());
                }
            }
            list
        };
        let vertical_metrics = self
            .session
            .canonical_address()
            .and_then(|address| {
                self.font
                    .project
                    .document_layer(&address.glyph, &address.layer)
            })
            .and_then(|layer| {
                let h = layer.height();
                let o = layer.vertical_origin();
                (h > 0.0 || o.is_some()).then_some((h, o))
            });
        let glyph_cp = self
            .font
            .glyphs
            .iter()
            .find(|g| g.name == self.session.glyph_name)
            .and_then(|g| g.codepoint);
        let cjkv_em_box =
            vertical_metrics.is_some() || is_cjkv_glyph(&self.session.glyph_name, glyph_cp);
        let corner_previews = self
            .session
            .canonical_address()
            .and_then(|address| {
                let host = self
                    .font
                    .project
                    .document_layer(&address.glyph, &address.layer)?;
                let items = host.corner_components();
                if items.is_empty() {
                    return None;
                }
                Some(
                    items
                        .iter()
                        .filter_map(|item| {
                            let base = self
                                .font
                                .project
                                .document_layer(&item.name, &address.layer)?;
                            runebender::font::model::corner_components::evaluate_corner_component_path(
                                host, item, base,
                            )
                            .map(Arc::new)
                        })
                        .collect(),
                )
            })
            .unwrap_or_default();
        modes::glyph_editor::Underlay {
            background,
            reference,
            comparison_anchors: self
                .font
                .project
                .document_sources()
                .enumerate()
                .filter(|(index, _)| {
                    *index != self.font.active() && self.reference_layers.contains(index)
                })
                .filter_map(|(_, source)| {
                    self.font
                        .project
                        .document_layer(&self.session.glyph_name, &source.default_layer())
                })
                .flat_map(|layer| layer.anchors().map(|anchor| anchor.position()))
                .collect(),
            mark_cloud,
            proposal,
            brush_candidate,
            offset_preview: self.live_offset_preview(),
            corner_previews,
            image: self.placed_image(),
            guidelines,
            alignment_zones: self.font.font_info().metrics.alignment_zone_pairs(),
            incompatible: self.font.glyph_is_incompatible(&self.session.glyph_name)
                || self
                    .font
                    .winding_mismatch_detail(&self.session.glyph_name)
                    .is_some(),
            interpolation_kinks: self
                .font
                .interpolation_kink_points(&self.session.glyph_name),
            vertical_metrics,
            cjkv_em_box,
        }
    }

    /// The selection's reference point, at the picked corner.
    #[cfg(test)]
    pub(crate) fn coord_point(&self) -> Option<kurbo::Point> {
        let bounds = self.session.selection_bounds()?;
        Some(self.inspector.coord_quadrant.point_in_dspace_rect(bounds))
    }

    /// Refill the Coordinates fields from the selection.
    pub(crate) fn refresh_coord_bufs(&mut self) {
        self.inspector.anchor_name_draft = None;
        self.show_coord_bounds(self.session.selection_bounds());
    }

    /// Keep in-progress inspector text when a command leaves its geometry and anchor unchanged.
    pub(super) fn refresh_command_coordinates(&mut self) {
        if let Some((id, _)) = &self.inspector.anchor_name_draft
            && self.session.selected_anchor() != Some(*id)
        {
            self.inspector.anchor_name_draft = None;
        }
        let bounds = self.session.selection_bounds();
        if bounds != self.inspector.coord_bounds {
            self.show_coord_bounds(bounds);
        }
    }

    /// Pick a reference without modifying the selection or its drawing.
    pub(crate) fn set_coord_reference(&mut self, reference: Quadrant) {
        self.inspector.coord_quadrant = reference;
        self.show_coord_bounds(self.inspector.coord_bounds);
    }

    /// Whether the selected dimension can scale about the chosen reference.
    #[cfg(test)]
    pub(crate) fn can_resize_coords(&self, width: bool) -> bool {
        self.inspector
            .coord_bounds
            .and_then(|bounds| resizable_extent(bounds, width))
            .is_some()
    }

    fn show_coord_bounds(&mut self, bounds: Option<kurbo::Rect>) {
        self.inspector.coord_bounds = bounds;
        if let Some(bounds) = bounds {
            let reference = self.inspector.coord_quadrant;
            self.inspector.coord_x_buf = Coordinate::X.display(bounds, reference);
            self.inspector.coord_y_buf = Coordinate::Y.display(bounds, reference);
            self.inspector.coord_w_buf = Coordinate::Width.display(bounds, reference);
            self.inspector.coord_h_buf = Coordinate::Height.display(bounds, reference);
        } else {
            self.inspector.coord_x_buf.clear();
            self.inspector.coord_y_buf.clear();
            self.inspector.coord_w_buf.clear();
            self.inspector.coord_h_buf.clear();
        }
    }

    /// Commit the inspector's name to its selected anchor on the active layer.
    pub(crate) fn rename_anchor(&mut self, anchor: AnchorId, name: &str) {
        if !matches!(self.mode, Mode::Editor(_)) || self.session.selected_anchor() != Some(anchor) {
            return;
        }
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        match self
            .font
            .project
            .rename_document_anchor(&address, anchor, name)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.note.clear();
            }
            Ok(None) => {
                self.inspector.anchor_name_draft = None;
                self.note.clear();
            }
            Err(error) => self.note = format!("Rename anchor: {error}"),
        }
    }

    /// Move the selection so its reference point lands on the typed value.
    pub(crate) fn set_coord(&mut self, axis: usize, v: String) {
        if axis == 0 {
            self.inspector.coord_x_buf = v.clone();
        } else {
            self.inspector.coord_y_buf = v.clone();
        }
        self.apply_coordinate_edit(
            if axis == 0 {
                Coordinate::X
            } else {
                Coordinate::Y
            },
            &v,
        );
    }

    /// Resize selected points about the chosen reference, through the undoable transform path.
    #[cfg(test)]
    pub(crate) fn set_coord_size(&mut self, width: bool, value: String) {
        if width {
            self.inspector.coord_w_buf = value.clone();
        } else {
            self.inspector.coord_h_buf = value.clone();
        }
        self.apply_coordinate_edit(
            if width {
                Coordinate::Width
            } else {
                Coordinate::Height
            },
            &value,
        );
    }

    fn apply_coordinate_edit(&mut self, field: Coordinate, value: &str) {
        let (Ok(target), Some(bounds)) =
            (value.trim().parse::<f64>(), self.session.selection_bounds())
        else {
            return;
        };
        let Some(edit) = field.edit(bounds, self.inspector.coord_quadrant, target) else {
            return;
        };
        let before = self.inspector.coord_bounds;
        self.apply_op(|session| edit.apply(session));
        if self.inspector.coord_bounds == before {
            // A valid request can snap back to its original position or size.
            self.show_coord_bounds(before);
        }
    }

    pub(crate) fn refresh_metric_bufs(&mut self) {
        self.inspector.advance_buf = format!("{}", round_units(self.session.advance()));
        let (l, r) = metric_bufs(&self.session);
        self.inspector.lsb_buf = l;
        self.inspector.rsb_buf = r;
        let (v_adv, v_org) = self
            .session
            .canonical_address()
            .and_then(|address| {
                self.font
                    .project
                    .document_layer(&address.glyph, &address.layer)
            })
            .map(|layer| {
                let h = layer.height();
                let adv = if h > 0.0 {
                    format!("{}", round_units(h))
                } else {
                    String::new()
                };
                let org = layer
                    .vertical_origin()
                    .map(|value| format!("{}", round_units(value)))
                    .unwrap_or_default();
                (adv, org)
            })
            .unwrap_or_default();
        self.inspector.v_advance_buf = v_adv;
        self.inspector.v_origin_buf = v_org;
        let name = self.session.glyph_name.clone();
        self.inspector.kern1_buf = self.font.kern_group(&name, true);
        self.inspector.kern2_buf = self.font.kern_group(&name, false);
    }

    /// Set or clear the open glyph's vertical advance (`height` / `vmtx`) with full undo.
    pub(crate) fn set_v_advance_from_buf(&mut self, value: String) {
        self.inspector.v_advance_buf = value;
        let trimmed = self.inspector.v_advance_buf.trim().to_owned();
        let height = if trimmed.is_empty() {
            0.0
        } else if let Ok(parsed) = trimmed.parse::<f64>()
            && parsed.is_finite()
            && parsed >= 0.0
        {
            parsed
        } else {
            self.note = "Vertical advance must be a non-negative number".into();
            self.refresh_metric_bufs();
            return;
        };
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut transaction = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            if !transaction
                .draft_mut()
                .set_height(height)
                .map_err(|error| error.to_string())?
            {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("vertical advance", vec![transaction])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
            }
            Ok(None) => self.refresh_metric_bufs(),
            Err(error) => {
                self.note = format!("Vertical advance failed: {error}");
                self.refresh_metric_bufs();
            }
        }
    }

    /// Set or clear the open glyph's `public.verticalOrigin` (`VORG`) with full undo.
    pub(crate) fn set_v_origin_from_buf(&mut self, value: String) {
        self.inspector.v_origin_buf = value;
        let trimmed = self.inspector.v_origin_buf.trim().to_owned();
        let origin = if trimmed.is_empty() {
            None
        } else if let Ok(parsed) = trimmed.parse::<f64>()
            && parsed.is_finite()
        {
            Some(parsed)
        } else {
            self.note = "Vertical origin must be a number".into();
            self.refresh_metric_bufs();
            return;
        };
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut transaction = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            if !transaction
                .draft_mut()
                .set_vertical_origin(origin)
                .map_err(|error| error.to_string())?
            {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("vertical origin", vec![transaction])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
            }
            Ok(None) => self.refresh_metric_bufs(),
            Err(error) => {
                self.note = format!("Vertical origin failed: {error}");
                self.refresh_metric_bufs();
            }
        }
    }

    /// Update one smart/variable component axis value on the selected component with full undo.
    pub(crate) fn set_selected_smart_component_value(&mut self, axis: String, value: f64) {
        let Some(component_id) = self.session.selected_component else {
            return;
        };
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut transaction = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            if !transaction
                .draft_mut()
                .set_smart_component_value(component_id, &axis, Some(value))
                .map_err(|error| error.to_string())?
            {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("smart component axis", vec![transaction])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Smart component axis failed: {error}");
            }
        }
    }

    /// Clear all smart-axis overrides on the selected component so it returns to its default.
    pub(crate) fn reset_selected_smart_component_values(&mut self) {
        let Some(component_id) = self.session.selected_component else {
            return;
        };
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut transaction = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            if !transaction
                .draft_mut()
                .clear_smart_component_values(component_id)
                .map_err(|error| error.to_string())?
            {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("reset smart component axes", vec![transaction])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = "Reset component axes to default".into();
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Reset smart component failed: {error}");
            }
        }
    }

    /// Open the selected component's base glyph in its own tab.
    pub(crate) fn open_selected_component_base(&mut self) {
        let Some(component_id) = self.session.selected_component else {
            return;
        };
        let Some(address) = self.session.canonical_address() else {
            return;
        };
        let base = self
            .font
            .project
            .document_layer(&address.glyph, &address.layer)
            .and_then(|layer| {
                layer
                    .components()
                    .find(|component| component.id() == component_id)
                    .map(|component| component.reference().to_owned())
            });
        if let Some(base) = base {
            self.open_glyph_tab(&base);
        }
    }

    /// Declare or update a local smart/variable component axis on the open glyph's default layer.
    pub(crate) fn add_smart_axis_from_bufs(&mut self) {
        use runebender::font::model::smart_components::{SmartComponentAxes, SmartComponentAxis};

        let name = self.inspector.smart_axis.name_buf.trim().to_owned();
        if name.is_empty() {
            self.note = "Enter a smart axis name".into();
            return;
        }
        let min_text = self.inspector.smart_axis.min_buf.trim();
        let max_text = self.inspector.smart_axis.max_buf.trim();
        let bottom = if min_text.is_empty() {
            0.0
        } else {
            match min_text.parse::<f64>() {
                Ok(value) if value.is_finite() => value,
                _ => {
                    self.note = "Smart axis Min must be a finite number".into();
                    return;
                }
            }
        };
        let top = if max_text.is_empty() {
            100.0
        } else {
            match max_text.parse::<f64>() {
                Ok(value) if value.is_finite() => value,
                _ => {
                    self.note = "Smart axis Max must be a finite number".into();
                    return;
                }
            }
        };
        if (top - bottom).abs() < 1e-9 {
            self.note = "Smart axis Min and Max must differ".into();
            return;
        }
        let Ok(axis) = SmartComponentAxis::new(name.clone(), bottom, top, None) else {
            self.note = "Invalid smart axis definition".into();
            return;
        };
        let glyph = self.session.glyph_name.clone();
        let Some(address) = self.font.default_layer_address(&glyph) else {
            return;
        };
        let result = (|| {
            let mut transaction = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let mut axes = transaction
                .draft()
                .view()
                .smart_component_axes()
                .cloned()
                .unwrap_or_else(SmartComponentAxes::default);
            if !axes.upsert_axis(axis) {
                return Ok(None);
            }
            if !transaction.draft_mut().set_smart_component_axes(Some(axes)) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("add smart component axis", vec![transaction])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.inspector.smart_axis.name_buf.clear();
                self.inspector.smart_axis.min_buf.clear();
                self.inspector.smart_axis.max_buf.clear();
                self.refresh_open_glyph();
                self.note = format!("Added smart axis {name} ({bottom:.0}..{top:.0})");
            }
            Ok(None) => {
                self.note = format!("Smart axis {name} is unchanged");
            }
            Err(error) => {
                self.note = format!("Add smart axis failed: {error}");
            }
        }
    }

    /// Remove a local smart/variable component axis from the open glyph's default layer.
    pub(crate) fn remove_smart_axis(&mut self, axis_name: &str) {
        let glyph = self.session.glyph_name.clone();
        let Some(address) = self.font.default_layer_address(&glyph) else {
            return;
        };
        let result = (|| {
            let mut transaction = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let Some(mut axes) = transaction.draft().view().smart_component_axes().cloned() else {
                return Ok(None);
            };
            if !axes.remove_axis(axis_name) {
                return Ok(None);
            }
            let next = (!axes.is_empty()).then_some(axes);
            if !transaction.draft_mut().set_smart_component_axes(next) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("remove smart component axis", vec![transaction])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = format!("Removed smart axis {axis_name}");
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Remove smart axis failed: {error}");
            }
        }
    }

    /// Assign or clear the active backup layer's pole coordinate for one local smart axis.
    pub(crate) fn set_active_layer_smart_pole(&mut self, axis_name: &str, value: Option<f64>) {
        use runebender::font::model::smart_components::SmartComponentPole;

        if !self.editing_backup_layer() {
            return;
        }
        let glyph = self.session.glyph_name.clone();
        let Some(default_address) = self.font.default_layer_address(&glyph) else {
            return;
        };
        let Some(axis) = self
            .font
            .project
            .document_smart_component_axes(&glyph, &default_address.layer)
            .and_then(|axes| axes.axes().iter().find(|a| a.name() == axis_name).cloned())
        else {
            return;
        };
        let Some(layer_address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut transaction = self
                .font
                .project
                .begin_document_layer_transaction(&layer_address)
                .map_err(|error| error.to_string())?;
            let mut pole = transaction
                .draft()
                .view()
                .smart_component_pole()
                .cloned()
                .unwrap_or_else(SmartComponentPole::default);
            if !pole
                .set_coordinate(&axis, value)
                .map_err(|error| error.to_string())?
            {
                return Ok(None);
            }
            let next = (!pole.is_empty()).then_some(pole);
            if !transaction.draft_mut().set_smart_component_pole(next) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("smart component pole", vec![transaction])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Smart component pole failed: {error}");
            }
        }
    }

    /// Put the open glyph in a kerning group on one side. An empty name
    /// takes it out of the group.
    pub(crate) fn set_kern_group(&mut self, first_side: bool, value: String) {
        if first_side {
            self.inspector.kern1_buf = value.clone();
        } else {
            self.inspector.kern2_buf = value.clone();
        }
        let name = self.session.glyph_name.clone();
        let history = self.font_data_history_context();
        if self.font.set_kern_group(&name, first_side, value.trim()) {
            self.modified = true;
            self.finish_font_data_history(history, "kerning group");
        }
    }

    /// Store or clear a Glyphs-style metrics key (`=H`, `=|o`, `=n+10`, `==H` for active master
    /// only, or `=` to clear) and immediately run `Update Metrics` so dependent sidebearings sync live.
    pub(crate) fn set_metrics_key_from_buf(&mut self, slot: u8, raw: &str) {
        use runebender::font::model::glyph_metadata::{
            metrics_key_is_layer_local, parse_metrics_key,
        };

        let trimmed = raw.trim();
        let formula = if trimmed == "=" {
            None
        } else if parse_metrics_key(trimmed).is_some() {
            Some(trimmed.to_owned())
        } else {
            self.note = format!("Invalid metrics key: {trimmed}");
            self.refresh_metric_bufs();
            return;
        };
        let Some(active_address) = self.session.canonical_address().cloned() else {
            return;
        };
        let layer_local = self.editing_backup_layer() || metrics_key_is_layer_local(trimmed);
        let targets: Vec<runebender::font::variable::GlyphLayerAddress> = if layer_local {
            vec![active_address]
        } else {
            let glyph = &active_address.glyph;
            let all: Vec<_> = self
                .font
                .project
                .document_sources()
                .map(|source| source.default_layer())
                .filter(|layer| self.font.project.document_layer(glyph, layer).is_some())
                .map(|layer| runebender::font::variable::GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer,
                })
                .collect();
            if all.is_empty() {
                vec![active_address]
            } else {
                all
            }
        };
        let result = (|| {
            let mut transactions = Vec::new();
            for address in targets {
                let mut transaction = self
                    .font
                    .project
                    .begin_document_layer_transaction(&address)
                    .map_err(|error| error.to_string())?;
                let changed = match slot {
                    0 => transaction
                        .draft_mut()
                        .set_metrics_key(true, formula.clone())
                        .map_err(|error| error.to_string())?,
                    1 => transaction
                        .draft_mut()
                        .set_metrics_key(false, formula.clone())
                        .map_err(|error| error.to_string())?,
                    _ => transaction
                        .draft_mut()
                        .set_width_metrics_key(formula.clone())
                        .map_err(|error| error.to_string())?,
                };
                if changed {
                    transactions.push(transaction);
                }
            }
            if transactions.is_empty() {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("metrics key", transactions)
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                let scope = if layer_local {
                    DocumentGroupScope::Contextual
                } else {
                    DocumentGroupScope::Document
                };
                self.record_document_group(group, &change, scope);
                self.command_update_metrics();
                self.refresh_metric_bufs();
            }
            Ok(None) => {
                self.command_update_metrics();
                self.refresh_metric_bufs();
            }
            Err(error) => {
                self.note = format!("Metrics key failed: {error}");
                self.refresh_metric_bufs();
            }
        }
    }

    /// Whether any glyph in the active master has a metrics key referencing `changed_glyph`
    /// directly or through one of its kerning groups.
    fn has_metrics_key_dependents(&self, changed_glyph: &str) -> bool {
        use runebender::font::model::glyph_metadata::MetricsFormula;

        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return false;
        };
        let Some(layer) = self
            .font
            .project
            .document_source(source)
            .map(|view| view.default_layer())
        else {
            return false;
        };
        let groups: Vec<String> = self
            .font
            .project
            .document_font_metadata(source)
            .map(|metadata| {
                metadata
                    .groups()
                    .iter()
                    .filter(|(_, members)| members.iter().any(|m| m == changed_glyph))
                    .filter_map(|(name, _)| {
                        name.strip_prefix("public.kern1.")
                            .or_else(|| name.strip_prefix("public.kern2."))
                            .map(|short| format!("@{short}"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let references = |formula: Option<MetricsFormula>| {
            let Some(MetricsFormula::Reference { glyph, .. }) = formula else {
                return false;
            };
            glyph == changed_glyph || groups.iter().any(|group| group == &glyph)
        };
        for name in self.font.project.glyph_names() {
            if name == changed_glyph {
                continue;
            }
            let Some(view) = self.font.project.document_layer(name, &layer) else {
                continue;
            };
            if references(view.metrics_formula(true).ok().flatten())
                || references(view.metrics_formula(false).ok().flatten())
                || references(view.width_metrics_formula().ok().flatten())
            {
                return true;
            }
        }
        false
    }

    /// Re-run `Update Metrics` automatically when spacing on a glyph referenced by metrics keys changes.
    fn propagate_metrics_keys_if_referenced(&mut self, changed_glyph: &str) {
        if self.has_metrics_key_dependents(changed_glyph) {
            self.command_update_metrics();
        }
    }

    /// Set the left sidebearing: shift the glyph so its ink left edge sits at
    /// `v` (advance unchanged, so the right sidebearing moves), or store a `=...` metrics key.
    pub(crate) fn set_lsb_from_buf(&mut self, v: String) {
        self.inspector.lsb_buf = v;
        let trimmed = self.inspector.lsb_buf.trim().to_owned();
        if trimmed.starts_with('=') {
            self.set_metrics_key_from_buf(0, &trimmed);
            return;
        }
        if let Ok(t) = trimmed.parse::<f64>()
            && t.is_finite()
        {
            let changed_glyph = self.session.glyph_name.clone();
            let mut sess = (*self.session).clone();
            if let Some(sb) = sess.side_bearings() {
                let delta = t - sb.min_x;
                if delta == 0.0 {
                    return;
                }
                sess.shift_glyph(delta);
                sess.end_metric_drag();
                self.session = Arc::new(sess);
                self.refresh_open_glyph();
                self.propagate_metrics_keys_if_referenced(&changed_glyph);
                self.inspector.advance_buf = format!("{}", round_units(self.session.advance()));
                if let Some(sb2) = self.session.side_bearings() {
                    self.inspector.rsb_buf = format!("{}", sb2.rsb);
                }
            }
        }
    }

    /// Set the right sidebearing: change the advance so the gap past the ink
    /// right edge equals `v` (left sidebearing unchanged), or store a `=...` metrics key.
    pub(crate) fn set_rsb_from_buf(&mut self, v: String) {
        self.inspector.rsb_buf = v;
        let trimmed = self.inspector.rsb_buf.trim().to_owned();
        if trimmed.starts_with('=') {
            self.set_metrics_key_from_buf(1, &trimmed);
            return;
        }
        if let Ok(t) = trimmed.parse::<f64>()
            && t.is_finite()
        {
            let changed_glyph = self.session.glyph_name.clone();
            let mut sess = (*self.session).clone();
            if let Some(sb) = sess.side_bearings() {
                let advance = (sb.max_x + t).max(0.0);
                if advance == sess.advance() {
                    return;
                }
                sess.set_advance(advance);
                self.session = Arc::new(sess);
                self.refresh_open_glyph();
                self.propagate_metrics_keys_if_referenced(&changed_glyph);
                self.inspector.advance_buf = format!("{}", round_units(self.session.advance()));
            }
        }
    }

    /// Nudge the open glyph's left (`left = true`) or right (`left = false`) sidebearing by
    /// `delta` font units, preserving undo history and propagating live metrics keys.
    pub(crate) fn nudge_sidebearing(&mut self, left: bool, delta: f64) {
        if delta == 0.0 || !delta.is_finite() {
            return;
        }
        if let Some(sb) = self.session.side_bearings() {
            if left {
                let target = sb.min_x + delta;
                self.set_lsb_from_buf(format!("{target}"));
            } else {
                let rsb = self.session.advance() - sb.max_x;
                let target = (rsb + delta).max(0.0);
                self.set_rsb_from_buf(format!("{target}"));
            }
        } else if !left {
            let target = (self.session.advance() + delta).max(0.0);
            self.set_advance_from_buf(format!("{target}"));
        }
    }

    /// Populate the editor text line with a spacing/kerning context string around the open glyph
    /// and switch to the Text tool for immediate keyboard spacing and kerning.
    pub(crate) fn apply_spacing_context(&mut self, template: &str) {
        let name = self.session.glyph_name.clone();
        let codepoint = self
            .font
            .index_of(&name)
            .and_then(|index| self.font.glyphs.get(index))
            .and_then(|glyph| glyph.codepoint);
        let text = if template == "ARABIC" {
            let Some(ch) = codepoint else {
                return;
            };
            let ctx = runebender::text::contexts::context_text(
                ch,
                runebender::text::contexts::DEFAULT_PARTNER,
                &[],
            );
            if ctx.is_empty() { ch.to_string() } else { ctx }
        } else if let Some(ch) = codepoint {
            template.replace('?', &ch.to_string())
        } else {
            return;
        };
        self.set_editor_text(text);
        self.select_tool(Tool::Text);
    }

    pub(crate) fn set_unicode_from_buf(&mut self, v: String) {
        self.inspector.unicode_buf = v;
        let name = self.session.glyph_name.clone();
        self.set_unicode_across_masters(&name);
    }

    fn set_unicode_across_masters(&mut self, name: &str) {
        let Some(before) = self.font.glyph_codepoints(name) else {
            return;
        };
        let Ok(codepoints) = runebender::font::model::glyph_metadata::parse_codepoints(
            self.inspector.unicode_buf.trim(),
        ) else {
            return;
        };
        let after = vec![codepoints; before.len()];
        if before == after {
            return;
        }
        if self.apply_unicode_snapshot(name, &after) {
            self.note = format!("Updated Unicode for {name}");
        }
    }

    fn apply_unicode_snapshot(&mut self, name: &str, values: &[Vec<char>]) -> bool {
        if !self.font.set_glyph_codepoints(name, values) {
            return false;
        }
        let active = values.get(self.font.active()).cloned().unwrap_or_default();
        if let Some(address) = self.font.active_layer_address(name) {
            if self.session.glyph_name == name {
                let _ = Arc::make_mut(&mut self.session)
                    .reload_from_project(&self.font.project, &address);
            }
            for tab in &mut self.tabs {
                if tab.session.glyph_name == name {
                    let _ = Arc::make_mut(&mut tab.session)
                        .reload_from_project(&self.font.project, &address);
                }
            }
        }
        self.selected = self.font.index_of(name);
        if matches!(self.mode, Mode::Editor(_))
            && let Some(index) = self.selected
        {
            self.enter_editor_mode(index);
        }
        self.inspector.unicode_buf = active
            .first()
            .map(|codepoint| format!("{:04X}", *codepoint as u32))
            .unwrap_or_default();
        self.cells = Arc::new(cells_of(&self.font, &self.palette));
        self.modified = true;
        true
    }

    pub(crate) fn commit_rename(&mut self) {
        let new = self.inspector.name_buf.trim().to_string();
        self.rename_to(&self.session.glyph_name.clone(), &new);
    }

    /// Rename `old` to `new` everywhere, and keep the interface pointing
    /// at the glyph rather than at the name it used to have.
    pub(crate) fn rename_to(&mut self, old: &str, new: &str) {
        if new.is_empty() || new == old {
            return;
        }
        if !self.font.rename_glyph(old, new) {
            self.inspector.name_buf = old.to_string();
            self.note = format!("Cannot rename {old} to {new}");
            return;
        }
        self.refresh_renamed_glyph(old, new);
    }

    pub(super) fn refresh_renamed_glyph(&mut self, old: &str, new: &str) {
        // Tabs address their glyph by name, so every tab showing the
        // old one has to learn the new one or it points at nothing.
        for tab in &mut self.tabs {
            if tab.session.glyph_name == old
                && let Some(session) = Session::new_from_model(&self.font, new)
            {
                tab.session = Arc::new(session);
            }
        }
        self.cells = Arc::new(cells_of(&self.font, &self.palette));
        if let Some(i) = self.font.index_of(new) {
            self.selected = Some(i);
            if matches!(self.mode, Mode::Editor(_)) {
                self.enter_editor_mode(i);
                if let Some(sess) = Session::new_from_model(&self.font, new) {
                    self.session = Arc::new(sess);
                }
            }
        }
        self.modified = true;
        self.note = format!("Renamed {old} to {new}");
    }

    /// The overview panel writes to the highlighted cell, not to a
    /// session: in that mode no glyph is open. Each of these is the
    /// overview twin of an editor field.
    pub(crate) fn overview_rename(&mut self, v: String) {
        self.inspector.name_buf = v;
        let Some(old) = self
            .selected
            .and_then(|i| self.font.glyphs.get(i))
            .map(|g| g.name.clone())
        else {
            return;
        };
        let new = self.inspector.name_buf.trim().to_string();
        self.rename_to(&old, &new);
    }

    pub(crate) fn overview_set_unicode(&mut self, v: String) {
        self.inspector.unicode_buf = v;
        let name = self
            .selected
            .and_then(|index| self.font.glyphs.get(index))
            .map(|glyph| glyph.name.clone());
        if let Some(name) = name {
            self.set_unicode_across_masters(&name);
        }
    }

    pub(crate) fn overview_set_advance(&mut self, v: String) {
        self.inspector.advance_buf = v;
        let Ok(width) = self.inspector.advance_buf.trim().parse::<f64>() else {
            return;
        };
        if width.is_finite()
            && let Some(i) = self.selected
            && self.font.set_glyph_advance(i, width)
        {
            let changed = self.font.glyphs[i].name.clone();
            self.modified = true;
            self.refresh_glyph_entry(i);
            self.propagate_metrics_keys_if_referenced(&changed);
        }
    }

    pub(crate) fn set_mark(&mut self, label: Option<String>) {
        if matches!(self.mode, Mode::Overview) {
            let mut indices: Vec<usize> = if self.multi_selected.is_empty() {
                self.selected.into_iter().collect()
            } else {
                self.multi_selected.iter().copied().collect()
            };
            indices.sort_unstable();
            let Some(source) = self.font.project.source_id(self.font.active()) else {
                return;
            };
            let Some(layer) = self
                .font
                .project
                .document_source(source)
                .map(|source| source.default_layer())
            else {
                return;
            };
            let (mark_label, mark_color) = semantic_mark(label.as_deref());
            let mut edits = Vec::new();
            for index in indices {
                let Some(name) = self.font.glyphs.get(index).map(|glyph| glyph.name.clone()) else {
                    continue;
                };
                let address = runebender::font::variable::GlyphLayerAddress {
                    glyph: name.clone(),
                    layer: layer.clone(),
                };
                let Ok(mut transaction) =
                    self.font.project.begin_document_layer_transaction(&address)
                else {
                    continue;
                };
                if transaction.draft_mut().set_mark(mark_label, mark_color) != Ok(true) {
                    continue;
                }
                edits.push(transaction);
            }
            let Ok(Some((group, change))) = self
                .font
                .project
                .commit_document_layer_group("Set glyph mark", edits)
            else {
                return;
            };
            self.record_document_group(group, &change, DocumentGroupScope::Document);
            self.font.rebuild_cache();
            self.cells = Arc::new(cells_of(&self.font, &self.palette));
            self.modified = true;
            return;
        }
        let mut sess = (*self.session).clone();
        sess.set_mark(label.as_deref());
        self.session = Arc::new(sess);
        self.refresh_open_glyph();
    }

    pub(crate) fn set_advance_from_buf(&mut self, v: String) {
        self.inspector.advance_buf = v;
        let trimmed = self.inspector.advance_buf.trim().to_owned();
        if trimmed.starts_with('=') {
            self.set_metrics_key_from_buf(2, &trimmed);
            return;
        }
        if let Ok(w) = trimmed.parse::<f64>()
            && w.is_finite()
            && w.max(0.0) != self.session.advance()
        {
            let changed_glyph = self.session.glyph_name.clone();
            let mut sess = (*self.session).clone();
            sess.set_advance(w);
            self.session = Arc::new(sess);
            self.refresh_open_glyph();
            self.propagate_metrics_keys_if_referenced(&changed_glyph);
        }
    }
}

impl Workspace {
    /// The grid selection as names, the primary included.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    fn selection_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .multi_selected
            .iter()
            .filter_map(|&i| self.font.glyphs.get(i).map(|g| g.name.clone()))
            .collect();
        if let Some(name) = self
            .selected
            .and_then(|i| self.font.glyphs.get(i))
            .map(|g| g.name.clone())
            && !names.contains(&name)
        {
            names.push(name);
        }
        names.sort();
        names
    }

    /// Drop one kerning pair from the active master.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) fn delete_kern_pair(&mut self, first: &str, second: &str) {
        let history = self.font_data_history_context();
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return;
        };
        let (Some(first), Some(second)) = (
            kerning_participant(first, KerningSide::First),
            kerning_participant(second, KerningSide::Second),
        ) else {
            return;
        };
        let Some(mut metadata) = self.font.project.document_font_metadata(source).cloned() else {
            return;
        };
        if metadata.set_kerning_pair(first.clone(), second.clone(), None) != Ok(true) {
            return;
        }
        if !matches!(
            self.font
                .project
                .edit_document_source_metadata(source, |draft| {
                    draft.set_font_metadata(metadata);
                    Ok(())
                }),
            Ok(runebender::font::project::DocumentEditOutcome::Changed { .. })
        ) {
            return;
        }
        self.modified = true;
        self.note = format!("Removed {} · {}", first.as_raw_name(), second.as_raw_name());
        self.finish_font_data_history(history, "kerning pair deletion");
    }

    /// Set the pair in the Kerning section's editor row, on the
    /// active master. Enter in any of its three fields.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) fn set_kern_pair_from_bufs(&mut self) {
        let history = self.font_data_history_context();
        let first = self.inspector.kern_first_buf.trim().to_string();
        let second = self.inspector.kern_second_buf.trim().to_string();
        let Ok(value) = self.inspector.kern_value_buf.trim().parse::<f64>() else {
            self.note = "kerning value is not a number".into();
            return;
        };
        if !value.is_finite() {
            self.note = "kerning value must be finite".into();
            return;
        }
        let (Some(first_participant), Some(second_participant)) = (
            kerning_participant(&first, KerningSide::First),
            kerning_participant(&second, KerningSide::Second),
        ) else {
            self.note = "a kerning pair needs two names".into();
            return;
        };
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return;
        };
        let Some(mut metadata) = self.font.project.document_font_metadata(source).cloned() else {
            return;
        };
        match metadata.set_kerning_pair(first_participant, second_participant, Some(value)) {
            Ok(false) => {
                self.note = format!("{first} · {second} already equals {value}");
                return;
            }
            Ok(true) => {}
            Err(error) => {
                self.note = error.to_string();
                return;
            }
        }
        if !matches!(
            self.font
                .project
                .edit_document_source_metadata(source, |draft| {
                    draft.set_font_metadata(metadata);
                    Ok(())
                }),
            Ok(runebender::font::project::DocumentEditOutcome::Changed { .. })
        ) {
            self.note = format!("{first} · {second} already equals {value}");
            return;
        }
        self.modified = true;
        self.note = format!("{first} \u{00b7} {second} = {value}");
        self.finish_font_data_history(history, "kerning pair");
    }

    /// Add the grid selection to a kerning group, on every master.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) fn add_selection_to_group(&mut self, first_side: bool, group: &str) {
        let history = self.font_data_history_context();
        let names = self.selection_names();
        if names.is_empty() {
            self.note = "Select glyphs in the grid first".into();
            return;
        }
        let side = if first_side {
            KerningSide::First
        } else {
            KerningSide::Second
        };
        let mut added = 0_usize;
        let sources: Vec<_> = self
            .font
            .project
            .document_sources()
            .map(|source| source.id())
            .collect();
        for source in sources {
            let Some(mut metadata) = self.font.project.document_font_metadata(source).cloned()
            else {
                continue;
            };
            let mut source_added = 0_usize;
            for name in &names {
                if metadata.set_kerning_group(name, side, Some(group)) == Ok(true) {
                    source_added += 1;
                }
            }
            if source_added > 0
                && matches!(
                    self.font
                        .project
                        .edit_document_source_metadata(source, |draft| {
                            draft.set_font_metadata(metadata);
                            Ok(())
                        }),
                    Ok(runebender::font::project::DocumentEditOutcome::Changed { .. })
                )
            {
                added += source_added;
            }
        }
        if added == 0 {
            self.note = format!("@{group}: selection already present");
            return;
        }
        self.modified = true;
        self.note = format!("@{group}: {added} membership(s) added");
        self.finish_font_data_history(history, "kerning group membership");
    }

    /// Drop one glyph from a kerning group, on every master. An
    /// emptied group is removed.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) fn remove_from_group(&mut self, full_group: &str, member: &str) {
        let history = self.font_data_history_context();
        let mut removed = 0_usize;
        let sources: Vec<_> = self
            .font
            .project
            .document_sources()
            .map(|source| source.id())
            .collect();
        for source in sources {
            let Some(mut metadata) = self.font.project.document_font_metadata(source).cloned()
            else {
                continue;
            };
            let Some(current) = metadata.groups().get(full_group) else {
                continue;
            };
            let members: Vec<_> = current
                .iter()
                .filter(|candidate| candidate.as_str() != member)
                .cloned()
                .collect();
            if members.len() == current.len() {
                continue;
            }
            let changed = if members.is_empty() {
                metadata.remove_group(full_group)
            } else {
                metadata.set_group(full_group, members)
            };
            if changed == Ok(true)
                && matches!(
                    self.font
                        .project
                        .edit_document_source_metadata(source, |draft| {
                            draft.set_font_metadata(metadata);
                            Ok(())
                        }),
                    Ok(runebender::font::project::DocumentEditOutcome::Changed { .. })
                )
            {
                removed += 1;
            }
        }
        if removed == 0 {
            return;
        }
        self.modified = true;
        self.note = format!("Removed {member} from {removed} group membership(s)");
        self.finish_font_data_history(history, "kerning group membership");
    }

    /// A new kerning group from the Groups field, holding the grid selection.
    ///
    /// Prefixing the name with `|` (for example `|o`) creates a right-side (`public.kern2`) group;
    /// otherwise a left-side (`public.kern1`) group is created.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) fn new_group_from_buf(&mut self) {
        let raw = self.inspector.group_name_buf.trim();
        let (first_side, stripped) = match raw.strip_prefix('|') {
            Some(rest) => (false, rest.trim()),
            None => (true, raw),
        };
        let group = stripped.trim_start_matches('@').to_string();
        if group.is_empty() {
            return;
        }
        self.add_selection_to_group(first_side, &group);
        self.inspector.group_name_buf.clear();
    }

    /// Refresh the Font Info & Advanced text buffers from the active master.
    pub(crate) fn sync_font_info_bufs(&mut self) {
        self.inspector.font_info =
            crate::application::state::workspace::FontInfoDrafts::from_info(self.font.font_info());
    }

    /// Commit one editable Font Info or Advanced metric field on the active master with full undo.
    pub(crate) fn commit_font_info_field(
        &mut self,
        field: crate::application::state::workspace::FontInfoField,
        raw: String,
    ) {
        use crate::application::state::workspace::FontInfoField as F;
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return;
        };
        let trimmed = raw.trim();
        let opt_str = || (!trimmed.is_empty()).then(|| trimmed.to_owned());
        let parse_opt_f64 = |label: &str| -> Result<Option<f64>, String> {
            if trimmed.is_empty() {
                return Ok(None);
            }
            let value = trimmed
                .parse::<f64>()
                .map_err(|_| format!("{label} must be a number"))?;
            if !value.is_finite() {
                return Err(format!("{label} must be finite"));
            }
            Ok(Some(value))
        };
        let parse_opt_i32 = |label: &str| -> Result<Option<i32>, String> {
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<i32>()
                .map(Some)
                .map_err(|_| format!("{label} must be an integer"))
        };
        let parse_opt_u32 = |label: &str| -> Result<Option<u32>, String> {
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<u32>()
                .map(Some)
                .map_err(|_| format!("{label} must be a non-negative integer"))
        };
        let parse_opt_f64_list =
            |label: &str, require_even: bool| -> Result<Option<Vec<f64>>, String> {
                if trimmed.is_empty() {
                    return Ok(None);
                }
                let mut values = Vec::new();
                for token in trimmed.split(|c: char| c.is_whitespace() || c == ',') {
                    if token.is_empty() {
                        continue;
                    }
                    let value = token
                        .parse::<f64>()
                        .map_err(|_| format!("{label} must be space-separated numbers"))?;
                    if !value.is_finite() {
                        return Err(format!("{label} values must be finite"));
                    }
                    values.push(value);
                }
                if require_even && values.len() % 2 != 0 {
                    return Err(format!("{label} must contain bottom/top pairs"));
                }
                Ok((!values.is_empty()).then_some(values))
            };

        let parse_opt_width_class = || -> Result<Option<OpenTypeWidthClass>, String> {
            if trimmed.is_empty() {
                return Ok(None);
            }
            let code = trimmed
                .parse::<u8>()
                .map_err(|_| "Width class must be an integer 1–9".to_owned())?;
            match code {
                1 => Ok(Some(OpenTypeWidthClass::UltraCondensed)),
                2 => Ok(Some(OpenTypeWidthClass::ExtraCondensed)),
                3 => Ok(Some(OpenTypeWidthClass::Condensed)),
                4 => Ok(Some(OpenTypeWidthClass::SemiCondensed)),
                5 => Ok(Some(OpenTypeWidthClass::Normal)),
                6 => Ok(Some(OpenTypeWidthClass::SemiExpanded)),
                7 => Ok(Some(OpenTypeWidthClass::Expanded)),
                8 => Ok(Some(OpenTypeWidthClass::ExtraExpanded)),
                9 => Ok(Some(OpenTypeWidthClass::UltraExpanded)),
                _ => Err("Width class must be 1–9".into()),
            }
        };
        let parse_opt_version = || -> Result<(Option<i32>, Option<u32>), String> {
            if trimmed.is_empty() {
                return Ok((None, None));
            }
            if let Some((maj_str, min_str)) = trimmed.split_once('.') {
                let major = maj_str
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| "Version must be major.minor (e.g. 1.0)".to_owned())?;
                let minor = min_str
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| "Version must be major.minor (e.g. 1.0)".to_owned())?;
                Ok((Some(i32::from(major)), Some(u32::from(minor))))
            } else {
                let major = trimmed
                    .parse::<u16>()
                    .map_err(|_| "Version must be major.minor (e.g. 1.0)".to_owned())?;
                Ok((Some(i32::from(major)), Some(0)))
            }
        };

        let history = self.font_data_history_context();
        let mut parse_error: Option<String> = None;
        let outcome = self
            .font
            .project
            .edit_document_source_metadata(source, |draft| {
                let mut info = draft.font_info().clone();
                let result: Result<(), String> = match field {
                    F::FamilyName => {
                        info.names.family_name = opt_str();
                        Ok(())
                    }
                    F::StyleName => {
                        info.names.style_name = opt_str();
                        Ok(())
                    }
                    F::Upm => parse_opt_f64("UPM").and_then(|v| {
                        if v.is_some_and(|n| n <= 0.0) {
                            Err("UPM must be positive".into())
                        } else {
                            info.metrics.units_per_em = v;
                            Ok(())
                        }
                    }),
                    F::ItalicAngle => parse_opt_f64("Italic angle").map(|v| {
                        info.metrics.italic_angle = v;
                    }),
                    F::Ascender => parse_opt_f64("Ascender").map(|v| {
                        info.metrics.ascender = v;
                    }),
                    F::Descender => parse_opt_f64("Descender").map(|v| {
                        info.metrics.descender = v;
                    }),
                    F::XHeight => parse_opt_f64("x-height").map(|v| {
                        info.metrics.x_height = v;
                    }),
                    F::CapHeight => parse_opt_f64("Cap height").map(|v| {
                        info.metrics.cap_height = v;
                    }),
                    F::TypoAsc => parse_opt_i32("typoAsc").map(|v| {
                        info.open_type_metrics.typo_ascender = v;
                    }),
                    F::TypoDesc => parse_opt_i32("typoDesc").map(|v| {
                        info.open_type_metrics.typo_descender = v;
                    }),
                    F::HheaAsc => parse_opt_i32("hheaAsc").map(|v| {
                        info.open_type_metrics.hhea_ascender = v;
                    }),
                    F::HheaDesc => parse_opt_i32("hheaDesc").map(|v| {
                        info.open_type_metrics.hhea_descender = v;
                    }),
                    F::WinAsc => parse_opt_u32("winAsc").map(|v| {
                        info.open_type_metrics.win_ascent = v;
                    }),
                    F::WinDesc => parse_opt_u32("winDesc").map(|v| {
                        info.open_type_metrics.win_descent = v;
                    }),
                    F::VheaAsc => parse_opt_i32("vheaAsc").map(|v| {
                        info.open_type_metrics.vhea_ascender = v;
                    }),
                    F::VheaDesc => parse_opt_i32("vheaDesc").map(|v| {
                        info.open_type_metrics.vhea_descender = v;
                    }),
                    F::VheaGap => parse_opt_i32("vheaGap").map(|v| {
                        info.open_type_metrics.vhea_line_gap = v;
                    }),
                    F::BlueValues => parse_opt_f64_list("BlueValues", true).map(|v| {
                        info.metrics.postscript_blue_values = v;
                    }),
                    F::OtherBlues => parse_opt_f64_list("OtherBlues", true).map(|v| {
                        info.metrics.postscript_other_blues = v;
                    }),
                    F::StemSnapH => parse_opt_f64_list("StemSnapH", false).map(|v| {
                        info.metrics.postscript_stem_snap_h = v;
                    }),
                    F::StemSnapV => parse_opt_f64_list("StemSnapV", false).map(|v| {
                        info.metrics.postscript_stem_snap_v = v;
                    }),
                    F::WeightClass => parse_opt_u32("Weight class").and_then(|v| {
                        if v.is_some_and(|n| !(1..=1000).contains(&n)) {
                            Err("Weight class must be 1–1000".into())
                        } else {
                            info.open_type.weight_class = v;
                            Ok(())
                        }
                    }),
                    F::WidthClass => parse_opt_width_class().map(|v| {
                        info.open_type.width_class = v;
                    }),
                    F::VendorId => {
                        if trimmed.is_empty() {
                            info.open_type.vendor_id = None;
                            Ok(())
                        } else if trimmed.len() <= 4
                            && trimmed.bytes().all(|byte| (0x20..=0x7E).contains(&byte))
                        {
                            info.open_type.vendor_id = Some(trimmed.to_owned());
                            Ok(())
                        } else {
                            Err("Vendor ID must be 1–4 printable ASCII characters".into())
                        }
                    }
                    F::Copyright => {
                        info.names.copyright = opt_str();
                        Ok(())
                    }
                    F::License => {
                        info.names.license = opt_str();
                        Ok(())
                    }
                    F::LicenseUrl => {
                        info.names.license_url = opt_str();
                        Ok(())
                    }
                    F::Designer => {
                        info.names.designer = opt_str();
                        Ok(())
                    }
                    F::DesignerUrl => {
                        info.names.designer_url = opt_str();
                        Ok(())
                    }
                    F::Manufacturer => {
                        info.names.manufacturer = opt_str();
                        Ok(())
                    }
                    F::Version => parse_opt_version().map(|(major, minor)| {
                        info.version_major = major;
                        info.version_minor = minor;
                    }),
                    F::Description => {
                        info.names.description = opt_str();
                        Ok(())
                    }
                };
                if let Err(err) = result {
                    parse_error = Some(err);
                    return Ok(());
                }
                draft.set_font_info(info);
                Ok(())
            });

        if let Some(err) = parse_error {
            self.note = err;
            self.sync_font_info_bufs();
            return;
        }
        let metrics_field = !matches!(
            field,
            F::FamilyName
                | F::StyleName
                | F::WeightClass
                | F::WidthClass
                | F::VendorId
                | F::Copyright
                | F::License
                | F::LicenseUrl
                | F::Designer
                | F::DesignerUrl
                | F::Manufacturer
                | F::Version
                | F::Description
        );
        match outcome {
            Ok(runebender::font::project::DocumentEditOutcome::Changed { .. }) => {
                self.modified = true;
                let updated = crate::application::controller::session::Metrics::of_canonical(
                    self.font.font_info(),
                );
                Arc::make_mut(&mut self.session).metrics = updated;
                for tab in &mut self.tabs {
                    Arc::make_mut(&mut tab.session).metrics = updated;
                }
                if metrics_field {
                    self.font.rebuild_cache();
                    self.cells = Arc::new(cells_of(&self.font, &self.palette));
                }
                self.sync_font_info_bufs();
                self.finish_font_data_history(history, "font info");
            }
            Ok(runebender::font::project::DocumentEditOutcome::Unchanged { .. }) => {
                self.sync_font_info_bufs();
            }
            Err(error) => {
                self.note = format!("Font info update failed: {error}");
                self.sync_font_info_bufs();
            }
        }
    }

    /// Toggle `USE_TYPO_METRICS` (`OS/2.fsSelection` bit 7) on the active master with full undo.
    pub(crate) fn set_font_info_use_typo_metrics(&mut self, enabled: bool) {
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return;
        };
        let history = self.font_data_history_context();
        let outcome = self
            .font
            .project
            .edit_document_source_metadata(source, |draft| {
                let mut info = draft.font_info().clone();
                if enabled {
                    let bits = info.open_type.fs_selection.get_or_insert_with(Vec::new);
                    if !bits.contains(&7) {
                        bits.push(7);
                    }
                } else if let Some(bits) = &mut info.open_type.fs_selection {
                    bits.retain(|&bit| bit != 7);
                    if bits.is_empty() {
                        info.open_type.fs_selection = None;
                    }
                }
                draft.set_font_info(info);
                Ok(())
            });
        match outcome {
            Ok(runebender::font::project::DocumentEditOutcome::Changed { .. }) => {
                self.modified = true;
                self.sync_font_info_bufs();
                self.finish_font_data_history(history, "font info");
            }
            Ok(runebender::font::project::DocumentEditOutcome::Unchanged { .. }) => {
                self.sync_font_info_bufs();
            }
            Err(error) => {
                self.note = format!("Font info update failed: {error}");
                self.sync_font_info_bufs();
            }
        }
    }

    /// Toggle whether `name` participates in export (`public.skipExportGlyphs`) with full undo.
    pub(crate) fn set_glyph_exported(&mut self, name: &str, exported: bool) {
        match self
            .font
            .project
            .set_document_glyph_exported(name, exported)
        {
            Ok(true) => {
                self.modified = true;
                self.font.rebuild_cache();
                self.cells = Arc::new(cells_of(&self.font, &self.palette));
                self.note = if exported {
                    format!("{name} will export")
                } else {
                    format!("{name} marked non-exporting")
                };
            }
            Ok(false) => {}
            Err(error) => self.note = format!("Export flag failed: {error}"),
        }
    }

    /// Set or clear the explicit production name of `name` (`public.postscriptNames`) with undo.
    pub(crate) fn set_glyph_production_name(&mut self, name: &str, raw: String) {
        let trimmed = raw.trim();
        let value = (!trimmed.is_empty()).then_some(trimmed);
        match self
            .font
            .project
            .set_document_glyph_production_name(name, value)
        {
            Ok(true) => {
                self.inspector.production_name_draft = None;
                self.modified = true;
                self.note = match value {
                    Some(prod) => format!("Production name for {name} set to {prod}"),
                    None => format!("Cleared production name for {name}"),
                };
            }
            Ok(false) => {
                self.inspector.production_name_draft = None;
            }
            Err(error) => {
                self.inspector.production_name_draft = None;
                self.note = format!("Production name failed: {error}");
            }
        }
    }

    /// Align selected points and anchors to an edge or center line with full undo.
    #[allow(
        dead_code,
        reason = "retained while inspector transform controls are reorganized"
    )]
    pub(crate) fn command_align_selected(&mut self, axis: AlignAxis) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let points: Vec<_> = self.session.selection.iter().copied().collect();
        let anchors: Vec<_> = self.session.selected_anchors.iter().copied().collect();
        if points.len() + anchors.len() < 2 {
            self.note = "Select at least two points or anchors to align".into();
            return;
        }
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let changed = tx
                .draft_mut()
                .align_selected(&points, &anchors, axis)
                .map_err(|error| error.to_string())?;
            if !changed {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("align selection", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                let label = match axis {
                    AlignAxis::Left => "Left",
                    AlignAxis::CenterX => "Center X",
                    AlignAxis::Right => "Right",
                    AlignAxis::Top => "Top",
                    AlignAxis::CenterY => "Center Y",
                    AlignAxis::Bottom => "Bottom",
                };
                self.note = format!("Aligned selection ({label})");
            }
            Ok(None) => self.note = "Selection is already aligned".into(),
            Err(error) => self.note = format!("Align failed: {error}"),
        }
    }

    /// Distribute three or more selected points and anchors evenly along one axis with full undo.
    #[allow(
        dead_code,
        reason = "retained while inspector transform controls are reorganized"
    )]
    pub(crate) fn command_distribute_selected(&mut self, horizontal: bool) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let points: Vec<_> = self.session.selection.iter().copied().collect();
        let anchors: Vec<_> = self.session.selected_anchors.iter().copied().collect();
        if points.len() + anchors.len() < 3 {
            self.note = "Select at least three points or anchors to distribute".into();
            return;
        }
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let changed = tx
                .draft_mut()
                .distribute_selected(&points, &anchors, horizontal)
                .map_err(|error| error.to_string())?;
            if !changed {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("distribute selection", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = if horizontal {
                    "Distributed selection horizontally"
                } else {
                    "Distributed selection vertically"
                }
                .into();
            }
            Ok(None) => self.note = "Selection is already evenly distributed".into(),
            Err(error) => self.note = format!("Distribute failed: {error}"),
        }
    }

    /// Rotate selected points and anchors (or the whole layer) by the angle in `rotate_deg_buf`.
    pub(crate) fn command_rotate_selected_buf(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let raw = self.inspector.rotate_deg_buf.trim();
        if raw.is_empty() {
            return;
        }
        let Ok(degrees) = raw.trim_end_matches('°').trim().parse::<f64>() else {
            self.note = "Rotation angle must be a number in degrees".into();
            return;
        };
        if !degrees.is_finite() {
            self.note = "Rotation angle must be finite".into();
            return;
        }
        if degrees.rem_euclid(360.0) == 0.0 {
            self.note = "Rotation angle is 0°".into();
            return;
        }
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let points: Vec<_> = self.session.selection.iter().copied().collect();
        let anchors: Vec<_> = self.session.selected_anchors.iter().copied().collect();
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let changed = tx
                .draft_mut()
                .rotate_selected(&points, &anchors, degrees, None)
                .map_err(|error| error.to_string())?;
            if !changed {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("rotate selection", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = format!("Rotated {degrees}°");
            }
            Ok(None) => self.note = "Nothing to rotate".into(),
            Err(error) => self.note = format!("Rotate failed: {error}"),
        }
    }

    /// Scale selected points and anchors (or the whole layer) by the percentage in `scale_pct_buf`.
    pub(crate) fn command_scale_selected_buf(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let raw = self.inspector.scale_pct_buf.trim();
        if raw.is_empty() {
            return;
        }
        let tokens: Vec<&str> = raw
            .split(|c: char| c == ',' || c.is_whitespace())
            .map(|token| token.trim_end_matches('%').trim())
            .filter(|token| !token.is_empty())
            .collect();
        let parse_pct = |token: &str| -> Result<f64, String> {
            let pct = token
                .parse::<f64>()
                .map_err(|_| "Scale % must be a number (e.g. 110 or 110,95)".to_owned())?;
            if !pct.is_finite() || pct == 0.0 {
                return Err("Scale % must be a finite non-zero percentage".into());
            }
            Ok(pct / 100.0)
        };
        let (sx, sy) = match tokens.as_slice() {
            [] => return,
            [uniform] => match parse_pct(uniform) {
                Ok(scale) => (scale, scale),
                Err(error) => {
                    self.note = error;
                    return;
                }
            },
            [x_tok, y_tok] => match (parse_pct(x_tok), parse_pct(y_tok)) {
                (Ok(sx), Ok(sy)) => (sx, sy),
                (Err(error), _) | (_, Err(error)) => {
                    self.note = error;
                    return;
                }
            },
            _ => {
                self.note = "Scale % expects one value or two (x,y)".into();
                return;
            }
        };
        if (sx - 1.0).abs() < 1e-12 && (sy - 1.0).abs() < 1e-12 {
            self.note = "Scale is 100%".into();
            return;
        }
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let points: Vec<_> = self.session.selection.iter().copied().collect();
        let anchors: Vec<_> = self.session.selected_anchors.iter().copied().collect();
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let changed = tx
                .draft_mut()
                .scale_selected(&points, &anchors, sx, sy, None)
                .map_err(|error| error.to_string())?;
            if !changed {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("scale selection", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = format!("Scaled {:.0}% × {:.0}%", sx * 100.0, sy * 100.0);
            }
            Ok(None) => self.note = "Nothing to scale".into(),
            Err(error) => self.note = format!("Scale failed: {error}"),
        }
    }

    /// Add one horizontal or vertical glyph-local guideline on the active layer with full undo.
    pub(crate) fn command_add_local_guideline(&mut self, horizontal: bool) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let guideline = if horizontal {
            let y = self.session.selection_bounds().map_or_else(
                || self.font.font_info().metrics.resolved().x_height.round(),
                |bounds| bounds.center().y.round(),
            );
            CanonicalGuideline {
                x: None,
                y: Some(y),
                angle: 0.0,
                name: None,
                is_global: false,
            }
        } else {
            let x = self.session.selection_bounds().map_or_else(
                || (self.session.advance() * 0.5).round(),
                |bounds| bounds.center().x.round(),
            );
            CanonicalGuideline {
                x: Some(x),
                y: None,
                angle: 90.0,
                name: None,
                is_global: false,
            }
        };
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            if !tx.draft_mut().add_guideline(guideline) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("add guideline", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = if horizontal {
                    "Added horizontal guideline"
                } else {
                    "Added vertical guideline"
                }
                .into();
            }
            Ok(None) => {}
            Err(error) => self.note = format!("Add guideline failed: {error}"),
        }
    }

    /// Remove a glyph-local guideline by index on the active layer with full undo.
    pub(crate) fn command_remove_local_guideline(&mut self, index: usize) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            if !tx.draft_mut().remove_guideline(index) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("remove guideline", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = "Removed local guideline".into();
            }
            Ok(None) => {}
            Err(error) => self.note = format!("Remove guideline failed: {error}"),
        }
    }

    /// Whether the open glyph is currently editing its UFO background layer.
    pub(crate) fn editing_background_layer(&self) -> bool {
        self.font
            .active_layer_address(&self.session.glyph_name)
            .is_some_and(|address| {
                address.layer.name == "public.background"
                    || address.layer.name.eq_ignore_ascii_case("background")
            })
    }

    /// Switch the editor directly onto `public.background`, or back to the default master layer.
    pub(crate) fn command_toggle_edit_background(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        let glyph = self.session.glyph_name.clone();
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return;
        };
        let Some(master) = self
            .font
            .project
            .document_source(source)
            .map(|view| view.default_layer())
        else {
            return;
        };
        if self.editing_background_layer() {
            self.edit_glyph_layer(&master);
            self.note = "Editing foreground layer".into();
            return;
        }
        if let Some((bg_layer, _)) = self.font.project.document_background_layer(&glyph, source) {
            self.show_background = true;
            self.edit_glyph_layer(&bg_layer);
            self.note = format!("Editing background layer ({})", bg_layer.name);
            return;
        }
        let default_address = runebender::font::variable::GlyphLayerAddress {
            glyph: glyph.clone(),
            layer: master,
        };
        match self
            .font
            .project
            .copy_document_layer_to_background(&default_address)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.modified = true;
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Edit background failed: {error}");
                return;
            }
        }
        if let Some((bg_layer, _)) = self.font.project.document_background_layer(&glyph, source) {
            self.show_background = true;
            self.edit_glyph_layer(&bg_layer);
            self.note = format!("Editing background layer ({})", bg_layer.name);
        }
    }

    /// Apply one guarded QA remediation (`add_extrema`, `correct_contour_direction`,
    /// `remove_overlaps`, `fix_compatibility`, `fix_interpolation_kinks`, `tidy_contours`,
    /// `round_coordinates`, `sync_vertical_metrics`, or `sync_nbsp_width`) as one undoable step.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "vertical font metrics fit safely in signed/unsigned 32-bit OpenType integers"
    )]
    pub(crate) fn apply_qa_remediation(&mut self, operation: &str, glyphs: Vec<String>) -> usize {
        use kurbo::Shape as _;
        use runebender::font::variable::GlyphLayerAddress;

        if operation == "sync_vertical_metrics" {
            let sources: Vec<_> = self
                .font
                .project
                .document_sources()
                .map(|s| s.id())
                .collect();
            if sources.is_empty() {
                return 0;
            }
            let mut max_y = f64::NEG_INFINITY;
            let mut min_y = f64::INFINITY;
            for source_id in &sources {
                if let Some(meta) = self.font.project.document_source(*source_id) {
                    let layer_id = meta.default_layer();
                    for name in self.font.project.glyph_names() {
                        if let Some(layer) = self.font.project.document_layer(name, &layer_id) {
                            for contour in layer.contours() {
                                let bb =
                                    runebender::outline::glyph_paths::ordinary_contour_to_bezpath(
                                        contour,
                                    )
                                    .bounding_box();
                                if bb.width() > 0.0 || bb.height() > 0.0 {
                                    max_y = max_y.max(bb.y1);
                                    min_y = min_y.min(bb.y0);
                                }
                            }
                        }
                    }
                }
            }
            let history = self.font_data_history_context();
            let mut changed_sources = 0_usize;
            for source_id in sources {
                let outcome = self
                    .font
                    .project
                    .edit_document_source_metadata(source_id, |draft| {
                        let mut info = draft.font_info().clone();
                        let asc = info.metrics.ascender.unwrap_or(800.0).round() as i32;
                        let desc = info.metrics.descender.unwrap_or(-200.0).round() as i32;
                        let win_asc = if max_y.is_finite() {
                            max_y.ceil().max(f64::from(asc)).max(0.0) as u32
                        } else {
                            asc.max(0) as u32
                        };
                        let win_desc = if min_y.is_finite() {
                            (-min_y).ceil().max(f64::from(-desc)).max(0.0) as u32
                        } else {
                            (-desc).max(0) as u32
                        };
                        info.open_type_metrics.typo_ascender = Some(asc);
                        info.open_type_metrics.typo_descender = Some(desc);
                        info.open_type_metrics.typo_line_gap = Some(0);
                        info.open_type_metrics.hhea_ascender = Some(asc);
                        info.open_type_metrics.hhea_descender = Some(desc);
                        info.open_type_metrics.hhea_line_gap = Some(0);
                        info.open_type_metrics.win_ascent = Some(win_asc);
                        info.open_type_metrics.win_descent = Some(win_desc);
                        draft.set_font_info(info);
                        Ok(())
                    });
                if matches!(
                    outcome,
                    Ok(runebender::font::project::DocumentEditOutcome::Changed { .. })
                ) {
                    changed_sources += 1;
                }
            }
            if changed_sources == 0 {
                self.note = "Vertical metrics are already synced across all masters".into();
                return 0;
            }
            self.modified = true;
            let updated = crate::application::controller::session::Metrics::of_canonical(
                self.font.font_info(),
            );
            Arc::make_mut(&mut self.session).metrics = updated;
            for tab in &mut self.tabs {
                Arc::make_mut(&mut tab.session).metrics = updated;
            }
            self.sync_font_info_bufs();
            self.finish_font_data_history(history, "QA fix: sync vertical metrics");
            self.note = format!(
                "Synced OS/2 Typo, hhea, and Win vertical metrics across {changed_sources} master(s)"
            );
            return changed_sources;
        }

        if operation == "sync_nbsp_width" {
            let mut transactions = Vec::new();
            let mut changed_names = Vec::new();
            for source in self.font.project.document_sources() {
                let layer = source.default_layer();
                let Some(space_name) = self.font.project.glyph_names().find(|name| {
                    self.font
                        .project
                        .document_layer(name, &layer)
                        .is_some_and(|l| l.codepoints().any(|c| c == ' '))
                }) else {
                    continue;
                };
                let Some(nbsp_name) = self.font.project.glyph_names().find(|name| {
                    self.font
                        .project
                        .document_layer(name, &layer)
                        .is_some_and(|l| l.codepoints().any(|c| c == '\u{00A0}'))
                }) else {
                    continue;
                };
                let Some(space_width) = self
                    .font
                    .project
                    .document_layer(space_name, &layer)
                    .map(|l| l.width())
                else {
                    continue;
                };
                let nbsp_owned = nbsp_name.to_owned();
                let address = GlyphLayerAddress {
                    glyph: nbsp_owned.clone(),
                    layer,
                };
                let Ok(mut tx) = self.font.project.begin_document_layer_transaction(&address)
                else {
                    continue;
                };
                if tx.draft_mut().set_width(space_width).unwrap_or(false) {
                    transactions.push(tx);
                    if !changed_names.contains(&nbsp_owned) {
                        changed_names.push(nbsp_owned);
                    }
                }
            }
            if transactions.is_empty() {
                self.note = "nbspace width already matches space (or one is missing)".into();
                return 0;
            }
            let count = transactions.len();
            match self
                .font
                .project
                .commit_document_layer_group("QA fix: sync nbspace width", transactions)
            {
                Ok(Some((group, change))) => {
                    self.record_document_group(group, &change, DocumentGroupScope::Document);
                    self.after_font_change(&changed_names);
                    self.note = format!("Synced nbspace width to space across {count} master(s)");
                    return count;
                }
                Ok(None) => return 0,
                Err(error) => {
                    self.note = format!("QA fix failed: {error}");
                    return 0;
                }
            }
        }

        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return 0;
        };
        let Some(layer) = self
            .font
            .project
            .document_source(source)
            .map(|source| source.default_layer())
        else {
            return 0;
        };
        let default_layer = self
            .font
            .project
            .document_sources()
            .nth(self.font.project.default_source_index())
            .map(|source| source.default_layer());
        let targets: Vec<String> = if glyphs.is_empty() && operation == "round_coordinates" {
            self.font.project.glyph_names().map(str::to_owned).collect()
        } else {
            glyphs
        };

        if operation == "fix_interpolation_kinks" {
            let other_layers: Vec<_> = self
                .font
                .project
                .document_sources()
                .filter(|s| s.id() != source)
                .map(|s| s.default_layer())
                .collect();
            let mut transactions = Vec::new();
            let mut changed_names = Vec::new();
            for glyph in targets {
                let Some(reference) = self.font.project.document_layer(&glyph, &layer) else {
                    continue;
                };
                for other_layer in &other_layers {
                    let address = GlyphLayerAddress {
                        glyph: glyph.clone(),
                        layer: other_layer.clone(),
                    };
                    let Ok(mut tx) = self.font.project.begin_document_layer_transaction(&address)
                    else {
                        continue;
                    };
                    if tx
                        .draft_mut()
                        .harmonize_interpolation_kinks(reference)
                        .map(|n| n > 0)
                        .unwrap_or(false)
                    {
                        transactions.push(tx);
                        if !changed_names.contains(&glyph) {
                            changed_names.push(glyph.clone());
                        }
                    }
                }
            }
            if transactions.is_empty() {
                self.note = "No cross-master interpolation kinks to fix".into();
                return 0;
            }
            let count = changed_names.len();
            match self
                .font
                .project
                .commit_document_layer_group("QA fix: interpolation kinks", transactions)
            {
                Ok(Some((group, change))) => {
                    self.record_document_group(group, &change, DocumentGroupScope::Document);
                    self.after_font_change(&changed_names);
                    self.note = format!(
                        "Harmonized interpolation kinks in {count} glyph(s) · re-run QA to verify"
                    );
                    return count;
                }
                Ok(None) => return 0,
                Err(error) => {
                    self.note = format!("QA fix failed: {error}");
                    return 0;
                }
            }
        }

        let mut transactions = Vec::new();
        let mut changed_names = Vec::new();
        for glyph in targets {
            let address = GlyphLayerAddress {
                glyph: glyph.clone(),
                layer: layer.clone(),
            };
            let Ok(mut transaction) = self.font.project.begin_document_layer_transaction(&address)
            else {
                continue;
            };
            let changed = match operation {
                "add_extrema" => transaction
                    .draft_mut()
                    .add_extreme_points(&[])
                    .unwrap_or(false),
                "correct_contour_direction" => transaction
                    .draft_mut()
                    .correct_path_directions()
                    .map(|count| count > 0)
                    .unwrap_or(false),
                "remove_overlaps" => transaction.draft_mut().remove_overlap().unwrap_or(false),
                "fix_compatibility" => default_layer
                    .as_ref()
                    .and_then(|ref_layer| self.font.project.document_layer(&glyph, ref_layer))
                    .and_then(|reference| {
                        transaction
                            .draft_mut()
                            .match_contour_structure_to(reference)
                            .map(|count| count > 0)
                            .ok()
                    })
                    .unwrap_or(false),
                "tidy_contours" => transaction.draft_mut().tidy_contours() > 0,
                "round_coordinates" => transaction.draft_mut().round_coordinates() > 0,
                _ => false,
            };
            if changed {
                transactions.push(transaction);
                changed_names.push(glyph);
            }
        }
        if transactions.is_empty() {
            self.note = format!("No changes needed for {}", operation.replace('_', " "));
            return 0;
        }
        let count = transactions.len();
        let label = format!("QA fix: {}", operation.replace('_', " "));
        match self
            .font
            .project
            .commit_document_layer_group(label, transactions)
        {
            Ok(Some((group, change))) => {
                self.font.project.compute_compat();
                self.record_document_group(group, &change, DocumentGroupScope::Document);
                self.after_font_change(&changed_names);
                self.note = format!(
                    "Fixed {count} glyph(s) with {} · re-run QA to verify",
                    operation.replace('_', " ")
                );
                count
            }
            Ok(None) => 0,
            Err(error) => {
                self.note = format!("QA fix failed: {error}");
                0
            }
        }
    }

    /// Generate and write a Google Fonts-compatible paired `stat:` table into the active family's
    /// `config.yaml`, reload the builder config, and re-run `Check Family & STAT`.
    pub(crate) fn write_paired_family_stat(&mut self) {
        let Some(family) = self.font.family_build.clone() else {
            self.note = "No config.yaml family loaded".into();
            return;
        };
        let open_path = self.font.document_source().to_path_buf();
        match runebender::analysis::family_check::write_paired_stat_to_config(
            &family,
            Some((open_path.as_path(), &self.font.project)),
        ) {
            Ok(written) => {
                if let Ok(reloaded) =
                    runebender::formats::gftools_config::FamilyBuild::read(&family.path)
                {
                    self.font.family_build = Some(Arc::new(reloaded));
                }
                self.check_family_consistency();
                self.note =
                    format!("Wrote paired STAT entries for {written} source(s) to config.yaml");
            }
            Err(error) => {
                self.note = format!("Write paired STAT failed: {error}");
            }
        }
    }

    /// Update the font-wide feature draft without applying it.
    pub(crate) fn edit_features(&mut self, value: String) {
        self.inspector.features_buf = value;
        self.inspector.features_edited = self.inspector.features_buf != self.font.feature_text();
        self.modified |= self.inspector.features_edited;
        self.inspector.features_status = None;
        self.inspector.features_diagnostics.clear();
    }

    /// Discard the feature draft and restore the font's applied text.
    pub(crate) fn revert_features(&mut self) {
        self.inspector.features_buf = self.font.feature_text().to_owned();
        self.inspector.features_edited = false;
        self.modified = self.font.project.is_modified();
        self.inspector.features_status = Some("Reverted feature draft".into());
        self.inspector.features_diagnostics.clear();
    }

    /// Put generated mark and mkmk lookups in the feature draft for review.
    pub(crate) fn generate_features(&mut self) {
        self.inspector.features_diagnostics.clear();
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            self.inspector.features_status = Some("The active source is unavailable".into());
            return;
        };
        let Some(layer) = self
            .font
            .project
            .document_source(source)
            .map(|source| source.default_layer())
        else {
            self.inspector.features_status = Some("The active source layer is unavailable".into());
            return;
        };
        let mut fea = runebender::text::features::with_generated_document(
            &self.inspector.features_buf,
            self.font
                .project
                .glyph_names()
                .filter_map(|name| self.font.project.document_layer(name, &layer)),
            |name| self.font.project.document_layer(name, &layer),
        );
        let gsub = runebender::text::features::generate_substitution_features(
            self.font.project.glyph_names(),
            &fea,
        );
        if !gsub.is_empty() {
            if !fea.is_empty() && !fea.ends_with('\n') {
                fea.push('\n');
            }
            if !fea.is_empty() {
                fea.push('\n');
            }
            fea.push_str(&gsub);
            fea.push('\n');
        }
        if fea == self.inspector.features_buf {
            self.inspector.features_status =
                Some("Nothing to generate from anchors or glyph suffixes".into());
            return;
        }
        self.edit_features(fea);
        self.inspector.features_status = Some("Generated features · review and Apply".into());
    }

    /// Put the Arabic joining and ligature features of the glyph names, and the `ccmp`
    /// decompositions of empty letters, in the feature draft for review, in the delimited
    /// block that the generator owns.
    pub(crate) fn generate_joining_features(&mut self) {
        use runebender::text::arabic_features;
        self.inspector.features_diagnostics.clear();
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            self.inspector.features_status = Some("The active source is unavailable".into());
            return;
        };
        let block = arabic_features::generate_project(
            &self.font.project,
            source,
            &self.inspector.features_buf,
        );
        let fea = match block.apply_to(&self.inspector.features_buf) {
            Ok(fea) => fea,
            Err(error) => {
                self.inspector.features_status =
                    Some(format!("Cannot place the generated block: {error}"));
                return;
            }
        };
        if fea == self.inspector.features_buf {
            self.inspector.features_status = Some(format!("{} · no change", block.summary()));
            return;
        }
        self.edit_features(fea);
        self.inspector.features_status = Some(format!("{} · review and Apply", block.summary()));
    }

    fn check_feature_draft(
        &self,
        features: &str,
    ) -> runebender::text::feature_diagnostics::FeatureCheckReport {
        runebender::text::feature_diagnostics::check_project_features(
            &self.font.project,
            self.font.project.source_id(self.font.active()),
            features,
        )
    }

    fn feature_report_status(
        prefix: &str,
        report: &runebender::text::feature_diagnostics::FeatureCheckReport,
    ) -> String {
        let errors = report.error_count();
        let warnings = report.warning_count();
        if errors == 0 {
            if warnings == 0 {
                format!("{prefix} · compiled clean · shaping updated")
            } else {
                let noun = if warnings == 1 { "warning" } else { "warnings" };
                format!("{prefix} · compiled clean · {warnings} {noun}")
            }
        } else {
            let err_noun = if errors == 1 { "error" } else { "errors" };
            if warnings == 0 {
                format!("{prefix}, but does not compile: {errors} {err_noun}")
            } else {
                let warn_noun = if warnings == 1 { "warning" } else { "warnings" };
                format!(
                    "{prefix}, but does not compile: {errors} {err_noun}, {warnings} {warn_noun}"
                )
            }
        }
    }

    /// Validate and compile-check the current draft with `fea-rs` without applying or dirtying it.
    pub(crate) fn check_features(&mut self) {
        let report = self.check_feature_draft(&self.inspector.features_buf);
        self.inspector.features_status = Some(Self::feature_report_status("Checked", &report));
        self.inspector.features_diagnostics = report.diagnostics;
    }

    /// Apply the shared feature draft to its default source and refresh shaping data.
    pub(crate) fn apply_features(&mut self) {
        let report = self.check_feature_draft(&self.inspector.features_buf);
        if !self.inspector.features_edited {
            self.inspector.features_status =
                Some(Self::feature_report_status("Already applied", &report));
            self.inspector.features_diagnostics = report.diagnostics;
            return;
        }
        let history = self.font_data_history_context();
        self.font
            .project
            .set_feature_text(self.inspector.features_buf.clone());
        self.inspector.features_edited = false;
        self.modified = true;
        self.finish_font_data_history(history, "feature text");
        self.inspector.features_status = Some(Self::feature_report_status("Applied", &report));
        self.inspector.features_diagnostics = report.diagnostics;
    }

    /// Check cross-source consistency and `STAT` configuration across the active `config.yaml`
    /// family, using the live unsaved document for the currently open source.
    pub(crate) fn check_family_consistency(&mut self) {
        let Some(build) = self.font.family_build.as_deref() else {
            self.inspector.family_check = None;
            self.inspector.family_check_error =
                Some("Open a gftools config.yaml family to check sibling sources".into());
            return;
        };
        match runebender::analysis::family_check::check_family_build_with_open(
            build,
            self.font.document_source(),
            &self.font.project,
        ) {
            Ok(report) => {
                self.note = report.summary_line();
                self.inspector.family_check = Some(report);
                self.inspector.family_check_error = None;
            }
            Err(error) => {
                self.note = format!("Family check failed: {error}");
                self.inspector.family_check = None;
                self.inspector.family_check_error = Some(error);
            }
        }
    }

    /// Compute a live preview outline when `Offset ±` or `Stroke` holds a non-zero numeric draft.
    pub(crate) fn live_offset_preview(&self) -> Option<Arc<kurbo::BezPath>> {
        let offset = self
            .inspector
            .offset_buf
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v != 0.0 && v.abs() <= 200.0);
        let stroke = runebender::font::model::contour_strokes::parse_stroke_input(
            &self.inspector.stroke_buf,
        );
        if offset.is_none() && stroke.is_none() {
            return None;
        }
        let layer = self.session.current_layer()?;
        let contours: Vec<kurbo::BezPath> = layer
            .contours()
            .map(runebender::outline::glyph_paths::ordinary_contour_to_bezpath)
            .filter(|p| !p.is_empty())
            .collect();
        if contours.is_empty() {
            return None;
        }
        let mut combined = kurbo::BezPath::new();
        if let Some(delta) = offset {
            for p in runebender::outline::effects::offset_paths(&contours, delta)? {
                combined.extend(p.elements().iter().copied());
            }
        } else if let Some(style) = stroke {
            let refs: Vec<(
                &kurbo::BezPath,
                Option<&runebender::outline::effects::StrokeStyle>,
            )> = contours.iter().map(|c| (c, Some(&style))).collect();
            combined = runebender::outline::effects::expand_and_merge_strokes(&refs, false);
        }
        (!combined.is_empty()).then(|| Arc::new(combined))
    }
}

/// Whether a glyph belongs to Japanese Kana, Han, Hangul, or CJK punctuation and should display
/// the ideographic em-box and ICF optical guides on the edit canvas.
fn is_cjkv_glyph(name: &str, codepoint: Option<char>) -> bool {
    if let Some(c) = codepoint {
        let code = c as u32;
        if matches!(
            code,
            0x3000..=0x30FF
                | 0x31F0..=0x31FF
                | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xAC00..=0xD7AF
                | 0xF900..=0xFAFF
                | 0xFF00..=0xFFEF
        ) {
            return true;
        }
    }
    let base = name.split('.').next().unwrap_or(name);
    base.ends_with("-hira") || base.ends_with("-kata") || base.ends_with("-kana")
}

#[cfg(test)]
mod size_tests {
    use super::*;

    fn projected_glyph(session: &Session) -> norad::Glyph {
        session
            .projected_glyph()
            .expect("an editor session has a canonical layer")
    }

    fn disposable_font(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "runebender-{name}-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ))
    }

    fn overview_history_workspace() -> Workspace {
        use runebender::font::project::{Project, SourceInput};

        let mut font = norad::Font::new();
        for (name, codepoint) in [("A", 'A'), ("B", 'B')] {
            let mut glyph = norad::Glyph::new(name);
            glyph.width = 500.0;
            glyph.codepoints.insert(codepoint);
            font.default_layer_mut().insert_glyph(glyph);
        }
        let project =
            Project::from_source(SourceInput::from_font(font, "overview-history.ufo".into()))
                .unwrap();
        let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();
        app.selected = app.font.index_of("A");
        app
    }

    #[test]
    fn overview_advance_and_unicode_follow_commit_order_in_both_directions() {
        use crate::application::command::AppAction;

        for unicode_first in [false, true] {
            for graph in [false, true] {
                let mut app = overview_history_workspace();
                let before = app.font.project.document_snapshot();
                if unicode_first {
                    app.overview_set_unicode("0043".into());
                } else {
                    app.overview_set_advance("600".into());
                }
                let middle = app.font.project.document_snapshot();
                if unicode_first {
                    app.overview_set_advance("600".into());
                } else {
                    app.overview_set_unicode("0043".into());
                }
                let after = app.font.project.document_snapshot();
                for _ in 0..2 {
                    for (action, expected) in [
                        (AppAction::Undo, &middle),
                        (AppAction::Undo, &before),
                        (AppAction::Redo, &middle),
                        (AppAction::Redo, &after),
                    ] {
                        // Document chronology must not depend on the highlighted cell or surface.
                        app.selected = app.font.index_of("B");
                        app.mode = if graph { Mode::Graph } else { Mode::Overview };
                        assert!(app.can_overview_history_step(action == AppAction::Redo));
                        app.dispatch(action);
                        assert_eq!(&app.font.project.document_snapshot(), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn new_overview_and_metadata_edits_invalidate_each_others_redo() {
        use crate::application::command::AppAction;

        for metadata_redo in [false, true] {
            let mut app = overview_history_workspace();
            if metadata_redo {
                app.overview_set_advance("600".into());
                app.overview_set_unicode("0043".into());
            } else {
                app.overview_set_unicode("0043".into());
                app.overview_set_advance("600".into());
            }
            app.dispatch(AppAction::Undo);
            assert_eq!(app.history_step_count(true), 1);
            if metadata_redo {
                app.overview_set_advance("650".into());
            } else {
                app.overview_set_unicode("0044".into());
            }
            assert_eq!(app.history_step_count(true), 0);
            let before_redo = app.font.project.document_snapshot();
            assert!(!app.can_overview_history_step(true));
            app.dispatch(AppAction::Redo);
            assert_eq!(app.font.project.document_snapshot(), before_redo);
        }
    }

    #[test]
    fn overview_mark_batch_updates_cells_and_undoes_once() {
        let path =
            std::env::temp_dir().join(format!("runebender-mark-test-{}.ufo", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let mut font = norad::Font::new();
        for name in ["mark_a", "mark_b"] {
            font.default_layer_mut()
                .insert_glyph(norad::Glyph::new(name));
        }
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");
        let a = app.font.index_of("mark_a").expect("mark_a");
        let b = app.font.index_of("mark_b").expect("mark_b");
        app.selected = Some(a);
        app.multi_selected = Arc::new([a, b].into_iter().collect());

        app.set_mark(Some("blue".into()));
        assert_eq!(app.font.glyphs[a].mark.as_deref(), Some("blue"));
        assert_eq!(app.font.glyphs[b].mark.as_deref(), Some("blue"));
        assert!(app.cells[a].mark.is_some() && app.cells[b].mark.is_some());
        let group = app
            .font
            .project
            .next_document_history_group(HistoryDirection::Undo)
            .unwrap();
        let addresses = app.font.project.document_history_group_layers(group);
        let source = app.font.project.source_id(app.font.active()).unwrap();
        assert!(
            addresses
                .iter()
                .all(|address| address.layer.source == source)
        );
        assert_eq!(
            addresses
                .iter()
                .map(|address| address.glyph.as_str())
                .collect::<Vec<_>>(),
            ["mark_a", "mark_b"]
        );
        let layer = app
            .font
            .project
            .document_source(source)
            .expect("the active source exists")
            .default_layer();
        for glyph in ["mark_a", "mark_b"] {
            let view = app
                .font
                .project
                .document_layer(glyph, &layer)
                .expect("the marked layer exists");
            assert_eq!(view.mark_label().unwrap(), Some("blue"));
            assert!(view.mark_color().unwrap().is_some());
        }

        app.undo_active_edit(false);
        assert!(app.font.glyphs[a].mark.is_none());
        assert!(app.font.glyphs[b].mark.is_none());
        assert!(app.cells[a].mark.is_none() && app.cells[b].mark.is_none());
        assert_eq!(
            app.font
                .project
                .next_document_history_group(HistoryDirection::Redo),
            Some(group)
        );

        app.undo_active_edit(true);
        assert_eq!(app.font.glyphs[a].mark.as_deref(), Some("blue"));
        assert_eq!(app.font.glyphs[b].mark.as_deref(), Some("blue"));
        assert_eq!(
            app.font
                .project
                .next_document_history_group(HistoryDirection::Undo),
            Some(group)
        );

        app.set_mark(Some("blue".into()));
        assert_eq!(
            app.history_step_count(false),
            1,
            "a no-op adds no undo step"
        );
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn mark_cloud_places_only_marks_with_matching_anchors() {
        use kurbo::Shape as _;

        let path = disposable_font("mark-cloud");
        let mut font = norad::Font::new();
        let mut base = norad::Glyph::new("base");
        base.anchors.push(norad::Anchor::new(
            300.0,
            500.0,
            norad::Name::new("top").ok(),
            None,
            None,
        ));
        font.default_layer_mut().insert_glyph(base);
        for (name, anchor_name) in [("acute", "_top"), ("cedilla", "_bottom")] {
            let mut mark = norad::Glyph::new(name);
            mark.anchors.push(norad::Anchor::new(
                20.0,
                30.0,
                norad::Name::new(anchor_name).ok(),
                None,
                None,
            ));
            mark.contours.push(norad::Contour::new(
                vec![
                    norad::ContourPoint::new(10.0, 20.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(30.0, 20.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(20.0, 40.0, norad::PointType::Line, false, None, None),
                ],
                None,
            ));
            font.default_layer_mut().insert_glyph(mark);
        }
        font.save(&path).expect("save mark-cloud fixture");
        let mut app = Workspace::open(&path).expect("open mark-cloud fixture");
        let base = app.font.index_of("base").unwrap();
        app.open_glyph(base);
        app.show_mark_cloud = true;

        let cloud = app.underlay().mark_cloud;
        assert_eq!(cloud.len(), 1);
        let bounds = cloud[0].bounding_box();
        assert_eq!(bounds, kurbo::Rect::new(290.0, 490.0, 310.0, 510.0));
        std::fs::remove_dir_all(path).expect("remove mark-cloud fixture");
    }

    #[test]
    fn dimensions_keep_reference_and_support_undo() {
        let path =
            std::env::temp_dir().join(format!("runebender-size-test-{}.ufo", std::process::id()));
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("size_test");
        let mut contour = norad::Contour::default();
        for (x, y) in [(20.0, 30.0), (120.0, 30.0), (120.0, 230.0), (20.0, 230.0)] {
            contour.points.push(norad::ContourPoint::new(
                x,
                y,
                norad::PointType::Line,
                false,
                None,
                None,
            ));
        }
        glyph.contours.push(contour);
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");
        app.open_glyph(app.font.index_of("size_test").expect("test glyph"));
        let mut session = (*app.session).clone();
        session.select_all();
        app.session = Arc::new(session);
        app.inspector.coord_quadrant = Quadrant::TopRight;
        let reference = app.coord_point().expect("selected points");
        app.set_coord_size(true, "250".into());
        assert_eq!(app.session.selection_bounds().unwrap().width(), 250.0);
        assert_eq!(app.coord_point(), Some(reference));
        app.set_coord_size(false, "400".into());
        assert_eq!(app.session.selection_bounds().unwrap().height(), 400.0);
        assert_eq!(app.coord_point(), Some(reference));
        let before = projected_glyph(&app.session);
        for invalid in ["NaN", "inf", "0", "-10", "-"] {
            app.set_coord_size(true, invalid.into());
            assert_eq!(projected_glyph(&app.session), before);
        }
        for invalid in ["-", "NaN", "inf", "-inf"] {
            app.set_coord(0, invalid.into());
            app.set_coord(1, invalid.into());
            assert_eq!(projected_glyph(&app.session), before);
        }
        app.undo_open_glyph(false);
        let glyph = projected_glyph(&app.session);
        let points = &glyph.contours[0].points;
        assert_eq!(points[2].y - points[0].y, 200.0);
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn kerning_and_groups_validate_refresh_shaping_and_roundtrip() {
        use crate::application::controller::features::text::{TextInputs, TextState};

        let path = disposable_font("kerning-roundtrip");
        let mut font = norad::Font::new();
        for (name, codepoint) in [("A", 'A'), ("V", 'V')] {
            let mut glyph = norad::Glyph::new(name);
            glyph.width = 500.0;
            glyph.codepoints.insert(codepoint);
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");
        let a = app.font.index_of("A").expect("A");
        app.selected = Some(a);

        app.open_glyph(a);
        app.set_kern_group(true, "A".into());
        assert_eq!(app.font.kern_group("A", true), "public.kern1.A");
        assert_eq!(
            app.font
                .project
                .document_source_metadata_history_depth(HistoryDirection::Undo),
            1
        );
        assert!(app.modified);
        app.undo_active_edit(false);
        assert_eq!(app.font.kern_group("A", true), "");
        assert_eq!(
            app.font
                .project
                .document_source_metadata_history_depth(HistoryDirection::Redo),
            1
        );
        app.undo_active_edit(true);
        assert_eq!(app.font.kern_group("A", true), "public.kern1.A");

        app.inspector.kern_first_buf = "public.kern1.A".into();
        app.inspector.kern_second_buf = "V".into();
        app.inspector.kern_value_buf = "-80".into();
        app.set_kern_pair_from_bufs();
        let state = TextState::new(&TextInputs::new(&app.font).with_text("AV"));
        assert_eq!(state.buffer.layout(state.line_height).items[1].x, 420.0);
        app.undo_active_edit(false);
        let state = TextState::new(&TextInputs::new(&app.font).with_text("AV"));
        assert_eq!(state.buffer.layout(state.line_height).items[1].x, 500.0);
        app.undo_active_edit(true);
        let state = TextState::new(&TextInputs::new(&app.font).with_text("AV"));
        assert_eq!(state.buffer.layout(state.line_height).items[1].x, 420.0);

        let history_len = app.history_step_count(false);
        app.inspector.kern_value_buf = "NaN".into();
        app.set_kern_pair_from_bufs();
        assert_eq!(app.note, "kerning value must be finite");
        assert_eq!(
            app.font.font_metadata().raw_kerning()["public.kern1.A"]["V"],
            -80.0
        );
        assert_eq!(app.history_step_count(false), history_len);

        assert!(app.save());
        assert!(!app.modified);
        app.inspector.kern_value_buf = "-80".into();
        app.set_kern_pair_from_bufs();
        assert!(!app.modified, "setting the existing value is a no-op");
        app.remove_from_group("public.kern1.A", "missing");
        assert!(!app.modified, "removing a missing member is a no-op");

        let mut reopened = Workspace::open(&path).expect("reopen saved test font");
        assert_eq!(reopened.font.kern_group("A", true), "public.kern1.A");
        assert_eq!(
            reopened.font.font_metadata().raw_kerning()["public.kern1.A"]["V"],
            -80.0
        );
        let state = TextState::new(&TextInputs::new(&reopened.font).with_text("AV"));
        assert_eq!(state.buffer.layout(state.line_height).items[1].x, 420.0);

        reopened.delete_kern_pair("public.kern1.A", "V");
        assert!(reopened.modified);
        reopened.undo_active_edit(false);
        assert_eq!(
            reopened.font.font_metadata().raw_kerning()["public.kern1.A"]["V"],
            -80.0
        );
        reopened.undo_active_edit(true);
        assert!(reopened.font.font_metadata().raw_kerning().is_empty());
        assert!(reopened.save());
        let reopened = Workspace::open(&path).expect("reopen after pair deletion");
        assert!(reopened.font.font_metadata().raw_kerning().is_empty());
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn feature_check_reports_errors_without_dirtying_the_font() {
        let path = disposable_font("feature-check");
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        font.features = "feature liga { nonsense ; } liga;".into();
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");

        app.check_features();

        assert!(
            app.inspector
                .features_status
                .as_deref()
                .is_some_and(|status| status.starts_with("Checked, but does not compile:"))
        );
        assert!(!app.inspector.features_diagnostics.is_empty());
        assert_eq!(app.inspector.features_diagnostics[0].line, Some(1));
        assert!(!app.modified);
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn feature_check_surfaces_multiple_diagnostics_and_clears_on_edit() {
        let path = disposable_font("feature-multi-diag");
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        font.features = "\
languagesystem DFLT dflt;
feature liga {
    sub A by missing_one;
    sub A by missing_two;
} liga;
"
        .into();
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");

        app.check_features();

        assert_eq!(
            app.inspector.features_status.as_deref(),
            Some("Checked, but does not compile: 2 errors")
        );
        assert_eq!(app.inspector.features_diagnostics.len(), 2);
        assert_eq!(app.inspector.features_diagnostics[0].line, Some(3));
        assert_eq!(app.inspector.features_diagnostics[1].line, Some(4));
        assert!(!app.modified);

        app.edit_features("languagesystem DFLT dflt;\n".into());
        assert!(app.inspector.features_diagnostics.is_empty());
        app.check_features();
        assert!(app.inspector.features_diagnostics.is_empty());
        assert!(
            app.inspector
                .features_status
                .as_deref()
                .is_some_and(|status| status.contains("compiled clean"))
        );
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn kern_pair_editor_accepts_at_group_shorthand() {
        let path = disposable_font("kern-at-shorthand");
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("V"));
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");

        app.inspector.kern_first_buf = "@A".into();
        app.inspector.kern_second_buf = "@V".into();
        app.inspector.kern_value_buf = "-45".into();
        app.set_kern_pair_from_bufs();

        let raw = app.font.font_metadata().raw_kerning();
        assert_eq!(
            raw.get("public.kern1.A")
                .and_then(|seconds| seconds.get("public.kern2.V")),
            Some(&-45.0)
        );
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn smart_component_axes_poles_and_reset_round_trip_with_undo() {
        use kurbo::Shape as _;

        let path = disposable_font("smart-component-ui");
        let mut font = norad::Font::new();
        // Base glyph `_part` is a 100x500 rectangle.
        let mut part = norad::Glyph::new("_part");
        part.width = 200.0;
        part.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(100.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(100.0, 500.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(0.0, 500.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        // Wide pole layer widens `_part` to 200 units.
        let mut part_wide = norad::Glyph::new("_part");
        part_wide.width = 300.0;
        part_wide.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(200.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(200.0, 500.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(0.0, 500.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        let mut composite = norad::Glyph::new("A");
        composite.width = 400.0;
        composite.components.push(norad::Component::new(
            norad::Name::new("_part").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        font.default_layer_mut().insert_glyph(part);
        font.default_layer_mut().insert_glyph(composite);
        font.layers
            .new_layer("wide")
            .unwrap()
            .insert_glyph(part_wide);
        font.save(&path).expect("save smart component test font");

        let mut app = Workspace::open(&path).expect("open test font");
        // 1. Declare smart axis `Width 0..100` on `_part`.
        app.open_glyph(app.font.index_of("_part").unwrap());
        app.inspector.smart_axis.name_buf = "Width".into();
        app.inspector.smart_axis.min_buf = "0".into();
        app.inspector.smart_axis.max_buf = "100".into();
        app.add_smart_axis_from_bufs();
        let default_addr = app.font.active_layer_address("_part").unwrap();
        let axes = app
            .font
            .project
            .document_smart_component_axes("_part", &default_addr.layer)
            .expect("smart axis added");
        assert_eq!(axes.axes().len(), 1);
        assert_eq!(axes.axes()[0].name(), "Width");

        // 2. Switch to backup layer `wide` and assign it as the top pole (`100`).
        let wide_layer = app
            .glyph_layer_rows()
            .into_iter()
            .find(|row| row.name == "wide")
            .expect("wide layer exists")
            .layer;
        app.edit_glyph_layer(&wide_layer);
        app.set_active_layer_smart_pole("Width", Some(100.0));
        let pole_addr = app.session.canonical_address().unwrap();
        assert!(
            app.font
                .project
                .document_smart_component_pole(&pole_addr.glyph, &pole_addr.layer)
                .is_some_and(|pole| pole.is_top("Width"))
        );

        // 3. Open composite `A`, select its component, scrub `Width` to 50, verify live outline.
        app.open_glyph(app.font.index_of("A").unwrap());
        Arc::make_mut(&mut app.session).select_component(0);
        app.set_selected_smart_component_value("Width".into(), 50.0);
        let bounds = app
            .session
            .selected_component_path()
            .expect("resolved smart component")
            .bounding_box();
        assert!((bounds.width() - 150.0).abs() < 1e-6, "bounds={bounds:?}");

        // 4. Reset to default -> width returns to 100; undo -> returns to 150.
        app.reset_selected_smart_component_values();
        let reset_bounds = app
            .session
            .selected_component_path()
            .expect("resolved default component")
            .bounding_box();
        assert!(
            (reset_bounds.width() - 100.0).abs() < 1e-6,
            "reset_bounds={reset_bounds:?}"
        );
        app.undo_active_edit(false);
        let undone_bounds = app
            .session
            .selected_component_path()
            .expect("resolved undone component")
            .bounding_box();
        assert!(
            (undone_bounds.width() - 150.0).abs() < 1e-6,
            "undone_bounds={undone_bounds:?}"
        );
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn sibling_config_yaml_auto_discovers_family_and_checks_stat() {
        let dir = disposable_font("paired-family");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let roman = dir.join("Demo.ufo");
        let italic = dir.join("Demo-Italic.ufo");
        for (ufo_path, style, angle, glyphs) in [
            (&roman, "Regular", None, &["A", "B"][..]),
            (&italic, "Italic", Some(-11.0), &["A"][..]),
        ] {
            let mut font = norad::Font::new();
            font.font_info.family_name = Some("Demo".into());
            font.font_info.style_name = Some(style.into());
            font.font_info.italic_angle = angle;
            for name in glyphs {
                font.default_layer_mut()
                    .insert_glyph(norad::Glyph::new(name));
            }
            font.save(ufo_path).unwrap();
        }
        std::fs::write(
            dir.join("config.yaml"),
            "sources:\n  - Demo.ufo\n  - Demo-Italic.ufo\n",
        )
        .unwrap();

        // Opening the Italic UFO directly discovers the sibling config.yaml at source index 1.
        let mut app = Workspace::open(&italic).expect("open italic source directly");
        assert_eq!(app.font.family_source_index(), Some(1));
        assert_eq!(app.font.family_build.as_ref().unwrap().sources.len(), 2);

        app.check_family_consistency();
        let report = app
            .inspector
            .family_check
            .as_ref()
            .expect("family check report populated");
        assert_eq!(report.sources.len(), 2);
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.code == "glyph-set-mismatch"),
            "{:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.code == "stat-missing"),
            "{:?}",
            report.issues
        );
        std::fs::remove_dir_all(dir).expect("remove disposable family");
    }

    #[test]
    fn metrics_key_single_equals_applies_to_all_masters_double_is_local_and_propagates_live() {
        let dir = disposable_font("metrics-key-propagate");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rect = |x0: f64, x1: f64, width: f64, name: &str| {
            let mut g = norad::Glyph::new(name);
            g.width = width;
            g.contours.push(norad::Contour::new(
                vec![
                    norad::ContourPoint::new(x0, 0.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(x1, 0.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(x1, 700.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(x0, 700.0, norad::PointType::Line, false, None, None),
                ],
                None,
            ));
            g
        };
        for (ufo_name, width) in [("Light.ufo", 600.0), ("Bold.ufo", 650.0)] {
            let mut font = norad::Font::new();
            font.default_layer_mut()
                .insert_glyph(rect(50.0, 500.0, width, "H"));
            font.default_layer_mut()
                .insert_glyph(rect(20.0, 400.0, 500.0, "I"));
            font.save(dir.join(ufo_name)).unwrap();
        }
        let ds_path = dir.join("Metrics.designspace");
        std::fs::write(
            &ds_path,
            r#"<?xml version='1.0' encoding='UTF-8'?>
<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="400" maximum="700" default="400"/></axes>
  <sources>
    <source filename="Light.ufo" name="Light"><location><dimension name="Weight" xvalue="400"/></location></source>
    <source filename="Bold.ufo" name="Bold"><location><dimension name="Weight" xvalue="700"/></location></source>
  </sources>
</designspace>
"#,
        )
        .unwrap();

        let mut app = Workspace::open(&ds_path).expect("open designspace");
        app.open_glyph(app.font.index_of("I").unwrap());
        // Single `=H` applies across BOTH masters; double `==H+10` applies only on active master.
        app.set_metrics_key_from_buf(0, "=H");
        app.set_metrics_key_from_buf(1, "==H+10");
        let light_id = app.font.project.source_id(0).unwrap();
        let bold_id = app.font.project.source_id(1).unwrap();
        let light_layer = app
            .font
            .project
            .document_source(light_id)
            .unwrap()
            .default_layer();
        let bold_layer = app
            .font
            .project
            .document_source(bold_id)
            .unwrap()
            .default_layer();
        assert_eq!(
            app.font
                .project
                .document_layer("I", &light_layer)
                .unwrap()
                .metrics_key(true)
                .unwrap(),
            Some("=H")
        );
        assert_eq!(
            app.font
                .project
                .document_layer("I", &bold_layer)
                .unwrap()
                .metrics_key(true)
                .unwrap(),
            Some("=H")
        );
        assert_eq!(
            app.font
                .project
                .document_layer("I", &light_layer)
                .unwrap()
                .metrics_key(false)
                .unwrap(),
            Some("==H+10")
        );
        assert_eq!(
            app.font
                .project
                .document_layer("I", &bold_layer)
                .unwrap()
                .metrics_key(false)
                .unwrap(),
            None
        );

        // Editing H's LSB automatically propagates to dependent glyph I.
        app.open_glyph(app.font.index_of("H").unwrap());
        app.set_lsb_from_buf("80".into());
        app.open_glyph(app.font.index_of("I").unwrap());
        let sb_i = app.session.side_bearings().expect("I sidebearings");
        assert_eq!(sb_i.lsb, 80, "dependent glyph I should auto-sync LSB to H");
        std::fs::remove_dir_all(dir).expect("remove disposable designspace");
    }

    #[test]
    fn correct_directions_all_masters_fixes_winding_mismatch_and_undoes() {
        let dir = disposable_font("winding-fix");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Light has CCW square (standard), Bold has CW square (flipped!).
        let make_ufo = |pts: &[(f64, f64)]| {
            let mut font = norad::Font::new();
            let mut g = norad::Glyph::new("O");
            g.width = 600.0;
            g.contours.push(norad::Contour::new(
                pts.iter()
                    .map(|&(x, y)| {
                        norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None)
                    })
                    .collect(),
                None,
            ));
            font.default_layer_mut().insert_glyph(g);
            font
        };
        make_ufo(&[(50.0, 0.0), (550.0, 0.0), (550.0, 700.0), (50.0, 700.0)])
            .save(dir.join("Light.ufo"))
            .unwrap();
        make_ufo(&[(50.0, 0.0), (50.0, 700.0), (550.0, 700.0), (550.0, 0.0)])
            .save(dir.join("Bold.ufo"))
            .unwrap();
        let ds_path = dir.join("Winding.designspace");
        std::fs::write(
            &ds_path,
            r#"<?xml version='1.0' encoding='UTF-8'?>
<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="400" maximum="700" default="400"/></axes>
  <sources>
    <source filename="Light.ufo" name="Light"><location><dimension name="Weight" xvalue="400"/></location></source>
    <source filename="Bold.ufo" name="Bold"><location><dimension name="Weight" xvalue="700"/></location></source>
  </sources>
</designspace>
"#,
        )
        .unwrap();

        let mut app = Workspace::open(&ds_path).expect("open winding designspace");
        app.open_glyph(app.font.index_of("O").unwrap());
        assert!(
            app.font
                .winding_mismatch_detail("O")
                .as_deref()
                .is_some_and(|detail| detail.contains("reversed winding on contour 0")),
            "{:?}",
            app.font.winding_mismatch_detail("O")
        );

        app.command_correct_directions_all_masters();
        assert!(
            app.font.winding_mismatch_detail("O").is_none(),
            "{:?}",
            app.font.winding_mismatch_detail("O")
        );

        app.undo_active_edit(false);
        assert!(app.font.winding_mismatch_detail("O").is_some());
        std::fs::remove_dir_all(dir).expect("remove disposable designspace");
    }

    #[test]
    fn match_contours_and_fix_interpolation_kinks_round_trip_with_undo() {
        let dir = disposable_font("compat-kink-matcher");
        std::fs::create_dir_all(&dir).expect("create compat dir");

        let d = std::f64::consts::FRAC_1_SQRT_2;
        let build_s = |in_pt: (f64, f64), out_pt: (f64, f64)| {
            let mut glyph = norad::Glyph::new("S");
            glyph.width = 500.0;
            glyph.contours.push(norad::Contour::new(
                vec![
                    norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(
                        50.0,
                        100.0,
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        in_pt.0,
                        in_pt.1,
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        200.0,
                        300.0,
                        norad::PointType::Curve,
                        true,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        out_pt.0,
                        out_pt.1,
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        450.0,
                        500.0,
                        norad::PointType::OffCurve,
                        false,
                        None,
                        None,
                    ),
                    norad::ContourPoint::new(
                        400.0,
                        600.0,
                        norad::PointType::Curve,
                        false,
                        None,
                        None,
                    ),
                ],
                None,
            ));
            glyph
        };

        let mut light = norad::Font::new();
        light.font_info.family_name = Some("CompatTest".into());
        light.font_info.style_name = Some("Light".into());
        light
            .default_layer_mut()
            .insert_glyph(build_s((150.0, 300.0), (350.0, 300.0)));
        light.save(dir.join("Light.ufo")).unwrap();

        let mut bold = norad::Font::new();
        bold.font_info.family_name = Some("CompatTest".into());
        bold.font_info.style_name = Some("Bold".into());
        bold.default_layer_mut().insert_glyph(build_s(
            (200.0 - 150.0 * d, 300.0 - 150.0 * d),
            (200.0 + 50.0 * d, 300.0 + 50.0 * d),
        ));
        bold.save(dir.join("Bold.ufo")).unwrap();

        let ds_path = dir.join("CompatTest.designspace");
        std::fs::write(
            &ds_path,
            r#"<?xml version='1.0' encoding='UTF-8'?>
<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="400" maximum="700" default="400"/></axes>
  <sources>
    <source filename="Light.ufo" name="Light"><location><dimension name="Weight" xvalue="400"/></location></source>
    <source filename="Bold.ufo" name="Bold"><location><dimension name="Weight" xvalue="700"/></location></source>
  </sources>
</designspace>
"#,
        )
        .unwrap();

        let mut app = Workspace::open(&ds_path).expect("open compat designspace");
        app.open_glyph(app.font.index_of("S").unwrap());
        assert_eq!(app.font.interpolation_kink_points("S").len(), 1);
        assert!(
            app.font
                .interpolation_kink_detail("S")
                .as_deref()
                .is_some_and(|detail| detail.contains("1 interpolation kink")),
            "{:?}",
            app.font.interpolation_kink_detail("S")
        );

        app.command_fix_interpolation_kinks();
        assert!(app.font.interpolation_kink_points("S").is_empty());
        assert!(app.font.interpolation_kink_detail("S").is_none());

        app.undo_active_edit(false);
        assert_eq!(app.font.interpolation_kink_points("S").len(), 1);
        std::fs::remove_dir_all(dir).expect("remove disposable designspace");
    }

    #[test]
    fn edit_all_masters_synchronizes_point_nudge_and_undoes_atomically() {
        let dir = disposable_font("sync-all-masters");
        std::fs::create_dir_all(&dir).expect("create sync dir");
        let make_box = |x0: f64, x1: f64, width: f64| {
            let mut glyph = norad::Glyph::new("I");
            glyph.width = width;
            glyph.contours.push(norad::Contour::new(
                vec![
                    norad::ContourPoint::new(x0, 0.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(x1, 0.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(x1, 700.0, norad::PointType::Line, false, None, None),
                    norad::ContourPoint::new(x0, 700.0, norad::PointType::Line, false, None, None),
                ],
                None,
            ));
            glyph
        };
        let mut light = norad::Font::new();
        light.font_info.family_name = Some("SyncTest".into());
        light.font_info.style_name = Some("Light".into());
        light
            .default_layer_mut()
            .insert_glyph(make_box(50.0, 150.0, 200.0));
        light.save(dir.join("Light.ufo")).unwrap();

        let mut bold = norad::Font::new();
        bold.font_info.family_name = Some("SyncTest".into());
        bold.font_info.style_name = Some("Bold".into());
        bold.default_layer_mut()
            .insert_glyph(make_box(40.0, 220.0, 260.0));
        bold.save(dir.join("Bold.ufo")).unwrap();

        let ds_path = dir.join("SyncTest.designspace");
        std::fs::write(
            &ds_path,
            r#"<?xml version='1.0' encoding='UTF-8'?>
<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="400" maximum="700" default="400"/></axes>
  <sources>
    <source filename="Light.ufo" name="Light"><location><dimension name="Weight" xvalue="400"/></location></source>
    <source filename="Bold.ufo" name="Bold"><location><dimension name="Weight" xvalue="700"/></location></source>
  </sources>
</designspace>
"#,
        )
        .unwrap();

        let mut app = Workspace::open(&ds_path).expect("open sync designspace");
        app.open_glyph(app.font.index_of("I").unwrap());
        app.edit_all_masters = true;

        // Select all points on Light and nudge (+20, +10).
        let mut sess = (*app.session).clone();
        sess.select_all();
        assert!(sess.nudge_with(20.0, 10.0, false));
        app.sync_session_from(&mut sess);

        let light_id = app.font.project.source_id(0).unwrap();
        let bold_id = app.font.project.source_id(1).unwrap();
        let light_layer = app
            .font
            .project
            .document_source(light_id)
            .unwrap()
            .default_layer();
        let bold_layer = app
            .font
            .project
            .document_source(bold_id)
            .unwrap()
            .default_layer();

        let light_p0 = app
            .font
            .project
            .document_layer("I", &light_layer)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position();
        let bold_p0 = app
            .font
            .project
            .document_layer("I", &bold_layer)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position();
        assert_eq!(light_p0, kurbo::Point::new(70.0, 10.0));
        assert_eq!(bold_p0, kurbo::Point::new(60.0, 10.0));

        // One undo restores BOTH Light and Bold atomically.
        app.undo_active_edit(false);
        let light_undone = app
            .font
            .project
            .document_layer("I", &light_layer)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position();
        let bold_undone = app
            .font
            .project
            .document_layer("I", &bold_layer)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position();
        assert_eq!(light_undone, kurbo::Point::new(50.0, 0.0));
        assert_eq!(bold_undone, kurbo::Point::new(40.0, 0.0));
        std::fs::remove_dir_all(dir).expect("remove disposable designspace");
    }

    #[test]
    fn qa_remediations_sync_vertical_metrics_nbsp_and_round_coordinates() {
        let path = disposable_font("qa-remediations");
        let mut font = norad::Font::new();
        font.font_info.ascender = Some(800.0);
        font.font_info.descender = Some(-200.0);

        let mut space = norad::Glyph::new("space");
        space.width = 250.0;
        space.codepoints.insert(' ');
        font.default_layer_mut().insert_glyph(space);

        let mut nbsp = norad::Glyph::new("nbspace");
        nbsp.width = 400.0;
        nbsp.codepoints.insert('\u{00A0}');
        font.default_layer_mut().insert_glyph(nbsp);

        let mut tall = norad::Glyph::new("Aacute");
        tall.width = 600.0;
        tall.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(50.4, -250.2, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(550.6, -250.2, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(550.6, 940.3, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(50.4, 940.3, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(tall);
        font.save(&path).expect("save qa font");

        let mut app = Workspace::open(&path).expect("open qa font");
        assert_eq!(app.apply_qa_remediation("round_coordinates", Vec::new()), 1);
        let layer_id = app
            .font
            .project
            .document_source(app.font.project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let rounded_p0 = app
            .font
            .project
            .document_layer("Aacute", &layer_id)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position();
        assert_eq!(rounded_p0, kurbo::Point::new(50.0, -250.0));

        assert_eq!(app.apply_qa_remediation("sync_nbsp_width", Vec::new()), 1);
        let nbsp_width = app
            .font
            .project
            .document_layer("nbspace", &layer_id)
            .unwrap()
            .width();
        assert_eq!(nbsp_width, 250.0);

        assert_eq!(
            app.apply_qa_remediation("sync_vertical_metrics", Vec::new()),
            1
        );
        let opentype = &app.font.font_info().open_type_metrics;
        assert_eq!(opentype.typo_ascender, Some(800));
        assert_eq!(opentype.typo_descender, Some(-200));
        assert_eq!(opentype.typo_line_gap, Some(0));
        assert_eq!(opentype.hhea_ascender, Some(800));
        assert_eq!(opentype.hhea_descender, Some(-200));
        assert_eq!(opentype.hhea_line_gap, Some(0));
        assert_eq!(opentype.win_ascent, Some(940));
        assert_eq!(opentype.win_descent, Some(250));
        std::fs::remove_dir_all(path).expect("remove disposable qa font");
    }

    #[test]
    fn corner_component_attach_flip_decompose_and_realign_all_components_round_trip() {
        let path = disposable_font("corner-cap-align");
        let mut font = norad::Font::new();

        // Base glyph A with width 620 and top anchor at (310, 700).
        let mut a = norad::Glyph::new("A");
        a.width = 620.0;
        a.codepoints.insert('A');
        a.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(60.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(560.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(560.0, 700.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(60.0, 700.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        a.anchors.push(norad::Anchor::new(
            310.0,
            700.0,
            Some(norad::Name::new("top").unwrap()),
            None,
            None,
        ));
        font.default_layer_mut().insert_glyph(a);

        // Acute mark with _top anchor at (50, 720).
        let mut acute = norad::Glyph::new("acutecomb");
        acute.width = 0.0;
        acute.anchors.push(norad::Anchor::new(
            50.0,
            720.0,
            Some(norad::Name::new("_top").unwrap()),
            None,
            None,
        ));
        font.default_layer_mut().insert_glyph(acute);

        // Composite Aacute with stale width (500) and misaligned acutecomb at (0, 0).
        let mut aacute = norad::Glyph::new("Aacute");
        aacute.width = 500.0;
        aacute.codepoints.insert('Á');
        aacute.components.push(norad::Component::new(
            norad::Name::new("A").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        aacute.components.push(norad::Component::new(
            norad::Name::new("acutecomb").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        font.default_layer_mut().insert_glyph(aacute);

        // Corner component _corner.serif.
        let mut serif = norad::Glyph::new("_corner.serif");
        serif.width = 100.0;
        serif.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(40.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(0.0, 60.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(serif);
        font.save(&path).expect("save corner font");

        let mut app = Workspace::open(&path).expect("open corner font");
        // 1. Realign All Components snaps acutecomb to A's top anchor and inherits width 620.
        app.open_glyph(app.font.index_of("Aacute").unwrap());
        app.command_realign_all_components();
        let layer_id = app
            .font
            .project
            .document_source(app.font.project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        let aacute_layer = app
            .font
            .project
            .document_layer("Aacute", &layer_id)
            .unwrap();
        assert_eq!(aacute_layer.width(), 620.0);
        let mark_offset = aacute_layer
            .components()
            .nth(1)
            .unwrap()
            .transform()
            .translation();
        assert_eq!(mark_offset, kurbo::Vec2::new(260.0, -20.0));

        // 2. Attach _corner.serif to point 0 of A, verify live preview, flip X, decompose, and undo.
        app.open_glyph(app.font.index_of("A").unwrap());
        let p0 = app
            .session
            .current_layer()
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .id();
        Arc::make_mut(&mut app.session).selection.insert(p0);
        app.attach_corner_component_to_selected("_corner.serif".into());
        assert_eq!(app.underlay().corner_previews.len(), 1);

        app.flip_corner_component(0);
        let items = app
            .font
            .project
            .document_layer("A", &layer_id)
            .unwrap()
            .corner_components();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].scale.0, -1.0);

        app.command_decompose_corner_components();
        let after = app.font.project.document_layer("A", &layer_id).unwrap();
        assert!(after.corner_components().is_empty());
        assert_eq!(after.contours().count(), 2);

        app.undo_active_edit(false);
        let undone = app.font.project.document_layer("A", &layer_id).unwrap();
        assert_eq!(undone.corner_components().len(), 1);
        assert_eq!(undone.contours().count(), 1);
        std::fs::remove_dir_all(path).expect("remove disposable corner font");
    }

    #[test]
    fn generated_features_are_undoable() {
        let path = disposable_font("feature-history");
        let mut font = norad::Font::new();
        let mut base = norad::Glyph::new("A");
        base.anchors.push(norad::Anchor::new(
            250.0,
            700.0,
            Some(norad::Name::new("top").expect("anchor name")),
            None,
            None,
        ));
        let mut mark = norad::Glyph::new("acutecomb");
        mark.anchors.push(norad::Anchor::new(
            0.0,
            0.0,
            Some(norad::Name::new("_top").expect("anchor name")),
            None,
            None,
        ));
        font.default_layer_mut().insert_glyph(base);
        font.default_layer_mut().insert_glyph(mark);
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");
        app.open_glyph(app.font.index_of("A").expect("A"));

        app.generate_features();
        let generated = app.inspector.features_buf.clone();
        assert!(generated.contains("feature mark"));
        assert!(app.font.feature_text().is_empty());
        assert!(app.inspector.features_edited);
        assert!(!app.save(), "an unapplied draft cannot be silently skipped");
        app.apply_features();
        assert_eq!(app.font.feature_text(), generated);
        assert!(!app.inspector.features_edited);
        app.undo_active_edit(false);
        assert!(app.font.feature_text().is_empty());
        assert!(app.inspector.features_buf.is_empty());
        app.undo_active_edit(true);
        assert_eq!(app.font.feature_text(), generated);
        assert_eq!(app.inspector.features_buf, generated);
        assert!(app.save());
        let reopened = Workspace::open(&path).expect("reopen generated features");
        assert_eq!(reopened.font.feature_text(), generated);
        assert_eq!(reopened.inspector.features_buf, generated);
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn feature_draft_reverts_without_dirtying_the_font() {
        let path = disposable_font("feature-revert");
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        font.features = "languagesystem DFLT dflt;\n".into();
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");

        app.edit_features("feature liga { sub A A by A; } liga;\n".into());
        assert!(app.inspector.features_edited);
        assert!(app.modified);
        app.revert_features();
        assert_eq!(app.inspector.features_buf, "languagesystem DFLT dflt;\n");
        assert!(!app.inspector.features_edited);
        assert!(!app.modified);
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn generated_joining_features_are_a_reviewed_draft() {
        use runebender::text::arabic_features::BLOCK_BEGIN;

        let path = disposable_font("joining-draft");
        let mut font = norad::Font::new();
        let mut beh = norad::Glyph::new("beh-ar");
        beh.codepoints.insert('\u{0628}');
        font.default_layer_mut().insert_glyph(beh);
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("beh-ar.init"));
        font.features = "languagesystem DFLT dflt;\nlanguagesystem arab dflt;\n".into();
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");

        app.generate_joining_features();
        let generated = app.inspector.features_buf.clone();
        assert!(generated.contains(BLOCK_BEGIN), "{generated}");
        assert!(generated.contains("sub beh-ar by beh-ar.init;"));
        assert!(app.inspector.features_edited);
        assert_eq!(app.font.feature_text(), font.features);
        // A second run on the draft changes nothing.
        app.generate_joining_features();
        assert_eq!(app.inspector.features_buf, generated);
        app.revert_features();
        assert_eq!(app.inspector.features_buf, font.features);
        app.generate_joining_features();
        app.apply_features();
        assert_eq!(app.font.feature_text(), generated);
        assert!(
            app.inspector
                .features_status
                .as_deref()
                .is_some_and(|status| status.contains("compiled clean")),
            "{:?}",
            app.inspector.features_status
        );
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn rename_anchor_preserves_its_identity_and_undoes_new_attachments() {
        let path = disposable_font("rename-anchor");
        let mut font = norad::Font::new();
        let mut base = norad::Glyph::new("A");
        let identifier = norad::Identifier::new("base-attachment").unwrap();
        for (name, id) in [("anchor.0", Some(identifier.clone())), ("bottom", None)] {
            base.anchors.push(norad::Anchor::new(
                300.0,
                700.0,
                Some(norad::Name::new(name).unwrap()),
                None,
                id,
            ));
        }
        let mut mark = norad::Glyph::new("acutecomb");
        mark.anchors.push(norad::Anchor::new(
            0.0,
            0.0,
            Some(norad::Name::new("_top").unwrap()),
            None,
            None,
        ));
        let mut composed = norad::Glyph::new("Aacute");
        for (name, x) in [("A", 0.0), ("acutecomb", 17.0)] {
            composed.components.push(norad::Component::new(
                norad::Name::new(name).unwrap(),
                norad::AffineTransform {
                    x_offset: x,
                    ..Default::default()
                },
                None,
            ));
        }
        for glyph in [base, mark, composed] {
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.save(&path).unwrap();
        let mut app = Workspace::open(&path).unwrap();
        app.open_glyph(app.font.index_of("A").unwrap());
        let anchor = app.session.anchor_id_at(0).unwrap();
        Arc::make_mut(&mut app.session)
            .selected_anchors
            .insert(anchor);
        let before = app.font.project.document_snapshot();
        let mut draft = app
            .font
            .project
            .begin_document_layer_transaction(app.session.canonical_address().unwrap())
            .unwrap();
        assert_eq!(
            draft
                .draft_mut()
                .add_anchor("bad\nname".into(), kurbo::Point::ZERO),
            Err(runebender::font::DocumentEditError::InvalidAnchorName)
        );
        app.rename_anchor(anchor, "bottom");
        assert!(app.note.contains("already has that name"));
        app.rename_anchor(anchor, "bad\nname");
        assert!(app.note.contains("control characters"));
        app.rename_anchor(anchor, "anchor.0");
        assert_eq!(app.font.project.document_snapshot(), before);
        assert!(app.history_step_count(false) == 0);

        app.rename_anchor(anchor, "top");
        assert_eq!(app.session.selected_anchor(), Some(anchor));
        let layer = app.session.canonical_address().unwrap().layer.clone();
        let moved = app
            .font
            .project
            .document_layer("Aacute", &layer)
            .unwrap()
            .components()
            .nth(1)
            .unwrap()
            .transform();
        assert_eq!(moved.as_coeffs(), [1.0, 0.0, 0.0, 1.0, 300.0, 700.0]);
        let after = app.font.project.document_snapshot();
        assert_eq!(app.history_step_count(false), 1);
        app.undo_active_edit(false);
        assert_eq!(app.font.project.document_snapshot(), before);
        app.undo_active_edit(true);
        assert_eq!(app.font.project.document_snapshot(), after);
        assert!(app.save());
        let reopened = norad::Font::load(&path).unwrap();
        let saved = &reopened.get_glyph("A").unwrap().anchors[0];
        assert_eq!(saved.name.as_deref(), Some("top"));
        assert_eq!(saved.identifier(), Some(&identifier));
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn anchor_drag_delete_undo_and_reopen() {
        let path = disposable_font("anchor-history");
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("beh-ar");
        glyph.anchors.push(norad::Anchor::new(
            300.0,
            500.0,
            Some(norad::Name::new("top").expect("anchor name")),
            None,
            None,
        ));
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).expect("save disposable test font");
        let mut app = Workspace::open(&path).expect("open test font");
        app.open_glyph(app.font.index_of("beh-ar").expect("beh-ar"));

        let mut session = (*app.session).clone();
        let anchor = session.anchor_id_at(0).expect("canonical anchor identity");
        session.selected_anchors = std::collections::HashSet::from([anchor]);
        session.begin_point_drag();
        session.drag_points_to((40.0, 60.0), false);
        session.drag_points_to((60.0, 80.0), false);
        session.end_point_drag();
        app.sync_session_from(&mut session);
        app.session = Arc::new(session);
        assert_eq!(app.history_step_count(false), 1);
        app.undo_open_glyph(false);
        assert_eq!(
            app.session.anchor_points()[0].1,
            kurbo::Point::new(300.0, 500.0)
        );
        app.undo_open_glyph(true);
        assert_eq!(
            app.session.anchor_points()[0].1,
            kurbo::Point::new(360.0, 580.0)
        );

        let mut session = (*app.session).clone();
        let anchor = session.anchor_id_at(0).expect("canonical anchor identity");
        session.selected_anchors = std::collections::HashSet::from([anchor]);
        assert!(session.delete_selected_anchor());
        app.sync_session_from(&mut session);
        app.session = Arc::new(session);
        assert!(app.session.anchor_points().is_empty());
        app.undo_open_glyph(false);
        assert_eq!(app.session.anchor_points().len(), 1);
        assert!(app.save());
        let reopened = Workspace::open(&path).expect("reopen saved anchor");
        let source = reopened.font.project.source_id(0).unwrap();
        let layer = reopened
            .font
            .project
            .document_source(source)
            .unwrap()
            .default_layer();
        let anchor = reopened
            .font
            .project
            .document_layer("beh-ar", &layer)
            .unwrap()
            .anchors()
            .next()
            .unwrap();
        assert_eq!((anchor.position().x, anchor.position().y), (360.0, 580.0));
        std::fs::remove_dir_all(path).expect("remove disposable font");
    }

    #[test]
    fn right_side_group_prefix_font_info_edit_and_inline_metrics_key_work() {
        use crate::application::state::workspace::FontInfoField as F;

        let mut app = Workspace::open(std::path::Path::new("tests/fixtures/core/Core-Regular.ufo"))
            .expect("open core fixture");
        app.selected = Some(0);
        app.inspector.group_name_buf = "|round".into();
        app.new_group_from_buf();
        let source = app.font.project.source_id(app.font.active()).unwrap();
        assert!(
            app.font
                .project
                .document_font_metadata(source)
                .unwrap()
                .groups()
                .contains_key("public.kern2.round"),
            "leading `|` should create a public.kern2 group"
        );

        app.commit_font_info_field(F::ItalicAngle, "-12".into());
        assert_eq!(app.session.metrics.italic_angle, -12.0);
        assert_eq!(app.inspector.font_info.italic_angle, "-12");
        app.undo_active_edit(false);
        assert_eq!(app.session.metrics.italic_angle, 0.0);

        let first = app.font.glyphs[0].name.clone();
        app.open_glyph(0);
        app.set_lsb_from_buf("=50".into());
        let layer = app
            .font
            .project
            .document_source(source)
            .unwrap()
            .default_layer();
        assert_eq!(
            app.font
                .project
                .document_layer(&first, &layer)
                .unwrap()
                .metrics_key(true)
                .unwrap(),
            Some("=50")
        );
    }

    #[test]
    fn interactive_workspace_round_trips_multi_master_glyphs_and_compiles() {
        use crate::application::state::workspace::FontInfoField as F;

        let dir = std::env::temp_dir().join(format!(
            "runebender-workspace-glyphs-roundtrip-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let glyphs_path = dir.join("EditorRoundTrip.glyphs");
        let source = r#"{
.formatVersion = 3;
axes = (
{ name = Weight; tag = wght; }
);
familyName = EditorRoundTrip;
fontMaster = (
{
axesValues = (300);
id = m_light;
metricValues = ({ pos = 750; }, { pos = 700; }, { pos = 500; }, { pos = 0; }, { pos = -250; });
name = Light;
customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 300; }); });
},
{
axesValues = (700);
id = m_bold;
metricValues = ({ pos = 750; }, { pos = 700; }, { pos = 500; }, { pos = 0; }, { pos = -250; });
name = Bold;
customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 700; }); });
}
);
glyphs = (
{
glyphname = A;
layers = (
{
anchors = ({ name = top; pos = (300,720); });
layerId = m_light;
shapes = ({ closed = 1; nodes = ((50,0,l),(550,0,l),(550,700,l),(50,700,l)); });
width = 600;
},
{
anchors = ({ name = top; pos = (320,720); });
layerId = m_bold;
shapes = ({ closed = 1; nodes = ((50,0,l),(590,0,l),(590,700,l),(50,700,l)); });
width = 640;
}
);
unicode = 65;
},
{
glyphname = B;
layers = (
{
layerId = m_light;
shapes = ({ closed = 1; nodes = ((80,0,l),(520,0,l),(520,700,l),(80,700,l)); });
width = 600;
},
{
layerId = m_bold;
shapes = ({ closed = 1; nodes = ((80,0,l),(560,0,l),(560,700,l),(80,700,l)); });
width = 640;
}
);
unicode = 66;
}
);
instances = (
{ axesValues = (300); name = Regular; weightClass = 400; customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 300; }); }); },
{ axesValues = (700); isBold = 1; name = Bold; weightClass = 700; customParameters = ({ name = "Axis Location"; value = ({ Axis = Weight; Location = 700; }); }); },
{ axesValues = (0); name = Regular; type = variable; }
);
metrics = ({ type = ascender; }, { type = "cap height"; }, { type = "x-height"; }, { type = baseline; }, { type = descender; });
unitsPerEm = 1000;
}"#;
        std::fs::write(&glyphs_path, source).expect("write glyphs fixture");

        let mut app = Workspace::open(&glyphs_path).expect("open multi-master glyphs");
        // Working copy must live in the private cache, not beside the source file.
        let dir_entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            dir_entries,
            vec![std::ffi::OsString::from("EditorRoundTrip.glyphs")],
            "opening a .glyphs file must not leave sibling working files beside it"
        );

        // Edit glyph A contour point + anchor on master 0 (Light) with undo/redo.
        app.open_glyph(app.font.index_of("A").expect("glyph A"));
        let mut session = (*app.session).clone();
        session.select_all();
        session.begin_point_drag();
        session.drag_points_to((10.0, 0.0), false);
        session.end_point_drag();
        app.sync_session_from(&mut session);
        app.session = Arc::new(session);

        let mut session = (*app.session).clone();
        session.selection.clear();
        let anchor = session.anchor_id_at(0).expect("anchor top");
        session.selected_anchors = std::collections::HashSet::from([anchor]);
        session.begin_point_drag();
        session.drag_points_to((15.0, 20.0), false);
        session.end_point_drag();
        app.sync_session_from(&mut session);
        app.session = Arc::new(session);

        app.undo_open_glyph(false);
        assert_eq!(
            app.session.anchor_points()[0].1,
            kurbo::Point::new(310.0, 720.0)
        );
        app.undo_open_glyph(true);
        assert_eq!(
            app.session.anchor_points()[0].1,
            kurbo::Point::new(325.0, 740.0)
        );

        // Set B's left sidebearing via inline metrics key `=A+10`.
        app.open_glyph(app.font.index_of("B").expect("glyph B"));
        app.set_lsb_from_buf("=A+10".into());

        // Edit Font Info italic angle on Light, then switch to Bold master and edit its italic angle.
        app.commit_font_info_field(F::ItalicAngle, "-8".into());
        assert_eq!(app.session.metrics.italic_angle, -8.0);
        app.set_master(1);
        app.commit_font_info_field(F::ItalicAngle, "-8".into());
        app.set_master(0);

        // Save back into the original .glyphs file, drop workspace, and reopen.
        assert!(
            app.save(),
            "saving multi-master glyphs failed: {}",
            app.note
        );
        drop(app);

        let mut dir_entries_after: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        dir_entries_after.sort();
        assert_eq!(
            dir_entries_after,
            vec![
                "EditorRoundTrip (before Runebender).glyphs".to_owned(),
                "EditorRoundTrip.glyphs".to_owned(),
            ],
            "saving and closing must not leave working-copy UFO/Designspace files beside the .glyphs source"
        );

        let reopened = Workspace::open(&glyphs_path).expect("reopen saved glyphs");
        let light_source = reopened.font.project.source_id(0).unwrap();
        let light_layer = reopened
            .font
            .project
            .document_source(light_source)
            .unwrap()
            .default_layer();
        assert_eq!(reopened.font.font_info().metrics.italic_angle, Some(-8.0));
        let a_layer = reopened
            .font
            .project
            .document_layer("A", &light_layer)
            .unwrap();
        let moved_contour_x = a_layer
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position()
            .x;
        assert_eq!(moved_contour_x, 60.0);
        let a_anchor = a_layer.anchors().next().unwrap().position();
        assert_eq!((a_anchor.x, a_anchor.y), (325.0, 740.0));
        let b_layer = reopened
            .font
            .project
            .document_layer("B", &light_layer)
            .unwrap();
        assert_eq!(b_layer.metrics_key(true).unwrap(), Some("=A+10"));

        let compiled = runebender::font::compiler::CompiledFont::export(
            reopened.font.project.babelfont_snapshot().unwrap(),
            runebender::font::compiler::ExportCompileOptions::default(),
        )
        .expect("saved glyphs compiles cleanly");
        assert!(
            !compiled.bytes.is_empty(),
            "compiled variable font should not be empty"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn vertical_metrics_vhea_and_vert_feature_generation_round_trip_with_undo() {
        use crate::application::state::workspace::FontInfoField as F;

        let path = disposable_font("cjkv-vertical");
        let mut font = norad::Font::new();
        for name in ["a-hira", "a-hira.vert"] {
            let mut glyph = norad::Glyph::new(name);
            glyph.width = 1000.0;
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.save(&path).expect("save cjkv fixture");

        let mut app = Workspace::open(&path).expect("open cjkv fixture");
        app.open_glyph(app.font.index_of("a-hira").unwrap());
        app.set_v_advance_from_buf("1000".into());
        app.set_v_origin_from_buf("880".into());
        assert_eq!(app.inspector.v_advance_buf, "1000");
        assert_eq!(app.inspector.v_origin_buf, "880");

        let address = app.session.canonical_address().unwrap().clone();
        let layer = app
            .font
            .project
            .document_layer(&address.glyph, &address.layer)
            .unwrap();
        assert_eq!(layer.height(), 1000.0);
        assert_eq!(layer.vertical_origin(), Some(880.0));

        // Undo vertical origin and redo it cleanly.
        app.undo_active_edit(false);
        assert_eq!(
            app.font
                .project
                .document_layer(&address.glyph, &address.layer)
                .unwrap()
                .vertical_origin(),
            None
        );
        app.undo_active_edit(true);
        assert_eq!(
            app.font
                .project
                .document_layer(&address.glyph, &address.layer)
                .unwrap()
                .vertical_origin(),
            Some(880.0)
        );

        // Edit vhea Font Info metrics and generate `vert` feature from `a-hira.vert`.
        app.commit_font_info_field(F::VheaAsc, "500".into());
        app.commit_font_info_field(F::VheaDesc, "-500".into());
        app.commit_font_info_field(F::VheaGap, "0".into());
        assert_eq!(
            app.font.font_info().open_type_metrics.vhea_ascender,
            Some(500)
        );
        assert_eq!(
            app.font.font_info().open_type_metrics.vhea_descender,
            Some(-500)
        );
        assert_eq!(
            app.font.font_info().open_type_metrics.vhea_line_gap,
            Some(0)
        );

        app.generate_features();
        assert!(app.inspector.features_buf.contains("feature vert {"));
        assert!(
            app.inspector
                .features_buf
                .contains("sub a-hira by a-hira.vert;")
        );

        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn alignment_zones_group_metrics_keys_and_interpolated_nudge_work() {
        use crate::application::state::workspace::FontInfoField as F;

        let path = disposable_font("phase3-craft");
        let mut font = norad::Font::new();
        // Glyph O: simple cubic arch (0,0) -> (0,300), (0,600) -> (0,900) so interpolated nudge scales handles.
        let mut o = norad::Glyph::new("O");
        o.width = 700.0;
        let mut contour = norad::Contour::default();
        for (x, y, pt) in [
            (100.0, 0.0, norad::PointType::Curve),
            (100.0, 300.0, norad::PointType::OffCurve),
            (250.0, 600.0, norad::PointType::OffCurve),
            (400.0, 900.0, norad::PointType::Curve),
            (600.0, 900.0, norad::PointType::Line),
            (600.0, 0.0, norad::PointType::Line),
        ] {
            contour
                .points
                .push(norad::ContourPoint::new(x, y, pt, false, None, None));
        }
        o.contours.push(contour);
        font.default_layer_mut().insert_glyph(o);

        let mut c = norad::Glyph::new("C");
        c.width = 700.0;
        let mut c_contour = norad::Contour::default();
        for (x, y) in [(50.0, 0.0), (550.0, 0.0), (550.0, 700.0), (50.0, 700.0)] {
            c_contour.points.push(norad::ContourPoint::new(
                x,
                y,
                norad::PointType::Line,
                false,
                None,
                None,
            ));
        }
        c.contours.push(c_contour);
        font.default_layer_mut().insert_glyph(c);
        font.groups.insert(
            norad::Name::new("public.kern1.round").unwrap(),
            vec![norad::Name::new("O").unwrap()],
        );
        font.save(&path).expect("save phase3 fixture");

        let mut app = Workspace::open(&path).expect("open phase3 fixture");

        // 1. BlueValues / OtherBlues / StemSnapH / StemSnapV edit and parse validation.
        app.commit_font_info_field(F::BlueValues, "-15 0 700 715".into());
        app.commit_font_info_field(F::OtherBlues, "-250 -235".into());
        app.commit_font_info_field(F::StemSnapH, "80 90".into());
        app.commit_font_info_field(F::StemSnapV, "92 100".into());
        assert_eq!(
            app.font.font_info().metrics.alignment_zone_pairs(),
            vec![(-15.0, 0.0), (700.0, 715.0), (-250.0, -235.0)]
        );
        assert_eq!(app.inspector.font_info.blue_values, "-15 0 700 715");
        // Odd number of BlueValues is rejected without mutating the stored zones.
        app.commit_font_info_field(F::BlueValues, "-15 0 700".into());
        assert_eq!(
            app.font.font_info().metrics.postscript_blue_values,
            Some(vec![-15.0, 0.0, 700.0, 715.0])
        );

        // 2. `@group` metrics key resolution (`=@round+10` resolves against O's LSB = 100 -> 110).
        app.open_glyph(app.font.index_of("C").unwrap());
        app.set_lsb_from_buf("=@round+10".into());
        assert_eq!(app.session.side_bearings().unwrap().lsb, 110);

        // 3. Interpolated nudge scales off-curve handles proportionally when moving P0=(100,0) -> (130,0).
        app.open_glyph(app.font.index_of("O").unwrap());
        let mut session = (*app.session).clone();
        let p0_id = session.point_id_at(0, 0).unwrap();
        session.selection.insert(p0_id);
        assert!(session.nudge_interpolated(30.0, 0.0));
        let paths = session.paths();
        let moved: Vec<_> = paths[0].points().iter().collect();
        // Original span x: 100 -> 400 (len 300), H0 at t=0.0 (x=100), H1 at t=0.5 (x=250).
        // After moving P0 to 130 (new span 270): H0 -> 130, H1 -> 130 + 0.5*270 = 265, P1 -> 400.
        assert_eq!(moved[0].point.x, 130.0);
        assert_eq!(moved[1].point.x, 130.0);
        assert_eq!(moved[2].point.x, 265.0);
        assert_eq!(moved[3].point.x, 400.0);

        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn qa_remediation_corrects_contour_direction_and_undoes() {
        let path = disposable_font("qa-remediation");
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 600.0;
        // Clockwise outer square (PostScript UFO expects counter-clockwise).
        let mut contour = norad::Contour::default();
        for (x, y) in [(50.0, 0.0), (50.0, 700.0), (550.0, 700.0), (550.0, 0.0)] {
            contour.points.push(norad::ContourPoint::new(
                x,
                y,
                norad::PointType::Line,
                false,
                None,
                None,
            ));
        }
        glyph.contours.push(contour);
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).expect("save qa remediation fixture");

        let mut app = Workspace::open(&path).expect("open qa remediation fixture");
        let fixed = app.apply_qa_remediation("correct_contour_direction", vec!["A".into()]);
        assert_eq!(fixed, 1);
        assert!(app.note.contains("Fixed 1 glyph(s)"));
        // Re-running is a no-op once contour direction is already correct.
        assert_eq!(
            app.apply_qa_remediation("correct_contour_direction", vec!["A".into()]),
            0
        );

        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn google_fonts_os2_and_name_metadata_commit_and_undo() {
        use crate::application::state::workspace::FontInfoField as F;

        let path = disposable_font("gf-font-info");
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        font.save(&path).expect("save gf font info fixture");

        let mut app = Workspace::open(&path).expect("open gf font info fixture");
        app.commit_font_info_field(F::WeightClass, "700".into());
        app.commit_font_info_field(F::WidthClass, "3".into());
        app.commit_font_info_field(F::VendorId, "GOOG".into());
        app.set_font_info_use_typo_metrics(true);
        app.commit_font_info_field(F::Copyright, "Copyright 2026 Authors".into());
        app.commit_font_info_field(F::Designer, "Runebender Foundry".into());
        app.commit_font_info_field(F::DesignerUrl, "https://runebender.org".into());
        app.commit_font_info_field(F::License, "OFL-1.1".into());
        app.commit_font_info_field(F::LicenseUrl, "https://openfontlicense.org".into());
        app.commit_font_info_field(F::Manufacturer, "Runebender".into());
        app.commit_font_info_field(F::Version, "2.5".into());
        app.commit_font_info_field(F::Description, "Test GF family".into());

        let info = app.font.font_info();
        assert_eq!(info.open_type.weight_class, Some(700));
        assert_eq!(
            info.open_type.width_class,
            Some(OpenTypeWidthClass::Condensed)
        );
        assert_eq!(info.open_type.vendor_id.as_deref(), Some("GOOG"));
        assert!(
            info.open_type
                .fs_selection
                .as_ref()
                .is_some_and(|bits| bits.contains(&7))
        );
        assert_eq!(
            info.names.copyright.as_deref(),
            Some("Copyright 2026 Authors")
        );
        assert_eq!(info.names.designer.as_deref(), Some("Runebender Foundry"));
        assert_eq!(
            info.names.designer_url.as_deref(),
            Some("https://runebender.org")
        );
        assert_eq!(info.names.license.as_deref(), Some("OFL-1.1"));
        assert_eq!(
            info.names.license_url.as_deref(),
            Some("https://openfontlicense.org")
        );
        assert_eq!(info.names.manufacturer.as_deref(), Some("Runebender"));
        assert_eq!(info.version_major, Some(2));
        assert_eq!(info.version_minor, Some(5));
        assert_eq!(info.names.description.as_deref(), Some("Test GF family"));
        assert_eq!(app.inspector.font_info.weight_class, "700");
        assert_eq!(app.inspector.font_info.width_class, "3");
        assert_eq!(app.inspector.font_info.vendor_id, "GOOG");
        assert!(app.inspector.font_info.use_typo_metrics);
        assert_eq!(app.inspector.font_info.version, "2.5");

        // Invalid values are rejected without mutating stored OS/2 fields.
        app.commit_font_info_field(F::WeightClass, "2000".into());
        assert_eq!(app.font.font_info().open_type.weight_class, Some(700));
        app.commit_font_info_field(F::VendorId, "TOOLONG".into());
        assert_eq!(
            app.font.font_info().open_type.vendor_id.as_deref(),
            Some("GOOG")
        );

        // Undo Description -> Version -> Manufacturer -> LicenseUrl -> License -> DesignerUrl
        // -> Designer -> Copyright -> UseTypoMetrics -> VendorId -> WidthClass -> WeightClass.
        for _ in 0..12 {
            app.undo_active_edit(false);
        }
        let undone = app.font.font_info();
        assert_eq!(undone.open_type.weight_class, None);
        assert_eq!(undone.open_type.width_class, None);
        assert_eq!(undone.open_type.vendor_id, None);
        assert!(!app.inspector.font_info.use_typo_metrics);
        assert_eq!(undone.names.copyright, None);
        assert_eq!(undone.names.designer, None);

        // Redo restores the OS/2 weight class.
        app.undo_active_edit(true);
        assert_eq!(app.font.font_info().open_type.weight_class, Some(700));
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn glyph_export_toggle_and_production_name_commit_save_and_undo() {
        let path = disposable_font("glyph-export-psname");
        let mut font = norad::Font::new();
        for name in ["A", "_corner.serif", "alef-ar"] {
            font.default_layer_mut()
                .insert_glyph(norad::Glyph::new(name));
        }
        font.save(&path).expect("save export/psname fixture");

        let mut app = Workspace::open(&path).expect("open export/psname fixture");
        let source = app.font.project.source_id(0).unwrap();
        assert!(app.font.glyph_is_exported("_corner.serif"));
        assert_eq!(
            app.font
                .project
                .document_glyph_production_name(source, "alef-ar"),
            None
        );

        app.set_glyph_exported("_corner.serif", false);
        assert!(!app.font.glyph_is_exported("_corner.serif"));

        app.set_glyph_production_name("alef-ar", "uni0627".into());
        assert_eq!(
            app.font
                .project
                .document_glyph_production_name(source, "alef-ar"),
            Some("uni0627")
        );

        // Invalid whitespace production name is rejected without modifying the stored name.
        app.set_glyph_production_name("alef-ar", "bad name".into());
        assert_eq!(
            app.font
                .project
                .document_glyph_production_name(source, "alef-ar"),
            Some("uni0627")
        );

        // Save and verify both UFO lib keys persist on disk.
        assert!(app.save(), "save failed: {}", app.note);
        let saved = norad::Font::load(&path).expect("reload saved UFO");
        assert_eq!(
            runebender::formats::metadata::lib_keys::read_production_name(&saved, "alef-ar")
                .as_deref(),
            Some("uni0627")
        );
        assert_eq!(
            saved.lib.get("public.skipExportGlyphs"),
            Some(&plist::Value::Array(vec!["_corner.serif".into()]))
        );

        // Undo production name, then undo export flag.
        app.undo_active_edit(false);
        assert_eq!(
            app.font
                .project
                .document_glyph_production_name(source, "alef-ar"),
            None
        );
        assert!(!app.font.glyph_is_exported("_corner.serif"));

        app.undo_active_edit(false);
        assert!(app.font.glyph_is_exported("_corner.serif"));

        // Redo restores both in order.
        app.undo_active_edit(true);
        assert!(!app.font.glyph_is_exported("_corner.serif"));
        app.undo_active_edit(true);
        assert_eq!(
            app.font
                .project
                .document_glyph_production_name(source, "alef-ar"),
            Some("uni0627")
        );
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn align_distribute_rotate_scale_guidelines_and_edit_background_work_with_undo() {
        let path = disposable_font("transform-guides-bg");
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 600.0;
        glyph.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(100.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(200.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(500.0, 400.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(100.0, 400.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).expect("save transform fixture");

        let mut app = Workspace::open(&path).expect("open transform fixture");
        app.open_glyph(app.font.index_of("A").unwrap());
        let p0 = app.session.point_id_at(0, 0).unwrap();
        let p1 = app.session.point_id_at(0, 1).unwrap();
        let p2 = app.session.point_id_at(0, 2).unwrap();

        // 1. Align p0 (x=100) and p2 (x=500) to Left -> both at x=100; undo restores p2 to 500.
        Arc::make_mut(&mut app.session).selection = [p0, p2].into_iter().collect();
        app.command_align_selected(AlignAxis::Left);
        let p2_pos = app
            .session
            .current_layer()
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .nth(2)
            .unwrap()
            .position();
        assert_eq!(p2_pos.x, 100.0);
        app.undo_active_edit(false);
        let p2_undone = app
            .session
            .current_layer()
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .nth(2)
            .unwrap()
            .position();
        assert_eq!(p2_undone.x, 500.0);

        // 2. Distribute p0 (100), p1 (200), p2 (500) horizontally -> p1 moves to 300; undo -> 200.
        Arc::make_mut(&mut app.session).selection = [p0, p1, p2].into_iter().collect();
        app.command_distribute_selected(true);
        let p1_pos = app
            .session
            .current_layer()
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .nth(1)
            .unwrap()
            .position();
        assert!((p1_pos.x - 300.0).abs() < 1e-6);
        app.undo_active_edit(false);
        let p1_undone = app
            .session
            .current_layer()
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .nth(1)
            .unwrap()
            .position();
        assert!((p1_undone.x - 200.0).abs() < 1e-6);

        // 3. Rotate whole layer 90° (empty selection) and undo.
        Arc::make_mut(&mut app.session).selection.clear();
        let before_rotate = projected_glyph(&app.session);
        app.inspector.rotate_deg_buf = "90".into();
        app.command_rotate_selected_buf();
        assert_ne!(projected_glyph(&app.session), before_rotate);
        app.undo_active_edit(false);
        assert_eq!(projected_glyph(&app.session), before_rotate);

        // 4. Scale whole layer 200% (width 400 -> 800) and undo.
        app.inspector.scale_pct_buf = "200".into();
        app.command_scale_selected_buf();
        let scaled_bounds = app
            .session
            .current_layer()
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), point| {
                (lo.min(point.position().x), hi.max(point.position().x))
            });
        assert!((scaled_bounds.1 - scaled_bounds.0 - 800.0).abs() < 1e-6);
        app.undo_active_edit(false);
        assert_eq!(projected_glyph(&app.session), before_rotate);

        // 5. Add horizontal + vertical local guidelines, remove first, and undo both.
        app.command_add_local_guideline(true);
        app.command_add_local_guideline(false);
        assert_eq!(app.session.current_layer().unwrap().guidelines().len(), 2);
        app.command_remove_local_guideline(0);
        assert_eq!(app.session.current_layer().unwrap().guidelines().len(), 1);
        app.undo_active_edit(false);
        assert_eq!(app.session.current_layer().unwrap().guidelines().len(), 2);
        app.undo_active_edit(false);
        app.undo_active_edit(false);
        assert!(app.session.current_layer().unwrap().guidelines().is_empty());

        // 6. Toggle Edit Background switches onto `public.background` and back to master layer.
        assert!(!app.editing_background_layer());
        app.command_toggle_edit_background();
        assert!(app.editing_background_layer());
        assert_eq!(
            app.session.canonical_address().unwrap().layer.name,
            "public.background"
        );
        app.command_toggle_edit_background();
        assert!(!app.editing_background_layer());
        assert_eq!(
            app.session.canonical_address().unwrap().layer.name,
            "public.default"
        );

        std::fs::remove_dir_all(&path).ok();
    }
}
