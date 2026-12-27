// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The glyph grid: one canvas island that paints every visible cell.
//!
//! This is one widget that paints all
//! cells into one scene, not a widget per cell. It owns scroll offset and
//! selection, and reports open/select events to the app.

use crate::application::state::workspace::{
    AxisPreviewState, GridPreview, SpecimenPhase, SpecimenSpotlight, SpecimenTheater,
};
use std::cell::{Ref, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use masonry::accesskit::{Action, Node, NodeId, Role};
use masonry::core::keyboard::{Key, KeyState, NamedKey};
use masonry::core::{
    AccessCtx, AccessEvent, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, PaintCtx, PointerButton,
    PointerButtonEvent, PointerEvent, PointerScrollEvent, PropertiesMut, PropertiesRef,
    RegisterCtx, ScrollDelta, TextEvent, Widget, WidgetMut, WidgetPod,
};
use masonry::imaging::Painter;
use masonry::kurbo::{Affine, Axis, Point, Rect, Shape, Size, Stroke};
use masonry::layout::{LenReq, Length};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Color, Pod, ViewCtx};

use crate::application::design::theme::Palette;
use crate::application::design::{
    GRID_CELL_SELECTED_SHADOW_OFFSET, GRID_CELL_SHADOW_OFFSET, Space, Stroke as DesignStroke,
};
use crate::application::state::font_model::FontModel;
use crate::application::views::render::px32;
use crate::application::widgets::text_label::{self, Anchor};
use runebender::outline::glyph_paths::round_units;

const GAP: f64 = 8.0;
const INSET: f64 = 8.0;
/// Match the visible left inset to the space above and below the caption ink.
const LABEL_INSET_X: f64 = 8.0;
/// Lift the line boxes slightly so the visible text sits centered in the footer.
const LABEL_TOP: f64 = 4.0;
const LABEL_BOTTOM: f64 = 6.0;
const LABEL_GAP: f64 = 0.0;

/// Caption size, line count, and total height for a base-width cell.
///
/// This is intentionally independent of a particular glyph: GPUI reserves
/// the same two-line block for every full-size cell, leaving the Unicode line
/// empty for an unencoded glyph, so outlines do not jump between neighbours.
///
/// A grid where no glyph has a code point, such as a neural source, has no
/// Unicode line to keep, so its block is one line shorter.
fn cell_label_metrics(width: f64, detail: bool, encoded: bool) -> (f64, usize, f64) {
    let (size, lines) = if width < 48.0 {
        (0.0, 0)
    } else if width < 90.0 {
        (13.0, 1)
    } else {
        (13.0, usize::from(detail) + if encoded { 2 } else { 1 })
    };
    let line = (size * 1.10_f64).ceil();
    let height = if lines == 0 {
        0.0
    } else {
        LABEL_TOP + line * lines as f64 + LABEL_GAP * (lines - 1) as f64 + LABEL_BOTTOM
    };
    (size, lines, height)
}

/// Column span for a glyph, from name length and advance/upm (matches gpui).
fn column_span(name: &str, advance: f64, upm: f64) -> usize {
    let name_span = match name.chars().count() {
        0..=14 => 1,
        15..=26 => 2,
        _ => 3,
    };
    let ratio = if upm > 0.0 { advance / upm } else { 0.0 };
    let width_span = if ratio <= 1.5 {
        1
    } else if ratio <= 2.8 {
        2
    } else if ratio <= 4.0 {
        3
    } else {
        4
    };
    name_span.max(width_span)
}

fn detail_caption(codepoint: Option<char>, advance: f64) -> String {
    let mut out = String::new();
    write_detail_caption(&mut out, codepoint, advance);
    out
}

fn write_detail_caption(out: &mut String, codepoint: Option<char>, advance: f64) {
    use std::fmt::Write as _;
    out.clear();
    let category = codepoint
        .map(|c| runebender::analysis::category::GlyphCategory::from_codepoint(c).display_name())
        .unwrap_or("Unencoded");
    let _ = write!(out, "{category} \u{00b7} {advance:.0}");
}

/// Measure once when cells refresh, rather than shaping every label during scrolling or hit tests.
fn caption_widths(name: &str, codepoint: Option<char>, advance: f64) -> [f64; 3] {
    use std::fmt::Write as _;
    // The UI face and caption size are fixed. Cache only scalar widths so a large
    // CJK inventory (up to 65,535 glyphs × 3 labels) never thrashes the cache on one refresh.
    const MAX_CACHED_WIDTHS: usize = 262_144;
    fn measured(text: &str) -> f64 {
        thread_local! {
            static WIDTHS: RefCell<std::collections::HashMap<String, f64>> = RefCell::default();
        }
        WIDTHS.with(|cache| {
            if let Some(width) = cache.borrow().get(text) {
                return *width;
            }
            let width = text_label::width(text, 13.0);
            if text.len() <= 128 {
                let mut widths = cache.borrow_mut();
                if widths.len() >= MAX_CACHED_WIDTHS {
                    widths.clear();
                }
                widths.insert(text.to_owned(), width);
            }
            width
        })
    }
    thread_local! {
        static SCRATCH: RefCell<String> = RefCell::new(String::with_capacity(48));
    }
    let name_width = measured(name);
    SCRATCH.with(|scratch| {
        let mut scratch = scratch.borrow_mut();
        let unicode_width = codepoint.map_or(0.0, |cp| {
            scratch.clear();
            let _ = write!(scratch, "U+{:04X}", cp as u32);
            measured(&scratch)
        });
        write_detail_caption(&mut scratch, codepoint, advance);
        let detail_width = measured(&scratch);
        [name_width, unicode_width, detail_width]
    })
}

/// Pack (cell-index, span) items into rows of `cols` columns; the last cell
/// of each row grows to fill the remainder (matches gpui `pack_spans`).
fn pack_spans(spans: &[(usize, usize)], cols: usize) -> Vec<Vec<(usize, usize)>> {
    let cols = cols.max(1);
    let mut rows: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut row: Vec<(usize, usize)> = Vec::new();
    let mut used = 0_usize;
    for &(item, span) in spans {
        let span = span.clamp(1, cols);
        if used + span > cols && !row.is_empty() {
            if let Some(last) = row.last_mut() {
                last.1 += cols - used;
            }
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        row.push((item, span));
        used += span;
        if used == cols {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
    }
    if !row.is_empty() {
        if let Some(last) = row.last_mut() {
            last.1 += cols - used;
        }
        rows.push(row);
    }
    rows
}

/// Pack like [`pack_spans`], but share a short row's spare columns among all
/// its cells rather than giving them to the last one, so no tile in a filled
/// grid stands out for its position alone.
fn pack_spans_evenly(spans: &[(usize, usize)], cols: usize) -> Vec<Vec<(usize, usize)>> {
    let cols = cols.max(1);
    let natural: std::collections::HashMap<usize, usize> = spans
        .iter()
        .map(|&(item, span)| (item, span.clamp(1, cols)))
        .collect();
    let mut rows = pack_spans(spans, cols);
    for row in &mut rows {
        for cell in row.iter_mut() {
            cell.1 = natural.get(&cell.0).copied().unwrap_or(1);
        }
        let used: usize = row.iter().map(|cell| cell.1).sum();
        let count = row.len();
        for extra in 0..cols.saturating_sub(used) {
            row[extra % count].1 += 1;
        }
    }
    rows
}

/// Width over height of an outline's ink; 1 for an empty or flat outline.
fn ink_aspect(bounds: Rect) -> f64 {
    if bounds.height() < 1.0 || bounds.width() < 1.0 {
        1.0
    } else {
        bounds.width() / bounds.height()
    }
}

/// A reference drawing from the bundled UI font, never part of the document.
/// Missing characters and whitespace have no drawing; do not substitute `.notdef`.
fn reference_outline(character: char) -> Option<Arc<kurbo::BezPath>> {
    use skrifa::{
        MetadataProvider as _,
        instance::{LocationRef, Size},
        outline::{DrawSettings, OutlinePen},
    };
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Pen(kurbo::BezPath);
    impl OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.move_to((f64::from(x), f64::from(y)));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.line_to((f64::from(x), f64::from(y)));
        }
        fn quad_to(&mut self, x: f32, y: f32, x1: f32, y1: f32) {
            self.0
                .quad_to((f64::from(x), f64::from(y)), (f64::from(x1), f64::from(y1)));
        }
        fn curve_to(&mut self, x: f32, y: f32, x1: f32, y1: f32, x2: f32, y2: f32) {
            self.0.curve_to(
                (f64::from(x), f64::from(y)),
                (f64::from(x1), f64::from(y1)),
                (f64::from(x2), f64::from(y2)),
            );
        }
        fn close(&mut self) {
            self.0.close_path();
        }
    }
    thread_local! {
        static REFERENCES: RefCell<HashMap<char, Option<Arc<kurbo::BezPath>>>> = RefCell::new(HashMap::new());
    }
    REFERENCES.with(|cache| {
        cache
            .borrow_mut()
            .entry(character)
            .or_insert_with(|| {
                if character.is_whitespace() || character.is_control() {
                    return None;
                }
                let font = skrifa::FontRef::new(crate::application::views::UI_FONT).ok()?;
                let glyph = font.charmap().map(character)?;
                if glyph == skrifa::GlyphId::NOTDEF {
                    return None;
                }
                let mut pen = Pen::default();
                font.outline_glyphs()
                    .get(glyph)?
                    .draw(
                        DrawSettings::unhinted(Size::new(1000.0), LocationRef::default()),
                        &mut pen,
                    )
                    .ok()?;
                (!pen.0.elements().is_empty()).then(|| Arc::new(pen.0))
            })
            .clone()
    })
}

/// Empty cells use a question mark when their character is unknown or uncovered.
/// Known nonprinting characters remain blank rather than suggesting visible ink.
fn empty_cell_reference(character: Option<char>) -> Option<Arc<kurbo::BezPath>> {
    if character.is_some_and(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    character
        .and_then(reference_outline)
        .or_else(|| reference_outline('?'))
}

/// One drawable cell: what the grid needs without touching the font model.
#[derive(Clone)]
pub(crate) struct Cell {
    pub index: usize,
    pub name: Arc<str>,
    pub codepoint: Option<char>,
    pub outline: Arc<kurbo::BezPath>,
    pub advance: f64,
    pub mark: Option<Color>,
    caption_widths: [f64; 3],
    /// Width over height of the ink, measured once; 1 for an empty cell.
    aspect: f64,
}

/// The vertical metrics the cell preview is scaled against.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct CellMetrics {
    /// Target cell edge length in px.
    pub cell: f64,
    /// Fit the closest column and row counts in the narrower editor rail.
    pub compact: bool,
    /// Distance in font units from the preview center down to the shared baseline.
    pub baseline_offset: f64,
    pub upm: f64,
    /// Detail view: a third line under the name with the category and advance.
    ///
    /// This rides in the metrics rather than being its own parameter
    /// because adding one field to the widget means editing the widget
    /// struct, the view struct, `build`, `rebuild` and the constructor's
    /// signature, in five places, for a bool.
    pub detail: bool,
}

pub(crate) fn cells_of(font: &FontModel, palette: &Palette) -> Vec<Cell> {
    (0..font.glyphs.len())
        .map(|index| cell_of(font, index, palette))
        .collect()
}

/// The cell for one glyph entry; `index` must be in range.
pub(crate) fn cell_of(font: &FontModel, index: usize, palette: &Palette) -> Cell {
    let g = &font.glyphs[index];
    Cell {
        index,
        name: Arc::from(g.name.as_str()),
        codepoint: g.codepoint,
        outline: g.outline.clone(),
        advance: g.advance,
        mark: g.mark.as_deref().and_then(|m| palette.mark(m)),
        caption_widths: caption_widths(&g.name, g.codepoint, g.advance),
        aspect: ink_aspect(g.ink),
    }
}

/// Tile face, drawing ink, and keyline for the theme's mark treatment.
/// Selection keeps its own treatment regardless of whether ordinary marks fill their tiles.
fn cell_colors(palette: &Palette, mark: Option<Color>, selected: bool) -> (Color, Color, Color) {
    if selected {
        (
            palette.selected_grid_cell_bg(),
            palette.selected_content_ink(),
            palette.outline,
        )
    } else if let Some(mark) = mark {
        if palette.mark_style.uses_footer_layout() {
            (
                palette.grid_cell_background,
                palette.glyph_ink,
                palette.outline,
            )
        } else if palette.marks_filled {
            (
                mark,
                palette.mark_ink.unwrap_or(palette.text),
                palette.mark_outline.unwrap_or(palette.outline),
            )
        } else {
            (palette.grid_cell_background, mark, mark)
        }
    } else {
        (
            palette.grid_cell_background,
            palette.glyph_ink,
            palette.outline,
        )
    }
}

/// What the grid reports upward.
#[derive(Debug)]
pub(crate) enum GridEvent {
    Selected {
        index: usize,
        cmd: bool,
        shift: bool,
    },
    Open(usize),
}

/// Geometry shared by painting, scrolling and hit testing until a layout input changes.
///
/// Retaining the cells makes pointer identity a safe cache key, including across replacement.
struct GridLayout {
    cells: Arc<Vec<Cell>>,
    metrics: CellMetrics,
    size: Size,
    theater_height: f64,
    encoded: bool,
    columns: usize,
    fill: Option<(usize, usize)>,
    rows: Arc<Vec<Vec<(usize, usize)>>>,
}

#[derive(Clone, PartialEq)]
struct AccessCell {
    position: usize,
    index: usize,
    row: usize,
    column: usize,
    span: usize,
    bounds: Rect,
    name: Arc<str>,
    codepoint: Option<char>,
    selected: bool,
}

// The parent draws all cells and handles pointer hit testing and AccessKit actions.
// Each mounted cell only contributes to the accessibility tree.
struct AccessibleGlyph(AccessCell);

impl Widget for AccessibleGlyph {
    type Action = ();

    fn accepts_pointer_interaction(&self) -> bool {
        false
    }

    fn register_children(&mut self, _: &mut RegisterCtx<'_>) {}

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }

    fn measure(
        &mut self,
        _: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        _: Axis,
        _: LenReq,
        _: Option<Length>,
    ) -> Length {
        Length::ZERO
    }

    fn layout(&mut self, _: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, _: Size) {}

    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, _: &mut Painter<'_>) {}

