// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The glyph editor island: a canvas widget that owns the edit session
//! and gesture state, and the view that hosts it.
//!
//! This file holds the widget, its gesture state and its `Widget` implementation.
//! Each sibling file holds one concern, such as painting, pointer handling or the Xilem view.

mod ai_shapes;
mod geometry;
mod interpolation;
mod keyboard;
mod labels;
mod marks;
mod measure;
mod menu;
mod metrics_card;
mod paint;
mod pointer;
mod text_line;
mod thickness;
mod tools;
mod view;

pub(crate) use self::labels::label_colors;
pub(crate) use self::view::{PlacedImage, Underlay, ViewOptions, editor};

use self::marks::{
    GridDotsCache, direction_marker_shape, grid_alphas, grid_dots_field, grid_dots_offset,
    grid_dots_tile, grid_index, horizontal_rule_rect, paint_metric_crosses, point_marker_shape,
    text_sort_metric_ys, vertical_rule_rect,
};
#[cfg(test)]
use self::marks::point_grid_marks;
use crate::application::controller::features::interpolation::{
    InterpolationCanvas, InterpolationEvent,
};
use crate::application::state::workspace::InstanceGeometry;

use std::sync::Arc;
use std::sync::Mutex;

use masonry::accesskit::{Node, Role};
use masonry::core::keyboard::{Key, KeyState, NamedKey};
use masonry::core::{
    AccessCtx, ChildrenIds, CursorIcon, EventCtx, LayerType, LayoutCtx, MeasureCtx, NewWidget,
    PaintCtx, PointerButton, PointerButtonEvent, PointerEvent, PointerScrollEvent, PointerUpdate,
    PropertiesMut, PropertiesRef, QueryCtx, RegisterCtx, ScrollDelta, TextEvent, UpdateCtx, Widget,
    WidgetId,
};
use masonry::imaging::Painter;
use masonry::kurbo;
use masonry::kurbo::{Affine, Axis, Circle, Line, Point, Rect, Shape as _, Size, Stroke};
use masonry::layout::{LenReq, Length};
use masonry::peniko::{Blob, ImageAlphaType, ImageData, ImageFormat};
use runebender::font::{ComponentId, ContourId, PointId};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Pod, ViewCtx};

use crate::application::controller::component_host::PartOwner;
use crate::application::controller::features::ai_shapes::ShapeGhost;
use crate::application::controller::features::label::LABEL_GRID;
use crate::application::controller::features::sketch::SketchLayer;
use crate::application::controller::inspector::Coordinate;
use crate::application::controller::session::{
    CubicSegmentInfo, LabelModifiers, LabelPress, SelectionShape, SelectionTarget, Session,
    SessionSyncOutcome,
};
use crate::application::design::theme::Palette;
use crate::application::state::workspace::Tool;
use crate::application::state::workspace::Workspace;
use crate::application::widgets::context_menu::{ContextMenu, MenuAction, MenuRow, MenuTarget};
use crate::application::widgets::text_label::{self, Anchor};
use runebender::outline::path::Quadrant;

use crate::application::design::{
    ANCHOR_DIAMOND_SCALE, METRICS_CARD_BOTTOM, METRICS_CARD_GAP,
    METRICS_CARD_HEADER as PANEL_HEADER, METRICS_CARD_HEIGHT as PANEL_HEIGHT,
    METRICS_CARD_INSET as PANEL_PAD, METRICS_CARD_WIDTH as PANEL_WIDTH, METRICS_FIELD_GAP,
    METRICS_FIELD_HEIGHT as PANEL_ROW, POINT_CORNER_RADIUS, POINT_CURVE_RADIUS,
    POINT_GRID_COARSE_LINE_WIDTH, POINT_GRID_FINE_LINE_WIDTH, POINT_SELECTED_GROW,
    START_MARKER_BACK, START_MARKER_HALF_WIDTH, START_MARKER_SCALE, START_MARKER_SMOOTH_CUT,
    START_MARKER_TIP, Stroke as DesignStroke, TEXT_CURSOR_CAP_FRACTION, TEXT_CURSOR_CAP_MAX,
    TEXT_CURSOR_CAP_MIN, point_grid_dot_sizes,
};

