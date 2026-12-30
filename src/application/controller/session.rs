// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Edit sessions: one glyph, its selection, viewport, and undo stack,
//! and the tabs that hold them: opening a glyph, parking and resuming,
//! switching masters, and the axis location.
//!
//! Selection, gestures and outline commands use stable canonical identities and owned layer
//! transactions.
//! UFO contours and images appear only as explicit import or format-boundary payloads.

use crate::application::controller::component_host::{self, ComponentHost, Part};
use crate::application::controller::features::label;
use crate::application::controller::features::metaballs;
use crate::application::services::host;
use crate::application::state::font_model::FontModel;
use crate::application::state::workspace::{
    InstanceGeometry, Mode, OffMasterEditMode, Tab, TextContext, Tool, Workspace,
};
use crate::application::views::modes::glyph_grid::cells_of;
use crate::application::views::panels::sections::metric_bufs;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use masonry::kurbo::{self as kurbo, BezPath, Point, Rect};
use runebender::font::DocumentSegmentEndpoint;
use runebender::font::model::glyph_metadata::MarkColor;
use runebender::font::project::CanonicalLayerTransaction;
use runebender::font::{AnchorId, ComponentId, ContourId, LayerPointType, LayerView, PointId};
use runebender::outline::glyph_paths;
use runebender::outline::glyph_paths::round_units;
use runebender::ui::editing::viewport::ViewPort;

/// Boolean operation kinds, mapped to `linesweeper::BinaryOp` internally.
#[derive(Clone, Copy)]
pub(crate) enum BoolOp {
    Union,
    Subtract,
    Intersect,
    Exclude,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Metrics {
    pub upm: f64,
    pub ascender: f64,
    pub descender: f64,
    pub x_height: f64,
    pub cap_height: f64,
    pub italic_angle: f64,
}

impl Metrics {
    #[cfg(test)]
    pub(crate) fn of(font: &norad::Font) -> Self {
        let info = &font.font_info;
        let upm = info.units_per_em.map(|u| u.as_f64()).unwrap_or(1000.0);
        Self {
            upm,
            ascender: info.ascender.unwrap_or(upm * 0.8),
            descender: info.descender.unwrap_or(-upm * 0.2),
            x_height: info.x_height.unwrap_or(upm * 0.5),
            cap_height: info.cap_height.unwrap_or(upm * 0.7),
            italic_angle: info.italic_angle.unwrap_or(0.0),
        }
    }

    pub(crate) fn of_canonical(
        info: &runebender::font::model::font_info::CanonicalFontInfo,
    ) -> Self {
        let metrics = info.metrics.resolved();
        Self {
            upm: metrics.units_per_em,
            ascender: metrics.ascender,
            descender: metrics.descender,
            x_height: metrics.x_height,
            cap_height: metrics.cap_height,
            italic_angle: info.metrics.italic_angle.unwrap_or(0.0),
        }
    }
}

/// One point, as the editor sees it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PointView {
    pub id: PointId,
    pub point: Point,
    pub on_curve: bool,
    pub smooth: bool,
    pub start: bool,
}

/// One explicit cubic segment on the active layer, with stable handle identities and design positions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CubicSegmentInfo {
    pub p0: Point,
    pub c1_id: PointId,
    pub c1: Point,
    pub c2_id: PointId,
    pub c2: Point,
    pub p3: Point,
}