    fn accessibility_role(&self) -> Role {
        Role::GridCell
    }

    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, node: &mut Node) {
        let cell = &self.0;
        node.set_label(cell.name.as_ref());
        if let Some(codepoint) = cell.codepoint {
            node.set_description(format!("U+{:04X}", u32::from(codepoint)));
        }
        node.set_selected(cell.selected);
        node.set_row_index(cell.row);
        node.set_column_index(cell.column);
        node.set_column_span(cell.span);
        node.add_action(Action::Click);
        node.add_action(Action::Focus);
    }
}

pub(crate) struct GridWidget {
    cells: Arc<Vec<Cell>>,
    metrics: CellMetrics,
    palette: Arc<Palette>,
    selected: Option<usize>,
    multi: Arc<std::collections::HashSet<usize>>,
    preview: Option<Arc<GridPreview>>,
    visible_hint: Option<Arc<crate::application::state::workspace::VisibleCellsHint>>,
    specimen_theater: Option<Arc<SpecimenTheater>>,
    scroll: f64,
    /// Unconsumed logical-pixel travel from a high-resolution trackpad.
    ///
    /// Pixel scroll events arrive much more frequently than mouse-wheel line
    /// events. Accumulating them prevents every tiny event from becoming a
    /// complete row jump while retaining the grid's row-snapped viewport.
    pixel_scroll_remainder: f64,
    size: Size,
    /// The pointer is over the grid, which is when the scroll thumb shows.
    hovered: bool,
    layout: RefCell<Option<GridLayout>>,
    // Key mounted children by displayed slot, because a glyph can occupy multiple slots.
    access_cells: BTreeMap<usize, (AccessCell, WidgetPod<AccessibleGlyph>)>,
    access_rows: BTreeMap<usize, NodeId>,
}

impl GridWidget {
    fn visible_access_cells(&self) -> Vec<AccessCell> {
        let rows = self.packed();
        let visible = self.visible_row_range();
        let mut cells = Vec::new();
        for (row, packed) in rows
            .iter()
            .enumerate()
            .skip(visible.start)
            .take(visible.len())
        {
            let (top, bottom) = self.row_bounds(row);
            let mut column = 0;
            let mut x = self.inset_x();
            for &(position, span) in packed {
                let width = self.cell_width(span);
                let cell = &self.cells[position];
                cells.push(AccessCell {
                    position,
                    index: cell.index,
                    row,
                    column,
                    span,
                    bounds: Rect::new(x, top, x + width, bottom),
                    name: cell.name.clone(),
                    codepoint: cell.codepoint,
                    selected: self.selected == Some(cell.index) || self.multi.contains(&cell.index),
                });
                column += span;
                x += width + GAP;
            }
        }
        cells
    }

    fn sync_access_cells(mut grid: WidgetMut<'_, Self>) {
        let visible = grid.widget.visible_access_cells();
        let mut previous = std::mem::take(&mut grid.widget.access_cells);
        let mut added = false;
        let mut moved = false;
        let mut rows = BTreeSet::new();
        for cell in visible {
            rows.insert(cell.row);
            let pod = if let Some((old, mut pod)) = previous.remove(&cell.position) {
                if old != cell {
                    moved |= old.bounds != cell.bounds;
                    let mut child = grid.ctx.get_mut(&mut pod);
                    child.widget.0 = cell.clone();
                    child.ctx.request_accessibility_update();
                }
                pod
            } else {
                added = true;
                WidgetPod::new(AccessibleGlyph(cell.clone()))
            };
            grid.widget.access_cells.insert(cell.position, (cell, pod));
        }
        for (_, pod) in previous.into_values() {
            grid.ctx.remove_child(pod);
        }
        grid.widget.access_rows.retain(|row, _| rows.contains(row));
        for row in rows {
            grid.widget
                .access_rows
                .entry(row)
                .or_insert_with(AccessCtx::next_node_id);
        }
        if added {
            grid.ctx.children_changed();
        } else if moved {
            grid.ctx.request_layout();
        }
        grid.ctx.request_accessibility_update();
    }

    fn layout_data(&self) -> Ref<'_, GridLayout> {
        let theater_height = self.theater_height();
        let mut cached = self.layout.borrow_mut();
        if cached.as_ref().is_none_or(|layout| {
            !Arc::ptr_eq(&layout.cells, &self.cells)
                || layout.metrics != self.metrics
                || layout.size != self.size
                || (layout.theater_height - theater_height).abs() > f64::EPSILON
        }) {
            *cached = Some(self.compute_layout());
        }
        drop(cached);
        Ref::map(self.layout.borrow(), |cached| {
            cached.as_ref().expect("the grid layout was just computed")
        })
    }

    fn theater_height(&self) -> f64 {
        if self.specimen_theater.is_none()
            || self.metrics.compact
            || self.size.width < 360.0
            || self.size.height < 360.0
        {
            return 0.0;
        }
        (self.size.height * 0.37).clamp(196.0, 248.0).round()
    }

    fn grid_top(&self) -> f64 {
        INSET + self.theater_height()
    }

    fn available_grid_height(&self) -> f64 {
        (self.size.height - self.grid_top() - INSET).max(1.0)
    }

    fn theater_stage_rect(&self) -> Option<Rect> {
        let stage_h = self.theater_height();
        if stage_h <= GAP {
            return None;
        }
        Some(Rect::new(
            INSET,
            INSET,
            (self.size.width - INSET).max(INSET),
            INSET + stage_h - GAP,
        ))
    }

    fn theater_subrects(&self) -> Option<(Rect, Rect, Rect, Rect, Rect)> {
        let stage = self.theater_stage_rect()?;
        let pad = Space::Md.px();
        let header_h = 26.0;
        let strip_h = 46.0;
        let header = Rect::new(stage.x0, stage.y0, stage.x1, stage.y0 + header_h);
        let strip = Rect::new(
            stage.x0 + pad,
            (stage.y1 - pad - strip_h).max(header.y1 + pad),
            stage.x1 - pad,
            stage.y1 - pad,
        );
        let mid_top = header.y1 + pad;
        let mid_bottom = (strip.y0 - pad).max(mid_top + 1.0);
        let mid_w = (stage.width() - 2.0 * pad).max(1.0);
        let spotlight_w = (mid_w * 0.31).clamp(144.0, 232.0).round();
        let plate_w = (mid_w - spotlight_w - GAP).max(1.0);
        let plate = Rect::new(
            stage.x0 + pad,
            mid_top,
            stage.x0 + pad + plate_w,
            mid_bottom,
        );
        let spotlight = Rect::new(plate.x1 + GAP, mid_top, stage.x1 - pad, mid_bottom);
        Some((stage, header, plate, spotlight, strip))
    }

    fn compute_layout(&self) -> GridLayout {
        let encoded = self.cells.iter().any(|cell| cell.codepoint.is_some());
        let fills = !self.cells.is_empty() && !encoded;
        let labels = |edge| cell_label_metrics(edge, self.metrics.detail, encoded);
        let pack = |columns: usize| {
            let edge = self.column_width(columns);
            let span_width = |span: usize| edge * span as f64 + GAP * span.saturating_sub(1) as f64;
            let lines = labels(edge).1;
            // Without a Unicode line, the detail line sits one line up.
            let shown = if lines > 1 && !encoded {
                lines + 1
            } else {
                lines
            };
            let spans: Vec<_> = self
                .cells
                .iter()
                .enumerate()
                .map(|(i, cell)| {
                    let label_width = cell.caption_widths[..shown.min(3)]
                        .iter()
                        .copied()
                        .fold(0.0, f64::max);
                    let label_span = if lines == 0 {
                        1
                    } else {
                        (1..=columns)
                            .find(|&span| span_width(span) >= label_width + 2.0 * LABEL_INSET_X)
                            .unwrap_or(columns)
                    };
                    let shape_span = if fills {
                        usize::try_from(round_units(cell.aspect.round()))
                            .unwrap_or(1)
                            .clamp(1, columns)
                    } else {
                        column_span(&cell.name, cell.advance, self.metrics.upm)
                    };
                    (i, shape_span.max(label_span))
                })
                .collect();
            if fills {
                pack_spans_evenly(&spans, columns)
            } else {
                pack_spans(&spans, columns)
            }
        };
        let slider_columns = self.slider_columns();
        let mut columns = slider_columns;
        let mut rows = None;
        let mut fill = None;
        if fills {
            let available = self.available_grid_height();
            for candidate in 1..=slider_columns {
                let packed = pack(candidate);
                let edge = self.column_width(candidate);
                let natural = edge + labels(edge).2;
                let height =
                    packed.len() as f64 * natural + GAP * packed.len().saturating_sub(1) as f64;
                if height <= available {
                    columns = candidate;
                    fill = Some((columns, packed.len()));
                    rows = Some(packed);
                    break;
                }
                if candidate == slider_columns {
                    rows = Some(packed);
                }
            }
        }
        GridLayout {
            cells: self.cells.clone(),
            metrics: self.metrics,
            size: self.size,
            theater_height: self.theater_height(),
            encoded,
            columns,
            fill,
            rows: Arc::new(rows.unwrap_or_else(|| pack(columns))),
        }
    }

    fn columns(&self) -> usize {
        self.layout_data().columns
    }

    /// The fewest columns whose natural-height rows fit, for an unencoded overview.
    fn fill_layout(&self) -> Option<(usize, usize)> {
        self.layout_data().fill
    }

    fn slider_columns(&self) -> usize {
        let ideal = (self.size.width - 2.0 * INSET + GAP) / (self.metrics.cell + GAP);
        // The compact rail fits the nearest count instead of dropping a column
        // whenever its target size is a few pixels larger than the fitted size.
        let count = if self.metrics.compact {
            ideal.round()
        } else {
            ideal.floor()
        };
        usize::try_from(round_units(count)).unwrap_or(1).max(1)
    }

    /// Whether any glyph in the grid has a code point to caption.
    fn encoded(&self) -> bool {
        self.layout_data().encoded
    }

    fn column_width(&self, columns: usize) -> f64 {
        // Distribute the remainder across columns in both overview and rail.
        // Painting and pointer hit testing use this same fitted width.
        let columns = columns as f64;
        let edge = ((self.size.width - 2.0 * INSET - GAP * (columns - 1.0)) / columns).max(1.0);
        if self.metrics.compact {
            edge.floor()
        } else {
            edge
        }
    }

    fn cell_width(&self, span: usize) -> f64 {
        let edge = self.column_width(self.columns());
        edge * span as f64 + GAP * (span.saturating_sub(1)) as f64
    }

    /// Packed rows of (cell-index-in-self.cells, span).
    fn packed(&self) -> Arc<Vec<Vec<(usize, usize)>>> {
        self.layout_data().rows.clone()
    }

    fn row_pitch(&self) -> f64 {
        self.cell_height() + GAP
    }

    /// Fit complete rows using the same size-dependent caption in both grids.
    fn fitted_row_count(&self) -> usize {
        if let Some((_, rows)) = self.fill_layout() {
            return rows.max(1);
        }
        let caption = cell_label_metrics(self.cell_width(1), self.metrics.detail, self.encoded()).2;
        let target = self.cell_width(1) + caption;
        let available = self.available_grid_height();
        let ideal_rows = (available + GAP) / (target + GAP);
        let rows = if self.metrics.compact {
            ideal_rows.round()
        } else {
            ideal_rows.floor()
        }
        .max(1.0);
        usize::try_from(round_units(rows)).unwrap_or(1).max(1)
    }

    fn cell_height(&self) -> f64 {
        let rows = self.fitted_row_count() as f64;
        let available = self.available_grid_height();
        // Keep the fractional remainder: flooring every row leaves enough
        // spare pixels at small slider sizes to expose the next row.
        // A filled grid stretches its rows down the whole space, so no empty band is left
        // below the last row.
        ((available - GAP * (rows - 1.0)) / rows).max(1.0)
    }

    fn inset_x(&self) -> f64 {
        if !self.metrics.compact {
            return INSET;
        }
        let width = self.columns() as f64 * (self.cell_width(1) + GAP) - GAP;
        ((self.size.width - width) / 2.0).floor().max(0.0)
    }

    fn content_height(&self, rows: usize) -> f64 {
        self.grid_top() + INSET + rows as f64 * self.row_pitch() - GAP
    }

    fn visible_rows(&self) -> usize {
        self.fitted_row_count()
    }

    /// The same complete rows are painted and available to pointer hit testing.
    fn visible_row_range(&self) -> std::ops::Range<usize> {
        let first = self.scroll_row();
        first..first.saturating_add(self.visible_rows())
    }

    fn preview_transform(
        &self,
        rect: Rect,
        outline: &kurbo::BezPath,
        advance: f64,
        scale: f64,
    ) -> Affine {
        let baseline = rect.center().y + scale * self.metrics.baseline_offset;
        let center = if advance > 0.0 {
            advance * 0.5
        } else {
            outline.bounding_box().center().x
        };
        sort_transform(rect.center().x, center, baseline, scale)
    }

    /// Snap each fitted row's edges together so painting and pointer bounds agree.
    fn row_bounds(&self, row: usize) -> (f64, f64) {
        let top = self.grid_top() + row as f64 * self.row_pitch() - self.scroll;
        (top.round(), (top + self.cell_height()).round())
    }

    fn scroll_row(&self) -> usize {
        usize::try_from(round_units(self.scroll / self.row_pitch())).unwrap_or(0)
    }

    fn max_scroll_row(&self, rows: usize) -> usize {
        rows.saturating_sub(self.visible_rows())
    }

    fn max_scroll(&self, rows: usize) -> f64 {
        self.max_scroll_row(rows) as f64 * self.row_pitch()
    }

    fn set_scroll_row(&mut self, row: usize, rows: usize) {
        self.scroll = row.min(self.max_scroll_row(rows)) as f64 * self.row_pitch();
    }

    /// Move by complete rows, matching GPUI's row-quantized wheel behavior.
    fn scroll_rows(&mut self, delta_y: f64, rows: usize) -> bool {
        if delta_y == 0.0 {
            return false;
        }
        let visible = self.visible_rows();
        let step = usize::try_from(round_units(
            (delta_y / self.row_pitch()).abs().ceil().max(1.0),
        ))
        .unwrap_or(1)
        .clamp(1, visible);
        let current = self.scroll_row();
        let next = if delta_y > 0.0 {
            current.saturating_sub(step)
        } else {
            current.saturating_add(step).min(self.max_scroll_row(rows))
        };
        self.set_scroll_row(next, rows);
        next != current
    }

    /// Accumulate high-resolution trackpad travel before moving complete rows.
    fn scroll_pixels(&mut self, delta_y: f64, rows: usize) -> bool {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return false;
        }
        // Do not make a new gesture in the opposite direction first cancel a
        // stale fraction of a row from the previous gesture.
        if self.pixel_scroll_remainder != 0.0
            && self.pixel_scroll_remainder.signum() != delta_y.signum()
        {
            self.pixel_scroll_remainder = 0.0;
        }
        self.pixel_scroll_remainder += delta_y;

        let pitch = self.row_pitch().max(1.0);
        let step = usize::try_from(round_units(
            (self.pixel_scroll_remainder.abs() / pitch).floor(),
        ))
        .unwrap_or(0)
        .min(self.visible_rows());
        if step == 0 {
            return false;
        }

        let consumed = self.pixel_scroll_remainder.signum() * step as f64 * pitch;
        self.pixel_scroll_remainder -= consumed;
        let changed = self.scroll_rows(consumed, rows);
        if !changed {
            // Momentum at an edge must not leave a large hidden balance that
            // makes the next gesture in the other direction feel unresponsive.
            self.pixel_scroll_remainder = 0.0;
        }
        changed
    }

    /// Replace the display cells, resetting the viewport only when their order changes.
    ///
    /// `filtered_cells` can return a new `Arc` on a Xilem rebuild. Pointer identity
    /// therefore cannot distinguish a routine rebuild from a changed filter, and using
    /// it as that distinction made every selection update snap the grid back to the top.
    fn update_cells(&mut self, cells: Arc<Vec<Cell>>) {
        let order_changed = self.cells.len() != cells.len()
            || self
                .cells
                .iter()
                .zip(cells.iter())
                .any(|(old, new)| old.index != new.index);
        self.cells = cells;
        if order_changed {
            self.scroll = 0.0;
            self.pixel_scroll_remainder = 0.0;
        }
    }

    /// Scroll the grid just enough to keep the primary selected cell fully visible.
    pub(crate) fn reveal_selected(&mut self) {
        if self.size.height <= 0.0 {
            return;
        }
        let Some(target) = self
            .selected
            .and_then(|selected| self.cells.iter().position(|cell| cell.index == selected))
        else {
            return;
        };
        let rows = self.packed();
        if let Some(row) = rows
            .iter()
            .position(|packed| packed.iter().any(|(cell, _)| *cell == target))
        {
            let first = self.scroll_row();
            let visible = self.visible_rows();
            if row < first {
                self.set_scroll_row(row, rows.len());
            } else if row >= first + visible {
                self.set_scroll_row(row + 1 - visible, rows.len());
            }
        }
    }

    /// Move the primary selection in display order and keep it fully visible.
    fn step_selection(&mut self, offset: isize) -> Option<usize> {
        let current = self
            .selected
            .and_then(|selected| self.cells.iter().position(|cell| cell.index == selected));
        let last = self.cells.len().checked_sub(1)?;
        let target = match current {
            Some(position) => position.saturating_add_signed(offset).min(last),
            None if offset < 0 => last,
            None => 0,
        };
        if current == Some(target) {
            return None;
        }
        self.pixel_scroll_remainder = 0.0;
        let index = self.cells[target].index;
        self.selected = Some(index);
        self.multi = Arc::default();
        self.reveal_selected();
        Some(index)
    }
}

