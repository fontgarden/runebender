// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Interpolation-tool intent and private pointer drafts; Project owns committed trajectories.

use std::collections::BTreeSet;
use std::sync::Arc;

use kurbo::{BezPath, CubicBez, Point, Rect, Shape, Vec2};
use runebender::font::hoi::{HoiCurvePreset, HoiInterval, apply_hoi_curve_preset};
use runebender::font::model::hoi_trajectories::{HoiEasing, HoiTrajectory};
use runebender::font::variable::GlyphLayerAddress;

use crate::application::state::workspace::{Tool, Workspace};

#[derive(Clone, Debug)]
pub(crate) struct InterpolationState {
    pub glyph: String,
    pub interval: usize,
    pub selected: BTreeSet<usize>,
    pub progress: f64,
    pub compare: bool,
    pub preview_only: bool,
    pub show_all_paths: bool,
    pub show_linear_ghost: bool,
    pub show_steps: bool,
    pub playing: bool,
    playback_direction: f64,
    draft: Option<Draft>,
}

impl Default for InterpolationState {
    fn default() -> Self {
        Self {
            glyph: String::new(),
            interval: 0,
            selected: BTreeSet::new(),
            progress: 0.5,
            compare: false,
            preview_only: false,
            show_all_paths: false,
            show_linear_ghost: true,
            show_steps: false,
            playing: false,
            playback_direction: 1.0,
            draft: None,
        }
    }
}

#[derive(Clone, Debug)]
struct Draft {
    revision: u64,
    glyph: String,
    interval: usize,
    records: Vec<HoiTrajectory>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Connection {
    pub record: HoiTrajectory,
    pub points: [Point; 4],
}

impl Connection {
    /// Whether this trajectory deviates from straight linear interpolation or uses non-linear easing.
    pub(crate) fn is_curved(&self) -> bool {
        if self.record.easing != HoiEasing::Linear {
            return true;
        }
        let [p0, c1, c2, p1] = self.points;
        let t1 = p0.lerp(p1, 1.0 / 3.0);
        let t2 = p0.lerp(p1, 2.0 / 3.0);
        c1.distance(t1) > 0.5 || c2.distance(t2) > 0.5
    }
}

pub(crate) use crate::application::widgets::font::progression_strip::ProgressionStep;

/// Immutable drawing inputs; the widget never receives a mutable font.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InterpolationCanvas {
    pub glyph: String,
    pub revision: u64,
    pub interval: HoiInterval,
    pub progress: f64,
    pub connections: Vec<Connection>,
    pub selected: BTreeSet<usize>,
    pub endpoints: [Arc<BezPath>; 2],
    pub preview: Arc<BezPath>,
    pub linear_ghost: Option<Arc<BezPath>>,
    pub step_outlines: Vec<Arc<BezPath>>,
    pub progression: Vec<ProgressionStep>,
    pub compiled: Option<Arc<BezPath>>,
    pub comparison_status: String,
    pub preview_only: bool,
    pub show_all_paths: bool,
    pub playing: bool,
}

impl InterpolationCanvas {
    /// A frame independent of the current weight, so scrubbing never rescales the proof.
    pub(crate) fn reference_bounds(&self) -> Rect {
        let mut bounds = self.endpoints[0]
            .bounding_box()
            .union(self.endpoints[1].bounding_box());
        for connection in &self.connections {
            let [a, b, c, d] = connection.points;
            bounds = bounds.union(CubicBez::new(a, b, c, d).bounding_box());
        }
        bounds
    }
}

#[derive(Clone, Debug)]
pub(crate) enum InterpolationEvent {
    Select(Vec<usize>),
    Begin(Vec<usize>),
    Controls(Vec<(usize, [[f64; 2]; 2])>),
    Finish,
    Cancel,
    Nudge { delta: Vec2, control: Option<usize> },
    Reset,
    ResetIndex(usize),
    SelectAll,
    SelectCurved,
    AdvancePlayback(f64),
}

impl Workspace {
    fn preferred_interpolation_interval(&self, intervals: &[HoiInterval]) -> usize {
        let source = self.font.project.source_id(self.font.active());
        if let Ok(records) = self.font.project.hoi_trajectories() {
            let glyph = &self.session.glyph_name;
            let has_curved = |interval: &HoiInterval| {
                interval_has_curved_trajectory(&self.font.project, glyph, interval, &records)
            };
            if let Some(index) = intervals
                .iter()
                .position(|span| Some(span.lower.source) == source && has_curved(span))
            {
                return index;
            }
            if let Some(index) = intervals.iter().position(has_curved) {
                return index;
            }
        }
        intervals
            .iter()
            .position(|span| Some(span.lower.source) == source)
            .unwrap_or_else(|| intervals.len().saturating_sub(1))
    }

    fn ensure_interpolation(&mut self) {
        if self.interpolation.glyph != self.session.glyph_name {
            let intervals = self
                .font
                .project
                .hoi_intervals(&self.session.glyph_name)
                .unwrap_or_default();
            let interval = self.preferred_interpolation_interval(&intervals);
            self.interpolation = InterpolationState {
                glyph: self.session.glyph_name.clone(),
                interval,
                ..InterpolationState::default()
            };
        }
    }

    pub(crate) fn begin_interpolation(&mut self) {
        self.ensure_interpolation();
        self.interpolation.draft = None;
        self.interpolation.playing = false;
        self.has_text_session = false;
        self.right_collapsed = false;
        self.sync_axes_from_interpolation();
        if let Err(error) = self.interpolation_canvas() {
            self.note = error;
        } else {
            self.note =
                "Drag any node on the outline to sculpt HOI · Double-click to reset · Esc to finish"
                    .into();
        }
    }

    /// Keep `axis_values` and the project preview location aligned with the active HOI interval.
    pub(crate) fn sync_axes_from_interpolation(&mut self) {
        let Ok(intervals) = self.interpolation_intervals() else {
            return;
        };
        let index = self.interpolation_interval_index(&intervals);
        let Some(interval) = intervals.get(index) else {
            return;
        };
        let Ok(location) = self
            .font
            .project
            .hoi_location(interval, self.interpolation.progress)
        else {
            return;
        };
        for (axis, value) in self.font.axes.iter().zip(self.axis_values.iter_mut()) {
            let norm = location.get(&axis.name).copied().unwrap_or(0.0);
            *value = axis.normalized_to_user(norm);
        }
        self.font.project.set_preview_location(location);
    }

    /// Restore axis sliders to the active master when leaving HOI mode for outline editing.
    pub(crate) fn restore_axes_to_active_master(&mut self) {
        self.interpolation.playing = false;
        let values = self.font.master_axis_values(self.font.active());
        if values.len() == self.axis_values.len() {
            self.axis_values = values;
            self.apply_axis_values(true, false);
        }
    }