/// Where a click would split a segment; see [`Session::segment_insert_at`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SegmentInsert {
    target: SegmentTarget,
    pub t: f64,
    pub point: Point,
    pub curve: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SegmentTarget {
    Direct(PointId, PointId),
    ImpliedQuadratic(DocumentSegmentEndpoint, PointId, DocumentSegmentEndpoint),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionSyncOutcome {
    Changed,
    Unchanged,
    Rejected,
}

/// Resolve one palette label to the canonical semantic mark pair.
///
/// Unknown labels retain the established application behavior of clearing the
/// mark rather than storing a label without a public color.
pub(crate) fn semantic_mark(label: Option<&str>) -> (Option<&str>, Option<MarkColor>) {
    let color = label
        .and_then(runebender::ui::theme::ufo_rgba_for_label)
        .and_then(|rgba| MarkColor::parse(&rgba));
    if color.is_some() {
        (label, color)
    } else {
        (None, None)
    }
}

#[derive(Clone)]
pub(crate) struct Session {
    pub glyph_name: String,
    /// Snapping policy owned by this editing context, not the font document.
    pub grid_spacing: f64,
    pub metaballs: metaballs::MetaballSelection,
    /// The label tool's active letter and polygon in progress.
    pub label: label::LabelState,
    /// The open source is neural: this glyph is an item with no advance box or metrics.
    pub neural: bool,
    /// The layer's picture is selected, for moving, resizing and removing.
    pub image_selected: bool,
    pub metaball_preview: BezPath,
    /// Components, resolved against the font at session creation.
    pub components: BezPath,
    /// Resolved path for each top-level component, for selection and feedback.
    component_cache: Vec<runebender::outline::component_ops::ResolvedDocumentComponent>,
    /// Font/style default live stroke used when resolving inherited contour strokes.
    default_stroke: Option<runebender::outline::effects::StrokeStyle>,
    /// Fresh no-op transaction used to start one owned canonical edit.
    canonical_base: Option<CanonicalLayerTransaction>,
    /// Pre-edit interpolated geometry captured when editing off-master.
    off_master_baseline: Option<OffMasterBaseline>,
    /// Keep the latest off-master status note across `finish_open_glyph_refresh`.
    preserve_note: bool,
    /// Completed canonical edit waiting for the workspace Project to commit it.
    pub(crate) pending_canonical: Option<CanonicalLayerTransaction>,
    pending_canonical_label: Option<&'static str>,
    /// A rejected transaction whose layer could not be reloaded cannot fall through a later
    /// compatibility sync from the same widget-owned session.
    sync_rejected: bool,
    active_point_drag: Option<CanonicalPointDrag>,
    active_handle_pair_drag: Option<CanonicalGesture>,
    active_component_drag: Option<CanonicalComponentDrag>,
    active_metric_drag: Option<CanonicalGesture>,
    active_metaball_drag: Option<CanonicalGesture>,
    pub metrics: Metrics,
    pub selection: HashSet<PointId>,
    pub viewport: ViewPort,
    pub fitted: bool,
    in_drag: bool,
    /// The stable canonical contour the ordinary pen is extending.
    active_contour: Option<ContourId>,
    /// In-progress ordinary-pen points used to derive the next canonical segment.
    pen: Vec<PenPt>,
    /// The stable canonical contour the hyperbezier pen is extending.
    active_hyper_contour: Option<ContourId>,
    /// Selected anchors. They select, move, nudge and delete with the selected points.
    pub selected_anchors: HashSet<AnchorId>,
    /// Anchors of each component base the open glyph places, by base glyph name, so
    /// anchor-locked components can follow a drag before it is committed.
    alignment_bases: Arc<HashMap<String, Vec<(String, Point)>>>,
    /// The selected top-level component, if any.
    pub selected_component: Option<ComponentId>,
    /// Last flip or rotation, re-applied by Duplicate + Repeat.
    last_transform: Option<kurbo::Affine>,
    /// The composite this glyph was opened inside, when it was entered as a component.
    pub(crate) host: Option<ComponentHost>,
    /// The root composite's other parts, drawn around the open glyph.
    pub(crate) parts: Arc<Vec<Part>>,
    /// How the root composite's components align, when the open glyph is one of them.
    pub(crate) host_alignment: Option<Arc<component_host::HostAlignment>>,
}

#[derive(Clone, Debug)]
struct OffMasterBaseline {
    location: runebender::font::var_model::Location,
    points: Vec<Vec<Point>>,
    anchors: Vec<(String, Point)>,
    width: f64,
}

#[derive(Clone)]
struct CanonicalPointDrag {
    transaction: CanonicalLayerTransaction,
    origins: Vec<(PointId, Point)>,
    /// Where each selected anchor began.
    anchor_origins: Vec<(AnchorId, Point)>,
    /// Components and composite parts as the drag began, which aligned components and parts
    /// are moved from as the anchors move.
    component_cache: Vec<runebender::outline::component_ops::ResolvedDocumentComponent>,
    parts: Arc<Vec<Part>>,
    changed: bool,
    /// Whether on-curve points move without their handles (Option held).
    independent: bool,
}

#[derive(Clone)]
struct CanonicalGesture {
    transaction: CanonicalLayerTransaction,
    changed: bool,
}

#[derive(Clone)]
struct CanonicalComponentDrag {
    gesture: CanonicalGesture,
    component_cache: Vec<runebender::outline::component_ops::ResolvedDocumentComponent>,
    components: BezPath,
}

/// One point in the pen's in-progress buffer.
#[derive(Clone, Copy)]
struct PenPt {
    point: Point,
    off: bool,
}

impl Session {
    /// Build an inactive session with metrics from the canonical active source.
    pub(crate) fn inactive_from_model(font: &FontModel) -> Self {
        Self::inactive_with_metrics(Metrics::of_canonical(font.font_info()))
    }

    /// Build an editor session with metrics from the canonical active source.
    pub(crate) fn new_from_model(font: &FontModel, name: &str) -> Option<Self> {
        // The Layers panel may have chosen another layer of this glyph to edit.
        let layer = font.active_layer_address(name).map(|address| address.layer);
        Self::new_from_project(
            &font.project,
            name,
            Metrics::of_canonical(font.font_info()),
            layer,
        )
    }

    fn inactive_with_metrics(metrics: Metrics) -> Self {
        Self {
            glyph_name: String::new(),
            grid_spacing: crate::application::services::config::grid_spacing(),
            metaball_preview: BezPath::new(),
            components: BezPath::new(),
            component_cache: Vec::new(),
            default_stroke: None,
            canonical_base: None,
            off_master_baseline: None,
            preserve_note: false,
            pending_canonical: None,
            pending_canonical_label: None,
            sync_rejected: false,
            active_point_drag: None,
            active_handle_pair_drag: None,
            active_component_drag: None,
            active_metric_drag: None,
            active_metaball_drag: None,
            metaballs: metaballs::MetaballSelection::default(),
            label: label::LabelState::default(),
            neural: false,
            image_selected: false,
            metrics,
            selection: HashSet::new(),
            viewport: ViewPort::new(),
            fitted: false,
            in_drag: false,
            active_contour: None,
            pen: Vec::new(),
            active_hyper_contour: None,
            selected_anchors: HashSet::new(),
            alignment_bases: Arc::default(),
            selected_component: None,
            last_transform: None,
            host: None,
            parts: Arc::default(),
            host_alignment: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn new(font: &norad::Font, name: &str) -> Option<Self> {
        let project = runebender::font::project::Project::from_source(
            runebender::font::project::SourceInput::from_font(
                font.clone(),
                std::path::PathBuf::from("memory.ufo"),
            ),
        )
        .expect("valid source fixture");
        Self::new_from_project(&project, name, Metrics::of(font), None)
    }

    fn new_from_project(
        project: &runebender::font::project::Project,
        name: &str,
        metrics: Metrics,
        layer: Option<runebender::font::variable::LayerId>,
    ) -> Option<Self> {
        let source = project.source_id(project.active_source_index())?;
        let layer_id = match layer {
            Some(layer) => layer,
            None => project.document_source(source)?.default_layer(),
        };
        project.document_layer(name, &layer_id)?;
        let address = runebender::font::variable::GlyphLayerAddress {
            glyph: name.to_owned(),
            layer: layer_id,
        };
        let component_cache = resolved_document_components(project, &address).ok()?;
        let components = combined_component_path(&component_cache);
        let canonical_base = project.begin_document_layer_transaction(&address).ok();
        let default_stroke = project
            .document_default_stroke()
            .map(|spec| spec.to_stroke_style());
        let standard = runebender::font::standard::DesignStandard::detect_for_project(project);
        let mut session = Self {
            glyph_name: name.to_string(),
            grid_spacing: crate::application::services::config::grid_spacing_for_standard(standard),
            metaball_preview: BezPath::new(),
            components,
            component_cache,
            default_stroke,
            canonical_base,
            off_master_baseline: None,
            preserve_note: false,
            pending_canonical: None,
            pending_canonical_label: None,
            sync_rejected: false,
            active_point_drag: None,
            active_handle_pair_drag: None,
            active_component_drag: None,
            active_metric_drag: None,
            active_metaball_drag: None,
            metaballs: metaballs::MetaballSelection::default(),
            label: label::LabelState::default(),
            neural: project.is_neural(),
            image_selected: false,
            metrics,
            selection: HashSet::new(),
            viewport: ViewPort::new(),
            fitted: false,
            in_drag: false,
            active_contour: None,
            pen: Vec::new(),
            active_hyper_contour: None,
            selected_anchors: HashSet::new(),
            alignment_bases: Arc::new(alignment_bases(project, &address)),
            selected_component: None,
            last_transform: None,
            host: None,
            parts: Arc::default(),
            host_alignment: None,
        };
        session.refresh_placement(project, &address.layer);
        session.refresh_metaball_preview();
        Some(session)
    }

    #[cfg(test)]
    fn legacy_point(&self, id: PointId) -> Option<(usize, usize)> {
        self.current_layer()?
            .contours()
            .enumerate()
            .find_map(|(contour, points)| {
                points
                    .points()
                    .position(|candidate| candidate.id() == id)
                    .map(|point| (contour, point))
            })
    }

    #[cfg(test)]
    fn legacy_selection(&self) -> HashSet<(usize, usize)> {
        self.selection
            .iter()
            .filter_map(|id| self.legacy_point(*id))
            .collect()
    }

    pub(crate) fn canonical_selection(&self, layer: LayerView<'_>) -> Vec<PointId> {
        let available: HashSet<_> = layer
            .contours()
            .flat_map(|contour| contour.points().map(|point| point.id()))
            .collect();
        self.selection
            .iter()
            .filter(|id| available.contains(id))
            .copied()
            .collect()
    }

    pub(crate) fn select_canonical_points(&mut self, layer: LayerView<'_>, selected: &[PointId]) {
        let available: HashSet<_> = layer
            .contours()
            .flat_map(|contour| contour.points().map(|point| point.id()))
            .collect();
        self.selection = selected
            .iter()
            .filter(|id| available.contains(id))
            .copied()
            .collect();
    }

    pub(crate) fn contour_selected(&self, contour: usize) -> bool {
        self.current_layer()
            .and_then(|layer| layer.contours().nth(contour))
            .is_some_and(|contour| {
                contour
                    .points()
                    .any(|point| self.selection.contains(&point.id()))
            })
    }

    pub(crate) fn contour_point_counts(&self) -> Vec<usize> {
        self.current_layer()
            .into_iter()
            .flat_map(|layer| layer.contours().map(|contour| contour.points().count()))
            .collect()
    }

    pub(crate) fn component_references(&self) -> Vec<String> {
        self.current_layer()
            .into_iter()
            .flat_map(|layer| {
                layer
                    .components()
                    .map(|component| component.reference().to_owned())
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn point_id_at(&self, contour: usize, point: usize) -> Option<PointId> {
        self.current_layer()?
            .contours()
            .nth(contour)?
            .points()
            .nth(point)
            .map(|point| point.id())
    }

    pub(crate) fn select_contour(&mut self, contour: usize) -> usize {
        self.selection = self
            .current_layer()
            .and_then(|layer| layer.contours().nth(contour))
            .into_iter()
            .flat_map(|contour| contour.points().map(|point| point.id()))
            .collect();
        self.selection.len()
    }

    pub(crate) fn advance(&self) -> f64 {
        self.current_layer().map_or(0.0, LayerView::width)
    }

    pub(crate) fn has_image(&self) -> bool {
        self.current_layer()
            .is_some_and(|layer| layer.image().is_some())
    }

    pub(crate) fn codepoint(&self) -> Option<char> {
        self.current_layer()?.codepoints().next()
    }

    /// Materialize a detached UFO value for application fixtures.
    #[cfg(test)]
    pub(crate) fn projected_glyph(&self) -> Option<norad::Glyph> {
        self.current_layer()
            .map(runebender::formats::ufo::glyph_from_layer)
    }

    pub(crate) fn anchor_points(&self) -> Vec<(AnchorId, Point)> {
        self.current_layer()
            .into_iter()
            .flat_map(|layer| {
                layer
                    .anchors()
                    .map(|anchor| (anchor.id(), anchor.position()))
            })
            .collect()
    }

    pub(crate) fn named_anchors(&self) -> Vec<(String, Point)> {
        self.current_layer()
            .into_iter()
            .flat_map(|layer| {
                layer
                    .anchors()
                    .map(|anchor| (anchor.name().to_owned(), anchor.position()))
            })
            .collect()
    }

    /// Signed handle offset in font units, only when there is a unique base point.
    pub(crate) fn selected_handle_delta(&self) -> Option<kurbo::Vec2> {
        if self.selection.len() != 1 {
            return None;
        }
        let selected = *self.selection.iter().next()?;
        let mut edges =
            component_host::handle_edges(self.current_layer()?).filter(|(id, _)| *id == selected);
        let (_, line) = edges.next()?;
        // A shared quadratic control has two possible origins.
        edges.next().is_none().then_some(line.p0 - line.p1)
    }

    pub(crate) fn handle_lines(&self) -> Vec<kurbo::Line> {
        let Some(layer) = self.current_layer() else {
            return Vec::new();
        };
        let mut lines = component_host::layer_handles(layer, kurbo::Affine::IDENTITY);
        for (endpoint, handle) in self.pen_handle_previews() {
            lines.push(kurbo::Line::new(endpoint, handle));
        }
        lines
    }

    /// The ordinary pen's transient handles, in design space.
    ///
    /// The first incoming handle is committed only on close, and the current
    /// outgoing handle is committed by the next segment or close. The canvas
    /// paints both separately from the canonical layer points.
    pub(crate) fn pen_handle_previews(&self) -> Vec<(Point, Point)> {
        let mut previews = Vec::with_capacity(2);
        if let Some(first_on_curve) = self.pen.iter().position(|point| !point.off)
            && let Some(incoming) = first_on_curve
                .checked_sub(1)
                .and_then(|index| self.pen.get(index))
                .filter(|point| point.off)
        {
            previews.push((self.pen[first_on_curve].point, incoming.point));
        }
        if let (Some(endpoint), Some(outgoing)) =
            (Self::pen_endpoint(&self.pen), Self::pen_outgoing(&self.pen))
        {
            previews.push((endpoint, outgoing));
        }
        previews
    }

    pub(crate) fn start_markers(&self) -> Vec<(PointId, Point, Point)> {
        self.current_layer()
            .into_iter()
            .flat_map(|layer| {
                layer.contours().filter_map(|contour| {
                    if !contour.is_closed() {
                        return None;
                    }
                    let points = contour.points().collect::<Vec<_>>();
                    let point = points
                        .iter()
                        .position(|point| point.point_type() != LayerPointType::OffCurve)?;
                    let next = (point + 1) % points.len();
                    let from = points[point].position();
                    let to = points[next].position();
                    (from.distance(to) > 0.001).then_some((points[point].id(), from, to))
                })
            })
            .collect()
    }

    /// Per-contour compatibility metadata for each closed contour: `(start_point, point_count, is_ccw)`.
    #[allow(
        dead_code,
        reason = "retained for compatibility inspection while canvas badge display is refined"
    )]
    pub(crate) fn contour_compatibility_badges(&self) -> Vec<(Point, usize, bool)> {
        use kurbo::Shape as _;

        self.current_layer()
            .into_iter()
            .flat_map(|layer| {
                layer.contours().filter_map(|contour| {
                    if !contour.is_closed() {
                        return None;
                    }
                    let points = contour.points().collect::<Vec<_>>();
                    let start = points
                        .iter()
                        .find(|point| point.point_type() != LayerPointType::OffCurve)?;
                    let area = glyph_paths::ordinary_contour_to_bezpath(contour).area();
                    Some((start.position(), points.len(), area >= 0.0))
                })
            })
            .collect()
    }

    pub(crate) fn segment_bounds(&self) -> Vec<Rect> {
        use kurbo::Shape as _;
        self.current_layer()
            .into_iter()
            .flat_map(runebender::outline::segment_ops::ordinary_layer_segments)
            .map(|segment| segment.seg.bounding_box())
            .collect()
    }

    pub(crate) fn metaball_data(
        &self,
    ) -> Result<
        runebender::font::model::glyph_metadata::Metaballs,
        runebender::font::DocumentEditError,
    > {
        self.current_layer()
            .ok_or(runebender::font::DocumentEditError::MissingLayer)?
            .metaballs()
    }

    pub(crate) fn neural_item_data(
        &self,
    ) -> Result<runebender::font::model::neural_item::NeuralItem, runebender::font::DocumentEditError>
    {
        self.current_layer()
            .ok_or(runebender::font::DocumentEditError::MissingLayer)?
            .neural_item()
    }

    /// Stage a replacement neural item as one undoable edit.
    pub(crate) fn store_neural_item(
        &mut self,
        item: runebender::font::model::neural_item::NeuralItem,
    ) -> Result<bool, String> {
        item.validate()?;
        Ok(self.stage_canonical_edit("label", move |draft| draft.set_neural_item(item)))
    }

    pub(crate) fn set_image(&mut self, image: Option<runebender::font::LayerImage>) -> bool {
        self.stage_canonical_edit("set image", move |draft| Ok(draft.set_image(image)))
    }

    /// The layer's picture, while it has one.
    pub(crate) fn layer_image(&self) -> Option<runebender::font::LayerImage> {
        self.current_layer()?.image().cloned()
    }

    /// Whether the layer's picture is locked against selection and editing.
    pub(crate) fn image_locked(&self) -> bool {
        self.current_layer()
            .is_some_and(|layer| layer.image().is_some() && layer.image_locked())
    }

    /// Place the layer's picture with a new transform, keeping its file and tint.
    pub(crate) fn set_image_transform(&mut self, transform: kurbo::Affine) -> bool {
        if self.image_locked() {
            return false;
        }
        let Some(image) = self.layer_image() else {
            return false;
        };
        let Ok(placed) = runebender::font::LayerImage::new(
            image.file_name().to_path_buf(),
            image.color(),
            transform,
        ) else {
            return false;
        };
        self.stage_canonical_edit("move image", move |draft| Ok(draft.set_image(Some(placed))))
    }

    /// Lock an unlocked picture, or unlock a locked one. Its selection stays.
    pub(crate) fn toggle_image_lock(&mut self) -> bool {
        if self.layer_image().is_none() {
            return false;
        }
        let locked = !self.image_locked();
        self.stage_canonical_edit(
            "lock image",
            move |draft| Ok(draft.set_image_locked(locked)),
        )
    }

    /// Take an unlocked picture off the layer. The source drops its file when nothing else uses
    /// it.
    pub(crate) fn remove_image(&mut self) -> bool {
        if self.layer_image().is_none() || self.image_locked() {
            return false;
        }
        self.image_selected = false;
        self.stage_canonical_edit("remove image", |draft| {
            let unlocked = draft.set_image_locked(false);
            Ok(draft.set_image(None) | unlocked)
        })
    }

    pub(crate) fn current_layer(&self) -> Option<LayerView<'_>> {
        self.current_transaction()
            .map(|transaction| transaction.draft().view())
    }

    fn current_transaction(&self) -> Option<&CanonicalLayerTransaction> {
        self.active_point_drag
            .as_ref()
            .map(|drag| &drag.transaction)
            .or_else(|| {
                self.active_handle_pair_drag
                    .as_ref()
                    .map(|drag| &drag.transaction)
            })
            .or_else(|| {
                self.active_component_drag
                    .as_ref()
                    .map(|drag| &drag.gesture.transaction)
            })
            .or_else(|| {
                self.active_metric_drag
                    .as_ref()
                    .map(|drag| &drag.transaction)
            })
            .or_else(|| {
                self.active_metaball_drag
                    .as_ref()
                    .map(|drag| &drag.transaction)
            })
            .or(self.pending_canonical.as_ref())
            .or(self.canonical_base.as_ref())
    }

    /// The layout values of the layer that a pointer gesture is changing, before the gesture
    /// ends and the workspace commits them: the layer, and the glyph's advance and own
    /// anchors (`None` when it has none of its own).
    ///
    /// A point, anchor, sidebearing or component drag stages its edit in a draft that only
    /// the end of the gesture hands to the project, so the text line reads these values to
    /// follow the drag in the same frame.
    pub(crate) fn gesture_layout_values(
        &self,
    ) -> Option<(
        &runebender::font::variable::LayerId,
        runebender::text::layout_tables::GlyphOverride,
    )> {
        let transaction = self
            .active_point_drag
            .as_ref()
            .map(|drag| &drag.transaction)
            .or_else(|| {
                self.active_metric_drag
                    .as_ref()
                    .map(|drag| &drag.transaction)
            })
            .or_else(|| {
                self.active_component_drag
                    .as_ref()
                    .map(|drag| &drag.gesture.transaction)
            })?;
        let layer = transaction.draft().view();
        // With no resolver this is the layer's own anchors, in the order the committed
        // layout inputs read them.
        let anchors: Vec<(String, f64, f64)> =
            runebender::font::composites::effective_document_anchors(layer, |_| None)
                .into_iter()
                .map(|(name, at)| (name, at.x, at.y))
                .collect();
        let address = transaction.address();
        Some((
            &address.layer,
            runebender::text::layout_tables::GlyphOverride {
                name: address.glyph.clone(),
                advance: layer.width(),
                anchors: (!anchors.is_empty()).then_some(anchors),
            },
        ))
    }

    /// Stable canonical target of this session, including an in-progress edit draft.
    pub(crate) fn canonical_address(
        &self,
    ) -> Option<&runebender::font::variable::GlyphLayerAddress> {
        self.current_transaction()
            .map(|transaction| transaction.address())
    }

    fn stage_canonical_edit(
        &mut self,
        label: &'static str,
        edit: impl FnOnce(
            &mut runebender::font::LayerEditDraft,
        ) -> Result<bool, runebender::font::DocumentEditError>,
    ) -> bool {
        let Some(mut transaction) = self.canonical_base.clone() else {
            return false;
        };
        transaction.draft_mut().set_grid_spacing(self.grid_spacing);
        if edit(transaction.draft_mut()) != Ok(true) {
            return false;
        }
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some(label);
        true
    }

    pub(crate) fn stage_canonical_string_edit(
        &mut self,
        label: &'static str,
        edit: impl FnOnce(&mut runebender::font::LayerEditDraft) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let Some(mut transaction) = self.canonical_base.clone() else {
            return Ok(false);
        };
        transaction.draft_mut().set_grid_spacing(self.grid_spacing);
        if !edit(transaction.draft_mut())? {
            return Ok(false);
        }
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some(label);
        Ok(true)
    }

    /// Whether a gesture currently owns the session's undo transaction.
    #[cfg_attr(
        not(unix),
        allow(dead_code, reason = "the live document mailbox is Unix-only")
    )]
    pub(crate) fn gesture_in_progress(&self) -> bool {
        self.in_drag
    }

    /// Shift all points and anchors horizontally (left-sidebearing drag).
    pub(crate) fn shift_glyph(&mut self, dx: f64) {
        if !dx.is_finite() || dx == 0.0 {
            return;
        }
        if self.active_metric_drag.is_none() {
            let Some(transaction) = self.canonical_base.clone() else {
                return;
            };
            self.active_metric_drag = Some(CanonicalGesture {
                transaction,
                changed: false,
            });
        }
        let drag = self.active_metric_drag.as_mut().expect("initialized");
        let Ok(changed) = drag.transaction.draft_mut().shift_points_and_anchors_x(dx) else {
            return;
        };
        drag.changed |= changed;
        self.in_drag = true;
    }

    pub(crate) fn set_advance(&mut self, w: f64) {
        let width = w.max(0.0);
        if !w.is_finite() || self.advance() == width {
            return;
        }
        let _ = self.stage_canonical_edit("set advance", |draft| draft.set_width(width));
    }

    /// Set advance during a pointer gesture, grouped into one undo step.
    pub(crate) fn drag_advance(&mut self, w: f64) {
        let width = w.max(0.0);
        if !w.is_finite() || self.advance() == width {
            return;
        }
        if self.active_metric_drag.is_none() {
            let Some(transaction) = self.canonical_base.clone() else {
                return;
            };
            self.active_metric_drag = Some(CanonicalGesture {
                transaction,
                changed: false,
            });
        }
        let drag = self.active_metric_drag.as_mut().expect("initialized");
        let Ok(changed) = drag.transaction.draft_mut().set_width(width) else {
            return;
        };
        drag.changed |= changed;
        self.in_drag = true;
    }

    /// Close an advance or sidebearing pointer transaction.
    pub(crate) fn end_metric_drag(&mut self) {
        if let Some(drag) = self.active_metric_drag.take()
            && drag.changed
        {
            self.pending_canonical = Some(drag.transaction);
            self.pending_canonical_label = Some("metric drag");
        }
        self.in_drag = false;
    }

    pub(crate) fn cancel_metric_drag(&mut self) {
        self.active_metric_drag = None;
        self.in_drag = false;
    }

    pub(crate) fn store_metaballs(
        &mut self,
        source: runebender::font::model::glyph_metadata::Metaballs,
        drag: bool,
    ) -> Result<bool, String> {
        if !drag {
            return Ok(self
                .stage_canonical_edit("edit metaballs", move |draft| draft.set_metaballs(source)));
        }
        if self.active_metaball_drag.is_none() {
            let Some(transaction) = self.canonical_base.clone() else {
                return Ok(false);
            };
            self.active_metaball_drag = Some(CanonicalGesture {
                transaction,
                changed: false,
            });
        }
        let gesture = self.active_metaball_drag.as_mut().expect("initialized");
        let changed = gesture
            .transaction
            .draft_mut()
            .set_metaballs(source)
            .map_err(|error| error.to_string())?;
        gesture.changed |= changed;
        self.in_drag = true;
        Ok(changed)
    }

    pub(crate) fn end_metaball_drag(&mut self) {
        if let Some(drag) = self.active_metaball_drag.take()
            && drag.changed
        {
            self.pending_canonical = Some(drag.transaction);
            self.pending_canonical_label = Some("metaball drag");
        }
        self.in_drag = false;
    }

    pub(crate) fn cancel_metaball_drag(&mut self) {
        self.active_metaball_drag = None;
        self.in_drag = false;
        self.refresh_metaball_preview();
    }

    pub(crate) fn outline_arc(&self) -> Arc<BezPath> {
        Arc::new(self.outline())
    }

    pub(crate) fn components_arc(&self) -> Arc<BezPath> {
        Arc::new(self.components.clone())
    }

    pub(crate) fn selected_component_path(&self) -> Option<&BezPath> {
        let selected = self.selected_component?;
        self.component_cache
            .iter()
            .find(|component| component.id == selected)
            .map(|component| &component.path)
    }

    pub(crate) fn component_at(&self, point: Point) -> Option<ComponentId> {
        use kurbo::Shape as _;
        self.component_cache
            .iter()
            .rev()
            .find(|component| component.path.contains(point))
            .map(|component| component.id)
    }

    pub(crate) fn select_component(&mut self, index: usize) -> bool {
        let Some(component) = self
            .component_cache
            .get(index)
            .map(|component| component.id)
        else {
            return false;
        };
        self.clear_selection();
        self.selected_component = Some(component);
        true
    }

    pub(crate) fn select_component_id(&mut self, id: ComponentId) -> bool {
        let Some(index) = self
            .component_cache
            .iter()
            .position(|component| component.id == id)
        else {
            return false;
        };
        self.select_component(index)
    }

    pub(crate) fn component_selected(&self, index: usize) -> bool {
        self.component_cache
            .get(index)
            .is_some_and(|component| Some(component.id) == self.selected_component)
    }

    fn selected_component_index(&self) -> Option<usize> {
        let selected = self.selected_component?;
        self.component_cache
            .iter()
            .position(|component| component.id == selected)
    }

    pub(crate) fn selected_component_aligned(&self) -> Option<bool> {
        let selected = self.selected_component?;
        self.canonical_base
            .as_ref()?
            .draft()
            .view()
            .components()
            .find(|component| component.id() == selected)
            .map(|component| !component.alignment_disabled())
    }

    fn rebuild_combined_components(&mut self) {
        self.components = combined_component_path(&self.component_cache);
    }

    pub(crate) fn drag_component_by(&mut self, dx: f64, dy: f64) -> bool {
        if self.selected_component.is_none()
            || self.selected_component_aligned() == Some(true)
            || !dx.is_finite()
            || !dy.is_finite()
            || (dx == 0.0 && dy == 0.0)
        {
            return false;
        }
        let selected = self.selected_component.expect("checked above");
        if self.active_component_drag.is_none() {
            let Some(transaction) = self.canonical_base.clone() else {
                return false;
            };
            self.active_component_drag = Some(CanonicalComponentDrag {
                gesture: CanonicalGesture {
                    transaction,
                    changed: false,
                },
                component_cache: self.component_cache.clone(),
                components: self.components.clone(),
            });
            self.in_drag = true;
        }
        let changed = {
            let drag = self.active_component_drag.as_mut().expect("initialized");
            let Some(transform) = drag
                .gesture
                .transaction
                .draft()
                .view()
                .components()
                .find(|component| component.id() == selected)
                .map(|component| component.transform())
            else {
                return false;
            };
            let Ok(changed) = drag
                .gesture
                .transaction
                .draft_mut()
                .set_component_transform(selected, kurbo::Affine::translate((dx, dy)) * transform)
            else {
                return false;
            };
            drag.gesture.changed |= changed;
            changed
        };
        if changed {
            let Some(index) = self.selected_component_index() else {
                return false;
            };
            if let Some(component) = self.component_cache.get_mut(index) {
                component.path = kurbo::Affine::translate((dx, dy)) * component.path.clone();
            }
            self.rebuild_combined_components();
        }
        changed
    }

    pub(crate) fn end_component_drag(&mut self) {
        if let Some(drag) = self.active_component_drag.take()
            && drag.gesture.changed
        {
            self.pending_canonical = Some(drag.gesture.transaction);
            self.pending_canonical_label = Some("component drag");
        }
        self.in_drag = false;
    }

    pub(crate) fn cancel_component_drag(&mut self) {
        let Some(drag) = self.active_component_drag.take() else {
            return;
        };
        self.component_cache = drag.component_cache;
        self.components = drag.components;
        self.in_drag = false;
    }

    /// Unexpanded editable contours on the active layer (including open stroke centerlines).
    pub(crate) fn raw_outline(&self) -> BezPath {
        let mut path = self.current_layer().map_or_else(BezPath::new, |layer| {
            glyph_paths::ordinary_layer_contours_to_bezpath(layer)
        });
        path.extend(self.metaball_preview.clone());
        path
    }

    /// Rendered ink outline for the active layer, expanding any live contour strokes.
    pub(crate) fn outline(&self) -> BezPath {
        let mut path = self.current_layer().map_or_else(BezPath::new, |layer| {
            let live = layer.resolved_contour_strokes(self.default_stroke.as_ref());
            if live.is_empty() {
                glyph_paths::ordinary_layer_contours_to_bezpath(layer)
            } else {
                let raw: Vec<(BezPath, Option<runebender::outline::effects::StrokeStyle>)> = layer
                    .contours()
                    .enumerate()
                    .map(|(index, contour)| {
                        (
                            glyph_paths::ordinary_contour_to_bezpath(contour),
                            live.get(&index).copied(),
                        )
                    })
                    .collect();
                let refs: Vec<(&BezPath, Option<&runebender::outline::effects::StrokeStyle>)> = raw
                    .iter()
                    .map(|(contour_path, style)| (contour_path, style.as_ref()))
                    .collect();
                runebender::outline::effects::expand_and_merge_strokes(&refs, false)
            }
        });
        path.extend(self.metaball_preview.clone());
        path
    }

    /// Whether any contour on the active layer currently carries a live stroke.
    pub(crate) fn has_live_strokes(&self) -> bool {
        self.current_layer()
            .is_some_and(|layer| !layer.contour_strokes().is_empty())
    }

    pub(crate) fn points(&self) -> Vec<PointView> {
        self.current_layer().map_or_else(Vec::new, |layer| {
            component_host::layer_points(layer, kurbo::Affine::IDENTITY)
        })
    }

    pub(crate) fn point_count(&self) -> usize {
        self.current_layer()
            .map(|layer| {
                layer
                    .contours()
                    .map(|contour| contour.points().count())
                    .sum()
            })
            .unwrap_or_default()
    }

    pub(crate) fn outline_is_empty(&self) -> bool {
        self.current_layer().is_none_or(|layer| {
            layer.contours().next().is_none() && layer.components().next().is_none()
        })
    }

    // ---- edits ----

    /// Rebase the session on the canonical layer while retaining stable selections.
    pub(crate) fn reload_from_project(
        &mut self,
        project: &runebender::font::project::Project,
        address: &runebender::font::variable::GlyphLayerAddress,
    ) -> bool {
        let preserved_off_master = self
            .off_master_baseline
            .as_ref()
            .map(|baseline| baseline.location.clone());
        if project
            .document_layer(&address.glyph, &address.layer)
            .is_none()
        {
            return false;
        }
        let Ok(component_cache) = resolved_document_components(project, address) else {
            return false;
        };
        let canonical_base = project.begin_document_layer_transaction(address).ok();
        self.default_stroke = project
            .document_default_stroke()
            .map(|spec| spec.to_stroke_style());
        self.alignment_bases = Arc::new(alignment_bases(project, address));
        self.reload_parts(component_cache, canonical_base);
        self.refresh_placement(project, &address.layer);
        if let Some(location) = preserved_off_master
            && runebender::font::var_model::locations_match(&location, project.preview_location())
        {
            let _ = self.apply_interpolated_state_for_off_master(project, &location);
        }
        true
    }

    pub(crate) fn clear_off_master_baseline(&mut self) {
        self.off_master_baseline = None;
    }

    pub(crate) fn is_off_master_seeded(&self) -> bool {
        self.off_master_baseline.is_some()
    }

    /// Seed `canonical_base` with the interpolated outline, anchors, component transforms, and
    /// width at `location`, capturing the pre-edit baseline for proportional distribution or
    /// auto-brace conversion.
    pub(crate) fn apply_interpolated_state_for_off_master(
        &mut self,
        project: &runebender::font::project::Project,
        location: &runebender::font::var_model::Location,
    ) -> bool {
        let Some(base_tx) = self.canonical_base.as_ref() else {
            return false;
        };
        let base_view = base_tx.draft().view();
        let Ok(sources) = project.glyph_sources(&self.glyph_name) else {
            return false;
        };
        if sources.len() < 2 {
            return false;
        }
        let mut layers = Vec::with_capacity(sources.len());
        let mut locations = Vec::with_capacity(sources.len());
        for source in &sources {
            let Some(layer) = project.document_layer(&self.glyph_name, &source.layer) else {
                return false;
            };
            if runebender::font::layer_compatibility(base_view, layer).is_err() {
                return false;
            }
            layers.push(layer);
            locations.push(source.location.clone());
        }
        let Ok(model) = runebender::font::var_model::VariationModel::new(&locations) else {
            return false;
        };
        let Ok(weights) = model.weights(location) else {
            return false;
        };
        let Ok(contours) = project.interpolated_contours_at(&self.glyph_name, location) else {
            return false;
        };

        let base_contours: Vec<_> = base_view.contours().collect();
        if base_contours.len() != contours.len()
            || base_contours
                .iter()
                .zip(&contours)
                .any(|(contour, target)| contour.points().count() != target.len())
        {
            return false;
        }
        let mut point_updates = Vec::new();
        let mut baseline_points = Vec::with_capacity(contours.len());
        for (contour, target) in base_contours.into_iter().zip(&contours) {
            let mut row = Vec::with_capacity(target.len());
            for (point, target_pt) in contour.points().zip(target) {
                if !target_pt.position.x.is_finite() || !target_pt.position.y.is_finite() {
                    return false;
                }
                point_updates.push((point.id(), target_pt.position));
                row.push(target_pt.position);
            }
            baseline_points.push(row);
        }

        let mut anchor_updates = Vec::new();
        let mut baseline_anchors = Vec::new();
        for anchor in base_view.anchors() {
            let mut x = 0.0;
            let mut y = 0.0;
            for (layer, &weight) in layers.iter().zip(&weights) {
                let Some(src_anchor) = layer
                    .anchors()
                    .find(|candidate| candidate.name() == anchor.name())
                else {
                    return false;
                };
                x += weight * src_anchor.position().x;
                y += weight * src_anchor.position().y;
            }
            if !x.is_finite() || !y.is_finite() {
                return false;
            }
            let pos = Point::new(x, y);
            anchor_updates.push((anchor.id(), pos));
            baseline_anchors.push((anchor.name().to_owned(), pos));
        }

        let width: f64 = layers
            .iter()
            .zip(&weights)
            .map(|(layer, &weight)| weight * layer.width())
            .sum();
        if !width.is_finite() {
            return false;
        }
        let width = width.max(0.0);

        let mut component_updates = Vec::new();
        for (comp_index, component) in base_view.components().enumerate() {
            let mut coeffs = [0.0_f64; 6];
            for (layer, &weight) in layers.iter().zip(&weights) {
                let Some(src_comp) = layer.components().nth(comp_index) else {
                    return false;
                };
                let src_coeffs = src_comp.transform().as_coeffs();
                for (acc, val) in coeffs.iter_mut().zip(src_coeffs) {
                    *acc += weight * val;
                }
            }
            if coeffs.iter().any(|value| !value.is_finite()) {
                return false;
            }
            component_updates.push((component.id(), kurbo::Affine::new(coeffs)));
        }

        let Some(base_tx) = self.canonical_base.as_mut() else {
            return false;
        };
        let draft = base_tx.draft_mut();
        for (id, pos) in point_updates {
            if draft.set_point_position(id, pos).is_err() {
                return false;
            }
        }
        for (id, pos) in anchor_updates {
            if draft.set_anchor_position(id, pos).is_err() {
                return false;
            }
        }
        for (id, transform) in component_updates {
            if draft.set_component_transform(id, transform).is_err() {
                return false;
            }
        }
        if draft.set_width(width).is_err() {
            return false;
        }

        self.off_master_baseline = Some(OffMasterBaseline {
            location: location.clone(),
            points: baseline_points,
            anchors: baseline_anchors,
            width,
        });
        self.refresh_metaball_preview();
        true
    }

    fn reload_parts(
        &mut self,
        component_cache: Vec<runebender::outline::component_ops::ResolvedDocumentComponent>,
        canonical_base: Option<CanonicalLayerTransaction>,
    ) {
        let selected_ids = self.selection.clone();
        self.components = combined_component_path(&component_cache);
        self.component_cache = component_cache;
        self.selected_component = self.selected_component.filter(|selected| {
            self.component_cache
                .iter()
                .any(|component| component.id == *selected)
        });
        self.canonical_base = canonical_base;
        self.off_master_baseline = None;
        self.preserve_note = false;
        self.pending_canonical = None;
        self.pending_canonical_label = None;
        self.sync_rejected = false;
        self.active_point_drag = None;
        self.active_handle_pair_drag = None;
        self.active_component_drag = None;
        self.active_metric_drag = None;
        self.active_metaball_drag = None;
        self.active_contour = self.active_contour.filter(|active| {
            self.current_layer()
                .is_some_and(|layer| layer.contours().any(|contour| contour.id() == *active))
        });
        self.active_hyper_contour = self.active_hyper_contour.filter(|active| {
            self.current_layer()
                .is_some_and(|layer| layer.contours().any(|contour| contour.id() == *active))
        });
        self.selection = selected_ids;
        self.refresh_metaball_preview();
        self.in_drag = false;
        let anchors: HashSet<_> = self
            .current_layer()
            .into_iter()
            .flat_map(|layer| layer.anchors().map(|anchor| anchor.id()))
            .collect();
        self.selected_anchors
            .retain(|selected| anchors.contains(selected));
        self.prune_selection();
    }

    fn prune_selection(&mut self) {
        let available: HashSet<_> = self
            .current_layer()
            .into_iter()
            .flat_map(|layer| {
                layer
                    .contours()
                    .flat_map(|contour| contour.points().map(|point| point.id()))
            })
            .collect();
        self.selection.retain(|id| available.contains(id));
    }

    pub(crate) fn begin_point_drag(&mut self) {
        let Some(mut transaction) = self.canonical_base.clone() else {
            return;
        };
        transaction.draft_mut().set_grid_spacing(self.grid_spacing);
        let selected: Vec<_> = self.selection.iter().copied().collect();
        let Ok(origins) = transaction
            .draft()
            .view()
            .point_drag_origins(&selected, false)
        else {
            return;
        };
        let anchor_origins = transaction
            .draft()
            .view()
            .anchors()
            .filter(|anchor| self.selected_anchors.contains(&anchor.id()))
            .map(|anchor| (anchor.id(), anchor.position()))
            .collect();
        self.active_point_drag = Some(CanonicalPointDrag {
            transaction,
            origins,
            anchor_origins,
            component_cache: self.component_cache.clone(),
            parts: self.parts.clone(),
            changed: false,
            independent: false,
        });
        self.in_drag = true;
    }

    /// Move the selection to `total` design units from where the drag began.
    ///
    /// With `independent`, on-curve points leave their handles in place, as
    /// Option does in Glyphs. A change of mode mid-drag restarts from the
    /// drag's first state, so the handles return to where they began.
    pub(crate) fn drag_points_to(&mut self, total: (f64, f64), independent: bool) -> bool {
        let Some(drag) = &mut self.active_point_drag else {
            return false;
        };
        if drag.independent != independent {
            // Only a change of mode restarts from the base; cloning it on every move would
            // copy the whole layer twice per pointer event.
            let Some(base) = self.canonical_base.clone() else {
                return false;
            };
            drag.transaction = base;
            drag.independent = independent;
        }
        let selected: Vec<_> = self.selection.iter().copied().collect();
        let Ok(mut changed) = drag.transaction.draft_mut().translate_points(
            &selected,
            &drag.origins,
            kurbo::Vec2::new(total.0, total.1),
            independent,
        ) else {
            return false;
        };
        for (id, origin) in &drag.anchor_origins {
            let to = Point::new((origin.x + total.0).round(), (origin.y + total.1).round());
            let Ok(moved) = drag.transaction.draft_mut().set_anchor_position(*id, to) else {
                return false;
            };
            changed |= moved;
        }
        drag.changed |= changed;
        if changed && !drag.anchor_origins.is_empty() {
            self.follow_moved_anchors();
        }
        changed
    }

    /// Move the anchor-locked components after the anchors moved in a point drag: this glyph's
    /// own components, and the other parts of the composite it is open in.
    fn follow_moved_anchors(&mut self) {
        let Some(drag) = &mut self.active_point_drag else {
            return;
        };
        let bases = self.alignment_bases.clone();
        let realigned = runebender::font::composites::realign_document_layer_with(
            drag.transaction.draft_mut(),
            |base| bases.get(base).cloned().unwrap_or_default(),
            true,
        );
        if realigned.is_ok() && !drag.component_cache.is_empty() {
            let before: HashMap<ComponentId, kurbo::Vec2> = self
                .canonical_base
                .as_ref()
                .map(|base| component_offsets(base.draft().view()))
                .unwrap_or_default();
            let now = component_offsets(drag.transaction.draft().view());
            self.component_cache = drag
                .component_cache
                .iter()
                .cloned()
                .map(|mut component| {
                    let delta = now.get(&component.id).copied().unwrap_or_default()
                        - before.get(&component.id).copied().unwrap_or_default();
                    if delta != kurbo::Vec2::ZERO {
                        component.path = kurbo::Affine::translate(delta) * component.path;
                    }
                    component
                })
                .collect();
            self.components = combined_component_path(&self.component_cache);
        }
        if let Some(alignment) = &self.host_alignment {
            let own: Vec<_> = drag
                .transaction
                .draft()
                .view()
                .anchors()
                .map(|anchor| (anchor.name().to_owned(), anchor.position()))
                .collect();
            self.parts = Arc::new(alignment.follow(&own, &drag.parts));
        }
    }

    pub(crate) fn constrain_point_drag(&mut self) {
        if self.selection.len() != 1 {
            return;
        }
        let id = *self.selection.iter().next().unwrap();
        if let Some(drag) = &mut self.active_point_drag
            && drag.changed
            && !drag.independent
            && let Some((_, origin)) = drag.origins.iter().find(|(point, _)| *point == id)
            && drag
                .transaction
                .draft()
                .view()
                .contours()
                .flat_map(|c| c.points())
                .any(|p| p.id() == id && p.position() != *origin)
        {
            let _ = drag.transaction.draft_mut().maintain_g2_at(id);
        }
    }

    /// Match the newly completed join when the pen has drawn its outgoing cubic.
    pub(crate) fn constrain_pen_join(&mut self, contour: ContourId, closed: bool) {
        let Some(tx) = &mut self.pending_canonical else {
            return;
        };
        let Some(c) = tx.draft().view().contours().find(|c| c.id() == contour) else {
            return;
        };
        let nodes: Vec<_> = c
            .points()
            .filter(|p| p.point_type() != LayerPointType::OffCurve)
            .map(|p| p.id())
            .collect();
        if closed {
            for id in [nodes.last(), nodes.first()].into_iter().flatten() {
                let _ = tx.draft_mut().maintain_g2_at(*id);
            }
        } else if nodes.len() >= 3 {
            let _ = tx.draft_mut().maintain_g2_at(nodes[nodes.len() - 2]);
        }
    }

    pub(crate) fn end_point_drag(&mut self) {
        if let Some(drag) = self.active_point_drag.take()
            && drag.changed
        {
            self.pending_canonical = Some(drag.transaction);
            // An anchor drag realigns this glyph's components again when it commits.
            self.pending_canonical_label = Some(if drag.anchor_origins.is_empty() {
                "point drag"
            } else {
                "anchor drag"
            });
        }
        self.in_drag = false;
    }

    pub(crate) fn cancel_point_drag(&mut self) {
        if let Some(drag) = self.active_point_drag.take() {
            self.component_cache = drag.component_cache;
            self.components = combined_component_path(&self.component_cache);
            self.parts = drag.parts;
        }
        self.in_drag = false;
    }

    /// Original design position of the dragged point or anchor closest to `near`.
    pub(crate) fn point_drag_anchor(&self, near: Point) -> Option<Point> {
        let drag = self.active_point_drag.as_ref()?;
        drag.origins
            .iter()
            .filter(|(id, _)| self.selection.contains(id))
            .map(|(_, position)| *position)
            .chain(drag.anchor_origins.iter().map(|(_, position)| *position))
            .min_by(|a, b| a.distance(near).total_cmp(&b.distance(near)))
    }

    /// Explicit cubic segments whose endpoints or off-curve handles touch the selection.
    pub(crate) fn selected_cubic_segments(&self) -> Vec<CubicSegmentInfo> {
        if self.selection.is_empty() {
            return Vec::new();
        }
        let Some(layer) = self.current_layer() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for contour in layer.contours() {
            if contour.is_hyper() {
                continue;
            }
            if !contour
                .points()
                .any(|point| self.selection.contains(&point.id()))
            {
                continue;
            }
            let points: Vec<_> = contour.points().collect();
            let n = points.len();
            if n < 4 {
                continue;
            }
            let closed = contour.is_closed();
            let last_start = if closed { n } else { n - 3 };
            for i in 0..last_start {
                let p0 = points[i];
                if p0.point_type() == LayerPointType::OffCurve {
                    continue;
                }
                let c1 = points[(i + 1) % n];
                let c2 = points[(i + 2) % n];
                let p3 = points[(i + 3) % n];
                if c1.point_type() == LayerPointType::OffCurve
                    && c2.point_type() == LayerPointType::OffCurve
                    && p3.point_type() == LayerPointType::Curve
                    && [p0.id(), c1.id(), c2.id(), p3.id()]
                        .iter()
                        .any(|id| self.selection.contains(id))
                {
                    out.push(CubicSegmentInfo {
                        p0: p0.position(),
                        c1_id: c1.id(),
                        c1: c1.position(),
                        c2_id: c2.id(),
                        c2: c2.position(),
                        p3: p3.position(),
                    });
                }
            }
        }
        out
    }

    /// Begin a gesture that moves a cubic segment's two off-curve handles through one transaction.
    pub(crate) fn begin_handle_pair_drag(&mut self) {
        let Some(mut transaction) = self.canonical_base.clone() else {
            return;
        };
        transaction.draft_mut().set_grid_spacing(self.grid_spacing);
        self.active_handle_pair_drag = Some(CanonicalGesture {
            transaction,
            changed: false,
        });
        self.in_drag = true;
    }

    /// Preview moving a cubic segment's off-curve handles `c1` and `c2` to `new_c1` and `new_c2`.
    pub(crate) fn move_handle_pair_drag(
        &mut self,
        c1: PointId,
        c2: PointId,
        new_c1: Point,
        new_c2: Point,
    ) -> bool {
        if !new_c1.x.is_finite()
            || !new_c1.y.is_finite()
            || !new_c2.x.is_finite()
            || !new_c2.y.is_finite()
        {
            return false;
        }
        let spacing = self.grid_spacing;
        let snap = |p: Point| {
            Point::new(
                runebender::outline::point_ops::snap_to_spacing(p.x, spacing),
                runebender::outline::point_ops::snap_to_spacing(p.y, spacing),
            )
        };
        let target_c1 = snap(new_c1);
        let target_c2 = snap(new_c2);
        let Some(drag) = &mut self.active_handle_pair_drag else {
            return false;
        };
        let Ok(moved_c1) = drag
            .transaction
            .draft_mut()
            .set_point_position(c1, target_c1)
        else {
            return false;
        };
        let Ok(moved_c2) = drag
            .transaction
            .draft_mut()
            .set_point_position(c2, target_c2)
        else {
            return false;
        };
        let moved = moved_c1 || moved_c2;
        drag.changed |= moved;
        moved
    }

    /// Finish a handle-pair gesture, staging its canonical transaction if either handle moved.
    pub(crate) fn end_handle_pair_drag(&mut self, label: &'static str) -> bool {
        self.in_drag = false;
        if let Some(drag) = self.active_handle_pair_drag.take()
            && drag.changed
        {
            self.pending_canonical = Some(drag.transaction);
            self.pending_canonical_label = Some(label);
            return true;
        }
        false
    }

    /// Discard an active handle-pair gesture without staging a canonical edit.
    pub(crate) fn cancel_handle_pair_drag(&mut self) {
        self.active_handle_pair_drag = None;
        self.in_drag = false;
    }

    /// Balance one cubic segment's two off-curve handles using Tunni balancing.
    pub(crate) fn balance_cubic_segment(
        &mut self,
        p0: Point,
        c1_id: PointId,
        c1: Point,
        c2_id: PointId,
        c2: Point,
        p3: Point,
    ) -> bool {
        let Some((new_c1, new_c2)) = runebender::outline::curve_ops::balance(p0, c1, c2, p3) else {
            return false;
        };
        let spacing = self.grid_spacing;
        let snap = |p: Point| {
            Point::new(
                runebender::outline::point_ops::snap_to_spacing(p.x, spacing),
                runebender::outline::point_ops::snap_to_spacing(p.y, spacing),
            )
        };
        let target_c1 = snap(new_c1);
        let target_c2 = snap(new_c2);
        self.stage_canonical_edit("balance handles", |draft| {
            let moved_c1 = draft.set_point_position(c1_id, target_c1)?;
            let moved_c2 = draft.set_point_position(c2_id, target_c2)?;
            Ok(moved_c1 || moved_c2)
        })
    }

    /// The one selected anchor, when exactly one is selected.
    pub(crate) fn selected_anchor(&self) -> Option<AnchorId> {
        let mut anchors = self.selected_anchors.iter();
        match (anchors.next(), anchors.next()) {
            (Some(only), None) => Some(*only),
            _ => None,
        }
    }

    /// Clear the point and anchor selection together.
    pub(crate) fn clear_selection(&mut self) {
        self.selection.clear();
        self.selected_anchors.clear();
    }

    /// Whether any point or anchor is selected.
    pub(crate) fn has_selection(&self) -> bool {
        !self.selection.is_empty() || !self.selected_anchors.is_empty()
    }

    /// Switch one on-curve point between corner and smooth. An off-curve point is unchanged.
    pub(crate) fn toggle_smooth(&mut self, id: PointId) -> bool {
        self.stage_canonical_edit("toggle smooth", move |draft| {
            draft.toggle_smooth_points(&[id])
        })
    }

    pub(crate) fn nudge(&mut self, dx: f64, dy: f64) -> bool {
        self.nudge_with(dx, dy, false)
    }

    /// Interpolated nudge (Ctrl+Option+Arrow): move selected on-curve points while scaling
    /// adjacent cubic handles proportionally inside each span whose opposite anchor stays fixed.
    pub(crate) fn nudge_interpolated(&mut self, dx: f64, dy: f64) -> bool {
        if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
            return false;
        }
        if self.selected_component.is_some() || !self.selected_anchors.is_empty() {
            return self.nudge_with(dx, dy, false);
        }
        let selection = self.selected_point_ids();
        if selection.is_empty() {
            return false;
        }
        self.stage_canonical_edit("interpolated nudge", |draft| {
            draft.interpolated_nudge_points(&selection, kurbo::Vec2::new(dx, dy))
        })
    }

    /// Nudge the selection. With `independent`, on-curve points leave their
    /// handles in place, as an Option nudge does in Glyphs.
    pub(crate) fn nudge_with(&mut self, dx: f64, dy: f64, independent: bool) -> bool {
        if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
            return false;
        }
        if let Some(component) = self.selected_component {
            if self.selected_component_aligned() == Some(true) {
                return false;
            }
            return self.stage_canonical_edit("nudge component", |draft| {
                let transform = draft
                    .view()
                    .components()
                    .find(|candidate| candidate.id() == component)
                    .map(|candidate| candidate.transform())
                    .ok_or(runebender::font::DocumentEditError::MissingComponent(
                        component,
                    ))?;
                draft.set_component_transform(
                    component,
                    kurbo::Affine::translate((dx, dy)) * transform,
                )
            });
        }
        if !self.has_selection() {
            return false;
        }
        let selection = self.selected_point_ids();
        let anchors = self.selected_anchors.clone();
        let bases = self.alignment_bases.clone();
        let label = if anchors.is_empty() {
            "nudge points"
        } else {
            "nudge anchors"
        };
        self.stage_canonical_edit(label, |draft| {
            let mut changed = !selection.is_empty()
                && draft.translate_points(
                    &selection,
                    &[],
                    kurbo::Vec2::new(dx, dy),
                    independent,
                )?;
            let moved: Vec<_> = draft
                .view()
                .anchors()
                .filter(|anchor| anchors.contains(&anchor.id()))
                .map(|anchor| (anchor.id(), anchor.position() + kurbo::Vec2::new(dx, dy)))
                .collect();
            for (id, to) in moved {
                changed |= draft.set_anchor_position(id, to)?;
            }
            if !anchors.is_empty() {
                runebender::font::composites::realign_document_layer_with(
                    draft,
                    |base| bases.get(base).cloned().unwrap_or_default(),
                    true,
                )?;
            }
            Ok(changed)
        })
    }

    pub(crate) fn delete_selected(&mut self) -> bool {
        if let Some(component) = self.selected_component {
            let changed = self.stage_canonical_edit("delete component", |draft| {
                draft.remove_component(component)
            });
            if changed {
                self.selected_component = None;
            }
            return changed;
        }
        if !self.has_selection() {
            return false;
        }
        let selection = self.selected_point_ids();
        let anchors: Vec<_> = self.selected_anchors.iter().copied().collect();
        let label = if anchors.is_empty() {
            "delete points"
        } else {
            "delete anchor"
        };
        let changed = self.stage_canonical_edit(label, |draft| {
            let mut changed = !selection.is_empty() && draft.delete_points(&selection)?;
            for id in &anchors {
                changed |= draft.remove_anchor(*id)?;
            }
            Ok(changed)
        });
        if changed {
            self.clear_selection();
        }
        changed
    }

    /// The segment under `at` within `radius` design units, as a place to
    /// insert a point: the segment's endpoints, the parameter, the position
    /// of the new point on the grid, and whether it splits a curve.
    pub(crate) fn segment_insert_at(&self, at: Point, radius: f64) -> Option<SegmentInsert> {
        use kurbo::ParamCurve as _;
        use runebender::outline::point_ops::snap_to_spacing;
        let (hit, t) = runebender::outline::segment_ops::nearest_ordinary_layer_segment_with_t(
            self.current_layer()?,
            at,
            radius,
        )?;
        if !(0.001..=0.999).contains(&t) {
            return None;
        }
        let target = match (hit.start, hit.end, hit.controls.as_slice()) {
            (DocumentSegmentEndpoint::Point(start), DocumentSegmentEndpoint::Point(end), _) => {
                SegmentTarget::Direct(start, end)
            }
            (start, end, &[control]) => SegmentTarget::ImpliedQuadratic(start, control, end),
            _ => return None,
        };
        let position = hit.seg.eval(t);
        Some(SegmentInsert {
            target,
            t,
            point: Point::new(
                snap_to_spacing(position.x, self.grid_spacing),
                snap_to_spacing(position.y, self.grid_spacing),
            ),
            curve: !matches!(hit.seg, kurbo::PathSeg::Line(_)),
        })
    }

    /// Split the segment under `at` with a new on-curve point and select it.
    ///
    /// A line gets a corner point. A curve gets a smooth point with a handle on
    /// each side, and keeps its shape. Returns false when no segment lies
    /// within `radius` design units.
    pub(crate) fn insert_point_at(&mut self, at: Point, radius: f64) -> bool {
        let Some(SegmentInsert { target, t, .. }) = self.segment_insert_at(at, radius) else {
            return false;
        };
        let mut inserted = None;
        let changed = self.stage_canonical_edit("insert point", |draft| {
            inserted = Some(match target {
                SegmentTarget::Direct(start, end) => {
                    draft.insert_point_on_segment(start, end, t)?
                }
                SegmentTarget::ImpliedQuadratic(start, control, end) => {
                    draft
                        .insert_point_on_quadratic_segment(start, control, end, t)?
                        .point
                }
            });
            Ok(true)
        });
        if let (true, Some(id)) = (changed, inserted) {
            self.selection = HashSet::from([id]);
        }
        changed
    }

    /// Move the selection to the neighboring point along each contour, as Tab and Shift-Tab do
    /// in Glyphs.
    ///
    /// `forward` follows the contour's direction from its start point. Every selected point
    /// passes its selection on, handles included. Closed contours wrap around and open ones
    /// stop at their ends. With nothing selected, the first contour's start point is chosen
    /// going forward and its last point going back. Returns whether the selection changed.
    pub(crate) fn select_adjacent_point(&mut self, forward: bool) -> bool {
        let Some(layer) = self.current_layer() else {
            return false;
        };
        let mut next = HashSet::new();
        for contour in layer.contours() {
            let ids: Vec<PointId> = contour.points().map(|point| point.id()).collect();
            let (len, closed) = (ids.len(), contour.is_closed());
            if self.selection.is_empty() {
                let pick = if forward { ids.first() } else { ids.last() };
                next.extend(pick.copied());
                break;
            }
            for (index, id) in ids.iter().enumerate() {
                if !self.selection.contains(id) {
                    continue;
                }
                let neighbor = if forward {
                    (index + 1 < len)
                        .then_some(index + 1)
                        .or(closed.then_some(0))
                } else {
                    index.checked_sub(1).or(closed.then(|| len - 1))
                };
                next.insert(neighbor.map_or(*id, |neighbor| ids[neighbor]));
            }
        }
        if next.is_empty() || next == self.selection {
            return false;
        }
        self.selection = next;
        self.selected_anchors.clear();
        true
    }

    /// Give the segment under `at` two cubic handles and select them, as Option-click
    /// does in Glyphs. Returns false unless a straight or single-control segment lies
    /// within `radius` design units.
    pub(crate) fn add_segment_handles_at(&mut self, at: Point, radius: f64) -> bool {
        let Some(SegmentInsert {
            target: SegmentTarget::Direct(start, end),
            ..
        }) = self.segment_insert_at(at, radius)
        else {
            return false;
        };
        let mut handles = None;
        let changed = self.stage_canonical_edit("add handles", |draft| {
            handles = Some(draft.add_segment_handles(start, end)?);
            Ok(true)
        });
        if let (true, Some(ids)) = (changed, handles) {
            self.selection = HashSet::from(ids);
        }
        changed
    }

    /// Place a single quadratic handle halfway along a straight segment and select it.
    pub(crate) fn add_quadratic_handle_at(&mut self, at: Point, radius: f64) -> bool {
        let Some(SegmentInsert {
            target: SegmentTarget::Direct(start, end),
            curve: false,
            ..
        }) = self.segment_insert_at(at, radius)
        else {
            return false;
        };
        let mut handle = None;
        let changed = self.stage_canonical_edit("add quadratic handle", |draft| {
            handle = Some(draft.convert_line_to_quadratic(start, end)?);
            Ok(true)
        });
        if let (true, Some(id)) = (changed, handle) {
            self.selection = HashSet::from([id]);
        }
        changed
    }

    /// The first point of the pen buffer, in design space.
    pub(crate) fn pen_first_point(&self) -> Option<Point> {
        self.pen.first().map(|p| p.point)
    }

    pub(crate) fn pen_is_active(&self) -> bool {
        !self.pen.is_empty()
    }

    pub(crate) fn pen_checkpoint(&self) -> (usize, Option<ContourId>) {
        (self.pen.len(), self.active_contour)
    }

    pub(crate) fn cancel_pen_gesture(
        &mut self,
        point_count: usize,
        active_contour: Option<ContourId>,
    ) {
        self.pen.truncate(point_count);
        self.active_contour = active_contour;
        self.pending_canonical = None;
        self.pending_canonical_label = None;
    }

    fn pen_endpoint(points: &[PenPt]) -> Option<Point> {
        points
            .iter()
            .rev()
            .find(|point| !point.off)
            .map(|point| point.point)
    }

    fn pen_outgoing(points: &[PenPt]) -> Option<Point> {
        points
            .last()
            .filter(|point| point.off)
            .map(|point| point.point)
    }

    fn stage_pen_corner(&mut self, endpoint: Point) -> bool {
        let Some(mut transaction) = self.canonical_base.clone() else {
            return false;
        };
        if let Some(contour) = self.active_contour {
            if Self::pen_endpoint(&self.pen).is_none() {
                return false;
            }
            let controls = Self::pen_outgoing(&self.pen).map(|outgoing| [outgoing, endpoint]);
            if transaction
                .draft_mut()
                .append_contour_segment(contour, controls, endpoint, false)
                .is_err()
            {
                return false;
            }
        } else {
            let Ok((contour, _)) = transaction.draft_mut().start_contour(endpoint) else {
                return false;
            };
            self.active_contour = Some(contour);
        }
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some("pen contour");
        true
    }

    fn stage_pen_smooth(&mut self, prior: &[PenPt], origin: Point, outgoing: Point) -> bool {
        let Some(mut transaction) = self.canonical_base.clone() else {
            return false;
        };
        if prior.is_empty() {
            let Ok((contour, _)) = transaction.draft_mut().start_contour(origin) else {
                return false;
            };
            self.active_contour = Some(contour);
        } else {
            let Some(contour) = self.active_contour else {
                return false;
            };
            let Some(previous) = Self::pen_endpoint(prior) else {
                return false;
            };
            let incoming = Point::new(2.0 * origin.x - outgoing.x, 2.0 * origin.y - outgoing.y);
            let controls = [Self::pen_outgoing(prior).unwrap_or(previous), incoming];
            if transaction
                .draft_mut()
                .append_contour_segment(contour, Some(controls), origin, true)
                .is_err()
            {
                return false;
            }
        }
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some("pen contour");
        true
    }

    /// Place a corner on-curve point (a plain click).
    pub(crate) fn pen_corner(&mut self, x: f64, y: f64) {
        let point = Point::new(x, y);
        if !self.stage_pen_corner(point) {
            return;
        }
        self.pen.push(PenPt { point, off: false });
    }

    /// A quadratic drag can continue a corner or quadratic endpoint that has no outgoing cubic handle.
    pub(crate) fn pen_can_append_quadratic(&self) -> bool {
        self.active_contour.is_some() && Self::pen_outgoing(&self.pen).is_none()
    }

    /// Preview a single-control segment from the last committed endpoint.
    pub(crate) fn pen_quadratic_drag(
        &mut self,
        endpoint: Point,
        control: Point,
        checkpoint: usize,
    ) {
        // The first point starts the contour. Its first control belongs to the next segment.
        if checkpoint == 0 {
            if self.pen.is_empty() {
                self.pen_corner(endpoint.x, endpoint.y);
            }
            return;
        }
        let Some(contour) = self.active_contour else {
            return;
        };
        if self.stage_canonical_edit("pen contour", |draft| {
            draft.append_quadratic_segment(contour, control, endpoint)?;
            Ok(true)
        }) {
            self.pen.truncate(checkpoint);
            self.pen.push(PenPt {
                point: endpoint,
                off: false,
            });
        }
    }

    /// Begin a smooth point with symmetric handles at `origin`; the outgoing
    /// handle starts at `to`.
    pub(crate) fn pen_smooth_begin(&mut self, origin: Point, to: Point) {
        let prior = self.pen.clone();
        if !self.stage_pen_smooth(&prior, origin, to) {
            return;
        }
        self.pen.push(PenPt {
            point: Point::new(2.0 * origin.x - to.x, 2.0 * origin.y - to.y),
            off: true,
        });
        self.pen.push(PenPt {
            point: origin,
            off: false,
        });
        self.pen.push(PenPt {
            point: to,
            off: true,
        });
    }

    /// Update the handles of the smooth point currently being dragged.
    pub(crate) fn pen_smooth_drag(&mut self, origin: Point, to: Point) {
        let n = self.pen.len();
        if n < 3 {
            return;
        }
        let prior = self.pen[..n - 3].to_vec();
        self.pen[n - 1].point = to;
        self.pen[n - 3].point = Point::new(2.0 * origin.x - to.x, 2.0 * origin.y - to.y);
        let _ = self.stage_pen_smooth(&prior, origin, to);
    }

    /// Close the active contour.
    pub(crate) fn pen_close(&mut self, maintain_g2: bool) {
        let Some(contour) = self.active_contour.take() else {
            self.pen.clear();
            return;
        };
        let on_curve_count = self.pen.iter().filter(|point| !point.off).count();
        if on_curve_count > 1 {
            let first_on = self.pen.iter().position(|point| !point.off).unwrap();
            let last_on = self.pen.iter().rposition(|point| !point.off).unwrap();
            let first = self.pen[first_on].point;
            let last = self.pen[last_on].point;
            let first_incoming = first_on
                .checked_sub(1)
                .and_then(|index| self.pen.get(index))
                .filter(|point| point.off)
                .map(|point| point.point);
            let last_outgoing = self
                .pen
                .get(last_on + 1)
                .filter(|point| point.off)
                .map(|point| point.point);
            let controls = (first_incoming.is_some() || last_outgoing.is_some()).then_some([
                last_outgoing.unwrap_or(last),
                first_incoming.unwrap_or(first),
            ]);
            if let Some(mut transaction) = self.canonical_base.clone()
                && transaction
                    .draft_mut()
                    .close_contour(contour, controls)
                    .is_ok()
            {
                if maintain_g2 && first_incoming.is_some() {
                    let first_id = transaction
                        .draft()
                        .view()
                        .contours()
                        .find(|c| c.id() == contour)
                        .and_then(|c| c.points().next())
                        .map(|p| p.id());
                    if let Some(id) = first_id {
                        let _ = transaction.draft_mut().set_point_smooth(id, true);
                    }
                }
                self.pending_canonical = Some(transaction);
                self.pending_canonical_label = Some("close pen contour");
                if maintain_g2 {
                    self.constrain_pen_join(contour, true);
                }
            }
        }
        self.pen.clear();
    }

    /// End the current pen path without closing (Escape / tool switch).
    pub(crate) fn pen_cancel(&mut self) {
        self.active_contour = None;
        self.pen.clear();
        self.active_hyper_contour = None;
    }

    // ---- hyperbezier pen: on-curve points only, curve solved by the spline ----

    /// Add a hyperbezier on-curve point (smooth), starting a contour if idle.
    pub(crate) fn hyper_add(&mut self, x: f64, y: f64, corner: bool) {
        let Some(mut transaction) = self.canonical_base.clone() else {
            return;
        };
        if let Some(contour) = self.active_hyper_contour {
            if transaction
                .draft_mut()
                .append_hyper_point(contour, Point::new(x, y), corner)
                .is_err()
            {
                return;
            }
            self.pending_canonical_label = Some("append hyperbezier");
        } else {
            let Ok((contour, _)) = transaction
                .draft_mut()
                .start_hyper_contour(Point::new(x, y))
            else {
                return;
            };
            self.active_hyper_contour = Some(contour);
            self.pending_canonical_label = Some("start hyperbezier");
        }
        self.pending_canonical = Some(transaction);
    }

    pub(crate) fn hyper_close(&mut self) {
        let Some(contour) = self.active_hyper_contour else {
            return;
        };
        let Some(mut transaction) = self.canonical_base.clone() else {
            return;
        };
        if transaction
            .draft_mut()
            .close_hyper_contour(contour)
            .is_err()
        {
            return;
        }
        self.active_hyper_contour = None;
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some("close hyperbezier");
    }

    pub(crate) fn first_contour_point(&self) -> Option<Point> {
        let active = self.active_hyper_contour?;
        self.current_layer()?
            .contours()
            .find(|contour| contour.id() == active)?
            .points()
            .next()
            .map(|point| point.position())
    }

    pub(crate) fn hyper_is_active(&self) -> bool {
        self.active_hyper_contour.is_some()
    }

    pub(crate) fn contour_drawing_is_active(&self) -> bool {
        self.active_contour.is_some() || self.active_hyper_contour.is_some()
    }

    /// Add a closed rectangle contour.
    pub(crate) fn add_rect(&mut self, x0: f64, y0: f64, x1: f64, y1: f64) {
        let (lx, rx) = (x0.min(x1), x0.max(x1));
        let (by, ty) = (y0.min(y1), y0.max(y1));
        if (rx - lx).abs() < 1.0 || (ty - by).abs() < 1.0 {
            return;
        }
        let rect = Rect::new(lx, by, rx, ty);
        let _ = self.stage_canonical_edit("add rectangle", |draft| {
            draft.add_shape_contour(rect, false).map(|_| true)
        });
    }

    /// Add contours a model drew, as one undoable edit.
    pub(crate) fn add_generated_contours(
        &mut self,
        contours: &[runebender::font::generated::GeneratedContour],
    ) -> bool {
        if contours.is_empty() {
            return false;
        }
        self.stage_canonical_edit("local AI shape", |draft| {
            draft.append_generated_contours(contours).map(|_| true)
        })
    }

    /// Add a closed ellipse contour (four cubic segments).
    pub(crate) fn add_ellipse(&mut self, x0: f64, y0: f64, x1: f64, y1: f64) {
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (rx, ry) = ((x1 - x0).abs() / 2.0, (y1 - y0).abs() / 2.0);
        if rx < 1.0 || ry < 1.0 {
            return;
        }
        let rect = Rect::new(cx - rx, cy - ry, cx + rx, cy + ry);
        let _ = self.stage_canonical_edit("add ellipse", |draft| {
            draft.add_shape_contour(rect, true).map(|_| true)
        });
    }

    /// Apply an affine to the selection (or the whole glyph if none),
    /// centered on the target bounding box.
    pub(crate) fn transform(&mut self, affine: kurbo::Affine) -> bool {
        let selection = self.selected_point_ids();
        let changed = self.stage_canonical_edit("transform points", |draft| {
            draft.transform_points(&selection, affine)
        });
        if changed {
            self.last_transform = Some(affine);
        }
        changed
    }

    pub(crate) fn flip_horizontal(&mut self) -> bool {
        self.transform(kurbo::Affine::new([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0]))
    }

    pub(crate) fn flip_vertical(&mut self) -> bool {
        self.transform(kurbo::Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]))
    }

    /// Rotate counterclockwise in the font's upward-Y coordinate system.
    pub(crate) fn rotate_90(&mut self) -> bool {
        self.transform(kurbo::Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]))
    }

    /// Rotate clockwise around the selected geometry's center.
    pub(crate) fn rotate_90_clockwise(&mut self) -> bool {
        self.transform(kurbo::Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, 0.0]))
    }

    /// Expand selected contours (or all contours) using full [`StrokeStyle`] parameters.
    pub(crate) fn expand_stroke_styled(
        &mut self,
        style: &runebender::outline::effects::StrokeStyle,
    ) -> bool {
        if !style.width.is_finite()
            || !style.height.is_finite()
            || style.width <= 0.0
            || style.height <= 0.0
            || self.selected_component.is_some()
        {
            return false;
        }
        let selection = self.selected_point_ids();
        let changed = self.stage_canonical_edit("expand stroke", |draft| {
            draft.expand_stroke_styled(&selection, style)
        });
        if changed {
            self.selection.clear();
        }
        changed
    }

    /// Expand selected contours (or all contours) under one undo record.
    #[cfg(test)]
    pub(crate) fn expand_stroke(&mut self, width: f64) -> bool {
        if !width.is_finite() || width <= 0.0 {
            return false;
        }
        self.expand_stroke_styled(&runebender::outline::effects::StrokeStyle::monoline(width))
    }

    /// Attach or update a non-destructive live stroke on selected contours (or all contours).
    pub(crate) fn set_live_stroke(
        &mut self,
        style: &runebender::outline::effects::StrokeStyle,
    ) -> bool {
        use runebender::font::model::contour_strokes::ContourStroke;

        if !style.width.is_finite()
            || !style.height.is_finite()
            || style.width <= 0.0
            || style.height <= 0.0
            || self.selected_component.is_some()
        {
            return false;
        }
        let selection = self.selected_point_ids();
        self.stage_canonical_edit("set live stroke", |draft| {
            let mut target_indices = Vec::new();
            for (idx, contour) in draft.view().contours().enumerate() {
                if selection.is_empty()
                    || contour
                        .points()
                        .any(|point| selection.contains(&point.id()))
                {
                    target_indices.push(idx);
                }
            }
            if target_indices.is_empty() {
                return Ok(false);
            }
            let mut items: Vec<ContourStroke> = draft
                .view()
                .contour_strokes()
                .into_iter()
                .filter(|item| !target_indices.contains(&item.contour_index))
                .collect();
            for idx in target_indices {
                items.push(ContourStroke::from_style(idx, style));
            }
            items.sort_by_key(|item| item.contour_index);
            Ok(draft.set_contour_strokes(&items))
        })
    }

    /// Clear live strokes from selected contours (or all contours when nothing is selected).
    pub(crate) fn clear_live_stroke(&mut self) -> bool {
        if self.selected_component.is_some() {
            return false;
        }
        let selection = self.selected_point_ids();
        self.stage_canonical_edit("clear live stroke", |draft| {
            let existing = draft.view().contour_strokes();
            if existing.is_empty() {
                return Ok(false);
            }
            let remaining: Vec<_> = if selection.is_empty() {
                Vec::new()
            } else {
                let target_indices: HashSet<usize> = draft
                    .view()
                    .contours()
                    .enumerate()
                    .filter(|(_, contour)| {
                        contour
                            .points()
                            .any(|point| selection.contains(&point.id()))
                    })
                    .map(|(idx, _)| idx)
                    .collect();
                existing
                    .into_iter()
                    .filter(|item| !target_indices.contains(&item.contour_index))
                    .collect()
            };
            Ok(draft.set_contour_strokes(&remaining))
        })
    }

    pub(crate) fn offset(&mut self, delta: f64) -> bool {
        let changed =
            self.stage_canonical_edit("offset contours", |draft| draft.offset_contours(delta));
        if changed {
            self.selection.clear();
        }
        changed
    }

    pub(crate) fn extrude(&mut self, offset: f64, angle: f64, keep_front: bool) -> bool {
        let changed = self.stage_canonical_edit("extrude contours", |draft| {
            draft.extrude_contours(offset, angle, keep_front)
        });
        if changed {
            self.selection.clear();
        }
        changed
    }

    pub(crate) fn roughen(
        &mut self,
        segment: f64,
        horizontal: f64,
        vertical: f64,
        seed: u64,
    ) -> bool {
        let selection = self.selected_point_ids();
        let changed = self.stage_canonical_edit("roughen contours", |draft| {
            draft.roughen_contours(&selection, segment, horizontal, vertical, seed)
        });
        if changed {
            self.selection.clear();
        }
        changed
    }

    pub(crate) fn reverse(&mut self) -> bool {
        let selection = self.selected_point_ids();
        self.stage_canonical_edit("reverse contours", |draft| {
            draft.reverse_contours(&selection)
        })
    }

    pub(crate) fn decompose(&mut self) -> bool {
        if self.component_cache.is_empty() {
            return false;
        }
        let Some(mut transaction) = self.canonical_base.clone() else {
            return false;
        };
        let resolved: Vec<_> = self
            .component_cache
            .iter()
            .flat_map(|component| component.contours.iter().cloned())
            .collect();
        if transaction.draft_mut().decompose_components(&resolved) != Ok(true) {
            return false;
        }
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some("decompose components");
        self.components = BezPath::new();
        self.component_cache.clear();
        self.selected_component = None;
        true
    }

    pub(crate) fn boolean(&mut self, op: BoolOp) -> bool {
        let op = match op {
            BoolOp::Union => linesweeper::BinaryOp::Union,
            BoolOp::Subtract => linesweeper::BinaryOp::Difference,
            BoolOp::Intersect => linesweeper::BinaryOp::Intersection,
            BoolOp::Exclude => linesweeper::BinaryOp::Xor,
        };
        let changed =
            self.stage_canonical_edit("boolean contours", |draft| draft.boolean_contours(op));
        if changed {
            self.selection.clear();
        }
        changed
    }

    pub(crate) fn remove_overlap(&mut self) -> bool {
        let changed = self.stage_canonical_edit("remove overlap", |draft| draft.remove_overlap());
        if changed {
            self.selection.clear();
        }
        changed
    }

    /// Points where a knife line from p0 to p1 crosses the outline.
    pub(crate) fn knife_hits(&self, p0: Point, p1: Point) -> Vec<Point> {
        self.current_layer().map_or_else(Vec::new, |layer| {
            runebender::outline::knife::knife_hit_points_in_layer(layer, p0, p1)
        })
    }

    /// Cut the outline along the line p0..p1.
    pub(crate) fn knife_cut(&mut self, p0: Point, p1: Point) -> bool {
        self.stage_canonical_edit("knife cut", |draft| draft.knife_cut(p0, p1))
    }

    /// The glyph's contours as core `Path`s (for measurement/analysis).
    pub(crate) fn paths(&self) -> Vec<runebender::outline::path::Path> {
        self.current_layer()
            .into_iter()
            .flat_map(|layer| {
                layer
                    .contours()
                    .map(runebender::outline::path::Path::from_document_contour)
            })
            .collect()
    }

    pub(crate) fn measurements(&self) -> Vec<runebender::analysis::measure::Measurement> {
        runebender::analysis::measure::glyph_measurements(&self.paths())
    }

    pub(crate) fn side_bearings(&self) -> Option<runebender::analysis::measure::SideBearings> {
        runebender::analysis::measure::side_bearings_with_components(
            &self.paths(),
            &self.components,
            self.advance(),
        )
    }

    /// Bounding box of the selected points in design space, if any.
    pub(crate) fn selection_bounds(&self) -> Option<Rect> {
        if self.selection.is_empty() {
            return None;
        }
        let mut min = (f64::INFINITY, f64::INFINITY);
        let mut max = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for point in self
            .points()
            .into_iter()
            .filter(|point| self.selection.contains(&point.id))
        {
            min = (min.0.min(point.point.x), min.1.min(point.point.y));
            max = (max.0.max(point.point.x), max.1.max(point.point.y));
        }
        if min.0.is_finite() {
            Some(Rect::new(min.0, min.1, max.0, max.1))
        } else {
            None
        }
    }

    fn first_selected_point(&self) -> Option<PointId> {
        self.current_layer()?.contours().find_map(|contour| {
            contour
                .points()
                .find(|point| self.selection.contains(&point.id()))
                .map(|point| point.id())
        })
    }

    fn selected_point_ids(&self) -> Vec<PointId> {
        let Some(layer) = self.current_layer() else {
            return Vec::new();
        };
        self.canonical_selection(layer)
    }

    /// Make the first selected on-curve point the start of its contour.
    pub(crate) fn set_start(&mut self) -> bool {
        let Some(point) = self.first_selected_point() else {
            return false;
        };
        let changed =
            self.stage_canonical_edit("set contour start", |draft| draft.set_contour_start(point));
        if changed {
            self.selection.clear();
        }
        changed
    }

    /// Round the selected corner points (fillet).
    pub(crate) fn round_corners(&mut self) -> bool {
        let selection = self.selected_point_ids();
        let Some(mut transaction) = self.canonical_base.clone() else {
            return false;
        };
        let Ok(Some(next)) = transaction.draft_mut().round_selected_corners(&selection) else {
            return false;
        };
        self.selection = next.into_iter().collect();
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some("round corners");
        true
    }

    pub(crate) fn harmonize(&mut self) -> bool {
        let selection = self.selected_point_ids();
        self.stage_canonical_edit("harmonize handles", |draft| {
            draft.harmonize_handles(&selection)
        })
    }

    pub(crate) fn balance(&mut self) -> bool {
        let selection = self.selected_point_ids();
        self.stage_canonical_edit("balance handles", |draft| draft.balance_handles(&selection))
    }

    pub(crate) fn optimize(&mut self) -> bool {
        let selection = self.selected_point_ids();
        self.stage_canonical_edit("optimize handles", |draft| {
            draft.optimize_handles(&selection, 0.12)
        })
    }

    pub(crate) fn duplicate(&mut self) -> bool {
        if let Some(component) = self.selected_component {
            let Some(mut transaction) = self.canonical_base.clone() else {
                return false;
            };
            let Some((reference, transform)) = transaction
                .draft()
                .view()
                .components()
                .find(|candidate| candidate.id() == component)
                .map(|candidate| (candidate.reference().to_owned(), candidate.transform()))
            else {
                return false;
            };
            let transform = kurbo::Affine::translate((20.0, 20.0)) * transform;
            let Ok(next) = transaction.draft_mut().add_component(reference, transform) else {
                return false;
            };
            self.selected_component = Some(next);
            self.pending_canonical = Some(transaction);
            self.pending_canonical_label = Some("duplicate component");
            return true;
        }
        let selection = self.selected_point_ids();
        let Some(mut transaction) = self.canonical_base.clone() else {
            return false;
        };
        let Ok(next) = transaction
            .draft_mut()
            .duplicate_contours(&selection, kurbo::Vec2::new(20.0, 20.0))
        else {
            return false;
        };
        if next.points.is_empty() {
            return false;
        }
        self.selection = next.points.into_iter().collect();
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some("duplicate contours");
        true
    }

    pub(crate) fn duplicate_repeat(&mut self) -> bool {
        let transform = self.last_transform;
        if !self.duplicate() {
            return false;
        }
        if let Some(transform) = transform
            && self.selected_component.is_none()
            && let Some(transaction) = &mut self.pending_canonical
        {
            let selection: Vec<_> = self.selection.iter().copied().collect();
            let _ = transaction
                .draft_mut()
                .transform_points(&selection, transform);
        }
        true
    }

    pub(crate) fn tidy_paths(&mut self) -> bool {
        self.stage_canonical_edit("tidy paths", |draft| Ok(draft.tidy_contours() > 0))
    }

    pub(crate) fn add_extremes(&mut self) -> bool {
        let selection = self.selected_point_ids();
        self.stage_canonical_edit("add extremes", |draft| draft.add_extreme_points(&selection))
    }

    /// Move the selected points, or every point when none is selected, onto the dot grid.
    pub(crate) fn snap_to_dot_grid(&mut self) -> bool {
        let selection = self.selected_point_ids();
        self.stage_canonical_edit("snap to grid", |draft| {
            draft.snap_points_to_grid(&selection, runebender::outline::point_ops::DOT_GRID_SPACING)
        })
    }

    pub(crate) fn round_coordinates(&mut self) -> bool {
        self.stage_canonical_edit("round coordinates", |draft| {
            Ok(draft.round_coordinates() > 0)
        })
    }

    pub(crate) fn correct_path_direction(&mut self) -> bool {
        self.stage_canonical_edit("correct path direction", |draft| {
            draft.correct_path_directions().map(|count| count > 0)
        })
    }

    pub(crate) fn hyper_to_cubic(&mut self) -> bool {
        let selection = self.selected_point_ids();
        let changed = self.stage_canonical_edit("convert hyperbeziers", |draft| {
            draft.convert_hyper_to_cubic(&selection)
        });
        if changed {
            self.selection.clear();
        }
        changed
    }

    pub(crate) fn quads_to_cubics(&mut self) -> bool {
        self.stage_canonical_edit("convert quadratics", |draft| {
            draft.convert_quadratics_to_cubics()
        })
    }

    pub(crate) fn cubics_to_quads(&mut self) -> bool {
        self.stage_canonical_edit("convert cubics", |draft| {
            draft.convert_cubics_to_quadratics(1.0)
        })
    }

    /// Stable identity of the anchor near `p` (design space), if within `tol`.
    pub(crate) fn anchor_at(&self, p: Point, tol: f64) -> Option<AnchorId> {
        self.current_layer()?
            .anchors()
            .filter(|anchor| anchor.position().distance(p) <= tol)
            .min_by(|a, b| {
                a.position()
                    .distance(p)
                    .total_cmp(&b.position().distance(p))
            })
            .map(|anchor| anchor.id())
    }

    #[cfg(test)]
    pub(crate) fn anchor_id_at(&self, index: usize) -> Option<AnchorId> {
        self.current_layer()?
            .anchors()
            .nth(index)
            .map(|anchor| anchor.id())
    }

    pub(crate) fn add_anchor(&mut self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let Some(mut transaction) = self.canonical_base.clone() else {
            return;
        };
        let names: HashSet<_> = transaction
            .draft()
            .view()
            .anchors()
            .map(|a| a.name())
            .collect();
        let mut n = names.len();
        let name = loop {
            let candidate = format!("anchor.{n}");
            if !names.contains(candidate.as_str()) {
                break candidate;
            }
            n += 1;
        };
        let Ok(anchor) = transaction.draft_mut().add_anchor(name, Point::new(x, y)) else {
            return;
        };
        self.selection.clear();
        self.selected_anchors = HashSet::from([anchor]);
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some("add anchor");
    }

    #[cfg(test)]
    pub(crate) fn delete_selected_anchor(&mut self) -> bool {
        self.selection.clear();
        self.delete_selected()
    }

    /// The outline split into strokes colored by segment length, the web
    /// editor's colorize mode.
    pub(crate) fn colored_strokes(&self) -> Vec<runebender::analysis::measure::ColoredStroke> {
        runebender::analysis::measure::colored_strokes(&self.paths())
    }

    pub(crate) fn set_mark(&mut self, label: Option<&str>) {
        let (label, color) = semantic_mark(label);
        let _ =
            self.stage_canonical_edit("set glyph mark", move |draft| draft.set_mark(label, color));
    }

    /// The contours to copy: the ones holding a selected point, or every
    /// contour when nothing is selected. This is shared with the web editor.
    #[cfg(test)]
    pub(crate) fn contours_for_copy(&self) -> Vec<norad::Contour> {
        let Some(transaction) = self.current_transaction() else {
            return Vec::new();
        };
        let glyph = runebender::formats::ufo::glyph_from_layer(transaction.draft().view());
        if self.selection.is_empty() {
            return glyph.contours;
        }
        let selected = self.legacy_selection();
        glyph
            .contours
            .iter()
            .enumerate()
            .filter(|(index, _)| selected.iter().any(|(contour, _)| contour == index))
            .map(|(_, contour)| contour.clone())
            .collect()
    }

    /// Replace every contour decoded at an explicit import boundary.
    #[cfg(test)]
    pub(crate) fn replace_imported_contours(
        &mut self,
        contours: runebender::font::ImportedContours,
    ) -> bool {
        let changed = self.stage_canonical_edit("replace imported contours", move |draft| {
            draft.replace_imported_contours(contours)
        });
        if changed {
            self.selection.clear();
        }
        changed
    }

    /// Append contours decoded at an explicit import boundary, selecting their fresh points.
    pub(crate) fn append_imported_contours(
        &mut self,
        contours: runebender::font::ImportedContours,
    ) -> bool {
        if contours.is_empty() {
            return false;
        }
        let Some(mut transaction) = self.canonical_base.clone() else {
            return false;
        };
        let Ok(pasted) = transaction.draft_mut().append_imported_contours(contours) else {
            return false;
        };
        self.selection = pasted.points.into_iter().collect();
        self.pending_canonical = Some(transaction);
        self.pending_canonical_label = Some("append imported contours");
        true
    }

    pub(crate) fn select_all(&mut self) {
        self.selected_component = None;
        self.selection = self.points().into_iter().map(|p| p.id).collect();
        self.selected_anchors = self.anchor_points().into_iter().map(|(id, _)| id).collect();
    }
}