const HIT_RADIUS_PX: f64 = 8.0;
const CURSOR_BLINK_HALF_CYCLE_NS: u64 = 500_000_000;
const CURSOR_BLINK_CYCLE_NS: u64 = CURSOR_BLINK_HALF_CYCLE_NS * 2;
/// The caret stops its blink this long after the last input and stays solid.
/// Each animation frame redraws the whole window, so an idle Text tool must not request them
/// without end. The upstream `TextArea` uses the same ten seconds.
const CURSOR_BLINK_TIMEOUT_NS: u64 = 10_000_000_000;

fn cursor_visible_at(elapsed_ns: u64) -> bool {
    elapsed_ns.rem_euclid(CURSOR_BLINK_CYCLE_NS) <= CURSOR_BLINK_HALF_CYCLE_NS
}

/// What the editor reports upward.
#[derive(Debug)]
pub(crate) enum EditorEvent {
    CoordReference(Quadrant),
    KernGroup(bool, String),
    /// Store or clear a `=...` metrics key (`0` = LSB, `1` = RSB, `2` = Width).
    MetricsKey(u8, String),
    /// Nudge the open glyph's left (`left = true`) or right (`left = false`) sidebearing by `delta` units.
    NudgeSidebearing {
        left: bool,
        delta: f64,
    },
    PreviewKern(Option<(usize, f64)>),
    KernPair(String, String, f64),
    RemoveKernPair(String, String),
    Interpolation(InterpolationEvent),
    /// The glyph changed; the app should refresh its cached preview.
    Edited,
    /// The selection changed.
    Selection,
    /// Change manual placement for the component selected by the context click.
    ToggleComponentAlignment,
    /// A composed sort was activated: open that glyph without losing the line,
    /// and keep the tool that established the interaction.
    EditGlyph {
        name: String,
        tool: Tool,
    },
    /// The committed logical text changed; park it with the active tab.
    TextChanged(String),
    /// Widget-owned selected shaped occurrence and its proof settings.
    TextProofSelection(Result<runebender::text::buffer::TextProofSelection, String>),
    /// Session-only brush ink changed; the canonical glyph did not.
    SketchChanged,
    /// The local AI shapes tool: a box was dragged; the old ghost is stale.
    AiShapeBox {
        rect: Rect,
    },
    /// The local AI shapes tool: draw `word` into `rect`; `seed` 0 is
    /// the most likely drawing, another seed another option.
    AiShapeDraw {
        rect: Rect,
        seed: u64,
    },
    /// The local AI shapes tool: the box was dismissed.
    AiShapeDrop,
    /// Ask the workspace to accept this exact, origin-guarded drawing preview.
    AiShapeKept {
        ghost: Arc<ShapeGhost>,
    },
    /// Open a component of the open glyph in place.
    EnterComponent(ComponentId),
    /// Move to another part of the composite, selecting one of its points.
    EnterPart {
        owner: PartOwner,
        point: Option<PointId>,
    },
    /// Leave the open component for the glyph that contains it.
    ExitComponent,
    /// Open a glyph in a tab of its own, outside this text line.
    OpenGlyphTab(String),
    /// Dragged the CJKV vertical origin horizontal metric line on the canvas.
    SetVerticalOrigin(f64),
    /// Dragged the CJKV vertical advance bottom metric line on the canvas.
    SetVerticalAdvance(f64),
    /// Cmd+Z: the app undoes on the master's pile.
    Undo,
    /// Cmd+Shift+Z or Cmd+Y.
    Redo,
}

