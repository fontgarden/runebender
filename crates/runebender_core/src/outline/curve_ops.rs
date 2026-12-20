// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pure cubic-handle editing geometry: harmonize, Tunni balance, and handle optimization.
//!
//! Formulas are pure design-space geometry in font units with no font-model or analysis
//! dependencies, so both canonical layer cleanup (`font`) and curve diagnostics (`analysis`)
//! can share them without layering back-edges.

use kurbo::{Point, Vec2};

use crate::outline::glyph_paths::round_units;

/// 2D cross product `u × v = u.x·v.y − u.y·v.x`.
fn cross(u: Vec2, v: Vec2) -> f64 {
    u.x * v.y - u.y * v.x
}

/// Binary popcount of a non-negative integer value.
fn popcount(value: i64) -> u32 {
    u64::try_from(value).map_or(0, u64::count_ones)
}

/// Infinite-line intersection of line `(a, b)` with line `(c, d)`, or `None` if parallel.
fn line_intersect(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let r = b - a;
    let s = d - c;
    let denom = cross(r, s);
    if denom.abs() < 1e-9 {
        return None;
    }
    let t = cross(c - a, s) / denom;
    Some(a + r * t)
}

/// Harmonize a smooth on-curve `node`.
///
/// The incoming handles are `a1` and `a2`, with `a2` adjacent to the node;
/// the outgoing handles are `b1` and `b2`, with `b1` adjacent.
/// The result is the new positions of the two adjacent handles that make the join
/// curvature-continuous (G2) while the on-curve point stays fixed.
/// This is what `SuperTool` and Curvatura do.
/// Returns `None` for degenerate configurations.
pub fn harmonize(
    a1: Point,
    a2: Point,
    node: Point,
    b1: Point,
    b2: Point,
) -> Option<(Point, Point)> {
    let d = line_intersect(a1, a2, b1, b2)?;
    let p0 = (a2 - a1).hypot() / (d - a2).hypot();
    let p1 = (b1 - d).hypot() / (b2 - b1).hypot();
    let r = (p0 * p1).sqrt();
    if !r.is_finite() {
        return None;
    }
    let t = r / (r + 1.0);
    let new_node = a2.lerp(b1, t);
    let fixup = node - new_node;
    Some((a2 + fixup, b1 + fixup))
}

/// Balance a cubic segment's handles.
///
/// The Tunni point is the intersection of the two handle lines.
/// Both handles move to the same fractional distance toward it, keeping their directions
/// and the on-curve endpoints.
/// This is Tunni balancing.
/// Returns the new `(p1, p2)`, or `None` at inflections and degenerate segments.
pub fn balance(p0: Point, p1: Point, p2: Point, p3: Point) -> Option<(Point, Point)> {
    let s = line_intersect(p0, p1, p3, p2)?;
    // On an S curve the handle lines meet behind a handle.
    // A move toward that point would turn the handle around, so the segment is left alone.
    if (s - p0).dot(p1 - p0) <= 0.0 || (s - p3).dot(p2 - p3) <= 0.0 {
        return None;
    }
    let sd = (s - p0).hypot();
    let ed = (s - p3).hypot();
    if sd <= 1e-9 || ed <= 1e-9 {
        return None;
    }
    let x = (p1 - p0).hypot() / sd;
    let y = (p2 - p3).hypot() / ed;
    if (x > 1.0 && y > 1.0) || (x < 0.01 && y < 0.01) {
        return None;
    }
    let avg = (x + y) / 2.0;
    Some((p0.lerp(s, avg), p3.lerp(s, avg)))
}

/// Round a point to the nearest even integer on both axes.
fn round_even(p: Point) -> Point {
    Point::new((p.x / 2.0).round() * 2.0, (p.y / 2.0).round() * 2.0)
}

fn round_even_scalar(v: f64) -> i64 {
    round_units((v / 2.0).round() * 2.0)
}

/// Even integers within `w` of `center` (center should already be even).
fn even_range(center: i64, w: i64) -> Vec<i64> {
    let mut out = Vec::new();
    let mut d = -w;
    while d <= w {
        out.push(center + d);
        d += 2;
    }
    out
}

/// Signed curvature at a cubic's start (`t=0`), closed form.
/// `p3` is unused.
pub fn curvature_start(p0: Point, p1: Point, p2: Point, _p3: Point) -> f64 {
    let h = p1 - p0;
    let len = h.hypot();
    if len < 1e-9 {
        return 0.0;
    }
    (2.0 / 3.0) * cross(h, p2 - p0) / (len * len * len)
}