/// One object that a canvas press selects in place of every other object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionTarget {
    /// A top-level component of the open glyph.
    Component(ComponentId),
    /// The picture of the layer.
    Image,
    /// Empty canvas.
    Nothing,
}

/// An area that selects the points and anchors inside it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SelectionShape<'a> {
    /// A marquee rectangle.
    Rect(Rect),
    /// A closed freehand boundary.
    /// A position is inside when its winding number is not zero.
    Path(&'a BezPath),
}

impl SelectionShape<'_> {
    fn contains(self, position: Point) -> bool {
        use kurbo::Shape as _;
        match self {
            Self::Rect(rect) => rect.contains(position),
            Self::Path(path) => path.winding(position) != 0,
        }
    }
}

/// The modifier keys that change a press of the label tool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LabelModifiers {
    /// Shift is held: the press adds to the corner selection or starts a corner marquee.
    pub shift: bool,
    /// Option is held: the press takes one corner away from the corners that share its position.
    pub alt: bool,
}

/// The gesture that a press of the label tool starts.
/// The session already holds the selection and the moving shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LabelPress {
    /// The press changed the selection or opened a word, and no drag follows.
    Selected,
    /// One polygon corner follows the pointer.
    Corner { region: usize, detach: bool },
    /// The press added a corner to a polygon edge, and that corner follows the pointer.
    NewCorner { region: usize },
    /// The selected corners follow the pointer from `start`.
    Corners { start: Point },
    /// A whole polygon follows the pointer from `start`.
    Region { region: usize, start: Point },
    /// A box that selects corners starts at `start`.
    Marquee { start: Point },
    /// A freehand boundary starts at the pointer.
    Freehand,
    /// The press was on a polygon edge that could not take a corner.
    Ignored,
}