impl GridWidget {
    fn cell_index_at(&self, p: Point) -> Option<usize> {
        let top = self.grid_top();
        let outside_rows = p.y < top || p.y >= self.size.height - INSET;
        if p.x < self.inset_x() || outside_rows {
            return None;
        }
        let pitch = self.row_pitch();
        // Edges snap by at most half a pixel; admit the snapped top edge,
        // then reject the gap using the same bounds as painting.
        let r = ((p.y + self.scroll - top + 0.5) / pitch).floor();
        if r < 0.0 {
            return None;
        }
        let rows = self.packed();
        let row_index = usize::try_from(round_units(r)).ok()?;
        if !self.visible_row_range().contains(&row_index) {
            return None;
        }
        let row = rows.get(row_index)?;
        let (row_top, row_bottom) = self.row_bounds(row_index);
        if p.y < row_top || p.y > row_bottom {
            return None;
        }
        let mut x = self.inset_x();
        for &(ci, span) in row {
            let w = self.cell_width(span);
            if p.x >= x && p.x <= x + w {
                return self.cells.get(ci).map(|c| c.index);
            }
            x += w + GAP;
        }
        None
    }

    fn paint_specimen_theater(
        &self,
        painter: &mut Painter<'_>,
        pal: &Palette,
        theater: &SpecimenTheater,
        tile_radius: f64,
    ) {
        let Some((stage, header, plate, spotlight, strip)) = self.theater_subrects() else {
            return;
        };
        let radius = tile_radius.min(stage.width().min(stage.height()) / 2.0);
        let hairline = DesignStroke::Hairline.px();
        let half = hairline / 2.0;

        painter
            .fill(
                crate::application::design::hard_shadow_path(
                    stage,
                    radius,
                    GRID_CELL_SHADOW_OFFSET,
                ),
                pal.cell_shadow(),
            )
            .draw();
        if radius > 0.0 {
            painter
                .fill(stage.to_rounded_rect(radius), pal.panel)
                .draw();
            painter.push_fill_clip(stage.to_rounded_rect(radius));
        } else {
            painter.fill(stage, pal.panel).draw();
            painter.push_fill_clip(stage);
        }

        // Top header bar with live phase indicator, stage caption, counter, and progress rail.
        painter.fill(header, pal.grid_footer_background).draw();
        let status_color = match theater.phase {
            SpecimenPhase::Complete => pal
                .mark("green")
                .unwrap_or_else(|| pal.role("continuityG2")),
            SpecimenPhase::Streaming => pal.mark("purple").unwrap_or_else(|| pal.role("component")),
            SpecimenPhase::Scanning | SpecimenPhase::Ready => pal.role("selection"),
        };
        let header_pad = Space::Md.px();
        let dot_r = (pal.control_radius * 0.6).clamp(2.5, 4.0);
        let center_y = header.center().y;
        painter
            .fill(
                kurbo::Circle::new(Point::new(header.x0 + header_pad + dot_r, center_y), dot_r),
                status_color,
            )
            .draw();

        let caption_size = pal.typography.caption_size;
        let right_text = match theater.phase {
            SpecimenPhase::Complete => {
                format!("{} glyphs \u{00b7} Complete", theater.displayed_count)
            }
            _ if theater.displayed_count > 0 => match &theater.spotlight {
                Some(spot) => format!(
                    "{} / {} \u{00b7} {}",
                    theater.displayed_count, theater.expected_total, spot.name
                ),
                None => format!(
                    "{} / {} glyphs",
                    theater.displayed_count, theater.expected_total
                ),
            },
            _ => format!("0 / {} glyphs", theater.expected_total),
        };
        let right_color = match theater.phase {
            SpecimenPhase::Complete => status_color,
            _ if theater.displayed_count > 0 => pal.metrics_value(),
            _ => pal.text_muted,
        };
        let right_w = text_label::width(&right_text, caption_size);
        text_label::draw(
            painter,
            Point::new(header.x1 - header_pad, center_y),
            &right_text,
            caption_size,
            right_color,
            Anchor::End,
        );

        let title_x = header.x0 + header_pad + dot_r * 2.0 + Space::Sm.px() + 2.0;
        let title_max = (header.x1 - header_pad - right_w - Space::Md.px() - title_x).max(0.0);
        let title_text = "Specimen Theater";
        let title_w = text_label::width(title_text, caption_size);
        text_label::draw_elided(
            painter,
            Point::new(title_x, center_y),
            title_text,
            caption_size,
            pal.text,
            Anchor::Start,
            title_max,
        );
        let stage_x = title_x + title_w;
        let stage_max = (title_max - title_w).max(0.0);
        if stage_max > 24.0 {
            let suffix = format!(" \u{00b7} {}", theater.stage_text);
            text_label::draw_elided(
                painter,
                Point::new(stage_x, center_y),
                &suffix,
                caption_size,
                pal.text_muted,
                Anchor::Start,
                stage_max,
            );
        }

        // Progress rail flush along the bottom of the header band.
        let rail_h = pal.stroke_emphasis;
        let rail_rect = Rect::new(header.x0, header.y1 - rail_h, header.x1, header.y1);
        painter
            .fill(
                rail_rect,
                pal.slider_track().with_alpha(pal.opacity.preview_ground),
            )
            .draw();
        let fill_w = header.width() * theater.progress_fraction.clamp(0.0, 1.0);
        if fill_w > 0.0 {
            painter
                .fill(
                    Rect::new(header.x0, header.y1 - rail_h, header.x0 + fill_w, header.y1),
                    status_color,
                )
                .draw();
        }

        Self::paint_theater_plate(painter, pal, theater, plate);
        Self::paint_theater_spotlight(painter, pal, theater, spotlight);
        Self::paint_theater_preview_strip(painter, pal, theater, strip);

        painter.pop_clip();

        let stroke_rect = stage.inset(-half);
        if radius > half {
            painter
                .stroke(
                    stroke_rect.to_rounded_rect(radius - half),
                    &Stroke::new(hairline),
                    pal.outline,
                )
                .draw();
        } else {
            painter
                .stroke(stroke_rect, &Stroke::new(hairline), pal.outline)
                .draw();
        }
    }

    fn paint_theater_plate(
        painter: &mut Painter<'_>,
        pal: &Palette,
        theater: &SpecimenTheater,
        plate: Rect,
    ) {
        let control_r = pal
            .control_radius
            .min(plate.width().min(plate.height()) / 2.0);
        let hairline = DesignStroke::Hairline.px();
        let half = hairline / 2.0;
        let footer_h = 18.0;

        if control_r > 0.0 {
            painter
                .fill(plate.to_rounded_rect(control_r), pal.canvas)
                .draw();
            painter.push_fill_clip(plate.to_rounded_rect(control_r));
        } else {
            painter.fill(plate, pal.canvas).draw();
            painter.push_fill_clip(plate);
        }

        let image_area = Rect::new(
            plate.x0 + Space::Sm.px(),
            plate.y0 + Space::Sm.px(),
            (plate.x1 - Space::Sm.px()).max(plate.x0 + Space::Sm.px() + 1.0),
            (plate.y1 - footer_h - Space::Sm.px()).max(plate.y0 + Space::Sm.px() + 1.0),
        );

        if let Some(image) = &theater.image
            && image.width > 0
            && image.height > 0
        {
            let img_w = f64::from(image.width);
            let img_h = f64::from(image.height);
            let scale = (image_area.width() / img_w)
                .min(image_area.height() / img_h)
                .max(1e-4);
            let draw_w = img_w * scale;
            let draw_h = img_h * scale;
            let fitted = Rect::from_center_size(image_area.center(), (draw_w, draw_h));
            let inner_r = Space::Xs.px().min(draw_w.min(draw_h) / 2.0);

            painter.push_fill_clip(fitted.to_rounded_rect(inner_r));
            painter.draw_image(
                image,
                Affine::translate((fitted.x0, fitted.y0)) * Affine::scale(scale),
            );

            if let Some(summary) = &theater.scan_summary {
                let scan_w = f64::from(summary.image_width_px.max(theater.image_width_px).max(1));
                let scan_h = f64::from(summary.image_height_px.max(theater.image_height_px).max(1));
                let sx = fitted.width() / scan_w;
                let sy = fitted.height() / scan_h;

                let baseline_color = pal.role("metricsLine").with_alpha(pal.opacity.guideline);
                for line in &summary.lines {
                    let y = fitted.y0 + f64::from(line.baseline_px) * sy;
                    painter
                        .stroke(
                            kurbo::Line::new(Point::new(fitted.x0, y), Point::new(fitted.x1, y)),
                            &Stroke::new(hairline),
                            baseline_color,
                        )
                        .draw();
                }

                let boxes = &summary.char_boxes;
                let lit_boxes = match theater.phase {
                    SpecimenPhase::Complete => boxes.len(),
                    _ if theater.displayed_count == 0 => 0,
                    _ => {
                        let ratio =
                            theater.displayed_count as f64 / theater.expected_total.max(1) as f64;
                        let count = round_units((ratio * boxes.len() as f64).round().max(1.0));
                        usize::try_from(count).unwrap_or(0).min(boxes.len())
                    }
                };
                let active_box = match theater.phase {
                    SpecimenPhase::Streaming if lit_boxes > 0 => Some(
                        lit_boxes
                            .saturating_sub(1)
                            .min(boxes.len().saturating_sub(1)),
                    ),
                    SpecimenPhase::Ready if !boxes.is_empty() => Some(0),
                    _ => None,
                };
                let traced_accent = pal.mark("purple").unwrap_or_else(|| pal.role("component"));
                let traced_fill = traced_accent.with_alpha(pal.opacity.selection_fill);
                let traced_stroke = traced_accent.with_alpha(pal.opacity.selection_line);
                let idle_stroke = pal.outline.with_alpha(pal.opacity.preview_ground);

                for (idx, char_box) in boxes.iter().enumerate() {
                    let [bx, by, bw, bh] = char_box.rect_px;
                    let rect = Rect::new(
                        fitted.x0 + f64::from(bx) * sx,
                        fitted.y0 + f64::from(by) * sy,
                        fitted.x0 + f64::from(bx + bw) * sx,
                        fitted.y0 + f64::from(by + bh) * sy,
                    );
                    if active_box == Some(idx) {
                        continue;
                    }
                    if idx < lit_boxes {
                        painter.fill(rect, traced_fill).draw();
                        painter
                            .stroke(rect, &Stroke::new(hairline), traced_stroke)
                            .draw();
                    } else {
                        painter
                            .stroke(rect, &Stroke::new(hairline), idle_stroke)
                            .draw();
                    }
                }
                if let Some(active_idx) = active_box
                    && let Some(char_box) = boxes.get(active_idx)
                {
                    let [bx, by, bw, bh] = char_box.rect_px;
                    let rect = Rect::new(
                        fitted.x0 + f64::from(bx) * sx,
                        fitted.y0 + f64::from(by) * sy,
                        fitted.x0 + f64::from(bx + bw) * sx,
                        fitted.y0 + f64::from(by + bh) * sy,
                    )
                    .inflate(1.0, 1.0);
                    let active_color = pal.role("selection");
                    painter
                        .fill(rect, active_color.with_alpha(pal.opacity.selection_fill))
                        .draw();
                    painter
                        .stroke(rect, &Stroke::new(pal.stroke_emphasis), active_color)
                        .draw();
                }
            }
            painter.pop_clip();
        } else {
            text_label::draw(
                painter,
                image_area.center(),
                "Specimen sheet loaded",
                pal.typography.caption_size,
                pal.text_muted,
                Anchor::Middle,
            );
        }

        // Bottom telemetry bar of the specimen plate.
        let footer = Rect::new(plate.x0, plate.y1 - footer_h, plate.x1, plate.y1);
        painter.fill(footer, pal.grid_footer_background).draw();
        painter
            .stroke(
                kurbo::Line::new(
                    Point::new(plate.x0, footer.y0 + half),
                    Point::new(plate.x1, footer.y0 + half),
                ),
                &Stroke::new(hairline),
                pal.divider,
            )
            .draw();

        let micro = pal.typography.micro_size;
        let pad_x = Space::Sm.px() + 2.0;
        let stats = match &theater.scan_summary {
            Some(summary) if summary.detected_lines > 0 => format!(
                "{} lines \u{00b7} ~{} shapes \u{00b7} {}\u{00d7}{}",
                summary.detected_lines,
                summary.estimated_glyphs,
                theater.image_width_px,
                theater.image_height_px
            ),
            _ if theater.image_width_px > 0 => {
                format!(
                    "{}\u{00d7}{} px",
                    theater.image_width_px, theater.image_height_px
                )
            }
            _ => "Live session".into(),
        };
        let stats_w = text_label::width(&stats, micro);
        text_label::draw(
            painter,
            Point::new(footer.x1 - pad_x, footer.center().y),
            &stats,
            micro,
            pal.text_subdued,
            Anchor::End,
        );
        let name_max = (footer.width() - 2.0 * pad_x - stats_w - Space::Sm.px()).max(0.0);
        text_label::draw_elided(
            painter,
            Point::new(footer.x0 + pad_x, footer.center().y),
            &theater.file_name,
            micro,
            pal.text_muted,
            Anchor::Start,
            name_max,
        );

        painter.pop_clip();

        let stroke_rect = plate.inset(-half);
        if control_r > half {
            painter
                .stroke(
                    stroke_rect.to_rounded_rect(control_r - half),
                    &Stroke::new(hairline),
                    pal.outline,
                )
                .draw();
        } else {
            painter
                .stroke(stroke_rect, &Stroke::new(hairline), pal.outline)
                .draw();
        }
    }

