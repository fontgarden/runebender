// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The label tool: mark the samples on a neural canvas and say which ink is which letter.
//!
//! A canvas holds samples, each one connected piece of writing.
//! With no sample selected, a loop drawn around some ink makes a new sample.
//! With a sample selected, its text gives the letters, and one letter is active at a time.
//! A loop drawn around ink is a lasso: a polygon with few corners that gives the ink inside it
//! to the active letter.
//! Corners and polygons can be selected, moved and deleted, so a mistake is a small fix.
//! Escape leaves a sample.
//!
//! Older files can also hold cuts and seed regions.
//! The editor keeps them in the file unchanged, but does not show or edit them: a region
//! shows only its polygon.
//!
//! `runebender::font::model::neural_item` owns the data. This module owns the gestures.

use crate::application::controller::session::Session;
use crate::application::state::workspace::Workspace;
use kurbo::{BezPath, Line, Point, Shape as _};
use runebender::font::model::neural_item::{NeuralItem, NeuralRegion, NeuralSample};
use runebender::outline::label_pieces::{nearest_on_segment, simplify_loop};
use runebender::outline::path::Path;
use std::sync::Arc;

/// Something of the selected sample the designer picked, to move or delete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LabelSelection {
    /// Corners of lasso polygons, each a region and a corner. Corners that sit on one spot
    /// are picked together, and Shift adds to the set.
    Corners(Vec<(usize, usize)>),
    /// A whole region.
    Region(usize),
}

/// Something being dragged, shown at once and stored on release.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LabelMoving {
    /// A corner of a lasso polygon, now at this point.
    Corner {
        region: usize,
        corner: usize,
        to: Point,
    },
    /// Several corners, moved by this much.
    Corners { by: kurbo::Vec2 },
    /// A whole lasso polygon, moved by this much.
    Region { region: usize, by: kurbo::Vec2 },
}

/// What is under the pointer, in order of what a press would take first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LabelHit {
    Corner {
        region: usize,
        corner: usize,
    },
    /// A lasso polygon's edge: a click adds a corner after `after`, at `at`.
    Edge {
        region: usize,
        after: usize,
        at: Point,
    },
    /// Inside a lasso polygon: a click selects it and makes its letter active.
    Lasso {
        region: usize,
    },
    Nothing,
}

/// What the label tool is doing in one editor session.
#[derive(Clone, Default)]
pub(crate) struct LabelState {
    /// The selected sample, by its position on the canvas.
    pub sample: Option<usize>,
    /// Position of the active letter in the selected sample's list of letters.
    pub active: usize,
    /// Why the last gesture did nothing, shown in the panel.
    pub error: Option<String>,
    /// What is being dragged, if anything.
    pub moving: Option<LabelMoving>,
    /// What was last picked, for Delete.
    pub selected: Option<LabelSelection>,
    /// The letter whose chip the pointer is over, lit on the canvas.
    pub hover_letter: Option<usize>,
}

/// Corners sit on this grid, in font units, so neighbors meet exactly.
pub(crate) const LABEL_GRID: f64 = 8.0;

/// A move rounded to whole grid steps.
pub(crate) fn grid_step(by: kurbo::Vec2) -> kurbo::Vec2 {
    kurbo::Vec2::new(
        (by.x / LABEL_GRID).round() * LABEL_GRID,
        (by.y / LABEL_GRID).round() * LABEL_GRID,
    )
}

/// `p` on the label grid.
pub(crate) fn on_grid(p: Point) -> Point {
    Point::new(
        (p.x / LABEL_GRID).round() * LABEL_GRID,
        (p.y / LABEL_GRID).round() * LABEL_GRID,
    )
}

/// A freehand loop keeps a corner only when it is this far from the last one, in font units.
const LASSO_SPACING: f64 = 4.0;
/// A lasso polygon keeps at most this many corners.
const LASSO_MAX_CORNERS: usize = 16;

/// One labeled area, for painting.
pub(crate) struct LabelArea {
    /// The sample's position on the canvas.
    pub sample: usize,
    /// The letter's position in its sample's letters.
    pub letter: usize,
    /// The letter's polygons, in font units.
    pub area: BezPath,
}

/// One lasso polygon of the selected sample, for its outline and corner handles.
pub(crate) struct LabelPolygon {
    /// The region's position in the sample.
    pub region: usize,
    /// The owner's position in the sample's letters.
    pub letter: usize,
    /// The corners, in font units.
    pub corners: Vec<Point>,
}

impl Session {
    /// The neural item of the open layer; empty when it has none or cannot be read.
    pub(crate) fn neural_item(&self) -> NeuralItem {
        self.neural_item_data().unwrap_or_default()
    }

    /// The neural item as shown: with whatever is being dragged at the pointer.
    fn shown_neural_item(&self) -> NeuralItem {
        let mut item = self.neural_item();
        if let (Some(position), Some(moving)) = (self.label.sample, self.label.moving)
            && let Some(sample) = item.samples.get_mut(position)
        {
            move_in_sample(sample, moving, &self.selected_corners(), false);
        }
        item
    }

