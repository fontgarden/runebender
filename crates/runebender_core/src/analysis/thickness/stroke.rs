// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pair opposing outline edges without assigning a stroke width to a junction.

use super::{
    Grid, ThicknessField, coverage, distance_transform, grid_for_bounds, narrow, rasterize,
};
use crate::analysis::dimensions::stem_and_bar_project;
use crate::font::{project::Project, variable::SourceId};
use crate::ui::{color::ColorRgba, theme::WidthColors};
use kurbo::{
    BezPath, Line, ParamCurve as _, ParamCurveDeriv as _, PathSeg, Point, Rect, Shape as _, Vec2,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Quantity measured across an outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Measurement {
    /// Distance between locally opposing edges, leaving ambiguous ink unpaired.
    #[default]
    StrokeWidth,
    /// Diameter of the largest inscribed disc covering each point, including joins.
    InkThickness,
}

/// Optional point inspection shared by CLI and agent requests.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
pub struct WidthQuery {
    /// Inspect local ink thickness instead of the default paired width.
    pub ink: bool,
    /// Design coordinates in font units, y up.
    pub at: Option<[f64; 2]>,
}

impl WidthQuery {
    /// Return exactly the measurements used for the displayed field.
    pub fn measure(self, scale: WidthScale, outline: &BezPath) -> Option<WidthMap> {
        scale.measure(
            outline,
            if self.ink {
                Measurement::InkThickness
            } else {
                Measurement::default()
            },
        )
    }
}

/// Common design-unit scale for all the glyphs of one master.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidthScale {
    /// Units per em.
    pub upm: f64,
    /// Width at the middle of the ramp.
    pub reference: f64,
}

impl WidthScale {
    /// A raw outline or source without reference letters uses nine percent of an em.
    pub fn for_em(upm: f64) -> Self {
        Self {
            upm,
            reference: upm * 0.09,
        }
    }

    /// Average the representative upright and cross stroke in each available control glyph.
    /// Keep the reference independent of the glyph being reviewed.
    pub fn for_source(project: &Project, source: SourceId) -> Self {
        let upm = project
            .document_font_info(source)
            .map_or(1000., |info| info.metrics.resolved().units_per_em);
        let mut scale = Self::for_em(upm);
        let mut sum = 0.;
        let mut count = 0;
        for name in ["H", "O", "n", "o"] {
            let (stem, bar) = stem_and_bar_project(project, source, name);
            for v in [stem, bar].into_iter().flatten() {
                let v = v as f64;
                // A scan along the full length of the letter is not a reference stroke.
                if v > 0. && v < upm * 0.4 {
                    sum += v;
                    count += 1;
                }
            }
        }
        if count > 0 {
            scale.reference = sum / f64::from(count);
        }
        scale
    }

    /// Measure at the same 512 cells per em on all surfaces.
    pub fn measure(self, outline: &BezPath, mode: Measurement) -> Option<WidthMap> {
        self.sample(outline, mode, false, &|| false)
    }

    /// The editor can request a cheaper transient field while dragging.
    pub fn sample(
        self,
        outline: &BezPath,
        mode: Measurement,
        preview: bool,
        cancel: &impl Fn() -> bool,
    ) -> Option<WidthMap> {
        if !outline.is_finite()
            || !self.upm.is_finite()
            || self.upm <= 0.
            || !self.reference.is_finite()
            || self.reference <= 0.
            || cancel()
        {
            return None;
        }
        // Keep the diagonal spacing in font units when a drag uses a coarser grid.
        let sample_step = if preview { 4 } else { 1 };
        let density = 512 / sample_step;
        if mode == Measurement::InkThickness {
            let mut field = super::sampled_glyph_thickness(outline, self.upm, density, cancel)?;
            field.reference = self.reference;
            return Some(WidthMap {
                field,
                runs: vec![],
                landmarks: vec![],
                mode,
                sample_step,
            });
        }
        let bounds = outline.bounding_box();
        if !bounds.is_finite() || bounds.is_zero_area() {
            return None;
        }
        let grid = grid_for_bounds(bounds, self.upm / f64::from(density))?;
        let inside = rasterize(outline, &grid);
        if !inside.contains(&true) || cancel() {
            return None;
        }
        let squared = distance_transform(&inside, grid.width, grid.height);
        let mut field = ThicknessField {
            origin: grid.origin,
            cell: grid.cell,
            width: grid.width,
            height: grid.height,
            thickness: vec![0.; inside.len()],
            coverage: coverage(&inside, &squared),
            reference: self.reference,
        };
        let mut landmarks = Vec::new();
        let runs = pair_edges(outline, bounds, &field, &squared, cancel, &mut landmarks)?;
        let mut nearest = vec![f32::INFINITY; inside.len()];
        for run in &runs {
            for section in &run.sections {
                if cancel() {
                    return None;
                }
                paint_section(&grid, &mut field, &mut nearest, *section);
            }
        }
        // A node pair must also belong to a measured run, not an isolated bevel.
        landmarks.retain(|s| {
            field
                .at(s.center())
                .is_some_and(|w| (w - s.width()).abs() <= field.cell)
        });
        Some(WidthMap {
            landmarks,
            field,
            runs,
            mode,
            sample_step,
        })
    }
}