enum Drag {
    Kern {
        grabbed: usize,
        first: String,
        second: String,
        boundary: usize,
        start_x: f64,
        /// The horizontal viewport offset at the press. The view moves to keep the edited
        /// glyph in place as the kerning changes, so the pointer is measured in this view.
        start_offset: f64,
        rtl: bool,
        original: f64,
        value: f64,
    },
    /// A press on another part's point is opening that part; the point drag starts when the
    /// new session arrives.
    Enter {
        start: Point,
    },
    Metaballs {
        last: Point,
        changed: bool,
    },
    None,
    Points {
        start: Point,
    },
    Pan {
        last: Point,
    },
    Sketch {
        last: Point,
        changed: bool,
    },
    /// Pen mouse-down at `origin` (design space); becomes handle-drag past a threshold.
    Pen {
        origin: Point,
        quadratic: bool,
        dragging: bool,
        point_count: usize,
        active_contour: Option<ContourId>,
    },
    /// The local AI shapes box being resized by an edge or corner:
    /// which sides move, as -1, 0, or 1 on each axis in design space.
    AiResize {
        handle: (i8, i8),
    },
    /// Rubber-band selection in screen space.
    Marquee {
        start: Point,
        current: Point,
        additive: bool,
    },
    /// Freehand selection boundary in screen space.
    Lasso {
        points: Vec<Point>,
        additive: bool,
    },
    /// Moving the layer's picture, or resizing it from a corner. `start` is in design space,
    /// `origin` is the picture's transform at the press, and `anchor` is the corner that stays
    /// put while the opposite one, `corner`, follows the pointer.
    Image {
        start: Point,
        origin: Affine,
        anchor: Option<Point>,
        corner: Point,
    },
    /// A drag of the label tool.
    Label(tools::label::LabelDrag),
    /// Measure tool: the ruler's fixed end in design space; the other end follows the pointer.
    Measure {
        start: Point,
    },
    /// Drawing a shape; endpoints in design space.
    Shape {
        start: Point,
        current: Point,
    },
    /// Dragging one top-level component; `last` is in design space.
    Component {
        last: Point,
    },
    /// Dragging the advance (right sidebearing) line.
    AdvanceLine,
    /// Dragging the left sidebearing line; carries the last cursor x (screen).
    LeftLine {
        last_x: f64,
    },
    /// Dragging the CJKV vertical origin horizontal line (`VORG`).
    VerticalOriginLine {
        value: f64,
    },
    /// Dragging the CJKV vertical advance bottom line (`v_org - v_adv`).
    VerticalAdvanceLine {
        origin_y: f64,
        value: f64,
    },
    /// Dragging a cubic segment's Tunni midpoint to scale both handles symmetrically.
    Tunni {
        p0: Point,
        p3: Point,
        c1_id: PointId,
        c2_id: PointId,
        c1_orig: Point,
        c2_orig: Point,
        start: Point,
    },
    /// Dragging a cubic segment directly on its curve interior to reshape both handles.
    CurveReshape {
        p0: Point,
        p3: Point,
        c1_id: PointId,
        c2_id: PointId,
        c1_orig: Point,
        c2_orig: Point,
        t: f64,
        start: Point,
    },
}

