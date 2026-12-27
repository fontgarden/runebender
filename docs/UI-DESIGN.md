# Panel language

Most panel sections can be built from `recipes::Row` values grouped under captions.
[The panel vocabulary](../src/application/design/recipes/rows.rs) is the starting point for finding an existing row.
Its renderer applies the [shared measurements](../src/application/design/tokens.rs) and the active theme.
`tests/checks/panel_vocabulary.rs` parses panel modules, resolves renamed imports, and counts direct widget construction and layout overrides against each module’s budget.

## The design system

Panels are one part of the design system.
Its entry point is [`src/application/design/mod.rs`](../src/application/design/mod.rs).
Keep the glyph and the current editing task visually prominent, even when the window is dense with controls.
A person or an agent adding a section should be able to follow an existing recipe and supply its labels, values, and actions.
When a styling or interaction problem recurs, fixing the shared recipe or control lets the sections that use it benefit together.

Follow these three layers when changing a style.

1. The [theme files](../assets/themes/) define the colors, opacity values and theme geometry.
2. `src/application/design/` gives the scales, the control states, and the themed stock widgets.
3. `src/application/design/areas.rs` gives each exception for an area of the window, with its reason.

A control names a `ControlKind`.
The state table then gives it a look at rest, under the pointer, pressed, selected, disabled, and with keyboard focus.
`tests/checks/design_system.rs` fails the build when a view sets a color, opacity, stroke, radius, or text size by itself.
The test tracks existing exceptions and expects the budgets to shrink as those exceptions are removed.

## Theme ownership

Start with the visual purpose of a color.
For example, the editable glyph edge uses `roles.pathStroke` and its body uses `roles.outlineFill`.
Change their `baseUi` references in the affected [theme](../assets/themes/default/).
A canvas painter should ask [`Palette`](../src/application/design/theme.rs) for the same role with every combination of overlays.

| When changing | Edit |
| --- | --- |
| Window surfaces, ink, drawing marks or a control | Reuse an existing surface, text token or role in the active theme. Use `baseUi` for neutrals and the theme’s color ramps for accents. |
| A missing role | Teach the [parser](../crates/runebender_core/src/ui/theme.rs) how older themes inherit it, expose it through `Palette`, and test the fallback. |
| Opacity | Set the value in the same theme’s `[opacity]` table. For example, `editFill` controls the glyph fill through `pal.opacity.edit_fill`. |
| Diagnostic colors | Use the theme’s `code*` and `popcount1` through `popcount4` entries in `[roles]`. |
| A reproducible proof or comparison image | Use `[proof]` for fixed output colors. Live review captures follow the editor’s proof page and pencil. |
| Browser startup or sidecar colors | Use `[shell]`. Keep the browser’s static install metadata in sync with the shell. |

Each built-in theme supplies its own diagnostic colors and opacity settings.
Older custom themes inherit missing entries from the bundled Dark Gray theme.
Only fixed output and startup colors live in [output-colors.toml](../assets/data/output-colors.toml).
Rebuild after changing those colors.
Keep document colors, user input, pixel conversions and test fixtures separate from the UI palette.
Tests check production color literals even inside the design module.
Color and opacity have no exception budget.

## Changing a shared control

Trace a reported state through its callers before editing.
A theme value supplies the color or dimension, while the stock widget or control state table decides when to use it.
A local Masonry property can override that decision even when its value comes from the theme.

For example, Search, Glyph Width, and the proof reading fields use the panel field recipes.
The floating glyph spacing and Coordinates panels sit side by side and stack on narrow canvases.
The gap between them belongs to the canvas.
Spacing values reveal their input borders on hover and focus.
Coordinates stays visible when the selection clears, with dashes for unavailable values.
For a single handle with one base node, the floating panel shows signed ΔX and ΔY from that node in the unused size column.
The header shows the handle length or the straight-line distance between two selected points.
Both Coordinates controls use the reference grid in `design/recipes/bounds.rs` and the same reference, position and resize operations in `controller/inspector.rs`.
The canvas paints its fields using the same `Palette::field_border` rule as the stock text input.
Tab and Shift+Tab move between editable fields, Enter commits, and Escape cancels.
Check both rendering paths when changing that rule.
For a pressable control, choose the semantic `ControlKind` so rebuilding its selected, disabled or hovered state preserves its treatment.
Use `command_hint` for hover and keyboard focus help on tabs and buttons.
`design/controls/command_hint.rs` centers the measured popup `Space::Sm` below the control, shifts it inward at window edges and flips it above when space runs out below.
Keep page-specific drawing and documented layout constraints in their respective owners.

Run `cargo test --locked --test design_system --test panel_vocabulary` to check for styling and layout bypasses.
The first check also inspects class-specific focus selectors inside the design module.
Verify the affected state at two real call sites, including a painted equivalent when one exists.
For geometry or color changes, inspect a rendered view with the affected state visible.

## Panel design defaults

Give a section a clear job and a short, descriptive title.
Groups help when related controls answer different parts of the same task.
The renderer uses the theme’s `rowGap` for sibling rows and draws dividers between groups and sections.

Prefer concise status near the controls it describes.
`Row::Meta` works well for a short note, and a brief instruction is useful when the action needs context.
Keep section geometry steady during interactions such as slider drags and selection changes.
A control can show transient feedback in place so neighboring rows stay where the user left them.
A single primary action usually gives the section a clear hierarchy.
Secondary actions and disclosure can make dense sections easier to scan.

Title case is the usual choice for captions and headings.
The panel check flags view code that converts labels to uppercase.

## The rows