    fn paint_theater_spotlight(
        painter: &mut Painter<'_>,
        pal: &Palette,
        theater: &SpecimenTheater,
        spotlight: Rect,
    ) {
        let control_r = pal
            .control_radius
            .min(spotlight.width().min(spotlight.height()) / 2.0);
        let hairline = DesignStroke::Hairline.px();
        let half = hairline / 2.0;
        let footer_h = 18.0;

        if control_r > 0.0 {
            painter
                .fill(spotlight.to_rounded_rect(control_r), pal.edit_canvas)
                .draw();
            painter.push_fill_clip(spotlight.to_rounded_rect(control_r));
        } else {
            painter.fill(spotlight, pal.edit_canvas).draw();
            painter.push_fill_clip(spotlight);
        }

        let canvas = Rect::new(
            spotlight.x0,
            spotlight.y0,
            spotlight.x1,
            spotlight.y1 - footer_h,
        );
        let micro = pal.typography.micro_size;
        let pad_x = Space::Sm.px() + 2.0;

        if let Some(spot) = &theater.spotlight {
            Self::paint_spotlight_glyph(painter, pal, canvas, spot);
            let badge = if spot.underlay.is_some() {
                "Spotlight \u{00b7} Scan + Vector"
            } else {
                "Spotlight"
            };
            text_label::draw_elided(
                painter,
                Point::new(canvas.x0 + pad_x, canvas.y0 + Space::Md.px()),
                badge,
                micro,
                pal.text_subdued,
                Anchor::Start,
                (canvas.width() - 2.0 * pad_x).max(0.0),
            );
        } else {
            let guide = pal.metrics_line().with_alpha(pal.opacity.underlay);
            let cap_y = canvas.y0 + canvas.height() * 0.28;
            let base_y = canvas.y0 + canvas.height() * 0.76;
            for y in [cap_y, base_y] {
                painter
                    .stroke(
                        kurbo::Line::new(Point::new(canvas.x0, y), Point::new(canvas.x1, y)),
                        &Stroke::new(hairline),
                        guide,
                    )
                    .draw();
            }
            if let Some(reference) = reference_outline('H') {
                let scale = (base_y - cap_y) / 720.0;
                let center_x = reference.bounding_box().center().x;
                let affine = sort_transform(canvas.center().x, center_x, base_y, scale);
                painter
                    .fill(&*reference, pal.grid_reference_ink(pal.glyph_ink))
                    .transform(affine)
                    .draw();
            }
            text_label::draw(
                painter,
                Point::new(canvas.x0 + pad_x, canvas.y0 + Space::Md.px()),
                "Spotlight",
                micro,
                pal.text_subdued,
                Anchor::Start,
            );
        }

        // Bottom caption band of the Spotlight card.
        let footer = Rect::new(
            spotlight.x0,
            spotlight.y1 - footer_h,
            spotlight.x1,
            spotlight.y1,
        );
        painter.fill(footer, pal.grid_footer_background).draw();
        painter
            .stroke(
                kurbo::Line::new(
                    Point::new(spotlight.x0, footer.y0 + half),
                    Point::new(spotlight.x1, footer.y0 + half),
                ),
                &Stroke::new(hairline),
                pal.divider,
            )
            .draw();

        if let Some(spot) = &theater.spotlight {
            let telemetry = if spot.point_count > 0 && spot.contour_count > 0 {
                format!("{}c \u{00b7} {} pts", spot.contour_count, spot.point_count)
            } else if spot.point_count > 0 {
                format!("{} pts", spot.point_count)
            } else {
                format!("w {:.0}", spot.advance)
            };
            let telemetry_w = text_label::width(&telemetry, micro);
            text_label::draw(
                painter,
                Point::new(footer.x1 - pad_x, footer.center().y),
                &telemetry,
                micro,
                pal.text_muted,
                Anchor::End,
            );
            let title = match spot.codepoint {
                Some(cp) => format!("{} \u{00b7} U+{:04X}", spot.name, u32::from(cp)),
                None => spot.name.to_string(),
            };
            let title_max = (footer.width() - 2.0 * pad_x - telemetry_w - Space::Sm.px()).max(0.0);
            text_label::draw_elided(
                painter,
                Point::new(footer.x0 + pad_x, footer.center().y),
                &title,
                micro,
                pal.text,
                Anchor::Start,
                title_max,
            );
        } else {
            text_label::draw_elided(
                painter,
                footer.center(),
                "Awaiting first glyph",
                micro,
                pal.text_subdued,
                Anchor::Middle,
                (footer.width() - 2.0 * pad_x).max(0.0),
            );
        }

        painter.pop_clip();

        let border = match theater.phase {
            SpecimenPhase::Streaming if theater.spotlight.is_some() => pal
                .mark("purple")
                .unwrap_or_else(|| pal.role("component"))
                .with_alpha(pal.opacity.selection_line),
            SpecimenPhase::Complete if theater.spotlight.is_some() => pal
                .mark("green")
                .unwrap_or(pal.outline)
                .with_alpha(pal.opacity.selection_line),
            _ => pal.outline,
        };
        let stroke_rect = spotlight.inset(-half);
        if control_r > half {
            painter
                .stroke(
                    stroke_rect.to_rounded_rect(control_r - half),
                    &Stroke::new(hairline),
                    border,
                )
                .draw();
        } else {
            painter
                .stroke(stroke_rect, &Stroke::new(hairline), border)
                .draw();
        }
    }

    fn paint_spotlight_glyph(
        painter: &mut Painter<'_>,
        pal: &Palette,
        canvas: Rect,
        spot: &SpecimenSpotlight,
    ) {
        let hairline = DesignStroke::Hairline.px();
        let draw_top = canvas.y0 + 18.0;
        let draw_bottom = (canvas.y1 - Space::Sm.px()).max(draw_top + 1.0);
        let draw_h = (draw_bottom - draw_top).max(1.0);
        let draw_w = (canvas.width() - 2.0 * Space::Md.px()).max(1.0);

        let bbox = spot.outline.bounding_box();
        let top_metric = spot.ascender.max(spot.cap_height).max(bbox.y1);
        let bot_metric = spot.descender.min(0.0).min(bbox.y0);
        let v_span = (top_metric - bot_metric).max(spot.upm * 0.75).max(1.0);
        let h_span = bbox
            .width()
            .max(spot.advance * 0.85)
            .max(spot.upm * 0.35)
            .max(1.0);
        let scale = (draw_h / v_span).min(draw_w / h_span) * 0.92;
        let mid_font_y = (top_metric + bot_metric) * 0.5;
        let draw_center_y = (draw_top + draw_bottom) * 0.5;
        let baseline = draw_center_y + mid_font_y * scale;
        let center_x = if bbox.width() > 1.0 {
            bbox.center().x
        } else {
            spot.advance * 0.5
        };
        let affine = sort_transform(canvas.center().x, center_x, baseline, scale);

        let metric_color = pal.metrics_line().with_alpha(pal.opacity.guideline);
        for metric_y in [0.0, spot.x_height, spot.cap_height] {
            let screen_y = baseline - metric_y * scale;
            if screen_y >= canvas.y0 && screen_y <= canvas.y1 {
                painter
                    .stroke(
                        kurbo::Line::new(
                            Point::new(canvas.x0, screen_y),
                            Point::new(canvas.x1, screen_y),
                        ),
                        &Stroke::new(hairline),
                        metric_color,
                    )
                    .draw();
            }
        }

        painter.push_fill_clip(canvas);
        if let Some(underlay) = &spot.underlay {
            painter.draw_image(&underlay.data, affine * underlay.to_glyph);
            painter
                .fill(&*spot.outline, pal.outline_fill())
                .transform(affine)
                .draw();
            painter
                .stroke(
                    &(affine * (*spot.outline).clone()),
                    &Stroke::new(hairline),
                    pal.role("pathStroke"),
                )
                .draw();
        } else {
            painter
                .fill(&*spot.outline, pal.selected_content_ink())
                .transform(affine)
                .draw();
            painter
                .stroke(
                    &(affine * (*spot.outline).clone()),
                    &Stroke::new(hairline),
                    pal.mark("purple")
                        .unwrap_or_else(|| pal.role("component"))
                        .with_alpha(pal.opacity.guideline),
                )
                .draw();
        }
        painter.pop_clip();
    }

    fn paint_theater_preview_strip(
        painter: &mut Painter<'_>,
        pal: &Palette,
        theater: &SpecimenTheater,
        strip: Rect,
    ) {
        let control_r = pal
            .control_radius
            .min(strip.width().min(strip.height()) / 2.0);
        let hairline = DesignStroke::Hairline.px();
        let half = hairline / 2.0;

        if control_r > 0.0 {
            painter
                .fill(strip.to_rounded_rect(control_r), pal.proof_strip)
                .draw();
            painter.push_fill_clip(strip.to_rounded_rect(control_r));
        } else {
            painter.fill(strip, pal.proof_strip).draw();
            painter.push_fill_clip(strip);
        }

        let pad_x = Space::Md.px();
        let micro = pal.typography.micro_size;
        let tag = "Live Preview";
        let tag_w = text_label::width(tag, micro);
        let tag_rect = Rect::new(strip.x0, strip.y0, strip.x0 + tag_w + 2.0 * pad_x, strip.y1);
        text_label::draw(
            painter,
            Point::new(strip.x0 + pad_x, strip.center().y),
            tag,
            micro,
            pal.text_subdued,
            Anchor::Start,
        );
        painter
            .stroke(
                kurbo::Line::new(
                    Point::new(tag_rect.x1 + half, strip.y0 + Space::Sm.px()),
                    Point::new(tag_rect.x1 + half, strip.y1 - Space::Sm.px()),
                ),
                &Stroke::new(hairline),
                pal.divider,
            )
            .draw();

        let text_area = Rect::new(
            tag_rect.x1 + pad_x,
            strip.y0 + Space::Sm.px(),
            (strip.x1 - pad_x).max(tag_rect.x1 + pad_x + 1.0),
            strip.y1 - Space::Sm.px(),
        );
        let upm = theater.preview_upm.max(1.0);
        let v_span = (theater.preview_ascender - theater.preview_descender)
            .max(upm)
            .max(1.0);
        let v_scale = (text_area.height() / v_span) * 0.88;
        let total_adv: f64 = theater.preview_glyphs.iter().map(|g| g.advance).sum();
        let scale = if total_adv > 0.0 {
            let h_scale = (text_area.width() - Space::Md.px()).max(1.0) / total_adv;
            v_scale.min(h_scale)
        } else {
            v_scale
        };
        let baseline = text_area.center().y
            + ((theater.preview_ascender + theater.preview_descender) * 0.5) * scale;

        painter
            .stroke(
                kurbo::Line::new(
                    Point::new(text_area.x0, baseline),
                    Point::new(text_area.x1, baseline),
                ),
                &Stroke::new(hairline),
                pal.metrics_line().with_alpha(pal.opacity.underlay),
            )
            .draw();

        if !theater.preview_glyphs.is_empty() {
            let mut cursor_x = text_area.x0;
            painter.push_fill_clip(text_area);
            for glyph in &theater.preview_glyphs {
                if !glyph.outline.elements().is_empty() {
                    let color = if glyph.is_spotlight && theater.phase == SpecimenPhase::Streaming {
                        pal.role("selection")
                    } else {
                        pal.proof_ink()
                    };
                    let affine = Affine::new([scale, 0.0, 0.0, -scale, cursor_x, baseline]);
                    painter
                        .fill(&*glyph.outline, color)
                        .transform(affine)
                        .draw();
                }
                cursor_x += glyph.advance * scale;
            }
            if theater.phase == SpecimenPhase::Streaming {
                let caret_x = (cursor_x + Space::Xs.px()).min(text_area.x1 - pal.stroke_emphasis);
                let caret_top =
                    (baseline - theater.preview_ascender * 0.82 * scale).max(text_area.y0);
                let caret_bottom = (baseline + 2.0).min(text_area.y1);
                painter
                    .stroke(
                        kurbo::Line::new(
                            Point::new(caret_x, caret_top),
                            Point::new(caret_x, caret_bottom),
                        ),
                        &Stroke::new(pal.stroke_emphasis),
                        pal.role("textCursor"),
                    )
                    .draw();
            }
            painter.pop_clip();
        } else {
            text_label::draw_elided(
                painter,
                Point::new(text_area.x0, text_area.center().y),
                "Words render here live as traced glyphs stream into the font",
                pal.typography.caption_size,
                pal.text_muted,
                Anchor::Start,
                text_area.width(),
            );
        }

        painter.pop_clip();

        let stroke_rect = strip.inset(-half);
        if control_r > half {
            painter
                .stroke(
                    stroke_rect.to_rounded_rect(control_r - half),
                    &Stroke::new(hairline),
                    pal.outline,
                )
                .draw();
        } else {
            painter
                .stroke(stroke_rect, &Stroke::new(hairline), pal.outline)
                .draw();
        }
    }
}