pub(crate) struct EditorWidget {
    hoi: Option<Arc<InterpolationCanvas>>,
    /// Set while a pointer gesture is in progress; the preview compile's font snapshot
    /// waits for it.
    preview_hold: Option<Arc<std::sync::atomic::AtomicBool>>,
    hoi_drag: Option<interpolation::InterpolationDrag>,
    hoi_control: Option<usize>,
    hoi_hover: Option<interpolation::Hit>,
    hoi_marquee: Option<(Point, Point)>,
    session: Session,
    palette: Arc<Palette>,
    /// The glyph's kerning groups, shown in the floating metrics card.
    groups: (String, String),
    /// A glyph mark colors the card header, as it does in GPUI.
    mark: Option<xilem::Color>,
    tool: Tool,
    sketch: Arc<Mutex<SketchLayer>>,
    sketch_source: usize,
    /// The sketch ink last rasterized for the canvas, by sketch revision and ink alpha,
    /// so a zoom or hover repaint does not rebuild and re-upload a 512 px image.
    sketch_image: Option<(u64, u32, ImageData)>,
    heat: std::cell::RefCell<thickness::HeatCache>,
    /// Geometry and reference for this layer while the comb is visible.
    comb: CombCache,
    /// The design grid's dots for the coarse and fine levels, kept between frames.
    /// Each holds a repeating tile (or fallback path at extreme zoom) for one zoom and color;
    /// panning only moves it.
    grid_dots: std::cell::RefCell<[Option<GridDotsCache>; 2]>,
    /// Space is held: pan while showing only the filled design.
    preview_mode: bool,
    ghosts: Arc<Vec<Arc<kurbo::BezPath>>>,
    /// Read-only interpolated instance overlay at the current axis location.
    interp: Option<Arc<InstanceGeometry>>,
    read_only_instance: bool,
    /// Background layer and reference glyph, drawn under everything.
    underlay: Underlay,
    /// The tab's text composition, kept while outline tools edit one sort.
    text: Option<crate::application::controller::features::text::TextState>,
    /// The master the buffer was built from.
    text_inputs: Option<crate::application::controller::features::text::TextInputs>,
    size: Size,
    /// The picture's transform while it is dragged, drawn before it is committed.
    image_preview: Option<Affine>,
    drag: Drag,
    /// Last cursor position in design space, for the pen preview segment and the Measure
    /// tool's scan line.
    hover: Option<Point>,
    /// Option is held: the Measure tool's scan line runs vertically.
    hover_vertical: bool,
    /// The Measure tool's ruler in design space, kept after the drag until a click or Escape.
    ruler: Option<Line>,
    /// Where a pen click would add a point to an existing segment, and
    /// whether that point splits a curve.
    insert_preview: Option<(Point, bool)>,
    /// What the label tool's pointer is over, for the glow, the cursor and the caption.
    label_hover: Option<crate::application::controller::features::label::LabelHit>,
    /// The open context-menu layer, if there is one.
    menu: Option<WidgetId>,
    view: ViewOptions,
    /// Both Coordinates controls use the inspector's reference in font space.
    coord_reference: Quadrant,
    card_hover: Option<MetricField>,
    /// The canvas paints the floating fields and owns their keyboard focus.
    field: Option<MetricField>,
    field_buf: String,
    kern_groups: [bool; 2],
    field_typed: bool,
    /// The local AI shapes tool: the box dragged, the word typed into
    /// the field painted under it, and what the model drew.
    ai_box: Option<Rect>,
    /// The resize handle under the pointer, for its hover state.
    ai_hover: Option<(i8, i8)>,
    ai_ghost: Option<Arc<ShapeGhost>>,
    /// Shaped glyph under the Text tool pointer, including the mark within a cluster.
    proof_hover: Option<(usize, Option<usize>)>,
    kern_hover: Option<(usize, String)>,
    kern_alt_down: bool,
    cursor_blink_elapsed_ns: u64,
    cursor_visible: bool,
    /// Active visual alignment guides triggered during a smart-snap point drag.
    snap_guides: Vec<runebender::outline::point_ops::SnapGuide>,
    /// Cached smart-snap targets for the active point drag so pointer moves do not rebuild them.
    drag_snap_targets: Option<runebender::outline::point_ops::SmartSnapTargets>,
}

/// Which number in the metrics panel is being typed into.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MetricField {
    GroupLeft,
    GroupRight,
    KernLeft,
    KernRight,
    Lsb,
    Width,
    Rsb,
    Coord(Coordinate),
}