| Row | Looks like | Use for |
| --- | --- | --- |
| `Meta` | One muted line | What the row above is: "14 words, 2 spare" |
| `Prose` | One line in body ink | A note or a result |
| `SelectableText` | Read-only text that wraps and supports selection | Multi-line export diagnostics |
| `Field` | Caption over an input | A value you type |
| `InlineField` | A caption beside an input | A compact field aligned with dropdowns and sliders |
| `FieldRow` | Two or three equal-width inputs | Related values such as width and side bearings |
| `Toggle` | A labeled checkbox | An independent on/off setting |
| `ButtonRow` | Two equal-width secondary buttons | Related commands of equal importance |
| `ActionList` | Scrollable list entries with optional trailing icons | Items that can be opened, deleted, or toggled individually |
| `TextArea` | A multiline code editor | Source text or structured parameters |
| `Picker` | A visible list with the current choice highlighted | A short list of models or files that should stay visible |
| `Chips` | Small outlined pills over as many lines as needed | A set of words or tags |
| `ToggleChips` | Pills with independent pressed states | Filters that can be combined |
| `Dropdown` | A caption and the chosen name in one row; the list opens under it and closes on a pick | One of many, where the list is too long to keep on screen |
| `Choice` | Segmented control | Two or three exclusive options |
| `ColorScale` | Gradient with low, midpoint and high labels and an optional capped line | A continuous measurement such as stroke width with a separate key for measured spans |
| `Primary` | Full-width filled button with a Medium label | The one thing the section is for |
| `Secondary` | Outlined button, full width | The other way to do it |
| `Quiet` | Muted text button | Rare or reversible: Stop, Cancel, Undo |
| `Status` | One sentence and a thin bar | Something in progress |
| `Tiles` | Squares with a caption each | Samples, layers, masters |
| `CommandGrid` | Five equal-width slots per row, with a named icon for each command | A compact set of related editor commands, such as Transformations |
| `Bounds` | Nine reference points beside X, Y, width and height fields | Moving or resizing rectangular bounds about a chosen point |
| `Specimen` | Shaped font proof lines | Sidebar spacing, waterfall, and script previews |
| `KeyValue` | Name left, value right | Facts: steps, loss, folder |
| `Details` | Disclosure, closed by default | Rows nobody needs every day |
| `Disclosure` | Named toggle with an optional semantic marker | A result with metadata and related actions |
| `Slider` | Caption, slider, and right-aligned numeric readout in a fixed column | A value on a range, with optional grouped pointer undo |

Use `Row::meta` and `Row::body_text` for neutral copy, or set a `Tone` on `Meta` or `Prose` for semantic feedback.
Use `Row::enabled` to keep a control in place while its action is unavailable.

If existing rows do not fit, consider whether the pattern belongs in the shared vocabulary or is specific to that view.

## Build a section

```rust
use crate::application::design::recipes::{self, Group, Row, click};
use crate::application::state::workspace::Workspace;
use xilem::WidgetView;

fn width_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let model = Group::new(
        "Model",
        vec![
            Row::Picker { choices: vec!["shapes-base".into()], chosen: Some(0), on_pick: std::sync::Arc::new(|_, _| {}) },
            Row::meta("14 words, 2 spare".into()),
        ],
    );
    let train = Group::new(
        "Train",
        vec![Row::Primary { text: "Train From This Font".into(), on_click: click(|app| app.shapes_train(Default::default())) }],
    );
    recipes::section_of(app, "Local AI Shapes", "Local AI Shapes", vec![model, train]).mount()
}
```

`recipes::section_of` owns the header, collapse state, inset, group dividers, and the full-width rule.
Use an empty group caption when a single group is already named by its section title.
Mount an editor inspector section in the appropriate mode of [the inspector](../src/application/views/panels/core/info.rs), alongside Coordinates or Transformations.
Choose the container that owns the scrolling boundary.

- **Inspector section.** Call `section_of(...).mount()` inside the inspector's existing `panel_stack`.
  The inspector supplies the viewport and the section supplies its inset and divider.
- **Left-rail tab.** A shared `portal(panel_stack(...))` works when the complete tab should scroll together.
- **Inspector-replacing pane.** Export reuses the existing inspector viewport.
  A standalone pane may need its own portal for content that can overflow.
`recipes::section_with_details` adds a Details strip under the section rule.
`recipes::panel_stack` stacks sections.
The [AI Shapes sections](../src/application/views/panels/tools/ai_shapes.rs) and the [Local AI rail](../src/application/views/panels/tools/local_ai.rs) are examples.
Views read workspace state and forward edits to existing workspace intents; font mutations and undo stay in the commands and font engine.

For a section of icon commands, use [Transformations](../src/application/views/panels/core/sections.rs) as the working example.
Pass the action IDs and icon names to [`menu_command_grid`](../src/application/views/panels/mod.rs) in reading order.
The helper resolves each action's label, keyboard shortcut and availability from the [menu action table](../src/application/menus.rs).
The grid owns the slot sizes, gaps and pointer targets and leaves unused slots empty.
Keep a command in place when it becomes unavailable so the other targets stay under the pointer.
Review the section beside its neighbors at the minimum and a wider dock width, and check the same edit with the keyboard and Undo.

For a selection's position and size, use [Coordinates](../src/application/views/panels/core/sections.rs) as the working example.
Give [`BoundsEditor`](../src/application/design/recipes/bounds.rs) the reference point and four fields with their current values, edit callbacks and availability.
The recipe owns field order, target sizes, labels and the spacing between them.
Leave the reference picker available with an empty selection so a designer can set the origin for the next edit.
Keep the four fields in place and disable them until the selection provides bounds.
One selected point has an editable X and Y.
Keep a zero width or height visible and disable that dimension until it can be scaled.

### Changing the theme of a field

Search, inspector, and other single-line fields share the stock input's fill, outline, corner radius, text, and focus states.
Start a change to those states in [stock widget properties](../src/application/design/stock.rs).
The theme supplies the color and stroke roles, and the recipe owns field height, alignment and gaps.
An unavailable field uses a subdued outline so even an empty field shows its state.
The reference dots use control ink for both hollow and filled marks, while the lines joining them use the quieter outline color.
A focused text input uses the theme’s focus color at the regular field stroke width, with the same padding in both states.
Checkboxes and radio buttons use the emphasized stroke and consume reserved padding to keep their indicators in place.
The native and browser hosts apply the active palette to open controls when the theme changes.
Check an existing field through a theme switch as well as at startup.

## Older sections