impl Session {
    /// Select `target` and deselect every metaball.
    /// A component target that the glyph does not hold leaves the point, anchor and component selection unchanged.
    /// A component target does not change whether the picture is selected.
    pub(crate) fn select_only(&mut self, target: SelectionTarget) {
        self.metaballs.selected.clear();
        match target {
            SelectionTarget::Component(component) => {
                self.select_component_id(component);
            }
            SelectionTarget::Image | SelectionTarget::Nothing => {
                self.clear_selection();
                self.selected_component = None;
                self.image_selected = target == SelectionTarget::Image;
            }
        }
    }

    /// Apply a primary press on a point.
    /// With `toggle`, the press adds the point to the selection or removes it.
    /// Without `toggle`, a press on an unselected point selects only that point.
    /// A press on a selected point keeps the selection, so that a drag moves all of it.
    pub(crate) fn press_point(&mut self, point: PointId, toggle: bool) {
        self.metaballs.selected.clear();
        self.image_selected = false;
        if toggle {
            if !self.selection.remove(&point) {
                self.selection.insert(point);
            }
        } else if !self.selection.contains(&point) {
            self.clear_selection();
            self.selection.insert(point);
        }
        self.selected_component = None;
    }

    /// Apply a primary press on an anchor.
    /// The rules are those of [`Self::press_point`].
    pub(crate) fn press_anchor(&mut self, anchor: AnchorId, toggle: bool) {
        self.metaballs.selected.clear();
        self.image_selected = false;
        self.selected_component = None;
        if toggle {
            if !self.selected_anchors.remove(&anchor) {
                self.selected_anchors.insert(anchor);
            }
        } else if !self.selected_anchors.contains(&anchor) {
            self.clear_selection();
            self.selected_anchors.insert(anchor);
        }
    }