impl EditorWidget {
    /// Postpone or allow the font snapshot for the preview compile.
    fn hold_preview(&self, hold: bool) {
        if let Some(flag) = &self.preview_hold {
            flag.store(hold, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn emit(&self, ctx: &mut EventCtx<'_>, edited: bool) {
        // One action for each gesture: every action syncs the session and rebuilds the
        // application. `Edited` also reports the selection.
        ctx.submit_action::<EditorEvent>(if edited {
            EditorEvent::Edited
        } else {
            EditorEvent::Selection
        });
        ctx.request_render();
    }

    fn emit_text_changed(&self, ctx: &mut EventCtx<'_>) {
        if let Some(text) = &self.text {
            ctx.submit_action::<EditorEvent>(EditorEvent::TextChanged(text.buffer.text()));
            self.emit_text_proof_selection(ctx);
        }
    }

    fn emit_text_proof_selection(&self, ctx: &mut EventCtx<'_>) {
        if let Some(text) = &self.text {
            ctx.submit_action::<EditorEvent>(EditorEvent::TextProofSelection(
                text.buffer.proof_selection(),
            ));
        }
    }

    /// Build design-space smart-snap targets from font metrics, alignment zones, guidelines,
    /// and unselected on-curve points on the active layer.
    pub(super) fn smart_snap_targets(&self) -> runebender::outline::point_ops::SmartSnapTargets {
        let mut targets = runebender::outline::point_ops::SmartSnapTargets::default();
        if self.session.host.is_none() {
            let m = &self.session.metrics;
            targets
                .horizontal_metrics
                .push((0.0, "baseline".to_owned()));
            if !self.session.neural {
                for (y, label) in [
                    (m.x_height, "x-height"),
                    (m.cap_height, "cap-height"),
                    (m.ascender, "ascender"),
                    (m.descender, "descender"),
                ] {
                    if y.is_finite() {
                        targets.horizontal_metrics.push((y, label.to_owned()));
                    }
                }
                for &(lo, hi) in &self.underlay.alignment_zones {
                    if lo.is_finite() {
                        targets.horizontal_metrics.push((lo, "zone".to_owned()));
                    }
                    if hi.is_finite() {
                        targets.horizontal_metrics.push((hi, "zone".to_owned()));
                    }
                }
                for guide in &self.underlay.guidelines {
                    let push_horizontal =
                        |targets: &mut runebender::outline::point_ops::SmartSnapTargets, y: f64| {
                            if let Some(name) =
                                guide.name.as_deref().filter(|text| !text.is_empty())
                            {
                                targets.horizontal_metrics.push((y, name.to_owned()));
                            } else {
                                targets.guide_ys.push(y);
                            }
                        };
                    match (guide.x, guide.y) {
                        (None, Some(y)) => push_horizontal(&mut targets, y),
                        (Some(x), None) => targets.guide_xs.push(x),
                        (Some(x), Some(y)) => {
                            let angle = guide.angle.rem_euclid(180.0);
                            if angle.abs() < 1e-6 || (180.0 - angle).abs() < 1e-6 {
                                push_horizontal(&mut targets, y);
                            } else if (angle - 90.0).abs() < 1e-6 {
                                targets.guide_xs.push(x);
                            }
                        }
                        (None, None) => {}
                    }
                }
            }
        }
        if let Some(layer) = self.session.current_layer() {
            for contour in layer.contours() {
                for point in contour.points() {
                    if point.point_type() != runebender::font::LayerPointType::OffCurve
                        && !self.session.selection.contains(&point.id())
                    {
                        targets.align_points.push(point.position());
                    }
                }
            }
        }
        targets
    }

    /// Return the selected cubic segment whose Tunni midpoint lies within `HIT_RADIUS_PX` of `at`.
    pub(super) fn hit_tunni_midpoint(&self, at: Point) -> Option<CubicSegmentInfo> {
        if self.tool != Tool::Select || self.interp.is_some() {
            return None;
        }
        let affine = self.glyph_affine();
        self.session
            .selected_cubic_segments()
            .into_iter()
            .filter(|seg| seg.c1.distance(seg.c2) >= 1e-6)
            .map(|seg| {
                let mid = (affine * seg.c1).midpoint(affine * seg.c2);
                (seg, mid.distance(at))
            })
            .filter(|(_, dist)| *dist <= HIT_RADIUS_PX)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(seg, _)| seg)
    }
}

impl Widget for EditorWidget {
    type Action = EditorEvent;

    fn accepts_focus(&self) -> bool {
        true
    }

    fn accepts_text_input(&self) -> bool {
        true
    }

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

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
            self.size = size;
            if !self.session.fitted {
                // An open composition frames the line even while Select edits
                // one sort within it.
                if self.text.is_some() {
                    self.fit_text();
                } else {
                    self.fit();
                }
                // Deterministic close-up evidence for zoom-dependent grid
                // rendering. This is deliberately gated to headless capture.
                if std::env::var("RUNEBENDER_SCREENSHOT").is_ok()
                    && let Ok(zoom) = std::env::var("RUNEBENDER_EDITOR_ZOOM")
                    && let Ok(zoom) = zoom.parse::<f64>()
                    && zoom.is_finite()
                    && zoom > 0.0
                {
                    let center = self.size.to_rect().center();
                    self.session.viewport.zoom_about(
                        center,
                        zoom / self.session.viewport.zoom,
                        zoom,
                        zoom,
                    );
                }
            }
        }
        if self.metrics_layout().is_none() {
            self.field = None;
        }
        ctx.set_clip_path(size.to_rect());
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let _timer = crate::application::services::frame_times::PaintTimer::start();
        self.paint_canvas(painter);
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        // The snapshot for the preview compile copies the whole font on this thread.
        // Keep it out of a gesture; the release lets it run.
        match event {
            PointerEvent::Down(_) => self.hold_preview(true),
            PointerEvent::Up(_) | PointerEvent::Cancel(_) => self.hold_preview(false),
            _ => {}
        }
        self.handle_pointer_event(ctx, event);
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        if matches!(event, TextEvent::WindowFocusChange(true)) && self.tool == Tool::Text {
            self.cursor_blink_elapsed_ns = 0;
            self.cursor_visible = true;
            ctx.request_anim_frame();
            ctx.request_paint_only();
        }
        self.handle_text_event(ctx, event);
    }

