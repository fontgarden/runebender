// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Xilem view that hosts the editor widget.
//! The view options, underlay and picture values that it passes to the widget are also here.

use super::*;

pub(super) fn dispatch_editor_event(
    app: &mut Workspace,
    session: &mut Session,
    event: EditorEvent,
    on_event: impl FnOnce(&mut Workspace, EditorEvent),
) {
    if matches!(
        &event,
        EditorEvent::SketchChanged | EditorEvent::Interpolation(_)
    ) {
        on_event(app, event);
        return;
    }
    match app.sync_session_from(session) {
        SessionSyncOutcome::Changed => on_event(app, event),
        SessionSyncOutcome::Unchanged if !matches!(event, EditorEvent::Edited) => {
            on_event(app, event);
        }
        // The gesture changed no geometry, but it can have changed the selection.
        SessionSyncOutcome::Unchanged => on_event(app, EditorEvent::Selection),
        SessionSyncOutcome::Rejected => {}
    }
}

fn interp_eq(a: &Option<Arc<InstanceGeometry>>, b: &Option<Arc<InstanceGeometry>>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        (None, None) => true,
        _ => false,
    }
}

pub(crate) struct EditorView<F> {
    read_only_instance: bool,
    hoi: Option<Arc<InterpolationCanvas>>,
    preview_hold: Option<Arc<std::sync::atomic::AtomicBool>>,
    session: Arc<Session>,
    palette: Arc<Palette>,
    groups: (String, String),
    coord_reference: Quadrant,
    mark: Option<xilem::Color>,
    tool: Tool,
    sketch: Arc<Mutex<SketchLayer>>,
    sketch_source: usize,
    sketch_revision: u64,
    preview_mode: bool,
    view: ViewOptions,
    ghosts: Arc<Vec<Arc<kurbo::BezPath>>>,
    interp: Option<Arc<InstanceGeometry>>,
    underlay: Underlay,
    text: Option<crate::application::controller::features::text::TextInputs>,
    ai_ghost: Option<Arc<ShapeGhost>>,
    focus_target: Arc<Mutex<Option<WidgetId>>>,
    on_event: F,
}

// The editor takes every input it draws from as its own argument, so the
// call site reads as a list of what the view depends on.
#[expect(
    clippy::too_many_arguments,
    reason = "one argument per layer this paint pass draws"
)]
pub(crate) fn editor<F: Fn(&mut Workspace, EditorEvent) + 'static>(
    session: Arc<Session>,
    palette: Arc<Palette>,
    groups: (String, String),
    coord_reference: Quadrant,
    mark: Option<xilem::Color>,
    tool: Tool,
    sketch: Arc<Mutex<SketchLayer>>,
    sketch_source: usize,
    preview_mode: bool,
    view: ViewOptions,
    ghosts: Arc<Vec<Arc<kurbo::BezPath>>>,
    interp: Option<Arc<InstanceGeometry>>,
    underlay: Underlay,
    text: Option<crate::application::controller::features::text::TextInputs>,
    ai_ghost: Option<Arc<ShapeGhost>>,
    focus_target: Arc<Mutex<Option<WidgetId>>>,
    on_event: F,
) -> EditorView<F> {
    let sketch_revision = sketch
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .revision();
    EditorView {
        read_only_instance: interp.is_some(),
        hoi: None,
        preview_hold: None,
        session,
        palette,
        groups,
        coord_reference,
        mark,
        tool,
        sketch,
        sketch_source,
        sketch_revision,
        preview_mode,
        view,
        ghosts,
        interp,
        underlay,
        text,
        ai_ghost,
        focus_target,
        on_event,
    }
}

pub(crate) use crate::application::command::choices::ViewOptions;

impl ViewOptions {
    /// Whether anything in the measure group is on.
    pub(crate) fn measures(self) -> bool {
        self.colorize || self.handles || self.segments || self.sizes || self.spans || self.bearings
    }

    /// A length, spelled the way the options ask for.
    pub(super) fn label(self, value: i64) -> String {
        if self.popcount {
            runebender::analysis::measure::label(value)
        } else {
            value.to_string()
        }
    }
}