/// Location on the resolved outline, which can include component paths.
#[derive(Clone, Copy, Debug, Serialize)]
struct Contact {
    contour: usize,
    segment: usize,
    t: f64,
}

/// One perpendicular or bisecting cross-section in font coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Section {
    /// First outline contact.
    pub a: Point,
    /// Opposite outline contact.
    pub b: Point,
    contacts: [Contact; 2],
    kind: &'static str,
}

impl Section {
    /// Width in font units.
    pub fn width(self) -> f64 {
        self.a.distance(self.b)
    }
    /// Midpoint of the two edges.
    pub fn center(self) -> Point {
        self.a.midpoint(self.b)
    }

    fn distance2(self, p: Point) -> f64 {
        let d = self.b - self.a;
        let t = ((p - self.a).dot(d) / d.hypot2()).clamp(0., 1.);
        (self.a + t * d).distance_squared(p)
    }

    fn sample(self) -> Value {
        let d = self.b - self.a;
        let width = d.hypot();
        let direction = if d.y.abs() < 0.1 * width {
            "vertical"
        } else if d.x.abs() < 0.1 * width {
            "horizontal"
        } else {
            "oblique"
        };
        let round = |v: f64| (v * 100.).round() / 100.;
        json!({"kind":self.kind, "contacts":self.contacts,"from":[round(self.a.x),round(self.a.y)],"to":[round(self.b.x),round(self.b.y)],"width":round(width),"stroke_direction":direction})
    }
}

/// Keep display endpoints separate from the samples used for probes and reports.
#[derive(Debug)]
struct Run {
    sections: Vec<Section>,
    ends: [Line; 2],
}

/// Measured samples and the disjoint tracks of paired edges used to make them.
#[derive(Debug)]
pub struct WidthMap {
    /// Values and coverage, including covered ink for which no width was assigned.
    pub field: ThicknessField,
    /// Measured quantity.
    pub mode: Measurement,
    runs: Vec<Run>,
    landmarks: Vec<Section>,
    sample_step: u16,
}

impl WidthMap {
    /// Color one covered cell. Only measured widths use the scale.
    pub fn color_at(&self, index: usize, colors: WidthColors) -> ColorRgba {
        self.color_with(index, colors, std::convert::identity)
    }

    /// Vector proofs can quantize the ramp without changing the unpaired mask.
    pub(crate) fn color_with(
        &self,
        index: usize,
        colors: WidthColors,
        ramp: impl FnOnce(f64) -> f64,
    ) -> ColorRgba {
        let value = self.field.thickness[index];
        if value > 0. {
            colors.at(ramp(self.field.ramp(f64::from(value))))
        } else {
            let x = index % self.field.width;
            let y = index / self.field.width;
            colors.unpaired_at((x + y) * usize::from(self.sample_step))
        }
    }

    /// Row-major RGBA for an outline-clipped brush with centerlines and end caps.
    /// Blend the ramp across unpaired ink only when the guides show where measurements end.
    /// Use [`Self::rgba`] for an image without guides.
    pub fn guided_pixels(&self, colors: WidthColors) -> Vec<[u8; 4]> {
        let mut pixels = vec![[0; 4]; self.field.coverage.len()];
        for (i, pixel) in pixels.iter_mut().enumerate() {
            if self.field.coverage[i] > 0. {
                let c = self.color_at(i, colors);
                *pixel = [c.r, c.g, c.b, c.a];
            }
        }
        if self.mode == Measurement::StrokeWidth {
            self.blend_joins(colors, &mut pixels);
        }
        pixels
    }

