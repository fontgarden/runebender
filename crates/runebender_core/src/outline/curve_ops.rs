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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popcount_and_grid() {
        assert_eq!(popcount(128), 1);
        assert_eq!(popcount(192), 2);
        assert_eq!(popcount(139), 4);
        let r = round_even(Point::new(103.2, 137.6));
        assert_eq!(r, Point::new(104.0, 138.0));
    }
}