/// What is drawn under the outline: the UFO background layer, a
/// reference glyph, and an optional proposal comparison. All are
/// read-only; the warm proposal is stronger so it remains legible
/// against the editable foreground.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Underlay {
    /// The glyph's contours in the UFO's background layer.
    pub background: Option<Arc<kurbo::BezPath>>,
    /// Another glyph, shown behind this one.
    pub reference: Option<Arc<kurbo::BezPath>>,
    /// Anchor positions of the other masters whose overlay is visible.
    pub comparison_anchors: Vec<Point>,
    /// Marks positioned by matching `_anchor`/`anchor` pairs.
    pub mark_cloud: Vec<Arc<kurbo::BezPath>>,
    /// A waiting proposal for this glyph, shown in warm amber.
    pub proposal: Option<Arc<kurbo::BezPath>>,
    /// A completed, unapplied Brush draft rendered without compiling the font.
    pub brush_candidate: Option<Arc<kurbo::BezPath>>,
    /// Live preview of an uncommitted `Offset ±` or `Stroke` operation on the open glyph.
    pub offset_preview: Option<Arc<kurbo::BezPath>>,
    /// Live outlines of attached Glyphs-style `_corner.*` and `_cap.*` components.
    pub corner_previews: Vec<Arc<kurbo::BezPath>>,
    /// The picture placed behind the glyph, such as a page of calligraphy to trace.
    pub image: Option<PlacedImage>,
    /// Font-wide (global) and glyph-local UFO guidelines.
    pub guidelines: Vec<runebender::font::model::font_info::CanonicalGuideline>,
    /// PostScript alignment zones (`BlueValues` and `OtherBlues`) as `(min_y, max_y)` pairs.
    pub alignment_zones: Vec<(f64, f64)>,
    /// Whether this glyph has structural or contour-winding incompatibility across masters.
    pub incompatible: bool,
    /// Smooth-node coordinates on the active master with cross-master interpolation kinks.
    pub interpolation_kinks: Vec<Point>,
    /// Authored `(vertical_advance, vertical_origin)` when set for CJKV vertical layout.
    pub vertical_metrics: Option<(f64, Option<f64>)>,
    /// Show the CJKV em-box and ICF optical reference guides on the edit canvas.
    pub cjkv_em_box: bool,
}

/// A decoded picture and where it sits on the canvas.
#[derive(Clone, PartialEq)]
pub(crate) struct PlacedImage {
    /// The pixels, already faded to sit behind the outline.
    pub data: ImageData,
    /// Maps pixel space (origin at the top left, y down) to font units.
    pub to_glyph: Affine,
}

impl<F> EditorView<F> {
    pub(crate) fn read_only_instance(mut self, value: bool) -> Self {
        self.read_only_instance = value;
        self
    }

    pub(crate) fn interpolation(mut self, data: Option<Arc<InterpolationCanvas>>) -> Self {
        self.hoi = data;
        self
    }

    /// The flag the canvas sets while a pointer gesture is in progress, so the font
    /// snapshot for the preview compile waits for the gesture to end.
    pub(crate) fn preview_hold(mut self, hold: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.preview_hold = Some(hold);
        self
    }
}