    fn update(
        &mut self,
        ctx: &mut UpdateCtx<'_>,
        _: &mut PropertiesMut<'_>,
        event: &masonry::core::Update,
    ) {
        use masonry::core::Update;
        if matches!(
            event,
            Update::ActiveChanged(false) | Update::StashedChanged(true)
        ) {
            self.hold_preview(false);
            self.snap_guides.clear();
            self.drag_snap_targets = None;
        }
        if matches!(
            event,
            Update::FocusChanged(false)
                | Update::ActiveChanged(false)
                | Update::StashedChanged(true)
        ) && matches!(self.drag, Drag::Kern { .. })
        {
            if let Some(event) = tools::text::finish_kern(self, true) {
                ctx.submit_action::<EditorEvent>(event);
            }
            ctx.request_render();
            ctx.request_cursor_icon_change();
        }
        if matches!(event, Update::FocusChanged(true)) && self.tool == Tool::Text {
            self.cursor_blink_elapsed_ns = 0;
            self.cursor_visible = true;
            ctx.request_anim_frame();
            ctx.request_paint_only();
        }
        if matches!(event, Update::FocusChanged(false)) && self.field.take().is_some() {
            ctx.request_render();
        }
        if matches!(event, Update::HoveredChanged(false))
            && (self.heat.get_mut().pointer.take().is_some()
                || self.card_hover.is_some()
                || self.proof_hover.is_some()
                || self.kern_hover.is_some())
        {
            self.card_hover = None;
            self.proof_hover = None;
            self.kern_hover = None;
            ctx.request_render();
        }
    }