    /// Diffuse display colors into joins, never into counters or disconnected marks.
    /// The probe, reports and static evidence keep the original measurement mask.
    fn blend_joins(&self, colors: WidthColors, pixels: &mut [[u8; 4]]) {
        let f = &self.field;
        let w = f.width;
        // The measurement grid has at least one cell of paper around the ink.
        let neighbors = |i: usize| [i - 1, i + 1, i - w, i + w];
        let mut tones = vec![-1.0_f32; pixels.len()];
        let mut queue = Vec::new();
        // Seed only the measured boundary. A whole island without a pair keeps
        // the theme's unpaired pattern, including when it sits inside a counter.
        for (i, &width) in f.thickness.iter().enumerate() {
            if width > 0.
                && neighbors(i)
                    .iter()
                    .any(|&n| f.coverage[n] > 0. && f.thickness[n] == 0.)
            {
                tones[i] = narrow(f.ramp(f64::from(width)));
                queue.push(i);
            }
        }
        let boundary = queue.len();
        let mut cursor = 0;
        while cursor < queue.len() {
            let i = queue[cursor];
            cursor += 1;
            for n in neighbors(i) {
                if tones[n] < 0. && f.coverage[n] > 0. && f.thickness[n] == 0. {
                    tones[n] = tones[i];
                    queue.push(n);
                }
            }
        }

        // Relax the nearest-color fill toward the harmonic blend with fixed
        // measured edges. Bound work for large glyphs and stop on flat fills.
        let joins = &queue[boundary..];
        if joins.is_empty() {
            return;
        }
        for _ in 0..64.min(2_000_000 / joins.len()) {
            let mut change = 0.0_f32;
            for &i in joins {
                let mut sum = 0.;
                let mut count = 0.;
                for n in neighbors(i) {
                    if tones[n] >= 0. {
                        sum += tones[n];
                        count += 1.;
                    }
                }
                // Successive over-relaxation spreads color through wide junctions.
                let delta = sum / count - tones[i];
                tones[i] = (tones[i] + 1.8 * delta).clamp(0., 1.);
                change = change.max(delta.abs());
            }
            if change < 0.001 {
                break;
            }
        }
        for &i in joins {
            let c = colors.at(f64::from(tones[i]));
            pixels[i] = [c.r, c.g, c.b, c.a];
        }
    }