impl Widget for GridWidget {
    type Action = GridEvent;

    fn accepts_focus(&self) -> bool {
        true
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        for (_, pod) in self.access_cells.values_mut() {
            ctx.register_child(pod);
        }
    }

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        _axis: Axis,
        len_req: LenReq,
        _cross_length: Option<Length>,
    ) -> Length {
        crate::application::design::canvas_measure(len_req)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        if self.size != size {
            self.pixel_scroll_remainder = 0.0;
        }
        let scroll_row = self.scroll_row();
        self.size = size;
        self.set_scroll_row(scroll_row, self.packed().len());
        let visible = self.visible_access_cells();
        if visible.len() != self.access_cells.len()
            || visible.iter().any(|cell| {
                self.access_cells
                    .get(&cell.position)
                    .is_none_or(|(old, _)| old != cell)
            })
        {
            ctx.mutate_self_later(|mut grid| Self::sync_access_cells(grid.downcast()));
        }
        for (cell, pod) in self.access_cells.values_mut() {
            ctx.run_layout(pod, cell.bounds.size());
            ctx.place_child(pod, cell.bounds.origin());
        }
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let _timer = crate::application::services::frame_times::PaintTimer::start();
        let rows = self.packed();
        let total = rows.len();
        self.set_scroll_row(self.scroll_row(), total);
        let pal = &self.palette;
        let tile_radius = crate::application::design::areas::grid_tile_radius(pal, INSET);
        let encoded = self.encoded();
        let caption = cell_label_metrics(self.cell_width(1), self.metrics.detail, encoded);
        let (label_size, label_lines, block) = if caption.2 < self.cell_height() {
            caption
        } else {
            (0.0, 0, 0.0)
        };
        let line = (label_size * 1.10).ceil();
        painter.fill_rect(self.size.to_rect(), pal.grid_bg());

        if let Some(theater) = &self.specimen_theater {
            self.paint_specimen_theater(painter, pal, theater, tile_radius);
        }

        // Keep cell paint inside the fitted-row area, including the last
        // row's shadow, without clipping the grid's own ground.
        // A widget-level clip also clipped that ground,
        // letting the parent panel show as mismatched strips above and below.
        let grid_top = self.grid_top();
        let inset = INSET;
        painter.push_fill_clip(Rect::new(
            0.0,
            grid_top,
            self.size.width,
            (self.size.height - inset + GRID_CELL_SELECTED_SHADOW_OFFSET)
                .min(self.size.height)
                .max(grid_top),
        ));

        // Pixel rounding can leave room for the top edge of another row in
        // the bottom gutter. Only complete fitted rows belong to this viewport.
        let visible = self.visible_row_range();
        if let Some(hint) = &self.visible_hint {
            let first = rows
                .get(visible.start)
                .and_then(|row| row.first())
                .map_or(0, |&(ci, _)| ci);
            let last = visible
                .end
                .checked_sub(1)
                .and_then(|idx| rows.get(idx))
                .and_then(|row| row.last())
                .map_or(first, |&(ci, _)| ci + 1);
            hint.set(first, last);
        }
        for (r, row) in rows
            .iter()
            .enumerate()
            .skip(visible.start)
            .take(visible.len())
        {
            let (y, bottom) = self.row_bounds(r);
            let mut x = self.inset_x();
            for &(ci, span) in row {
                let w = self.cell_width(span);
                let rect = Rect::new(x, y, x + w, bottom);
                x += w + GAP;
                let Some(cell) = self.cells.get(ci) else {
                    continue;
                };
                let selected = self.selected == Some(cell.index);
                let multi = self.multi.contains(&cell.index);

                // Selected and multi-selected read the same: one fill, one
                // ring, and one width.
                let picked = selected || multi;
                let (bg, ink, border) = cell_colors(pal, cell.mark, picked);
                // A hard lower-left shadow lifts each tile from the recessed
                // grid ground. Selection gets one extra pixel without changing
                // the tile's layout or hit geometry.
                let shadow_offset = if picked {
                    GRID_CELL_SELECTED_SHADOW_OFFSET
                } else {
                    GRID_CELL_SHADOW_OFFSET
                };
                let radius = tile_radius.min(rect.width().min(rect.height()) / 2.0);
                painter
                    .fill(
                        crate::application::design::hard_shadow_path(rect, radius, shadow_offset),
                        pal.cell_shadow(),
                    )
                    .draw();
                if radius > 0.0 {
                    painter.fill(rect.to_rounded_rect(radius), bg).draw();
                } else {
                    painter.fill(rect, bg).draw();
                }
                let width = DesignStroke::Hairline.px();
                let half = width / 2.0;

                // In Footer mark mode, divide the tile between the neutral top glyph preview
                // and the bottom metadata band, filling only the footer with the mark color
                // (preserved even when selected so semantic status is never hidden).
                // At small sizes in either grid, show a corner status dot when there is no caption.
                let mark_style = pal.mark_style;
                let is_footer_style = mark_style.uses_footer_layout();
                // Footer-style selection changes the keyline color without changing its width.
                let stroke_color = if picked && is_footer_style {
                    pal.role("gridSelected")
                } else {
                    border
                };
                let footer_mode = is_footer_style && block > 0.0;
                if footer_mode {
                    let divider_y = rect.y1 - block;
                    let footer_rect = Rect::new(rect.x0, divider_y, rect.x1, rect.y1);
                    if matches!(
                        mark_style,
                        runebender::ui::theme::MarkStyle::Dot
                            | runebender::ui::theme::MarkStyle::Bar
                    ) {
                        if radius > 0.0 {
                            painter.push_fill_clip(rect.to_rounded_rect(radius));
                        } else {
                            painter.push_fill_clip(rect);
                        }
                        painter.fill(footer_rect, pal.grid_footer_background).draw();
                        painter.pop_clip();
                    }
                    if let Some(mark) = cell.mark {
                        match mark_style {
                            runebender::ui::theme::MarkStyle::Footer => {
                                if radius > 0.0 {
                                    painter.push_fill_clip(rect.to_rounded_rect(radius));
                                } else {
                                    painter.push_fill_clip(rect);
                                }
                                painter.fill(footer_rect, mark).draw();
                                painter.pop_clip();
                            }
                            runebender::ui::theme::MarkStyle::Tonal => {
                                if radius > 0.0 {
                                    painter.push_fill_clip(rect.to_rounded_rect(radius));
                                } else {
                                    painter.push_fill_clip(rect);
                                }
                                painter.fill(footer_rect, pal.tonal_mark_fill(mark)).draw();
                                painter.pop_clip();
                            }
                            runebender::ui::theme::MarkStyle::Bar => {
                                let bar_h = 3.5;
                                if radius > 0.0 {
                                    painter.push_fill_clip(rect.to_rounded_rect(radius));
                                } else {
                                    painter.push_fill_clip(rect);
                                }
                                let bar_rect =
                                    Rect::new(rect.x0, rect.y1 - bar_h, rect.x1, rect.y1);
                                painter.fill(bar_rect, pal.mark_accent(mark)).draw();
                                painter.pop_clip();
                            }
                            runebender::ui::theme::MarkStyle::Dot => {}
                            _ => {}
                        }
                    }
                    let div_y = divider_y + half;
                    painter
                        .stroke(
                            kurbo::Line::new(
                                Point::new(rect.x0 + width, div_y),
                                Point::new(rect.x1 - width, div_y),
                            ),
                            &Stroke::new(width),
                            stroke_color,
                        )
                        .draw();
                } else if is_footer_style && let Some(mark) = cell.mark {
                    let dot_r = (rect.height() * 0.08).clamp(2.0, 3.0);
                    let inset = Space::Sm.px() + dot_r;
                    let center = Point::new(rect.x1 - inset, rect.y0 + inset);
                    painter
                        .fill(kurbo::Circle::new(center, dot_r), pal.mark_accent(mark))
                        .draw();
                }

                let is_recent_wave = !picked
                    && self
                        .specimen_theater
                        .as_ref()
                        .is_some_and(|theater| theater.recent_indices.contains(&cell.index));
                let is_spotlight_cell = !picked
                    && self.specimen_theater.as_ref().is_some_and(|theater| {
                        theater
                            .spotlight
                            .as_ref()
                            .is_some_and(|spot| spot.glyph_index == cell.index)
                    });
                let stroke_width = if is_spotlight_cell || is_recent_wave {
                    pal.stroke_emphasis
                } else {
                    width
                };
                let stroke_half = stroke_width / 2.0;
                let frame_color = if is_spotlight_cell {
                    pal.role("selection")
                } else if is_recent_wave {
                    pal.mark("purple")
                        .unwrap_or_else(|| pal.role("component"))
                        .with_alpha(pal.opacity.selection_line)
                } else {
                    stroke_color
                };
                let stroke_rect = rect.inset(-stroke_half);
                // Square themes retain the rectangle path: a zero-radius
                // RoundedRect can lose later same-color draws in Vello CPU.
                // Keep the keyline inside the cell, like a layout border.
                // A centered stroke at the edge blurs into the surrounding gap.
                if radius > stroke_half {
                    painter
                        .stroke(
                            stroke_rect.to_rounded_rect(radius - stroke_half),
                            &Stroke::new(stroke_width),
                            frame_color,
                        )
                        .draw();
                } else {
                    painter
                        .stroke(stroke_rect, &Stroke::new(stroke_width), frame_color)
                        .draw();
                }

                let preview_rect = Rect::new(rect.x0, rect.y0, rect.x1, rect.y1 - block);
                let upm = self.metrics.upm.max(1.0);
                let scale = 0.60 * (self.cell_height() - block) / upm;
                let preview_ink = if picked {
                    pal.grid_selected_glyph_ink(ink)
                } else {
                    ink
                };
                painter.push_fill_clip(preview_rect.inset(-1.0));
                let instance = self.preview.as_ref().and_then(|preview| {
                    preview
                        .font
                        .outline(&cell.name, &preview.coords)
                        .ok()
                        .flatten()
                });
                let outline = instance.as_ref().unwrap_or(&cell.outline);
                if !outline.elements().is_empty() {
                    let preview =
                        self.preview_transform(preview_rect, outline, cell.advance, scale);
                    if let Some(underlay) = self
                        .specimen_theater
                        .as_ref()
                        .and_then(|theater| theater.cell_underlays.get(&cell.index))
                    {
                        painter.draw_image(&underlay.data, preview * underlay.to_glyph);
                    }
                    painter.fill(outline, preview_ink).transform(preview).draw();
                } else if let Some(reference) = empty_cell_reference(cell.codepoint) {
                    let preview =
                        self.preview_transform(preview_rect, &reference, 0.0, scale * upm / 1000.0);
                    painter
                        .fill(&*reference, pal.grid_reference_ink(preview_ink))
                        .transform(preview)
                        .draw();
                }
                painter.pop_clip();
                if label_lines == 0 {
                    continue;
                }
                let (name_color, muted) = if footer_mode && let Some(mark) = cell.mark {
                    match mark_style {
                        runebender::ui::theme::MarkStyle::Footer => {
                            let footer_ink = pal.mark_ink.unwrap_or(pal.text);
                            (footer_ink, footer_ink)
                        }
                        runebender::ui::theme::MarkStyle::Tonal => {
                            let tonal_ink = pal.tonal_mark_ink(mark);
                            (tonal_ink, tonal_ink)
                        }
                        runebender::ui::theme::MarkStyle::Bar => {
                            (ink, if picked { ink } else { self.palette.text_muted })
                        }
                        runebender::ui::theme::MarkStyle::Dot => {
                            let dot_ink = pal.mark_accent(mark);
                            (dot_ink, dot_ink)
                        }
                        _ => (ink, ink),
                    }
                } else if picked || cell.mark.is_some() {
                    (ink, ink)
                } else {
                    (ink, self.palette.text_muted)
                };
                painter.push_fill_clip(Rect::new(
                    rect.x0 + 1.0,
                    rect.y0,
                    rect.x1 - 1.0,
                    rect.y1 - 1.0,
                ));
                let top = rect.y1 - block + LABEL_TOP;
                // The text renderer anchors each caption at the center of its line box.
                let line_center = |n: f64| top + (line + LABEL_GAP) * n + line * 0.5;
                // The name sits on the last line of the name and Unicode pair, so an
                // unencoded glyph's name has no empty line below it.
                let unicode_line = encoded && label_lines > 1;
                let name_line = if unicode_line && cell.codepoint.is_none() {
                    1.0
                } else {
                    0.0
                };
                text_label::draw_elided(
                    painter,
                    Point::new(rect.x0 + LABEL_INSET_X, line_center(name_line)),
                    &cell.name,
                    px32(label_size),
                    name_color,
                    Anchor::Start,
                    (rect.width() - 2.0 * LABEL_INSET_X).max(0.0),
                );
                if unicode_line && let Some(cp) = cell.codepoint {
                    text_label::draw(
                        painter,
                        Point::new(rect.x0 + LABEL_INSET_X, line_center(1.0)),
                        &format!("U+{:04X}", cp as u32),
                        px32(label_size),
                        muted,
                        Anchor::Start,
                    );
                }
                if self.metrics.detail && label_lines > 1 {
                    let detail_line = (label_lines - 1) as f64;
                    text_label::draw(
                        painter,
                        Point::new(rect.x0 + LABEL_INSET_X, line_center(detail_line)),
                        &detail_caption(cell.codepoint, cell.advance),
                        px32(label_size),
                        muted,
                        Anchor::Start,
                    );
                }
                painter.pop_clip();
            }
        }

        // The thumb shows while the pointer is over the grid, the way
        // the portals' bars do now, and the GPUI grid has none at all.
        let max = self.max_scroll(total);
        if max > 0.0 && self.hovered {
            let track_top = grid_top;
            let track_h = (self.size.height - track_top - inset).max(1.0);
            let visible_content = (self.content_height(total) - grid_top + inset).max(1.0);
            let thumb_h = (track_h * track_h / visible_content).clamp(24.0, track_h);
            let thumb_y = track_top + (self.scroll / max) * (track_h - thumb_h);
            let width = crate::application::design::SCROLL_THUMB_WIDTH;
            let sx = self.size.width - width - 2.0;
            painter
                .fill(
                    Rect::new(sx, thumb_y, sx + width, thumb_y + thumb_h)
                        .to_rounded_rect(width / 2.0),
                    pal.text_muted.with_alpha(self.palette.opacity.scroll_thumb),
                )
                .draw();
        }
        painter.pop_clip();
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Enter(_) => {
                self.hovered = true;
                ctx.request_render();
            }
            PointerEvent::Leave(_) => {
                self.hovered = false;
                ctx.request_render();
            }
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Primary),
                state,
                ..
            }) => {
                ctx.request_focus();
                let at = ctx.local_position(state.position);
                if let Some((_, _, _, spotlight_rect, _)) = self.theater_subrects()
                    && spotlight_rect.contains(at)
                    && let Some(spot) = self
                        .specimen_theater
                        .as_ref()
                        .and_then(|theater| theater.spotlight.as_ref())
                {
                    let index = spot.glyph_index;
                    self.selected = Some(index);
                    ctx.submit_action::<GridEvent>(GridEvent::Selected {
                        index,
                        cmd: false,
                        shift: false,
                    });
                    ctx.submit_action::<GridEvent>(GridEvent::Open(index));
                    ctx.request_render();
                    ctx.request_layout();
                    ctx.set_handled();
                    return;
                }
                if let Some(index) = self.cell_index_at(at) {
                    let cmd = state.modifiers.meta() || state.modifiers.ctrl();
                    let shift = state.modifiers.shift();
                    let reopen = self.selected == Some(index) && !cmd && !shift;
                    self.selected = Some(index);
                    ctx.submit_action::<GridEvent>(GridEvent::Selected { index, cmd, shift });
                    if reopen {
                        ctx.submit_action::<GridEvent>(GridEvent::Open(index));
                    }
                    ctx.request_render();
                    ctx.request_layout();
                }
                ctx.set_handled();
            }
            PointerEvent::Scroll(PointerScrollEvent { delta, .. }) => {
                let total = self.packed().len();
                let changed = match delta {
                    // ui-events specifies these in physical pixels. Grid
                    // geometry is logical, so normalize for Retina displays
                    // before accumulating the gesture.
                    ScrollDelta::PixelDelta(p) => {
                        self.scroll_pixels(p.y / ctx.scale_factor(), total)
                    }
                    ScrollDelta::LineDelta(_, y) => {
                        self.pixel_scroll_remainder = 0.0;
                        self.scroll_rows(f64::from(*y) * self.row_pitch(), total)
                    }
                    _ => false,
                };
                if changed {
                    ctx.request_render();
                    ctx.request_layout();
                }
                ctx.set_handled();
            }
            _ => {}
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        let TextEvent::Keyboard(key) = event else {
            return;
        };
        if key.state != KeyState::Down
            || key.modifiers.meta()
            || key.modifiers.ctrl()
            || key.modifiers.alt()
            || key.modifiers.shift()
        {
            return;
        }
        if key.key == Key::Named(NamedKey::Enter) {
            if let Some(index) = self.selected
                && self.cells.iter().any(|cell| cell.index == index)
            {
                ctx.submit_action::<GridEvent>(GridEvent::Open(index));
            }
            ctx.set_handled();
            return;
        }
        let columns = isize::try_from(self.columns()).unwrap_or(isize::MAX);
        let offset = match key.key {
            Key::Named(NamedKey::ArrowLeft) => -1,
            Key::Named(NamedKey::ArrowRight) => 1,
            Key::Named(NamedKey::ArrowUp) => -columns,
            Key::Named(NamedKey::ArrowDown) => columns,
            _ => return,
        };
        if let Some(index) = self.step_selection(offset) {
            ctx.submit_action::<GridEvent>(GridEvent::Selected {
                index,
                cmd: false,
                shift: false,
            });
            ctx.request_render();
            ctx.request_layout();
        }
        // Once the grid owns focus, arrows belong to its spatial selection even
        // at an outer edge; do not let an edge press trigger a parent shortcut.
        ctx.set_handled();
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        if !matches!(event.action, Action::Click | Action::Focus) {
            return;
        }
        let Some((cell, _)) = self
            .access_cells
            .values()
            .find(|(_, pod)| pod.id() == ctx.target())
        else {
            return;
        };
        let index = cell.index;
        self.selected = Some(index);
        self.multi = Arc::default();
        ctx.request_focus();
        ctx.submit_action::<GridEvent>(GridEvent::Selected {
            index,
            cmd: false,
            shift: false,
        });
        if event.action == Action::Click {
            ctx.submit_action::<GridEvent>(GridEvent::Open(index));
        }
        ctx.request_layout();
        ctx.request_render();
        ctx.set_handled();
    }

    fn accessibility_role(&self) -> Role {
        Role::Grid
    }

    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_label("Glyph grid");
        let mut rows = BTreeMap::<usize, Vec<(usize, NodeId)>>::new();
        for (cell, pod) in self.access_cells.values() {
            rows.entry(cell.row)
                .or_default()
                .push((cell.column, pod.id().into()));
        }
        let mut children = Vec::new();
        for (row, mut cells) in rows {
            let Some(&id) = self.access_rows.get(&row) else {
                continue;
            };
            cells.sort_unstable_by_key(|(column, _)| *column);
            let mut row_node = Node::new(Role::Row);
            row_node.set_row_index(row);
            row_node.set_children(cells.into_iter().map(|(_, id)| id).collect::<Vec<_>>());
            ctx.tree_update().nodes.push((id, row_node));
            children.push(id);
        }
        node.set_children(children);
        node.set_row_count(self.packed().len());
        node.set_column_count(self.columns());
        if let Some(index) = self.selected
            && let Some((_, pod)) = self
                .access_cells
                .values()
                .find(|(cell, _)| cell.index == index)
        {
            node.set_active_descendant(pod.id().into());
        }
        let selected = self
            .selected
            .and_then(|index| self.cells.iter().find(|cell| cell.index == index));
        let selection =
            selected.map_or_else(String::new, |cell| format!("{} selected. ", cell.name));
        node.set_description(format!(
            "{selection}{} glyphs. Use the arrow keys to select and Enter to open.",
            self.cells.len()
        ));
    }

    fn children_ids(&self) -> ChildrenIds {
        self.access_cells
            .values()
            .map(|(_, pod)| pod.id())
            .collect()
    }
}