    /// Where a lasso corner of the selected sample is.
    pub(crate) fn corner_point(&self, region: usize, corner: usize) -> Option<Point> {
        let (_, sample) = self.selected_sample()?;
        let p = sample.regions.get(region)?.polygon.get(corner)?;
        Some(Point::new(p[0], p[1]))
    }

    /// The selected corners, if the selection is corners.
    pub(crate) fn selected_corners(&self) -> Vec<(usize, usize)> {
        match &self.label.selected {
            Some(LabelSelection::Corners(corners)) => corners.clone(),
            _ => Vec::new(),
        }
    }

    /// Every lasso corner of the selected sample on the same spot as `at`, within half a
    /// grid step: corners of neighbors that meet there move as one.
    pub(crate) fn corners_at(&self, at: Point) -> Vec<(usize, usize)> {
        let Some((_, sample)) = self.selected_sample() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (position, region) in sample.regions.iter().enumerate() {
            for (corner, p) in region.polygon.iter().enumerate() {
                if Point::new(p[0], p[1]).distance(at) <= LABEL_GRID / 2.0 {
                    out.push((position, corner));
                }
            }
        }
        out
    }

    /// Where corners of different shapes meet, as shown: each spot with the letters of the
    /// shapes meeting there, in region order.
    pub(crate) fn shared_corners(&self) -> Vec<(Point, Vec<usize>)> {
        let polygons = self.label_polygons();
        let mut spots: Vec<(Point, Vec<usize>)> = Vec::new();
        for polygon in &polygons {
            for corner in &polygon.corners {
                match spots
                    .iter_mut()
                    .find(|(at, _)| at.distance(*corner) <= LABEL_GRID / 2.0)
                {
                    Some((_, letters)) => letters.push(polygon.letter),
                    None => spots.push((*corner, vec![polygon.letter])),
                }
            }
        }
        spots.retain(|(_, letters)| letters.len() > 1);
        spots
    }

    /// Every lasso corner of the selected sample inside `rect`.
    pub(crate) fn corners_in(&self, rect: kurbo::Rect) -> Vec<(usize, usize)> {
        let Some((_, sample)) = self.selected_sample() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (position, region) in sample.regions.iter().enumerate() {
            for (corner, p) in region.polygon.iter().enumerate() {
                if rect.contains(Point::new(p[0], p[1])) {
                    out.push((position, corner));
                }
            }
        }
        out
    }

    /// Snap every lasso corner of the selected sample to the grid, as one edit.
    /// Older files were drawn off the grid.
    pub(crate) fn snap_sample_to_grid(&mut self) -> bool {
        let Some(position) = self.label.sample else {
            return false;
        };
        let mut item = self.neural_item();
        let Some(sample) = item.samples.get_mut(position) else {
            return false;
        };
        let mut changed = false;
        let mut snap = |p: &mut [f64; 2]| {
            let on = on_grid(Point::new(p[0], p[1]));
            if *p != [on.x, on.y] {
                *p = [on.x, on.y];
                changed = true;
            }
        };
        for corner in sample
            .regions
            .iter_mut()
            .flat_map(|region| &mut region.polygon)
        {
            snap(corner);
        }
        changed && self.store_label(item)
    }