    /// Unpremultiplied image with transparent paper for PNG export.
    pub fn rgba(&self, colors: WidthColors) -> Vec<u8> {
        let mut pixels = vec![0; self.field.coverage.len() * 4];
        for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let coverage = self.field.coverage[i];
            if coverage > 0. {
                let c = self.color_at(i, colors);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "coverage is between zero and one"
                )]
                let alpha = (f32::from(c.a) * coverage).round() as u8;
                *pixel = [c.r, c.g, c.b, alpha];
            }
        }
        pixels
    }

    /// Whether the requested location is inside ink, including ambiguous joins.
    pub fn covers(&self, p: Point) -> bool {
        self.field
            .cell_of(p)
            .is_some_and(|(x, y)| self.field.coverage[y * self.field.width + x] > 0.)
    }

    /// Return the section used for the sampled cell, including at the edge of a taper.
    pub fn section_at(&self, p: Point) -> Option<Section> {
        let width = self.field.at(p)?;
        let f = &self.field;
        let (x, y) = f.cell_of(p)?;
        let center = f.origin + Vec2::new(x as f64 + 0.5, -(y as f64 + 0.5)) * f.cell;
        self.runs
            .iter()
            .flat_map(|run| &run.sections)
            .copied()
            .filter(|s| f64::from(narrow(s.width())) == width)
            .min_by(|a, b| a.distance2(center).total_cmp(&b.distance2(center)))
    }

    /// Centerlines in design coordinates.
    pub fn centerlines(&self) -> BezPath {
        let mut path = BezPath::new();
        for run in &self.runs {
            path.move_to(run.ends[0].eval(0.5));
            for section in &run.sections[1..run.sections.len() - 1] {
                path.line_to(section.center());
            }
            path.line_to(run.ends[1].eval(0.5));
        }
        path
    }

    /// End caps for the centerlines bordering an unpaired join or terminal.
    /// A contour seam on a continuous bowl doesn't end the measurement.
    pub fn end_caps(&self) -> BezPath {
        let mut path = BezPath::new();
        for run in &self.runs {
            let samples = &run.sections;
            let last = samples.len() - 1;
            for (cap, end, next) in [
                (run.ends[0], samples[0], samples[1]),
                (run.ends[1], samples[last], samples[last - 1]),
            ] {
                let across = end.b - end.a;
                let normal = Vec2::new(-across.y, across.x).normalize();
                let outward = normal.dot(end.center() - next.center()).signum();
                // Step just beyond paint_section's strip, along the centerline.
                let p = end.center() + normal * (outward * self.field.cell * 2.5);
                if self.covers(p) && self.field.at(p).is_none() {
                    path.move_to(cap.p0);
                    path.line_to(cap.p1);
                }
            }
        }
        path
    }

    /// Representative widths for canvas labels and the first entries of the agent report.
    /// Prefer opposing nodes, then long runs and include both stem and bar when measuring a closed bowl.
    pub fn samples(&self) -> Vec<Section> {
        let mut runs: Vec<_> = self.runs.iter().map(|run| &run.sections).collect();
        runs.sort_by_key(|r| std::cmp::Reverse(r.len()));
        let mut samples = Vec::<Section>::new();
        let mut add = |section: Section| {
            if samples.len() < 32
                && samples
                    .iter()
                    .all(|s| s.center().distance(section.center()) > self.field.cell * 3.)
            {
                samples.push(section);
            }
        };
        for section in &self.landmarks {
            add(*section);
        }
        for run in &runs {
            let mid = run[run.len() / 2];
            add(mid);
            // Choose the most nearly perpendicular section to the first sample.
            let axis = (mid.b - mid.a).normalize();
            let parallel = |s: &Section| axis.dot((s.b - s.a).normalize()).abs();
            if let Some(other) = run
                .iter()
                .min_by(|a, b| parallel(a).total_cmp(&parallel(b)))
                && parallel(other) < 0.1
            {
                add(*other);
            }
        }
        for quarter in [1, 3] {
            for run in &runs {
                let candidate = run[run.len() * quarter / 4];
                if candidate.width().round() != run[run.len() / 2].width().round() {
                    add(candidate);
                }
            }
        }
        samples
    }

    /// Bounded positional evidence for agents and the command line.
    pub fn report(&self) -> Value {
        self.report_at(None)
    }

    /// Include a probe at the same design coordinates as an editor hover.
    pub fn report_at(&self, at: Option<[f64; 2]>) -> Value {
        let samples = self.samples();
        let f = &self.field;
        let unpaired = f
            .coverage
            .iter()
            .zip(&f.thickness)
            .filter(|(c, w)| **c > 0. && **w == 0.)
            .count();
        let mut report = json!({"mode":self.mode, "units":"font_units","origin":[f.origin.x,f.origin.y],"cell":f.cell,"reference":f.reference,
          "stats":f.stats(),"unpaired_cells":unpaired,"sections":samples.into_iter().map(Section::sample).collect::<Vec<_>>()});
        if let Some([x, y]) = at {
            let p = Point::new(x, y);
            let mut probe = if let Some(section) = self.section_at(p) {
                section.sample()
            } else {
                json!({"width":f.at(p)})
            };
            probe["kind"] = json!("probe");
            probe["at"] = json!([x, y]);
            probe["status"] = json!(if !self.covers(p) {
                "outside"
            } else if f.at(p).is_some() {
                "measured"
            } else {
                "unpaired"
            });
            report["probe"] = probe;
        }
        report
    }
}

fn tangent(seg: PathSeg, t: f64) -> Vec2 {
    match seg {
        PathSeg::Line(l) => l.p1 - l.p0,
        PathSeg::Quad(q) => q.deriv().eval(t).to_vec2(),
        PathSeg::Cubic(c) => c.deriv().eval(t).to_vec2(),
    }
}

fn normal(seg: PathSeg, t: f64) -> Option<Vec2> {
    let v = tangent(seg, t);
    (v.hypot2() > 1e-16).then(|| Vec2::new(v.y, -v.x).normalize())
}