impl<F> ViewMarker for EditorView<F> {}
impl<F: Fn(&mut Workspace, EditorEvent) + 'static> View<Workspace, (), ViewCtx> for EditorView<F> {
    type Element = Pod<EditorWidget>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut Workspace) -> (Self::Element, Self::ViewState) {
        let mut session = (*self.session).clone();
        if self.text.is_some() {
            // Framing is decided in layout, and the text line needs a
            // different frame than one glyph.
            session.fitted = false;
        }
        let widget = EditorWidget {
            hoi: self.hoi.clone(),
            preview_hold: self.preview_hold.clone(),
            hoi_drag: None,
            hoi_control: None,
            hoi_hover: None,
            hoi_marquee: None,
            session,
            palette: self.palette.clone(),
            groups: self.groups.clone(),
            mark: self.mark,
            tool: self.tool,
            sketch: self.sketch.clone(),
            sketch_source: self.sketch_source,
            sketch_image: None,
            comb: CombCache::default(),
            heat: std::cell::RefCell::new(thickness::HeatCache::for_view(
                ctx,
                self.view.synchronous_analysis,
            )),
            grid_dots: std::cell::RefCell::default(),
            preview_mode: self.preview_mode,
            ghosts: self.ghosts.clone(),
            interp: self.interp.clone(),
            read_only_instance: self.read_only_instance,
            underlay: self.underlay.clone(),
            image_preview: None,
            text: self
                .text
                .as_ref()
                .map(crate::application::controller::features::text::TextState::new),
            text_inputs: self.text.clone(),
            size: Size::ZERO,
            drag: Drag::None,
            hover: None,
            hover_vertical: false,
            ruler: None,
            insert_preview: None,
            label_hover: None,
            menu: None,
            view: self.view,
            field: None,
            field_buf: String::new(),
            kern_groups: [false; 2],
            field_typed: false,
            coord_reference: self.coord_reference,
            card_hover: None,
            ai_box: None,
            ai_hover: None,
            ai_ghost: None,
            proof_hover: None,
            kern_hover: None,
            kern_alt_down: false,
            cursor_blink_elapsed_ns: 0,
            cursor_visible: true,
            snap_guides: Vec::new(),
            drag_snap_targets: None,
        };
        let pod = ctx.with_action_widget(|ctx| ctx.create_pod(widget));
        *self
            .focus_target
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(pod.new_widget.id());
        (pod, ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        (): &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut Workspace,
    ) {
        let mut dirty = false;
        let session_changed = !Arc::ptr_eq(&self.session, &prev.session);
        if !matches!(
            (&self.preview_hold, &element.widget.preview_hold),
            (Some(new), Some(old)) if Arc::ptr_eq(new, old)
        ) {
            element.widget.hold_preview(false);
            element.widget.preview_hold = self.preview_hold.clone();
        }
        if self.hoi != prev.hoi {
            let reframe = match (&self.hoi, &prev.hoi) {
                (Some(a), Some(b)) => a.glyph != b.glyph || a.interval != b.interval,
                (Some(_), None) => true,
                _ => false,
            };
            let obsolete = match (&self.hoi, &prev.hoi) {
                (Some(a), Some(b)) => a.revision != b.revision || a.preview_only != b.preview_only,
                _ => true,
            };
            let started_playing = self.hoi.as_ref().is_some_and(|data| data.playing)
                && !prev.hoi.as_ref().is_some_and(|data| data.playing);
            element.widget.hoi = self.hoi.clone();
            if reframe || obsolete {
                element.widget.hoi_drag = None;
            }
            if reframe {
                element.widget.fit_interpolation();
            }
            if started_playing {
                element.ctx.request_anim_frame();
            }
            dirty = true;
        }
        if !Arc::ptr_eq(&self.palette, &prev.palette) {
            element.widget.palette = self.palette.clone();
            dirty = true;
        }
        if !Arc::ptr_eq(&self.session, &prev.session) {
            if self.session.canonical_address() != prev.session.canonical_address() {
                element.widget.comb = CombCache::default();
                element.widget.field = None;
                element.widget.ai_box = None;
                element.widget.ai_hover = None;
                element.widget.ai_ghost = None;
                element.widget.snap_guides.clear();
                element.widget.drag_snap_targets = None;
            }
            if matches!(element.widget.field, Some(MetricField::Coord(_)))
                && self.session.selection != element.widget.session.selection
            {
                element.widget.field = None;
            }
            let viewport = element.widget.session.viewport.clone();
            let fitted = element.widget.session.fitted;
            element.widget.session = (*self.session).clone();
            element.widget.session.viewport = viewport;
            element.widget.session.fitted = fitted;
            // A press on another part's point opened that part: keep the press going as a
            // drag of the point it selected.
            if let Drag::Enter { start } = element.widget.drag {
                element.widget.drag = if !element.widget.session.has_selection() {
                    Drag::None
                } else {
                    element.widget.session.begin_point_drag();
                    Drag::Points { start }
                };
            }
            dirty = true;
        }
        if self.tool != prev.tool
            || self.sketch_source != prev.sketch_source
            || self.session.canonical_address() != prev.session.canonical_address()
            || self
                .text
                .as_ref()
                .zip(prev.text.as_ref())
                .is_some_and(|(a, b)| !a.same_context(b) || a.replaced_text(b))
        {
            element.widget.proof_hover = None;
            element.widget.kern_hover = None;
            if matches!(element.widget.drag, Drag::Kern { .. })
                && let Some(event) = tools::text::finish_kern(element.widget, true)
            {
                element.ctx.submit_action::<EditorEvent>(event);
            }
            element.ctx.request_cursor_icon_change();
        }
        if self.tool != prev.tool {
            element.widget.hoi_drag = None;
            element.widget.snap_guides.clear();
            element.widget.drag_snap_targets = None;
            element.widget.tool = self.tool;
            element.widget.cursor_blink_elapsed_ns = 0;
            element.widget.cursor_visible = true;
            if self.tool != Tool::AiShape {
                element.widget.ai_box = None;
                element.widget.ai_ghost = None;
            }
            if self.tool == Tool::Text {
                element.ctx.request_anim_frame();
            }
            if self.tool != Tool::Pen {
                element.widget.session.pen_cancel();
            }
            dirty = true;
        }
        if self.sketch_source != prev.sketch_source {
            element.widget.field = None;
            element.widget.sketch_source = self.sketch_source;
            dirty = true;
        }
        let ghost_same = match (&self.ai_ghost, &prev.ai_ghost) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !ghost_same {
            element.widget.ai_ghost = self.ai_ghost.clone();
            dirty = true;
        }
        if self.sketch_revision != prev.sketch_revision {
            dirty = true;
        }
        if self.preview_mode != prev.preview_mode {
            element.widget.preview_mode = self.preview_mode;
            dirty = true;
        }
        if self.coord_reference != prev.coord_reference {
            if matches!(element.widget.field, Some(MetricField::Coord(_))) {
                element.widget.field = None;
            }
            element.widget.coord_reference = self.coord_reference;
            dirty = true;
        }
        if self.groups != prev.groups {
            element.widget.groups = self.groups.clone();
            dirty = true;
        }
        if self.mark != prev.mark {
            element.widget.mark = self.mark;
            dirty = true;
        }
        if self.view != prev.view {
            if !self.view.comb {
                element.widget.comb = CombCache::default();
            }
            element.widget.view = self.view;
            dirty = true;
        }
        // The pane allocates the ghost list on every rebuild; the paths inside it are shared
        // with the font, so the same set of them means the same ghosts.
        let same_ghosts = self.ghosts.len() == prev.ghosts.len()
            && self
                .ghosts
                .iter()
                .zip(prev.ghosts.iter())
                .all(|(a, b)| Arc::ptr_eq(a, b));
        if !same_ghosts {
            element.widget.ghosts = self.ghosts.clone();
            dirty = true;
        }
        if self.read_only_instance != prev.read_only_instance {
            element.widget.read_only_instance = self.read_only_instance;
            element.widget.drag = Drag::None;
            element.widget.snap_guides.clear();
            element.widget.drag_snap_targets = None;
            dirty = true;
        }
        if !interp_eq(&self.interp, &prev.interp) {
            element.widget.interp = self.interp.clone();
            dirty = true;
        }
        if self.underlay != prev.underlay {
            element.widget.underlay = self.underlay.clone();
            dirty = true;
        }
        // The buffer is the widget's while the tool is in hand, so this
        // only replaces it when the app supplies a different one: a new
        // master, a reopened glyph, or the tool being picked up.
        if self.text != element.widget.text_inputs {
            let mut refresh = None;
            match (&self.text, element.widget.text.as_mut()) {
                // A document/tab switch restores that tab's parked text rather
                // than carrying the previous widget-owned buffer across.
                (Some(inputs), Some(_))
                    if element
                        .widget
                        .text_inputs
                        .as_ref()
                        .is_some_and(|old| !inputs.same_context(old)) =>
                {
                    element.widget.text = Some(
                        crate::application::controller::features::text::TextState::new(inputs),
                    );
                    element.widget.fit_text();
                    element.ctx.request_layout();
                }
                // A live client can replace the line without a widget input event.
                // Ordinary typing already changed the widget buffer, so do not
                // reconstruct it (and lose its caret) when the app catches up.
                (Some(inputs), Some(state))
                    if element.widget.text_inputs.as_ref().is_some_and(|old| {
                        inputs.replaced_text(old) && state.buffer.text() != inputs.initial_text()
                    }) =>
                {
                    *state = crate::application::controller::features::text::TextState::new(inputs);
                    element.widget.fit_text();
                    element.ctx.request_layout();
                }
                // Same tool, new master or edited glyph: keep what has
                // been typed and re-read the metrics, with the edited glyph kept in place.
                (Some(inputs), Some(state)) => {
                    // The post-shaping pair preview of a line without live layout tables.
                    if !matches!(element.widget.drag, Drag::Kern { .. }) {
                        state.buffer.preview_drag_gap(None);
                    }
                    refresh = Some(inputs);
                }
                (Some(inputs), None) => {
                    element.widget.text = Some(
                        crate::application::controller::features::text::TextState::new(inputs),
                    );
                    element.widget.fit_text();
                    element.ctx.request_layout();
                }
                // Park the buffer between tool changes; only Text handles typing.
                (None, _) => {}
            }
            if let Some(inputs) = refresh {
                element.widget.refresh_text(inputs);
            }
            element.widget.text_inputs = self.text.clone();
            dirty = true;
        } else if session_changed && element.widget.follow_session() {
            dirty = true;
        }
        if dirty {
            element.ctx.request_render();
        }
    }

    fn teardown(&self, (): &mut Self::ViewState, _: &mut ViewCtx, element: Mut<'_, Self::Element>) {
        // A canvas that goes away during a gesture must not leave the snapshot on hold.
        element.widget.hold_preview(false);
    }

    fn message(
        &self,
        (): &mut Self::ViewState,
        message: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut Workspace,
    ) -> MessageResult<()> {
        if let Some(field) = message.take_message::<thickness::Completed>() {
            if element.widget.heat.get_mut().accept(*field) {
                element.ctx.request_paint_only();
            }
            return MessageResult::Nop;
        }
        match message.take_message::<EditorEvent>() {
            Some(event) => {
                // The island is the live source of truth while editing. Pull its
                // session back into the app before the callback runs, so save and
                // the grid preview see the edits (the widget edits its own clone).
                dispatch_editor_event(app, &mut element.widget.session, *event, &self.on_event);
                MessageResult::Action(())
            }
            None => MessageResult::Stale,
        }
    }
}