    /// The sample whose boundary holds `at`, the smallest when they nest.
    pub(crate) fn sample_at(&self, at: Point) -> Option<usize> {
        self.neural_item()
            .samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.boundary_path().contains(at))
            .min_by(|a, b| {
                let area = |sample: &NeuralSample| sample.boundary_path().area().abs();
                area(a.1).total_cmp(&area(b.1))
            })
            .map(|(position, _)| position)
    }

    /// Whether `at` lies inside the loop of the sample at `position`.
    pub(crate) fn sample_contains(&self, position: usize, at: Point) -> bool {
        self.neural_item()
            .samples
            .get(position)
            .is_some_and(|sample| sample.boundary_path().contains(at))
    }

    /// The selected sample and its position, while it exists.
    pub(crate) fn selected_sample(&self) -> Option<(usize, NeuralSample)> {
        let position = self.label.sample?;
        Some((position, self.neural_item().samples.get(position)?.clone()))
    }

    /// Select a sample, or none, and start at its first unlabeled letter.
    pub(crate) fn select_sample(&mut self, position: Option<usize>) {
        self.label.sample = position;
        self.label.active = 0;
        self.label.error = None;
        self.label.moving = None;
        self.label.selected = None;
        self.step_to_unlabeled_letter();
        if position.is_some() {
            self.snap_sample_to_grid();
        }
    }

    /// The text index and character of the active letter of the selected sample.
    pub(crate) fn active_letter(&self) -> Option<(u32, char)> {
        let letters = self.selected_sample()?.1.letters();
        letters
            .get(self.label.active.min(letters.len().saturating_sub(1)))
            .copied()
    }

    /// Make the letter `step` places away active, stopping at either end.
    pub(crate) fn step_label_letter(&mut self, step: isize) {
        let Some((_, sample)) = self.selected_sample() else {
            return;
        };
        let count = sample.letters().len();
        if count == 0 {
            return;
        }
        let at = self.label.active.min(count - 1);
        self.label.active = if step < 0 {
            at.saturating_sub(step.unsigned_abs())
        } else {
            at.saturating_add(step.unsigned_abs()).min(count - 1)
        };
        self.label.selected = None;
    }

    /// Make the next letter without ink active, from the active one on; the last letter when
    /// every one after it has ink.
    pub(crate) fn step_to_unlabeled_letter(&mut self) {
        let Some((_, sample)) = self.selected_sample() else {
            return;
        };
        let letters = sample.letters();
        if letters.is_empty() {
            return;
        }
        let from = self.label.active.min(letters.len() - 1);
        let next = letters
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, (index, _))| sample.regions_of(*index).next().is_none())
            .map(|(position, _)| position);
        self.label.active = next.unwrap_or(from);
        self.label.selected = None;
    }

    /// Enter: the next letter without ink after the active one.
    pub(crate) fn next_label_letter(&mut self) {
        let Some((_, sample)) = self.selected_sample() else {
            return;
        };
        let count = sample.letters().len();
        if self.label.active + 1 < count {
            self.label.active += 1;
            self.step_to_unlabeled_letter();
        }
    }

    /// Replace the selected sample's text. Regions of letters past the end of a shorter text
    /// are dropped.
    pub(crate) fn set_sample_text(&mut self, text: String) -> bool {
        let Some(position) = self.label.sample else {
            return false;
        };
        let mut item = self.neural_item();
        let Some(sample) = item.samples.get_mut(position) else {
            return false;
        };
        if sample.text == text {
            return false;
        }
        sample.text = text;
        sample.retain_valid_owners();
        let count = sample.letters().len();
        self.label.active = self.label.active.min(count.saturating_sub(1));
        self.store_label(item)
    }

    /// Remove the selected sample and its labels. The ink stays.
    pub(crate) fn delete_sample(&mut self) -> bool {
        let Some(position) = self.label.sample else {
            return false;
        };
        let mut item = self.neural_item();
        if position >= item.samples.len() {
            return false;
        }
        item.samples.remove(position);
        self.select_sample(None);
        self.store_label(item)
    }

    /// Each contour of the open layer as its own path.
    pub(crate) fn label_contours(&self) -> Vec<BezPath> {
        self.current_layer()
            .into_iter()
            .flat_map(|layer| layer.contours())
            .map(|contour| Path::from_document_contour(contour).to_bezpath())
            .collect()
    }

    /// What is under `at` within `reach` font units, in the order a press takes it.
    pub(crate) fn label_hit(&self, at: Point, reach: f64) -> LabelHit {
        let Some((_, sample)) = self.selected_sample() else {
            return LabelHit::Nothing;
        };
        // The nearest of one kind within reach, each kind tried in turn.
        struct Nearest(Option<(f64, LabelHit)>);
        impl Nearest {
            fn consider(&mut self, reach: f64, distance: f64, hit: LabelHit) {
                if distance <= reach && self.0.as_ref().is_none_or(|(d, _)| distance < *d) {
                    self.0 = Some((distance, hit));
                }
            }
        }
        let mut best = Nearest(None);
        let consider = |best: &mut Nearest, distance: f64, hit: LabelHit| {
            best.consider(reach, distance, hit);
        };
        let active = self.active_letter().map(|(index, _)| index);
        for (position, region) in sample.regions.iter().enumerate() {
            // The active letter's corner is on top where corners meet: a hair nearer.
            let on_top = active.is_some_and(|index| region.owners.contains(&index));
            for (corner, p) in region.polygon.iter().enumerate() {
                let distance =
                    Point::new(p[0], p[1]).distance(at) - if on_top { 1e-3 } else { 0.0 };
                consider(
                    &mut best,
                    distance,
                    LabelHit::Corner {
                        region: position,
                        corner,
                    },
                );
            }
        }
        if let Some((_, hit)) = best.0.take() {
            return hit;
        }
        for (position, region) in sample.regions.iter().enumerate() {
            if region.polygon.len() < 3 {
                continue;
            }
            let corners = &region.polygon;
            for after in 0..corners.len() {
                let a = corners[after];
                let b = corners[(after + 1) % corners.len()];
                let (on, distance) = nearest_on_segment(at, Line::new((a[0], a[1]), (b[0], b[1])));
                consider(
                    &mut best,
                    distance,
                    LabelHit::Edge {
                        region: position,
                        after,
                        at: on,
                    },
                );
            }
        }
        if let Some((_, hit)) = best.0.take() {
            return hit;
        }
        // Inside a lasso polygon: that region, the smallest when they nest.
        let lasso = sample
            .regions
            .iter()
            .enumerate()
            .filter(|(_, region)| region.polygon_path().contains(at))
            .min_by(|a, b| {
                let area = |r: &NeuralRegion| r.polygon_path().area().abs();
                area(a.1).total_cmp(&area(b.1))
            })
            .map(|(position, _)| position);
        if let Some(region) = lasso {
            return LabelHit::Lasso { region };
        }
        LabelHit::Nothing
    }

    /// Use a freehand loop as a lasso: a polygon with few corners for the active letter, or
    /// with no sample selected, a new sample.
    pub(crate) fn add_label_lasso(&mut self, points: &[Point]) -> bool {
        let mut spaced: Vec<Point> = Vec::new();
        for point in points {
            if spaced
                .last()
                .is_none_or(|last| last.distance(*point) >= LASSO_SPACING)
            {
                spaced.push(*point);
            }
        }
        if spaced.len() < 3 {
            self.label.error = Some("A loop needs three corners".into());
            return false;
        }
        let bounds = spaced
            .iter()
            .fold(kurbo::Rect::from_points(spaced[0], spaced[0]), |r, p| {
                r.union_pt(*p)
            });
        let tolerance = (bounds.width().hypot(bounds.height()) * 0.015).max(2.0);
        let corners = simplify_loop(&spaced, tolerance, LASSO_MAX_CORNERS);
        let mut polygon: Vec<[f64; 2]> = Vec::new();
        for p in corners.iter().map(|p| on_grid(*p)).map(|p| [p.x, p.y]) {
            // Corners that the grid pulls together are one corner.
            if polygon.last() != Some(&p) && polygon.first() != Some(&p) {
                polygon.push(p);
            }
        }
        if polygon.len() < 3 {
            self.label.error = Some("Drag a larger loop around the ink".into());
            return false;
        }
        if self.label.sample.is_none() {
            return self.add_sample(polygon);
        }
        let Some((index, _)) = self.active_letter() else {
            self.label.error = Some("Type the text of this sample first".into());
            return false;
        };
        let mut item = self.neural_item();
        let Some(sample) = item.samples.get_mut(self.label.sample.unwrap_or(0)) else {
            return false;
        };
        sample.regions.push(NeuralRegion {
            owners: vec![index],
            polygon,
            seed: None,
        });
        self.label.selected = Some(LabelSelection::Region(sample.regions.len() - 1));
        self.store_label(item)
    }

    fn add_sample(&mut self, boundary: Vec<[f64; 2]>) -> bool {
        let mut item = self.neural_item();
        item.samples.push(NeuralSample {
            boundary,
            text: String::new(),
            cuts: Vec::new(),
            regions: Vec::new(),
        });
        let position = item.samples.len() - 1;
        let changed = self.store_label(item);
        if changed {
            self.select_sample(Some(position));
        }
        changed
    }

    /// Add a corner to a lasso polygon after corner `after`, at `at`. Returns the new
    /// corner's position.
    pub(crate) fn add_label_corner(
        &mut self,
        region: usize,
        after: usize,
        at: Point,
    ) -> Option<usize> {
        let position = self.label.sample?;
        let mut item = self.neural_item();
        let polygon = &mut item
            .samples
            .get_mut(position)?
            .regions
            .get_mut(region)?
            .polygon;
        if after >= polygon.len() {
            return None;
        }
        let at = on_grid(at);
        polygon.insert(after + 1, [at.x, at.y]);
        let corner = after + 1;
        self.store_label(item).then_some(corner)
    }

    /// `at`, or the corner of another lasso polygon of the selected sample within `reach` of
    /// it, so neighbors can share a corner exactly. `skip` is the region the corner belongs to.
    pub(crate) fn snapped_label_corner(&self, at: Point, reach: f64, skip: Option<usize>) -> Point {
        let Some((_, sample)) = self.selected_sample() else {
            return at;
        };
        sample
            .regions
            .iter()
            .enumerate()
            .filter(|(position, _)| Some(*position) != skip)
            .flat_map(|(_, region)| region.polygon.iter())
            .map(|p| Point::new(p[0], p[1]))
            .filter(|corner| corner.distance(at) <= reach)
            .min_by(|a, b| a.distance(at).total_cmp(&b.distance(at)))
            .unwrap_or_else(|| on_grid(at))
    }

    /// Make the owner of a region of the selected sample the active letter.
    pub(crate) fn activate_label_region(&mut self, region: usize) {
        let Some((_, sample)) = self.selected_sample() else {
            return;
        };
        let owner = sample.regions.get(region).and_then(|r| r.owners.first());
        if let Some(letter) = owner.and_then(|owner| {
            sample
                .letters()
                .iter()
                .position(|(index, _)| index == owner)
        }) {
            self.label.active = letter;
        }
    }

    /// Move the picked shape or the picked corners by `by`, as an arrow key does.
    pub(crate) fn nudge_label_selection(&mut self, by: kurbo::Vec2) -> bool {
        self.label.moving = match &self.label.selected {
            Some(LabelSelection::Region(region)) => Some(LabelMoving::Region {
                region: *region,
                by,
            }),
            Some(LabelSelection::Corners(_)) => Some(LabelMoving::Corners { by }),
            _ => return false,
        };
        self.finish_label_move(true)
    }

    /// Store whatever was dragged where it was dropped, on the grid; with `keep` false, drop
    /// the move.
    pub(crate) fn finish_label_move(&mut self, keep: bool) -> bool {
        let Some(moving) = self.label.moving.take() else {
            return false;
        };
        let Some(position) = self.label.sample.filter(|_| keep) else {
            return false;
        };
        let mut item = self.neural_item();
        let Some(sample) = item.samples.get_mut(position) else {
            return false;
        };
        move_in_sample(sample, moving, &self.selected_corners(), true) && self.store_label(item)
    }

    /// Delete what is selected: a corner (a polygon keeps three) or a region. With nothing
    /// selected, the active letter's newest region.
    pub(crate) fn delete_label_selection(&mut self) -> bool {
        let Some(position) = self.label.sample else {
            return false;
        };
        let mut item = self.neural_item();
        let Some(sample) = item.samples.get_mut(position) else {
            return false;
        };
        let selected = self.label.selected.take();
        match selected {
            Some(LabelSelection::Corners(corners)) => {
                // Highest corner first within a region, so earlier ones keep their index;
                // a region left with fewer than three corners goes entirely.
                let mut corners = corners;
                corners.sort_unstable_by(|a, b| b.cmp(a));
                corners.dedup();
                let mut gone: Vec<usize> = Vec::new();
                for (region, corner) in corners {
                    let Some(polygon) = sample.regions.get_mut(region).map(|r| &mut r.polygon)
                    else {
                        continue;
                    };
                    if polygon.len() <= 3 {
                        gone.push(region);
                    } else if corner < polygon.len() {
                        polygon.remove(corner);
                    }
                }
                gone.sort_unstable();
                gone.dedup();
                for region in gone.into_iter().rev() {
                    sample.regions.remove(region);
                }
                self.store_label(item)
            }
            Some(LabelSelection::Region(region)) => {
                if region >= sample.regions.len() {
                    return false;
                }
                sample.regions.remove(region);
                self.store_label(item)
            }
            None => {
                // Nothing picked: the active letter's newest region, or an empty sample itself.
                if sample.regions.is_empty() {
                    return self.delete_sample();
                }
                let Some((index, _)) = self.active_letter() else {
                    return false;
                };
                let Some(region) = sample.regions_of(index).last() else {
                    return false;
                };
                sample.regions.remove(region);
                self.store_label(item)
            }
        }
    }

    fn store_label(&mut self, item: NeuralItem) -> bool {
        match self.store_neural_item(item) {
            Ok(changed) => {
                self.label.error = None;
                changed
            }
            Err(error) => {
                self.label.error = Some(error);
                false
            }
        }
    }

    /// The lasso polygons of the selected sample, as shown.
    pub(crate) fn label_polygons(&self) -> Vec<LabelPolygon> {
        let Some(position) = self.label.sample else {
            return Vec::new();
        };
        let item = self.shown_neural_item();
        let Some(sample) = item.samples.get(position) else {
            return Vec::new();
        };
        let letters = sample.letters();
        sample
            .regions
            .iter()
            .enumerate()
            .filter(|(_, region)| !region.polygon.is_empty())
            .filter_map(|(position, region)| {
                let owner = region.owners.first()?;
                Some(LabelPolygon {
                    region: position,
                    letter: letters.iter().position(|(index, _)| index == owner)?,
                    corners: region
                        .polygon
                        .iter()
                        .map(|p| Point::new(p[0], p[1]))
                        .collect(),
                })
            })
            .collect()
    }

    /// The area every letter of every sample owns, in font units: its polygons. A region
    /// without a polygon, such as a seed region of an older file, owns nothing here. Painting
    /// clips the outline to each area.
    pub(crate) fn label_areas(&self) -> Vec<LabelArea> {
        let item = self.shown_neural_item();
        let mut areas = Vec::new();
        for (sample_position, sample) in item.samples.iter().enumerate() {
            for (letter, (index, _)) in sample.letters().into_iter().enumerate() {
                let mut area = BezPath::new();
                for position in sample.regions_of(index) {
                    area.extend(sample.regions[position].polygon_path());
                }
                if !area.elements().is_empty() {
                    areas.push(LabelArea {
                        sample: sample_position,
                        letter,
                        area,
                    });
                }
            }
        }
        areas
    }
}

