# Curve quality and stroke width

A stem can keep its width while the adjoining curve develops a bump.
Check how the outline turns, how far apart the edges are, and how the filled letter reads in a word.
Each question needs different evidence.

[Review a glyph](#review-a-glyph) · [Worked example](#one-handle-two-joins) · [Measurement rules](#how-to-read-the-overlays) · [Research](#what-other-editors-do) · [Recommendations](#what-to-change-next) · [Replay](#reproduce-the-results)

This study covers the Runebender working tree on 14 December 2026, including the pending comb and node-pair changes on top of `a3eee741`.
It uses the original [Core fixture](../../tests/fixtures/core/generate.py), a deliberately simple test font.
Use these measurements to check the tools.
Choose design targets from the family under review.

## Review a glyph

Start with the intended shape and the correct source.
For a new drawing, choose approved letters from the same master, script and style that share the construction.
For example, use the straight and round strokes of `H` and `O` to plan a Latin `D`, then judge its shoulder and joins separately.
For an existing drawing, record what must survive the edit, including deliberate corners, contrast, overshoot, terminals, counters and spacing.

| Question | Evidence to collect | What to do with it |
| --- | --- | --- |
| Does a smooth join change direction? | Incoming and outgoing tangents, smooth flag, filled proof | Inspect the handle alignment first. |
| Does a bowl flatten or bulge? | Signed curvature on both sides of the join and the comb along the whole arc | Check both ends of each affected segment and the distribution between them. |
| Does a stroke change weight? | Paired edge coordinates, direction and width at corresponding places | Compare verticals with verticals, bars with bars and diagonals normal to the stroke. |
| Is a join too dark? | Ink Thickness, nearby paired sections, countershape and a small filled proof | Judge the accumulation of ink separately from either incoming stroke. |
| Will the correction interpolate? | Matching point structure and proofs of intermediate locations | Inspect the path between masters, especially where handle lengths or directions change. |

### When drawing a new curve

Sketch the silhouette and counter together.
Place on-curve points at the extrema and transitions the design needs, following the family’s construction and master correspondence.
A missing width label is never a reason to insert a node.
For a smooth transition, start by aligning the handles through the join.
Adjust their lengths to put the turn where the design needs it.
On a cubic, holding both endpoints and the far handle fixed while lengthening the near handle by a factor of two divides the curvature magnitude at that end by four.
The other end can change too.

Check the inner and outer arcs independently.
Even a perfectly uniform circular band has different curvatures on its two edges.
For radii 200 and 120, the width is 80 everywhere and the inner edge turns about 67% faster per unit of arc length.
Trying to equalize the two combs would destroy the intended relationship.

### Instructions for an agent

1. **Identify the drawing.**
   Use `project_info`, the project’s design guidance and, for an open document, `editor_context`.
   Record the glyph, source, layer, location, units per em (UPM) and revision from `read_glyph`.
   Use the live session for unsaved work.
   The disk examples below only see saved sources.
2. **Inspect before proposing.**
   Run `analyze_glyph` on the target and controls.
   Check the revision against `read_glyph` and inspect `curvature.peak`, `curvature.events` and `curvature.unresolved_segments`.
   Locate each suspect join in `read_glyph.joins` and match it to the actual contour, on-curve and neighboring handles.
   Inspect a plain proof first, then request separate curvature, continuity or width annotations as needed.
   Record a counterexample when the same feature appears intentional in the controls.
3. **Test one explanation.**
   For a kink, check the direction of both handles.
   For a curvature mismatch with aligned tangents, try a small change in handle length along the existing tangent.
   For a heavy join, check both outlines and the adjacent white space before moving either edge.
   If the evidence is ambiguous, report the location and stop.
4. **Keep edits reviewable.**
   When asked to draw or edit, use a fresh revision and a separate proposal.
   For a local correction, prefer a point move that preserves contour order, point types and compatible masters.
   Re-read after a revision change.
   Never remove a smooth flag just to clear an issue.
5. **Check the result.**
   Read and analyze the returned proposal layer explicitly.
   Compare the same joins, neighboring segments, paired widths and counters with the foreground.
   Proof both versions at matching size, position, axis coordinates, features and text.
   Include a filled word at the intended reading size and a larger detail.
   Report regressions and unresolved questions before asking the designer to choose.

For a review-only request, stop before writing any proposal.
A useful handoff names the evidence, the proposed change and what could still be wrong.

> Review the upper-left bowl of O in Regular against the approved round letters.
> Preserve the extrema, sidebearings and contrast.
> Check the two joins bounding that arc and measure across the stroke on both sides of the bowl.
> Return the source, layer, revision, coordinates, measurements and a filled proof.
> Explain which findings are geometric and which require a visual decision.
> Leave the font unchanged.

### Read-only examples

Run these from the repository root with a current build.
The CLI wraps agent responses in `result`.
The standalone `thickness` command returns the width report directly.

```sh
rb=target/debug/runebender
font=tests/fixtures/core/Core-Regular.ufo
"$rb" agent call read_glyph --font "$font" --args '{"glyph":"O"}'
"$rb" agent call analyze_glyph --font "$font" --args '{"glyph":"O","at":[96,350]}'
"$rb" thickness "$font" --glyph H --at 96,350 --json
"$rb" thickness "$font" --glyph H --at 96,350 --ink --json
```

For a designspace, choose the saved tool’s `master` index or the CLI’s `--source` index explicitly.
Resolve live source IDs from the connected project.
See the [agent reference](../LOCAL-AI.md#model-facing-proof-lenses) for proof options and the [review workflow](../../skills/runebender-review-glyph/SKILL.md) for live sessions.

## One handle, two joins

In Core Regular, the outer arc of `O` runs from **(64, 350)** to **(320, 700)** through handles **(64, 543)** and **(179, 700)**.
We changed only the first handle in two copies.

![Runebender proof of O, O.kink and O.long. The second has a kink on the left. The third has G1 labels at the left and top.](examples/curves/joins.png)

*The CLI proof uses green signed curvature teeth. The editor uses a colored band. Use the labels to compare the joins.*

| Drawing | First handle | Turn at the left join | Reported issues | Width near (96, 350) |
| --- | --- | ---: | --- | ---: |
| Original | (64, 543) | 0° | None, eight G2 joins | 64.00 |
| Moved right | (76, 543) | 3.56° | One kink at the left | 63.97 |
| Lengthened | (64, 567) | 0° | G1 at the left and top | 64.00 |
| Lengthened, all smooth flags cleared | (64, 567) | 0° | None, eight corners | 64.00 |

All four drawings have the same `max_curvature`, about 0.0072250 per font unit.
The maximum occurs elsewhere.
An agent looking only at the maximum, the stem width or the issue count could miss the change.

For the longer handle, `read_glyph.joins` gives the following signed curvatures in inverse font units.

| Join | Incoming | Outgoing | Relative jump |
| --- | ---: | ---: | ---: |
| Left (64, 350) | −0.002058 | −0.001628 | 20.9% |
| Top (320, 700) | −0.004460 | −0.005265 | 15.3% |

The tangent at the left stays vertical.
Lengthening that handle changes the rate of turning there and also changes the acceleration at the far end of the cubic.
This is why an agent should recheck the top even when it only touched the left handle.

In a temporary UFO we used `propose_edits` to return that handle to (64, 543).
Reading the proposal layer recovered the original join and width readings.
The foreground revision stayed unchanged.
The target was known in advance.
A model choosing a correction unaided needs a separate test.

**Addressing matters.**
The [join report](../../crates/runebender_core/src/analysis/glyph.rs) numbers nonempty contours and outgoing segments.
The [set_point operation](../../crates/runebender_core/src/font/edit_batch.rs) takes zero-based contour and point indices from the revision being edited.
The left join is segment 1, while the handle in this example is contour 0, point 4.
Do not substitute a segment number, proof label or coordinate match for the point index.
A composite can have a resolved width map and no direct joins, as in Core `Agrave`.
Inspect the base glyph and its transform before attributing a problem to it.

## How to read the overlays

### Curvature and continuity

Signed curvature κ is the change in tangent angle per unit of arc length.
For a regular planar Bézier curve with velocity `v = B′(t)` and acceleration `a = B″(t)`, it is `cross(v, a) / |v|³`.
A circle of radius 100 has curvature magnitude 0.01.
Reversing a contour reverses the sign.
Use consistent traversal when comparing signed profiles, and compare `κ × UPM` across fonts with different coordinate scales.
See [Bézier derivatives](https://pages.mtu.edu/~shene/COURSES/cs3621/NOTES/spline/Bezier/bezier-der.html) and [Linebender’s notes on degenerate cubics](https://linebender.org/wiki/cubic-robustness/).

[Runebender’s classifier](../../crates/runebender_core/src/analysis/curve.rs) applies these rules in order.
These engineering tolerances do not predict what a reader will notice.

| Classification | Meaning in the current report |
| --- | --- |
| Corner | The node lacks a smooth flag or no usable tangent was found. |
| Kink | A smooth node reverses direction or the tangent angle exceeds 0.009 radians, about 0.52°. |
| G1Line | A line and curve meet tangentially with a curvature jump or a collapsed adjacent handle. |
| G1 | Tangents agree within tolerance, but the relative jump in signed curvature exceeds 5%. |
| G2 | Signed curvatures agree within tolerance. Aligned straight segments also receive this label. |
| G3 | The curve pair passes G2 and the rates of change of curvature along the arc agree within the 8% relative test, with a numerical floor. |

The [analysis report](../../crates/runebender_core/src/analysis/report.rs) lists only kinks and G1 curve pairs in `nodes.issues`.
Its jump is `abs(κin − κout) / max(abs(κin), abs(κout), 0.000001)`, rounded to three decimals.
Use the raw values near zero.
A high ratio can describe two almost straight edges.
The `smooth` flag records intent.
A G2 label makes no claim about the inside of a segment.
A null tangent angle or a collapsed handle warrants direct inspection because the curvature routine can return zero at vanishing speed.

Two diagnostic cases expose the limits of the display and labels.
The coordinates below are SVG path data interpreted with y up and the interior join marked smooth.

- **Equal height, opposite bend.** `M0 100 C100 100 100 0 200 0 C300 0 300 -100 400 -100` has matched tangents but curvatures +1/150 and −1/150 at (200, 0).
  The editor shows equal comb heights because height represents curvature magnitude.
  Signed proof teeth change sides at the join.
  The report correctly returns G1 with a jump of 2.
  A smooth inflection would pass through zero.
- **A line can meet a curve at G2.** `M0 0 L100 0 C200 0 300 0 400 100` has identical tangents and zero curvature on both sides at (100, 0).
  The classifier now returns G2 here.
  A tangent curve starting with nonzero curvature still gets G1Line.

Continuity is local.
A segment can join cleanly at both ends and still have an unwanted flat spot or reversal in between.
Inspect curvature against distance along the arc and compare the filled shape.
[Levien’s work on curve fairness](https://levien.com/phd/thesis.pdf#page=22) and [Romer’s Curvatura examples](https://github.com/linusromer/curvatura/blob/master/curvatura-doc.pdf) explain why the distribution and sign matter.

### Why the comb changes size

The [shared profile](../../crates/runebender_core/src/analysis/curve/profile.rs) evaluates signed curvature at both ends of each regular curve.
For velocity `v` and acceleration `a`, let `N = cross(v, a)` and `D = dot(v, v)`.
Inflections occur at sign changes of `N`.
Interior extrema of signed curvature occur where `2 N′ D − 3 N D′` changes sign.
The solver partitions that polynomial at its turning points and bisects sign changes for up to 42 steps.
This is a numerical estimate.
Check the reported location in the outline, especially for nearly coincident controls.

| Surface | Reading |
| --- | --- |
| [Editor](../../src/application/views/modes/glyph_editor/paint.rs) | The band shows curvature magnitude. Its outer edge connects the tooth tips. Flip Comb moves the band to the other side. The reference holds through a drag and resets when changing layers or turning off the comb. |
| [Proof](../../crates/runebender_core/src/analysis/vision.rs) | Signed teeth clipped to the cell. The first curved reference or drawing sets the scale for the sheet. Side-by-side shows both combs. An onion skin shows the inspected comb. |
| [Analysis](../../crates/runebender_core/src/analysis/report.rs) | `max_curvature` gives the largest resolved magnitude. `curvature.peak` identifies its signed value, location and parameter. `curvature.reference` is the scale computed afresh for this drawing. |

The editor and proof renderer place ordinary teeth about ten logical pixels apart, with 2 to 256 intervals per curve.
They retain endpoints, inflections and extrema even between those samples.
The reference is the 90th percentile of magnitudes at 2,048 stations spaced by approximate arc length across the regular curved spans.
Each span uses a 32-chord length table.
A tooth at the reference is 20 logical pixels high.
Below it, height is proportional to curvature.
Above it, a smooth compression approaches 40 pixels.
Color uses the squared ratio of the average magnitude of two adjacent teeth to the reference, clamped at one.
Pink covers a range of peaks.
Neither color nor height gives a reliable absolute measurement across separately opened glyphs.

In Dark Gray, Continuity draws a short arc above the point so the blue smooth marker stays visible.
Red marks kinks, yellow marks G1 curve joins, gray marks line transitions and green marks G2 or G3 joins.
Intentional corners keep their square markers.

### Reading the agent report

The signed values in `curvature` use inverse font units, independent of the display.
Each event gives the zero-based nonempty `contour`, `segment`, local parameter `t`, design coordinates `at` and signed `kappa`.
The report lists up to 32 events, putting unresolved spans first, followed by inflections and extrema.
Check `omitted_events` for truncation and `read_glyph.joins` for endpoint pairs.
For example, the tight bend below returns `t ≈ 0.039024` and `kappa ≈ 4.585697` on segment 0.

The engine checks speed at the endpoints and interior minima before computing a comb.
If speed nearly vanishes, the segment is excluded from the comb and scale, with a null curvature at the first detected singularity.
Check `unresolved_segments` even when `max_curvature` is zero.
A null peak can indicate straight outlines, no direct curves or only unresolved spans.

### Regression examples

**Does adding a node change the apparent curvature?**
We split the first outer cubic of Core `O` exactly in half, then repeated the split on its children.
The outline and the curvature at (64, 350) stayed identical.
We recalculated the former 16-interval reference from scratch for each version, as on reopening the glyph.

| Pieces in that quarter | Former sample percentile | Tooth at (64, 350) | Percentile weighted by arc length |
| ---: | ---: | ---: | ---: |
| 1 | 0.006523 | 6.31 px | 0.005827 |
| 2 | 0.006523 | 6.31 px | 0.005827 |
| 4 | 0.005987 | 6.88 px | 0.005827 |
| 8 | 0.005295 | 7.77 px | 0.005827 |

The tooth grew **23%** because each new segment received another full set of samples.
Weighting observations by the length of outline they represent removed the difference to six decimal places in this trial.
The comparison used 2,048 midpoint samples per segment weighted by speed.
Reopening both UFO drawings through `analyze_glyph` gave references of 0.005829955 and 0.005830497.
The change was **0.0093%**, and the tooth measured **7.06 px** in both cases after rounding.
The regression test allows 0.1% for this fixture.

**Could the old sampling grids miss a tight bend?**
For the stress case `M0 0 C10 0 -90 40 0 400`, the 12-, 16- and 24-interval grids found peak magnitudes of 0.267, 0.939 and 4.431 respectively.
A 65,536-interval scan found about 4.586 near t = 0.039.
This deliberately difficult cubic shows why a narrow peak needs local refinement before an agent recommends changing a handle.
A large number over a tiny distance may have little visual effect.

### Stroke width and ink thickness

[Stroke Width](../../crates/runebender_core/src/analysis/thickness/stroke.rs) casts inward from an edge to the first boundary and refines the direction using both edge normals.
It rejects poorly opposed edges, insufficient clearance and short unreliable runs.
Its centerline connects the midpoints of accepted sections.
Different pen movements can produce the same outline.
The [Stroke Width Transform](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/201020CVPR20TextDetection.pdf) uses a related opposing-edge test on image gradients.

[Ink Thickness](../../crates/runebender_core/src/analysis/thickness.rs) estimates the diameter of the largest inscribed disc covering a location.
The disc can be centered elsewhere.
This adapts the [local thickness definition of Hildebrand and Rüegsegger](https://onlinelibrary.wiley.com/doi/abs/10.1046/j.1365-2818.1997.1340694.x) to a plane.
The implementation samples a grid, prunes corner branches and extends coverage.
Internal edges in overlapping outlines can affect it.
Compare a resolved union in a disposable copy if overlaps matter.

| Core Regular probe | Result | Interpretation |
| --- | --- | --- |
| O (96, 350) | 64 units | Horizontal cut through a vertical stroke |
| O (320, 665) | 80 units | Vertical cut through a horizontal stroke |
| O (170, 557) | 69.36 units | Oblique cut through the shoulder |
| O (320, 350) | Outside | Counter, with no ink at this point |
| H (96, 350) | Unpaired, ink diameter ≈103 | Ink at the intersection, without a single defensible stroke pair |
| H (320, 350) | 100 units | Crossbar away from the intersection |

The default field uses 512 cells per em, with a coarser preview during dragging.
Wait for the final measurement.
The [editor](../../src/application/views/modes/glyph_editor/thickness.rs) can blend color across unpaired ink while the guides mark the measured runs.
Static width maps hatch these gaps.
Read the probe status before the value.
A missing section can mean ambiguous geometry, a filtered label or unavailable analysis.
It never establishes a width of zero.

**Why lines can miss a node.**
The representative sections prioritize exact opposing nodes, then intersections near a node within 8% of the measured width, then samples along runs.
The second endpoint stays on the calculated cut.
Snapping it to a staggered node would measure a diagonal chord instead.
The report keeps up to 32 sections with `kind` set to `exact_nodes`, `near_node` or `run_sample`.
The ordered `contacts` locate `from` and `to` by subpath, segment and parameter on the resolved outline.
These indices can differ from direct contour indices when components are present.
The canvas shows up to eight values when there is room and the selection tool is idle.
End caps mark measurement boundaries and need not pass through nodes.

A hover or `at` query (`kind: probe`) selects a section associated with a sampled cell.
In Core `O`, the landmark is exactly (64, 350) to (128, 350), while the probe at (96, 350) returns (64, 350.99) to (128, 350.86).
Both report 64.00.
An agent should match the physical location and direction across revisions, never the array position.

**What the colors mean.**
The heat scale uses one reference per master based on available stem and bar measurements of H, O, n and o, with a fallback of 9% of an em.
Colors saturate at ±20% of that reference.
In [Core.designspace](../../tests/fixtures/core/Core.designspace), the left stroke of O measures 64 in Regular and 128 in Bold, with respective references of 75.33 and 107.33.
Compare numbers or fix the same reference across proofs.
For other scripts, pick appropriate approved forms before interpreting the scale.
The median describes measured cells, so a broad area contributes more than a short stroke.

## What other editors do

| Reference | Verified behavior | Useful distinction for Runebender |
| --- | --- | --- |
| [Glyphs measuring tools](https://handbook.glyphsapp.com/measuring/) and [Speed Punk](https://github.com/yanone/speedpunk/blob/master/GlyphsSource/SpeedPunk/SpeedPunk.m#L242-L303) | Glyphs can measure two selected nodes. The plug-in scales offsets by curvature, gain and UPM², with signed and one-sided placement. It [derives color limits from the layer](https://github.com/yanone/speedpunk/blob/master/GlyphsSource/SpeedPunk/SpeedPunk.m#L519-L555). | Separate a selected distance from an inferred width. Give height and color distinct jobs. |
| [FontLab 9 curvature](https://help.fontlab.com/fontlab/9/articles/curve-continuity-and-the-curvature-comb/index.html) and [live measurement](https://help.fontlab.com/fontlab/9/articles/live-measurement/index.html) | Comb scale is adjustable. Automatic stem labels use opposing extrema. Pointer measurements can follow curved strokes and stop at ambiguous geometry. | Keep persistent landmarks independent of the moving probe. Show actual edge contacts. |
| [Counterpunch drawing](https://counterpunch.space/documentation/editor/02-outline-drawing/) and [Python API](https://counterpunch.space/documentation/python/06-python-api/) | The editor supports constrained handle moves and custom distances. Its API exposes per-glyph QA messages with source and check IDs. | Make a finding locatable and reviewable. The public material checked did not establish its comb algorithm or normalization. |
| [Autodesk Alias](https://help.autodesk.com/cloudhelp/2025/ENU/Alias-Tool-Palette-Reference/files/Locators-palette/GUID-DF1CAF4F-7AFD-466D-B2A7-64AA718270C0.html) | Automatic scale, manual gain, sample density and the envelope display are separate controls. | Zoom, sampling accuracy and vertical amplification solve different problems. |

This comparison uses published documentation and the Glyphs plug-in source.
We did not run the other editors.

## What to change next

The [regression tests](../../crates/runebender_core/src/analysis/curve/profile.rs) cover subdivision, narrow peaks, opposite signs, flat line joins and singularities.
The next question is whether the evidence helps people and agents choose better edits.

1. Give the reviewer blinded pairs with a kink, a curvature jump, an intentional corner, an inflection and an unchanged control.
   Include implied quadratic points, components, overlaps, different scripts and intermediate variable-font locations.
2. Compare each proposal with leaving the drawing alone.
   Track localization errors, unnecessary edits, changes to protected widths and counters, and [interpolation problems](https://fonttools.readthedocs.io/en/latest/varLib/interpolatable.html).
3. Separately ask type designers to judge the filled proofs without the annotations.
   Test whether the reference percentile, highlight colors and compression make it easier to find the same problem.
   Compare against a monochrome comb to check whether geometry stays legible without color. [Colormap guidance](https://matplotlib.org/stable/users/explain/colors/colormaps.html)

## Reproduce the results

From the repository root, use Python 3 and the local debug build.

```sh
cargo build --bin runebender
out=$(mktemp -d)
python3 docs/guides/examples/curves/replay.py target/debug/runebender \
  --proof "$out/joins.png" > "$out/results.json"
```

The [replay script](examples/curves/replay.py) works in a temporary copy of Core Regular.
It checks handle changes and proposal recovery, subdivision, curve events, an implied quadratic point and a composite.
It also compares the full CLI and disk-agent width reports at ten locations on O and H.
It outputs JSON and an optional [annotated proof](examples/curves/joins.png).
The script also models the old fixed sampling grids and an independent dense arc-length estimate.
Those calculations do not read pixels or execute the GPU renderer.
The master comparison was checked separately.
No model or designer was graded in this experiment.