Sections written before the vocabulary use `recipes::panel_section`, `recipes::section`, `recipes::panel_group`, and `design::column` and `design::row` with a `Region` directly.
The panel vocabulary check tracks each section’s direct view calls against its current budget.
`panel_group` owns the section inset and full-width divider.
`section` owns the header and uses the theme’s `sectionGap` before the body.
The body takes its outer padding from its parent.
Read colors from `design::theme::Palette` and measurements from `design` instead of assigning local colors, radii, or pixel values.
Let the dock own its width; section contents fit the available width.

## Center proof page

The proof page uses the shared spacing scale through `design::areas::proof`.
One unit is 8 pixels: compact button and label gaps are half a unit, content bands have one unit above and below, and section and specimen-column gaps are two units.
The outer page inset uses the existing three-unit `Space::Xxl` token.
`recipes::proof::band` owns vertical padding; the containing stack has no additional gap.
Rules sit between bands, so a control row has equal clearance above and below.
Optional sections return no widget when absent, instead of leaving empty wrappers that add phantom gaps.
Mode and revision buttons share the same standard control height and compact gap.
The separate Toggle action changes only the visible revision, keeping its controls, specimen scale, and baseline stationary.

## Panel measurements in a theme

The optional `[layout]` table sets `panelInset`, `sectionGap`, `groupGap`, `rowGap`, `captionGap`, `labelWidth`, `compactHeight`, `rowHeight`, and `controlHeight` in logical pixels.
The `density` multiplier accepts 0.75–1.5 and scales insets, gaps, and heights while preserving the width of the label column.
The 246-pixel minimum dock supports a `panelInset` of 0–12 and a `labelWidth` of 32–80 before density scaling.
The compact, row, and control height ranges are 16–28, 16–32, and 18–36 respectively.
The optional `[typography]` table accepts `microSize` 8–13, `captionSize` 8–14, `bodySize` 8–15, `titleSize` 8–16, and `headingSize` 10–24.
These limits reserve room for values in the narrowest inspector and fit the 20-pixel toolbar and 22-pixel floating fields.
Section titles, ordinary labels, and their values share the body size and primary ink across both panels.
Section titles use Virtua Grotesk Medium for emphasis.
Smaller or muted text is useful for secondary notes, status, and metadata.
The section frame accounts for space inside the first and last rows so the visible top, bottom, and side margins look balanced.
Interface values use tabular digits.
Rows and fields grow to fit the chosen type size and border, even when the density multiplier requests a shorter height.
The Gray theme lists the default measurements.
A theme can override one measurement and inherit the rest.
The `[geometry]` table controls panel outlines and dividers with `stroke`, and panel shadows with `shadowOffset` (0–8 pixels) and `shadowOpacity` (0–1).

## Built-in theme baseline

When reviewing themes, start in the editor with the same glyph, viewport, and panels open in each theme.
Compare canvas legibility, the balance between the glyph and surrounding controls, and the appearance of disabled and keyboard-focused controls.
Use Coordinates with and without a selection and Transformations with enabled and disabled commands to check those states in context.
Adjust the semantic role responsible for a recurring issue while preserving the theme's palette and drawing style.