    /// Replace the point selection with `points`.
    /// The anchor, component, picture and metaball selections stay as they are.
    pub(crate) fn replace_point_selection(&mut self, points: impl IntoIterator<Item = PointId>) {
        self.selection = points.into_iter().collect();
    }

    /// Add `points` to the selection.
    /// Without `additive`, the point and anchor selection is cleared first.
    pub(crate) fn select_points(
        &mut self,
        points: impl IntoIterator<Item = PointId>,
        additive: bool,
    ) {
        if !additive {
            self.clear_selection();
        }
        self.selection.extend(points);
    }

    /// Select the points and anchors that `shape` contains.
    /// `to_shape` maps glyph design space to the space of `shape`.
    /// Without `additive`, the point and anchor selection is cleared first.
    pub(crate) fn select_within(
        &mut self,
        shape: SelectionShape<'_>,
        to_shape: kurbo::Affine,
        additive: bool,
    ) {
        if !additive {
            self.clear_selection();
        }
        for point in self.points() {
            if shape.contains(to_shape * point.point) {
                self.selection.insert(point.id);
            }
        }
        for (anchor, position) in self.anchor_points() {
            if shape.contains(to_shape * position) {
                self.selected_anchors.insert(anchor);
            }
        }
    }

    /// Set whether the picture of the layer is selected.
    /// The other selections stay as they are.
    pub(crate) fn set_image_selected(&mut self, selected: bool) {
        self.image_selected = selected;
    }

    /// Deselect every metaball, and discard the drafts, active group and error of the metaball tool.
    pub(crate) fn clear_metaball_selection(&mut self) {
        self.metaballs = metaballs::MetaballSelection::default();
    }

    /// Deselect the picked label shape.
    pub(crate) fn clear_label_selection(&mut self) {
        self.label.selected = None;
    }

    /// Apply a primary press of the label tool at `design`.
    /// `reach` is the hit radius in design units.
    /// The return value names the drag that the widget starts.
    pub(crate) fn label_press(
        &mut self,
        design: Point,
        reach: f64,
        modifiers: LabelModifiers,
    ) -> LabelPress {
        use label::{LabelHit, LabelMoving, LabelSelection};
        // A new press starts fresh: the last gesture's hint goes away.
        self.label.error = None;
        match self.label_hit(design, reach) {
            LabelHit::Corner { region, corner } => {
                self.activate_label_region(region);
                let mut picked = self.selected_corners();
                if modifiers.shift {
                    // Shift adds a corner to the set, or takes it out.
                    match picked.iter().position(|c| *c == (region, corner)) {
                        Some(at) => {
                            picked.remove(at);
                        }
                        None => picked.push((region, corner)),
                    }
                    self.label.selected = Some(LabelSelection::Corners(picked));
                    return LabelPress::Selected;
                }
                if modifiers.alt || !picked.contains(&(region, corner)) {
                    // Corners that meet here move as one; Option takes
                    // only the one on top, to pull it away.
                    let at = self.corner_point(region, corner);
                    picked = if modifiers.alt {
                        Vec::new()
                    } else {
                        at.map(|at| self.corners_at(at)).unwrap_or_default()
                    };
                    if picked.is_empty() {
                        picked.push((region, corner));
                    }
                    self.label.selected = Some(LabelSelection::Corners(picked.clone()));
                }
                if picked.len() == 1 {
                    self.label.moving = Some(LabelMoving::Corner {
                        region,
                        corner,
                        to: design,
                    });
                    LabelPress::Corner {
                        region,
                        detach: modifiers.alt,
                    }
                } else {
                    self.label.moving = Some(LabelMoving::Corners {
                        by: kurbo::Vec2::ZERO,
                    });
                    LabelPress::Corners { start: design }
                }
            }
            LabelHit::Edge {
                region,
                after,
                at: on,
            } => {
                // A corner appears on the edge and follows the pointer.
                self.activate_label_region(region);
                let Some(corner) = self.add_label_corner(region, after, on) else {
                    return LabelPress::Ignored;
                };
                self.label.selected = Some(LabelSelection::Corners(vec![(region, corner)]));
                self.label.moving = Some(LabelMoving::Corner {
                    region,
                    corner,
                    to: on,
                });
                LabelPress::NewCorner { region }
            }
            LabelHit::Lasso { region } => {
                // A press inside a lasso picks it up: its letter becomes
                // active and its corners show. A drag moves the whole shape.
                self.activate_label_region(region);
                self.label.selected = Some(LabelSelection::Region(region));
                self.label.moving = Some(LabelMoving::Region {
                    region,
                    by: kurbo::Vec2::ZERO,
                });
                LabelPress::Region {
                    region,
                    start: design,
                }
            }
            // Shift-drag: a box that selects corners.
            LabelHit::Nothing if modifiers.shift && self.label.sample.is_some() => {
                LabelPress::Marquee { start: design }
            }
            LabelHit::Nothing => {
                // Words are not a mode: a press outside the open word
                // opens the word under it, or closes the open one.
                let open = self.label.sample;
                let inside_open = open.is_some_and(|open| self.sample_contains(open, design));
                let under = (!inside_open).then(|| self.sample_at(design)).flatten();
                if open.is_some() && !inside_open && under.is_none() {
                    self.select_sample(None);
                }
                if let Some(sample) = under {
                    // A click on a word opens it.
                    self.select_sample(Some(sample));
                    LabelPress::Selected
                } else {
                    LabelPress::Freehand
                }
            }
        }
    }

    /// Move the dragged label corner of `region` to the pointer at `to`.
    /// With `detach`, the corner goes to the grid and does not snap to a corner of another polygon.
    /// Returns whether a corner is being dragged.
    pub(crate) fn drag_label_corner(
        &mut self,
        region: usize,
        detach: bool,
        to: Point,
        reach: f64,
    ) -> bool {
        let Some(label::LabelMoving::Corner { corner, .. }) = self.label.moving else {
            return false;
        };
        let to = if detach {
            label::on_grid(to)
        } else {
            self.snapped_label_corner(to, reach, Some(region))
        };
        self.label.moving = Some(label::LabelMoving::Corner { region, corner, to });
        true
    }

    /// Move the selected label corners by the pointer travel from `start` to `to`, in whole grid steps.
    pub(crate) fn drag_label_corners(&mut self, start: Point, to: Point) {
        // Whole grid steps, so the shape shows where it will land.
        self.label.moving = Some(label::LabelMoving::Corners {
            by: label::grid_step(to - start),
        });
    }

    /// Move the label polygon `region` by the pointer travel from `start` to `to`, in whole grid steps.
    pub(crate) fn drag_label_region(&mut self, region: usize, start: Point, to: Point) {
        self.label.moving = Some(label::LabelMoving::Region {
            region,
            by: label::grid_step(to - start),
        });
    }

    /// Select the label corners inside `rect`, or deselect when it holds none.
    pub(crate) fn select_label_corners_in(&mut self, rect: Rect) {
        let picked = self.corners_in(rect);
        self.label.selected = if picked.is_empty() {
            None
        } else {
            Some(label::LabelSelection::Corners(picked))
        };
    }

    /// Finish a freehand drag of the label tool along `design`.
    /// `moved` is false for a click, which deselects the picked shape.
    /// A closed loop becomes a polygon, and any other drag sets the hint of the tool.
    /// `near` is the distance in design units within which a loop counts as closed.
    /// Returns whether the labels changed.
    pub(crate) fn finish_label_freehand(
        &mut self,
        design: &[Point],
        moved: bool,
        near: f64,
    ) -> bool {
        if !moved {
            // A click on nothing lets go of the picked shape.
            self.label.selected = None;
            return false;
        }
        // Labels are polygons: a loop makes one, any other drag
        // does nothing.
        if runebender::outline::label_pieces::is_loop(design, near) {
            self.add_label_lasso(design)
        } else {
            self.label.error = Some("Drag a loop: close it near where it began".into());
            false
        }
    }
}

/// Whether an edit with this history label can move anchors, so anchor-locked components
/// must be realigned when it commits or replays.
pub(crate) fn moves_anchors(label: &str) -> bool {
    matches!(
        label,
        "add anchor" | "anchor drag" | "nudge anchors" | "delete anchor"
    )
}

/// Each component's translation in a layer, by stable identity.
fn component_offsets(layer: LayerView<'_>) -> HashMap<ComponentId, kurbo::Vec2> {
    layer
        .components()
        .map(|component| {
            let c = component.transform().as_coeffs();
            (component.id(), kurbo::Vec2::new(c[4], c[5]))
        })
        .collect()
}

/// The anchors of every glyph the addressed layer places as a component, by glyph name.
fn alignment_bases(
    project: &runebender::font::project::Project,
    address: &runebender::font::variable::GlyphLayerAddress,
) -> HashMap<String, Vec<(String, Point)>> {
    let Some(layer) = project.document_layer(&address.glyph, &address.layer) else {
        return HashMap::new();
    };
    layer
        .components()
        .filter_map(|component| {
            let base = project.document_layer(component.reference(), &address.layer)?;
            Some((
                component.reference().to_owned(),
                runebender::font::composites::layer_anchors(base),
            ))
        })
        .collect()
}

pub(crate) fn resolved_document_components(
    project: &runebender::font::project::Project,
    address: &runebender::font::variable::GlyphLayerAddress,
) -> Result<
    Vec<runebender::outline::component_ops::ResolvedDocumentComponent>,
    glyph_paths::ComponentResolveError,
> {
    let root = project
        .document_layer(&address.glyph, &address.layer)
        .expect("the addressed canonical layer exists");
    runebender::outline::component_ops::resolved_document_components(
        root,
        |name| project.document_layer(name, &address.layer),
        |name| {
            project
                .document_glyph(name)
                .map(|glyph| {
                    glyph
                        .layer_ids()
                        .filter(|candidate| candidate.source == address.layer.source)
                        .filter_map(|candidate| glyph.layer(candidate))
                        .collect()
                })
                .unwrap_or_default()
        },
    )
}

fn combined_component_path(
    components: &[runebender::outline::component_ops::ResolvedDocumentComponent],
) -> BezPath {
    components
        .iter()
        .fold(BezPath::new(), |mut path, component| {
            path.extend(component.path.iter());
            path
        })
}

impl Workspace {
    pub(crate) fn enter_editor_mode(&mut self, index: usize) {
        if !matches!(self.mode, Mode::Editor(_)) {
            self.collapsed.remove("Coordinates");
            self.collapsed.extend(
                [
                    "Proof",
                    "Editor Layers",
                    "Path Operations",
                    "Background",
                    "Mark",
                    "Shaping",
                    "Related",
                    "Measure",
                    "Samples",
                    "Neural",
                    "Local AI Shapes",
                ]
                .map(Cow::Borrowed),
            );
        }
        self.mode = Mode::Editor(index);
        if self.tool == Tool::Interpolation {
            self.begin_interpolation();
        }
    }

    fn text_context(&self) -> TextContext {
        TextContext {
            editor_text: self.initial_text.clone(),
            has_text_session: self.has_text_session,
            preview_text: self.preview.preview_text.clone(),
            direction: self.text_dir,
            feature_overrides: self.text_feature_overrides.clone(),
            script: self.text_script.clone(),
            language: self.text_language.clone(),
        }
    }

    pub(crate) fn restore_text_context(&mut self, context: TextContext) {
        self.initial_text = context.editor_text;
        self.has_text_session = context.has_text_session;
        self.preview.preview_text = context.preview_text;
        self.text_dir = context.direction;
        self.text_feature_overrides = context.feature_overrides;
        self.text_script = context.script;
        self.text_language = context.language;
    }

    /// Stable identity of the active tab's widget-owned text buffer.
    pub(crate) fn text_context_id(&self) -> (u64, u64) {
        (
            self.document_id,
            self.tabs
                .get(self.active_tab)
                .map_or(u64::MAX, |tab| tab.text_context_id),
        )
    }