    /// Follow `axis_values` (from the Designspace Map or Axes sliders) while in HOI mode.
    pub(crate) fn sync_interpolation_from_axes(&mut self, changed_axis: Option<usize>) {
        self.ensure_interpolation();
        self.interpolation.playing = false;
        let Ok(intervals) = self.interpolation_intervals() else {
            return;
        };
        if intervals.is_empty() {
            return;
        }
        let Some(ds) = self.font.project.document_designspace() else {
            return;
        };
        let current_idx = self.interpolation_interval_index(&intervals);
        let current_axis = intervals[current_idx].axis;
        let preferred_tag = changed_axis
            .and_then(|i| self.font.axes.get(i))
            .map(|axis| axis.tag.as_str());

        let mut best: Option<(usize, f64, f64)> = None;
        for (idx, interval) in intervals.iter().enumerate() {
            let Some(ds_axis) = ds.axes().iter().find(|a| a.id() == interval.axis) else {
                continue;
            };
            let Some(font_ax_idx) = self
                .font
                .axes
                .iter()
                .position(|a| a.tag == ds_axis.coordinates.tag)
            else {
                continue;
            };
            let user_val = self
                .axis_values
                .get(font_ax_idx)
                .copied()
                .unwrap_or(ds_axis.coordinates.default);
            let design_val = ds_axis.coordinates.user_to_design(user_val);
            let span = interval.upper_location - interval.lower_location;
            if span.abs() < 1e-9 {
                continue;
            }
            let raw_t = (design_val - interval.lower_location) / span;
            let outside_span = if raw_t < -1e-4 {
                -raw_t
            } else if raw_t > 1.0 + 1e-4 {
                raw_t - 1.0
            } else {
                0.0
            };

            // Measure orthogonal slice distance in normalized [0, 1] units.
            let mut orth_err = 0.0;
            if let Ok(orth_coords) = self
                .font
                .project
                .hoi_interval_orthogonal_user_coords(interval)
            {
                for (orth_tag, slice_user) in orth_coords {
                    if let Some((i, orth_ax)) = self
                        .font
                        .axes
                        .iter()
                        .enumerate()
                        .find(|(_, a)| a.tag == orth_tag)
                    {
                        let cur = self.axis_values.get(i).copied().unwrap_or(orth_ax.default);
                        let range = (orth_ax.max - orth_ax.min).abs().max(1.0);
                        orth_err += (cur - slice_user).abs() / range;
                    }
                }
            }

            let axis_penalty = match preferred_tag {
                Some(tag) if tag == ds_axis.coordinates.tag => 0.0,
                Some(_) => 0.35,
                None if interval.axis == current_axis => 0.0,
                None => 0.05,
            };
            let score = orth_err * 4.0 + outside_span * 2.0 + axis_penalty;
            if best.is_none_or(|(_, best_score, _)| score < best_score) {
                best = Some((idx, score, raw_t.clamp(0.0, 1.0)));
            }
        }

        if let Some((picked, _, progress)) = best {
            if picked != self.interpolation.interval {
                self.interpolation.draft = None;
                self.interpolation.interval = picked;
                self.interpolation.selected.clear();
            }
            self.interpolation.progress = progress;
        }
    }

    /// Click a master node on the Designspace Map while in HOI mode without exiting HOI.
    pub(crate) fn select_interpolation_master(&mut self, master_index: usize) {
        self.ensure_interpolation();
        self.interpolation.playing = false;
        let Some(source_id) = self.font.project.source_id(master_index) else {
            return;
        };
        if let Ok(intervals) = self.interpolation_intervals() {
            let current_axis = intervals
                .get(self.interpolation_interval_index(&intervals))
                .map(|span| span.axis);
            let picked = intervals
                .iter()
                .enumerate()
                .find(|(_, span)| Some(span.axis) == current_axis && span.lower.source == source_id)
                .map(|(i, _)| (i, 0.0))
                .or_else(|| {
                    intervals
                        .iter()
                        .enumerate()
                        .find(|(_, span)| {
                            Some(span.axis) == current_axis && span.upper.source == source_id
                        })
                        .map(|(i, _)| (i, 1.0))
                })
                .or_else(|| {
                    intervals
                        .iter()
                        .enumerate()
                        .find(|(_, span)| span.lower.source == source_id)
                        .map(|(i, _)| (i, 0.0))
                })
                .or_else(|| {
                    intervals
                        .iter()
                        .enumerate()
                        .find(|(_, span)| span.upper.source == source_id)
                        .map(|(i, _)| (i, 1.0))
                });
            if let Some((idx, progress)) = picked {
                if idx != self.interpolation.interval {
                    self.interpolation.draft = None;
                    self.interpolation.interval = idx;
                    self.interpolation.selected.clear();
                }
                self.interpolation.progress = progress;
                self.sync_axes_from_interpolation();
                return;
            }
        }
        let values = self.font.master_axis_values(master_index);
        if values.len() == self.axis_values.len() {
            self.axis_values = values;
            self.sync_interpolation_from_axes(None);
            self.apply_axis_values(true, false);
        }
    }

    /// Normalized `[0, 1]` endpoints of the active HOI interval for highlighting in the Designspace Map.
    pub(crate) fn interpolation_active_map_edge(
        &self,
        x_idx: usize,
        y_idx: Option<usize>,
    ) -> Option<((f64, f64), (f64, f64))> {
        let intervals = self.interpolation_intervals().ok()?;
        let interval = intervals.get(self.interpolation_interval_index(&intervals))?;
        let loc_for = |progress: f64| -> Option<(f64, f64)> {
            let loc = self.font.project.hoi_location(interval, progress).ok()?;
            let x_ax = self.font.axes.get(x_idx)?;
            let x_user = x_ax.normalized_to_user(loc.get(&x_ax.name).copied().unwrap_or(0.0));
            let x_span = x_ax.max - x_ax.min;
            let nx = if x_span.abs() <= f64::EPSILON {
                0.5
            } else {
                ((x_user - x_ax.min) / x_span).clamp(0.0, 1.0)
            };
            let ny = match y_idx.and_then(|yi| self.font.axes.get(yi)) {
                Some(y_ax) => {
                    let y_user =
                        y_ax.normalized_to_user(loc.get(&y_ax.name).copied().unwrap_or(0.0));
                    let y_span = y_ax.max - y_ax.min;
                    if y_span.abs() <= f64::EPSILON {
                        0.5
                    } else {
                        ((y_user - y_ax.min) / y_span).clamp(0.0, 1.0)
                    }
                }
                None => 0.5,
            };
            Some((nx, ny))
        };
        Some((loc_for(0.0)?, loc_for(1.0)?))
    }