/// Place the sort on the row baseline, preserving font-unit positions.
fn sort_transform(cell_center: f64, sort_center: f64, baseline: f64, scale: f64) -> Affine {
    Affine::new([
        scale,
        0.0,
        0.0,
        -scale,
        cell_center - sort_center * scale,
        baseline,
    ])
}

// ---------------------------------------------------------------------------
// View wrapper.

pub(crate) struct GridView<F> {
    cells: Arc<Vec<Cell>>,
    metrics: CellMetrics,
    palette: Arc<Palette>,
    selected: Option<usize>,
    multi: Arc<std::collections::HashSet<usize>>,
    preview: Option<Arc<GridPreview>>,
    visible_hint: Option<Arc<crate::application::state::workspace::VisibleCellsHint>>,
    specimen_theater: Option<Arc<SpecimenTheater>>,
    on_event: F,
}

impl<F> GridView<F> {
    /// Record the painted visible cell range so axis previews can prioritize on-screen glyphs.
    pub(crate) fn axis_preview(mut self, state: &AxisPreviewState, revision: u64) -> Self {
        self.visible_hint = Some(state.visible_hint.clone());
        self.preview = state
            .compiled
            .as_ref()
            .filter(|p| p.revision == revision)
            .cloned();
        self
    }

    /// Attach the live Specimen Theater stage above the overview glyph cells.
    pub(crate) fn specimen_theater(mut self, theater: Option<Arc<SpecimenTheater>>) -> Self {
        self.specimen_theater = theater;
        self
    }
}

pub(crate) fn grid<F, Workspace: 'static>(
    cells: Arc<Vec<Cell>>,
    metrics: CellMetrics,
    palette: Arc<Palette>,
    selected: Option<usize>,
    multi: Arc<std::collections::HashSet<usize>>,
    on_event: F,
) -> GridView<F>
where
    F: Fn(&mut Workspace, GridEvent) + 'static,
{
    GridView {
        cells,
        metrics,
        palette,
        selected,
        multi,
        preview: None,
        visible_hint: None,
        specimen_theater: None,
        on_event,
    }
}