    fn on_anim_frame(
        &mut self,
        ctx: &mut UpdateCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        interval: u64,
    ) {
        if self.tool == Tool::Interpolation && self.hoi.as_ref().is_some_and(|data| data.playing) {
            // Cap per-frame delta so window switches or slow frames never jump.
            let dt_secs = (interval as f64 / 1_000_000_000.0).min(0.05);
            if dt_secs > 0.0 {
                ctx.submit_action::<EditorEvent>(EditorEvent::Interpolation(
                    InterpolationEvent::AdvancePlayback(dt_secs),
                ));
            }
            ctx.request_anim_frame();
            return;
        }
        if self.tool != Tool::Text || self.text.is_none() {
            return;
        }

        // Without focus, or after the timeout, the caret stays solid and no frame is requested.
        // Input and a return of focus set the elapsed time to zero and request a frame again.
        let blinking = ctx.is_window_focused()
            && ctx.is_focus_target()
            && self.cursor_blink_elapsed_ns < CURSOR_BLINK_TIMEOUT_NS;
        if !blinking {
            if !self.cursor_visible {
                self.cursor_visible = true;
                ctx.request_paint_only();
            }
            return;
        }
        self.cursor_blink_elapsed_ns = self.cursor_blink_elapsed_ns.saturating_add(interval);
        // Keep the exact half-cycle boundary visible. Headless proof renders
        // after a 500 ms settle frame, while a real display crosses the
        // boundary on its following frame.
        let visible = cursor_visible_at(self.cursor_blink_elapsed_ns);
        if visible != self.cursor_visible {
            self.cursor_visible = visible;
            ctx.request_paint_only();
        }
        ctx.request_anim_frame();
    }

    fn accessibility_role(&self) -> Role {
        Role::Canvas
    }

    fn get_cursor(&self, ctx: &QueryCtx<'_>, pos: Point) -> CursorIcon {
        if self.tool == Tool::Interpolation {
            return if self.hoi_drag.is_some() {
                CursorIcon::Grabbing
            } else if self.interpolation_hit(ctx.to_local(pos)).is_some() {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            };
        }
        let at = ctx.to_local(pos);
        if matches!(self.drag, Drag::None)
            && !self.read_only_instance
            && let Some(card) = self.metrics_layout().filter(|card| card.contains(at))
        {
            return if card.picker().contains(at) {
                CursorIcon::Pointer
            } else if self.card_field_at(at).is_some() {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            };
        }
        if self.tool == Tool::Text {
            if matches!(self.drag, Drag::Kern { .. }) {
                return CursorIcon::Grabbing;
            }
            if self.kern_hover.is_some() {
                return CursorIcon::Grab;
            }
        }
        if matches!(self.drag, Drag::Tunni { .. } | Drag::CurveReshape { .. }) {
            return CursorIcon::Grabbing;
        }
        if self.tool == Tool::Select
            && matches!(self.drag, Drag::None)
            && self.hit_point(at).is_none()
            && self.hit_tunni_midpoint(at).is_some()
        {
            return CursorIcon::Grab;
        }
        let resizing = match self.drag {
            Drag::AiResize { handle } => Some(handle),
            _ => self.ai_hover,
        };
        if let Some(handle) = resizing {
            return match handle {
                (0, _) => CursorIcon::NsResize,
                (_, 0) => CursorIcon::EwResize,
                (-1, 1) | (1, -1) => CursorIcon::NwseResize,
                _ => CursorIcon::NeswResize,
            };
        }
        if self.tool == Tool::Hand {
            if matches!(self.drag, Drag::Pan { .. }) {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            }
        } else if self.tool == Tool::Measure {
            CursorIcon::Crosshair
        } else {
            CursorIcon::Default
        }
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_description(format!("Glyph editor: {}", self.session.glyph_name));
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }
}

#[cfg(test)]
mod tests;

/// Reuse curve and continuity analysis across pans, zooms, and pointer movement.
#[derive(Default)]
struct CombCache {
    curves: Vec<Vec<runebender::analysis::curve::Cubic>>,
    profile: runebender::analysis::curve::CurvatureProfile,
    profile_current: bool,
    continuity: Vec<runebender::analysis::curve::NodeContinuity>,
    continuity_current: bool,
    reference: Option<f64>,
}