    pub(crate) fn cancel_interpolation_draft(&mut self) -> bool {
        self.interpolation.draft.take().is_some()
    }

    pub(crate) fn interpolation_intervals(&self) -> Result<Vec<HoiInterval>, String> {
        self.font.project.hoi_intervals(&self.session.glyph_name)
    }

    pub(crate) fn interpolation_interval_index(&self, intervals: &[HoiInterval]) -> usize {
        if self.interpolation.glyph == self.session.glyph_name {
            self.interpolation
                .interval
                .min(intervals.len().saturating_sub(1))
        } else {
            self.preferred_interpolation_interval(intervals)
        }
    }

    pub(crate) fn interpolation_canvas(&self) -> Result<Arc<InterpolationCanvas>, String> {
        let project = &self.font.project;
        let glyph = &self.session.glyph_name;
        let intervals = self.interpolation_intervals()?;
        let index = self.interpolation_interval_index(&intervals);
        let interval = intervals
            .get(index)
            .ok_or("This glyph needs two contributing sources")?
            .clone();
        let mut records = project.hoi_trajectories()?;
        if let Some(draft) = self
            .interpolation
            .draft
            .as_ref()
            .filter(|draft| &draft.glyph == glyph)
        {
            if draft.revision != project.document_revision() || draft.interval != index {
                return Err(
                    "The sources changed during this gesture; press Escape and try again".into(),
                );
            }
            records.clone_from(&draft.records);
        }
        let mut connections = Vec::new();
        for mut record in project.hoi_connections(glyph, &interval)? {
            if let Some(draft) = records
                .iter()
                .find(|candidate| candidate.same_scope(&record))
            {
                record.clone_from(draft);
            }
            connections.push(Connection {
                points: project.hoi_trajectory_geometry(&record)?,
                record,
            });
        }
        let location = project.hoi_location(&interval, self.interpolation.progress)?;
        let preview = Arc::new(project.preview_hoi_trajectories(glyph, &location, &records)?);
        let linear_ghost = self
            .interpolation
            .show_linear_ghost
            .then(|| {
                project
                    .preview_hoi_trajectories(glyph, &location, &[])
                    .ok()
                    .map(Arc::new)
            })
            .flatten();
        let step_outlines = if self.interpolation.show_steps {
            [0.25, 0.5, 0.75]
                .into_iter()
                .filter_map(|t| {
                    let loc = project.hoi_location(&interval, t).ok()?;
                    project
                        .preview_hoi_trajectories(glyph, &loc, &records)
                        .ok()
                        .map(Arc::new)
                })
                .collect()
        } else {
            Vec::new()
        };
        let ds_axis = project
            .document_designspace()
            .and_then(|ds| ds.axes().iter().find(|a| a.id() == interval.axis));
        let progression = [0.0, 0.25, 0.5, 0.75, 1.0]
            .into_iter()
            .filter_map(|t| {
                let loc = project.hoi_location(&interval, t).ok()?;
                let outline = project
                    .preview_hoi_trajectories(glyph, &loc, &records)
                    .ok()
                    .map(Arc::new)?;
                let design = interval.lower_location
                    + t * (interval.upper_location - interval.lower_location);
                let user_value =
                    ds_axis.map_or(design, |axis| axis.coordinates.design_to_user(design));
                Some(ProgressionStep {
                    progress: t,
                    user_value,
                    outline,
                })
            })
            .collect();
        let endpoint = |layer| {
            project
                .document_layer_path(&GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer,
                })
                .map(Arc::new)
                .map_err(|error| error.to_string())
        };
        let mut compiled = None;
        let comparison_status = if !self.interpolation.compare {
            "Export comparison off".into()
        } else if self.interpolation.draft.is_some() {
            "Release the pointer to compare the export".into()
        } else {
            match project.request_preview() {
                Ok(Some(_)) if project.preview_pending() => "Compiling export preview…".into(),
                Ok(Some(font)) => {
                    let coordinates = project
                        .document_designspace()
                        .expect("HOI has a Designspace")
                        .axes()
                        .iter()
                        .map(|axis| location.get(&axis.coordinates.name).copied().unwrap_or(0.0))
                        .collect::<Vec<_>>();
                    match font.outlines(&coordinates) {
                        Ok(outlines) => {
                            compiled = outlines
                                .into_iter()
                                .find(|(name, _)| name == glyph)
                                .map(|(_, path)| path);
                            if compiled.is_some() {
                                "Export overlay ready".into()
                            } else {
                                "Glyph is absent from exported font".into()
                            }
                        }
                        Err(error) => format!("Export preview: {error}"),
                    }
                }
                Ok(None) => "Compiling export preview…".into(),
                Err(error) => format!("Export preview: {error}"),
            }
        };
        Ok(Arc::new(InterpolationCanvas {
            glyph: glyph.clone(),
            revision: project.document_revision(),
            endpoints: [
                endpoint(interval.lower.clone())?,
                endpoint(interval.upper.clone())?,
            ],
            interval,
            progress: self.interpolation.progress,
            selected: if self.interpolation.glyph == *glyph {
                self.interpolation
                    .selected
                    .iter()
                    .copied()
                    .filter(|index| *index < connections.len())
                    .collect()
            } else {
                BTreeSet::new()
            },
            connections,
            preview,
            linear_ghost,
            step_outlines,
            progression,
            compiled,
            comparison_status,
            preview_only: self.interpolation.preview_only,
            show_all_paths: self.interpolation.show_all_paths,
            playing: self.interpolation.playing,
        }))
    }

    pub(crate) fn set_interpolation_interval(&mut self, index: usize) {
        self.ensure_interpolation();
        self.interpolation.draft = None;
        self.interpolation.interval = index;
        self.interpolation.selected.clear();
        self.note.clear();
        self.sync_axes_from_interpolation();
    }

    pub(crate) fn set_interpolation_preview(&mut self, index: usize) {
        self.ensure_interpolation();
        self.interpolation.draft = None;
        self.interpolation.preview_only = index == 1;
    }

    pub(crate) fn scrub_interpolation(&mut self, value: f64) {
        self.ensure_interpolation();
        self.interpolation.playing = false;
        self.interpolation.progress = (value / 100.0).clamp(0.0, 1.0);
        self.sync_axes_from_interpolation();
    }

    /// Toggle smooth looping ping-pong playback along the active HOI interval.
    pub(crate) fn toggle_interpolation_playback(&mut self) {
        self.ensure_interpolation();
        self.interpolation.playing = !self.interpolation.playing;
        if self.interpolation.playing {
            if self.interpolation.progress >= 1.0 - f64::EPSILON {
                self.interpolation.playback_direction = -1.0;
            } else if self.interpolation.progress <= f64::EPSILON {
                self.interpolation.playback_direction = 1.0;
            }
        }
    }

    fn install_interpolation(&mut self, records: &[HoiTrajectory]) -> Result<(), String> {
        if self.font.project.set_hoi_trajectories(records)? {
            self.modified = true;
            self.note = "Interpolation updated".into();
        }
        Ok(())
    }

    /// Total persisted HOI trajectories across the open project.
    pub(crate) fn font_hoi_trajectory_count(&self) -> usize {
        self.font
            .project
            .hoi_trajectories()
            .map_or(0, |records| records.len())
    }

    /// Apply a geometric shape preset to selected trajectories, or all trajectories in the active interval.
    pub(crate) fn apply_hoi_curve_preset(&mut self, preset: HoiCurvePreset) {
        self.ensure_interpolation();
        if self.interpolation.preview_only {
            return;
        }
        self.interpolation.draft = None;
        let result = (|| -> Result<usize, String> {
            let canvas = self.interpolation_canvas()?;
            let targets: Vec<usize> = if self.interpolation.selected.is_empty() {
                (0..canvas.connections.len()).collect()
            } else {
                self.interpolation.selected.iter().copied().collect()
            };
            let mut records = self.font.project.hoi_trajectories()?;
            let mut applied = 0_usize;
            for index in targets {
                let Some(connection) = canvas.connections.get(index) else {
                    continue;
                };
                let [p0, _, _, p1] = connection.points;
                let p0 = [p0.x, p0.y];
                let p1 = [p1.x, p1.y];
                let controls = apply_hoi_curve_preset(p0, p1, connection.record.controls, preset);
                let linear = apply_hoi_curve_preset(p0, p1, controls, HoiCurvePreset::Linear);
                let mut record = connection.record.clone();
                record.controls = controls;
                record.validate()?;
                let is_default = record.easing == HoiEasing::Linear
                    && controls_approx_eq(record.controls, linear);
                if is_default {
                    records.retain(|old| !old.same_scope(&record));
                } else if let Some(existing) =
                    records.iter_mut().find(|old| old.same_scope(&record))
                {
                    *existing = record;
                } else {
                    records.push(record);
                }
                applied += 1;
            }
            self.install_interpolation(&records)?;
            Ok(applied)
        })();
        match result {
            Ok(applied) if applied > 0 => {
                let noun = if applied == 1 {
                    "trajectory"
                } else {
                    "trajectories"
                };
                self.note = format!("Applied {} to {applied} {noun}", preset.label());
            }
            Ok(_) => {}
            Err(error) => self.note = error,
        }
    }

    pub(crate) fn ease_interpolation(&mut self, easing: HoiEasing) {
        self.ensure_interpolation();
        if self.interpolation.preview_only {
            return;
        }
        self.interpolation.draft = None;
        let result = (|| {
            let canvas = self.interpolation_canvas()?;
            let mut records = self.font.project.hoi_trajectories()?;
            for index in &self.interpolation.selected {
                let Some(connection) = canvas.connections.get(*index) else {
                    continue;
                };
                if connection.record.easing == easing {
                    continue;
                }
                let mut record = connection.record.clone();
                record.easing = easing;
                records.retain(|old| !old.same_scope(&record));
                records.push(record);
            }
            self.install_interpolation(&records)
        })();
        if let Err(error) = result {
            self.note = error;
        }
    }

    pub(crate) fn interpolation_event(&mut self, event: InterpolationEvent) {
        self.ensure_interpolation();
        if self.interpolation.preview_only
            && !matches!(
                event,
                InterpolationEvent::Cancel | InterpolationEvent::AdvancePlayback(_)
            )
        {
            return;
        }
        let result = self.apply_interpolation_event(event);
        if let Err(error) = result {
            self.interpolation.draft = None;
            self.note = error;
        }
    }

    fn apply_interpolation_event(&mut self, event: InterpolationEvent) -> Result<(), String> {
        match event {
            InterpolationEvent::Select(selected) => {
                self.interpolation.selected = selected.into_iter().collect();
            }
            InterpolationEvent::SelectAll => {
                self.interpolation.selected =
                    (0..self.interpolation_canvas()?.connections.len()).collect();
            }
            InterpolationEvent::SelectCurved => {
                let canvas = self.interpolation_canvas()?;
                self.interpolation.selected = canvas
                    .connections
                    .iter()
                    .enumerate()
                    .filter(|(_, connection)| connection.is_curved())
                    .map(|(index, _)| index)
                    .collect();
            }
            InterpolationEvent::ResetIndex(index) => {
                self.interpolation.draft = None;
                let canvas = self.interpolation_canvas()?;
                if let Some(connection) = canvas.connections.get(index) {
                    let mut records = self.font.project.hoi_trajectories()?;
                    records.retain(|record| !record.same_scope(&connection.record));
                    self.install_interpolation(&records)?;
                }
            }
            InterpolationEvent::Begin(selected) => {
                self.interpolation.playing = false;
                self.interpolation.selected = selected.into_iter().collect();
                self.interpolation.draft = Some(Draft {
                    revision: self.font.project.document_revision(),
                    glyph: self.session.glyph_name.clone(),
                    interval: self.interpolation.interval,
                    records: self.font.project.hoi_trajectories()?,
                });
            }
            InterpolationEvent::Controls(updates) => {
                let canvas = self.interpolation_canvas()?;
                let draft = self
                    .interpolation
                    .draft
                    .as_mut()
                    .ok_or("Interpolation gesture is no longer active")?;
                for (index, controls) in updates {
                    if !self.interpolation.selected.contains(&index) {
                        return Err("Unselected trajectory in gesture".into());
                    }
                    let mut record = canvas
                        .connections
                        .get(index)
                        .ok_or("Trajectory is missing")?
                        .record
                        .clone();
                    if record.controls == controls {
                        continue;
                    }
                    record.controls = controls;
                    record.validate()?;
                    draft.records.retain(|old| !old.same_scope(&record));
                    draft.records.push(record);
                }
            }
            InterpolationEvent::Finish => {
                if let Some(draft) = self.interpolation.draft.take() {
                    if draft.revision != self.font.project.document_revision()
                        || draft.glyph != self.session.glyph_name
                        || draft.interval != self.interpolation.interval
                    {
                        return Err(
                            "Interpolation changed during this gesture; the draft was discarded"
                                .into(),
                        );
                    }
                    let interval = &self.interpolation_canvas()?.interval;
                    let originals = self.font.project.hoi_connections(&draft.glyph, interval)?;
                    let committed = self.font.project.hoi_trajectories()?;
                    let mut records = draft.records;
                    records.retain(|record| {
                        committed.iter().any(|old| old.same_scope(record))
                            || !originals.iter().any(|original| original == record)
                    });
                    // Keep record order stable when the final geometry is unchanged.
                    if records.len() != committed.len()
                        || records.iter().any(|record| !committed.contains(record))
                    {
                        self.install_interpolation(&records)?;
                    }
                }
            }
            InterpolationEvent::Cancel => {
                self.interpolation.draft = None;
                self.interpolation.playing = false;
                self.note.clear();
            }
            InterpolationEvent::AdvancePlayback(dt_secs) => {
                if !self.interpolation.playing
                    || self.interpolation.draft.is_some()
                    || !dt_secs.is_finite()
                    || dt_secs <= 0.0
                {
                    return Ok(());
                }
                // Traverse one full interval in 1.4 seconds (2.8 seconds per ping-pong loop).
                const HALF_CYCLE_SECS: f64 = 1.4;
                let mut next = self.interpolation.progress
                    + self.interpolation.playback_direction * (dt_secs / HALF_CYCLE_SECS);
                if next >= 1.0 {
                    next = (2.0 - next).clamp(0.0, 1.0);
                    self.interpolation.playback_direction = -1.0;
                } else if next <= 0.0 {
                    next = (-next).clamp(0.0, 1.0);
                    self.interpolation.playback_direction = 1.0;
                }
                self.interpolation.progress = next;
                self.sync_axes_from_interpolation();
            }
            InterpolationEvent::Reset => {
                self.interpolation.draft = None;
                let canvas = self.interpolation_canvas()?;
                let mut records = self.font.project.hoi_trajectories()?;
                records.retain(|record| {
                    !self.interpolation.selected.iter().any(|index| {
                        canvas
                            .connections
                            .get(*index)
                            .is_some_and(|connection| record.same_scope(&connection.record))
                    })
                });
                self.install_interpolation(&records)?;
            }
            InterpolationEvent::Nudge { delta, control } => {
                let canvas = self.interpolation_canvas()?;
                let updates = self
                    .interpolation
                    .selected
                    .iter()
                    .filter_map(|&index| {
                        let mut controls = canvas.connections.get(index)?.record.controls;
                        for (i, point) in controls.iter_mut().enumerate() {
                            if control.is_none_or(|control| control == i) {
                                point[0] += delta.x;
                                point[1] += delta.y;
                            }
                        }
                        Some((index, controls))
                    })
                    .collect();
                self.apply_interpolation_event(InterpolationEvent::Begin(
                    self.interpolation.selected.iter().copied().collect(),
                ))?;
                self.apply_interpolation_event(InterpolationEvent::Controls(updates))?;
                self.apply_interpolation_event(InterpolationEvent::Finish)?;
            }
        }
        Ok(())
    }

    pub(crate) fn interpolation_is_active(&self) -> bool {
        self.persistent_tool() == Tool::Interpolation
    }
}

