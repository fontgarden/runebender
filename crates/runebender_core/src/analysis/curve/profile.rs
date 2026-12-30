// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Signed curvature in design space. Screen density and gain only affect the final comb.

use super::{CombSample, Cubic, cross};
use kurbo::{Point, Vec2, common::solve_quadratic};

const STEPS: usize = 32;
const STATIONS: usize = 2048;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Feature {
    pub kind: &'static str,
    pub contour: usize,
    pub segment: usize,
    pub t: f64,
    pub at: Point,
    pub kappa: Option<f64>,
}

/// One regular span. Keep both endpoints even when two spans share a node.
#[derive(Debug, Clone)]
struct Span {
    cubic: Cubic,
    bbox: kurbo::Rect,
    length: [f64; STEPS + 1],
    critical: Vec<f64>,
    features: Vec<Feature>,
}

/// Geometry shared by the canvas, proof renderer and glyph analysis.
#[derive(Debug, Default)]
pub struct CurvatureProfile {
    spans: Vec<Span>,
    pub(crate) features: Vec<Feature>,
}

// Isolate sign-changing roots on (0, 1) using the derivative's roots as
// monotonic partitions. Even-multiplicity roots do not change bend or give
// extrema. The largest polynomial here has degree five.
fn roots(coeffs: &[f64]) -> Vec<f64> {
    let Some(degree) = coeffs.iter().rposition(|c| *c != 0.) else {
        return vec![];
    };
    if degree <= 2 {
        return solve_quadratic(coeffs[0], coeffs[1], coeffs.get(2).copied().unwrap_or(0.))
            .into_iter()
            .filter(|&t| t > 0. && t < 1.)
            .collect();
    }
    let derivative: Vec<_> = (1..=degree).map(|i| i as f64 * coeffs[i]).collect();
    let mut cuts = roots(&derivative);
    cuts.sort_by(f64::total_cmp);
    cuts.push(1.);
    let eval = |t: f64| coeffs[..=degree].iter().rev().fold(0., |p, c| p * t + c);
    let mut start = 0.;
    let mut result = vec![];
    for end in cuts {
        let sign = eval(start).is_sign_negative();
        if sign != eval(end).is_sign_negative() {
            let (mut lo, mut hi) = (start, end);
            for _ in 0..42 {
                let mid = lo.midpoint(hi);
                if eval(mid).is_sign_negative() == sign {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let t = lo.midpoint(hi);
            if t > 1e-10 && t < 1. - 1e-10 {
                result.push(t);
            }
        }
        start = end;
    }
    result
}

impl Span {
    fn new(cubic: Cubic, mut record: impl FnMut(&'static str, f64, Option<f64>)) -> Option<Self> {
        // Velocity = a t² + b t + c. Curvature = N / D^(3/2) with
        // N = cross(velocity, acceleration) and D = speed squared.
        let a = ((cubic.p3 - cubic.p0) + (cubic.p1 - cubic.p2) * 3.) * 3.;
        let b = cubic.deriv2(0.);
        let c = cubic.deriv(0.);
        let n = [cross(c, b), 2. * cross(c, a), cross(b, a)];
        let d = [
            c.dot(c),
            2. * c.dot(b),
            b.dot(b) + 2. * c.dot(a),
            2. * a.dot(b),
            a.dot(a),
        ];
        // Check minima of speed before dividing. Never join the two sides of a cusp
        // or count an undefined endpoint as evidence of flatness.
        let floor = (a.hypot().max(b.hypot()).max(c.hypot()) * 1e-9).max(1e-9);
        for t in [0., 1.]
            .into_iter()
            .chain(roots(&[d[1], 2. * d[2], 3. * d[3], 4. * d[4]]))
        {
            let speed = cubic.deriv(t).hypot();
            if !speed.is_finite() || speed <= floor {
                record("unresolved", t, None);
                return None;
            }
        }
        if n.iter().all(|&x| x == 0.) {
            return None;
        }
        let mut critical = vec![];
        for t in [0., 1.] {
            record("endpoint", t, Some(cubic.curvature(t)));
        }
        for t in roots(&n) {
            if n[1] + 2. * n[2] * t != 0. {
                record("inflection", t, Some(0.));
                critical.push(t);
            }
        }
        // Regular extrema solve 2 N' D - 3 N D' = 0, even for peaks
        // narrower than the space between two visible teeth.
        let mut p = [0.; 6];
        for (i, x) in n.iter().enumerate() {
            for (j, y) in d.iter().enumerate() {
                if i + j > 0 {
                    p[i + j - 1] += (2. * i as f64 - 3. * j as f64) * x * y;
                }
            }
        }
        for t in roots(&p) {
            record("extremum", t, Some(cubic.curvature(t)));
            critical.push(t);
        }
        let mut length = [0.; STEPS + 1];
        let mut prev = cubic.p0;
        for i in 1..=STEPS {
            let pt = cubic.eval(i as f64 / STEPS as f64);
            length[i] = length[i - 1] + pt.distance(prev);
            prev = pt;
        }
        let min_x = cubic.p0.x.min(cubic.p1.x).min(cubic.p2.x).min(cubic.p3.x);
        let max_x = cubic.p0.x.max(cubic.p1.x).max(cubic.p2.x).max(cubic.p3.x);
        let min_y = cubic.p0.y.min(cubic.p1.y).min(cubic.p2.y).min(cubic.p3.y);
        let max_y = cubic.p0.y.max(cubic.p1.y).max(cubic.p2.y).max(cubic.p3.y);
        Some(Self {
            cubic,
            bbox: kurbo::Rect::new(min_x, min_y, max_x, max_y),
            length,
            critical,
            features: Vec::new(),
        })
    }

    fn len(&self) -> f64 {
        self.length[STEPS]
    }

    fn parameter(&self, distance: f64) -> f64 {
        let i = self
            .length
            .partition_point(|&s| s < distance)
            .clamp(1, STEPS);
        let fraction = (distance - self.length[i - 1]) / (self.length[i] - self.length[i - 1]);
        (i as f64 - 1. + fraction) / STEPS as f64
    }
}

impl CurvatureProfile {
    /// Analyze each direct curve, preserving contour and segment order.
    pub fn new(contours: &[Vec<Cubic>]) -> Self {
        let mut profile = Self::default();
        profile.update(contours);
        profile
    }

    /// Incrementally update the profile for `contours`, reusing previously solved spans for
    /// unchanged cubics so dragging one handle only re-solves the affected segments.
    pub fn update(&mut self, contours: &[Vec<Cubic>]) {
        let mut previous = std::mem::take(&mut self.spans);
        self.features.clear();
        for (contour, segments) in contours.iter().enumerate() {
            for (segment, &cubic) in segments.iter().enumerate() {
                if cubic.straight {
                    continue;
                }
                if let Some(pos) = previous.iter().position(|span| span.cubic == cubic) {
                    let mut span = previous.swap_remove(pos);
                    for feature in &mut span.features {
                        feature.contour = contour;
                        feature.segment = segment;
                    }
                    self.features.extend_from_slice(&span.features);
                    self.spans.push(span);
                    continue;
                }
                let mut span_features = Vec::new();
                if let Some(mut span) = Span::new(cubic, |kind, t, kappa| {
                    span_features.push(Feature {
                        kind,
                        contour,
                        segment,
                        t,
                        at: cubic.eval(t),
                        kappa,
                    });
                }) {
                    self.features.extend_from_slice(&span_features);
                    span.features = span_features;
                    self.spans.push(span);
                } else {
                    self.features.extend(span_features);
                }
            }
        }
    }

    pub(crate) fn peak(&self) -> Option<&Feature> {
        self.features
            .iter()
            .filter(|f| f.kappa.is_some())
            .max_by(|a, b| a.kappa.unwrap().abs().total_cmp(&b.kappa.unwrap().abs()))
    }

    /// Magnitude at the 90th percentile of curved arc length. Each station
    /// represents the same distance, regardless of how many nodes were placed.
    pub fn reference(&self) -> f64 {
        let total: f64 = self.spans.iter().map(Span::len).sum();
        if total <= 0. {
            return 0.;
        }
        let mut magnitudes = Vec::with_capacity(STATIONS);
        let mut start = 0.;
        let mut i = 0;
        for span in &self.spans {
            while i < STATIONS {
                let s = total * (i as f64 + 0.5) / STATIONS as f64 - start;
                if s >= span.len() {
                    break;
                }
                magnitudes.push(span.cubic.curvature(span.parameter(s)).abs());
                i += 1;
            }
            start += span.len();
        }
        let index = magnitudes.len() * 9 / 10;
        if magnitudes.is_empty() {
            return 0.;
        }
        *magnitudes.select_nth_unstable_by(index, f64::total_cmp).1
    }

    /// Draw at roughly ten logical pixels per tooth. Always include both sides
    /// of a join, inflections and extrema. Only display heights are compressed.
    pub fn comb(
        &self,
        zoom: f64,
        reference: f64,
        signed: bool,
        flipped: bool,
    ) -> Vec<Vec<CombSample>> {
        self.comb_in_rect(zoom, reference, signed, flipped, None)
    }

    /// Same as [`Self::comb`], skipping spans whose expanded control-polygon bounds do not
    /// intersect `visible` (in design space).
    pub fn comb_in_rect(
        &self,
        zoom: f64,
        reference: f64,
        signed: bool,
        flipped: bool,
        visible: Option<kurbo::Rect>,
    ) -> Vec<Vec<CombSample>> {
        if reference <= 0. || zoom <= 0. {
            return vec![];
        }
        let unit = if flipped { -20. } else { 20. } / zoom;
        // Max tooth height is `< 2 * |unit| = 40 / zoom`.
        let cull_rect = visible.map(|rect| rect.inflate(42.0 / zoom, 42.0 / zoom));
        self.spans
            .iter()
            .filter(|span| {
                cull_rect.is_none_or(|rect| {
                    span.bbox.x1 >= rect.x0
                        && span.bbox.x0 <= rect.x1
                        && span.bbox.y1 >= rect.y0
                        && span.bbox.y0 <= rect.y1
                })
            })
            .map(|span| {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "bounded screen spacing"
                )]
                let count = (span.len() * zoom / 10.).round().clamp(2., 256.) as usize;
                let mut ts = vec![0., 1.];
                ts.extend_from_slice(&span.critical);
                for i in 1..count {
                    let t = span.parameter(span.len() * i as f64 / count as f64);
                    if span
                        .critical
                        .iter()
                        .all(|&u| span.cubic.eval(u).distance(span.cubic.eval(t)) * zoom > 3.)
                    {
                        ts.push(t);
                    }
                }
                ts.sort_by(f64::total_cmp);
                ts.dedup_by(|a, b| (*a - *b).abs() < 1e-10);
                ts.into_iter()
                    .map(|t| {
                        let on = span.cubic.eval(t);
                        let kappa = span.cubic.curvature(t);
                        let ratio = kappa.abs() / reference;
                        let height = if ratio > 1. {
                            1. + (ratio - 1.).tanh()
                        } else {
                            ratio
                        };
                        let tangent = span.cubic.deriv(t).normalize();
                        let normal = Vec2::new(tangent.y, -tangent.x);
                        let side = if signed { kappa.signum() } else { 1. };
                        CombSample {
                            on,
                            outer: on + normal * (unit * height * side),
                            kappa,
                        }
                    })
                    .collect()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::curve::{GLevel, cubics_from_path, node_continuity};
    use kurbo::{BezPath, CubicBez, ParamCurve as _};

    fn contour(svg: &str) -> Vec<Cubic> {
        let path = BezPath::from_svg(svg).unwrap();
        let mut segments = cubics_from_path(&path, std::iter::empty());
        for segment in &mut segments {
            segment.start_smooth = true;
        }
        segments
    }

    #[test]
    fn core_o_reference_survives_eight_way_subdivision() {
        let mut curves = [
            contour("M320 0C179 0 64 157 64 350S179 700 320 700S576 543 576 350S461 0 320 0"),
            contour("M320 80C426 80 512 201 512 350S426 620 320 620S128 499 128 350S214 80 320 80"),
        ];
        let original = CurvatureProfile::new(&curves).reference();
        assert!((original / 0.0058268655 - 1.).abs() < 0.003, "{original}");
        let s = curves[0][0];
        let curve = CubicBez::new(s.p0, s.p1, s.p2, s.p3);
        curves[0].splice(
            0..1,
            (0..8).map(|i| {
                let c = curve.subsegment(f64::from(i) / 8. ..f64::from(i + 1) / 8.);
                Cubic {
                    p0: c.p0,
                    p1: c.p1,
                    p2: c.p2,
                    p3: c.p3,
                    ..s
                }
            }),
        );
        let split = CurvatureProfile::new(&curves).reference();
        assert!(
            (original / split - 1.).abs() < 0.001,
            "{original} vs {split}"
        );
    }

    #[test]
    fn critical_teeth_survive_low_zoom_and_preserve_raw_peak() {
        let profile = CurvatureProfile::new(&[contour("M0 0C10 0 -90 40 0 400")]);
        let peak = profile.peak().unwrap();
        assert!((peak.t - 0.039).abs() < 0.001);
        assert!((peak.kappa.unwrap().abs() - 4.5857).abs() < 0.001);
        let comb = profile.comb(0.05, profile.reference(), false, false);
        let tooth = comb[0].iter().find(|s| s.on == peak.at).unwrap();
        assert_eq!(Some(tooth.kappa), peak.kappa);
        assert!(tooth.on.distance(tooth.outer) * 0.05 <= 40. + 1e-9);
    }

    #[test]
    fn opposite_bends_keep_both_sides_of_a_join_and_the_inflections() {
        let curves = [contour(
            "M0 100C100 100 100 0 200 0C300 0 300 -100 400 -100",
        )];
        assert_eq!(node_continuity(&curves)[0].level, GLevel::G1);
        let profile = CurvatureProfile::new(&curves);
        assert_eq!(
            profile
                .features
                .iter()
                .filter(|f| f.kind == "inflection")
                .count(),
            2
        );
        for signed in [false, true] {
            let comb = profile.comb(1., profile.reference(), signed, false);
            let left = comb[0].last().unwrap();
            let right = comb[1][0];
            assert!(
                comb[0]
                    .iter()
                    .any(|s| s.on == Point::new(100., 50.) && s.on == s.outer)
            );
            assert_eq!(left.on, right.on);
            assert!(left.kappa > 0. && right.kappa < 0.);
            assert_eq!(left.outer != right.outer, signed);
        }
    }

    #[test]
    fn line_join_distinguishes_zero_curvature_from_a_stem_transition() {
        for (path, level) in [
            ("M0 0L100 0C200 0 300 0 400 100", GLevel::G2),
            ("M0 0L100 0C200 0 300 50 400 100", GLevel::G1Line),
            ("M0 0L100 0C100 0 300 0 400 100", GLevel::G1Line),
        ] {
            assert_eq!(node_continuity(&[contour(path)])[0].level, level);
        }
    }

    #[test]
    fn singular_spans_are_identified_and_never_drawn_through() {
        for path in ["M0 0C0 0 10 10 50 0", "M0 0C100 100 0 100 100 0"] {
            let profile = CurvatureProfile::new(&[contour(path)]);
            assert_eq!(profile.features[0].kind, "unresolved");
            assert!(profile.peak().is_none());
            assert!(profile.comb(1., 0.001, false, false).is_empty());
        }
    }
}