struct Edges<'a> {
    path: &'a BezPath,
    segments: Vec<(Rect, PathSeg, Contact)>,
    reach: f64,
    field: &'a ThicknessField,
    squared: &'a [f64],
}

impl Edges<'_> {
    // Always take the first intersection. Re-aim along the bisector of the two
    // normals so the width follows a taper instead of measuring along an axis.
    fn pair(&self, seg: PathSeg, source: Contact, t: f64) -> Option<(Section, PathSeg)> {
        let a = seg.eval(t);
        let mut initial = normal(seg, t)?;
        let step = initial * (self.field.cell * 0.1);
        let plus = self.path.contains(a + step);
        if plus == self.path.contains(a - step) {
            return None;
        }
        if !plus {
            initial = -initial;
        }
        let mut dir = initial;
        for _ in 0..8 {
            let line = Line::new(a, a + dir * self.reach);
            let mut nearest = None;
            let mut limit = 1.;
            for &(bounds, other, target) in &self.segments {
                let end = line.eval(limit);
                if bounds.x0 > a.x.max(end.x)
                    || bounds.x1 < a.x.min(end.x)
                    || bounds.y0 > a.y.max(end.y)
                    || bounds.y1 < a.y.min(end.y)
                {
                    continue;
                }
                for hit in other.intersect_line(line) {
                    if hit.line_t > 1e-7 && hit.line_t < limit {
                        limit = hit.line_t;
                        nearest = Some((
                            other,
                            Contact {
                                t: hit.segment_t,
                                ..target
                            },
                        ));
                    }
                }
            }
            let (other, target) = nearest?;
            let v = target.t;
            let mut n = normal(other, v)?;
            if n.dot(dir) < 0. {
                n = -n;
            }
            if initial.dot(n) < 0.6 {
                return None;
            }
            let bis = (initial + n).normalize();
            if (bis - dir).hypot() < 0.001 {
                // Reject corners, lengthwise cuts and hits on internal overlap edges.
                let b = other.eval(v);
                let width = a.distance(b);
                if initial.dot(n) < (30_f64.to_radians()).cos()
                    || width < self.field.cell * 0.5
                    || self.path.contains(b + dir * (self.field.cell * 0.1))
                {
                    return None;
                }
                let (x, y) = self.field.cell_of(a.midpoint(b))?;
                let clearance = self.squared[y * self.field.width + x].sqrt() * self.field.cell;
                if clearance + self.field.cell < width * 0.46 {
                    return None;
                }
                return Some((
                    Section {
                        a,
                        b,
                        contacts: [Contact { t, ..source }, target],
                        kind: "run_sample",
                    },
                    other,
                ));
            }
            dir = bis;
        }
        None
    }
}

// Samples sit inside grid cells. Extend a guide by at most one sample to the
// terminating node, keeping the other contact on its original opposing edge.
fn guide_end(end: Section, next: Section, segments: [PathSeg; 2], cell: f64) -> Line {
    let [a, b] = segments;
    let outward = end.center() - next.center();
    for (from, to, edge, opposite) in [(end.a, end.b, a, b), (end.b, end.a, b, a)] {
        for node in [edge.eval(0.), edge.eval(1.)] {
            let delta = node - from;
            if delta.hypot() > cell || delta.dot(outward) < 0. {
                continue;
            }
            let probe = Line::new(node, node + (to - from) * 2.);
            for hit in opposite.intersect_line(probe) {
                let other = opposite.eval(hit.segment_t);
                if other.distance(to) <= cell {
                    return Line::new(node, other);
                }
            }
        }
    }
    Line::new(end.a, end.b)
}