/// Signed curvature at a cubic's end (`t=1`), closed form.
/// `p0` is unused.
pub fn curvature_end(_p0: Point, p1: Point, p2: Point, p3: Point) -> f64 {
    let h = p3 - p2;
    let len = h.hypot();
    if len < 1e-9 {
        return 0.0;
    }
    (2.0 / 3.0) * cross(h, p1 - p2) / (len * len * len)
}

fn cubic_curvature(p0: Point, p1: Point, p2: Point, p3: Point, t: f64) -> f64 {
    let a = (p3 - p0) + (p1 - p2) * 3.0;
    let b = (p2 - p1) * 3.0 - (p1 - p0) * 3.0;
    let c = (p1 - p0) * 3.0;
    let d1 = a * (3.0 * t * t) + b * (2.0 * t) + c;
    let speed = d1.hypot();
    if speed < 1e-9 {
        return 0.0;
    }
    let d2 = a * (6.0 * t) + b * 2.0;
    cross(d1, d2) / (speed * speed * speed)
}

/// Variance of curvature sampled along a cubic; 0 for a circular arc.
fn curvature_variance(p0: Point, p1: Point, p2: Point, p3: Point) -> f64 {
    let n = 12;
    let ks: Vec<f64> = (0..=n)
        .map(|i| cubic_curvature(p0, p1, p2, p3, i as f64 / n as f64))
        .collect();
    let m = ks.iter().sum::<f64>() / ks.len() as f64;
    ks.iter().map(|k| (k - m) * (k - m)).sum::<f64>() / ks.len() as f64
}

/// One point for the optimizer.
#[derive(Debug, Clone, Copy)]
pub struct OptPoint {
    /// Position in design space.
    pub p: Point,
    /// Whether the point is on-curve; off-curve handles may move.
    pub on: bool,
    /// Whether an on-curve point is smooth; the optimizer keeps its tangent continuous.
    pub smooth: bool,
}

/// Optimize a closed cubic contour's handles.
///
/// The pass runs balance, then snaps each handle's length to the lowest-popcount even value
/// that does not worsen the local curvature or G2 beyond `tol`.
/// On-curve points never move.
/// Returns the new positions.
pub fn optimize_contour(pts: &[OptPoint], tol: f64) -> Vec<Point> {
    let n = pts.len();
    let mut q: Vec<Point> = pts.iter().map(|x| x.p).collect();
    let on: Vec<bool> = pts.iter().map(|x| x.on).collect();
    if n < 4 {
        return q;
    }
    // Even the handle tension (direction-preserving, so continuity/G1 is
    // never disturbed), then snap onto the grid toward clean popcounts.
    balance_all(&mut q, &on, n);
    for _ in 0..2 {
        snap_all(&mut q, &on, n, tol);
    }
    for (i, p) in q.iter_mut().enumerate() {
        if !on[i] {
            *p = round_even(*p);
        }
    }
    q
}

fn balance_all(q: &mut [Point], on: &[bool], n: usize) {
    for i in 0..n {
        let (b, c, d) = ((i + 1) % n, (i + 2) % n, (i + 3) % n);
        if !on[i] || on[b] || on[c] || !on[d] {
            continue;
        }
        if let Some((np1, np2)) = balance(q[i], q[b], q[c], q[d]) {
            q[b] = np1;
            q[c] = np2;
        }
    }
}