    /// Keep the active tab's plain text copy in step with the editor widget.
    pub(crate) fn set_editor_text(&mut self, text: String) {
        self.begin_text_session();
        self.initial_text = text.clone();
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.text_context.editor_text = text;
        }
    }

    /// Open the active tab's text composition without coupling it to a tool.
    pub(crate) fn begin_text_session(&mut self) {
        self.has_text_session = true;
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.text_context.has_text_session = true;
        }
    }

    /// Pick a tool while preserving any text composition already on the tab.
    pub(crate) fn select_tool(&mut self, tool: Tool) {
        let leaving_hoi = self.tool == Tool::Interpolation && tool != Tool::Interpolation;
        self.cancel_interpolation_draft();
        self.tool_before_space_pan = None;
        self.tool = tool;
        if tool == Tool::Interpolation {
            self.begin_interpolation();
        } else if leaving_hoi {
            self.restore_axes_to_active_master();
        }
        if tool == Tool::Metaball && self.session.metaballs.selected.is_empty() {
            Arc::make_mut(&mut self.session).select_all_metaballs();
        }
        if tool == Tool::Text {
            self.begin_text_session();
        }
        // The shapes tool shows its models the moment it is picked,
        // not after the first box.
        if tool == Tool::AiShape {
            self.shapes_rescan();
        }
    }

    /// Temporarily use the Hand tool while Space is held.
    pub(crate) fn begin_space_pan(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) || self.tool_before_space_pan.is_some() {
            return;
        }
        self.cancel_interpolation_draft();
        self.tool_before_space_pan = Some(self.tool);
        self.tool = Tool::Hand;
    }

    /// Restore the tool that was active before a Space-held pan.
    pub(crate) fn end_space_pan(&mut self) {
        if let Some(tool) = self.tool_before_space_pan.take() {
            self.tool = tool;
        }
    }

    pub(crate) fn persistent_tool(&self) -> Tool {
        self.tool_before_space_pan.unwrap_or(self.tool)
    }

    /// Write the live session back into its tab, so switching away from
    /// it does not lose the edit, the selection, or the undo stack.
    pub(crate) fn park(&mut self) {
        let text_context = self.text_context();
        let persistent_tool = self.persistent_tool();
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.session = self.session.clone();
            tab.tool = persistent_tool;
            tab.text_context = text_context;
        }
    }

    /// Leave the editor while keeping any parked session aligned to the active master.
    pub(crate) fn settle_on_overview(&mut self) {
        self.end_space_pan();
        self.mode = Mode::Overview;
        self.selected = None;
        if self.tabs.is_empty() {
            self.active_tab = 0;
            self.session = Arc::new(Session::inactive_from_model(&self.font));
        } else {
            self.active_tab = self.active_tab.min(self.tabs.len() - 1);
            let tab = &self.tabs[self.active_tab];
            let (session, tool, text_context) =
                (tab.session.clone(), tab.tool, tab.text_context.clone());
            self.session = session;
            self.tool = tool;
            self.restore_text_context(text_context);
        }
        self.shapes_context_changed();
    }

    /// Make a tab the live one.
    pub(crate) fn activate_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let context_changed = self.active_tab != index || !matches!(self.mode, Mode::Editor(_));
        let (session, tool, text_context) =
            (tab.session.clone(), tab.tool, tab.text_context.clone());
        self.park();
        self.active_tab = index;
        self.session = session;
        // An overview batch can change this glyph while its tab is parked.
        if let Some(address) = self.font.active_layer_address(&self.session.glyph_name) {
            let _ =
                Arc::make_mut(&mut self.session).reload_from_project(&self.font.project, &address);
        }
        self.tool_before_space_pan = None;
        self.tool = tool;
        self.restore_text_context(text_context);
        let name = self.session.glyph_name.clone();
        if let Some(glyph) = self.font.index_of(&name) {
            self.selected = Some(glyph);
            self.enter_editor_mode(glyph);
        }
        self.refresh_metric_bufs();
        self.refresh_coord_bufs();
        self.inspector.name_buf = name;
        self.inspector.unicode_buf = self
            .selected
            .and_then(|i| self.font.glyphs.get(i))
            .and_then(|g| g.codepoint)
            .map(|c| format!("{:04X}", c as u32))
            .unwrap_or_default();
        if context_changed {
            self.shapes_context_changed();
        }
        self.sync_off_master_session();
    }

    /// A second tab on the glyph that is open, with its own session.
    pub(crate) fn new_tab(&mut self) {
        let Some(session) = Session::new_from_model(&self.font, &self.session.glyph_name) else {
            return;
        };
        let persistent_tool = self.persistent_tool();
        self.park();
        self.tabs.push(Tab {
            text_context_id: host::NEXT_TEXT_CONTEXT_ID
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            session: Arc::new(session),
            tool: persistent_tool,
            text_context: self.text_context(),
        });
        self.activate_tab(self.tabs.len() - 1);
    }

    /// Close a tab. Closing the last one leaves the editor.
    pub(crate) fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            self.back_to_overview();
            return;
        }
        self.park();
        self.tabs.remove(index);
        let next = if self.active_tab > index {
            self.active_tab - 1
        } else {
            self.active_tab.min(self.tabs.len() - 1)
        };
        self.active_tab = usize::MAX; // parking again would write to the wrong tab
        self.activate_tab(next);
    }

    pub(crate) fn open_glyph(&mut self, index: usize) {
        // A glyph that already has a tab gets that tab, rather than a
        // second one on the same glyph.
        if let Some(entry) = self.font.glyphs.get(index) {
            let name = entry.name.clone();
            if let Some(existing) = self
                .tabs
                .iter()
                .position(|tab| tab.session.glyph_name == name)
            {
                self.activate_tab(existing);
                return;
            }
        }
        self.replace_active_tab_glyph(index);
    }

    /// Edit one sort from the current text buffer without changing tabs or
    /// replacing that tab's text context.
    ///
    /// A grid open follows an existing glyph tab, but a sort activation is
    /// local to the word being edited. GPUI changes only the active edit
    /// session, and Web reloads only that sort's glyph metrics; both keep the
    /// surrounding text buffer intact.
    pub(crate) fn edit_text_sort_glyph(&mut self, index: usize, tool: Tool) {
        if self.replace_active_tab_glyph(index) {
            self.select_tool(tool);
            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                tab.tool = tool;
            }
        }
    }

    /// Replace the glyph session in the active tab while retaining the tab's
    /// stable identity and parked text/preview state.
    fn replace_active_tab_glyph(&mut self, index: usize) -> bool {
        if let Some(entry) = self.font.glyphs.get(index)
            && let Some(session) = Session::new_from_model(&self.font, &entry.name)
        {
            let context_changed = self.session.canonical_address() != session.canonical_address()
                || !matches!(self.mode, Mode::Editor(_));
            self.inspector.advance_buf = format!("{}", round_units(session.advance()));
            let (l, r) = metric_bufs(&session);
            self.inspector.lsb_buf = l;
            self.inspector.rsb_buf = r;
            self.inspector.name_buf = entry.name.clone();
            self.inspector.unicode_buf = entry
                .codepoint
                .map(|c| format!("{:04X}", c as u32))
                .unwrap_or_default();
            self.session = Arc::new(session);
            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                tab.session = self.session.clone();
            } else {
                self.tabs.push(Tab {
                    text_context_id: host::NEXT_TEXT_CONTEXT_ID
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    session: self.session.clone(),
                    tool: self.persistent_tool(),
                    text_context: self.text_context(),
                });
                self.active_tab = self.tabs.len() - 1;
            }
            self.selected = Some(index);
            self.enter_editor_mode(index);
            if context_changed {
                self.shapes_context_changed();
            }
            self.sync_off_master_session();
            return true;
        }
        false
    }

    /// Whether the open glyph interpolates cleanly at the current preview location.
    fn session_glyph_interpolates_at_preview(&self) -> bool {
        if self.font.axes.is_empty() || self.session.glyph_name.is_empty() {
            return false;
        }
        let location = self.normalized_preview_location();
        self.font
            .project
            .interpolated_contours_at(&self.session.glyph_name, &location)
            .is_ok()
    }

    /// Whether the open glyph supports live off-master editing at the current preview location.
    pub(crate) fn off_master_editable(&self) -> bool {
        !self.on_active_master()
            && !self.on_active_brace_layer()
            && !self.editing_backup_layer()
            && self.off_master_edit_mode != OffMasterEditMode::ReadOnly
            && self.font.master_count() >= 2
            && self.session_glyph_interpolates_at_preview()
    }

    /// Switch the off-master editing behavior and re-sync the open glyph session cleanly.
    pub(crate) fn set_off_master_edit_mode(&mut self, mode: OffMasterEditMode) {
        if self.off_master_edit_mode == mode {
            return;
        }
        self.off_master_edit_mode = mode;
        self.sync_off_master_session();
    }

    /// Keep the open glyph session synchronized with the active off-master editing state.
    pub(crate) fn sync_off_master_session(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        let editable = self.off_master_editable();
        if !editable && !self.session.is_off_master_seeded() {
            return;
        }
        let Some(address) = self.font.active_layer_address(&self.session.glyph_name) else {
            return;
        };
        let mut session = (*self.session).clone();
        session.clear_off_master_baseline();
        if !session.reload_from_project(&self.font.project, &address) {
            return;
        }
        if editable {
            let location = self.normalized_preview_location();
            let _ = session.apply_interpolated_state_for_off_master(&self.font.project, &location);
        }
        self.session = Arc::new(session);
        if let Some(tab) = self.tabs.get_mut(self.active_tab)
            && tab.session.glyph_name == self.session.glyph_name
        {
            tab.session = self.session.clone();
        }
        self.refresh_metric_bufs();
        self.refresh_coord_bufs();
    }

    /// Concise summary of master weights while distributing off-master edits.
    pub(crate) fn off_master_distribution_summary(&self) -> Option<String> {
        if self.on_active_master()
            || self.on_active_brace_layer()
            || self.off_master_edit_mode != OffMasterEditMode::DistributeToMasters
            || self.font.master_count() < 2
        {
            return None;
        }
        let locations = self.font.project.master_locations();
        if locations.len() < 2 {
            return None;
        }
        let model = runebender::font::var_model::VariationModel::new(locations).ok()?;
        let weights = model.weights(&self.normalized_preview_location()).ok()?;
        let names = self.font.short_master_names();
        let parts: Vec<String> = names
            .into_iter()
            .zip(weights)
            .filter(|(_, weight)| weight.abs() >= 0.01)
            .map(|(name, weight)| {
                let pct = (weight * 100.0).round_ties_even();
                let clean = if pct == 0.0 { 0.0 } else { pct };
                format!("{name} ({clean:.0}%)")
            })
            .collect();
        (!parts.is_empty()).then(|| format!("Distributing to {}", parts.join(" · ")))
    }

    fn commit_off_master_auto_brace(
        &mut self,
        session: &mut Session,
        transaction: CanonicalLayerTransaction,
        baseline: OffMasterBaseline,
    ) -> SessionSyncOutcome {
        let address = transaction.address().clone();
        let edited = transaction.draft().view();
        let selected_point_indices: Vec<(usize, usize)> = edited
            .contours()
            .enumerate()
            .flat_map(|(ci, contour)| {
                contour
                    .points()
                    .enumerate()
                    .filter(|(_, point)| session.selection.contains(&point.id()))
                    .map(move |(pi, _)| (ci, pi))
                    .collect::<Vec<_>>()
            })
            .collect();
        let selected_anchor_names: Vec<String> = edited
            .anchors()
            .filter(|anchor| session.selected_anchors.contains(&anchor.id()))
            .map(|anchor| anchor.name().to_owned())
            .collect();
        let payload = crate::application::controller::sources::BraceSeedPayload {
            contours: edited
                .contours()
                .map(|contour| {
                    contour
                        .points()
                        .map(|point| runebender::font::PreviewPoint {
                            position: point.position(),
                            point_type: point.point_type(),
                            smooth: point.is_smooth(),
                        })
                        .collect()
                })
                .collect(),
            anchors: edited
                .anchors()
                .map(|anchor| (anchor.name().to_owned(), anchor.position()))
                .collect(),
            width: edited.width(),
            component_transforms: edited
                .components()
                .map(|component| component.transform())
                .collect(),
        };
        let saved_axis_values = self.axis_values.clone();
        match self.create_brace_layer_with_payload(
            &address.glyph,
            &baseline.location,
            &saved_axis_values,
            payload,
            "auto-brace edit",
        ) {
            Ok(layer_id) => {
                let new_address = runebender::font::variable::GlyphLayerAddress {
                    glyph: address.glyph,
                    layer: layer_id.clone(),
                };
                session.clear_off_master_baseline();
                if !session.reload_from_project(&self.font.project, &new_address) {
                    self.note = "The created brace layer could not be reloaded".into();
                    session.sync_rejected = true;
                    return SessionSyncOutcome::Rejected;
                }
                let restored = session.current_layer().map(|layer| {
                    let contours: Vec<_> = layer.contours().collect();
                    let points: HashSet<PointId> = selected_point_indices
                        .iter()
                        .filter_map(|&(ci, pi)| Some(contours.get(ci)?.points().nth(pi)?.id()))
                        .collect();
                    let anchors: HashSet<AnchorId> = layer
                        .anchors()
                        .filter(|anchor| {
                            selected_anchor_names
                                .iter()
                                .any(|name| name == anchor.name())
                        })
                        .map(|anchor| anchor.id())
                        .collect();
                    (points, anchors)
                });
                if let Some((points, anchors)) = restored {
                    session.selection = points;
                    session.selected_anchors = anchors;
                }
                session.preserve_note = true;
                self.note = format!("Created brace layer {}", layer_id.name);
                self.session = Arc::new(session.clone());
                if let Some(tab) = self.tabs.get_mut(self.active_tab)
                    && tab.session.glyph_name == self.session.glyph_name
                {
                    tab.session = self.session.clone();
                }
                self.refresh_metric_bufs();
                SessionSyncOutcome::Changed
            }
            Err(error) => {
                self.note = format!("Auto-brace failed: {error}");
                let _ = session.reload_from_project(&self.font.project, &address);
                if !session.is_off_master_seeded() {
                    let _ = session.apply_interpolated_state_for_off_master(
                        &self.font.project,
                        &baseline.location,
                    );
                }
                self.session = Arc::new(session.clone());
                self.refresh_metric_bufs();
                SessionSyncOutcome::Rejected
            }
        }
    }

    fn commit_off_master_distribute(
        &mut self,
        session: &mut Session,
        transaction: CanonicalLayerTransaction,
        label: &'static str,
        baseline: OffMasterBaseline,
    ) -> SessionSyncOutcome {
        let address = transaction.address().clone();
        let after = transaction.draft().view();
        let after_contours: Vec<_> = after.contours().collect();
        let topology_matches = after_contours.len() == baseline.points.len()
            && after_contours
                .iter()
                .zip(&baseline.points)
                .all(|(contour, base_pts)| contour.points().count() == base_pts.len());
        if !topology_matches {
            self.note = "Topology edits require a master or Auto-Brace mode".into();
            let _ = session.reload_from_project(&self.font.project, &address);
            if !session.is_off_master_seeded() {
                let _ = session.apply_interpolated_state_for_off_master(
                    &self.font.project,
                    &baseline.location,
                );
            }
            self.session = Arc::new(session.clone());
            self.refresh_metric_bufs();
            return SessionSyncOutcome::Rejected;
        }

        let mut point_deltas: Vec<(usize, usize, kurbo::Vec2)> = Vec::new();
        for (ci, (base_pts, after_contour)) in
            baseline.points.iter().zip(&after_contours).enumerate()
        {
            for (pi, (&bp, ap)) in base_pts.iter().zip(after_contour.points()).enumerate() {
                let delta = ap.position() - bp;
                if delta.hypot2() > 1e-12 {
                    point_deltas.push((ci, pi, delta));
                }
            }
        }
        let mut anchor_deltas: Vec<(String, kurbo::Vec2)> = Vec::new();
        for (name, bp) in &baseline.anchors {
            if let Some(aa) = after.anchors().find(|anchor| anchor.name() == name) {
                let delta = aa.position() - *bp;
                if delta.hypot2() > 1e-12 {
                    anchor_deltas.push((name.clone(), delta));
                }
            }
        }
        let width_delta = after.width() - baseline.width;
        if point_deltas.is_empty() && anchor_deltas.is_empty() && width_delta.abs() <= 1e-12 {
            let _ = session.reload_from_project(&self.font.project, &address);
            if !session.is_off_master_seeded() {
                let _ = session.apply_interpolated_state_for_off_master(
                    &self.font.project,
                    &baseline.location,
                );
            }
            self.session = Arc::new(session.clone());
            self.refresh_metric_bufs();
            return SessionSyncOutcome::Unchanged;
        }

        let distribution = (|| -> Result<Vec<CanonicalLayerTransaction>, String> {
            let active_source = self
                .font
                .project
                .source_id(self.font.active())
                .ok_or_else(|| "missing active source".to_owned())?;
            let active_default = self
                .font
                .project
                .document_source(active_source)
                .map(|source| source.default_layer())
                .ok_or_else(|| "missing active default layer".to_owned())?;
            let base_layer = self
                .font
                .project
                .document_layer(&address.glyph, &active_default)
                .ok_or_else(|| "missing glyph on active master".to_owned())?;

            let mut target_sources = Vec::new();
            for source in self.font.project.document_sources() {
                let layer_id = source.default_layer();
                let Some(layer_view) = self.font.project.document_layer(&address.glyph, &layer_id)
                else {
                    continue;
                };
                if runebender::font::layer_compatibility(base_layer, layer_view).is_err() {
                    continue;
                }
                target_sources.push((layer_id, source.location().clone()));
            }
            if target_sources.len() < 2 {
                return Err("glyph requires at least two compatible masters".into());
            }
            let locations: Vec<_> = target_sources.iter().map(|(_, loc)| loc.clone()).collect();
            let model = runebender::font::var_model::VariationModel::new(&locations)?;
            let factors = model.distribution_factors(&baseline.location)?;

            let mut master_txs = Vec::new();
            for ((layer_id, _), factor) in target_sources.into_iter().zip(factors) {
                if factor.abs() <= 1e-6 {
                    continue;
                }
                let target_address = runebender::font::variable::GlyphLayerAddress {
                    glyph: address.glyph.clone(),
                    layer: layer_id,
                };
                let mut master_tx = self
                    .font
                    .project
                    .begin_document_layer_transaction(&target_address)
                    .map_err(|error| error.to_string())?;
                let point_targets: Vec<(PointId, Point)> = {
                    let contours: Vec<_> = master_tx.draft().view().contours().collect();
                    point_deltas
                        .iter()
                        .filter_map(|&(ci, pi, delta)| {
                            let point = contours.get(ci)?.points().nth(pi)?;
                            Some((point.id(), point.position() + delta * factor))
                        })
                        .collect()
                };
                let anchor_targets: Vec<(AnchorId, Point)> = {
                    let view = master_tx.draft().view();
                    anchor_deltas
                        .iter()
                        .filter_map(|(name, delta)| {
                            let anchor = view.anchors().find(|a| a.name() == name)?;
                            Some((anchor.id(), anchor.position() + *delta * factor))
                        })
                        .collect()
                };
                let mut changed = false;
                for (id, pos) in point_targets {
                    if master_tx
                        .draft_mut()
                        .set_point_position(id, pos)
                        .map_err(|error| error.to_string())?
                    {
                        changed = true;
                    }
                }
                for (id, pos) in anchor_targets {
                    if master_tx
                        .draft_mut()
                        .set_anchor_position(id, pos)
                        .map_err(|error| error.to_string())?
                    {
                        changed = true;
                    }
                }
                if width_delta.abs() > 1e-12 {
                    let next_width =
                        (master_tx.draft().view().width() + width_delta * factor).max(0.0);
                    if master_tx
                        .draft_mut()
                        .set_width(next_width)
                        .map_err(|error| error.to_string())?
                    {
                        changed = true;
                    }
                }
                if changed {
                    master_txs.push(master_tx);
                }
            }
            Ok(master_txs)
        })();

        let master_txs = match distribution {
            Ok(txs) => txs,
            Err(error) => {
                self.note = format!("Distribute edit failed: {error}");
                let _ = session.reload_from_project(&self.font.project, &address);
                if !session.is_off_master_seeded() {
                    let _ = session.apply_interpolated_state_for_off_master(
                        &self.font.project,
                        &baseline.location,
                    );
                }
                self.session = Arc::new(session.clone());
                self.refresh_metric_bufs();
                return SessionSyncOutcome::Rejected;
            }
        };
        let master_count = master_txs.len();
        if master_count == 0 {
            let _ = session.reload_from_project(&self.font.project, &address);
            if !session.is_off_master_seeded() {
                let _ = session.apply_interpolated_state_for_off_master(
                    &self.font.project,
                    &baseline.location,
                );
            }
            self.session = Arc::new(session.clone());
            self.refresh_metric_bufs();
            return SessionSyncOutcome::Unchanged;
        }
        match self
            .font
            .project
            .commit_document_layer_group(label, master_txs)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(
                    group,
                    &change,
                    crate::application::state::workspace::DocumentGroupScope::Document,
                );
                if !session.reload_from_project(&self.font.project, &address) {
                    self.note = "The distributed glyph layer could not be reloaded".into();
                    session.sync_rejected = true;
                    return SessionSyncOutcome::Rejected;
                }
                if !session.is_off_master_seeded() {
                    let _ = session.apply_interpolated_state_for_off_master(
                        &self.font.project,
                        &baseline.location,
                    );
                }
                if let Some(index) = self.font.index_of(&address.glyph)
                    && let Ok(path) = self
                        .font
                        .project
                        .interpolated_outline_at(&address.glyph, &baseline.location)
                    && index < self.cells.len()
                {
                    Arc::make_mut(&mut self.cells)[index].outline = Arc::new(path);
                }
                session.preserve_note = true;
                self.note = format!(
                    "Distributed edit across {master_count} {}",
                    if master_count == 1 {
                        "master"
                    } else {
                        "masters"
                    }
                );
                self.session = Arc::new(session.clone());
                if let Some(tab) = self.tabs.get_mut(self.active_tab)
                    && tab.session.glyph_name == self.session.glyph_name
                {
                    tab.session = self.session.clone();
                }
                self.refresh_metric_bufs();
                SessionSyncOutcome::Changed
            }
            Ok(None) => {
                let _ = session.reload_from_project(&self.font.project, &address);
                if !session.is_off_master_seeded() {
                    let _ = session.apply_interpolated_state_for_off_master(
                        &self.font.project,
                        &baseline.location,
                    );
                }
                self.session = Arc::new(session.clone());
                self.refresh_metric_bufs();
                SessionSyncOutcome::Unchanged
            }
            Err(error) => {
                self.note = format!("The active glyph layer changed before distribute: {error}");
                if !session.reload_from_project(&self.font.project, &address) {
                    session.sync_rejected = true;
                } else {
                    if !session.is_off_master_seeded() {
                        let _ = session.apply_interpolated_state_for_off_master(
                            &self.font.project,
                            &baseline.location,
                        );
                    }
                    self.session = Arc::new(session.clone());
                    self.refresh_metric_bufs();
                }
                SessionSyncOutcome::Rejected
            }
        }
    }

    /// When `edit_all_masters` is active and the pending edit preserves topology on the active
    /// master's default layer, build matching sibling transactions applying the same point,
    /// anchor, and advance deltas to every structurally compatible non-active master.
    fn mirror_compatible_masters(
        &self,
        address: &runebender::font::variable::GlyphLayerAddress,
        transaction: &CanonicalLayerTransaction,
    ) -> Vec<CanonicalLayerTransaction> {
        if !self.edit_all_masters || self.font.master_count() < 2 || self.editing_backup_layer() {
            return Vec::new();
        }
        let Some(active_source) = self.font.project.source_id(self.font.active()) else {
            return Vec::new();
        };
        let Some(active_default) = self
            .font
            .project
            .document_source(active_source)
            .map(|source| source.default_layer())
        else {
            return Vec::new();
        };
        if address.layer != active_default {
            return Vec::new();
        }
        let Some(before) = self
            .font
            .project
            .document_layer(&address.glyph, &address.layer)
        else {
            return Vec::new();
        };
        let after = transaction.draft().view();
        if runebender::font::layer_compatibility(before, after).is_err() {
            return Vec::new();
        }

        let mut point_deltas: Vec<(usize, usize, kurbo::Vec2)> = Vec::new();
        for (ci, (bc, ac)) in before.contours().zip(after.contours()).enumerate() {
            for (pi, (bp, ap)) in bc.points().zip(ac.points()).enumerate() {
                let delta = ap.position() - bp.position();
                if delta.hypot2() > 1e-12 {
                    point_deltas.push((ci, pi, delta));
                }
            }
        }
        let mut anchor_deltas: Vec<(String, kurbo::Vec2)> = Vec::new();
        for ba in before.anchors() {
            if let Some(aa) = after.anchors().find(|a| a.name() == ba.name()) {
                let delta = aa.position() - ba.position();
                if delta.hypot2() > 1e-12 {
                    anchor_deltas.push((ba.name().to_owned(), delta));
                }
            }
        }
        let width_delta = after.width() - before.width();
        if point_deltas.is_empty() && anchor_deltas.is_empty() && width_delta.abs() <= 1e-12 {
            return Vec::new();
        }

        let mut mirrored = Vec::new();
        for source in self.font.project.document_sources() {
            if source.id() == active_source {
                continue;
            }
            let other_layer_id = source.default_layer();
            let Some(other_view) = self
                .font
                .project
                .document_layer(&address.glyph, &other_layer_id)
            else {
                continue;
            };
            if runebender::font::layer_compatibility(before, other_view).is_err() {
                continue;
            }
            let other_address = runebender::font::variable::GlyphLayerAddress {
                glyph: address.glyph.clone(),
                layer: other_layer_id,
            };
            let Ok(mut other_tx) = self
                .font
                .project
                .begin_document_layer_transaction(&other_address)
            else {
                continue;
            };
            let point_targets: Vec<(PointId, Point)> = {
                let contours: Vec<_> = other_tx.draft().view().contours().collect();
                point_deltas
                    .iter()
                    .filter_map(|&(ci, pi, delta)| {
                        let point = contours.get(ci)?.points().nth(pi)?;
                        Some((point.id(), point.position() + delta))
                    })
                    .collect()
            };
            let anchor_targets: Vec<(AnchorId, Point)> = {
                let view = other_tx.draft().view();
                anchor_deltas
                    .iter()
                    .filter_map(|(name, delta)| {
                        let anchor = view.anchors().find(|a| a.name() == name)?;
                        Some((anchor.id(), anchor.position() + *delta))
                    })
                    .collect()
            };
            let mut changed = false;
            for (id, pos) in point_targets {
                if other_tx
                    .draft_mut()
                    .set_point_position(id, pos)
                    .unwrap_or(false)
                {
                    changed = true;
                }
            }
            for (id, pos) in anchor_targets {
                if other_tx
                    .draft_mut()
                    .set_anchor_position(id, pos)
                    .unwrap_or(false)
                {
                    changed = true;
                }
            }
            if width_delta.abs() > 1e-12 {
                let next_width = (other_tx.draft().view().width() + width_delta).max(0.0);
                if other_tx.draft_mut().set_width(next_width).unwrap_or(false) {
                    changed = true;
                }
            }
            if changed {
                mirrored.push(other_tx);
            }
        }
        mirrored
    }

    /// Commit the island's live session to the project and make it the app's session
    /// (called on every editor event so save and previews see interactive edits).
    ///
    /// A committed change refreshes the cached glyph entries it touched; callers then
    /// rebuild the grid cells with [`Self::finish_open_glyph_refresh`].
    pub(crate) fn sync_session_from(&mut self, session: &mut Session) -> SessionSyncOutcome {
        if session.sync_rejected {
            return SessionSyncOutcome::Rejected;
        }
        let mut outcome = SessionSyncOutcome::Unchanged;
        let mut retain_session = true;
        if let Some(transaction) = session.pending_canonical.take() {
            let label = session
                .pending_canonical_label
                .take()
                .unwrap_or("canonical editor edit");
            if let Some(baseline) = session.off_master_baseline.clone() {
                return match self.off_master_edit_mode {
                    OffMasterEditMode::AutoBrace => {
                        self.commit_off_master_auto_brace(session, transaction, baseline)
                    }
                    OffMasterEditMode::DistributeToMasters => {
                        self.commit_off_master_distribute(session, transaction, label, baseline)
                    }
                    OffMasterEditMode::ReadOnly => {
                        let address = transaction.address().clone();
                        session.clear_off_master_baseline();
                        if !session.reload_from_project(&self.font.project, &address) {
                            session.sync_rejected = true;
                        } else {
                            self.session = Arc::new(session.clone());
                            self.refresh_metric_bufs();
                        }
                        self.note = "Off-master preview is read-only".into();
                        SessionSyncOutcome::Rejected
                    }
                };
            }
            let address = transaction.address().clone();
            let mirror_transactions = self.mirror_compatible_masters(&address, &transaction);
            let commit = if !mirror_transactions.is_empty() {
                let mut all = Vec::with_capacity(1 + mirror_transactions.len());
                all.push(transaction);
                all.extend(mirror_transactions);
                self.font
                    .project
                    .commit_document_layer_group(label, all)
                    .map(|result| {
                        let revision = self.font.project.document_revision();
                        match result {
                            Some((group, change)) => (
                                Some(group),
                                runebender::font::project::DocumentEditOutcome::Changed {
                                    revision,
                                    change,
                                },
                            ),
                            None => (
                                None,
                                runebender::font::project::DocumentEditOutcome::Unchanged {
                                    revision,
                                },
                            ),
                        }
                    })
                    .map_err(|error| error.to_string())
            } else if moves_anchors(label) {
                self.font
                    .project
                    .commit_document_anchor_edit(label, transaction)
                    .map(|result| {
                        let revision = self.font.project.document_revision();
                        match result {
                            Some((_, change)) => (
                                None,
                                runebender::font::project::DocumentEditOutcome::Changed {
                                    revision,
                                    change,
                                },
                            ),
                            None => (
                                None,
                                runebender::font::project::DocumentEditOutcome::Unchanged {
                                    revision,
                                },
                            ),
                        }
                    })
            } else {
                self.font
                    .project
                    .commit_document_layer_transaction(transaction)
                    .map(|outcome| (None, outcome))
                    .map_err(|error| error.to_string())
            };
            match commit {
                Ok((
                    mirrored_group,
                    runebender::font::project::DocumentEditOutcome::Changed { change, .. },
                )) => {
                    outcome = SessionSyncOutcome::Changed;
                    if let Some(group) = mirrored_group {
                        self.record_document_group(
                            group,
                            &change,
                            crate::application::state::workspace::DocumentGroupScope::Document,
                        );
                    } else {
                        // The grid, rail, previews and text inputs read cached glyph entries,
                        // not the project, so refresh this glyph and the composites using it.
                        self.refresh_changed_glyphs(&change);
                        self.remember_layer_selection(
                            label,
                            (self.session.selected_component, session.selected_component),
                        );
                    }
                    if matches!(label, "remove image" | "set image")
                        && let Some(source) = self.font.project.source_id(self.font.active())
                    {
                        self.font.project.prune_document_source_images(source);
                    }
                    if !session.reload_from_project(&self.font.project, &address) {
                        self.note = "The committed glyph layer could not be reloaded".into();
                        session.sync_rejected = true;
                        outcome = SessionSyncOutcome::Rejected;
                        retain_session = false;
                    }
                }
                Ok((_, runebender::font::project::DocumentEditOutcome::Unchanged { .. })) => {
                    if !session.reload_from_project(&self.font.project, &address) {
                        self.note = "The unchanged glyph layer could not be reloaded".into();
                        session.sync_rejected = true;
                        outcome = SessionSyncOutcome::Rejected;
                        retain_session = false;
                    }
                }
                Err(error) => {
                    self.note = format!("The active glyph layer changed before commit: {error}");
                    outcome = SessionSyncOutcome::Rejected;
                    if !session.reload_from_project(&self.font.project, &address) {
                        self.note
                            .push_str("; the canonical layer could not be reloaded");
                        session.sync_rejected = true;
                        retain_session = false;
                    }
                }
            }
        }
        if outcome == SessionSyncOutcome::Rejected {
            if retain_session {
                self.session = Arc::new(session.clone());
                self.refresh_metric_bufs();
            }
            return outcome;
        }
        self.session = Arc::new(session.clone());
        // Keep the panel's advance field in step after canvas edits
        // (sidebearing/advance drags). This path is never hit by typing in
        // the field, so it does not clobber input.
        self.refresh_metric_bufs();
        outcome
    }

    /// Rebase the open transitional session after a canonical layer commit or replay.
    pub(crate) fn reload_canonical_layer(
        &mut self,
        address: &runebender::font::variable::GlyphLayerAddress,
    ) -> bool {
        if self.font.project.source_id(self.font.active()) != Some(address.layer.source)
            || self.session.glyph_name != address.glyph
        {
            return false;
        }
        let mut session = (*self.session).clone();
        if !session.reload_from_project(&self.font.project, address) {
            return false;
        }
        self.session = Arc::new(session);
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.session = self.session.clone();
        }
        if let Some(index) = self.font.index_of(&address.glyph) {
            self.refresh_glyph_entry(index);
        }
        self.refresh_metric_bufs();
        self.refresh_coord_bufs();
        self.modified = true;
        true
    }

    pub(crate) fn set_master(&mut self, index: usize) {
        if index >= self.font.master_count() {
            return;
        }
        if index == self.font.active() {
            if !self.on_active_master() {
                self.axis_values = self.font.master_axis_values(index);
                self.font.project.snap_location_to_master(index);
                self.axis_preview.reset();
                self.cells = Arc::new(cells_of(&self.font, &self.palette));
                self.sync_off_master_session();
            }
            return;
        }
        if self.inspector.features_edited {
            self.note = "Apply or Revert feature edits before switching masters".into();
            return;
        }
        self.park();
        self.font.set_active(index);
        self.refresh_source_views();
    }

    pub(crate) fn refresh_source_views(&mut self) {
        let active_name =
            matches!(self.mode, Mode::Editor(_)).then(|| self.session.glyph_name.clone());
        let index = self.font.active();
        self.inspector.features_buf = self.font.feature_text().to_owned();
        self.inspector.features_status = None;
        self.inspector.features_diagnostics.clear();
        self.inspector.kern_page = 0;
        self.inspector.group_page = 0;
        self.sync_font_info_bufs();
        if self.show_all_masters {
            self.reference_layers = (0..self.font.master_count())
                .filter(|master| *master != index)
                .collect();
        }
        self.axis_values = self.font.master_axis_values(index);
        self.axis_preview.reset();
        self.cells = Arc::new(cells_of(&self.font, &self.palette));
        // A parked session contains one master's glyph data. Rebuild every tab
        // by glyph name so activating another tab cannot write the old master
        // into the new one. Viewports and text contexts remain tab-local.
        let font = &self.font;
        self.tabs.retain_mut(|tab| {
            let Some(mut session) = tab.session.reopen(font) else {
                return false;
            };
            session.viewport = tab.session.viewport.clone();
            session.fitted = tab.session.fitted;
            tab.session = Arc::new(session);
            true
        });
        if let Some(name) = active_name {
            let tab = self
                .tabs
                .iter()
                .position(|tab| tab.session.glyph_name == name);
            let glyph = self.font.index_of(&name);
            if let (Some(tab), Some(glyph)) = (tab, glyph) {
                self.active_tab = tab;
                self.session = self.tabs[tab].session.clone();
                self.selected = Some(glyph);
                self.enter_editor_mode(glyph);
                self.inspector.name_buf = name;
                self.inspector.unicode_buf = self
                    .session
                    .codepoint()
                    .map(|codepoint| format!("{:04X}", codepoint as u32))
                    .unwrap_or_default();
                self.refresh_metric_bufs();
                self.refresh_coord_bufs();
            } else {
                self.settle_on_overview();
            }
        }
        self.shapes_context_changed();
    }

    /// The current axis location as a name->value map (user units).
    pub(crate) fn axis_location(&self) -> HashMap<String, f64> {
        self.font
            .axes
            .iter()
            .zip(&self.axis_values)
            .map(|(a, v)| (a.name.clone(), *v))
            .collect()
    }

    /// True when the sliders sit exactly on the active master's location.
    pub(crate) fn on_active_master(&self) -> bool {
        self.font.at_active_master(&self.axis_values)
    }

    /// The interpolated instance outline at the current axis location, shown as
    /// a read-only overlay. `None` on a master (the editable outline is enough)
    /// or when the glyph is not interpolatable.
    pub(crate) fn interp_preview(&self) -> Option<Arc<InstanceGeometry>> {
        if self.interpolation_is_active() || self.on_active_master() {
            return None;
        }
        let axis_values: Vec<u64> = self
            .axis_values
            .iter()
            .map(|value| value.to_bits())
            .collect();
        let revision = self.font.project.document_revision();
        if let Some(last) = self.interp_preview_cache.borrow().as_ref()
            && last.glyph == self.session.glyph_name
            && last.axis_values == axis_values
            && last.revision == revision
        {
            return last.geometry.clone();
        }
        let geometry = self
            .font
            .interpolate_geometry(&self.session.glyph_name, &self.axis_location())
            .map(Arc::new);
        *self.interp_preview_cache.borrow_mut() =
            Some(crate::application::state::workspace::InterpPreview {
                glyph: self.session.glyph_name.clone(),
                axis_values,
                revision,
                geometry: geometry.clone(),
            });
        geometry
    }

    pub(crate) fn set_axis(&mut self, index: usize, value: f64) {
        if let Some(v) = self.axis_values.get_mut(index) {
            *v = value;
        }
        if self.interpolation_is_active() {
            self.sync_interpolation_from_axes(Some(index));
            self.apply_axis_values(false, false);
            return;
        }
        self.apply_axis_values(false, true);
    }

    /// Update one or two axes together from a 2D designspace map drag, rebuilding previews once.
    /// When `commit` is true (e.g. pointer release), bypasses coalescing so the exact final
    /// location renders immediately for visible glyphs.
    pub(crate) fn set_axis_pair(
        &mut self,
        x_axis: usize,
        x_value: f64,
        y: Option<(usize, f64)>,
        commit: bool,
    ) {
        if let Some(v) = self.axis_values.get_mut(x_axis) {
            *v = x_value;
        }
        if let Some((y_axis, y_value)) = y
            && let Some(v) = self.axis_values.get_mut(y_axis)
        {
            *v = y_value;
        }
        if self.interpolation_is_active() {
            self.sync_interpolation_from_axes(None);
            self.apply_axis_values(commit, false);
            return;
        }
        self.apply_axis_values(commit, commit);
    }

    /// Advance coalesced visible-glyph previews or off-screen backfill chunks on background ticks.
    pub(crate) fn pump_preview_cells(&mut self) {
        if self.interpolation_is_active() {
            // Live HOI evaluation runs directly on the active glyph; skip full-grid preview backfill.
            return;
        }
        if self.on_active_master() {
            self.axis_preview.reset();
            return;
        }
        if self.axis_preview.pending_visible {
            self.refresh_preview_cells(true);
            return;
        }
        // If the compiled variable font just became ready after a fallback pass, upgrade all cells.
        if !self.axis_preview.used_compiled && self.try_apply_compiled_preview_cells() {
            self.axis_preview.used_compiled = true;
            self.axis_preview.backfill_active = false;
            return;
        }
        if !self.axis_preview.backfill_active {
            return;
        }
        const BACKFILL_CHUNK: usize = 64;
        let total = self.cells.len();
        let start = self.axis_preview.backfill_cursor;
        if start >= total {
            self.axis_preview.backfill_active = false;
            return;
        }
        let end = (start + BACKFILL_CHUNK).min(total);
        let location = self.font.project.preview_location().clone();
        let cells = Arc::make_mut(&mut self.cells);
        for cell in &mut cells[start..end] {
            if let Ok(path) = self
                .font
                .project
                .interpolated_outline_at(&cell.name, &location)
            {
                cell.outline = Arc::new(path);
            }
        }
        self.axis_preview.backfill_cursor = end;
        if end < total {
            self.schedule_preview_pump(std::time::Duration::from_millis(16));
        } else {
            self.axis_preview.backfill_active = false;
        }
    }

    fn schedule_preview_pump(&self, delay: std::time::Duration) {
        #[cfg(not(target_arch = "wasm32"))]
        self.notifications.schedule(
            crate::application::state::workspace::notifications::BackgroundJob::Preview,
            delay,
        );
        #[cfg(target_arch = "wasm32")]
        let _ = delay;
    }

    pub(crate) fn apply_axis_values(&mut self, commit: bool, activate_master: bool) {
        if activate_master
            && let Some(index) = self.font.master_index_at_location(&self.axis_values)
            && index != self.font.active()
            && !self.inspector.features_edited
        {
            self.set_master(index);
            return;
        }
        self.font.project.set_preview_location(
            self.font
                .axes
                .iter()
                .zip(&self.axis_values)
                .map(|(axis, value)| (axis.name.clone(), axis.user_to_normalized(*value)))
                .collect(),
        );
        if self.interpolation_is_active() {
            // Live HOI evaluation runs directly on the active glyph; skip full-grid preview backfill.
            return;
        }
        if self.on_active_master() {
            self.axis_preview.reset();
            self.cells = Arc::new(cells_of(&self.font, &self.palette));
            self.sync_off_master_session();
            return;
        }
        self.sync_off_master_session();
        const COALESCE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);
        let now = web_time::Instant::now();
        if !commit
            && self.axis_preview.compiled.is_none()
            && self
                .axis_preview
                .last_refresh
                .is_some_and(|prev| now.saturating_duration_since(prev) < COALESCE_INTERVAL)
        {
            self.axis_preview.pending_visible = true;
            self.axis_preview.backfill_active = false;
            self.schedule_preview_pump(COALESCE_INTERVAL);
            return;
        }
        self.refresh_preview_cells(commit);
    }

    fn try_apply_compiled_preview_cells(&mut self) -> bool {
        let Some(font) = self.font.preview_font().ok().flatten() else {
            return false;
        };
        let coords: Vec<_> = font
            .axis_tags
            .iter()
            .map(|tag| {
                self.font
                    .axes
                    .iter()
                    .find(|axis| &axis.tag == tag)
                    .and_then(|axis| self.font.project.preview_location().get(&axis.name))
                    .copied()
                    .unwrap_or(0.0)
            })
            .collect();
        // Avoid replacing the entire grid and invalidating packed rows on every scrub.
        if self.cells.len() > 512 {
            self.axis_preview.compiled = Some(Arc::new(
                crate::application::state::workspace::GridPreview {
                    font,
                    coords,
                    revision: self.font.project.document_revision(),
                },
            ));
            return true;
        }
        let Ok(paths) = font.outlines(&coords) else {
            return false;
        };
        let paths: HashMap<_, _> = paths.into_iter().collect();
        let cells = Arc::make_mut(&mut self.cells);
        for cell in cells {
            if let Some(path) = paths.get(cell.name.as_ref()) {
                cell.outline = path.clone();
            }
        }
        true
    }

    fn refresh_preview_cells(&mut self, schedule_backfill: bool) {
        self.axis_preview.last_refresh = Some(web_time::Instant::now());
        self.axis_preview.pending_visible = false;
        self.axis_preview.compiled = None;
        if self.try_apply_compiled_preview_cells() {
            self.axis_preview.used_compiled = true;
            self.axis_preview.backfill_active = false;
            return;
        }
        self.axis_preview.used_compiled = false;
        // Fallback when the compiled variable font is unavailable: interpolate only
        // the currently visible slice (plus selected/open glyphs) on the UI thread,
        // then catch up off-screen cells incrementally via background ticks.
        const VISIBLE_PREVIEW_CAP: usize = 64;
        let filtered = self.filtered_cells();
        let (hint_start, hint_end) = self.axis_preview.visible_hint.get();
        let (start, end) = if hint_end > hint_start && hint_start < filtered.len() {
            let capped_end = hint_end
                .min(hint_start + VISIBLE_PREVIEW_CAP)
                .min(filtered.len());
            (hint_start, capped_end)
        } else {
            (0, VISIBLE_PREVIEW_CAP.min(filtered.len()))
        };
        let mut priority_indices: Vec<usize> =
            filtered[start..end].iter().map(|cell| cell.index).collect();
        if let Some(selected) = self.selected
            && !priority_indices.contains(&selected)
        {
            priority_indices.push(selected);
        }
        if let Mode::Editor(open) = self.mode
            && !priority_indices.contains(&open)
        {
            priority_indices.push(open);
        }

        let location = self.font.project.preview_location().clone();
        let cells = Arc::make_mut(&mut self.cells);
        for index in priority_indices {
            if let Some(cell) = cells.get_mut(index)
                && let Ok(path) = self
                    .font
                    .project
                    .interpolated_outline_at(&cell.name, &location)
            {
                cell.outline = Arc::new(path);
            }
        }
        self.axis_preview.backfill_cursor = 0;
        self.axis_preview.backfill_active = schedule_backfill && cells.len() > VISIBLE_PREVIEW_CAP;
        if self.axis_preview.backfill_active {
            self.schedule_preview_pump(std::time::Duration::from_millis(16));
        }
    }

    pub(crate) fn refresh_open_glyph(&mut self) {
        if matches!(self.mode, Mode::Editor(_)) {
            let mut session = (*self.session).clone();
            if self.sync_session_from(&mut session) == SessionSyncOutcome::Changed {
                self.finish_open_glyph_refresh();
            }
        }
    }

    pub(crate) fn finish_open_glyph_refresh(&mut self) {
        self.refresh_cells_if_reshaped();
        self.modified = true;
        if !self.session.preserve_note {
            self.note.clear();
        }
    }

    pub(crate) fn back_to_overview(&mut self) {
        self.end_space_pan();
        self.mode = Mode::Overview;
    }

    pub(crate) fn open_font_info(&mut self) {
        self.end_space_pan();
        self.sync_font_info_bufs();
        self.mode = Mode::FontInfo;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn projected_glyph(session: &Session) -> norad::Glyph {
        session
            .projected_glyph()
            .expect("an editor session has a canonical layer")
    }

    /// A glyph with two square contours, so copy has something to choose
    /// between.
    fn two_squares() -> Session {
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("test");
        for offset in [0.0, 200.0] {
            let mut contour = norad::Contour::default();
            for (x, y) in [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)] {
                contour.points.push(norad::ContourPoint::new(
                    x + offset,
                    y,
                    norad::PointType::Line,
                    false,
                    None,
                    None,
                ));
            }
            glyph.contours.push(contour);
        }
        font.default_layer_mut().insert_glyph(glyph);
        Session::new(&font, "test").expect("glyph is there")
    }

    #[test]
    fn copy_with_no_selection_takes_every_contour() {
        let session = two_squares();
        assert_eq!(session.contours_for_copy().len(), 2);
    }

    #[test]
    fn copy_takes_the_contours_holding_a_selected_point() {
        let mut session = two_squares();
        session
            .selection
            .insert(session.point_id_at(1, 0).expect("second contour point"));
        let copied = session.contours_for_copy();
        assert_eq!(copied.len(), 1);
        // The second square starts at x = 200.
        assert_eq!(copied[0].points[0].x, 200.0);
    }

    #[test]
    fn imported_contours_append_and_select_fresh_points() {
        let mut session = two_squares();
        let copied = session.contours_for_copy();
        let decoded = runebender::formats::ufo::decode_contours(&copied).unwrap();
        assert!(session.append_imported_contours(decoded));
        assert_eq!(
            session.pending_canonical_label,
            Some("append imported contours")
        );
        assert_eq!(projected_glyph(&session).contours.len(), 4);
        // Every point of the two new contours, and nothing else.
        assert_eq!(session.selection.len(), 8);
        assert!(
            session
                .legacy_selection()
                .iter()
                .all(|(contour, _)| *contour >= 2)
        );

        let mut replacement = two_squares();
        replacement
            .selection
            .insert(replacement.point_id_at(0, 0).expect("first point"));
        let mut imported = copied[..1].to_vec();
        imported[0].points[0].x = -40.0;
        let expected = imported.clone();
        let imported = runebender::formats::ufo::decode_contours(&imported).unwrap();
        assert!(replacement.replace_imported_contours(imported));
        assert_eq!(
            replacement.pending_canonical_label,
            Some("replace imported contours")
        );
        assert!(replacement.selection.is_empty());
        let projected = projected_glyph(&replacement);
        assert_eq!(projected.contours, expected);
        assert_eq!(projected.width, 0.0);
    }

    #[test]
    fn importing_no_contours_changes_nothing() {
        let mut session = two_squares();
        let empty = runebender::formats::ufo::decode_contours(&[]).unwrap();
        assert!(!session.append_imported_contours(empty));
        assert_eq!(projected_glyph(&session).contours.len(), 2);
    }

    #[test]
    fn parameterized_filters_record_only_real_edits() {
        let mut unchanged = two_squares();
        assert!(!unchanged.offset(0.0));
        assert!(unchanged.pending_canonical.is_none());

        let mut offset = two_squares();
        assert!(offset.offset(10.0));
        assert!(offset.pending_canonical.is_some());

        let mut extrude = two_squares();
        assert!(extrude.extrude(20.0, 30.0, false));
        assert!(extrude.pending_canonical.is_some());

        let mut rough = two_squares();
        assert!(rough.roughen(10.0, 4.0, 4.0, 7));
        assert!(rough.pending_canonical.is_some());
    }

    #[test]
    fn stroke_expansion_targets_selected_contours_and_records_the_original() {
        let mut session = two_squares();
        let original = projected_glyph(&session).contours;
        for width in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(!session.expand_stroke(width));
        }
        assert!(session.pending_canonical.is_none());
        session
            .selection
            .insert(session.point_id_at(0, 0).expect("first contour point"));
        assert!(session.expand_stroke(20.0));
        let expanded = projected_glyph(&session).contours;
        assert_eq!(expanded.last(), original.last());
        assert_ne!(expanded, original);
        assert!(session.selection.is_empty());
        assert!(session.pending_canonical.is_some());
        let mut all = two_squares();
        assert!(all.expand_stroke(20.0));
        assert!(projected_glyph(&all).contours.len() > original.len());
    }

    #[test]
    fn clockwise_and_counterclockwise_rotations_are_opposites_on_the_selection() {
        let mut clockwise = two_squares();
        let original = projected_glyph(&clockwise).contours;
        clockwise.select_contour(0);
        let mut counterclockwise = clockwise.clone();
        assert!(clockwise.rotate_90_clockwise());
        assert!(counterclockwise.rotate_90());
        let clockwise_glyph = projected_glyph(&clockwise);
        let counterclockwise_glyph = projected_glyph(&counterclockwise);
        let cw = &clockwise_glyph.contours[0].points[0];
        let ccw = &counterclockwise_glyph.contours[0].points[0];
        assert_eq!((cw.x, cw.y), (0.0, 100.0));
        assert_eq!((ccw.x, ccw.y), (100.0, 0.0));
        assert_eq!(clockwise_glyph.contours[1], original[1]);
        assert_eq!(counterclockwise_glyph.contours[1], original[1]);
        assert!(clockwise.pending_canonical.is_some());
    }

    #[test]
    fn cleanup_command_stages_only_the_canonical_edit() {
        let mut glyph = projected_glyph(&two_squares());
        glyph.contours[0].points[0].x = 0.4;
        let mut font = norad::Font::new();
        font.default_layer_mut().insert_glyph(glyph);
        let mut session = Session::new(&font, "test").expect("glyph is there");

        assert!(session.round_coordinates());
        assert_eq!(projected_glyph(&session).contours[0].points[0].x, 0.0);
        assert!(session.pending_canonical.is_some());
        assert_eq!(session.pending_canonical_label, Some("round coordinates"));
    }

    fn off_grid_squares() -> Session {
        let mut glyph = projected_glyph(&two_squares());
        for contour in &mut glyph.contours {
            for point in &mut contour.points {
                point.x += 3.0;
                point.y -= 5.0;
            }
        }
        let mut font = norad::Font::new();
        font.default_layer_mut().insert_glyph(glyph);
        Session::new(&font, "test").expect("glyph is there")
    }

    fn point_positions(session: &Session, contour: usize) -> Vec<(f64, f64)> {
        projected_glyph(session).contours[contour]
            .points
            .iter()
            .map(|point| (point.x, point.y))
            .collect()
    }

    #[test]
    fn snap_to_grid_without_a_selection_moves_every_point_to_the_nearest_dot() {
        let mut session = off_grid_squares();
        assert!(session.snap_to_dot_grid());
        // 3 rounds down to 0 and 103 to 104; -5 rounds to -8 and 95 to 96.
        assert_eq!(
            point_positions(&session, 0),
            [(0.0, -8.0), (104.0, -8.0), (104.0, 96.0), (0.0, 96.0)]
        );
        assert_eq!(
            point_positions(&session, 1),
            [(200.0, -8.0), (304.0, -8.0), (304.0, 96.0), (200.0, 96.0)]
        );
        assert_eq!(session.pending_canonical_label, Some("snap to grid"));

        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(projected_glyph(&session));
        let mut snapped = Session::new(&font, "test").expect("glyph is there");
        assert!(
            !snapped.snap_to_dot_grid(),
            "points already on the grid stay put"
        );
    }

    #[test]
    fn snap_to_grid_with_a_selection_moves_only_the_selected_points() {
        let mut session = off_grid_squares();
        let untouched = point_positions(&session, 1);
        session.select_contour(0);
        assert!(session.snap_to_dot_grid());
        assert_eq!(
            point_positions(&session, 0),
            [(0.0, -8.0), (104.0, -8.0), (104.0, 96.0), (0.0, 96.0)]
        );
        assert_eq!(point_positions(&session, 1), untouched);
    }

    #[test]
    fn ordinary_pen_commits_stable_canonical_segments_and_close() {
        let path = std::env::temp_dir().join(format!(
            "runebender-canonical-pen-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("pen"));
        font.save(&path).expect("the fixture saves");
        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        workspace.open_glyph(0);
        let mut session = (*workspace.session).clone();

        session.pen_smooth_begin(Point::new(20.0, 30.0), Point::new(50.0, 40.0));
        assert_eq!(
            session.pen_handle_previews(),
            vec![
                (Point::new(20.0, 30.0), Point::new(-10.0, 20.0)),
                (Point::new(20.0, 30.0), Point::new(50.0, 40.0)),
            ]
        );
        session.cancel_pen_gesture(0, None);

        session.pen_corner(0.0, 0.0);
        let contour = session
            .active_contour
            .expect("the pen has a stable contour");
        assert_eq!(
            workspace.sync_session_from(&mut session),
            SessionSyncOutcome::Changed
        );
        assert_eq!(session.active_contour, Some(contour));

        session.pen_corner(100.0, 0.0);
        assert_eq!(
            workspace.sync_session_from(&mut session),
            SessionSyncOutcome::Changed
        );
        assert_eq!(session.active_contour, Some(contour));

        session.pen_smooth_begin(Point::new(100.0, 100.0), Point::new(130.0, 120.0));
        session.pen_smooth_drag(Point::new(100.0, 100.0), Point::new(140.0, 130.0));
        assert_eq!(
            session.pen_handle_previews(),
            vec![(Point::new(100.0, 100.0), Point::new(140.0, 130.0))]
        );
        assert_eq!(
            workspace.sync_session_from(&mut session),
            SessionSyncOutcome::Changed
        );
        assert_eq!(session.active_contour, Some(contour));

        session.pen_close(false);
        assert_eq!(
            workspace.sync_session_from(&mut session),
            SessionSyncOutcome::Changed
        );
        assert_eq!(session.active_contour, None);
        assert!(session.pen_handle_previews().is_empty());
        let glyph = projected_glyph(&session);
        assert_eq!(glyph.contours.len(), 1);
        assert_eq!(glyph.contours[0].points.len(), 7);
        assert_ne!(glyph.contours[0].points[0].typ, norad::PointType::Move);
        assert_eq!(workspace.history_step_count(false), 4);

        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn anchor_and_metric_drags_record_one_closed_transaction() {
        let mut glyph = projected_glyph(&two_squares());
        glyph.width = 500.0;
        glyph.anchors.push(norad::Anchor::new(
            100.0,
            200.0,
            Some(norad::Name::new("top").expect("anchor name")),
            None,
            None,
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut().insert_glyph(glyph);
        let mut session = Session::new(&font, "test").expect("glyph is there");
        let anchor = session.anchor_id_at(0).expect("canonical anchor identity");

        // A selected anchor drags through the same gesture as points.
        session.selected_anchors = HashSet::from([anchor]);
        session.begin_point_drag();
        session.drag_points_to((20.0, 20.0), false);
        session.cancel_point_drag();
        assert_eq!(session.anchor_points()[0].1, Point::new(100.0, 200.0));
        assert!(session.pending_canonical.is_none());

        session.begin_point_drag();
        session.drag_points_to((20.0, 20.0), false);
        session.drag_points_to((40.0, 40.0), false);
        assert!(session.gesture_in_progress());
        assert_eq!(session.anchor_points()[0].1, Point::new(140.0, 240.0));
        session.end_point_drag();
        assert!(!session.gesture_in_progress());
        assert!(session.pending_canonical.is_some());
        assert_eq!(session.pending_canonical_label, Some("anchor drag"));

        session.pending_canonical = None;
        session.drag_advance(520.0);
        session.drag_advance(540.0);
        assert!(session.pending_canonical.is_none());
        session.end_metric_drag();
        assert!(!session.gesture_in_progress());
        assert!(session.pending_canonical.is_some());
        assert_eq!(session.advance(), 540.0);

        session.pending_canonical = None;
        session.begin_point_drag();
        session.drag_points_to((f64::NAN, 10.0), false);
        session.end_point_drag();
        session.drag_advance(f64::INFINITY);
        assert!(session.pending_canonical.is_none());
    }

    #[test]
    fn decompose_undo_rebuilds_nested_transformed_component_preview() {
        use masonry::kurbo::Shape as _;
        use runebender::font::project::SourceInput;

        let mut font = norad::Font::new();
        let mut base = norad::Glyph::new("base");
        let mut contour = norad::Contour::default();
        for (x, y) in [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)] {
            contour.points.push(norad::ContourPoint::new(
                x,
                y,
                norad::PointType::Line,
                false,
                None,
                None,
            ));
        }
        base.contours.push(contour);
        font.default_layer_mut().insert_glyph(base);
        let mut nested = norad::Glyph::new("nested");
        nested.components.push(norad::Component::new(
            norad::Name::new("base").expect("base name"),
            norad::AffineTransform {
                x_scale: 2.0,
                y_scale: 2.0,
                x_offset: 40.0,
                y_offset: 60.0,
                ..norad::AffineTransform::default()
            },
            None,
        ));
        font.default_layer_mut().insert_glyph(nested);
        let mut composite = norad::Glyph::new("composite");
        composite.components.push(norad::Component::new(
            norad::Name::new("nested").expect("nested name"),
            norad::AffineTransform {
                x_offset: 20.0,
                y_offset: 30.0,
                ..norad::AffineTransform::default()
            },
            None,
        ));
        font.default_layer_mut().insert_glyph(composite);
        let mut project = runebender::font::project::Project::from_source(SourceInput::from_font(
            font,
            std::path::PathBuf::new(),
        ))
        .expect("valid source fixture");
        let source = project.document_sources().next().unwrap();
        let address = runebender::font::variable::GlyphLayerAddress {
            glyph: "composite".into(),
            layer: source.default_layer(),
        };
        let mut session = Session::new_from_project(
            &project,
            "composite",
            Metrics::of_canonical(project.document_font_info(source.id()).unwrap()),
            None,
        )
        .expect("composite exists");
        let before_bounds = session.components.bounding_box();

        assert!(session.decompose());
        project
            .commit_document_layer_transaction(
                session.pending_canonical.take().expect("canonical edit"),
            )
            .unwrap();
        session.reload_from_project(&project, &address);
        assert!(session.components.elements().is_empty());
        project
            .replay_document_layer_history(
                &address,
                runebender::font::history::HistoryDirection::Undo,
            )
            .unwrap();
        session.reload_from_project(&project, &address);
        assert_eq!(projected_glyph(&session).components.len(), 1);
        assert_eq!(session.components.bounding_box(), before_bounds);
    }

    /// `two_squares` with one anchor at (50, 300), far from every point.
    fn two_squares_and_an_anchor() -> Session {
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("test");
        for offset in [0.0, 200.0] {
            let mut contour = norad::Contour::default();
            for (x, y) in [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)] {
                contour.points.push(norad::ContourPoint::new(
                    x + offset,
                    y,
                    norad::PointType::Line,
                    false,
                    None,
                    None,
                ));
            }
            glyph.contours.push(contour);
        }
        glyph.anchors.push(norad::Anchor::new(
            50.0,
            300.0,
            Some(norad::Name::new("top").unwrap()),
            None,
            None,
        ));
        font.default_layer_mut().insert_glyph(glyph);
        Session::new(&font, "test").expect("glyph is there")
    }

    fn point_ids_of_contour(session: &Session, contour: usize) -> HashSet<PointId> {
        (0..4)
            .map(|index| session.point_id_at(contour, index).expect("square point"))
            .collect()
    }

    #[test]
    fn select_only_nothing_or_the_image_clears_every_other_selection() {
        let mut session = two_squares_and_an_anchor();
        session.selection = point_ids_of_contour(&session, 0);
        session.selected_anchors = session
            .anchor_points()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        session.metaballs.selected.insert((0, 0));

        session.select_only(SelectionTarget::Image);
        assert!(session.image_selected);
        assert!(!session.has_selection());
        assert!(session.metaballs.selected.is_empty());
        assert_eq!(session.selected_component, None);

        session.selection = point_ids_of_contour(&session, 1);
        session.select_only(SelectionTarget::Nothing);
        assert!(!session.image_selected);
        assert!(!session.has_selection());
    }

    #[test]
    fn a_press_on_a_point_selects_it_and_keeps_a_selection_that_holds_it() {
        let mut session = two_squares_and_an_anchor();
        let first = session.point_id_at(0, 0).unwrap();
        let second = session.point_id_at(0, 1).unwrap();
        let anchor = session.anchor_points()[0].0;
        session.selected_anchors.insert(anchor);
        session.image_selected = true;
        session.metaballs.selected.insert((0, 0));

        session.press_point(first, false);
        assert_eq!(session.selection, HashSet::from([first]));
        assert!(
            session.selected_anchors.is_empty(),
            "a new selection drops the anchor"
        );
        assert!(!session.image_selected);
        assert!(session.metaballs.selected.is_empty());

        session.press_point(second, true);
        assert_eq!(session.selection, HashSet::from([first, second]));
        // A press on a selected point keeps the whole selection, so a drag moves all of it.
        session.press_point(first, false);
        assert_eq!(session.selection, HashSet::from([first, second]));
        session.press_point(first, true);
        assert_eq!(session.selection, HashSet::from([second]));
    }

    #[test]
    fn a_press_on_an_anchor_follows_the_point_rules() {
        let mut session = two_squares_and_an_anchor();
        let point = session.point_id_at(0, 0).unwrap();
        let anchor = session.anchor_points()[0].0;
        session.selection.insert(point);

        session.press_anchor(anchor, true);
        assert_eq!(session.selection, HashSet::from([point]), "toggle adds");
        assert_eq!(session.selected_anchors, HashSet::from([anchor]));
        session.press_anchor(anchor, false);
        assert_eq!(
            session.selection,
            HashSet::from([point]),
            "already selected"
        );
        session.press_anchor(anchor, true);
        assert!(session.selected_anchors.is_empty());
        session.press_anchor(anchor, false);
        assert!(session.selection.is_empty());
        assert_eq!(session.selected_anchors, HashSet::from([anchor]));
    }

    #[test]
    fn select_within_takes_the_points_and_anchors_inside_the_shape() {
        let mut session = two_squares_and_an_anchor();
        let anchor = session.anchor_points()[0].0;
        let left = point_ids_of_contour(&session, 0);
        let right = point_ids_of_contour(&session, 1);

        // The left square and the anchor, in design space.
        let rect = Rect::new(-10.0, -10.0, 110.0, 310.0);
        session.select_within(SelectionShape::Rect(rect), kurbo::Affine::IDENTITY, false);
        assert_eq!(session.selection, left);
        assert_eq!(session.selected_anchors, HashSet::from([anchor]));

        // A shape in another space: the transform maps design space into it.
        let mut path = BezPath::new();
        path.move_to((390.0, -20.0));
        path.line_to((620.0, -20.0));
        path.line_to((620.0, 220.0));
        path.line_to((390.0, 220.0));
        path.close_path();
        let to_shape = kurbo::Affine::scale(2.0);
        session.select_within(SelectionShape::Path(&path), to_shape, true);
        let both: HashSet<PointId> = left.union(&right).copied().collect();
        assert_eq!(session.selection, both, "additive keeps the left square");
        assert_eq!(session.selected_anchors, HashSet::from([anchor]));

        session.select_within(SelectionShape::Path(&path), to_shape, false);
        assert_eq!(session.selection, right);
        assert!(session.selected_anchors.is_empty());
    }

    #[test]
    fn select_points_and_replace_point_selection_keep_the_other_selections() {
        let mut session = two_squares_and_an_anchor();
        let anchor = session.anchor_points()[0].0;
        let first = session.point_id_at(0, 0).unwrap();
        let second = session.point_id_at(1, 0).unwrap();
        session.selected_anchors.insert(anchor);
        session.image_selected = true;

        session.select_points([first], true);
        assert_eq!(session.selection, HashSet::from([first]));
        assert_eq!(session.selected_anchors, HashSet::from([anchor]));
        session.replace_point_selection([second]);
        assert_eq!(session.selection, HashSet::from([second]));
        assert_eq!(session.selected_anchors, HashSet::from([anchor]));
        assert!(session.image_selected);
        session.select_points(None, false);
        assert!(!session.has_selection());
    }

    /// A label workspace: one word around a bar, with the letter ب labeled by a square.
    fn labeled_word(tag: &str) -> (Workspace, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "xilem-session-label-{tag}-{}.ufo",
            std::process::id()
        ));
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("item");
        glyph.width = 700.0;
        let mut contour = norad::Contour::default();
        for (x, y) in [(100.0, 0.0), (600.0, 0.0), (600.0, 100.0), (100.0, 100.0)] {
            contour.points.push(norad::ContourPoint::new(
                x,
                y,
                norad::PointType::Line,
                false,
                None,
                None,
            ));
        }
        glyph.contours.push(contour);
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).unwrap();
        let mut app = Workspace::open(&path).unwrap();
        app.open_glyph(app.font.index_of("item").unwrap());
        app.select_tool(Tool::Label);
        let around = |x0: f64, x1: f64, y0: f64, y1: f64| {
            [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
                .into_iter()
                .map(Point::from)
                .collect::<Vec<_>>()
        };
        app.edit_label(|s| s.add_label_lasso(&around(50.0, 650.0, -50.0, 300.0)));
        app.edit_label(|s| s.set_sample_text("بس".into()));
        app.edit_label(|s| s.add_label_lasso(&around(60.0, 350.0, -40.0, 160.0)));
        (app, path)
    }

    fn first_corner(session: &Session) -> Point {
        let corner = session.neural_item().samples[0].regions[0].polygon[0];
        Point::new(corner[0], corner[1])
    }

    #[test]
    fn a_label_press_on_a_corner_picks_it_and_starts_a_corner_drag() {
        use label::{LabelMoving, LabelSelection};
        let (app, path) = labeled_word("corner");
        let mut session = (*app.session).clone();
        let corner = first_corner(&session);
        session.label.error = Some("old hint".into());

        let press = session.label_press(corner, 8.0, LabelModifiers::default());
        assert_eq!(
            press,
            LabelPress::Corner {
                region: 0,
                detach: false
            }
        );
        assert_eq!(session.label.error, None, "a new press clears the hint");
        assert_eq!(
            session.label.selected,
            Some(LabelSelection::Corners(vec![(0, 0)]))
        );
        assert!(matches!(
            session.label.moving,
            Some(LabelMoving::Corner {
                region: 0,
                corner: 0,
                ..
            })
        ));
        let alt = LabelModifiers {
            shift: false,
            alt: true,
        };
        assert_eq!(
            session.label_press(corner, 8.0, alt),
            LabelPress::Corner {
                region: 0,
                detach: true
            }
        );

        // Shift takes the corner out of the set, and puts it back, without a drag.
        session.label.moving = None;
        let shift = LabelModifiers {
            shift: true,
            alt: false,
        };
        assert_eq!(
            session.label_press(corner, 8.0, shift),
            LabelPress::Selected
        );
        assert_eq!(
            session.label.selected,
            Some(LabelSelection::Corners(Vec::new()))
        );
        assert_eq!(
            session.label_press(corner, 8.0, shift),
            LabelPress::Selected
        );
        assert_eq!(
            session.label.selected,
            Some(LabelSelection::Corners(vec![(0, 0)]))
        );
        assert_eq!(session.label.moving, None);
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn a_label_press_inside_a_polygon_or_on_nothing_starts_the_matching_gesture() {
        use label::LabelSelection;
        let (app, path) = labeled_word("region");
        let mut session = (*app.session).clone();
        let inside = Point::new(200.0, 60.0);
        assert_eq!(
            session.label_press(inside, 8.0, LabelModifiers::default()),
            LabelPress::Region {
                region: 0,
                start: inside
            }
        );
        assert_eq!(session.label.selected, Some(LabelSelection::Region(0)));
        session.label.moving = None;

        // Shift on nothing inside the open word: a corner marquee.
        let empty = Point::new(500.0, 250.0);
        let shift = LabelModifiers {
            shift: true,
            alt: false,
        };
        assert_eq!(
            session.label_press(empty, 8.0, shift),
            LabelPress::Marquee { start: empty }
        );
        assert_eq!(session.label.sample, Some(0));

        // A plain press far from every word closes the open word and starts a freehand drag.
        let far = Point::new(5000.0, 5000.0);
        assert_eq!(
            session.label_press(far, 8.0, LabelModifiers::default()),
            LabelPress::Freehand
        );
        assert_eq!(session.label.sample, None);
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn a_label_freehand_click_deselects_and_an_open_drag_leaves_a_hint() {
        use label::LabelSelection;
        let (app, path) = labeled_word("freehand");
        let mut session = (*app.session).clone();
        session.label.selected = Some(LabelSelection::Region(0));
        let click = [Point::new(500.0, 250.0)];
        assert!(!session.finish_label_freehand(&click, false, 12.0));
        assert_eq!(session.label.selected, None);
        assert_eq!(session.label.error, None);

        let line = [Point::new(400.0, 250.0), Point::new(640.0, 250.0)];
        assert!(!session.finish_label_freehand(&line, true, 12.0));
        assert!(session.label.error.is_some());
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn off_master_distribute_moves_masters_proportionally_and_undoes_atomically() {
        use crate::application::command::AppAction;

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).expect("core designspace opens");
        app.open_glyph(app.font.index_of("A").expect("glyph A exists"));

        let master_point = |app: &Workspace, source_index: usize| {
            let source_id = app.font.project.source_id(source_index).expect("source");
            let layer = app
                .font
                .project
                .document_source(source_id)
                .expect("source view")
                .default_layer();
            app.font
                .project
                .document_layer("A", &layer)
                .expect("glyph layer")
                .contours()
                .next()
                .expect("contour")
                .points()
                .next()
                .expect("point 0")
                .position()
        };
        let regular_before = master_point(&app, 0);
        let bold_before = master_point(&app, 1);

        // Midpoint wght=550 (50/50 weights -> factors [1.0, 1.0]).
        app.set_axis(0, 550.0);
        assert!(!app.on_active_master(), "scrubbed off active master");
        assert!(
            !app.off_master_editable(),
            "read-only mode blocks off-master editing"
        );

        app.set_off_master_edit_mode(OffMasterEditMode::DistributeToMasters);
        assert!(
            app.off_master_editable(),
            "distribute mode enables off-master editing"
        );
        let summary = app
            .off_master_distribution_summary()
            .expect("distribution summary");
        assert!(
            summary.contains("Regular (50%)") && summary.contains("Bold (50%)"),
            "unexpected summary: {summary}"
        );

        let loc_550 = app.normalized_preview_location();
        let interp_before = app
            .font
            .project
            .interpolated_contours_at("A", &loc_550)
            .expect("interpolates")[0][0]
            .position;
        let session_before = app
            .session
            .current_layer()
            .expect("seeded session layer")
            .contours()
            .next()
            .expect("contour")
            .points()
            .next()
            .expect("point 0")
            .position();
        assert!(
            (session_before.x - interp_before.x).abs() < 1e-6,
            "seeded session x matches interpolated midpoint"
        );
        assert!(
            (session_before.y - interp_before.y).abs() < 1e-6,
            "seeded session y matches interpolated midpoint"
        );

        let mut session = (*app.session).clone();
        let p0 = session.point_id_at(0, 0).expect("point 0 id");
        session.selection = HashSet::from([p0]);
        session.begin_point_drag();
        assert!(
            session.drag_points_to((20.0, -10.0), false),
            "dragging point 0 mutates draft"
        );
        session.end_point_drag();
        assert_eq!(
            app.sync_session_from(&mut session),
            SessionSyncOutcome::Changed,
            "distributed edit commits cleanly"
        );
        app.finish_open_glyph_refresh();
        assert!(
            app.note.contains("Distributed edit across 2 masters"),
            "unexpected note: {}",
            app.note
        );

        let regular_after = master_point(&app, 0);
        let bold_after = master_point(&app, 1);
        assert!(
            ((regular_after.x - regular_before.x) - 20.0).abs() < 1e-6,
            "regular x shifts by 20 at midpoint"
        );
        assert!(
            ((regular_after.y - regular_before.y) + 10.0).abs() < 1e-6,
            "regular y shifts by -10 at midpoint"
        );
        assert!(
            ((bold_after.x - bold_before.x) - 20.0).abs() < 1e-6,
            "bold x shifts by 20 at midpoint"
        );
        assert!(
            ((bold_after.y - bold_before.y) + 10.0).abs() < 1e-6,
            "bold y shifts by -10 at midpoint"
        );

        let interp_after = app
            .font
            .project
            .interpolated_contours_at("A", &loc_550)
            .expect("interpolates")[0][0]
            .position;
        assert!(
            ((interp_after.x - interp_before.x) - 20.0).abs() < 1e-6,
            "interpolated x shifts by exact 20"
        );
        assert!(
            ((interp_after.y - interp_before.y) + 10.0).abs() < 1e-6,
            "interpolated y shifts by exact -10"
        );

        // Single Undo restores both masters and re-seeds the off-master session.
        app.dispatch(AppAction::Undo);
        assert!(
            (master_point(&app, 0).x - regular_before.x).abs() < 1e-6,
            "undo restores regular x"
        );
        assert!(
            (master_point(&app, 0).y - regular_before.y).abs() < 1e-6,
            "undo restores regular y"
        );
        assert!(
            (master_point(&app, 1).x - bold_before.x).abs() < 1e-6,
            "undo restores bold x"
        );
        assert!(
            (master_point(&app, 1).y - bold_before.y).abs() < 1e-6,
            "undo restores bold y"
        );
        let session_reverted = app
            .session
            .current_layer()
            .expect("reverted off-master session")
            .contours()
            .next()
            .expect("contour")
            .points()
            .next()
            .expect("point 0")
            .position();
        assert!(
            (session_reverted.x - interp_before.x).abs() < 1e-6,
            "undo re-seeds session x to pre-edit midpoint"
        );
        assert!(
            (session_reverted.y - interp_before.y).abs() < 1e-6,
            "undo re-seeds session y to pre-edit midpoint"
        );

        // Asymmetric wght=475 (75/25 weights -> factors [1.2, 0.4]).
        app.set_axis(0, 475.0);
        let loc_475 = app.normalized_preview_location();
        let interp_475_before = app
            .font
            .project
            .interpolated_contours_at("A", &loc_475)
            .expect("interpolates")[0][0]
            .position;
        let mut session = (*app.session).clone();
        let p0 = session.point_id_at(0, 0).expect("point 0 id");
        session.selection = HashSet::from([p0]);
        session.begin_point_drag();
        assert!(
            session.drag_points_to((20.0, -10.0), false),
            "dragging point 0 at wght=475 mutates draft"
        );
        session.end_point_drag();
        assert_eq!(
            app.sync_session_from(&mut session),
            SessionSyncOutcome::Changed,
            "asymmetric distributed edit commits cleanly"
        );
        assert!(
            ((master_point(&app, 0).x - regular_before.x) - 24.0).abs() < 1e-6,
            "regular x shifts by 20 * 1.2 = 24"
        );
        assert!(
            ((master_point(&app, 0).y - regular_before.y) + 12.0).abs() < 1e-6,
            "regular y shifts by -10 * 1.2 = -12"
        );
        assert!(
            ((master_point(&app, 1).x - bold_before.x) - 8.0).abs() < 1e-6,
            "bold x shifts by 20 * 0.4 = 8"
        );
        assert!(
            ((master_point(&app, 1).y - bold_before.y) + 4.0).abs() < 1e-6,
            "bold y shifts by -10 * 0.4 = -4"
        );
        let interp_475_after = app
            .font
            .project
            .interpolated_contours_at("A", &loc_475)
            .expect("interpolates")[0][0]
            .position;
        assert!(
            ((interp_475_after.x - interp_475_before.x) - 20.0).abs() < 1e-6,
            "asymmetric interpolated x shifts by exact 20"
        );
        assert!(
            ((interp_475_after.y - interp_475_before.y) + 10.0).abs() < 1e-6,
            "asymmetric interpolated y shifts by exact -10"
        );

        app.dispatch(AppAction::Undo);
        assert!(
            (master_point(&app, 0).x - regular_before.x).abs() < 1e-6,
            "asymmetric undo restores regular"
        );
        assert!(
            (master_point(&app, 1).x - bold_before.x).abs() < 1e-6,
            "asymmetric undo restores bold"
        );
    }

    #[test]
    fn off_master_auto_brace_creates_brace_layer_with_edit_on_drag() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).expect("core designspace opens");
        app.open_glyph(app.font.index_of("A").expect("glyph A exists"));

        let master_point = |app: &Workspace, source_index: usize| {
            let source_id = app.font.project.source_id(source_index).expect("source");
            let layer = app
                .font
                .project
                .document_source(source_id)
                .expect("source view")
                .default_layer();
            app.font
                .project
                .document_layer("A", &layer)
                .expect("glyph layer")
                .contours()
                .next()
                .expect("contour")
                .points()
                .next()
                .expect("point 0")
                .position()
        };
        let regular_before = master_point(&app, 0);
        let bold_before = master_point(&app, 1);

        app.set_axis(0, 550.0);
        app.set_off_master_edit_mode(OffMasterEditMode::AutoBrace);
        assert!(
            app.off_master_editable(),
            "auto-brace mode enables off-master editing"
        );
        assert!(
            app.glyph_brace_layers().is_empty(),
            "no brace layers exist before dragging"
        );

        let mut session = (*app.session).clone();
        let p0 = session.point_id_at(0, 0).expect("point 0 id");
        session.selection = HashSet::from([p0]);
        session.begin_point_drag();
        assert!(
            session.drag_points_to((20.0, -10.0), false),
            "dragging point 0 in auto-brace mutates draft"
        );
        session.end_point_drag();
        assert_eq!(
            app.sync_session_from(&mut session),
            SessionSyncOutcome::Changed,
            "auto-brace edit commits cleanly"
        );
        app.finish_open_glyph_refresh();

        assert!(app.on_active_brace_layer(), "note: {}", app.note);
        assert_eq!(
            app.glyph_brace_layers().len(),
            1,
            "auto-brace registers one brace layer"
        );
        let address = app
            .session
            .canonical_address()
            .expect("brace address")
            .clone();
        assert_eq!(
            address.layer.name, "{wght=550}",
            "auto-brace names layer from preview coordinates"
        );
        assert!(
            app.note.contains("Created brace layer {wght=550}"),
            "unexpected note: {}",
            app.note
        );
        let brace_point = app
            .session
            .current_layer()
            .expect("brace layer")
            .contours()
            .next()
            .expect("contour")
            .points()
            .next()
            .expect("point 0")
            .position();
        assert!((brace_point.x - 68.0).abs() < 1e-6, "got {brace_point:?}");
        assert!((brace_point.y + 10.0).abs() < 1e-6, "got {brace_point:?}");
        assert!(
            (master_point(&app, 0).x - regular_before.x).abs() < 1e-6,
            "auto-brace leaves regular master untouched"
        );
        assert!(
            (master_point(&app, 1).x - bold_before.x).abs() < 1e-6,
            "auto-brace leaves bold master untouched"
        );
    }
}