Theme files begin with `formatVersion`, `id`, and `name`, followed by the Base UI and Rainbow palette definitions.
The built-in Rainbow palette contains the seven mark-picker hues: red, orange, yellow, green, blue, purple, and pink.
The `[drawing]` section follows the palettes and controls how their colors appear on glyph tiles and outline points.
It contains `markStep`, `markStyle`, `markOutline`, `markInk`, `pointStyle`, `pointOutline`, and `pointHalo`.
Glyph tiles, the metrics card header, the mark picker and points all use the same Rainbow colors, so a mark has one color everywhere.
Use the `[drawing]` table for these settings in a v1 TOML theme.
Dark, Dark Gray, Gray, Light Gray, Light, Strawberry, and Campfire explicitly define panel, tile, and control rounding, slider states, header ink, backdrop tint, and panel shadows.
Tiles in both glyph grids use the panel radius minus the grid inset and panel stroke as a starting point, with a 4-pixel minimum for themes that allow it.
The theme’s general radius caps the result.
The editor grid shares the overview’s baselines, mark colors, and size-dependent captions while keeping its own zoom control.
Glyph names that exceed the available caption width end with an ellipsis.
All built-ins use 10-pixel panel corners and 4-pixel control corners while keeping their own palettes and point styles.
Optional `code*` roles color the code editor in script nodes: `codeBackground`, `codeText`, `codeKeyword`, `codeFunction`, `codeType`, `codeString`, `codeNumber`, `codeComment`, `codeConstant`, `codeOperator`, `codeLineNumber`, and `codeSelection`.
Omitted code colors and the four `popcount*` diagnostic colors use the shared defaults in the theme parser.
Sidebar tabs are a row of equal icon buttons with control corners, 6-pixel gaps and 6-pixel insets.
The open tab takes the side panel's face, and the other tabs keep the `inactiveTab` face and dimmer ink.
No tab changes size or position when it opens.
Icons that are inset in their frame draw at 14 pixels and icons that fill their frame draw at 12, so all tab icons look the same size.
Optional `text.inactiveTabInk` supplies solid inactive icon ink; older themes retain their previous opacity treatment.
Use `surfaces.divider` for the rules that separate panel sections and groups, `surfaces.outline` for the perimeter of a floating panel or glyph tile, and `surfaces.fieldOutline` for the edge of an input.
Chat uses the panel surface for answers and notes, `cardQuestion` and `cardProblem` for questions and errors, and a gradient from `cardWorkingStart` to `cardWorkingEnd` for running work.
Older themes inherit these four surfaces from `control`, `field`, `panel`, and `field`, respectively.
Bundled themes keep chat text and muted panel text at 4.5:1 contrast, focus rings at 3:1 against both panels and selected controls, and section dividers within 1.35:1 to 2.5:1 against panels.
These keys already belong to `formatVersion = 1`, so an existing theme can assign a quieter color to its dividers without changing its outlines.
To test a custom theme from this checkout, validate the file with `cargo run --locked -- theme validate my-theme.theme.toml`.
Open the command palette with Cmd+Shift+P or Cmd+K on macOS, or Ctrl+Shift+P or Ctrl+K on other platforms, including in the browser.
Type words or initials from a command or menu name, press Enter for the first match, or use Tab to choose another result.
Escape returns focus to the editor.
The native editor watches installed theme files and applies valid saves to the active window, including its stock widgets.
Debug builds also watch the bundled theme sources in the checkout.
Keep the same theme ID while editing.
An invalid save leaves the last valid palette visible.
To capture it, add `RUNEBENDER_THEME_PATH="$PWD/my-theme.theme.toml"` and `RUNEBENDER_THEME=my-theme` to the [screenshot command](#headless-screenshots), substituting the file's `id` for `my-theme`.
Panel outlines sit outside the content clip, with matching concentric radii and paint bounds that include the full stroke.
Selected glyph and sidebar labels use the theme's yellow mark; other selected controls use `controlSelectedInk`.
When tweaking selection, compare both inks against `controlSelected`, including in Dark if the shared contrast changes.
Dark uses charcoal glyph tiles with colored outlines and matching glyph/caption ink; the other built-ins retain filled marks.
The native grid reads `[drawing] markStyle` to choose the mark treatment.
Optional `roles.gridSelectedGlyphInk` sets the selected glyph preview color independently of its caption and outline.
The tile face, neutral caption band, and selected tile face can be set with `surfaces.gridCellBackground`, `surfaces.gridFooterBackground`, and `roles.gridSelectedFill`.
When omitted, they inherit `surfaces.panel`, `surfaces.gridBackground`, and `roles.cellSelectedFill`, respectively.
Both floating panels use `surfaces.floatingPaneHeader` with the same divider and stroke width as panel sections.
Only the glyph name and Unicode label use the grid mark accent.
Coordinates and unmarked glyph titles share the active value ink.
The optional `roles.metricsValue` controls the floating values independently of their labels and defaults to the primary text color.
The drawing surface uses `surfaces.editCanvas`, falling back to `surfaces.canvas` for existing themes.
Keep `surfaces.canvas` for Space previews and marker interiors.
Dark Gray uses `pointStyle = "singleRing"` and `pointHalo = false`.
The canvas and preview both use the point kind’s ring color.
Continuity draws a full ring around the point with a themed halo so it stays visible over the comb.
Selected points use `roles.selection` around `roles.pointSelected`, with grid intersections visible in both states.
Continuity rings and optional point halos share `roles.halo` and `opacity.halo`.
Zoom changes the marker radius while ring and halo widths stay fixed in screen pixels.
The outer edge and dividers of the curvature comb share `roles.combDivider`, which defaults to `surfaces.canvas`.
The inspector outline preview uses `surfaces.glyphPreview`, falling back to `surfaces.canvas` in existing custom themes.
Gray assigns `baseUi.07` to both surfaces.
The preview boundary owns a full-strength section keyline inside the scroll viewport.
Inspector preview markers use 75% of the main editor point radius.
Optional `roles.proofInk` separates proof-strip type from neutral `previewFill` in the editing canvas.
Use `roles.pathSelected` for a selected contour segment and `roles.pointSelected` for its nodes.
Omitting the segment color inherits the node color.
Gray gives the segment a darker gold so a thin selected edge stays visible against the canvas while the nodes keep their yellow centers.
Optional `roles.headerActiveInk` colors active title-bar tools and tabs without changing the document title.
Optional `roles.controlSelectedOutline` colors selected control keylines.
Optional `roles.savedInk` and `roles.unsavedInk` keep save-state text readable without changing glyph mark colors.
Older custom themes retain their previous colors when these roles are absent.
Dark uses green active controls, yellow proof type, and subdued neutral field borders to keep the glyph primary.
Dark Gray uses a charcoal canvas, quiet dots and slightly brighter metric lines beneath a translucent mid-gray glyph.
Check the visible fill after blending `roles.outlineFill` over the canvas using `opacity.editFill`.
Dark Gray reserves `baseUi.10` through `baseUi.12` for measurements, handles and contours, in order of increasing lightness.
Optional `roles.handleLine` defaults to the secondary text color.
Use `opacity.heatGrid` to adjust the dots inside the thickness map independently of the canvas grid.
The outline uses `roles.pathStroke` with or without Thickness.
Draw contours and handles once, even over the comb or heat map.
Dark Gray uses `roles.thicknessGuide` for light centerlines, cross-sections, endpoints and width labels.
Themes that omit this role use the comb divider color.
Measurement endpoints have a radius of twice the theme’s emphasized stroke width.
Built-in themes use the panel tone inside slider thumbs at rest, a neighboring tone on hover, and a stronger fill while dragging.
Axis sliders show a center dot when the full design-space location matches a master.
The Masters map shows the same location with persistent crosshairs and emphasizes a master only while the location matches it.
The overview and glyph editor use the same Axes and Masters sections at the top of the right panel.
In edit mode, the Masters list also controls reference overlays, and Layers manages the open glyph’s layers.
The first tab uses spare vertical space below the filters for a left-aligned proof that reflows and scales to fit.
When the font contains basic Hebrew letters, they continue after the Latin sample on the same line when space allows.
Categories use Unicode where available, with standard glyph names as a fallback for unencoded alternates such as tabular figures.
Global Scripts uses Unicode script membership and includes recognized unencoded forms.
The Filters section includes selectable export and compatibility filters, and its coverage counts count each required target once.
Select a coverage set in Filters or Global Scripts and choose **Review … missing** to see its missing glyph names.
Select individual rows or **Select all**, then **Generate** to add empty glyphs across the masters in one undoable edit.
Dragging an axis slider snaps to the nearest master value within 10 axis units, capped at 10% of that axis’s range.
Light pairs pale gray window chrome with near-white panels and a white drawing surface.
Light Gray uses the same light chrome with softer gray panels and canvas; its fields are one Base UI stop above the panel.
Both light themes and Strawberry use a deep green Saved label and dim red Not saved label, with at least 4.5:1 contrast against their panels.
Strawberry applies a rose Base UI ramp across the window, panels, controls, and ink.
Campfire applies an ember-brown and copper Base UI ramp with cream ink.
These showcase themes preserve Gray's Rainbow mark colors and shared geometry.
Native title-bar appearance follows the brightness of the opaque window ground at startup and after theme changes.
Light, Light Gray, and Strawberry request light native appearance; the other built-ins request dark appearance.
The macOS backdrop uses the matching Vibrant Light or Vibrant Dark appearance.
Linux keeps flat application surfaces and requests the same native appearance where the window manager supports it.
Matching viewports make comparisons easier between affected themes.
A shared palette or renderer change may warrant a pass across all built-ins.
Headless proofs cover solid-mode layout and colors; wallpaper blur still needs native review.

## Window backdrops

All built-ins enable the optional macOS `[window] blurBackground` setting.
Keep it `false` or omit it to inspect a theme's solid window colors.
In solid mode, `surfaces.app` paints the window ground, `surfaces.titlebar` paints the application-drawn macOS title row, and `surfaces.header` paints the in-window menu bar and its menus.
Gray assigns `baseUi.02` to all three.
View > Translucent Window flips the setting while the application runs, for comparing the two; the theme's own value applies again at the next start.
Linux, browser, and headless hosts always use flat colors.
The native experiment places an AppKit behind-window effect below the GPU view and adds a `surfaces.backdropTint` overlay.
That optional color defaults to `surfaces.app` in older themes.
Dark uses a `#404040` tint, Dark Gray uses `#505050`, and Gray uses `#606060` at 50% opacity.
Dark and Dark Gray use 25% opacity; Light uses a `#F0F0F0` tint at 65% to stay light over dark wallpaper.
Light Gray uses `#E5E5E5` at 65%, Strawberry uses `#F3B8C4` at 75%, and Campfire uses `#774D2F` at 38%.
Unsupported hosts keep their opaque theme colors.
`window.blurTintOpacity` is a diagnostic opacity from 0 to 1, with a default of 0.8 when omitted.
On 2026-09-30, the user's desktop capture `1852-005` confirmed wallpaper blur in the full editor with transparent startup and zero application tint.
`window.shadowPanels = false` suppresses only main-panel shadows when the native backdrop is active.
Solid mode retains `geometry.shadowPanel`; glyph tile shadows and other application shadows are independent.
The independent tint gently lifts dark wallpaper and reduces its color influence.
To use the backdrop, enable `blurBackground`; its color and opacity are independent of the solid background.
Run with `RUNEBENDER_FRAME_STATS=1` to have the window render every frame and report its frame cadence on stderr, which is how the backdrop's cost is measured.
The original zero-overlay test can be reproduced with `blurTintOpacity = 0.0`.
Earlier 0.8 and 0.65 tint settings appeared washed out.
A small Xilem diagnostic reproduced bright, jagged edges on translucent text and shapes.
An isolated comparison with Vello 0.10.0 and wgpu 30.0.1 still reproduced those artifacts.
Backporting [wgpu #9922](https://github.com/gfx-rs/wgpu/pull/9922) made the demo and editor text smooth, as confirmed by the user on-screen.
The native dependencies now pin a Xilem fork that applies the equivalent Metal premultiplication workaround to the supported renderer versions.
Remove that workaround when the supported dependency graph includes the upstream correction.
[Xilem #1852](https://github.com/linebender/xilem/issues/1852) is closed with these findings.
Floating panels clip their complete content subtree to the theme radius.
Painting a flat background over their square corners fails when the real backdrop varies, so the panel frame paints only its outline and outside shadow.
Matching pre-paint and post-paint clips bracket inline child painting.
The user accepted the rebuilt native result after the rounded clipping change.
Verify the result on the actual desktop, since isolated window captures showed flat gray even when the minimal probe visibly blurred.
The experiment and tested settings are recorded beside `set_backdrop` in `src/application/services/window.rs`.

## Center-panel footers

Use `recipes::panel_footer(pal, controls)` for the center bottom bar in overview and editor modes.
The middle of the bar is the document readout for the font’s path and status.
The theme can set `text.footerInk` for the path, which otherwise uses muted text.
The path gives way to the file name when the bar is narrow, and the name is elided below that; a transient note replaces the readout while it shows.
Bare footer icons show hover and press through changes in ink.
It owns the full-width upper divider, the 28-pixel height, centered controls, and the outer inset.
The 10-pixel side inset gives controls optical clearance from the curved panel corners; the 16-pixel icons remain vertically centered with 6 pixels above and below.
Neutral slider tracks use the shared 2-pixel `SLIDER_TRACK_THICKNESS`, independently of the thumb size and hit area.
Slider thumbs use an outline at least as thick as the track, in muted ink at rest and the focus ring color when focused.
Keep icon clusters in unpadded `Region::Inline` rows and use `STATUS_ICON_SIZE` for compact footer buttons.
The shared recipe is the place to adjust height and horizontal padding across footers.

## Components in place

A component opens in place: the session edits its base glyph, but the canvas draws it where the composite puts it.
Double-click a component, or choose Edit Component in Place from its context menu, to open it.
The text line keeps the composite as its active sort, so shaping does not change.
Every glyph that uses the base follows the edit when it is committed.
The open base keeps the component tint, and the rest of the composite stays around it.
The metrics card names the composite, as in `dotbelow-ar in beh-ar`, and the metrics box keeps the composite's advance.
Escape, or a double-click on empty space in the sort, goes back to the composite.

The editor footer's components toggle shows the points of every part of the composite at once.
A press on one of those points moves the session into that part and drags the point.
Undo moves into the part whose edit it undoes, so the history stays in order across parts.
Open a base glyph in its own tab from the context menu when it needs its own text line.

## Review a section in context

Choose examples that show what changed and where it could break.
Collapsed and expanded states, narrow docks, and empty or populated selections are useful when the change affects those cases.
Review the section in the full window and inspect details such as text alignment, focus indicators, and dividers at rendered size.
For a routine headless capture, leave `RUNEBENDER_THEME` unset to use the editor’s default.
A before-and-after pair can help when describing a visual change.
Use focused interaction tests when behavior changes, and check platform behavior directly when it matters to the result.

To try the current checkout in a browser, build from the repository root and serve its `web/` directory.
The [browser build guide](../web/README.md#build) lists the prerequisites.

```sh
CARGO_BUILD_JOBS=2 ./web/build.sh
python3 -m http.server 4326 --bind 127.0.0.1 --directory web
```

Open [the local editor](http://127.0.0.1:4326/) and use its bundled Virtua Grotesk demo.

1. Double-click an outline glyph such as **B** in the grid and expand **Coordinates** if needed.
   With no points selected, the four fields are disabled and the nine reference points still work.
2. Choose the top-left reference point, then **Edit → Select All**.
   Select the X value, paste a value 10 units higher, and check that the outline moves right while its width stays fixed.
3. For a theme change, choose **View → Theme → Light** with the section still open.
   The fields and canvas should change color together and keep the same alignment, X value and reference point.
4. Choose **Edit → Undo** and confirm that the outline and X return to their starting positions.

## Headless screenshots

Run `python3 scripts/ui_proof_sheet.py /tmp/runebender-ui` to capture Overview, QA, Export, Editor, Proof, and Chat in Gray, Dark, and Light.
The command builds the native binary and uses ImageMagick 7 to assemble a contact sheet beside the original PNGs and measured layout JSON.
Per-view diff files compare Dark and Light geometry with Gray.

Set `RUNEBENDER_SCREENSHOT` to a PNG path to render one frame of the editor and exit without a window.
For example, use the core fixture's `zero` glyph to check the Coordinates panel with its points selected.

```sh
RUNEBENDER_SCREENSHOT=/tmp/coordinates.png RUNEBENDER_PANEL_LAYOUT=1 \
  RUNEBENDER_GLYPH=zero RUNEBENDER_EXPAND=Coordinates RUNEBENDER_SELECTALL=1 \
  cargo run --locked -- tests/fixtures/core/Core.designspace
```

Omit `RUNEBENDER_SELECTALL` for the empty selection state, and use `RUNEBENDER_EXPAND=Transformations` to expand the icon commands.
With `RUNEBENDER_PANEL_LAYOUT=1`, the sibling JSON file includes the resolved `theme` ID, the viewport’s logical width, height and scale, and a `commands` object keyed by accessible command title.
Check that ID when reviewing a custom theme because the editor uses its default if it cannot load the requested theme.
Each title lists its widget instances, with `x`, `y`, `width`, `height` in logical pixels from the window’s top-left corner and a `disabled` flag.
The JSON also lists named editable text regions under `fields` and controls with a toggle state under `choices`.
Text bounds describe the editable region inside the painted field border.
Named field groups, including all four Coordinates fields, also expose the outer `controlBounds` for checking panel margins and target sizes.
Choices report `toggled` as a boolean or `"mixed"` for a three-state control.
The snapshots omit typed text.
Run `cargo test --locked --bin runebender coordinates_ -- --test-threads=1` for the picker, field layout and selection edits.
Run `cargo test --locked --bin runebender transformations_ -- --test-threads=1` to check the shared command names, target sizes and alignment at 246 and 384 pixels, plus keyboard activation and Undo.

The capture uses the same text and font settings as the window.
The next two sections list every `RUNEBENDER_*` variable that the code reads.

### Launch variables

Graph view is disabled in standard builds for 1.0.
The Graph launch and capture settings below apply to development builds made with the `experimental_graph_view` Cargo feature.

The editor reads these variables once at launch, in `LaunchOptions::from_env` in `src/application/launch_options.rs`.
The same table is in that file, and a test compares the two.
Most of them exist for captures, but each one also applies to a window unless its row says "in a capture".

| Variable | Effect |
| --- | --- |
| `RUNEBENDER_SCREENSHOT=<path>` | Render one frame to this PNG file and exit without a window. |
| `RUNEBENDER_PANEL_LAYOUT=1` | In a capture, write the measured commands, text fields and choices to a sibling JSON file. |
| `RUNEBENDER_COMMAND_LAYOUT=1` | Older spelling of RUNEBENDER_PANEL_LAYOUT. |
| `RUNEBENDER_SIZE=1100x720` | Logical size of the capture; the default is 1100 by 720. |
| `RUNEBENDER_SCALE=2` | Device-pixel scale of the capture at the same logical layout. |
| `RUNEBENDER_GLYPH=<name>` | Open this glyph in the editor. |
| `RUNEBENDER_OPEN=<name>` | Create the workspace with the editor already on this glyph, without the steps of opening it. |
| `RUNEBENDER_SELECTED=<name>` | In a capture, select this glyph in the grid. |
| `RUNEBENDER_SELECTALL=1` | Select all points in the open glyph. |
| `RUNEBENDER_EXPAND=<key>[,<key>]` | In a capture, expand the panel sections with these collapse keys. |
| `RUNEBENDER_COLLAPSED=<key,...>` | Collapse these panel sections. |
| `RUNEBENDER_HIDDEN_DOCKS=<left,right>` | Fold these docks away, as the footer toggles do. |
| `RUNEBENDER_CAT=<Number\|Symbol\|Mark>` | Select this category in the sidebar and expand the Categories section. |
| `RUNEBENDER_SCRIPT=<label>` | Select this script group in the sidebar and open its coverage rows. |
| `RUNEBENDER_VIEW_MODE=list` | Show the overview as a list. |
| `RUNEBENDER_EXPORT=1` | Open the native Export Font inspector. |
| `RUNEBENDER_RAIL=<ai\|chat\|scripts\|shapes>` | Open this tool pane. |
| `RUNEBENDER_TOOL=<interpolation\|hand\|metaball\|measure\|label\|text\|sketch\|shapes>` | Start with this tool instead of the selection tool. |
| `RUNEBENDER_VIEW=<option,...>` | Override the default comb, stroke width and continuity overlays with a list of canvas options: `comb`, `stroke_width` (or `thickness`), `ink_thickness`, `continuity`, `colorize`, `handles`, `segments`, `bearings`, `popcount`, `components`. |
| `RUNEBENDER_THICKNESS_REFERENCE=<units>` | Override the master reference width in font units for both heatmaps. |
| `RUNEBENDER_COMPONENT=<n>` | Open the open glyph's component at index `n` in place, inside its composite. |
| `RUNEBENDER_AXIS=wght=500,wdth=80` | Set the design-space location. |
| `RUNEBENDER_MASTER=<name>` | Make this master active, by its style name. |
| `RUNEBENDER_SHOW_LAYERS=1` | Turn on the eye of every layer of the open glyph. |
| `RUNEBENDER_LAYER=<name>` | Edit this layer of the open glyph, by its name in the Layers panel. |
| `RUNEBENDER_BACKGROUND=0` | Hide the background layers. |
| `RUNEBENDER_MARK_CLOUD=1` | Show the mark cloud and expand the Background section. |
| `RUNEBENDER_REFERENCE=<name>` | Fill the Reference field with this glyph name. |
| `RUNEBENDER_TEXT=<text>` | Start a text session in the editor with this text. |
| `RUNEBENDER_TEXT_FEATURES_DISABLED=<tag,...>` | Turn off these OpenType features in the text session. |
| `RUNEBENDER_TEXT_SCRIPT=<tag>` | Shape the text session with this OpenType script tag. |
| `RUNEBENDER_TEXT_LANGUAGE=<tag>` | Shape the text session with this OpenType language tag. |
| `RUNEBENDER_TEXT_SELECTION=<start>:<end>` | Select this range of the text session. |
| `RUNEBENDER_PREVIEW_TEXT=<text>` | Set the text of the proof strip. |
| `RUNEBENDER_PREVIEW_BLUR=<radius>` | Blur the proof strip by this radius, from 0 to 8. |
| `RUNEBENDER_PREVIEW_INVERT=1` | Invert the proof strip. |
| `RUNEBENDER_PREVIEW=<pieces\|model>` | In a capture, show this view of the proof strip; `model` waits for the first drawing of the trained font. |
| `RUNEBENDER_NEURAL_STATUS=<text>` | In a capture, show this training status in the Neural section. |
| `RUNEBENDER_PROOF_VIEW=<1\|toggle\|before\|waterfall\|text>` | Open the proof view: `1` opens Compare, `toggle` and `before` open Toggle on the right-hand or left-hand revision, `waterfall` and `text` open those pages. |
| `RUNEBENDER_PROOF_DARK=1` | Open the proof page in dark mode. |
| `RUNEBENDER_PROOF_TEXT=<text>` | Set a custom sample of at most 4096 characters for the reading proof. |
| `RUNEBENDER_PROOF_MENU=1` | Open the sample menu of the reading proof. |
| `RUNEBENDER_PROOF_SAMPLE=1` | With `RUNEBENDER_GLYPH`, create and select an in-memory sample proposal for the proof view. |
| `RUNEBENDER_LABEL_SAMPLE=<n>` | With `RUNEBENDER_GLYPH`, select this sample of the label tool. |
| `RUNEBENDER_SCRIPT_DRAFT=<code>` | Open a script draft with this content in the Scripts pane. |
| `RUNEBENDER_SCRIPT_NAME=<name>` | Name the script draft; the default is `headless-recipe.py`. |
| `RUNEBENDER_SCRIPT_PARAMETERS=<json>` | Set the parameters of the script draft. |
| `RUNEBENDER_CHAT_SAMPLE=<1\|listening\|detail\|busy\|models>` | Fill the Chat pane with a sample exchange; the named values show the open microphone, an open detail, a running tool or the model list. |
| `RUNEBENDER_MODEL=<dir>` | Load the outline model in this folder. |
| `RUNEBENDER_PROPOSAL_PREVIEW=<task>` | Show the review overlay of the proposal with this task name. |
| `RUNEBENDER_NODES=<file>` | Open this graph file. |
| `RUNEBENDER_NODES_CONTENT_FIXTURE=1` | Open the fixed code-and-image graph layout that interface reviews use. |
| `RUNEBENDER_MODE=graph` | Start in the Graph view. |
| `RUNEBENDER_GRAPH_SCRIPT=<index>` | In a capture of the Graph view, add a code node with this example script. |
| `RUNEBENDER_GRAPH_EXPANDED=1` | In a capture of the Graph view, show the first proof image expanded. |
| `RUNEBENDER_IN_WINDOW_MENU=1` | On macOS, show the in-window menu that the other platforms use. |
| `RUNEBENDER_MENU_OPEN=<title>` | Open the in-window menu with this title. |
| `RUNEBENDER_FRAME_STATS=1` | In a window, render every frame and report the frame cadence on stderr. |
| `RUNEBENDER_FRAME_TIMES=<1\|path>` | In a window, record frame times without a change of pacing: `1` writes to stderr, a path replaces that file, and the footer shows the last second. |
| `RUNEBENDER_SPECIMEN=<path>` | Attach this raster specimen image at launch, as if dropped onto the Glyph Grid. |
| `RUNEBENDER_SPECIMEN_STATE=<ready\|streaming\|complete>` | In a capture with `RUNEBENDER_SPECIMEN`, set the specimen theater stage from the document's drawn glyphs. |

### Variables that other code reads

Other code reads these variables where it uses them: editor views and tools, platform code, the command line, the font engine and the tests.
A test checks that this section and the previous one name every `RUNEBENDER_*` variable in the workspace's Rust source and benchmarks.

| Variable | Effect |
| --- | --- |
| `RUNEBENDER_PYTHON=<path>` | The Python executable that runs recipes and graph code nodes. |
| `RUNEBENDER_FONT_ML=<path>` | The `font-ml` executable. |
| `RUNEBENDER_AI_DEVICE=<device>` | The device that graph model nodes request; the default is `auto`. |
| `RUNEBENDER_CORE=<path>` | The executable that Chat runs for its tools; the default is the editor itself. |
| `RUNEBENDER_CHAT_ENDPOINT=<url>` | An OpenAI-compatible chat server to use instead of a local model. |
| `RUNEBENDER_CHAT_MODEL=<name>` | The model name sent to `RUNEBENDER_CHAT_ENDPOINT`; the default is `font-ml`. |
| `RUNEBENDER_DISABLE_UPDATES=1` | Disable Sparkle update checks for this launch. |
| `RUNEBENDER_MODELS_DIR=<dir>` | The folder of Virtua sketch models; the default is `~/runebender/models`. |
| `RUNEBENDER_SKETCH_REPOSITORY=<dir>` | The sketch runtime checkout, instead of the one in `runtime.json`. |
| `RUNEBENDER_SKETCH_CHECKPOINT=<dir>` | The sketch checkpoint for a request that selects no model package. |
| `RUNEBENDER_SAMPLE_SHAPES=<dir>` | The sample shapes UFO of the Shapes pane. |
| `RUNEBENDER_THEME=<id>` | Override the editor’s default theme with this ID. |
| `RUNEBENDER_THEME_PATH=<dir>[:<dir>]` | More folders of theme files. |
| `RUNEBENDER_WORKING_COPY_DIR=<dir>` | Override the private cache directory for imported working copies. |
| `RUNEBENDER_WEB_DIR=<dir>` | Browser sidecar: the directory of editor assets containing `index.html`. |
| `RUNEBENDER_EDITOR_ZOOM=<zoom>` | In a capture, frame the editor canvas at this zoom. |
| `RUNEBENDER_DEBUG_BACKDROP=1` | On macOS, report the state of the window backdrop on stderr. |
| `RUNEBENDER_LIVE_SESSION=<socket>` | The live editor session that the `runebender agent` commands and the Chat runner use. |
| `RUNEBENDER_DOCS=<dir>[:<dir>]` | More folders for the documentation search of the agent commands. |
| `RUNEBENDER_CONTEXT_PATH=<dir>[:<dir>]` | More folders of personal design context files. |
| `RUNEBENDER_MODELS=<dir>` | The model folder; the default is `~/Runebender/models`. |
| `RUNEBENDER_MODEL_PATHS=<dir>[:<dir>]` | More model folders. |
| `RUNEBENDER_LLAMA_SERVER=<path>` | The `llama-server` executable. |
| `RUNEBENDER_WHISPER_SERVER=<path>` | The `whisper-server` executable. |
| `RUNEBENDER_WHISPER_MODEL=<file>` | The speech model for voice input. |
| `RUNEBENDER_TEST_FONTS=<dir>` | Tests: the Virtua Grotesk `sources` folder for the full-font tests and the `layout_tables` benchmark. |
| `RUNEBENDER_AMIRI_DESIGNSPACE=<file>` | Tests: a designspace of Amiri for the ignored timing test and the benchmark of the layout tables. |
| `RUNEBENDER_BENCH_FONT=<path>` | Frame probe: the designspace or UFO to measure. |
| `RUNEBENDER_BENCH_GLYPH=<name>` | Frame probe: the glyph to open; the default is `a`. |
| `RUNEBENDER_BENCH_OVERVIEW=1` | Frame probe: measure the overview grid instead of a point drag. |
| `RUNEBENDER_BENCH_REPEAT=<count>` | Frame probe: repeat the edit and its rebuild for a sampling profiler; in the overview, repeat a switch of master. |
| `RUNEBENDER_BENCH_OPEN=<count>` | Frame probe, in the overview: open and close a glyph this many times for a sampling profiler. |
| `RUNEBENDER_BENCH_TEXT=<text>` | Frame probe: time the text line of a composition with this text. |
| `RUNEBENDER_BENCH_GLYPHS=<count>[,<count>]` | Large-font benchmark: the glyph counts of the fixtures. |
| `RUNEBENDER_BENCH_KEEP=<dir>` | Large-font benchmark: keep the fixture of each size in this folder. |
| `RUNEBENDER_REAL_LLAMA=<gguf>` | Ignored test: start `llama-server` with this model and ask one question. |
| `RUNEBENDER_REAL_WHISPER=<wav>` | Ignored test: transcribe this 16 kHz mono file with `whisper-server`. |
| `RUNEBENDER_REAL_MICROPHONE=1` | Ignored test: record two seconds from the default input. |
| `RUNEBENDER_REAL_VOICE=<designspace>` | Ignored test: run voice input from the microphone to the Chat field. |
| `RUNEBENDER_REAL_CHAT_FONT=<designspace>` | Ignored test: run one Chat turn against the shared model server. |
| `RUNEBENDER_REAL_CHAT_MODEL=<name>` | Ignored test: the model for that Chat turn. |
| `RUNEBENDER_RECIPE_EXAMPLES=<dir>` | Tests: the recipe examples folder; the default is `tests/fixtures/recipes`. |
| `RUNEBENDER_SCRIPT_FONT=<ttf>` | Ignored test: the font that the specimen script starters render. |
| `RUNEBENDER_SCRIPT_OUT=<dir>` | Ignored test: keep the specimen script images in this folder. |
| `RUNEBENDER_ANNOTATED_MCP_RENDER=<path>` | Tests: write the annotated proof scene of the live tools to this PNG file. |
| `RUNEBENDER_ANNOTATED_PAGE_RENDER=<path>` | Tests: write the annotated proof page to this PNG file. |
| `RUNEBENDER_HEADER_RENDER=<path>` | Tests: write the proof page header to this PNG file. |
| `RUNEBENDER_PENCIL_RENDER=<path>` | Tests: write the proof pencil ink to this PNG file. |
| `RUNEBENDER_GRID_FIT_PROOFS=<dir>` | Tests: write the grid fit images to this folder. |
| `RUNEBENDER_GRID_LABEL_PROOF=<path>` | Tests: write the grid caption image to this PNG file. |
| `RUNEBENDER_MISSING_GLYPHS_PROOF=<path>` | Tests: write the missing-glyphs popover to this PNG file. |
| `RUNEBENDER_SEARCH_PROOF=<path>` | Tests: write the glyph search scene to this image file. |
| `RUNEBENDER_METABALL_PROOF_DIR=<dir>` | Tests: write the metaball panel images to this folder. |
| `RUNEBENDER_NODES_PROOFS=<dir>` | Tests: write the graph comparison images to this folder. |
| `RUNEBENDER_RESIZE_EVIDENCE=<dir>` | Tests: write the splitter images to this folder. |
| `RUNEBENDER_HOI_PROOF_DIR=<dir>` | Tests: write the higher-order interpolation proofs to this folder. |