fn snap_all(q: &mut [Point], on: &[bool], n: usize, tol: f64) {
    for h in 0..n {
        if on[h] {
            continue;
        }
        let anchor = if on[(h + n - 1) % n] {
            q[(h + n - 1) % n]
        } else if on[(h + 1) % n] {
            q[(h + 1) % n]
        } else {
            continue;
        };
        let smooth_pos = q[h];
        let d = smooth_pos - anchor;
        // A handle that runs horizontally/vertically from its node sits at an
        // extremum: pin the perpendicular coordinate to the node so the two
        // handles stay collinear (flat tangent) and on-grid. Only the along-axis
        // length is free to snap. Diagonal handles snap on both axes.
        let lock_x = d.x.abs() < 0.5;
        let lock_y = d.y.abs() < 0.5;
        let ax = round_units(anchor.x);
        let ay = round_units(anchor.y);
        let base_x = if lock_x {
            ax
        } else {
            round_even_scalar(smooth_pos.x)
        };
        let base_y = if lock_y {
            ay
        } else {
            round_even_scalar(smooth_pos.y)
        };
        q[h] = Point::new(base_x as f64, base_y as f64);
        let base = local_cost(q, on, n, h);
        // Candidates: even values on the free axes only, ordered by the
        // popcount of the delta from the anchor (prefers 8s / powers of two),
        // then by closeness to the smooth position.
        let w = 8;
        let xs = if lock_x {
            vec![ax]
        } else {
            even_range(base_x, w)
        };
        let ys = if lock_y {
            vec![ay]
        } else {
            even_range(base_y, w)
        };
        let mut cands: Vec<(i64, i64)> = Vec::new();
        for &x in &xs {
            for &y in &ys {
                cands.push((x, y));
            }
        }
        cands.sort_by(|a, b| {
            let pa = popcount((a.0 - ax).abs()) + popcount((a.1 - ay).abs());
            let pb = popcount((b.0 - ax).abs()) + popcount((b.1 - ay).abs());
            let da = (a.0 as f64 - smooth_pos.x).hypot(a.1 as f64 - smooth_pos.y);
            let db = (b.0 as f64 - smooth_pos.x).hypot(b.1 as f64 - smooth_pos.y);
            pa.cmp(&pb).then(da.total_cmp(&db))
        });
        let mut best = Point::new(base_x as f64, base_y as f64);
        for (x, y) in cands {
            q[h] = Point::new(x as f64, y as f64);
            if local_cost(q, on, n, h) <= base * (1.0 + tol) + 1e-9 {
                best = q[h];
                break;
            }
        }
        q[h] = best;
    }
}

/// Local curvature cost around off-curve handle `h`: variance of its segment
/// plus a heavier G2-mismatch penalty at that segment's two joins.
fn local_cost(q: &[Point], on: &[bool], n: usize, h: usize) -> f64 {
    let s0 = if on[(h + n - 1) % n] {
        (h + n - 1) % n
    } else if on[(h + n - 2) % n] {
        (h + n - 2) % n
    } else {
        return 0.0;
    };
    let (s1, s2, s3) = ((s0 + 1) % n, (s0 + 2) % n, (s0 + 3) % n);
    if !on[s0] || on[s1] || on[s2] || !on[s3] {
        return 0.0;
    }
    let seg = [q[s0], q[s1], q[s2], q[s3]];
    let mut cost = curvature_variance(seg[0], seg[1], seg[2], seg[3]) * 1e6;
    // G2 with the previous segment (ending at s0).
    let p0 = (s0 + n - 3) % n;
    if on[p0] && !on[(p0 + 1) % n] && !on[(p0 + 2) % n] {
        let ke = curvature_end(q[p0], q[(p0 + 1) % n], q[(p0 + 2) % n], seg[0]);
        cost += (ke - curvature_start(seg[0], seg[1], seg[2], seg[3])).abs() * 1e5;
    }
    // G2 with the next segment (starting at s3).
    let ne = (s3 + 3) % n;
    if on[ne] && !on[(s3 + 1) % n] && !on[(s3 + 2) % n] {
        let ks = curvature_start(q[s3], q[(s3 + 1) % n], q[(s3 + 2) % n], q[ne]);
        cost += (curvature_end(seg[0], seg[1], seg[2], seg[3]) - ks).abs() * 1e5;
    }
    cost
}

/// Reshape a cubic Bézier segment by dragging its curve point at parameter `t` by `delta`.
///
/// The endpoints `p0` and `p3` stay fixed while `c1` and `c2` shift using the exact
/// minimum-norm least-squares distribution weighted by the cubic Bernstein basis polynomials
/// `3(1 - t)^2 t` and `3(1 - t) t^2`.
/// For any `t` in `0.05..=0.95`, the reshaped curve passes through `eval(t) + delta`.
/// Parameters outside `0.05..=0.95` are clamped to keep handle motion bounded, and non-finite
/// inputs return `(c1, c2)` unchanged.
pub fn reshape_cubic_segment(
    p0: Point,
    c1: Point,
    c2: Point,
    p3: Point,
    t: f64,
    delta: Vec2,
) -> (Point, Point) {
    if !t.is_finite()
        || !p0.x.is_finite()
        || !p0.y.is_finite()
        || !c1.x.is_finite()
        || !c1.y.is_finite()
        || !c2.x.is_finite()
        || !c2.y.is_finite()
        || !p3.x.is_finite()
        || !p3.y.is_finite()
        || !delta.x.is_finite()
        || !delta.y.is_finite()
    {
        return (c1, c2);
    }
    let t = t.clamp(0.05, 0.95);
    let u = 1.0 - t;
    let b1 = 3.0 * u * u * t;
    let b2 = 3.0 * u * t * t;
    let denom = b1 * b1 + b2 * b2;
    (c1 + delta * (b1 / denom), c2 + delta * (b2 / denom))
}