fn pair_edges(
    outline: &BezPath,
    bounds: Rect,
    field: &ThicknessField,
    squared: &[f64],
    cancel: &impl Fn() -> bool,
    landmarks: &mut Vec<Section>,
) -> Option<Vec<Run>> {
    let edges = Edges {
        path: outline,
        segments: outline
            .subpaths()
            .enumerate()
            .flat_map(|(contour, path)| {
                kurbo::segments(path.iter().copied())
                    .enumerate()
                    .map(move |(segment, s)| {
                        (
                            s.bounding_box(),
                            s,
                            Contact {
                                contour,
                                segment,
                                t: 0.,
                            },
                        )
                    })
            })
            .collect(),
        reach: bounds.width() + bounds.height(),
        field,
        squared,
    };
    let mut offsets = Vec::new();
    for (index, (_, _, contact)) in edges.segments.iter().enumerate() {
        if contact.segment == 0 {
            offsets.resize(contact.contour + 1, index);
        }
    }
    let mut runs = Vec::new();
    let mut current = Vec::<Section>::new();
    let finish = |run: &mut Vec<Section>, runs: &mut Vec<Run>| {
        if run.len() > 1 {
            let width = run[run.len() / 2].width();
            let travel: f64 = run
                .windows(2)
                .map(|p| p[0].center().distance(p[1].center()))
                .sum();
            // A tiny pair of opposing bevels at a junction is not a diagonal stem.
            if travel >= width * 0.24 {
                let end = |sample: Section, next: Section| {
                    let segments = sample
                        .contacts
                        .map(|c| edges.segments[offsets[c.contour] + c.segment].1);
                    guide_end(sample, next, segments, field.cell)
                };
                let last = run.len() - 1;
                runs.push(Run {
                    ends: [end(run[0], run[1]), end(run[last], run[last - 1])],
                    sections: std::mem::take(run),
                });
            }
        }
        run.clear();
    };
    // Bound intersection work for pathological contours as well as bounding the grid.
    let mut budget = 64_000_000_usize.checked_div(edges.segments.len())?;
    let mut nearby = Vec::new();
    for &(_, seg, source) in &edges.segments {
        // Probe the actual node as well as the interior cell centers. Keep the
        // normal intersection for staggered nodes so the width stays truthful.
        budget = budget.checked_sub(2)?;
        if cancel() {
            return None;
        }
        if let Some((s, other)) = edges.pair(seg, source, 0.) {
            let tolerance = s.width() * 0.08;
            let gap = other
                .eval(0.)
                .distance(s.b)
                .min(other.eval(1.).distance(s.b));
            if gap < 1e-6 {
                landmarks.push(Section {
                    kind: "exact_nodes",
                    ..s
                });
            } else if gap <= tolerance {
                nearby.push(Section {
                    kind: "near_node",
                    ..s
                });
            }
        }
        // Bound adjacent sample spacing by the maximum derivative of the segment.
        let speed = match seg {
            PathSeg::Line(l) => l.p0.distance(l.p1),
            PathSeg::Quad(q) => 2. * q.p0.distance(q.p1).max(q.p1.distance(q.p2)),
            PathSeg::Cubic(c) => {
                3. * c
                    .p0
                    .distance(c.p1)
                    .max(c.p1.distance(c.p2))
                    .max(c.p2.distance(c.p3))
            }
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "finite segment length in grid cells"
        )]
        let steps = (speed / field.cell).ceil() as usize;
        budget = budget.checked_sub(steps)?;
        for i in 0..steps {
            if i % 32 == 0 && cancel() {
                return None;
            }
            let next = edges.pair(seg, source, (i as f64 + 0.5) / steps as f64);
            if let Some((s, _)) = next {
                if current.last().is_some_and(|p| {
                    p.a.distance(s.a) > field.cell * 2. || p.b.distance(s.b) > field.cell * 5.
                }) {
                    finish(&mut current, &mut runs);
                }
                current.push(s);
            } else {
                finish(&mut current, &mut runs);
            }
        }
    }
    finish(&mut current, &mut runs);
    landmarks.extend(nearby);
    Some(runs)
}