fn interval_has_curved_trajectory(
    project: &runebender::font::project::Project,
    glyph: &str,
    interval: &HoiInterval,
    records: &[HoiTrajectory],
) -> bool {
    let Some(ds) = project.document_designspace() else {
        return false;
    };
    let Some(axis) = ds.axes().iter().find(|axis| axis.id() == interval.axis) else {
        return false;
    };
    let (Some(lower_src), Some(upper_src)) = (
        ds.sources()
            .iter()
            .find(|src| src.id() == interval.lower.source),
        ds.sources()
            .iter()
            .find(|src| src.id() == interval.upper.source),
    ) else {
        return false;
    };
    records.iter().any(|rec| {
        if rec.glyph != glyph
            || rec.axis.tag != axis.coordinates.tag
            || rec.lower.source != lower_src.filename
            || rec.lower.layer != interval.lower.name
            || rec.upper.source != upper_src.filename
            || rec.upper.layer != interval.upper.name
        {
            return false;
        }
        project
            .hoi_trajectory_geometry(rec)
            .ok()
            .is_some_and(|points| {
                Connection {
                    record: rec.clone(),
                    points,
                }
                .is_curved()
            })
    })
}

fn controls_approx_eq(a: [[f64; 2]; 2], b: [[f64; 2]; 2]) -> bool {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .all(|(left, right)| (left - right).abs() <= 1e-6)
}