/// Adjust both off-curve handles of a cubic segment by dragging its Tunni line (`c2 - c1`).
///
/// Both handles slide proportionally along their existing tangent rays (`c1 - p0` and `c2 - p3`)
/// according to the projection of `delta` perpendicular to the Tunni line.
/// Each handle length is clamped to `[0.01 * max_len, 1.5 * max_len]` so handles never invert
/// past their on-curve anchors.
/// Degenerate, S-curve, or non-finite inputs return `(c1, c2)` unchanged.
pub fn drag_tunni_line(p0: Point, c1: Point, c2: Point, p3: Point, delta: Vec2) -> (Point, Point) {
    if !p0.x.is_finite()
        || !p0.y.is_finite()
        || !c1.x.is_finite()
        || !c1.y.is_finite()
        || !c2.x.is_finite()
        || !c2.y.is_finite()
        || !p3.x.is_finite()
        || !p3.y.is_finite()
        || !delta.x.is_finite()
        || !delta.y.is_finite()
    {
        return (c1, c2);
    }
    let v1 = c1 - p0;
    let v2 = c2 - p3;
    let len1 = v1.hypot();
    let len2 = v2.hypot();
    if len1 < 1e-9 || len2 < 1e-9 {
        return (c1, c2);
    }
    let u1 = v1 / len1;
    let u2 = v2 / len2;

    let tunni = c2 - c1;
    let tunni_len = tunni.hypot();
    if tunni_len < 1e-9 {
        return (c1, c2);
    }
    let mut normal = Vec2::new(-tunni.y, tunni.x) / tunni_len;

    if let Some(apex) = line_intersect(p0, c1, p3, c2)
        && (apex - p0).dot(u1) > 1e-9
        && (apex - p3).dot(u2) > 1e-9
    {
        let r1 = apex - p0;
        let r2 = apex - p3;
        let max1 = r1.hypot();
        let max2 = r2.hypot();
        let outward = r1 + r2;
        if outward.dot(normal) < 0.0 {
            normal = -normal;
        }
        let h = 0.5 * outward.dot(normal);
        if h <= 1e-6 {
            return (c1, c2);
        }
        let perp = delta.dot(normal);
        if perp.abs() < 1e-12 {
            return (c1, c2);
        }
        let df = perp / h;
        let new_len1 = (len1 + df * max1).clamp(0.01 * max1, 1.5 * max1);
        let new_len2 = (len2 + df * max2).clamp(0.01 * max2, 1.5 * max2);
        return (p0 + u1 * new_len1, p3 + u2 * new_len2);
    }

    // Parallel or diverging handles have no forward apex: use chord-bounded handle travel.
    let outward = u1 + u2;
    if outward.hypot() < 1e-6 {
        return (c1, c2);
    }
    if outward.dot(normal) < 0.0 {
        normal = -normal;
    }
    let avg_proj = 0.5 * outward.dot(normal);
    if avg_proj <= 1e-6 {
        return (c1, c2);
    }
    let perp = delta.dot(normal);
    if perp.abs() < 1e-12 {
        return (c1, c2);
    }
    let max_len = (p3 - p0).hypot().max(len1).max(len2);
    let d_len = perp / avg_proj;
    let new_len1 = (len1 + d_len).clamp(0.01 * max_len, 1.5 * max_len);
    let new_len2 = (len2 + d_len).clamp(0.01 * max_len, 1.5 * max_len);
    (p0 + u1 * new_len1, p3 + u2 * new_len2)
}

#[cfg(test)]
mod tests {
    use kurbo::{CubicBez, ParamCurve as _};

    use super::*;

    #[test]
    fn popcount_and_grid() {
        assert_eq!(popcount(128), 1);
        assert_eq!(popcount(192), 2);
        assert_eq!(popcount(139), 4);
        let r = round_even(Point::new(103.2, 137.6));
        assert_eq!(r, Point::new(104.0, 138.0));
    }