/// The corner `corner` of the polygon of region `region`.
fn corner_mut(sample: &mut NeuralSample, region: usize, corner: usize) -> Option<&mut [f64; 2]> {
    sample
        .regions
        .get_mut(region)
        .and_then(|region| region.polygon.get_mut(corner))
}

/// Apply `moving` to `sample`; `corners` are the picked corners that a corners move takes.
/// With `snap`, each moved point lands on the grid and a move shorter than half a unit, or one
/// that changes nothing, is no move. Returns whether the sample changed.
fn move_in_sample(
    sample: &mut NeuralSample,
    moving: LabelMoving,
    corners: &[(usize, usize)],
    snap: bool,
) -> bool {
    let place = |p: Point| {
        let p = if snap { on_grid(p) } else { p };
        [p.x, p.y]
    };
    let shift = |at: &mut [f64; 2], by: kurbo::Vec2| *at = place(Point::new(at[0], at[1]) + by);
    match moving {
        LabelMoving::Corner { region, corner, to } => {
            let Some(at) = corner_mut(sample, region, corner) else {
                return false;
            };
            let to = place(to);
            if *at == to {
                return false;
            }
            *at = to;
        }
        LabelMoving::Corners { by } => {
            if snap && by.hypot() < 0.5 {
                return false;
            }
            for &(region, corner) in corners {
                if let Some(at) = corner_mut(sample, region, corner) {
                    shift(at, by);
                }
            }
        }
        LabelMoving::Region { region, by } => {
            let Some(polygon) = sample.regions.get_mut(region).map(|r| &mut r.polygon) else {
                return false;
            };
            if snap && by.hypot() < 0.5 {
                return false;
            }
            for at in polygon.iter_mut() {
                shift(at, by);
            }
        }
    }
    true
}