impl<F> ViewMarker for GridView<F> {}
impl<F, Workspace: 'static> View<Workspace, (), ViewCtx> for GridView<F>
where
    F: Fn(&mut Workspace, GridEvent) + 'static,
{
    type Element = Pod<GridWidget>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut Workspace) -> (Self::Element, Self::ViewState) {
        let widget = GridWidget {
            cells: self.cells.clone(),
            metrics: self.metrics,
            palette: self.palette.clone(),
            selected: self.selected,
            multi: self.multi.clone(),
            preview: self.preview.clone(),
            visible_hint: self.visible_hint.clone(),
            specimen_theater: self.specimen_theater.clone(),
            scroll: 0.0,
            pixel_scroll_remainder: 0.0,
            size: Size::ZERO,
            hovered: false,
            layout: RefCell::default(),
            access_cells: BTreeMap::new(),
            access_rows: BTreeMap::new(),
        };
        (ctx.with_action_widget(|ctx| ctx.create_pod(widget)), ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        (): &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut Workspace,
    ) {
        let mut changed = false;
        if self.metrics != prev.metrics {
            element.widget.metrics = self.metrics;
            element.widget.scroll = 0.0;
            element.widget.pixel_scroll_remainder = 0.0;
            // The rail's clip inset depends on the fitted thumbnail size.
            element.ctx.request_layout();
            changed = true;
        }
        if !Arc::ptr_eq(&self.palette, &prev.palette) {
            element.widget.palette = self.palette.clone();
            changed = true;
        }
        if !Arc::ptr_eq(&self.cells, &prev.cells) {
            element.widget.update_cells(self.cells.clone());
            changed = true;
        }
        if self.selected != prev.selected {
            element.widget.selected = self.selected;
            element.widget.reveal_selected();
            changed = true;
        }
        if !Arc::ptr_eq(&self.multi, &prev.multi) {
            element.widget.multi = self.multi.clone();
            changed = true;
        }
        element.widget.visible_hint = self.visible_hint.clone();
        if self.specimen_theater.as_ref().map(Arc::as_ptr)
            != prev.specimen_theater.as_ref().map(Arc::as_ptr)
        {
            let height_before = element.widget.theater_height();
            element.widget.specimen_theater = self.specimen_theater.clone();
            if (element.widget.theater_height() - height_before).abs() > f64::EPSILON {
                element.widget.scroll = 0.0;
                element.widget.pixel_scroll_remainder = 0.0;
            }
            changed = true;
        }
        if self.preview.as_ref().map(Arc::as_ptr) != prev.preview.as_ref().map(Arc::as_ptr) {
            element.widget.preview = self.preview.clone();
            element.ctx.request_render();
        }
        if changed {
            element.ctx.request_render();
            element.ctx.request_layout();
        }
    }

    fn teardown(&self, (): &mut Self::ViewState, _: &mut ViewCtx, _: Mut<'_, Self::Element>) {}

    fn message(
        &self,
        (): &mut Self::ViewState,
        message: &mut MessageCtx,
        _element: Mut<'_, Self::Element>,
        app: &mut Workspace,
    ) -> MessageResult<()> {
        match message.take_message::<GridEvent>() {
            Some(event) => {
                (self.on_event)(app, *event);
                MessageResult::Action(())
            }
            None => MessageResult::Stale,
        }
    }
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;

    #[test]
    fn mark_treatment_keeps_selection_and_unmarked_tiles_consistent() {
        let mut palette = Palette::load("gray");
        // Exercise border and fill marks independently of the built-in theme's default.
        palette.mark_style = runebender::ui::theme::MarkStyle::Border;
        let mark = palette.mark("green").expect("green mark");
        let unmarked = (
            palette.grid_cell_background,
            palette.glyph_ink,
            palette.outline,
        );
        let selected = (
            palette.selected_grid_cell_bg(),
            palette.selected_content_ink(),
            palette.outline,
        );

        palette.marks_filled = false;
        assert_eq!(
            cell_colors(&palette, Some(mark), false),
            (palette.grid_cell_background, mark, mark)
        );
        assert_eq!(cell_colors(&palette, None, false), unmarked);
        assert_eq!(cell_colors(&palette, Some(mark), true), selected);
        assert_eq!(cell_colors(&palette, None, true), selected);

        palette.marks_filled = true;
        assert_eq!(
            cell_colors(&palette, Some(mark), false),
            (
                mark,
                palette.mark_ink.expect("filled mark ink"),
                palette.mark_outline.expect("filled mark keyline"),
            )
        );
        assert_eq!(cell_colors(&palette, None, false), unmarked);
        assert_eq!(cell_colors(&palette, Some(mark), true), selected);
        assert_eq!(cell_colors(&palette, None, true), selected);

        palette.mark_ink = None;
        palette.mark_outline = None;
        assert_eq!(
            cell_colors(&palette, Some(mark), false),
            (mark, palette.text, palette.outline)
        );
    }

    fn rail() -> GridWidget {
        GridWidget {
            cells: Arc::new(
                (0..100)
                    .map(|index| Cell {
                        index,
                        name: Arc::from(format!("glyph{index}")),
                        codepoint: Some('A'),
                        outline: Arc::new(kurbo::BezPath::new()),
                        advance: 500.0,
                        mark: None,
                        caption_widths: caption_widths(&format!("glyph{index}"), Some('A'), 500.0),
                        aspect: 1.0,
                    })
                    .collect(),
            ),
            metrics: CellMetrics {
                cell: 44.0,
                compact: true,
                baseline_offset: 350.0,
                upm: 1000.0,
                detail: false,
            },
            palette: Arc::new(Palette::load("gray")),
            selected: None,
            multi: Arc::default(),
            preview: None,
            visible_hint: None,
            specimen_theater: None,
            scroll: 0.0,
            pixel_scroll_remainder: 0.0,
            size: Size::new(246.0, 538.0),
            hovered: false,
            layout: RefCell::default(),
            access_cells: BTreeMap::new(),
            access_rows: BTreeMap::new(),
        }
    }

    #[test]
    fn grid_accessibility_mounts_visible_cells_and_routes_their_actions() {
        use masonry::accesskit::{ActionRequest, TreeId};
        use masonry_testing::TestHarness;

        let grid = rail();
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            masonry::core::NewWidget::new(grid),
            (246, 240),
        );
        let _ = harness.render();
        let root = harness.root_id();
        let node = harness
            .access_node(root)
            .expect("the grid is in the accessibility tree");
        assert_eq!(node.role(), Role::Grid);
        let rows: Vec<_> = node.children().collect();
        assert!(rows.len() < node.data().row_count().unwrap());
        assert_eq!(rows[0].role(), Role::Row);
        let cell = rows[0].children().nth(1).expect("the second visible glyph");
        assert_eq!(cell.role(), Role::GridCell);
        assert_eq!(cell.label().as_deref(), Some("glyph1"));
        assert!(cell.data().supports_action(Action::Click));
        assert!(cell.data().supports_action(Action::Focus));
        let target = cell.locate().0;

        for action in [Action::Focus, Action::Click] {
            harness.process_access_event(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: target,
                data: None,
            });
            assert!(matches!(
                harness.pop_action::<GridEvent>(),
                Some((GridEvent::Selected { index: 1, .. }, id)) if id == root
            ));
            if action == Action::Click {
                assert!(matches!(
                    harness.pop_action::<GridEvent>(),
                    Some((GridEvent::Open(1), _))
                ));
            }
        }
        harness.edit_root_widget(|mut grid| {
            let total = grid.widget.packed().len();
            grid.widget.set_scroll_row(total, total);
            grid.ctx.request_layout();
        });
        let _ = harness.render();
        let node = harness.access_node(root).unwrap();
        assert!(
            node.children()
                .all(|row| row.children().all(|cell| cell.locate().0 != target))
        );
    }

    #[test]
    fn refreshed_cell_geometry_changes_hit_testing_without_changing_order() {
        let mut grid = rail();
        let at = Point::new(80.0, 29.0);
        assert_eq!(grid.cell_index_at(at), Some(1));

        let mut cells = grid.cells.as_ref().clone();
        cells[0].advance = 3000.0;
        grid.update_cells(Arc::new(cells));
        assert_eq!(
            grid.cell_index_at(at),
            Some(0),
            "the widened first tile owns the hit"
        );

        let mut cells = grid.cells.as_ref().clone();
        cells[0].advance = 500.0;
        grid.update_cells(Arc::new(cells));
        assert_eq!(
            grid.cell_index_at(at),
            Some(1),
            "narrowing restores the next tile"
        );
    }

    /// An overview of unencoded canvases, as a neural source shows.
    fn canvases(aspects: &[f64]) -> GridWidget {
        let mut grid = rail();
        grid.cells = Arc::new(
            aspects
                .iter()
                .enumerate()
                .map(|(index, &aspect)| Cell {
                    aspect,
                    codepoint: None,
                    caption_widths: caption_widths(
                        &grid.cells[index].name,
                        None,
                        grid.cells[index].advance,
                    ),
                    ..grid.cells[index].clone()
                })
                .collect(),
        );
        grid.metrics.compact = false;
        grid.metrics.cell = 120.0;
        grid.size = Size::new(900.0, 700.0);
        grid
    }

    #[test]
    fn a_few_canvases_fill_the_grid_and_wide_ink_spans_more_columns() {
        let grid = canvases(&[3.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
        let (columns, rows) = grid.fill_layout().expect("six canvases fit");
        assert!(
            columns < grid.slider_columns(),
            "the tiles grow past the zoom size"
        );
        assert_eq!(grid.packed().len(), rows);
        assert_eq!(
            grid.packed()[0][0],
            (0, 3),
            "the wide ink takes three columns"
        );
        for row in grid.packed().iter() {
            assert_eq!(row.iter().map(|cell| cell.1).sum::<usize>(), columns);
        }
        let used = rows as f64 * grid.row_pitch() - GAP + 2.0 * INSET;
        assert!(
            (used - grid.size.height).abs() < 1e-9,
            "the rows fill the height, leaving no empty band"
        );

        // Ink wider than the grid takes the whole row.
        let wide = canvases(&[12.0, 1.0]);
        let columns = wide.columns();
        assert_eq!(wide.packed()[0], vec![(0, columns)]);
    }

    #[test]
    fn many_canvases_keep_the_zoom_size_and_scroll() {
        let grid = canvases(&[1.0; 100]);
        assert_eq!(grid.fill_layout(), None);
        assert_eq!(grid.columns(), grid.slider_columns());
    }

    #[test]
    fn theme_radius_rounds_tile_corners_without_changing_the_face() {
        use masonry::core::NewWidget;
        use masonry_testing::TestHarness;

        let render = |radius| {
            let mut grid = rail();
            Arc::get_mut(&mut grid.palette)
                .expect("unique test palette")
                .corner_radius = radius;
            let x = u32::try_from(round_units(grid.inset_x())).expect("positive inset");
            let y = u32::try_from(round_units(INSET)).expect("positive inset");
            let mut harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                NewWidget::new(grid),
                (246, 538),
            );
            (harness.render(), x, y)
        };
        let (square, x, y) = render(0.0);
        let (rounded, _, _) = render(8.0);
        assert_ne!(square.get_pixel(x, y), rounded.get_pixel(x, y));
        assert_eq!(rounded.get_pixel(x, y), rounded.get_pixel(1, 1));
        assert_eq!(
            square.get_pixel(x + 20, y + 20),
            rounded.get_pixel(x + 20, y + 20)
        );
    }

    #[test]
    fn compact_rail_fits_five_columns_and_hit_tests_every_visible_cell() {
        let grid = rail();
        assert_eq!(grid.columns(), 5);
        assert_eq!(grid.cell_width(1), 39.0);
        assert_eq!(grid.visible_rows(), 11);
        assert_eq!((grid.inset_x(), INSET), (9.0, 8.0));
        for row in 0..11 {
            let (top, bottom) = grid.row_bounds(row);
            for col in 0..5 {
                let x = grid.inset_x() + col as f64 * (grid.cell_width(1) + GAP);
                let p = Point::new(x + grid.cell_width(1) / 2.0, (top + bottom) / 2.0);
                assert_eq!(grid.cell_index_at(p), Some(row * 5 + col));
            }
        }
        let (_, bottom) = grid.row_bounds(0);
        assert_eq!(
            grid.cell_index_at(Point::new(
                grid.inset_x() + grid.cell_width(1) + GAP / 2.0,
                29.0
            )),
            None
        );
        assert_eq!(
            grid.cell_index_at(Point::new(27.0, bottom + GAP / 2.0)),
            None
        );
        assert_eq!(grid.cell_index_at(Point::new(27.0, 535.0)), None);
    }

    #[test]
    fn rail_size_and_scrolling_keep_painted_cells_clickable() {
        let mut grid = rail();
        for target in [24.0, 44.0, 64.0, crate::application::design::RAIL_CELL_SIZE] {
            grid.metrics.cell = target;
            grid.scroll = grid.max_scroll(grid.packed().len());
            let rows = grid.packed();
            let mut x = grid.inset_x();
            let y = INSET + (rows.len() - 1) as f64 * grid.row_pitch() - grid.scroll;
            for &(ci, span) in rows.last().unwrap() {
                let width = grid.cell_width(span);
                assert_eq!(
                    grid.cell_index_at(Point::new(x + width / 2.0, y + grid.cell_height() / 2.0)),
                    Some(ci)
                );
                x += width + GAP;
            }
        }
    }

    #[test]
    fn overview_and_rail_paint_identical_tiles_at_the_same_size() {
        use masonry::core::NewWidget;
        use masonry_testing::TestHarness;

        let render = |compact| {
            let mut grid = rail();
            grid.metrics.compact = compact;
            grid.metrics.cell = 54.0;
            grid.palette = Arc::new(Palette::load("dark-gray"));
            grid.selected = Some(1);
            let green = grid.palette.mark("green");
            for cell in Arc::make_mut(&mut grid.cells) {
                cell.name = Arc::from("A");
                cell.caption_widths = caption_widths(&cell.name, cell.codepoint, cell.advance);
                if cell.index < 3 {
                    cell.mark = green;
                    cell.outline = reference_outline('A').unwrap();
                }
            }
            let mut harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                NewWidget::new(grid),
                (256, 356),
            );
            harness.render()
        };
        assert_eq!(render(false).as_raw(), render(true).as_raw());
    }

    #[test]
    fn every_slider_size_fits_complete_rows_at_each_scroll_position() {
        let mut grid = rail();
        grid.cells = Arc::new(grid.cells.iter().cloned().cycle().take(2000).collect());
        for compact in [true, false] {
            grid.metrics.compact = compact;
            for width in [246.0, 997.0] {
                for height in [317.0, 671.0, 843.0] {
                    grid.size = Size::new(width, height);
                    for target in [24.0, 32.0, 48.0, 64.0, 96.0, 160.0, 192.0] {
                        grid.metrics.cell = target;
                        let rows = grid.packed();
                        let last_scroll = grid.max_scroll_row(rows.len());
                        for scroll in [0, last_scroll / 2, last_scroll] {
                            grid.set_scroll_row(scroll, rows.len());
                            let visible = grid.visible_row_range();
                            let (top, _) = grid.row_bounds(visible.start);
                            let (last_top, bottom) = grid.row_bounds(visible.end - 1);
                            assert_eq!(top, INSET);
                            assert_eq!(bottom, height - INSET);
                            let x = grid.inset_x() + grid.cell_width(1) / 2.0;
                            let ci = rows[visible.end - 1][0].0;
                            assert_eq!(
                                grid.cell_index_at(Point::new(x, last_top + 0.1)),
                                Some(grid.cells[ci].index),
                                "the snapped top edge must remain clickable"
                            );
                            assert_eq!(grid.cell_index_at(Point::new(x, bottom + 1.0)), None);
                            assert!(grid.row_bounds(visible.end).0 >= height);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn small_tiles_leave_only_ground_below_the_last_complete_row() {
        for compact in [true, false] {
            let mut grid = rail();
            grid.cells = Arc::new(grid.cells.iter().cloned().cycle().take(2000).collect());
            grid.metrics.compact = compact;
            grid.metrics.cell = 32.0;
            grid.size = Size::new(246.0, 843.0);
            grid.set_scroll_row(7, grid.packed().len());
            let bottom = grid.row_bounds(grid.visible_row_range().end - 1).1;
            let x = u32::try_from(round_units(grid.inset_x() + grid.cell_width(1) / 2.0)).unwrap();
            let from = u32::try_from(round_units(bottom + GRID_CELL_SELECTED_SHADOW_OFFSET + 1.0))
                .unwrap();
            let mut harness = masonry_testing::TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                masonry::core::NewWidget::new(grid),
                (246, 843),
            );
            let image = harness.render();
            for y in from..843 {
                assert_eq!(
                    image.get_pixel(x, y),
                    image.get_pixel(1, 1),
                    "next row leaked into the bottom gutter"
                );
            }
            if let Ok(dir) = std::env::var("RUNEBENDER_GRID_FIT_PROOFS") {
                let name = if compact { "rail" } else { "overview" };
                image
                    .save(format!("{dir}/grid-fit-{name}.png"))
                    .expect("save grid fit proof");
            }
        }
    }

    #[test]
    fn trackpad_scroll_accumulates_before_moving_a_row_and_survives_rebuild() {
        use masonry::core::pointer::{PointerId, PointerInfo, PointerState, PointerType};
        use masonry::core::{NewWidget, PointerEvent, PointerScrollEvent, ScrollDelta};
        use masonry::dpi::PhysicalPosition;
        use masonry_testing::TestHarness;

        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            NewWidget::new(rail()),
            (246, 538),
        );
        let state = PointerState {
            position: PhysicalPosition::new(100.0, 100.0),
            ..PointerState::default()
        };
        let pitch = harness.edit_root_widget(|root| root.widget.row_pitch());
        for event in 0..3 {
            harness.process_pointer_event(PointerEvent::Scroll(PointerScrollEvent {
                pointer: PointerInfo {
                    pointer_id: Some(PointerId::PRIMARY),
                    persistent_device_id: None,
                    pointer_type: PointerType::Mouse,
                },
                delta: ScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -17.0)),
                state: state.clone(),
            }));
            if event < 2 {
                assert_eq!(
                    harness.edit_root_widget(|root| root.widget.scroll),
                    0.0,
                    "a sub-row trackpad delta must not become a whole-row jump"
                );
            }
        }
        assert_eq!(harness.edit_root_widget(|root| root.widget.scroll), pitch);

        harness.edit_root_widget(|root| {
            let equivalent = Arc::new(root.widget.cells.as_ref().clone());
            root.widget.update_cells(equivalent);
        });
        assert_eq!(
            harness.edit_root_widget(|root| root.widget.scroll),
            pitch,
            "a routine Xilem rebuild must not snap the trackpad viewport to the top"
        );
    }

    #[test]
    fn mouse_wheel_lines_still_move_immediately() {
        use masonry::core::pointer::{PointerId, PointerInfo, PointerState, PointerType};
        use masonry::core::{NewWidget, PointerEvent, PointerScrollEvent, ScrollDelta};
        use masonry_testing::TestHarness;

        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            NewWidget::new(rail()),
            (246, 538),
        );
        harness.process_pointer_event(PointerEvent::Scroll(PointerScrollEvent {
            pointer: PointerInfo {
                pointer_id: Some(PointerId::PRIMARY),
                persistent_device_id: None,
                pointer_type: PointerType::Mouse,
            },
            delta: ScrollDelta::LineDelta(0.0, -1.0),
            state: PointerState::default(),
        }));
        let pitch = harness.edit_root_widget(|root| root.widget.row_pitch());
        assert_eq!(harness.edit_root_widget(|root| root.widget.scroll), pitch);
    }

    #[test]
    fn keyboard_navigation_starts_inside_the_current_filter() {
        let mut grid = rail();
        grid.selected = Some(usize::MAX);
        let first = grid.cells.first().unwrap().index;
        let last = grid.cells.last().unwrap().index;
        assert_eq!(grid.step_selection(1), Some(first));
        grid.selected = None;
        assert_eq!(grid.step_selection(-1), Some(last));
        grid.cells = Arc::default();
        assert_eq!(grid.step_selection(1), None);
    }

    #[test]
    fn reveal_selected_scrolls_offscreen_cells_and_keeps_visible_cells_steady() {
        let mut grid = rail();
        grid.size = Size::new(246.0, 538.0);
        assert_eq!(grid.scroll, 0.0);

        // Selecting a cell already visible in the viewport does not jump scroll.
        grid.selected = Some(2);
        grid.reveal_selected();
        assert_eq!(grid.scroll, 0.0);

        // Selecting a cell far below scrolls down just enough to reveal its row.
        let last = grid.cells.last().unwrap().index;
        grid.selected = Some(last);
        grid.reveal_selected();
        assert!(grid.scroll > 0.0);

        // Selecting the first cell scrolls back to row 0.
        let first = grid.cells.first().unwrap().index;
        grid.selected = Some(first);
        grid.reveal_selected();
        assert_eq!(grid.scroll, 0.0);
    }

    #[test]
    fn focused_grid_arrows_move_selection_and_reveal_the_next_row() {
        use masonry::core::keyboard::{Key, NamedKey};
        use masonry::core::{NewWidget, TextEvent};
        use masonry_testing::TestHarness;

        let mut widget = rail();
        widget.selected = Some(50);
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            NewWidget::new(widget),
            (246, 538),
        );
        let id = harness.root_widget().id();
        harness.focus_on(Some(id));

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown)));
        let (action, action_id) = harness.pop_action::<GridEvent>().expect("selection action");
        assert_eq!(action_id, id);
        assert!(matches!(
            action,
            GridEvent::Selected {
                index: 55,
                cmd: false,
                shift: false
            }
        ));
        assert_eq!(
            harness.edit_root_widget(|root| root.widget.selected),
            Some(55)
        );
        assert_eq!(
            harness.edit_root_widget(|root| root.widget.scroll),
            harness.edit_root_widget(|root| root.widget.row_pitch()),
            "keyboard reveal must also land on a complete row"
        );

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowLeft)));
        assert!(matches!(
            harness.pop_action::<GridEvent>().map(|pair| pair.0),
            Some(GridEvent::Selected { index: 54, .. })
        ));
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowUp)));
        assert!(matches!(
            harness.pop_action::<GridEvent>().map(|pair| pair.0),
            Some(GridEvent::Selected { index: 49, .. })
        ));
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowRight)));
        assert!(matches!(
            harness.pop_action::<GridEvent>().map(|pair| pair.0),
            Some(GridEvent::Selected { index: 50, .. })
        ));
    }

    #[test]
    fn bottom_row_shadows_match_the_rows_above_in_both_grids() {
        use masonry::core::NewWidget;
        use masonry_testing::TestHarness;

        for compact in [true, false] {
            for selected in [false, true] {
                let mut grid = rail();
                grid.metrics.compact = compact;
                if !compact {
                    grid.metrics.cell = 100.0;
                }
                let last_row = grid.visible_rows() - 1;
                if selected {
                    grid.multi = Arc::new(std::collections::HashSet::from([
                        grid.packed()[0][0].0,
                        grid.packed()[last_row][0].0,
                    ]));
                }
                let pixel = |value| {
                    u32::try_from(round_units(value)).expect("sample lies inside the test image")
                };
                let x = pixel(grid.inset_x() + grid.cell_width(1) / 2.0);
                let first_bottom = pixel(INSET + grid.cell_height());
                let last_bottom =
                    pixel(INSET + last_row as f64 * grid.row_pitch() + grid.cell_height());
                let offset = pixel(if selected {
                    GRID_CELL_SELECTED_SHADOW_OFFSET
                } else {
                    GRID_CELL_SHADOW_OFFSET
                });
                let mut harness = TestHarness::create_with_size(
                    crate::application::views::default_property_set(),
                    NewWidget::new(grid),
                    (246, 538),
                );
                let rendered = harness.render();
                for dy in 0..offset {
                    let shadow = rendered.get_pixel(x, first_bottom + dy);
                    assert_ne!(shadow, rendered.get_pixel(1, 1));
                    assert_eq!(
                        rendered.get_pixel(x, last_bottom + dy),
                        shadow,
                        "bottom shadow differs: compact={compact}, selected={selected}, dy={dy}"
                    );
                }
            }
        }
    }

    #[test]
    fn grid_ground_covers_fitted_top_and_bottom_margins() {
        use masonry::core::NewWidget;
        use masonry_testing::TestHarness;

        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            NewWidget::new(rail()),
            (246, 538),
        );
        let rendered = harness.render();
        // x=1 stays outside the fitted cells, so all three samples are the
        // grid ground. A widget-level clip used to expose the parent surface
        // at the first and last samples.
        let interior = rendered.get_pixel(1, 20);
        assert_eq!(rendered.get_pixel(1, 1), interior);
        assert_eq!(rendered.get_pixel(1, 536), interior);
    }

    #[test]
    fn unknown_empty_cells_use_question_marks_but_spaces_stay_blank() {
        let question = reference_outline('?').expect("bundled question mark");
        for character in [None, Some('\u{10FFFF}')] {
            assert!(Arc::ptr_eq(
                &empty_cell_reference(character).unwrap(),
                &question
            ));
        }
        for character in [' ', '\u{00A0}', '\n'] {
            assert!(empty_cell_reference(Some(character)).is_none());
        }
        assert!(Arc::ptr_eq(
            &empty_cell_reference(Some('A')).unwrap(),
            &reference_outline('A').unwrap()
        ));
    }

    #[test]
    fn reference_glyphs_cover_letters_without_inventing_missing_outlines() {
        for character in ['A', 'a', '0', 'é'] {
            let outline = reference_outline(character).expect("bundled reference glyph");
            assert!(!outline.elements().is_empty());
            assert!(Arc::ptr_eq(
                &outline,
                &reference_outline(character).unwrap()
            ));
        }
        for character in [' ', '\n', '\u{10FFFF}'] {
            assert!(reference_outline(character).is_none());
        }
    }

    #[test]
    fn both_grids_position_previews_using_font_metrics() {
        let mut grid = rail();
        let mut outline = kurbo::BezPath::new();
        outline.move_to((20.0, 600.0));
        outline.line_to((60.0, 700.0));
        let tile = Rect::new(0.0, 0.0, 40.0, 40.0);
        grid.metrics.baseline_offset = 200.0;
        for compact in [true, false] {
            grid.metrics.compact = compact;
            assert_eq!(
                grid.preview_transform(tile, &outline, 200.0, 0.05),
                sort_transform(20.0, 100.0, 30.0, 0.05)
            );
        }
    }

    #[test]
    fn grid_sorts_share_a_baseline_and_scale() {
        let quote = sort_transform(50.0, 120.0, 80.0, 0.1);
        let comma = sort_transform(170.0, 200.0, 80.0, 0.1);
        assert_eq!((quote * Point::new(120.0, 700.0)).y, 10.0);
        assert_eq!((comma * Point::new(200.0, -120.0)).y, 92.0);
        assert_eq!(quote * Point::new(120.0, 0.0), Point::new(50.0, 80.0));
        assert_eq!(comma * Point::new(200.0, 0.0), Point::new(170.0, 80.0));
    }

    #[test]
    fn caption_thresholds_match_the_gpui_grid() {
        assert_eq!(cell_label_metrics(47.0, false, true), (0.0, 0, 0.0));
        assert_eq!(cell_label_metrics(48.0, false, true), (13.0, 1, 25.0));
        assert_eq!(cell_label_metrics(89.0, false, true), (13.0, 1, 25.0));
        assert_eq!(cell_label_metrics(90.0, false, true), (13.0, 2, 40.0));
        assert_eq!(cell_label_metrics(90.0, true, true), (13.0, 3, 55.0));
        // No code point anywhere: no Unicode line to reserve.
        assert_eq!(cell_label_metrics(90.0, false, false), (13.0, 1, 25.0));
        assert_eq!(cell_label_metrics(90.0, true, false), (13.0, 2, 40.0));
    }

    #[test]
    fn visible_names_expand_tiles_by_measured_width_as_the_grid_shrinks() {
        let mut grid = rail();
        let first = &mut Arc::make_mut(&mut grid.cells)[0];
        first.name = Arc::from("bracketright");
        first.caption_widths = caption_widths(&first.name, None, first.advance);
        grid.metrics.compact = false;
        grid.metrics.cell = 64.0;
        grid.size = Size::new(300.0, 400.0);
        let span = grid.packed()[0][0].1;
        assert_eq!(span, 2, "a narrow drawing still needs room for its name");
        assert!(
            grid.cell_width(span) >= text_label::width("bracketright", 13.0) + 2.0 * LABEL_INSET_X
        );
        grid.metrics.compact = true;
        grid.size.width = 246.0;
        assert_eq!(grid.columns(), 3);
        assert_eq!(grid.packed()[0][0].1, 2, "the rail also fits the full name");
        let second_column =
            Point::new(grid.inset_x() + grid.cell_width(1) + GAP + 1.0, INSET + 1.0);
        assert_eq!(grid.cell_index_at(second_column), Some(0));
        grid.metrics.compact = false;

        grid.metrics.cell = 140.0;
        grid.size.width = 600.0;
        assert_eq!(
            grid.packed()[0][0].1,
            1,
            "larger tiles already fit the name"
        );
        grid.metrics.cell = 64.0;
        grid.size.width = 300.0;
        let first = &mut Arc::make_mut(&mut grid.cells)[0];
        first.name = Arc::from("iiiiiiiiiii");
        first.caption_widths = caption_widths(&first.name, None, first.advance);
        assert_eq!(
            grid.packed()[0][0].1,
            1,
            "equal character counts can have different widths"
        );
        let first = &mut Arc::make_mut(&mut grid.cells)[0];
        first.name = Arc::from("bracketright");
        first.caption_widths = caption_widths(&first.name, None, first.advance);
        grid.metrics.cell = 38.0;
        assert_eq!(
            grid.packed()[0][0].1,
            1,
            "hidden captions need no extra width"
        );
        grid.metrics.cell = 64.0;
        if let Ok(path) = std::env::var("RUNEBENDER_GRID_LABEL_PROOF") {
            let mut harness = masonry_testing::TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                masonry::core::NewWidget::new(grid),
                (300, 400),
            );
            harness
                .render()
                .save(path)
                .expect("save the grid label proof");
        }
    }

    #[test]
    fn spanning_and_row_packing_match_the_reference_rules() {
        assert_eq!(column_span("short", 500.0, 1000.0), 1);
        assert_eq!(column_span("fifteen-letters!", 500.0, 1000.0), 2);
        assert_eq!(column_span("short", 3000.0, 1000.0), 3);
        assert_eq!(column_span("short", 5000.0, 1000.0), 4);
        assert_eq!(
            pack_spans(&[(0, 1), (1, 2), (2, 2), (3, 1)], 4),
            vec![vec![(0, 1), (1, 3)], vec![(2, 2), (3, 2)]]
        );
    }

    #[test]
    fn small_marked_cells_paint_corner_dot_instead_of_bottom_bar() {
        use masonry::core::NewWidget;
        use masonry_testing::TestHarness;

        let mut grid = rail();
        grid.size = Size::new(256.0, 256.0);
        grid.metrics.cell = 32.0;
        grid.palette = Arc::new(Palette::load("dark-gray"));
        let green = grid.palette.mark("green").expect("green mark");
        let accent = grid.palette.mark_accent(green).to_rgba8();
        let bg = grid.palette.grid_cell_background.to_rgba8();
        let first = &mut Arc::make_mut(&mut grid.cells)[0];
        first.mark = Some(green);
        first.outline = Arc::new(kurbo::BezPath::new());
        let inset_x = grid.inset_x();
        let cell_w = grid.cell_width(1);
        let cell_h = grid.cell_height();

        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            NewWidget::new(grid),
            (256, 256),
        );
        let image = harness.render();

        let rect = Rect::new(inset_x, INSET, inset_x + cell_w, INSET + cell_h);
        let dot_r = (rect.height() * 0.08).clamp(2.0, 3.0);
        let inset = Space::Sm.px() + dot_r;
        let dot_x = (rect.x1 - inset).round() as u32;
        let dot_y = (rect.y0 + inset).round() as u32;
        let dot_px = image.get_pixel(dot_x, dot_y).0;
        assert_eq!(
            dot_px,
            [accent.r, accent.g, accent.b, accent.a],
            "small marked cell should paint its accent dot in the top-right corner"
        );

        let bottom_x = ((rect.x0 + rect.x1) * 0.5).round() as u32;
        let bottom_y = (rect.y1 - 2.0).round() as u32;
        let bottom_px = image.get_pixel(bottom_x, bottom_y).0;
        assert_eq!(
            bottom_px,
            [bg.r, bg.g, bg.b, bg.a],
            "small marked cell should not paint a horizontal bar along the bottom"
        );
    }

    #[test]
    fn specimen_theater_reserves_top_stage_and_keeps_grid_cells_clickable() {
        let mut grid = rail();
        grid.metrics.compact = false;
        grid.metrics.cell = 100.0;
        grid.size = Size::new(680.0, 680.0);
        grid.specimen_theater = Some(Arc::new(SpecimenTheater {
            file_name: Arc::from("specimen.jpg"),
            phase: SpecimenPhase::Streaming,
            stage_text: Arc::from("Streaming glyphs\u{2026}"),
            progress_fraction: 0.3,
            displayed_count: 12,
            expected_total: 40,
            image: None,
            image_width_px: 2000,
            image_height_px: 542,
            scan_summary: None,
            spotlight: None,
            preview_glyphs: Vec::new(),
            preview_upm: 1000.0,
            preview_ascender: 800.0,
            preview_descender: -200.0,
            recent_indices: std::collections::HashSet::from([0, 1]),
            cell_underlays: std::collections::HashMap::new(),
        }));

        let stage_h = grid.theater_height();
        assert!(stage_h >= 196.0);
        assert_eq!(grid.cell_index_at(Point::new(40.0, INSET + 20.0)), None);

        let (row_top, row_bottom) = grid.row_bounds(0);
        assert!(row_top >= INSET + stage_h);
        let first_center = Point::new(
            grid.inset_x() + grid.cell_width(1) * 0.5,
            (row_top + row_bottom) * 0.5,
        );
        assert_eq!(grid.cell_index_at(first_center), Some(0));

        // The compact editor rail never mounts the overview theater stage.
        grid.metrics.compact = true;
        assert_eq!(grid.theater_height(), 0.0);
    }
}