    #[test]
    fn reshape_cubic_segment_moves_evaluated_point_by_exact_delta() {
        let p0 = Point::new(0.0, 0.0);
        let c1 = Point::new(40.0, 180.0);
        let c2 = Point::new(220.0, 260.0);
        let p3 = Point::new(300.0, 60.0);
        let original = CubicBez::new(p0, c1, c2, p3);
        let delta = Vec2::new(25.5, -18.25);

        for t in [0.05, 0.2, 0.5, 0.75, 0.95] {
            let (nc1, nc2) = reshape_cubic_segment(p0, c1, c2, p3, t, delta);
            let reshaped = CubicBez::new(p0, nc1, nc2, p3);
            let actual = reshaped.eval(t) - original.eval(t);
            let err = (actual - delta).hypot();
            assert!(
                err < 1e-6,
                "t={t}: expected exact delta {delta:?}, got {actual:?} (err={err})"
            );
        }

        // Midpoint drag moves both handles equally; near-start drag favors c1.
        let (mid1, mid2) = reshape_cubic_segment(p0, c1, c2, p3, 0.5, delta);
        assert!(((mid1 - c1) - (mid2 - c2)).hypot() < 1e-9);
        let (near1, near2) = reshape_cubic_segment(p0, c1, c2, p3, 0.2, delta);
        assert!((near1 - c1).hypot() > (near2 - c2).hypot());
    }

    #[test]
    fn drag_tunni_line_preserves_tangents_and_adjusts_tension_symmetrically() {
        // Asymmetric ellipse quadrant with max handle lengths 200 and 100.
        let p0 = Point::new(0.0, 100.0);
        let c1 = Point::new(110.0, 100.0);
        let c2 = Point::new(200.0, 55.0);
        let p3 = Point::new(200.0, 0.0);
        let angle = |v: Vec2| v.y.atan2(v.x);
        let angle1 = angle(c1 - p0);
        let angle2 = angle(c2 - p3);

        // Drag outward along the Tunni normal: both handle fractions increase identically.
        let (nc1, nc2) = drag_tunni_line(p0, c1, c2, p3, Vec2::new(10.0, 20.0));
        assert!((angle(nc1 - p0) - angle1).abs() < 1e-12);
        assert!((angle(nc2 - p3) - angle2).abs() < 1e-12);
        let f1 = (nc1 - p0).hypot() / 200.0;
        let f2 = (nc2 - p3).hypot() / 100.0;
        assert!((f1 - 0.8).abs() < 1e-9, "expected f1=0.8, got {f1}");
        assert!((f2 - 0.8).abs() < 1e-9, "expected f2=0.8, got {f2}");

        // Reversing winding direction produces the exact same outward handles.
        let (rev_c2, rev_c1) = drag_tunni_line(p3, c2, c1, p0, Vec2::new(10.0, 20.0));
        assert!((rev_c1 - nc1).hypot() < 1e-9);
        assert!((rev_c2 - nc2).hypot() < 1e-9);

        // Dragging parallel to the Tunni line leaves handles unchanged.
        let (same1, same2) = drag_tunni_line(p0, c1, c2, p3, Vec2::new(90.0, -45.0));
        assert_eq!((same1, same2), (c1, c2));

        // Extreme inward and outward drags clamp safely to [0.01 * max_len, 1.5 * max_len].
        let (min1, min2) = drag_tunni_line(p0, c1, c2, p3, Vec2::new(-500.0, -500.0));
        assert!(((min1 - p0).hypot() - 2.0).abs() < 1e-9);
        assert!(((min2 - p3).hypot() - 1.0).abs() < 1e-9);
        assert!((min1 - p0).dot(c1 - p0) > 0.0);
        assert!((min2 - p3).dot(c2 - p3) > 0.0);

        let (max1, max2) = drag_tunni_line(p0, c1, c2, p3, Vec2::new(500.0, 500.0));
        assert!(((max1 - p0).hypot() - 300.0).abs() < 1e-9);
        assert!(((max2 - p3).hypot() - 150.0).abs() < 1e-9);

        // Parallel handles (arch) also preserve tangents and shift symmetrically.
        let ap0 = Point::new(0.0, 0.0);
        let ac1 = Point::new(0.0, 100.0);
        let ac2 = Point::new(200.0, 100.0);
        let ap3 = Point::new(200.0, 0.0);
        let (na1, na2) = drag_tunni_line(ap0, ac1, ac2, ap3, Vec2::new(0.0, 25.0));
        assert!((na1 - Point::new(0.0, 125.0)).hypot() < 1e-9);
        assert!((na2 - Point::new(200.0, 125.0)).hypot() < 1e-9);
    }
}