/// Outline-changing commands are unavailable while the endpoint drawings are locked.
pub(crate) fn command_allowed(action: crate::application::command::AppAction) -> bool {
    use crate::application::command::AppAction as A;
    #[cfg(target_arch = "wasm32")]
    if matches!(action, A::DownloadSources | A::ExportWoff2) {
        return true;
    }
    matches!(
        action,
        A::Quit
            | A::OpenFont
            | A::OpenFontFolder
            | A::NewFont
            | A::Standard(_)
            | A::SaveAs
            | A::RevertToSaved
            | A::ExportFont
            | A::Save
            | A::Undo
            | A::Redo
            | A::Overview
            | A::Tool(_)
            | A::BeginSpacePan
            | A::EndSpacePan
            | A::Copy
            | A::CopySelectedGlyphs
            | A::SelectAll
            | A::DeselectAll
            | A::InvertSelection
            | A::CycleTheme
            | A::Theme(_)
            | A::ToggleTranslucency
            | A::CommandPalette
            | A::ZoomToFit
            | A::ShowAllMasters
            | A::NextMaster
            | A::PreviousMaster
            | A::SelectMaster(_)
            | A::NextSampleString
            | A::PreviousSampleString
            | A::JoiningContexts
            | A::NextDraft
            | A::PreviousDraft
            | A::GradeRed
            | A::GradeOrange
            | A::GradeYellow
            | A::GradeGreen
            | A::AcceptReviewProposal
            | A::RejectReviewProposal
            | A::NextReviewProposal
            | A::GridDots
            | A::GridLines
            | A::MeasureColorize
            | A::MeasureHandles
            | A::MeasureSegments
            | A::MeasureSizes
            | A::MeasureSpans
            | A::MeasureSideBearings
            | A::MeasurePopcount
            | A::MeasureAllOn
            | A::MeasureAllOff
            | A::GraphTab
            | A::GraphNew
            | A::GraphOpen
            | A::GraphSave
            | A::CheckJoining
            | A::ExportGlyphSvg
            | A::SortByName
            | A::SortByUnicode
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::command::AppAction;

    fn shapes() -> Workspace {
        let mut app = Workspace::open(std::path::Path::new(
            "assets/font-sources/variable-fonts/HOIShapes/HOIShapes.designspace",
        ))
        .unwrap();
        app.open_glyph(app.font.index_of("box").unwrap());
        app.select_tool(Tool::Interpolation);
        app.set_interpolation_interval(0);
        app
    }

    fn bend(app: &mut Workspace, indices: &[usize], amount: f64) {
        app.interpolation_event(InterpolationEvent::Begin(indices.to_vec()));
        let canvas = app.interpolation_canvas().unwrap();
        let updates = indices
            .iter()
            .map(|&i| {
                let mut controls = canvas.connections[i].record.controls;
                controls[0][1] += amount;
                controls[1][1] += amount;
                (i, controls)
            })
            .collect();
        app.interpolation_event(InterpolationEvent::Controls(updates));
    }

    #[test]
    fn hoi_drafts_cancel_and_commit_once_without_touching_endpoints() {
        let mut app = shapes();
        let original = app.interpolation_canvas().unwrap();
        let revision = app.font.project.document_revision();
        bend(&mut app, &[0, 1], 50.0);
        assert_ne!(
            app.interpolation_canvas().unwrap().preview,
            original.preview
        );
        assert_eq!(app.font.project.document_revision(), revision);
        assert!(!app.modified);
        assert!(app.history_step_count(false) == 0);
        app.interpolation_event(InterpolationEvent::Cancel);
        assert_eq!(
            app.interpolation_canvas().unwrap().preview,
            original.preview
        );
        bend(&mut app, &[0, 1], 60.0);
        let draft = app.interpolation_canvas().unwrap();
        app.interpolation_event(InterpolationEvent::Finish);
        assert_eq!(app.interpolation_canvas().unwrap().preview, draft.preview);
        assert_eq!(app.history_step_count(false), 1);
        assert_eq!(app.font.project.hoi_trajectories().unwrap().len(), 2);
        assert_eq!(
            app.interpolation_canvas().unwrap().endpoints,
            original.endpoints
        );
        app.undo_open_glyph(false);
        assert!(app.font.project.hoi_trajectories().unwrap().is_empty());
        app.undo_open_glyph(true);
        assert_eq!(app.interpolation_canvas().unwrap().preview, draft.preview);
        assert_eq!(
            app.interpolation_canvas().unwrap().endpoints,
            original.endpoints
        );
    }

    #[test]
    fn hoi_easing_reset_and_commands_stay_in_the_selected_scope() {
        let mut app = shapes();
        let original = app.interpolation_canvas().unwrap().endpoints.clone();
        app.interpolation_event(InterpolationEvent::Select(vec![0]));
        app.ease_interpolation(HoiEasing::EaseIn);
        let first = app.font.project.hoi_trajectories().unwrap()[0].clone();
        app.set_interpolation_interval(1);
        app.interpolation_event(InterpolationEvent::Select(vec![1]));
        app.ease_interpolation(HoiEasing::EaseOut);
        assert_eq!(app.font.project.hoi_trajectories().unwrap().len(), 2);
        app.interpolation_event(InterpolationEvent::Reset);
        assert_eq!(app.font.project.hoi_trajectories().unwrap(), [first]);
        app.set_interpolation_interval(0);
        app.dispatch(AppAction::SelectAll);
        assert_eq!(app.interpolation.selected.len(), 4);
        for action in [
            AppAction::FlipHorizontal,
            AppAction::RemoveOverlap,
            AppAction::Paste,
        ] {
            app.dispatch(action);
        }
        assert_eq!(app.interpolation_canvas().unwrap().endpoints, original);
        app.dispatch(AppAction::DeselectAll);
        assert!(app.interpolation.selected.is_empty());
        app.scrub_interpolation(0.0);
        assert_eq!(app.interpolation_canvas().unwrap().preview, original[0]);
        app.scrub_interpolation(100.0);
        assert_eq!(app.interpolation_canvas().unwrap().preview, original[1]);
    }

    #[test]
    fn hoi_preview_is_read_only_and_keeps_a_fixed_frame_while_scrubbing() {
        let mut app = Workspace::open(std::path::Path::new(
            "assets/font-sources/variable-fonts/HOIShapesLetters/HOIShapesLetters.designspace",
        ))
        .unwrap();
        app.open_glyph(app.font.index_of("a").unwrap());
        app.select_tool(Tool::Interpolation);
        app.set_interpolation_interval(1);
        let endpoints = app.interpolation_canvas().unwrap().endpoints.clone();
        bend(&mut app, &[0], 30.0);
        app.interpolation_event(InterpolationEvent::Finish);
        let records = app.font.project.hoi_trajectories().unwrap();
        let revision = app.font.project.document_revision();
        let history = app.history_step_count(false);
        let selected = app.interpolation.selected.clone();
        bend(&mut app, &[0], 80.0);
        app.set_interpolation_preview(1);
        assert!(
            app.interpolation.draft.is_none(),
            "mode switch cancels unfinished edits"
        );
        let bounds = app.interpolation_canvas().unwrap().reference_bounds();
        for progress in [0.0, 25.0, 50.0, 75.0, 100.0] {
            app.scrub_interpolation(progress);
            let canvas = app.interpolation_canvas().unwrap();
            assert!(canvas.preview_only);
            assert_eq!(canvas.reference_bounds(), bounds);
            assert_eq!(canvas.endpoints, endpoints);
        }
        assert_eq!(app.interpolation_canvas().unwrap().preview, endpoints[1]);
        app.ease_interpolation(HoiEasing::EaseOut);
        app.interpolation_event(InterpolationEvent::Reset);
        app.interpolation_event(InterpolationEvent::Nudge {
            delta: Vec2::new(100.0, 0.0),
            control: None,
        });
        app.interpolation_event(InterpolationEvent::Begin(vec![1]));
        assert_eq!(app.font.project.hoi_trajectories().unwrap(), records);
        assert_eq!(app.font.project.document_revision(), revision);
        assert_eq!(app.history_step_count(false), history);
        assert_eq!(app.interpolation.selected, selected);
        app.set_interpolation_preview(0);
        assert!(!app.interpolation_canvas().unwrap().preview_only);
        assert_eq!(app.interpolation.selected, selected);
    }

    #[test]
    fn hoi_no_op_and_abandoned_gestures_make_no_history() {
        let mut app = shapes();
        let original = app.interpolation_canvas().unwrap();
        bend(&mut app, &[0], 50.0);
        app.interpolation_event(InterpolationEvent::Controls(vec![(
            0,
            original.connections[0].record.controls,
        )]));
        app.interpolation_event(InterpolationEvent::Finish);
        assert!(app.history_step_count(false) == 0);
        assert!(app.font.project.hoi_trajectories().unwrap().is_empty());
        bend(&mut app, &[0], 50.0);
        app.set_interpolation_interval(1);
        app.interpolation_event(InterpolationEvent::Finish);
        assert!(app.history_step_count(false) == 0);
        bend(&mut app, &[0], 50.0);
        app.select_tool(Tool::Select);
        app.interpolation_event(InterpolationEvent::Finish);
        assert!(app.history_step_count(false) == 0);
    }

    #[test]
    fn hoi_authored_curves_save_and_reopen_in_a_disposable_copy() {
        let mut app = shapes();
        bend(&mut app, &[0, 2], 90.0);
        app.interpolation_event(InterpolationEvent::Finish);
        app.ease_interpolation(HoiEasing::EaseInOut);
        let expected = app.font.project.hoi_trajectories().unwrap();
        let preview = app.interpolation_canvas().unwrap().preview.clone();
        let dir = std::env::temp_dir().join(format!(
            "runebender-hoi-ui-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        assert!(app.save_as_to(&dir), "{}", app.note);
        let mut reopened = Workspace::open(&dir.join("HOIShapes.designspace")).unwrap();
        reopened.open_glyph(reopened.font.index_of("box").unwrap());
        reopened.select_tool(Tool::Interpolation);
        reopened.set_interpolation_interval(0);
        assert_eq!(reopened.font.project.hoi_trajectories().unwrap(), expected);
        assert_eq!(reopened.interpolation_canvas().unwrap().preview, preview);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hoi_curve_presets_apply_and_undo_redo_cleanly() {
        let mut app = shapes();
        let original = app.interpolation_canvas().unwrap();
        assert_eq!(
            app.font_hoi_trajectory_count(),
            0,
            "fresh fixture has no HOI trajectories"
        );

        app.apply_hoi_curve_preset(HoiCurvePreset::ArcCw);
        let curved = app.interpolation_canvas().unwrap();
        assert_eq!(
            app.font_hoi_trajectory_count(),
            4,
            "empty selection applies ArcCw to all four connections"
        );
        assert!(
            curved.connections.iter().all(Connection::is_curved),
            "every connection is curved after ArcCw"
        );
        assert_ne!(
            curved.preview, original.preview,
            "ArcCw changes the interpolated outline"
        );
        assert_eq!(
            app.history_step_count(false),
            1,
            "ArcCw commits as one atomic undo step"
        );
        assert_eq!(
            app.note, "Applied Arc CW to 4 trajectories",
            "ArcCw sets an informative status note"
        );

        app.undo_open_glyph(false);
        assert_eq!(
            app.font_hoi_trajectory_count(),
            0,
            "Undo removes all trajectories applied by ArcCw"
        );
        assert_eq!(
            app.interpolation_canvas().unwrap().preview,
            original.preview,
            "Undo restores the straight linear preview"
        );

        app.undo_open_glyph(true);
        assert_eq!(
            app.font_hoi_trajectory_count(),
            4,
            "Redo restores the ArcCw trajectories"
        );
        assert_eq!(
            app.interpolation_canvas().unwrap().preview,
            curved.preview,
            "Redo restores the ArcCw preview"
        );

        app.interpolation_event(InterpolationEvent::Select(vec![0]));
        app.apply_hoi_curve_preset(HoiCurvePreset::Linear);
        assert_eq!(
            app.font_hoi_trajectory_count(),
            3,
            "Linear removes the selected default-easing record"
        );
        assert!(
            !app.interpolation_canvas().unwrap().connections[0].is_curved(),
            "selected connection is reset to linear"
        );
        assert_eq!(
            app.note, "Applied Linear to 1 trajectory",
            "singular note reports one trajectory"
        );

        // Drag only the first control handle to create an asymmetric curve, then symmetrize it.
        let canvas = app.interpolation_canvas().unwrap();
        let mut asymmetric = canvas.connections[0].record.controls;
        asymmetric[0][0] -= 25.0;
        asymmetric[0][1] += 70.0;
        app.interpolation_event(InterpolationEvent::Begin(vec![0]));
        app.interpolation_event(InterpolationEvent::Controls(vec![(0, asymmetric)]));
        app.interpolation_event(InterpolationEvent::Finish);
        let before_sym = app.interpolation_canvas().unwrap();
        let [p0, _, _, p1] = before_sym.connections[0].points;
        let expected_sym = apply_hoi_curve_preset(
            [p0.x, p0.y],
            [p1.x, p1.y],
            asymmetric,
            HoiCurvePreset::Symmetrize,
        );

        app.apply_hoi_curve_preset(HoiCurvePreset::Symmetrize);
        let after_sym = app.interpolation_canvas().unwrap();
        assert_eq!(
            after_sym.connections[0].record.controls, expected_sym,
            "Symmetrize mirrors c1 across the chord midpoint"
        );
        assert_eq!(
            app.note, "Applied Symmetrize to 1 trajectory",
            "Symmetrize sets the status note"
        );

        app.undo_open_glyph(false);
        assert_eq!(
            app.interpolation_canvas().unwrap().connections[0]
                .record
                .controls,
            asymmetric,
            "Undo restores asymmetric handles before Symmetrize"
        );
        app.undo_open_glyph(true);
        assert_eq!(
            app.interpolation_canvas().unwrap().connections[0]
                .record
                .controls,
            expected_sym,
            "Redo restores symmetrized handles"
        );

        // Preview-only mode ignores preset triggers.
        let frozen = app.font.project.hoi_trajectories().unwrap();
        app.set_interpolation_preview(1);
        app.apply_hoi_curve_preset(HoiCurvePreset::SCurve);
        assert_eq!(
            app.font.project.hoi_trajectories().unwrap(),
            frozen,
            "preview-only mode does not mutate trajectories"
        );
    }

    #[test]
    fn begin_interpolation_prefers_first_curved_interval_for_active_glyph() {
        let dir = std::env::temp_dir().join(format!(
            "runebender-hoi-pick-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir(&dir).expect("create tempdir");
        let path = dir.join("PickCurved.lilufo.json");
        std::fs::write(
            &path,
            r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Pick Curved Demo",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [
      {"tag": "wght", "name": "Weight", "min": 100, "default": 400, "max": 900},
      {"tag": "ROT1", "name": "Rotation", "min": 0, "default": 0, "max": 90}
    ],
    "bookmarks": {
      "thin": {"at": {"wght": 100, "ROT1": 0}, "coverage": "full"},
      "regular": {"at": {"wght": 400, "ROT1": 0}, "coverage": "full"},
      "black": {"at": {"wght": 900, "ROT1": 0}, "coverage": "full"},
      "rotated": {"at": {"wght": 400, "ROT1": 90}, "coverage": "sparse"}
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
    "plus": {
      "unicodes": ["U+002B"],
      "origin": {
        "at": "@regular",
        "width": 640,
        "contours": [{
          "id": "bar",
          "segments": [
            ["M", "bl", [280, 80]],
            ["L", "br", [360, 80]],
            ["L", "tr", [360, 560]],
            ["L", "tl", [280, 560]],
            ["Z"]
          ]
        }]
      },
      "samples": [
        {
          "id": "thin",
          "at": "@thin",
          "width": 640,
          "contours": {"bar": {"bl": [[290, 80]], "br": [[350, 80]], "tr": [[350, 560]], "tl": [[290, 560]]}}
        },
        {
          "id": "black",
          "at": "@black",
          "width": 640,
          "contours": {"bar": {"bl": [[260, 80]], "br": [[380, 80]], "tr": [[380, 560]], "tl": [[260, 560]]}}
        },
        {
          "id": "rotated",
          "at": "@rotated",
          "width": 640,
          "contours": {"bar": {"bl": [[560, 280]], "br": [[560, 360]], "tr": [[80, 360]], "tl": [[80, 280]]}}
        }
      ],
      "trajectories": [{
        "id": "bar_arc",
        "axis": "ROT1",
        "span": ["@regular", "@rotated"],
        "targets": ["bar.*"],
        "frame": "world",
        "handle_policy": "rotate_with_tangent",
        "curve": {"kind": "circular_arc", "center": [320, 320], "direction": "ccw"},
        "timing": "linear"
      }]
    },
    "a": {
      "unicodes": ["U+0061"],
      "origin": {
        "at": "@regular",
        "width": 500,
        "contours": [{
          "id": "outer",
          "segments": [
            ["M", "bl", [100, 0]],
            ["L", "br", [300, 0]],
            ["L", "tr", [300, 500]],
            ["L", "tl", [100, 500]],
            ["Z"]
          ]
        }]
      },
      "samples": [
        {
          "id": "thin",
          "at": "@thin",
          "width": 460,
          "contours": {"outer": {"bl": [[110, 0]], "br": [[250, 0]], "tr": [[250, 500]], "tl": [[110, 500]]}}
        },
        {
          "id": "black",
          "at": "@black",
          "width": 600,
          "contours": {"outer": {"bl": [[60, 0]], "br": [[480, 0]], "tr": [[480, 500]], "tl": [[60, 500]]}}
        }
      ],
      "trajectories": [
        {
          "id": "thin_to_reg",
          "axis": "wght",
          "span": ["@thin", "@regular"],
          "frame": "chord",
          "handle_policy": "follow_node",
          "curve": {"kind": "cubic_bezier", "controls": {"outer.br": [[0.2, 20], [0.5, 20]]}},
          "timing": "linear"
        },
        {
          "id": "reg_to_black",
          "axis": "wght",
          "span": ["@regular", "@black"],
          "frame": "chord",
          "handle_policy": "follow_node",
          "curve": {"kind": "cubic_bezier", "controls": {"outer.br": [[0.2, 60], [0.5, 60]]}},
          "timing": "linear"
        }
      ]
    }
  }
}"#,
        )
        .expect("write fixture");

        let mut app = Workspace::open(&path).expect("open lilufo workspace");
        // Pressing I on `plus` should jump straight to the curved ROT1 interval.
        app.open_glyph(app.font.index_of("plus").expect("plus glyph"));
        app.select_tool(Tool::Interpolation);
        let plus_canvas = app.interpolation_canvas().expect("plus HOI canvas");
        assert_eq!(
            plus_canvas.interval.axis_name, "Rotation",
            "plus should pick its curved ROT1 interval"
        );
        assert!(
            plus_canvas.connections.iter().any(Connection::is_curved),
            "selected plus interval should have curved connections"
        );

        // Pressing I on `a` (with Regular active) should land on Regular -> Black (400..900).
        app.open_glyph(app.font.index_of("a").expect("a glyph"));
        app.select_tool(Tool::Interpolation);
        let a_canvas = app.interpolation_canvas().expect("a HOI canvas");
        assert_eq!(
            a_canvas.interval.axis_name, "Weight",
            "a should pick Weight interval"
        );
        assert!(
            (a_canvas.interval.lower_location - 400.0).abs() < 1e-3
                && (a_canvas.interval.upper_location - 900.0).abs() < 1e-3,
            "a should prefer the Regular -> Black curved interval, got {}..{}",
            a_canvas.interval.lower_location,
            a_canvas.interval.upper_location
        );

        std::fs::remove_dir_all(dir).expect("cleanup tempdir");
    }

    #[test]
    fn hoi_playback_ping_pongs_smoothly_and_pauses_on_user_interaction() {
        let mut app = shapes();
        app.interpolation.progress = 0.5;
        assert!(!app.interpolation.playing);

        app.toggle_interpolation_playback();
        assert!(app.interpolation.playing);

        // Advance forward across the 1.0 boundary and verify smooth reflection.
        app.interpolation_event(InterpolationEvent::AdvancePlayback(0.7));
        assert!(
            (app.interpolation.progress - 1.0).abs() < 1e-6,
            "0.5 + 0.7/1.4 should reach 1.0, got {}",
            app.interpolation.progress
        );
        app.interpolation_event(InterpolationEvent::AdvancePlayback(0.7));
        assert!(
            (app.interpolation.progress - 0.5).abs() < 1e-6,
            "reflecting back 0.7/1.4 should reach 0.5, got {}",
            app.interpolation.progress
        );

        // Playback continues to work in Fill (`preview_only`) mode.
        app.set_interpolation_preview(1);
        app.interpolation_event(InterpolationEvent::AdvancePlayback(0.7));
        assert!(
            app.interpolation.progress.abs() < 1e-6,
            "should continue toward 0.0 in Fill mode, got {}",
            app.interpolation.progress
        );
        app.interpolation_event(InterpolationEvent::AdvancePlayback(0.35));
        assert!(
            (app.interpolation.progress - 0.25).abs() < 1e-6,
            "should reflect back forward from 0.0, got {}",
            app.interpolation.progress
        );

        // Scrubbing pauses playback.
        app.scrub_interpolation(60.0);
        assert!(!app.interpolation.playing);
        assert!((app.interpolation.progress - 0.6).abs() < 1e-6);

        // Leaving HOI mode pauses playback.
        app.toggle_interpolation_playback();
        assert!(app.interpolation.playing);
        app.restore_axes_to_active_master();
        assert!(!app.interpolation.playing);
    }
}
