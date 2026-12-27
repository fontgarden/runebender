# Drawing good paths

Follow clean typographic vector construction whenever drawing, tracing, auditing, or editing cubic Bézier outlines.
These rules combine standard font-editing path hygiene (extrema placement, the Magic Triangle, corner versus smooth points, and minimal node economy) with Runebender's curvature and grid checks.
A font's own `DESIGN.md` takes precedence when a typeface deliberately breaks a convention.

## 1. Keep points minimal

- Use the fewest on-curve points needed to describe the silhouette and counters accurately.
- Extra intermediate points cause lumpy edges, flat spots, hard-to-edit handles, and broken variable interpolation.
- Draw the idealized typographic stroke behind a scan or sketch rather than tracing paper grain, pixel stair-steps, or ink-bleed noise.

## 2. Place on-curve points at extrema

- Put on-curve points at the north, south, east, and west extremes (highest, lowest, leftmost, and rightmost apexes) of every curved bowl, arch, and counter.
- Lock handles at horizontal and vertical extrema strictly along the `0°` or `90°` axis (`dy = 0` at top and bottom extrema; `dx = 0` at left and right extrema).
- Place a non-extremum smooth point only where a curve genuinely inflects (such as an `S` or `s` spine or an ogee arch) so each cubic segment bends in a single clean direction wherever practical.

## 3. Distinguish smooth points from corner points

- Use a **Smooth point** only where two segments flow continuously in the same direction with collinear incoming and outgoing handles (`0°` tangent turn).
- Use a **Corner point** wherever strokes meet at a distinct angle, serif bracket, spur cut-in, or sharp concave V-crotch (for example, where the underside of a curled serif or bowl meets a vertical stem).
- Never force a smooth point across an abrupt concave junction or hairpin turn: locking handles collinear across a sharp reversal shoots one handle backward into the stroke and creates a self-overlapping twisted loop.

## 4. Draw straight stems and flat bases as single segments

- Represent a straight vertical stem, horizontal bar, straight inner counter wall, or flat baseline foot as a single line segment (or one subtle two-point tapered curve) from one transition to the next.
- Never split a straight or gently tapered stem wall into three or four wavy intermediate curve nodes.

## 5. Respect the Magic Triangle and handle parallelism

- Off-curve handles belong to the cubic segment between two on-curve nodes.
- **Magic Triangle rule**: on a single-sign curve arc, keep both handles strictly inside the virtual triangle formed by the two on-curve endpoints and the intersection of their tangent rays.
- Never let handles cross each other, overshoot the opposite tangent ray, collapse near zero length (`< 12%` of the segment chord), or point retrograde against the segment's travel direction.
- **Handle parallelism and tension**: keep the imaginary line connecting a segment's two handles roughly parallel to the chord connecting its two on-curve endpoints, typically spanning `30%–75%` of each tangent leg so curvature accelerates and decelerates evenly.
- Balance incoming and outgoing handle lengths across smooth joins to avoid sudden G2 curvature jumps unless the design calls for a deliberate tension accent.

## 6. Eliminate self-intersections, twisted loops, and stray pinholes

- Finished static contours must have zero self-intersections, zero backward-looping ear knots, zero duplicate stacked points, and zero degenerate zero-area segments.
- Maintain consistent contour winding (counter-clockwise outer contours and clockwise inner counters).
- When reviving a printed or photographic specimen, discard tiny accidental ink-bleed pinholes adjacent to deep notches unless they are deliberate decorative eyelets confirmed across related letters in the specimen.