// Project each section into a narrow strip of cells. Keep only the closest
// section and leave covered cells without a reliable pair neutral.
fn paint_section(grid: &Grid, field: &mut ThicknessField, nearest: &mut [f32], section: Section) {
    let width = section.width();
    let step = (section.b - section.a) * (grid.cell / width);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded by the grid diagonal"
    )]
    let steps = (width / grid.cell).round() as usize;
    for j_step in 0..=steps {
        let p = section.a + step * j_step as f64;
        if let Some((x, y)) = field.cell_of(p) {
            for j in grid.rows_near(y, 1) {
                for i in grid.columns_near(x, 1) {
                    let k = j * grid.width + i;
                    if field.coverage[k] <= 0. {
                        continue;
                    }
                    let d = narrow(section.distance2(grid.center(i, j)));
                    if d < nearest[k] && f64::from(d) <= 2.0 * grid.cell.powi(2) {
                        nearest[k] = d;
                        field.thickness[k] = narrow(width);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn width(svg: &str) -> WidthMap {
        WidthScale::for_em(1024.)
            .measure(&BezPath::from_svg(svg).unwrap(), Measurement::default())
            .unwrap()
    }

    #[test]
    fn opposing_nodes_precede_run_midpoints_without_skewing_width() {
        for y in [100, 105] {
            let map = width(&format!("M0 0H100V100V400H0V{y}Z"));
            let first = map.samples()[0];
            let report = map.report_at(Some([50., 100.]));
            let sample = &report["sections"][0];
            assert_eq!(
                sample["kind"],
                if y == 100 { "exact_nodes" } else { "near_node" }
            );
            assert_eq!(sample["contacts"][0]["t"], 0.);
            assert_eq!(report["probe"]["kind"], "probe");
            assert!(
                report["sections"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["kind"] == "run_sample")
            );
            assert_eq!(first.a.y, first.b.y);
            assert_eq!(first.width(), 100.);
            assert!([100., f64::from(y)].contains(&first.a.y));
        }
    }

    #[test]
    fn crossing_keeps_arms_and_leaves_the_middle_unpaired() {
        let path = BezPath::from_svg("M310 80V330H60V430H310V680H410V430H660V330H410V80Z").unwrap();
        let scale = WidthScale::for_em(1024.);
        let map = scale.measure(&path, Measurement::default()).unwrap();
        for p in [Point::new(360., 570.), Point::new(170., 380.)] {
            assert_eq!(map.field.at(p), Some(100.));
            assert!((map.section_at(p).unwrap().width() - 100.).abs() < 1e-6);
        }
        let center = Point::new(360., 380.);
        assert_eq!(map.field.at(center), None);
        assert!(map.section_at(center).is_none());
        let probe = &map.report_at(Some([360., 380.]))["probe"];
        assert_eq!(probe["status"], "unpaired");
        assert!(probe["width"].is_null());
        assert_eq!(
            map.report_at(Some([50., 80.]))["probe"]["status"],
            "outside"
        );
        assert!(map.report()["unpaired_cells"].as_u64().unwrap() > 0);
        let ink = scale.measure(&path, Measurement::InkThickness).unwrap();
        assert!((ink.field.at(center).unwrap() - 100. * 2_f64.sqrt()).abs() < 1.);
    }

    #[test]
    fn guides_reach_the_exact_corners_of_a_beveled_join() {
        let map = width("M0 0V752L16 768H360V676H108L100 668V0Z");
        for (node, opposite) in [((100., 668.), (0., 668.)), ((108., 676.), (108., 768.))] {
            let cap = Line::new(node, opposite);
            let center = cap.eval(0.5);
            let nearby: Vec<_> = map
                .end_caps()
                .segments()
                .filter(|s| s.eval(0.5).distance(center) < 4.)
                .collect();
            assert!(!nearby.is_empty());
            for line in nearby {
                assert!(line.eval(0.5).distance(center) < 1e-6, "{line:?}");
                assert!(
                    line.eval(0.)
                        .distance(node.into())
                        .min(line.eval(1.).distance(node.into()))
                        < 1e-6
                );
            }
            assert!(
                map.centerlines()
                    .segments()
                    .any(|s| s.eval(0.).distance(center) < 1e-6
                        || s.eval(1.).distance(center) < 1e-6)
            );
        }
    }

    #[test]
    fn guided_color_connects_a_bar_to_a_stem_without_inventing_widths() {
        let map = width("M0 0V768H100V456H480V768H580V0H480V368H100V0Z");
        let colors = crate::ui::theme::load_theme("dark-gray")
            .unwrap()
            .width_colors();
        let pixels = map.guided_pixels(colors);
        let pixel = |p| {
            let (x, y) = map.field.cell_of(p).unwrap();
            pixels[y * map.field.width + x]
        };
        let join = Point::new(75., 412.);
        let stem = pixel(Point::new(50., 240.));
        let bar = pixel(Point::new(320., 412.));
        let blend = pixel(join);
        assert!(stem[1] > blend[1] && blend[1] > bar[1]);
        assert_eq!(map.field.at(join), None);
        assert_eq!(pixel(Point::new(320., 200.))[3], 0);
        // Both shoulders of the stem and the end of the bar stop at the join.
        for end in [(50., 368.), (50., 456.), (100., 412.)] {
            assert!(
                map.end_caps()
                    .segments()
                    .any(|s| s.eval(0.5).distance(end.into()) <= map.field.cell)
            );
        }
        for (i, &w) in map.field.thickness.iter().enumerate() {
            if w > 0. {
                let c = map.color_at(i, colors);
                assert_eq!(pixels[i], [c.r, c.g, c.b, c.a]);
            }
        }
    }

    #[test]
    fn disconnected_unpaired_ink_cannot_borrow_color_from_a_stem() {
        let map = width("M0 0V600H100V0Z M220 100C220 166 120 166 120 100C120 34 220 34 220 100Z");
        let colors = crate::ui::theme::load_theme("light")
            .unwrap()
            .width_colors();
        let p = Point::new(170., 100.);
        assert!(map.covers(p) && map.field.at(p).is_none());
        let (x, y) = map.field.cell_of(p).unwrap();
        let i = y * map.field.width + x;
        let c = map.color_at(i, colors);
        assert_eq!(map.guided_pixels(colors)[i], [c.r, c.g, c.b, c.a]);
    }

    #[test]
    fn hatch_marks_only_unpaired_ink_in_the_export() {
        let map = width("M310 80V330H60V430H310V680H410V430H660V330H410V80Z");
        let colors = crate::ui::theme::load_theme("gray").unwrap().width_colors();
        let rgba = map.rgba(colors);
        let mut ground = false;
        let mut line = false;
        for (i, pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
            let width = map.field.thickness[i];
            if map.field.coverage[i] == 0. {
                assert_eq!(pixel[3], 0);
            } else if width > 0. {
                let measured = colors.at(map.field.ramp(f64::from(width)));
                assert_eq!(pixel[..3], [measured.r, measured.g, measured.b]);
            } else {
                let c = map.color_at(i, colors);
                assert_eq!(pixel[..3], [c.r, c.g, c.b]);
                ground |= c == colors.unpaired;
                line |= c == colors.hatch;
            }
        }
        assert!(ground && line);
    }

    #[test]
    fn crossbar_and_stem_measure_across_the_stroke_in_either_winding() {
        let map = width("M0 0V768H100V456H480V768H580V0H480V368H100V0Z");
        assert_eq!(map.field.at(Point::new(50., 240.)), Some(100.));
        assert_eq!(map.field.at(Point::new(320., 412.)), Some(88.));
        let reverse = width("M0 0H100V768H0Z");
        assert_eq!(reverse.field.at(Point::new(50., 400.)), Some(100.));
        assert_eq!(map.field.reference, reverse.field.reference);
        assert_eq!(map.report()["mode"], "stroke_width");
    }

    #[test]
    fn curves_and_diagonals_have_local_sections_without_bridging_counters() {
        let map = width(
            "M300 0C466 0 600 134 600 300C600 466 466 600 300 600C134 600 0 466 0 300C0 134 134 0 300 0Z
             M300 80C190 80 100 179 100 300C100 421 190 520 300 520C410 520 500 421 500 300C500 179 410 80 300 80Z",
        );
        assert!((map.field.at(Point::new(550., 300.)).unwrap() - 100.).abs() < 0.1);
        assert!((map.field.at(Point::new(300., 560.)).unwrap() - 80.).abs() < 0.1);
        assert_eq!(map.field.at(Point::new(300., 300.)), None);
        assert!(map.end_caps().is_empty(), "continuous bowl has no end caps");
        let diagonal = width("M0 0L400 400L450 350L50 -50Z");
        assert!(
            (diagonal.field.at(Point::new(225., 175.)).unwrap() - 50. * 2_f64.sqrt()).abs() < 0.1
        );
        assert!(
            diagonal.report()["sections"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["stroke_direction"] == "oblique")
        );
    }

    #[test]
    fn beveled_joins_do_not_report_false_stems() {
        let map = width(
            "M0 230L10 220H210L220 210V10L230 0H290L300 10V210L310 220H510L520 230V290L510 300H310L300 310V510L290 520H230L220 510V310L210 300H10L0 290Z",
        );
        assert!(map.section_at(Point::new(260., 260.)).is_none());
        assert_eq!(map.field.at(Point::new(260., 450.)), Some(80.));
    }
}