impl Workspace {
    /// Run one label edit on the open session and commit it to the document.
    pub(crate) fn edit_label(&mut self, edit: impl FnOnce(&mut Session) -> bool) {
        let changed = edit(Arc::make_mut(&mut self.session));
        if changed {
            self.refresh_open_glyph();
        }
    }

    /// The text field of the label panel: what is being typed, or the selected sample's text.
    pub(crate) fn label_text(&self) -> String {
        let sample = self.session.label.sample;
        match &self.inspector.label_buf {
            Some((glyph, at, text)) if *glyph == self.session.glyph_name && Some(*at) == sample => {
                text.clone()
            }
            _ => self
                .session
                .selected_sample()
                .map(|(_, sample)| sample.text)
                .unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::state::workspace::Tool;

    fn rect_contour(x0: f64, y0: f64, x1: f64, y1: f64) -> norad::Contour {
        let point =
            |x, y| norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None);
        norad::Contour::new(
            vec![point(x0, y0), point(x1, y0), point(x1, y1), point(x0, y1)],
            None,
        )
    }

    /// One item: a wide bar that two letters share, and a dot above it.
    fn item_font(tag: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("xilem-label-{tag}-{}.ufo", std::process::id()));
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("item");
        glyph.width = 700.0;
        glyph.contours.push(rect_contour(100.0, 0.0, 600.0, 100.0));
        glyph
            .contours
            .push(rect_contour(450.0, 200.0, 500.0, 250.0));
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).unwrap();
        path
    }

    fn square(x0: f64, x1: f64) -> Vec<Point> {
        [(x0, -50.0), (x1, -50.0), (x1, 150.0), (x0, 150.0)]
            .into_iter()
            .map(Point::from)
            .collect()
    }

    fn loop_around(x0: f64, x1: f64, y0: f64, y1: f64) -> Vec<Point> {
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            .into_iter()
            .map(Point::from)
            .collect()
    }

    fn owns(app: &Workspace, letter: usize, at: (f64, f64)) -> bool {
        app.session
            .label_areas()
            .iter()
            .any(|area| area.letter == letter && area.area.contains(Point::from(at)))
    }

    #[test]
    fn loops_label_the_ink_with_polygons() {
        let path = item_font("paint");
        let mut app = Workspace::open(&path).unwrap();
        app.open_glyph(app.font.index_of("item").unwrap());
        app.select_tool(Tool::Label);

        // no sample selected: the loop around the ink is a new sample
        app.edit_label(|s| s.add_label_lasso(&loop_around(50.0, 650.0, -50.0, 300.0)));
        assert_eq!(app.session.neural_item().samples.len(), 1);
        assert_eq!(app.session.label.sample, Some(0));
        app.edit_label(|s| s.set_sample_text("ب س".into()));
        assert_eq!(app.session.active_letter(), Some((0, 'ب')));

        // a loop around the left of the bar is ب's polygon
        app.edit_label(|s| s.add_label_lasso(&loop_around(60.0, 350.0, -40.0, 160.0)));
        assert!(owns(&app, 0, (200.0, 50.0)) && !owns(&app, 0, (500.0, 50.0)));

        // the next letter skips the space; a loop around the right and its dot is س's
        Arc::make_mut(&mut app.session).next_label_letter();
        assert_eq!(app.session.active_letter(), Some((2, 'س')));
        app.edit_label(|s| s.add_label_lasso(&loop_around(350.0, 640.0, -40.0, 300.0)));
        assert!(owns(&app, 1, (500.0, 50.0)) && owns(&app, 1, (475.0, 225.0)));
        let sample = app.session.neural_item().samples[0].clone();
        assert_eq!(sample.regions.len(), 2);
        assert!(
            sample
                .regions
                .iter()
                .all(|r| r.seed.is_none() && r.polygon.len() >= 3)
        );
        assert!(sample.cuts.is_empty());

        // an arrow key moves the picked shape one grid step, and its corners stay on the grid
        let before = app.session.neural_item().samples[0].regions[0]
            .polygon
            .clone();
        Arc::make_mut(&mut app.session).label.selected = Some(LabelSelection::Region(0));
        app.edit_label(|s| s.nudge_label_selection(kurbo::Vec2::new(LABEL_GRID, 0.0)));
        let after = app.session.neural_item().samples[0].regions[0]
            .polygon
            .clone();
        for (a, b) in before.iter().zip(&after) {
            assert_eq!(b[0], a[0] + LABEL_GRID);
            assert_eq!(b[1], a[1]);
            assert_eq!(b[0] % LABEL_GRID, 0.0);
        }
        // a drag moves in whole grid steps
        assert_eq!(
            grid_step(kurbo::Vec2::new(13.0, -3.0)),
            kurbo::Vec2::new(16.0, 0.0)
        );

        // what is under the pointer: a polygon, or nothing
        assert!(matches!(
            app.session.label_hit(Point::new(200.0, 50.0), 8.0),
            LabelHit::Lasso { .. }
        ));
        assert_eq!(
            app.session.label_hit(Point::new(200.0, 900.0), 8.0),
            LabelHit::Nothing
        );
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn a_lasso_is_a_polygon_with_few_corners_that_can_be_edited() {
        let path = item_font("lasso");
        let mut app = Workspace::open(&path).unwrap();
        app.open_glyph(app.font.index_of("item").unwrap());
        app.select_tool(Tool::Label);
        app.edit_label(|s| s.add_label_lasso(&loop_around(50.0, 650.0, -50.0, 300.0)));
        app.edit_label(|s| s.set_sample_text("بس".into()));

        // a wobbly freehand loop becomes a handful of corners
        let wobbly: Vec<Point> = (0..240)
            .map(|i| {
                let t = f64::from(i) / 240.0 * std::f64::consts::TAU;
                let r = 120.0 + 3.0 * (t * 17.0).sin();
                Point::new(225.0 + r * t.cos(), 50.0 + r * t.sin())
            })
            .collect();
        app.edit_label(|s| s.add_label_lasso(&wobbly));
        let region = app.session.neural_item().samples[0].regions[0].clone();
        assert!(region.seed.is_none());
        assert!(
            region.polygon.len() >= 3 && region.polygon.len() <= LASSO_MAX_CORNERS,
            "{}",
            region.polygon.len()
        );
        assert_eq!(app.session.label.selected, Some(LabelSelection::Region(0)));
        assert!(owns(&app, 0, (200.0, 50.0)));

        // a second letter's square; its corner and edge are what a press finds
        Arc::make_mut(&mut app.session).step_label_letter(1);
        app.edit_label(|s| s.add_label_lasso(&square(300.0, 650.0)));
        assert_eq!(
            app.session.label_hit(Point::new(302.0, -48.0), 8.0),
            LabelHit::Corner {
                region: 1,
                corner: 0
            }
        );
        let edge = app.session.label_hit(Point::new(475.0, -46.0), 8.0);
        assert!(
            matches!(
                edge,
                LabelHit::Edge {
                    region: 1,
                    after: 0,
                    ..
                }
            ),
            "{edge:?}"
        );
        assert_eq!(
            app.session.label_hit(Point::new(200.0, 50.0), 8.0),
            LabelHit::Lasso { region: 0 },
            "inside the other letter's polygon: a click picks it up"
        );

        // add a corner on the edge and drag it; a drag near a neighbor snaps
        let mut corner = None;
        app.edit_label(|s| {
            corner = s.add_label_corner(1, 0, Point::new(475.0, -50.0));
            corner.is_some()
        });
        assert_eq!(corner, Some(1));
        assert_eq!(
            app.session.neural_item().samples[0].regions[1]
                .polygon
                .len(),
            5
        );
        assert_eq!(
            app.session
                .snapped_label_corner(Point::new(403.0, 148.0), 8.0, Some(1)),
            Point::new(400.0, 152.0),
            "no neighbor corner in reach: the grid"
        );
        let session = Arc::make_mut(&mut app.session);
        session.label.moving = Some(LabelMoving::Corner {
            region: 1,
            corner: 1,
            to: Point::new(472.0, -120.0),
        });
        assert_eq!(
            session.label_polygons()[1].corners[1],
            Point::new(472.0, -120.0),
            "shown at once"
        );
        app.edit_label(|s| s.finish_label_move(true));
        assert_eq!(
            app.session.neural_item().samples[0].regions[1].polygon[1],
            [472.0, -120.0]
        );

        // two shapes meeting at a corner share one node; the active letter's corner is on top
        let meet = app.session.neural_item().samples[0].regions[0].polygon[0];
        let meet = Point::new(meet[0], meet[1]);
        let session = Arc::make_mut(&mut app.session);
        session.label.moving = Some(LabelMoving::Corner {
            region: 1,
            corner: 0,
            to: meet,
        });
        app.edit_label(|s| s.finish_label_move(true));
        let shared = app.session.shared_corners();
        assert_eq!(shared.len(), 1, "{shared:?}");
        assert_eq!(shared[0].0, meet);
        assert_eq!(shared[0].1.len(), 2);
        assert_eq!(app.session.corners_at(meet).len(), 2);
        assert_eq!(
            app.session.label_hit(meet, 8.0),
            LabelHit::Corner {
                region: 1,
                corner: 0
            },
            "the active letter's corner is on top"
        );

        // Delete removes the selected corner; a triangle loses the whole region instead
        Arc::make_mut(&mut app.session).label.selected =
            Some(LabelSelection::Corners(vec![(1, 1)]));
        app.edit_label(|s| s.delete_label_selection());
        assert_eq!(
            app.session.neural_item().samples[0].regions[1]
                .polygon
                .len(),
            4
        );
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn an_older_seed_region_and_its_cut_open_save_unchanged_and_show_nothing() {
        let path =
            std::env::temp_dir().join(format!("xilem-label-seed-{}.ufo", std::process::id()));
        let item = NeuralItem {
            version: 3,
            samples: vec![NeuralSample {
                boundary: vec![[50.0, -50.0], [650.0, -50.0], [650.0, 300.0], [50.0, 300.0]],
                text: "بس".into(),
                cuts: vec![[[350.0, -20.0], [350.0, 120.0]]],
                regions: vec![NeuralRegion {
                    owners: vec![0],
                    polygon: Vec::new(),
                    seed: Some([200.0, 50.0]),
                }],
            }],
        };
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("item");
        glyph.width = 700.0;
        glyph.contours.push(rect_contour(100.0, 0.0, 600.0, 100.0));
        glyph.lib.insert(
            runebender::font::model::neural_item::NEURAL_ITEM_KEY.into(),
            plist::to_value(&item).unwrap(),
        );
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).unwrap();

        let mut app = Workspace::open(&path).unwrap();
        app.open_glyph(app.font.index_of("item").unwrap());
        app.select_tool(Tool::Label);
        assert_eq!(app.session.neural_item(), item);
        Arc::make_mut(&mut app.session).select_sample(Some(0));
        assert_eq!(
            app.session.neural_item(),
            item,
            "opening a sample edits nothing"
        );
        assert!(app.session.label_areas().is_empty());
        assert!(app.session.label_polygons().is_empty());
        assert_eq!(
            app.session.label_hit(Point::new(200.0, 50.0), 8.0),
            LabelHit::Nothing
        );

        // An edit elsewhere in the glyph saves the item as it was read.
        let layer = app
            .font
            .project
            .document_source(app.font.project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        app.font
            .project
            .edit_document_layer("item", &layer, |draft| {
                draft.set_width(701.0)?;
                Ok(())
            })
            .unwrap();
        app.font.project.save().unwrap();
        let source = nufo::Source::load(&path).unwrap();
        assert_eq!(source.canvases[0].item, item);
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn labels_survive_a_save_and_read_back_as_training_input() {
        let path = item_font("training");
        let mut app = Workspace::open(&path).unwrap();
        app.open_glyph(app.font.index_of("item").unwrap());
        app.select_tool(Tool::Label);
        app.edit_label(|s| s.add_label_lasso(&loop_around(50.0, 650.0, -50.0, 300.0)));
        app.edit_label(|s| s.set_sample_text("بس".into()));
        app.edit_label(|s| s.add_label_lasso(&loop_around(60.0, 350.0, -40.0, 160.0)));
        app.font.project.save().unwrap();

        // what a trainer reads: one letter still has no ink, and the error names it
        let source = nufo::Source::load(&path).unwrap();
        let canvas = &source.canvases[0];
        let error = nufo::training::prepare(&canvas.item.samples[0], &canvas.contours).unwrap_err();
        assert_eq!(error, nufo::TrainingError::UnlabeledLetters(vec![(1, 'س')]));

        Arc::make_mut(&mut app.session).next_label_letter();
        app.edit_label(|s| s.add_label_lasso(&loop_around(350.0, 640.0, -40.0, 300.0)));
        app.font.project.save().unwrap();

        let mut reopened = Workspace::open(&path).unwrap();
        reopened.open_glyph(reopened.font.index_of("item").unwrap());
        assert_eq!(reopened.session.neural_item(), app.session.neural_item());
        let source = nufo::Source::load(&path).unwrap();
        let canvas = &source.canvases[0];
        let prepared = nufo::training::prepare(&canvas.item.samples[0], &canvas.contours).unwrap();
        assert_eq!(prepared.text, "بس");
        assert_eq!(prepared.letters.len(), 2);
        // the trainer gets the polygon as drawn, on the grid
        let right = &prepared.letters[1].regions[0];
        let min_x = right.iter().map(|p| p.x).fold(f64::MAX, f64::min);
        assert!((min_x - 352.0).abs() < 1.5, "{min_x}");
        std::fs::remove_dir_all(&path).ok();
    }
}
