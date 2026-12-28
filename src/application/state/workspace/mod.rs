// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The editor's state: the `Workspace` struct and the types it is made of.

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod notifications;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod watch;

use crate::application::command::choices::{Rail, ViewOptions};
use crate::application::controller::features::{chat, graph, local_ai, scripts, sketch, voice};
use crate::application::controller::session::Session;
use crate::application::design::{controls::icon_button::CommandHintOwner, theme::Palette};
use crate::application::services::{dialogs, export, script_jobs};
use crate::application::state::font_model::FontModel;
use crate::application::views::modes::glyph_grid::Cell;
use runebender::GlyphCategory;
use runebender::analysis::google_fonts::{QaProfile, QaReport, Severity};
use runebender::font::PreviewContour;
use std::borrow::Cow;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sort {
    Name,
    Unicode,
    GlyphOrder,
}

type QaResult = Result<QaReport, String>;

/// The profile and glyphset captured when a QA check starts.
#[derive(Clone, Copy, Default)]
pub(crate) struct QaSettings {
    pub(crate) profile: QaProfile,
    pub(crate) glyphset: Option<&'static str>,
}

/// Which findings the open QA panel displays.
#[allow(
    dead_code,
    reason = "retained while the Google Fonts QA panel is relocated in the inspector"
)]
pub(crate) struct QaFilter(Vec<Severity>);

impl Default for QaFilter {
    fn default() -> Self {
        Self(vec![Severity::Error, Severity::Fail, Severity::Warn])
    }
}

#[allow(
    dead_code,
    reason = "retained while the Google Fonts QA panel is relocated in the inspector"
)]
impl QaFilter {
    pub(crate) fn matches(&self, severity: Severity) -> bool {
        self.0.contains(&severity)
    }

    pub(crate) fn toggle_severity(&mut self, severity: Severity) {
        if let Some(index) = self.0.iter().position(|&shown| shown == severity) {
            self.0.swap_remove(index);
        } else {
            self.0.push(severity);
        }
    }
}

/// An editor revision and the result slot owned by its QA worker.
#[derive(Clone)]
pub(crate) struct QaJob {
    pub(crate) revision: u64,
    pub(crate) settings: QaSettings,
    pub(crate) finished: Arc<std::sync::Mutex<Option<QaResult>>>,
}

/// The completed report and the settings it checked.
pub(crate) struct QaCompletion {
    pub(crate) revision: u64,
    pub(crate) settings: QaSettings,
    pub(crate) result: QaResult,
}

/// QA state belonging to one open document.
#[derive(Default)]
#[allow(
    dead_code,
    reason = "retained while the Google Fonts QA panel is relocated in the inspector"
)]
pub(crate) struct QaState {
    pub(crate) settings: QaSettings,
    pub(crate) filter: QaFilter,
    pub(crate) expanded_finding: Option<usize>,
    pub(crate) pending: Option<QaJob>,
    pub(crate) report: Option<QaCompletion>,
    #[cfg(unix)]
    pub(crate) live_history: runebender::automation::live::LiveQa,
}

impl QaState {
    pub(crate) fn publish(&mut self, revision: u64, settings: QaSettings, result: QaResult) {
        self.report = Some(QaCompletion {
            revision,
            settings,
            result,
        });
        self.expanded_finding = None;
    }
}

/// The active sidebar selection: a category chip, a language group, or a
/// builtin or Google Fonts coverage filter.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Sel {
    Category(GlyphCategory),
    /// A row under a category: the subfilter's id.
    Subfilter(GlyphCategory, &'static str),
    Language(usize),
    /// A row under a language group: the group and its filter index.
    LanguageFilter(usize, usize),
    Filter(usize),
}

pub(crate) struct InstanceGeometry {
    pub(crate) outline: Arc<kurbo::BezPath>,
    pub(crate) contours: Vec<PreviewContour>,
}

/// One interpolated preview outline and the inputs that made it.
pub(crate) struct InterpPreview {
    pub(crate) glyph: String,
    pub(crate) axis_values: Vec<u64>,
    pub(crate) revision: u64,
    pub(crate) geometry: Option<Arc<InstanceGeometry>>,
}

/// Every input of `Workspace::filtered_cells`.
#[derive(Clone)]
pub(crate) struct FilteredKey {
    /// The unfiltered cells; held so that the pointer cannot be reused by a later list.
    pub(crate) cells: Arc<Vec<Cell>>,
    pub(crate) revision: u64,
    pub(crate) filter: String,
    pub(crate) sel: Sel,
    pub(crate) sort: Sort,
    pub(crate) regex: bool,
    pub(crate) mode: u8,
    pub(crate) case: bool,
    pub(crate) specimen_pin: Option<(usize, usize)>,
}

impl FilteredKey {
    /// Equal inputs, with the cell list compared by identity and not by content.
    pub(crate) fn cells_are(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cells, &other.cells)
            && self.revision == other.revision
            && self.filter == other.filter
            && self.sel == other.sel
            && self.sort == other.sort
            && self.regex == other.regex
            && self.mode == other.mode
            && self.case == other.case
            && self.specimen_pin == other.specimen_pin
    }
}

/// One bounded, session-only UI command receipt for live diagnostics.
#[derive(serde::Serialize)]
pub(crate) struct UiActionRecord {
    pub(crate) sequence: u64,
    pub(crate) surface: &'static str,
    pub(crate) action: String,
    pub(crate) message: Option<String>,
    pub(crate) message_changed: bool,
    pub(crate) document_revision_before: u64,
    pub(crate) document_revision_after: u64,
}

pub(crate) use crate::application::command::choices::Tool;

/// Where an ordinary Undo may reach a canonical multi-layer history group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DocumentGroupScope {
    /// Agent edits follow the glyph and source which they changed.
    Contextual,
    /// Whole-font commands remain reachable from any active glyph or source.
    Document,
}

/// View-only state associated with a retained Project transaction.
#[derive(Clone, Copy, Debug)]
pub(crate) enum HistoryView {
    /// Stable component selection before and after a canvas action.
    Selection(
        Option<runebender::font::ComponentId>,
        Option<runebender::font::ComponentId>,
    ),
    /// An agent action is offered in the editing context of the addressed glyphs.
    Contextual,
}

/// One exact live request that the editor can authorize for a bounded time.
#[cfg(unix)]
pub(crate) struct PendingLiveApproval {
    pub(crate) call: runebender::automation::agent::ToolCall,
    pub(crate) details: String,
    pub(crate) revision: u64,
    pub(crate) expires: std::time::Instant,
    pub(crate) approved: bool,
}

/// Live external AI client currently connected to this document over MCP or the live socket.
#[cfg(unix)]
#[derive(Clone, Debug)]
pub(crate) struct ConnectedAiSession {
    pub(crate) client_name: String,
    pub(crate) client_version: Option<String>,
    pub(crate) last_activity: std::time::Instant,
    pub(crate) last_tool: Option<String>,
    pub(crate) last_mutating_activity: Option<std::time::Instant>,
}

#[cfg(unix)]
impl ConnectedAiSession {
    /// True while a mutating live tool ran within the last three seconds.
    pub(crate) fn is_recently_working(&self) -> bool {
        self.last_mutating_activity
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(3))
    }
}

/// Detected local MCP client configuration state for this Runebender binary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AiClientInstallStatus {
    pub(crate) configured_clients: Vec<&'static str>,
    pub(crate) antigravity_plugin_current: bool,
    pub(crate) has_stale_binary_path: bool,
}

/// A decoded raster specimen image kept for the Specimen Theater canvas.
#[derive(Clone)]
pub(crate) struct SpecimenPreviewImage(pub(crate) masonry::peniko::ImageData);

impl std::fmt::Debug for SpecimenPreviewImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpecimenPreviewImage")
            .field("width", &self.0.width)
            .field("height", &self.0.height)
            .finish()
    }
}

/// A raster specimen image dropped onto the Welcome screen or Glyph Grid.
/// Curve-mode preference shown in the Specimen panel and exposed to AI clients.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SpecimenTraceMode {
    /// Let the AI client visually classify the specimen (`default` vs. `smooth`) in Stage 1.
    #[default]
    Auto,
    /// Regular `img2bez` mode: corners, straight lines, and curves as detected.
    Regular,
    /// Smooth-only `img2bez` mode: all on-curve points smooth, all segments cubic curves.
    Smooth,
}

impl SpecimenTraceMode {
    /// Wire value surfaced in `editor_context` and `trace_image_proposal`.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Regular => "default",
            Self::Smooth => "smooth",
        }
    }

    /// Short human label for the Specimen panel and copied prompts.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Regular => "Regular",
            Self::Smooth => "Smooth",
        }
    }

    /// Index into the 3-way segmented control (`Auto`, `Regular`, `Smooth`).
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Auto => 0,
            Self::Regular => 1,
            Self::Smooth => 2,
        }
    }

    /// Construct from the segmented control index.
    pub(crate) const fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Regular,
            2 => Self::Smooth,
            _ => Self::Auto,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DroppedSpecimen {
    pub(crate) path: std::path::PathBuf,
    pub(crate) width_px: u32,
    pub(crate) height_px: u32,
    pub(crate) sha256: String,
    pub(crate) preview_image: Option<SpecimenPreviewImage>,
}

impl PartialEq for DroppedSpecimen {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.width_px == other.width_px
            && self.height_px == other.height_px
            && self.sha256 == other.sha256
    }
}

impl Eq for DroppedSpecimen {}

/// A decoded glyph layer underlay crop and its transform into font units.
#[derive(Clone)]
pub(crate) struct PlacedTileImage {
    pub(crate) data: masonry::peniko::ImageData,
    pub(crate) to_glyph: kurbo::Affine,
}

/// Live zoomed glyph spotlight shown alongside the specimen plate in the Glyph Grid.
#[derive(Clone)]
pub(crate) struct SpecimenSpotlight {
    pub(crate) glyph_index: usize,
    pub(crate) name: Arc<str>,
    pub(crate) codepoint: Option<char>,
    pub(crate) outline: Arc<kurbo::BezPath>,
    pub(crate) advance: f64,
    pub(crate) point_count: usize,
    pub(crate) contour_count: usize,
    pub(crate) underlay: Option<PlacedTileImage>,
    pub(crate) ascender: f64,
    pub(crate) cap_height: f64,
    pub(crate) x_height: f64,
    pub(crate) descender: f64,
    pub(crate) upm: f64,
}

/// One glyph sort laid out in the live typewriter preview strip.
#[derive(Clone)]
pub(crate) struct SpecimenPreviewGlyph {
    pub(crate) outline: Arc<kurbo::BezPath>,
    pub(crate) advance: f64,
    pub(crate) is_spotlight: bool,
}

/// Immutable snapshot consumed by `GridWidget` to paint the Specimen Theater stage.
#[derive(Clone)]
pub(crate) struct SpecimenTheater {
    pub(crate) file_name: Arc<str>,
    pub(crate) phase: SpecimenPhase,
    pub(crate) stage_text: Arc<str>,
    pub(crate) progress_fraction: f64,
    pub(crate) displayed_count: usize,
    pub(crate) expected_total: usize,
    pub(crate) image: Option<masonry::peniko::ImageData>,
    pub(crate) image_width_px: u32,
    pub(crate) image_height_px: u32,
    pub(crate) scan_summary: Option<runebender::formats::image_trace::SpecimenScanSummary>,
    pub(crate) spotlight: Option<SpecimenSpotlight>,
    pub(crate) preview_glyphs: Vec<SpecimenPreviewGlyph>,
    pub(crate) preview_upm: f64,
    pub(crate) preview_ascender: f64,
    pub(crate) preview_descender: f64,
    pub(crate) recent_indices: std::collections::HashSet<usize>,
    pub(crate) cell_underlays: std::collections::HashMap<usize, PlacedTileImage>,
}

#[derive(Clone, PartialEq, Eq)]
struct SpecimenTheaterCacheKey {
    revision: u64,
    palette_id: &'static str,
    selected: Option<usize>,
    phase: SpecimenPhase,
    stage_text: String,
    displayed_count: usize,
    expected_total: usize,
    current_glyph: Option<String>,
    recent_len: usize,
    scan_boxes: usize,
    creep_bits: u32,
    specimen_sha: Option<String>,
}

/// Lifecycle phase of a live specimen-to-font build in the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpecimenPhase {
    Scanning,
    Ready,
    Streaming,
    Complete,
}

#[cfg(not(target_arch = "wasm32"))]
type PendingSpecimenScan = Arc<
    std::sync::Mutex<Option<Result<runebender::formats::image_trace::SpecimenScanSummary, String>>>,
>;

/// Live progress, background pre-scan summary, and grid-spotlight queue for specimen intake.
pub(crate) struct SpecimenIntake {
    pub(crate) phase: SpecimenPhase,
    pub(crate) stage_text: String,
    pub(crate) scan_summary: Option<runebender::formats::image_trace::SpecimenScanSummary>,
    #[cfg(not(target_arch = "wasm32"))]
    scan_result: Option<PendingSpecimenScan>,
    pub(crate) scan_tick: u8,
    pub(crate) expected_total: usize,
    explicit_expected_total: bool,
    pub(crate) populated_all: std::collections::BTreeSet<String>,
    displayed_glyphs: std::collections::BTreeSet<String>,
    pub(crate) displayed_count: usize,
    pub(crate) spotlight_queue: std::collections::VecDeque<String>,
    pub(crate) recent_glyphs: std::collections::VecDeque<String>,
    pub(crate) current_glyph: Option<String>,
    pub(crate) live_sample_chars: String,
    pub(crate) creep_bonus: f32,
    creep_ticks: u8,
    pending_complete: bool,
    theater_cache: std::cell::RefCell<Option<(SpecimenTheaterCacheKey, Arc<SpecimenTheater>)>>,
}

impl SpecimenIntake {
    pub(crate) fn scanning() -> Self {
        Self {
            phase: SpecimenPhase::Scanning,
            stage_text: "Reading specimen raster\u{2026}".into(),
            scan_summary: None,
            #[cfg(not(target_arch = "wasm32"))]
            scan_result: None,
            scan_tick: 0,
            expected_total: 26,
            explicit_expected_total: false,
            populated_all: std::collections::BTreeSet::new(),
            displayed_glyphs: std::collections::BTreeSet::new(),
            displayed_count: 0,
            spotlight_queue: std::collections::VecDeque::new(),
            recent_glyphs: std::collections::VecDeque::new(),
            current_glyph: None,
            live_sample_chars: String::new(),
            creep_bonus: 0.0,
            creep_ticks: 0,
            pending_complete: false,
            theater_cache: std::cell::RefCell::new(None),
        }
    }

    pub(crate) fn streaming() -> Self {
        Self {
            phase: SpecimenPhase::Streaming,
            stage_text: "Building glyphs live\u{2026}".into(),
            ..Self::scanning()
        }
    }

    /// Progress fraction (`0.0..=1.0`) for the live specimen status bar.
    pub(crate) fn progress_fraction(&self) -> f64 {
        match self.phase {
            SpecimenPhase::Scanning => match self.scan_tick {
                0 => 0.18,
                1 => 0.52,
                _ => 0.85,
            },
            SpecimenPhase::Ready => 0.0,
            SpecimenPhase::Streaming => {
                let denom = self.expected_total.max(self.displayed_count).max(1) as f64;
                let base = self.displayed_count as f64 / denom;
                (base + f64::from(self.creep_bonus)).clamp(0.02, 0.94)
            }
            SpecimenPhase::Complete => 1.0,
        }
    }
}

/// Uncommitted field values and selection bounds shown in the inspector.
pub(crate) struct InspectorDrafts {
    pub(crate) layer_name_buf: String,
    pub(crate) advance_buf: String,
    pub(crate) lsb_buf: String,
    pub(crate) rsb_buf: String,
    pub(crate) v_advance_buf: String,
    pub(crate) v_origin_buf: String,
    pub(crate) name_buf: String,
    /// The label panel's text while it is typed, with the glyph and sample it belongs to.
    pub(crate) label_buf: Option<(String, usize, String)>,
    /// The image panel's height and lower-edge fields while they are typed.
    pub(crate) image_height_buf: Option<String>,
    pub(crate) image_x_buf: Option<String>,
    pub(crate) image_y_buf: Option<String>,
    /// The trace threshold as typed; empty means automatic.
    pub(crate) trace_threshold_buf: String,
    pub(crate) unicode_buf: String,
    /// Kerning group names for the open glyph, left side then right.
    pub(crate) kern1_buf: String,
    pub(crate) kern2_buf: String,
    /// A glyph name to show behind the drawing, empty for none.
    pub(crate) reference_buf: String,
    /// Base glyph typed in the Shapes panel when adding a component.
    pub(crate) component_base_buf: String,
    /// Uncommitted inspector text for the selected anchor.
    pub(crate) anchor_name_draft: Option<(runebender::font::AnchorId, String)>,
    /// Uncommitted production name text, keyed by glyph name and document revision.
    pub(crate) production_name_draft: Option<(String, u64, String)>,
    /// Reference corner for the Coordinates fields (the 9-point picker).
    pub(crate) coord_quadrant: runebender::outline::path::Quadrant,
    /// The unrounded selection bounds used to populate the Coordinates inspector.
    pub(crate) coord_bounds: Option<kurbo::Rect>,
    pub(crate) coord_x_buf: String,
    pub(crate) coord_y_buf: String,
    pub(crate) coord_w_buf: String,
    pub(crate) coord_h_buf: String,
    /// Typed parameters shared by the Transformations fields and Filter menu.
    pub(crate) rotate_deg_buf: String,
    pub(crate) scale_pct_buf: String,
    pub(crate) slant_buf: String,
    /// Width in font units for expanding selected contours into strokes.
    pub(crate) stroke_buf: String,
    pub(crate) offset_buf: String,
    pub(crate) extrude_buf: String,
    pub(crate) roughen_buf: String,
    pub(crate) roughen_seed: u64,
    /// The Kerning section's fields: filter, pagination, then the pair being
    /// edited.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) kern_filter_buf: String,
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) kern_exceptions_only: bool,
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) kern_page: usize,
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) kern_first_buf: String,
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) kern_second_buf: String,
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) kern_value_buf: String,
    /// Active pair index in the kerning queue workflow.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) kerning_queue_index: usize,
    /// Latest kerning audit summary or note shown in the Kerning section.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) kerning_audit_note: Option<String>,
    /// The Groups section's name, filter, pagination, and expanded-group state.
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) group_name_buf: String,
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) group_filter_buf: String,
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) group_page: usize,
    #[allow(
        dead_code,
        reason = "retained while Kerning and Groups sections are reorganized in the inspector"
    )]
    pub(crate) expanded_groups: std::collections::BTreeSet<String>,
    /// The editable `features.fea` draft for the active master.
    pub(crate) features_buf: String,
    /// Whether `features_buf` differs from the active master's applied text.
    pub(crate) features_edited: bool,
    /// What the Features section last did.
    pub(crate) features_status: Option<String>,
    /// Structured diagnostics from the most recent feature check or apply.
    pub(crate) features_diagnostics: Vec<runebender::text::feature_diagnostics::FeatureDiagnostic>,
    /// Uncommitted Font Info & Advanced metric field drafts for the active master.
    pub(crate) font_info: FontInfoDrafts,
    /// Uncommitted Designspace authoring drafts (masters, instances, avar maps, bracket rules).
    pub(crate) designspace: DesignspaceDrafts,
    /// Uncommitted local smart-component axis fields in the Layers panel.
    pub(crate) smart_axis: SmartAxisDrafts,
    /// Latest cross-source family & STAT check report for a `gftools` family.
    pub(crate) family_check: Option<runebender::analysis::family_check::FamilyCheckReport>,
    /// Failure message if loading sibling sources for a family check failed.
    pub(crate) family_check_error: Option<String>,
}

/// Uncommitted drafts for declaring a smart/variable component axis on the open glyph.
#[derive(Clone, Debug, Default)]
pub(crate) struct SmartAxisDrafts {
    pub(crate) name_buf: String,
    pub(crate) min_buf: String,
    pub(crate) max_buf: String,
}

/// How canvas edits behave when axis sliders sit between masters without a brace layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OffMasterEditMode {
    /// Preview the interpolated outline as read-only until a brace layer or master is added.
    #[default]
    ReadOnly,
    /// Create a brace layer at the preview coordinate on the first off-master edit.
    AutoBrace,
    /// Distribute off-master edits proportionally across all contributing masters.
    DistributeToMasters,
}

/// Uncommitted drafts for the Designspace authoring inspector section.
#[derive(Clone, Debug, Default)]
pub(crate) struct DesignspaceDrafts {
    pub(crate) master_name_buf: String,
    pub(crate) instance_name_buf: String,
    pub(crate) axis_map_axis: usize,
    pub(crate) axis_map_buf: String,
    pub(crate) cross_axis_input_buf: String,
    pub(crate) cross_axis_output_buf: String,
    pub(crate) rule_from_buf: String,
    pub(crate) rule_to_buf: String,
    pub(crate) rule_min_buf: String,
    pub(crate) rule_max_buf: String,
}

/// Editable fields exposed by the Font Info and Advanced inspector sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FontInfoField {
    FamilyName,
    StyleName,
    Upm,
    ItalicAngle,
    Ascender,
    Descender,
    XHeight,
    CapHeight,
    TypoAsc,
    TypoDesc,
    HheaAsc,
    HheaDesc,
    WinAsc,
    WinDesc,
    VheaAsc,
    VheaDesc,
    VheaGap,
    BlueValues,
    OtherBlues,
    StemSnapH,
    StemSnapV,
    WeightClass,
    WidthClass,
    VendorId,
    Copyright,
    License,
    LicenseUrl,
    Designer,
    DesignerUrl,
    Manufacturer,
    Version,
    Description,
}

/// Uncommitted text buffers for the active master's Font Info and Advanced metrics.
#[derive(Clone, Default)]
pub(crate) struct FontInfoDrafts {
    pub(crate) family_name: String,
    pub(crate) style_name: String,
    pub(crate) upm: String,
    pub(crate) italic_angle: String,
    pub(crate) ascender: String,
    pub(crate) descender: String,
    pub(crate) x_height: String,
    pub(crate) cap_height: String,
    pub(crate) typo_asc: String,
    pub(crate) typo_desc: String,
    pub(crate) hhea_asc: String,
    pub(crate) hhea_desc: String,
    pub(crate) win_asc: String,
    pub(crate) win_desc: String,
    pub(crate) vhea_asc: String,
    pub(crate) vhea_desc: String,
    pub(crate) vhea_gap: String,
    pub(crate) blue_values: String,
    pub(crate) other_blues: String,
    pub(crate) stem_snap_h: String,
    pub(crate) stem_snap_v: String,
    pub(crate) weight_class: String,
    pub(crate) width_class: String,
    pub(crate) vendor_id: String,
    pub(crate) use_typo_metrics: bool,
    pub(crate) copyright: String,
    pub(crate) license: String,
    pub(crate) license_url: String,
    pub(crate) designer: String,
    pub(crate) designer_url: String,
    pub(crate) manufacturer: String,
    pub(crate) version: String,
    pub(crate) description: String,
}

impl FontInfoDrafts {
    pub(crate) fn from_info(info: &runebender::font::model::font_info::CanonicalFontInfo) -> Self {
        let fmt_f64 = |v: Option<f64>| {
            v.map(|n| {
                if (n - n.round()).abs() < 1e-6 {
                    format!("{}", n.round() as i64)
                } else {
                    format!("{n:.2}")
                }
            })
            .unwrap_or_default()
        };
        let fmt_i32 = |v: Option<i32>| v.map(|n| n.to_string()).unwrap_or_default();
        let fmt_u32 = |v: Option<u32>| v.map(|n| n.to_string()).unwrap_or_default();
        let fmt_vec = |v: &Option<Vec<f64>>| {
            v.as_ref()
                .map(|items| {
                    items
                        .iter()
                        .map(|&n| {
                            if (n - n.round()).abs() < 1e-6 {
                                format!("{}", n.round() as i64)
                            } else {
                                format!("{n:.2}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default()
        };
        let version = match (info.version_major, info.version_minor) {
            (Some(major), Some(minor)) => format!("{major}.{minor}"),
            (Some(major), None) => format!("{major}.0"),
            (None, Some(minor)) => format!("0.{minor}"),
            (None, None) => String::new(),
        };
        Self {
            family_name: info.names.family_name.clone().unwrap_or_default(),
            style_name: info.names.style_name.clone().unwrap_or_default(),
            upm: fmt_f64(info.metrics.units_per_em),
            italic_angle: fmt_f64(info.metrics.italic_angle),
            ascender: fmt_f64(info.metrics.ascender),
            descender: fmt_f64(info.metrics.descender),
            x_height: fmt_f64(info.metrics.x_height),
            cap_height: fmt_f64(info.metrics.cap_height),
            typo_asc: fmt_i32(info.open_type_metrics.typo_ascender),
            typo_desc: fmt_i32(info.open_type_metrics.typo_descender),
            hhea_asc: fmt_i32(info.open_type_metrics.hhea_ascender),
            hhea_desc: fmt_i32(info.open_type_metrics.hhea_descender),
            win_asc: fmt_u32(info.open_type_metrics.win_ascent),
            win_desc: fmt_u32(info.open_type_metrics.win_descent),
            vhea_asc: fmt_i32(info.open_type_metrics.vhea_ascender),
            vhea_desc: fmt_i32(info.open_type_metrics.vhea_descender),
            vhea_gap: fmt_i32(info.open_type_metrics.vhea_line_gap),
            blue_values: fmt_vec(&info.metrics.postscript_blue_values),
            other_blues: fmt_vec(&info.metrics.postscript_other_blues),
            stem_snap_h: fmt_vec(&info.metrics.postscript_stem_snap_h),
            stem_snap_v: fmt_vec(&info.metrics.postscript_stem_snap_v),
            weight_class: fmt_u32(info.open_type.weight_class),
            width_class: info
                .open_type
                .width_class
                .map(|width| (width as u8).to_string())
                .unwrap_or_default(),
            vendor_id: info.open_type.vendor_id.clone().unwrap_or_default(),
            use_typo_metrics: info
                .open_type
                .fs_selection
                .as_ref()
                .is_some_and(|bits| bits.contains(&7)),
            copyright: info.names.copyright.clone().unwrap_or_default(),
            license: info.names.license.clone().unwrap_or_default(),
            license_url: info.names.license_url.clone().unwrap_or_default(),
            designer: info.names.designer.clone().unwrap_or_default(),
            designer_url: info.names.designer_url.clone().unwrap_or_default(),
            manufacturer: info.names.manufacturer.clone().unwrap_or_default(),
            version,
            description: info.names.description.clone().unwrap_or_default(),
        }
    }
}

/// Anchored Missing Glyphs popover state for one sidebar coverage row.
#[derive(Clone)]
pub(crate) struct MissingGlyphPopover {
    /// Sidebar coverage row (`Sel::LanguageFilter` or `Sel::Filter`) that opened the popover.
    pub(crate) selection: Sel,
    /// Window-space anchor point at the right-center edge of the clicked coverage badge.
    pub(crate) anchor: kurbo::Point,
    /// Glyph names currently selected for generation.
    pub(crate) selected: std::collections::HashSet<String>,
    /// Last-clicked row index for Shift-click range selection.
    pub(crate) anchor_index: Option<usize>,
}

/// Sidebar search, category selection and cached grid results.
pub(crate) struct FilterState {
    /// Open Missing Glyphs popover, if any.
    pub(crate) missing_review: Option<MissingGlyphPopover>,
    /// The last result of `filtered_cells` with the inputs that made it.
    /// The grid compares its cells by pointer, so the same inputs must give the same `Arc`.
    pub(crate) filtered: std::cell::RefCell<Option<(FilteredKey, Arc<Vec<Cell>>)>>,
    pub(crate) filter: String,
    pub(crate) sel: Sel,
    pub(crate) sort: Sort,
    /// Categories whose subfilter rows are open, by display name,
    /// since the category type carries no hash.
    pub(crate) expanded_categories: std::collections::HashSet<&'static str>,
    /// Language groups whose filter rows are open.
    pub(crate) expanded_scripts: std::collections::HashSet<usize>,
    /// Treat the search as a regular expression.
    pub(crate) search_regex: bool,
    /// Compiled patterns for glyph names and hexadecimal Unicode values.
    pub(crate) search_re: Option<(regex::Regex, regex::Regex)>,
    /// Search scope: 0 name and unicode, 1 name only, 2 unicode only.
    pub(crate) search_mode: u8,
    /// Case-sensitive search.
    pub(crate) search_case: bool,
}

/// Proof content, presentation settings and retained rendering data.
pub(crate) struct PreviewState {
    /// Temporary visual boundary and snapped displacement during a text-tool kern drag.
    pub(crate) proof_drag_gap: Option<(usize, f64)>,
    /// Text rendered in the proof strip; empty shows the current glyph.
    pub(crate) preview_text: String,
    /// Gaussian blur radius for the proof strip in logical pixels.
    pub(crate) preview_blur: f64,
    /// Whether the proof strip is visible below the edit canvas.
    pub(crate) preview_visible: bool,
    /// Reverse the proof foreground and background contrast.
    pub(crate) preview_invert: bool,
    /// Show the proof view in the edit area instead of the canvas: the glyph
    /// and the proposal waiting for it, as drawings and in running text.
    pub(crate) proof_view: bool,
    /// The proof samples of the project of the font: the defaults and its sample file.
    pub(crate) proof_samples: crate::application::services::proof_samples::ProofSamples,
    /// The key of the sample of the Proof section; `None` is the first sample of the glyph.
    pub(crate) panel_sample: Option<String>,
    /// The em size of the Proof section's sample, in pixels.
    pub(crate) panel_proof_size: f64,
    /// Lay out East Asian proof samples in vertical columns.
    pub(crate) panel_vertical: bool,
    /// What the proof strip shows for a neural source: the outline, or the labeled pieces.
    pub(crate) preview_view: crate::application::state::pieces::PreviewView,
}

/// Pending document work and results shown by the editor.
pub(crate) struct BackgroundJobs {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) file_job: Option<PendingWorkspaceIo>,
    /// A font build running outside the UI thread.
    pub(crate) export_job: Option<export::ExportJob>,
    /// The current editor revision's Google Fonts preparation job and report.
    pub(crate) qa: QaState,
    /// The one native recipe queue shared by Scripts and Graph.
    pub(crate) script_jobs: Option<script_jobs::ScriptJobQueue>,
}

/// Document-local state for sketch, training, chat and voice tools.
pub(crate) struct AiToolsState {
    /// Installed local sketch models presented by the Brush inspector.
    pub(crate) sketch_models: Vec<crate::application::state::local_models::ModelEntry>,
    /// Explicit model choice for new Virtua draft requests.
    pub(crate) sketch_selected_model: String,
    /// Session-only classifier-free letter identity strength, zero through 1.5.
    pub(crate) sketch_identity: f64,
    /// Retained native brush trace handle and its visible guarded status.
    pub(crate) sketch_trace: Option<sketch::SketchTraceUi>,
    /// Training a neural font from the open source: the run, its status, the versions.
    pub(crate) train: crate::application::services::train::TrainState,
    /// The Local AI panel: models, tasks, a run, proposals.
    pub(crate) ai: local_ai::LocalAiState,
    /// The local AI shapes tool: its models, the box in hand, and training.
    pub(crate) shapes: crate::application::controller::features::ai_shapes::AiShapesState,
    /// Local chat transcript, model choice, and current process.
    pub(crate) chat: chat::ChatState,
    /// Spoken requests for the Chat panel.
    pub(crate) voice: voice::VoiceState,
    /// Detected local MCP client configuration status for this binary.
    pub(crate) ai_clients: AiClientInstallStatus,
}

/// Lock-free record of the filtered cell index range currently painted by the glyph grid.
#[derive(Default)]
pub(crate) struct VisibleCellsHint {
    start: std::sync::atomic::AtomicUsize,
    end: std::sync::atomic::AtomicUsize,
}

impl VisibleCellsHint {
    pub(crate) fn set(&self, start: usize, end: usize) {
        self.start
            .store(start, std::sync::atomic::Ordering::Relaxed);
        self.end.store(end, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn get(&self) -> (usize, usize) {
        (
            self.start.load(std::sync::atomic::Ordering::Relaxed),
            self.end.load(std::sync::atomic::Ordering::Relaxed),
        )
    }
}

/// Coalesced preview-outline refresh state for axis drags and background catch-up.
#[derive(Default)]
pub(crate) struct AxisPreviewState {
    pub(crate) visible_hint: Arc<VisibleCellsHint>,
    /// When the last cell-outline pass ran on the UI thread.
    pub(crate) last_refresh: Option<web_time::Instant>,
    /// Large grids draw compiled outlines only as they enter the viewport.
    pub(crate) compiled: Option<Arc<GridPreview>>,
    /// True when `axis_values` changed since the last visible-cell outline pass.
    pub(crate) pending_visible: bool,
    /// Next cell index in `Workspace::cells` needing fallback interpolation for the current location.
    pub(crate) backfill_cursor: usize,
    /// Whether off-screen cells still need background catch-up for the current preview location.
    pub(crate) backfill_active: bool,
    /// Whether the current `cells` outlines were already upgraded from the compiled preview font.
    pub(crate) used_compiled: bool,
}

pub(crate) struct GridPreview {
    pub(crate) font: Arc<runebender::font::compiler::CompiledFont>,
    pub(crate) coords: Vec<f64>,
    pub(crate) revision: u64,
}

impl AxisPreviewState {
    pub(crate) fn reset(&mut self) {
        self.last_refresh = None;
        self.compiled = None;
        self.pending_visible = false;
        self.backfill_cursor = 0;
        self.backfill_active = false;
        self.used_compiled = false;
    }
}

pub(crate) struct Workspace {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) notifications: notifications::Notifications,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) disk_watch: watch::DiskWatch,
    /// Native full-screen windows do not need a traffic-light inset.
    pub(crate) fullscreen: bool,
    /// Identity of this particular in-memory document session. Reopening or
    /// reloading the same path creates a new session, so background work can
    /// never apply a result to a replacement document by accident.
    pub(crate) document_id: u64,
    /// The live document's private agent endpoint, serviced on the UI thread.
    #[cfg(unix)]
    pub(crate) live: Option<runebender::automation::live_socket::Server>,
    #[cfg(unix)]
    pub(crate) pending_live_approval: Option<PendingLiveApproval>,
    /// Live external AI client currently connected to this document over MCP.
    #[cfg(unix)]
    pub(crate) connected_ai: Option<ConnectedAiSession>,
    /// Bounded actor ledgers, bound lazily to the live endpoint's exact epoch.
    #[cfg(unix)]
    pub(crate) agent_sessions:
        std::collections::BTreeMap<String, runebender::automation::agent_session::AgentSession>,

    /// Bounded proof handles for this endpoint lifetime.
    #[cfg(unix)]
    pub(crate) proof_jobs: crate::application::services::live_proofs::LiveProofSession,

    pub(crate) font: FontModel,
    pub(crate) palette: Arc<Palette>,
    pub(crate) cells: Arc<Vec<Cell>>,
    /// The last interpolated preview outline with its inputs: glyph, axis values, revision.
    /// The canvas compares the outline by pointer, so the same inputs must give the same `Arc`.
    pub(crate) interp_preview_cache: std::cell::RefCell<Option<InterpPreview>>,
    pub(crate) mode: Mode,
    /// Active tab in the center-panel Font Info view.
    pub(crate) font_info_tab: FontInfoTab,
    pub(crate) selected: Option<usize>,
    pub(crate) multi_selected: Arc<std::collections::HashSet<usize>>,
    /// Presentation associated with stable history handles; Project owns replay and ordering.
    pub(crate) history_views:
        std::collections::BTreeMap<runebender::font::project::EditHistoryGroupId, HistoryView>,
    /// The grid's Detail view: cells carry their category and advance.
    pub(crate) detail: bool,
    /// The List view in place of the grid, from the bottom bar's box.
    pub(crate) list: bool,
    /// Which tab the editor's left rail is showing.
    pub(crate) rail: Rail,
    /// Whether the Masters section shows the spatial designspace map instead of the flat list.
    pub(crate) masters_map: bool,
    /// Which two designspace axes are mapped to X and Y in the Masters map when a font has 3+ axes.
    pub(crate) masters_map_axes: [usize; 2],
    /// Coalesced preview-outline refresh state for axis drags.
    pub(crate) axis_preview: AxisPreviewState,
    /// Writing direction for the text tool, or `None` for automatic.
    /// The chips that set it are in the title bar, which is why this is
    /// application state and not the buffer's.
    pub(crate) text_dir: Option<runebender::text::buffer::TextDirection>,
    /// Explicit OpenType feature overrides for text-tool and preview shaping.
    pub(crate) text_feature_overrides: std::collections::BTreeMap<String, bool>,
    /// Feature currently displayed by the Shaping inspector.
    pub(crate) panel_shape_feature: Option<String>,
    /// Optional shaping script and language selected in the preview controls.
    pub(crate) text_script: Option<String>,
    pub(crate) text_language: Option<String>,
    /// Whether the left column is folded away.
    pub(crate) left_collapsed: bool,
    /// Whether the right column is folded away.
    pub(crate) right_collapsed: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) export: export::ExportPanel,
    /// Sidebar groups that are folded shut, by title.
    pub(crate) collapsed: std::collections::HashSet<Cow<'static, str>>,
    // Editor session, when a glyph is open. This is the live one: the
    // active tab's copy is only written back when tabs change.
    pub(crate) session: Arc<Session>,
    /// One parked session per open tab, in strip order. Each carries its
    /// own selection, viewport and undo stack, and it tracks its glyph by
    /// name, so a rename or a master switch does not lose it.
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active_tab: usize,
    pub(crate) interpolation:
        crate::application::controller::features::interpolation::InterpolationState,
    pub(crate) tool: Tool,
    /// The persistent tool restored when a temporary Space-held pan ends.
    /// `None` distinguishes a selected Hand tool from the temporary override.
    pub(crate) tool_before_space_pan: Option<Tool>,
    /// Session-only brush raster; never serialized into the font.
    pub(crate) sketch: Arc<std::sync::Mutex<sketch::SketchLayer>>,
    /// The live edit canvas. Toolbar controls use this to transfer native
    /// keyboard/IME focus without making the view-owned text buffer `Send`.
    pub(crate) editor_focus: Arc<std::sync::Mutex<Option<masonry::core::WidgetId>>>,
    /// Coordinates hover and keyboard hints across this workspace's command controls.
    pub(crate) command_hint_owner: CommandHintOwner,
    pub(crate) modified: bool,
    /// This template has no user-chosen destination; first Save must use Save As.
    pub(crate) untitled: bool,
    /// Active font design standard (`Font.Garden` or `Google Fonts`).
    pub(crate) standard: runebender::font::standard::DesignStandard,
    /// Curve-mode preference for specimen builds (`Auto`, `Regular`, or `Smooth`).
    pub(crate) specimen_trace_mode: SpecimenTraceMode,
    /// A raster specimen dropped onto the Welcome screen or Glyph Grid for `specimen-to-font`.
    pub(crate) dropped_specimen: Option<DroppedSpecimen>,
    /// Live pre-scan, progress bar, and grid-spotlight cascade state for specimen builds.
    pub(crate) specimen_intake: Option<SpecimenIntake>,
    /// Source paths whose disk contents define the conflict baseline.
    pub(crate) source_roots: Vec<std::path::PathBuf>,
    /// Hash of the source tree at open or last successful save.
    pub(crate) source_fingerprint: u64,
    pub(crate) note: String,
    /// Recent menu/shortcut and shared panel-button receipts; never saved with the font.
    pub(crate) ui_actions: Vec<UiActionRecord>,
    pub(crate) ui_action_sequence: u64,
    /// Which analysis overlays the editor draws.
    pub(crate) view: ViewOptions,
    /// What the text tool starts with, from `RUNEBENDER_TEXT`.
    pub(crate) initial_text: String,
    /// Whether this tab owns an open text composition.
    ///
    /// This is deliberately independent of `tool`: the composed line remains
    /// on the canvas when Select or another outline tool is picked, so the
    /// active sort can be edited without losing its neighbours.
    pub(crate) has_text_session: bool,
    /// Grid cell size, driven by the bottom bar's zoom.
    pub(crate) cell_size: f64,
    /// Independent thumbnail size for the editor's navigation rail.
    pub(crate) rail_cell_size: f64,
    /// The placed picture of the open glyph, decoded once for the canvas.
    pub(crate) image_cache: Arc<
        std::sync::Mutex<Option<crate::application::controller::features::trace::DecodedImage>>,
    >,
    /// How the placed picture is shown: brightness, contrast, saturation and opacity.
    pub(crate) image_adjust: crate::application::controller::features::trace::ImageAdjust,
    /// How the placed picture is traced; the threshold comes from its own field.
    pub(crate) trace: runebender::formats::image_trace::PlacedTraceOptions,
    /// Copied contours. The system clipboard carries text, not outlines.
    pub(crate) clipboard: Vec<runebender::font::CopiedContour>,
    /// Draw the UFO background layer under the outline.
    pub(crate) show_background: bool,
    /// Ghost every attachable mark on the open glyph's anchors.
    pub(crate) show_mark_cloud: bool,
    /// Current axis location in user units, one per designspace axis.
    pub(crate) axis_values: Vec<f64>,
    /// Last widget-owned text proof selection, bound to its tab and source.
    pub(crate) text_proof_selection: Option<TextProofCapture>,
    /// Pinned drawing and explicit comparison preferences for the proof view.
    pub(crate) review: crate::application::controller::features::review::ReviewState,
    /// The labeled pieces of every sample, for the piece view.
    pub(crate) pieces: crate::application::state::pieces::PieceCache,
    /// The trained font's drawing, for the model view.
    pub(crate) model: crate::application::services::model::ModelState,
    /// Masters drawn as ghost outlines under the active one. The Layers
    /// section toggles these, one per thumbnail click.
    pub(crate) reference_layers: std::collections::HashSet<usize>,
    /// Glyph layers drawn as outlines behind the layer being edited: the eyes of the
    /// Layers panel.
    pub(crate) visible_layers:
        std::collections::BTreeSet<runebender::font::variable::GlyphLayerAddress>,
    /// Whether every non-active master is shown as a reference outline.
    pub(crate) show_all_masters: bool,
    /// When enabled, compatible point, anchor, and width edits on the active master mirror across
    /// all structurally compatible masters in one undoable edit.
    pub(crate) edit_all_masters: bool,
    /// How canvas edits behave when the sliders sit off-master without an active brace layer.
    pub(crate) off_master_edit_mode: OffMasterEditMode,
    /// Show a realtime 7-step interpolated progression strip across the primary axis in the bottom
    /// preview strip during ordinary drawing.
    pub(crate) live_instance_strip: bool,
    /// Current built-in proof string selected from the View menu.
    pub(crate) sample_index: usize,
    /// The nodes file, the files beside the font, and a run.
    pub(crate) graph: graph::GraphState,
    #[cfg(unix)]
    pub(crate) live_graph: Option<graph::workspace::LiveGraphState>,
    /// The Weight debt block: what the active master owes, and its measurements.
    pub(crate) debt: crate::application::controller::features::weight_debt::WeightDebtState,
    /// The non-executing script draft opened explicitly from Chat or the library.
    pub(crate) scripts: scripts::ScriptsState,
    pub(crate) inspector: InspectorDrafts,
    pub(crate) filters: FilterState,
    pub(crate) preview: PreviewState,
    pub(crate) jobs: BackgroundJobs,
    pub(crate) ai_tools: AiToolsState,
}

impl Workspace {
    /// How many points the open glyph has selected.
    pub(crate) fn selected_points(&self) -> usize {
        self.session.selection.len()
    }

    /// Retain a small receipt after a shared UI action, without interpreting success from a click.
    pub(crate) fn record_ui_action(
        &mut self,
        surface: &'static str,
        action: String,
        previous_message: &str,
        document_revision_before: u64,
    ) {
        self.ui_action_sequence = self.ui_action_sequence.wrapping_add(1);
        if self.ui_actions.len() == 16 {
            self.ui_actions.remove(0);
        }
        self.ui_actions.push(UiActionRecord {
            sequence: self.ui_action_sequence,
            surface,
            action: action.chars().take(96).collect(),
            message: (!self.note.is_empty()).then(|| self.note.chars().take(512).collect()),
            message_changed: self.note != previous_message,
            document_revision_before,
            document_revision_after: self.font.project.document_revision(),
        });
    }

    /// Borrow the single shared recipe queue without draining another workflow's jobs.
    pub(crate) fn script_job_queue(&self) -> Option<&script_jobs::ScriptJobQueue> {
        self.jobs.script_jobs.as_ref()
    }

    /// Display name of the connected external AI client, if one is active in this session.
    pub(crate) fn connected_ai_name(&self) -> Option<&str> {
        #[cfg(unix)]
        {
            self.connected_ai.as_ref().map(|ai| ai.client_name.as_str())
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Compact footer readout for the connected external AI client or active specimen intake.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn connected_ai_footer_label(&self) -> Option<String> {
        let client_name = self.connected_ai_name();
        if let Some(intake) = &self.specimen_intake {
            let prefix = client_name.unwrap_or("Specimen");
            match intake.phase {
                SpecimenPhase::Scanning => {
                    return Some(format!("{prefix} \u{00b7} Scanning\u{2026}"));
                }
                SpecimenPhase::Ready => {
                    if let Some(summary) = &intake.scan_summary
                        && summary.detected_lines > 0
                    {
                        if client_name.is_some()
                            || self.ai_tools.ai_clients.antigravity_plugin_current
                        {
                            return Some(format!(
                                "{prefix} \u{00b7} {} lines \u{00b7} ~{} shapes",
                                summary.detected_lines, summary.estimated_glyphs
                            ));
                        }
                    } else if let Some(name) = client_name {
                        return Some(format!("{name} \u{00b7} Specimen ready"));
                    } else if self.ai_tools.ai_clients.antigravity_plugin_current {
                        return Some("Specimen \u{00b7} Ready".into());
                    }
                }
                SpecimenPhase::Streaming | SpecimenPhase::Complete => {
                    let expected = intake.expected_total.max(intake.displayed_count);
                    if intake.displayed_count > 0 {
                        return Some(match intake.current_glyph.as_deref() {
                            Some(glyph) => format!(
                                "{prefix} \u{00b7} {} / {expected} ({glyph})",
                                intake.displayed_count
                            ),
                            None => {
                                format!("{prefix} \u{00b7} {} / {expected}", intake.displayed_count)
                            }
                        });
                    }
                    let state = if intake.phase == SpecimenPhase::Complete {
                        "Complete"
                    } else {
                        "Building\u{2026}"
                    };
                    return Some(format!("{prefix} \u{00b7} {state}"));
                }
            }
        }
        #[cfg(unix)]
        {
            self.connected_ai.as_ref().map(|ai| {
                if ai.is_recently_working() {
                    format!("{} · Working", ai.client_name)
                } else {
                    ai.client_name.clone()
                }
            })
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Reveal the left dock and switch it to the Local AI panel.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn open_local_ai_rail(&mut self) {
        self.left_collapsed = false;
        self.rail = Rail::LocalAi;
    }

    /// Record a raster specimen dropped onto the Welcome screen or Glyph Grid.
    pub(crate) fn attach_dropped_specimen(&mut self, path: &std::path::Path) -> Result<(), String> {
        use sha2::{Digest as _, Sha256};
        use std::io::Read as _;

        const MAX_SPECIMEN_BYTES: u64 = 32 * 1024 * 1024;
        let file = std::fs::File::open(path)
            .map_err(|error| format!("could not open {}: {error}", path.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_SPECIMEN_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        if bytes.len() as u64 > MAX_SPECIMEN_BYTES {
            return Err("specimen image exceeds 32 MiB".into());
        }
        let (width_px, height_px) = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|error| format!("could not identify image format: {error}"))?
            .into_dimensions()
            .map_err(|error| format!("could not read image dimensions: {error}"))?;
        let sha256 = format!("sha256:{:x}", Sha256::digest(&bytes));
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let preview_image = decode_specimen_preview_image(&bytes).map(SpecimenPreviewImage);
        self.dropped_specimen = Some(DroppedSpecimen {
            path: path.to_path_buf(),
            width_px,
            height_px,
            sha256,
            preview_image,
        });
        let mut intake = SpecimenIntake::scanning();
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(test)
            && crate::application::env::LaunchOptions::current()
                .capture
                .is_some()
        {
            if let Ok(summary) = runebender::formats::image_trace::scan_specimen_overview(&bytes) {
                if summary.estimated_glyphs > 0 {
                    intake.expected_total = summary.estimated_glyphs;
                }
                intake.scan_summary = Some(summary);
            }
            intake.phase = SpecimenPhase::Ready;
            intake.stage_text = match &intake.scan_summary {
                Some(summary) if summary.detected_lines > 0 => format!(
                    "{} lines \u{00b7} ~{} character shapes",
                    summary.detected_lines, summary.estimated_glyphs
                ),
                _ => "Ready \u{2014} run /specimen-to-font in AI chat".into(),
            };
            self.open_local_ai_rail();
        } else {
            let result_slot: PendingSpecimenScan = Arc::new(std::sync::Mutex::new(None));
            let worker_slot = Arc::clone(&result_slot);
            let notifications = self.notifications.clone();
            std::thread::spawn(move || {
                let scanned = runebender::formats::image_trace::scan_specimen_overview(&bytes);
                *worker_slot
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = Some(scanned);
                notifications.ready(notifications::BackgroundJob::Specimen);
            });
            intake.scan_result = Some(result_slot);
            self.open_local_ai_rail();
            self.notifications.schedule(
                notifications::BackgroundJob::Specimen,
                std::time::Duration::from_millis(90),
            );
        }
        #[cfg(target_arch = "wasm32")]
        {
            intake.phase = SpecimenPhase::Ready;
            intake.stage_text = "Ready \u{2014} run /specimen-to-font in AI chat".into();
        }
        self.specimen_intake = Some(intake);
        self.note = format!(
            "Specimen loaded: {file_name} ({width_px}×{height_px} px) — ready for specimen-to-font"
        );
        Ok(())
    }

    /// Update the specimen panel's trace-mode preference (`Auto`, `Regular`, or `Smooth`).
    pub(crate) fn set_specimen_trace_mode(&mut self, index: usize) {
        self.specimen_trace_mode = SpecimenTraceMode::from_index(index);
        self.note = format!("Specimen trace mode: {}", self.specimen_trace_mode.label());
    }

    /// Copy a ready-to-paste `/specimen-to-font` prompt to the system clipboard.
    pub(crate) fn copy_specimen_ai_prompt(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use copypasta::ClipboardProvider as _;

            let trace_mode_line = match self.specimen_trace_mode {
                SpecimenTraceMode::Auto => {
                    "Trace mode: auto (classify specimen as default/regular or smooth in Stage 1)."
                }
                SpecimenTraceMode::Regular => {
                    "Trace mode: default (Regular — preserve corners, straight lines, and curves)."
                }
                SpecimenTraceMode::Smooth => "Trace mode: smooth (all-smooth organic curves).",
            };
            let prompt = if let Some(specimen) = &self.dropped_specimen {
                format!(
                    "/specimen-to-font {}\nTarget design standard: {}. {trace_mode_line} Stream glyphs live via specimen_populate with stage updates and expected_total.",
                    specimen.path.display(),
                    self.standard.name(),
                )
            } else {
                format!(
                    "/specimen-to-font\nTarget design standard: {}. {trace_mode_line} Stream glyphs live via specimen_populate with stage updates and expected_total.",
                    self.standard.name(),
                )
            };
            self.note = match copypasta::ClipboardContext::new()
                .and_then(|mut clipboard| clipboard.set_contents(prompt))
            {
                Ok(()) => "Copied live build prompt \u{2014} paste in AI chat".into(),
                Err(error) => format!("Clipboard: {error}"),
            };
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.note = "Clipboard is not available in this demo".into();
        }
    }

    /// Clear any attached dropped specimen and reset live specimen build progress.
    pub(crate) fn clear_dropped_specimen(&mut self) {
        self.dropped_specimen = None;
        self.specimen_intake = None;
        self.note = "Cleared specimen".into();
    }

    /// Record live stage, expected total, completion, and populated glyphs from `specimen_populate`.
    #[cfg(unix)]
    pub(crate) fn record_specimen_populate_progress(
        &mut self,
        result: &serde_json::Value,
        populated: &[String],
    ) {
        let stage = result
            .get("stage")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let expected_total = result
            .get("expected_total")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .filter(|&value| value > 0);
        let complete = result
            .get("complete")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        let intake = self
            .specimen_intake
            .get_or_insert_with(SpecimenIntake::streaming);
        if intake.phase != SpecimenPhase::Complete {
            intake.phase = SpecimenPhase::Streaming;
        }
        if let Some(text) = stage {
            intake.stage_text = text.to_owned();
        } else if !populated.is_empty()
            && matches!(
                intake.stage_text.as_str(),
                "" | "Reading specimen raster\u{2026}"
                    | "Detecting baselines & character shapes\u{2026}"
            )
        {
            intake.stage_text = "Streaming traced glyphs live\u{2026}".into();
        }
        if let Some(total) = expected_total {
            intake.expected_total = total;
            intake.explicit_expected_total = true;
        }
        intake.creep_bonus = 0.0;
        intake.creep_ticks = 0;
        if complete {
            intake.pending_complete = true;
        } else if !populated.is_empty() || stage.is_some() {
            intake.pending_complete = false;
            intake.phase = SpecimenPhase::Streaming;
        }

        for name in populated {
            intake.populated_all.insert(name.clone());
            intake.spotlight_queue.push_back(name.clone());
        }

        // Spotlight the first newly queued glyph with 0 ms latency.
        let first_glyph = intake.spotlight_queue.pop_front();
        let has_more_queued = !intake.spotlight_queue.is_empty();
        let finish_now = !has_more_queued && intake.pending_complete;
        if let Some(glyph) = first_glyph {
            self.spotlight_specimen_glyph(&glyph);
        }
        if finish_now && let Some(intake) = self.specimen_intake.as_mut() {
            intake.phase = SpecimenPhase::Complete;
            intake.pending_complete = false;
            intake.creep_bonus = 0.0;
            intake.creep_ticks = 0;
            if stage.is_none() && intake.displayed_count > 0 {
                intake.stage_text = format!("Built {} glyphs", intake.displayed_count);
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        if has_more_queued {
            self.notifications.schedule(
                notifications::BackgroundJob::Specimen,
                std::time::Duration::from_millis(65),
            );
        } else if !finish_now {
            self.notifications.schedule(
                notifications::BackgroundJob::Specimen,
                std::time::Duration::from_millis(350),
            );
        }

        if populated.is_empty() && result["font_info_changed"] != true {
            if let Some(text) = stage {
                self.note = text.to_owned();
            } else if complete {
                self.note = "Specimen build complete".into();
            }
        }
    }

    fn spotlight_specimen_glyph(&mut self, glyph_name: &str) {
        let index = self.font.index_of(glyph_name);
        let codepoint = index
            .and_then(|i| self.font.glyphs.get(i))
            .and_then(|entry| entry.codepoint)
            .filter(|ch| !ch.is_control());
        if let Some(index) = index {
            self.selected = Some(index);
            self.multi_selected = Arc::default();
        }
        let Some(intake) = self.specimen_intake.as_mut() else {
            return;
        };
        intake.displayed_glyphs.insert(glyph_name.to_owned());
        intake.displayed_count = intake.displayed_glyphs.len();
        intake.current_glyph = Some(glyph_name.to_owned());
        intake.recent_glyphs.retain(|name| name != glyph_name);
        intake.recent_glyphs.push_front(glyph_name.to_owned());
        while intake.recent_glyphs.len() > 8 {
            intake.recent_glyphs.pop_back();
        }
        intake.creep_bonus = 0.0;
        intake.creep_ticks = 0;

        if let Some(ch) = codepoint
            && intake.live_sample_chars.chars().count() < 36
            && !intake.live_sample_chars.contains(ch)
        {
            let prev = intake.live_sample_chars.clone();
            intake.live_sample_chars.push(ch);
            if self.untitled
                && !self.has_text_session
                && (self.preview.preview_text.is_empty() || self.preview.preview_text == prev)
            {
                self.preview.preview_text = intake.live_sample_chars.clone();
            }
        }
    }

    /// Advance the background pre-scan, 65 ms cell-by-cell spotlight cascade, or streaming heartbeat.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn specimen_pump(&mut self) {
        const CASCADE_STEP_MS: u64 = 65;
        const SCAN_BEAT_MS: u64 = 110;
        const HEARTBEAT_MS: u64 = 350;
        const MAX_CREEP_TICKS: u8 = 25;

        let Some(intake) = self.specimen_intake.as_mut() else {
            return;
        };

        let scanned = intake.scan_result.as_ref().and_then(|slot| {
            slot.lock()
                .unwrap_or_else(|error| error.into_inner())
                .take()
        });
        if let Some(outcome) = scanned {
            intake.scan_result = None;
            if let Ok(summary) = outcome {
                if !intake.explicit_expected_total && summary.estimated_glyphs > 0 {
                    intake.expected_total = summary.estimated_glyphs;
                }
                intake.scan_summary = Some(summary);
            }
        }

        if intake.phase == SpecimenPhase::Scanning {
            intake.scan_tick = intake.scan_tick.saturating_add(1);
            if intake.scan_tick == 1 {
                intake.stage_text = "Detecting baselines & character shapes\u{2026}".into();
                self.notifications.schedule(
                    notifications::BackgroundJob::Specimen,
                    std::time::Duration::from_millis(SCAN_BEAT_MS),
                );
                return;
            }
            if intake.scan_summary.is_some()
                || intake.scan_result.is_none()
                || intake.scan_tick >= 3
            {
                intake.phase = SpecimenPhase::Ready;
                intake.stage_text = match &intake.scan_summary {
                    Some(summary) if summary.detected_lines > 0 => format!(
                        "{} lines \u{00b7} ~{} character shapes",
                        summary.detected_lines, summary.estimated_glyphs
                    ),
                    _ => "Ready \u{2014} run /specimen-to-font in AI chat".into(),
                };
            } else {
                self.notifications.schedule(
                    notifications::BackgroundJob::Specimen,
                    std::time::Duration::from_millis(SCAN_BEAT_MS),
                );
            }
            return;
        }

        if let Some(next_glyph) = intake.spotlight_queue.pop_front() {
            let has_more = !intake.spotlight_queue.is_empty();
            let finish_after = !has_more && intake.pending_complete;
            self.spotlight_specimen_glyph(&next_glyph);
            if finish_after && let Some(intake) = self.specimen_intake.as_mut() {
                intake.phase = SpecimenPhase::Complete;
                intake.pending_complete = false;
                intake.creep_bonus = 0.0;
                intake.creep_ticks = 0;
                if intake.displayed_count > 0
                    && matches!(
                        intake.stage_text.as_str(),
                        "" | "Streaming traced glyphs live\u{2026}"
                            | "Building glyphs live\u{2026}"
                    )
                {
                    intake.stage_text = format!("Built {} glyphs", intake.displayed_count);
                }
            } else if has_more {
                self.notifications.schedule(
                    notifications::BackgroundJob::Specimen,
                    std::time::Duration::from_millis(CASCADE_STEP_MS),
                );
            } else {
                self.notifications.schedule(
                    notifications::BackgroundJob::Specimen,
                    std::time::Duration::from_millis(HEARTBEAT_MS),
                );
            }
            return;
        }

        if intake.phase == SpecimenPhase::Streaming {
            if intake.pending_complete {
                intake.phase = SpecimenPhase::Complete;
                intake.pending_complete = false;
                intake.creep_bonus = 0.0;
                intake.creep_ticks = 0;
            } else if intake.creep_ticks < MAX_CREEP_TICKS {
                intake.creep_ticks += 1;
                intake.creep_bonus = (intake.creep_bonus + 0.004).min(0.10);
                self.notifications.schedule(
                    notifications::BackgroundJob::Specimen,
                    std::time::Duration::from_millis(HEARTBEAT_MS),
                );
            }
        }
    }

    /// Whether the overview grid should pin active specimen glyphs ahead of empty punctuation slots.
    pub(crate) fn specimen_pin_active(&self) -> bool {
        self.dropped_specimen.is_some() || self.specimen_intake.is_some()
    }

    /// Cache key component for `filtered_cells` reflecting live specimen pin state.
    pub(crate) fn specimen_pin_key(&self) -> Option<(usize, usize)> {
        if !self.specimen_pin_active() {
            return None;
        }
        let intake = self.specimen_intake.as_ref();
        Some((
            intake.map_or(0, |state| state.displayed_count),
            intake.map_or(0, |state| state.populated_all.len()),
        ))
    }

    /// Configure the specimen theater phase from the document's drawn glyphs for headless captures.
    pub(crate) fn configure_specimen_capture_state(
        &mut self,
        state: crate::application::env::SpecimenCaptureState,
    ) {
        use crate::application::env::SpecimenCaptureState;

        let drawn: Vec<(usize, String, Option<char>)> = self
            .font
            .glyphs
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.outline.elements().is_empty())
            .map(|(index, entry)| (index, entry.name.clone(), entry.codepoint))
            .collect();

        let intake = self
            .specimen_intake
            .get_or_insert_with(SpecimenIntake::streaming);

        match state {
            SpecimenCaptureState::Ready => {
                intake.phase = SpecimenPhase::Ready;
                intake.populated_all.clear();
                intake.displayed_glyphs.clear();
                intake.displayed_count = 0;
                intake.recent_glyphs.clear();
                intake.current_glyph = None;
                intake.live_sample_chars.clear();
                intake.creep_bonus = 0.0;
                intake.creep_ticks = 0;
                intake.pending_complete = false;
                intake.stage_text = match &intake.scan_summary {
                    Some(summary) if summary.detected_lines > 0 => format!(
                        "{} lines \u{00b7} ~{} character shapes",
                        summary.detected_lines, summary.estimated_glyphs
                    ),
                    _ => "Ready \u{2014} run /specimen-to-font in AI chat".into(),
                };
            }
            SpecimenCaptureState::Streaming | SpecimenCaptureState::Complete => {
                intake.populated_all.clear();
                intake.displayed_glyphs.clear();
                intake.recent_glyphs.clear();
                intake.live_sample_chars.clear();
                for (_, name, codepoint) in &drawn {
                    intake.populated_all.insert(name.clone());
                    intake.displayed_glyphs.insert(name.clone());
                    if let Some(ch) = *codepoint
                        && !ch.is_control()
                        && intake.live_sample_chars.chars().count() < 36
                        && !intake.live_sample_chars.contains(ch)
                    {
                        intake.live_sample_chars.push(ch);
                    }
                }
                intake.displayed_count = drawn.len();
                let preferred_spotlight = self
                    .selected
                    .and_then(|idx| self.font.glyphs.get(idx))
                    .filter(|entry| !entry.outline.elements().is_empty())
                    .map(|entry| entry.name.clone())
                    .or_else(|| {
                        ["H", "B", "M", "O", "A", "ampersand", "eight", "u", "n", "o"]
                            .into_iter()
                            .find(|candidate| drawn.iter().any(|(_, name, _)| name == candidate))
                            .map(ToOwned::to_owned)
                    })
                    .or_else(|| drawn.first().map(|(_, name, _)| name.clone()));
                if let Some(spotlight) = &preferred_spotlight {
                    intake.current_glyph = Some(spotlight.clone());
                    if let Some(index) = self.font.index_of(spotlight) {
                        self.selected = Some(index);
                        self.multi_selected = Arc::default();
                    }
                }
                if state == SpecimenCaptureState::Streaming {
                    intake.phase = SpecimenPhase::Streaming;
                    if let Some(spotlight) = &preferred_spotlight {
                        intake.recent_glyphs.push_back(spotlight.clone());
                    }
                    for candidate in ["A", "B", "C", "G", "H", "M", "O"] {
                        if intake.recent_glyphs.len() >= 5 {
                            break;
                        }
                        if drawn.iter().any(|(_, name, _)| name == candidate)
                            && !intake
                                .recent_glyphs
                                .iter()
                                .any(|existing| existing == candidate)
                        {
                            intake.recent_glyphs.push_back(candidate.to_owned());
                        }
                    }
                    for (_, name, _) in &drawn {
                        if intake.recent_glyphs.len() >= 5 {
                            break;
                        }
                        if !intake.recent_glyphs.iter().any(|existing| existing == name) {
                            intake.recent_glyphs.push_back(name.clone());
                        }
                    }
                    let expected = intake.expected_total.max(drawn.len());
                    intake.stage_text = format!(
                        "Streaming traced glyphs live\u{2026} ({} / {expected})",
                        drawn.len()
                    );
                } else {
                    intake.phase = SpecimenPhase::Complete;
                    intake.expected_total = drawn.len().max(1);
                    intake.explicit_expected_total = true;
                    intake.stage_text = format!(
                        "Built {} glyphs \u{2014} review purple drafts & Save As",
                        drawn.len()
                    );
                }
                intake.creep_bonus = 0.0;
                intake.creep_ticks = 0;
                intake.pending_complete = false;
                intake.theater_cache.borrow_mut().take();
            }
        }
    }

    /// Build or return the cached Specimen Theater snapshot for the overview glyph grid.
    pub(crate) fn specimen_theater(&self) -> Option<Arc<SpecimenTheater>> {
        if !self.specimen_pin_active() {
            return None;
        }
        let intake = self.specimen_intake.as_ref();
        let phase = intake.map_or(SpecimenPhase::Ready, |state| state.phase);
        let stage_text = intake
            .map(|state| state.stage_text.clone())
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| match phase {
                SpecimenPhase::Scanning => "Reading specimen raster\u{2026}".into(),
                SpecimenPhase::Ready => "Ready \u{2014} run /specimen-to-font in AI chat".into(),
                SpecimenPhase::Streaming => "Streaming traced glyphs live\u{2026}".into(),
                SpecimenPhase::Complete => "Specimen build complete".into(),
            });
        let displayed_count = intake.map_or(0, |state| state.displayed_count);
        let expected_total =
            intake.map_or(26, |state| state.expected_total.max(state.displayed_count));
        let key = SpecimenTheaterCacheKey {
            revision: self.font.project.document_revision(),
            palette_id: self.palette.id,
            selected: self.selected,
            phase,
            stage_text: stage_text.clone(),
            displayed_count,
            expected_total,
            current_glyph: intake.and_then(|state| state.current_glyph.clone()),
            recent_len: intake.map_or(0, |state| state.recent_glyphs.len()),
            scan_boxes: intake
                .and_then(|state| state.scan_summary.as_ref())
                .map_or(0, |summary| summary.char_boxes.len()),
            creep_bits: intake.map_or(0, |state| state.creep_bonus.to_bits()),
            specimen_sha: self
                .dropped_specimen
                .as_ref()
                .map(|specimen| specimen.sha256.clone()),
        };
        if let Some(intake) = intake
            && let Some((cached_key, cached_value)) = intake.theater_cache.borrow().as_ref()
            && *cached_key == key
        {
            return Some(Arc::clone(cached_value));
        }

        let metrics = self.font.font_info().metrics.resolved();
        let source = self.font.project.source_id(self.font.active());
        let spotlight_index = intake
            .and_then(|state| state.current_glyph.as_deref())
            .and_then(|name| self.font.index_of(name))
            .filter(|&idx| {
                self.font
                    .glyphs
                    .get(idx)
                    .is_some_and(|entry| !entry.outline.elements().is_empty())
            })
            .or_else(|| {
                self.selected.filter(|&idx| {
                    self.font
                        .glyphs
                        .get(idx)
                        .is_some_and(|entry| !entry.outline.elements().is_empty())
                })
            })
            .or_else(|| {
                intake.and_then(|state| {
                    state.recent_glyphs.iter().find_map(|name| {
                        self.font.index_of(name).filter(|&idx| {
                            self.font
                                .glyphs
                                .get(idx)
                                .is_some_and(|entry| !entry.outline.elements().is_empty())
                        })
                    })
                })
            })
            .or_else(|| {
                if displayed_count == 0 {
                    None
                } else {
                    self.font
                        .glyphs
                        .iter()
                        .position(|entry| !entry.outline.elements().is_empty())
                }
            });

        let spotlight = spotlight_index.and_then(|glyph_index| {
            let entry = self.font.glyphs.get(glyph_index)?;
            let mut point_count = 0_usize;
            let mut contour_count = 0_usize;
            let mut underlay = None;
            if let Some(address) = self.font.active_layer_address(&entry.name)
                && let Some(layer) = self
                    .font
                    .project
                    .document_layer(&entry.name, &address.layer)
            {
                for contour in layer.contours() {
                    contour_count += 1;
                    point_count += contour.points().count();
                }
                if let (Some(source_id), Some(layer_img)) = (source, layer.image())
                    && let Some(bytes) = self
                        .font
                        .project
                        .document_source_image(source_id, layer_img.file_name())
                {
                    underlay = decode_layer_underlay_image(
                        &bytes,
                        layer_img.transform(),
                        self.palette.opacity.sketch,
                    );
                }
            }
            Some(SpecimenSpotlight {
                glyph_index,
                name: Arc::from(entry.name.as_str()),
                codepoint: entry.codepoint,
                outline: entry.outline.clone(),
                advance: entry.advance,
                point_count,
                contour_count,
                underlay,
                ascender: metrics.ascender,
                cap_height: metrics.cap_height,
                x_height: metrics.x_height,
                descender: metrics.descender,
                upm: metrics.units_per_em,
            })
        });

        let mut recent_indices = std::collections::HashSet::new();
        if let Some(intake) = intake {
            for name in &intake.recent_glyphs {
                if let Some(idx) = self.font.index_of(name) {
                    recent_indices.insert(idx);
                }
            }
        }

        // Decode whisper-soft grayscale underlays only for active streaming wave cards so
        // fresh glyphs visibly materialize from the scan while finished grids stay crisp.
        let mut cell_underlays = std::collections::HashMap::new();
        if phase == SpecimenPhase::Streaming
            && let Some(source_id) = source
        {
            for &idx in &recent_indices {
                let Some(entry) = self.font.glyphs.get(idx) else {
                    continue;
                };
                if entry.outline.elements().is_empty() {
                    continue;
                }
                let Some(address) = self.font.active_layer_address(&entry.name) else {
                    continue;
                };
                let Some(layer) = self
                    .font
                    .project
                    .document_layer(&entry.name, &address.layer)
                else {
                    continue;
                };
                let Some(layer_img) = layer.image() else {
                    continue;
                };
                let Some(bytes) = self
                    .font
                    .project
                    .document_source_image(source_id, layer_img.file_name())
                else {
                    continue;
                };
                if let Some(placed) = decode_layer_underlay_image(
                    &bytes,
                    layer_img.transform(),
                    self.palette.opacity.faint_overlay,
                ) {
                    cell_underlays.insert(idx, placed);
                }
            }
        }

        let preview_glyphs =
            self.specimen_live_preview_glyphs(spotlight_index, metrics.units_per_em);
        let file_name: Arc<str> = self
            .dropped_specimen
            .as_ref()
            .and_then(|specimen| specimen.path.file_name())
            .map(|name| Arc::from(name.to_string_lossy().as_ref()))
            .unwrap_or_else(|| Arc::from("Specimen"));

        let theater = Arc::new(SpecimenTheater {
            file_name,
            phase,
            stage_text: Arc::from(stage_text.as_str()),
            progress_fraction: intake.map_or(0.0, SpecimenIntake::progress_fraction),
            displayed_count,
            expected_total,
            image: self
                .dropped_specimen
                .as_ref()
                .and_then(|specimen| specimen.preview_image.as_ref())
                .map(|preview| preview.0.clone()),
            image_width_px: self
                .dropped_specimen
                .as_ref()
                .map_or(0, |specimen| specimen.width_px),
            image_height_px: self
                .dropped_specimen
                .as_ref()
                .map_or(0, |specimen| specimen.height_px),
            scan_summary: intake.and_then(|state| state.scan_summary.clone()),
            spotlight,
            preview_glyphs,
            preview_upm: metrics.units_per_em,
            preview_ascender: metrics.ascender,
            preview_descender: metrics.descender,
            recent_indices,
            cell_underlays,
        });

        if let Some(intake) = intake {
            *intake.theater_cache.borrow_mut() = Some((key, Arc::clone(&theater)));
        }
        Some(theater)
    }

    fn specimen_live_preview_glyphs(
        &self,
        spotlight_index: Option<usize>,
        upm: f64,
    ) -> Vec<SpecimenPreviewGlyph> {
        let mut by_char: std::collections::HashMap<char, usize> = std::collections::HashMap::new();
        for (idx, entry) in self.font.glyphs.iter().enumerate() {
            if entry.outline.elements().is_empty() {
                continue;
            }
            if let Some(ch) = entry.codepoint {
                by_char.entry(ch).or_insert(idx);
            }
        }
        if by_char.is_empty() {
            return Vec::new();
        }
        let can_spell = |word: &str| {
            word.chars()
                .all(|ch| ch == ' ' || by_char.contains_key(&ch))
        };

        let mut phrase = String::new();
        let family = self
            .font
            .font_info()
            .names
            .family_name
            .as_deref()
            .unwrap_or_default()
            .trim();
        if !family.is_empty()
            && !family.eq_ignore_ascii_case("untitled")
            && family.chars().count() >= 3
            && can_spell(family)
        {
            phrase.push_str(family);
            if can_spell("1904") && family.eq_ignore_ascii_case("toteninsel") {
                phrase.push_str(" 1904");
            }
        }

        for candidate in [
            "Hamburgefonstiv",
            "Handgloves",
            "Adhesion",
            "Nonagon",
            "Noon",
            "HOnon",
            "OHon",
            "HOn",
        ] {
            if can_spell(candidate) && !phrase.contains(candidate) {
                let needed = candidate.chars().count() + usize::from(!phrase.is_empty());
                if phrase.chars().count() + needed <= 28 {
                    if !phrase.is_empty() {
                        phrase.push(' ');
                    }
                    phrase.push_str(candidate);
                }
            }
        }

        // Fill remaining capacity with drawn uppercase, lowercase, digits, and ampersand so
        // every streaming micro-wave visibly extends the live typewriter strip.
        let mut ordered: Vec<char> = by_char.keys().copied().collect();
        ordered.sort_by_key(|&ch| {
            let group = if ch.is_ascii_uppercase() {
                0_u8
            } else if ch.is_ascii_lowercase() {
                1
            } else if ch.is_ascii_digit() {
                2
            } else if ch == '&' {
                3
            } else {
                4
            };
            (group, ch as u32)
        });
        if phrase.is_empty() {
            for ch in ordered.into_iter().take(24) {
                phrase.push(ch);
            }
        } else if phrase.chars().count() < 18 {
            let mut extras = String::new();
            for ch in ordered {
                if !phrase.contains(ch) && !extras.contains(ch) {
                    extras.push(ch);
                    if phrase.chars().count() + 1 + extras.chars().count() >= 24 {
                        break;
                    }
                }
            }
            if !extras.is_empty() {
                phrase.push(' ');
                phrase.push_str(&extras);
            }
        }

        let space_advance = self
            .font
            .index_of("space")
            .and_then(|idx| self.font.glyphs.get(idx))
            .map(|entry| entry.advance)
            .filter(|&adv| adv > 0.0)
            .unwrap_or(upm * 0.28);

        let mut out = Vec::with_capacity(phrase.chars().count());
        for ch in phrase.chars() {
            if ch == ' ' {
                out.push(SpecimenPreviewGlyph {
                    outline: Arc::new(kurbo::BezPath::new()),
                    advance: space_advance,
                    is_spotlight: false,
                });
            } else if let Some(&idx) = by_char.get(&ch) {
                let entry = &self.font.glyphs[idx];
                out.push(SpecimenPreviewGlyph {
                    outline: entry.outline.clone(),
                    advance: if entry.advance > 0.0 {
                        entry.advance
                    } else {
                        upm * 0.6
                    },
                    is_spotlight: spotlight_index == Some(idx),
                });
            }
        }
        out
    }
}

/// Decode a dropped specimen raster into a GPU/CPU-ready preview texture (capped to 1600 px).
fn decode_specimen_preview_image(bytes: &[u8]) -> Option<masonry::peniko::ImageData> {
    use masonry::peniko::{Blob, ImageAlphaType, ImageData, ImageFormat};

    const MAX_PREVIEW_EDGE: u32 = 1_600;
    let decoded = image::load_from_memory(bytes).ok()?;
    let (w, h) = (decoded.width(), decoded.height());
    let resized = if w.max(h) > MAX_PREVIEW_EDGE {
        let ratio = f64::from(MAX_PREVIEW_EDGE) / f64::from(w.max(h));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped positive resized image dimensions"
        )]
        let nw = ((f64::from(w) * ratio).round().max(1.0)) as u32;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped positive resized image dimensions"
        )]
        let nh = ((f64::from(h) * ratio).round().max(1.0)) as u32;
        decoded.resize_exact(nw, nh, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let rgba = resized.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(ImageData {
        data: Blob::new(Arc::new(rgba.into_raw())),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::Alpha,
        width,
        height,
    })
}

/// Decode a glyph `LayerImage` crop at the requested theme opacity for Spotlight / card previews.
fn decode_layer_underlay_image(
    bytes: &[u8],
    transform: kurbo::Affine,
    opacity: f32,
) -> Option<PlacedTileImage> {
    use masonry::peniko::{Blob, ImageAlphaType, ImageData, ImageFormat};

    let rgba = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut pixels = rgba.into_raw();
    let scale = opacity.clamp(0.0, 1.0);
    for px in pixels.as_chunks_mut::<4>().0 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to byte range 0..=255"
        )]
        {
            px[3] = (f32::from(px[3]) * scale).round().clamp(0.0, 255.0) as u8;
        }
    }
    let flip = kurbo::Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, f64::from(height)]);
    Some(PlacedTileImage {
        data: ImageData {
            data: Blob::new(Arc::new(pixels)),
            format: ImageFormat::Rgba8,
            alpha_type: ImageAlphaType::Alpha,
            width,
            height,
        },
        to_glyph: transform * flip,
    })
}

/// The window's document boundary.
///
/// A running editor has a [`Workspace`]; the window itself can also exist
/// before a document has been opened, or after a command-line load fails.
/// Keeping that distinction outside `Workspace` preserves the latter's
/// invariant that every font-facing operation has a live core project.
pub(crate) struct AppState {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) background_inbox: notifications::BackgroundInbox,
    /// The active font workspace, absent on the welcome screen.
    pub(crate) workspace: Option<Workspace>,
    /// The theme used when no document is open.
    pub(crate) welcome_palette: Arc<Palette>,
    /// The active design standard used on the welcome screen and when creating new fonts.
    pub(crate) standard: runebender::font::standard::DesignStandard,
    /// Whether the user explicitly chose a standard from the menu during this session.
    pub(crate) standard_overridden: bool,
    /// A load failure to report on the welcome screen.
    pub(crate) notice: Option<String>,
    /// False only after an accepted window-close or Quit request.
    pub(crate) running: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) opening: Option<PendingOpen>,
    #[cfg(not(target_arch = "wasm32"))]
    after_save: Option<AfterSave>,
    #[cfg(target_os = "macos")]
    #[cfg(feature = "macos-updater")]
    pub(crate) update_restart_ready: bool,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct OpenedFont {
    pub(crate) font: FontModel,
    pub(crate) roots: Vec<std::path::PathBuf>,
    pub(crate) fingerprint: u64,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct PendingOpen {
    pub(crate) job: crate::application::state::font_model::DocumentJob<OpenedFont>,
    pub(crate) replaced: Option<(u64, u64)>,
    pub(crate) replaced_feature_draft: Option<String>,
    pub(crate) replaced_modified: bool,
    pub(crate) apply_launch_options: bool,
    pub(crate) startup_notice: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct PendingWorkspaceIo {
    pub(crate) job: crate::application::state::font_model::DocumentJob<WorkspaceIoResult>,
    pub(crate) revision: u64,
    pub(crate) save: bool,
    pub(crate) feature_draft: Option<String>,
    pub(crate) allow_dirty_reload: bool,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum WorkspaceIoResult {
    Reload(Option<Box<OpenedFont>>),
    Conflict(u64, runebender::font::project::ReviewedDiskChanges),
    Saved(Box<SavedFont>),
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct SavedFont {
    pub(crate) project: runebender::font::project::Project,
    pub(crate) roots: Vec<std::path::PathBuf>,
    pub(crate) fingerprint: u64,
    pub(crate) directory: Option<std::path::PathBuf>,
    pub(crate) overwritten: bool,
    pub(crate) error: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
enum AfterSave {
    Open(std::path::PathBuf),
    NewFont,
    Quit,
    #[cfg(all(target_os = "macos", feature = "macos-updater"))]
    RestartAfterUpdate,
}

impl AsRef<Palette> for Workspace {
    fn as_ref(&self) -> &Palette {
        &self.palette
    }
}

impl AsRef<Palette> for AppState {
    fn as_ref(&self) -> &Palette {
        self.active_palette()
    }
}

/// User decision when an operation would discard a dirty document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DirtyDecision {
    Save,
    Discard,
    Cancel,
}

fn dialog_home(
    windows: bool,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    let var = |key| env(key).filter(|value| !value.is_empty());
    if windows {
        var("USERPROFILE")
            .or_else(|| {
                let mut path = var("HOMEDRIVE")?;
                path.push(var("HOMEPATH")?);
                Some(path)
            })
            .map(Into::into)
    } else {
        var("HOME").map(Into::into)
    }
}

impl AppState {
    /// Opens `path`, or starts an in-memory untitled font in the glyph grid.
    pub(crate) fn open(path: Option<&std::path::Path>) -> Self {
        let theme_id = crate::application::services::themes::catalog().initial_id();
        let mut app = Self {
            #[cfg(not(target_arch = "wasm32"))]
            background_inbox: notifications::BackgroundInbox::default(),
            workspace: None,
            welcome_palette: Arc::new(Palette::load(theme_id)),
            standard: runebender::font::standard::DesignStandard::default(),
            standard_overridden: false,
            notice: None,
            running: true,
            #[cfg(not(target_arch = "wasm32"))]
            opening: None,
            #[cfg(not(target_arch = "wasm32"))]
            after_save: None,
            #[cfg(target_os = "macos")]
            #[cfg(feature = "macos-updater")]
            update_restart_ready: false,
        };
        if let Some(path) = path {
            let is_specimen_image = path
                .extension()
                .map(|ext| ext.to_string_lossy().to_lowercase())
                .is_some_and(|ext| matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp"));
            if is_specimen_image {
                app.file_dropped(path.to_path_buf());
                return app;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if crate::application::state::font_model::background_documents() {
                app.begin_open(path, true);
                return app;
            }
            app.open_path(path);
        } else {
            app.dispatch(crate::application::command::AppAction::NewFont);
        }
        app
    }

    /// The palette shared by the live workspace, window chrome and rendering hosts.
    pub(crate) fn active_palette(&self) -> &Arc<Palette> {
        self.workspace
            .as_ref()
            .map(|workspace| &workspace.palette)
            .unwrap_or(&self.welcome_palette)
    }

    /// The active design standard for the open workspace or welcome screen.
    pub(crate) fn active_standard(&self) -> runebender::font::standard::DesignStandard {
        self.workspace
            .as_ref()
            .map(|workspace| workspace.standard)
            .unwrap_or(self.standard)
    }

    /// Attach a newly opened document to the window's current theme.
    pub(crate) fn install_workspace(&mut self, mut workspace: Workspace) {
        let active = self.active_palette().clone();
        if workspace.palette.id == active.id {
            // The fresh cells already carry this theme's mark colors.
            workspace.palette = active;
        } else {
            workspace.set_palette(active);
        }
        self.standard = workspace.standard;
        self.workspace = Some(workspace);
        self.notice = None;
    }

    /// A file dropped on the window. A picture dropped in the glyph editor is placed behind the
    /// open glyph; dropped on the Welcome screen or outside the glyph editor, it loads as a
    /// specimen inbox attachment for `specimen-to-font`. A font source opens. Anything else is
    /// named in the status line and ignored.
    pub(crate) fn file_dropped(&mut self, path: std::path::PathBuf) {
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match extension.as_str() {
            "png" | "jpg" | "jpeg" | "webp" => {
                if self.workspace.is_none() {
                    self.dispatch(crate::application::command::AppAction::NewFont);
                }
                let Some(workspace) = self.workspace.as_mut() else {
                    return;
                };
                if matches!(workspace.mode, Mode::Editor(_)) {
                    if let Err(error) = workspace.place_image_file(&path) {
                        workspace.note = format!("Place image: {error}");
                    }
                } else if let Err(error) = workspace.attach_dropped_specimen(&path) {
                    workspace.note = format!("Load specimen: {error}");
                }
            }
            "ufo" | "nufo" | "designspace" | "glyphs" | "glyphspackage" | "fontra" | "lilufo"
            | "babelfont" | "ttf" | "otf" => {
                self.open_path(&path);
            }
            "json" | "jsonl"
                if runebender::formats::foreign::ForeignFormat::of(&path).is_some() =>
            {
                self.open_path(&path);
            }
            _ => {
                if let Some(workspace) = self.workspace.as_mut() {
                    workspace.note = format!("Runebender cannot use {}", path.display());
                }
            }
        }
    }

    /// Opens `path` as the current document without discarding a document when
    /// core rejects the new source.
    ///
    /// The font engine owns format dispatch and conversion through [`Workspace::open`].
    /// This application boundary only changes which workspace the window shows.
    pub(crate) fn open_path(&mut self, path: &std::path::Path) -> bool {
        if self.workspace.as_ref().is_some_and(|workspace| {
            workspace.modified
                || workspace.inspector.features_edited
                || workspace.session.gesture_in_progress()
        }) {
            let error = "Save or discard changes before opening another font".to_string();
            if let Some(workspace) = self.workspace.as_mut() {
                workspace.note = error.clone();
            }
            self.notice = Some(error);
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if crate::application::state::font_model::background_documents() {
            return self.begin_open(path, false);
        }
        match Workspace::open(path) {
            Ok(workspace) => {
                self.install_workspace(workspace);
                true
            }
            Err(error) => {
                if let Some(workspace) = self.workspace.as_mut() {
                    workspace.note = error.clone();
                }
                self.notice = Some(error);
                false
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn file_notice(&mut self, note: String) {
        if let Some(workspace) = self.workspace.as_mut() {
            workspace.note = note.clone();
        }
        self.notice = Some(note);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn document_identity(&self) -> Option<(u64, u64)> {
        self.workspace.as_ref().map(|workspace| {
            (
                workspace.document_id,
                workspace.font.project.document_revision(),
            )
        })
    }

    /// Deliver file results without replacing a document edited after a request started.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn poll_document_jobs(&mut self) {
        if let Some(result) = self.opening.as_ref().and_then(|opening| opening.job.take()) {
            let opening = self.opening.take().expect("just polled this open request");
            if opening.replaced != self.document_identity()
                || self.workspace.as_ref().is_some_and(|workspace| {
                    let draft = workspace
                        .inspector
                        .features_edited
                        .then_some(workspace.inspector.features_buf.as_str());
                    draft != opening.replaced_feature_draft.as_deref()
                        || workspace.modified != opening.replaced_modified
                        || workspace.session.gesture_in_progress()
                        || workspace.file_save_running()
                })
            {
                self.file_notice("The current document changed while the other font opened".into());
            } else {
                match result
                    .and_then(|font| Workspace::from_opened(font, opening.apply_launch_options))
                {
                    Ok(mut workspace) => {
                        if let Some(notice) = opening.startup_notice {
                            workspace.note = notice;
                        }
                        self.install_workspace(workspace);
                    }
                    Err(error) => self.file_notice(error),
                }
            }
        }
        if self.opening.is_some() {
            return;
        }
        if let Some(saved) = self.workspace.as_mut().and_then(Workspace::poll_file_job)
            && let Some(action) = self.after_save.take()
            && saved
        {
            self.resume_document_action(action);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn request_document_action(&mut self, action: AfterSave, label: &str) -> bool {
        if self
            .workspace
            .as_ref()
            .is_some_and(Workspace::file_save_running)
        {
            self.file_notice(format!("Wait for the save to finish before {label}"));
            return false;
        }
        if self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.session.gesture_in_progress())
        {
            self.file_notice(format!("Finish the current edit before {label}"));
            return false;
        }
        let dirty = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.modified || workspace.inspector.features_edited);
        let decision = if dirty {
            dialogs::dirty_decision(label)
        } else {
            DirtyDecision::Discard
        };
        match decision {
            DirtyDecision::Save => {
                if self.workspace.as_mut().is_some_and(Workspace::request_save) {
                    self.after_save = Some(action);
                    true
                } else {
                    false
                }
            }
            DirtyDecision::Discard => {
                self.resume_document_action(action);
                true
            }
            DirtyDecision::Cancel => false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn resume_document_action(&mut self, action: AfterSave) {
        match action {
            AfterSave::Open(path) => {
                self.begin_open(&path, false);
            }
            AfterSave::NewFont => {
                self.opening = None;
                let created = if self.standard_overridden {
                    Workspace::untitled_with_standard(self.standard)
                } else {
                    Workspace::untitled()
                };
                match created {
                    Ok(workspace) => self.install_workspace(workspace),
                    Err(error) => self.file_notice(error),
                }
            }
            #[cfg(all(target_os = "macos", feature = "macos-updater"))]
            AfterSave::RestartAfterUpdate => {
                self.opening = None;
                self.update_restart_ready = true;
            }
            AfterSave::Quit => {
                self.opening = None;
                self.running = false;
            }
        }
    }

    /// The base colour of whichever window state is active.
    pub(crate) fn background(&self) -> xilem::Color {
        self.active_palette().app
    }

    /// Dispatch an application command, routing document commands to the live
    /// workspace while keeping application-level theme state available on the
    /// welcome screen.
    pub(crate) fn dispatch(&mut self, action: crate::application::command::AppAction) {
        use crate::application::command::AppAction;

        #[cfg(target_arch = "wasm32")]
        {
            let modified = self
                .workspace
                .as_ref()
                .is_some_and(|workspace| workspace.modified);
            if let Some(note) = crate::application::browser::intercept(action, modified) {
                if let Some(workspace) = self.workspace.as_mut() {
                    workspace.note = note;
                }
                return;
            }
        }
        if action == AppAction::Quit {
            self.request_quit();
            return;
        }
        if action == AppAction::ToggleTranslucency {
            // The native window follows the palette on the next view rebuild; the theme's
            // own setting applies again after a restart.
            crate::application::design::theme::set_translucency_override(Some(
                !self.active_palette().blur_background,
            ));
            self.dispatch(AppAction::Theme(self.active_palette().id));
            return;
        }
        if let AppAction::Standard(id) = action {
            if let Ok(standard) = id.parse::<runebender::font::standard::DesignStandard>() {
                self.standard = standard;
                self.standard_overridden = true;
                if let Some(workspace) = self.workspace.as_mut() {
                    workspace.set_design_standard(standard);
                } else {
                    self.notice = Some(standard_status_note(standard));
                }
            }
            return;
        }
        if self.workspace.is_none()
            && let AppAction::Theme(id) = action
        {
            self.welcome_palette = Arc::new(Palette::load(id));
            return;
        }
        if matches!(action, AppAction::OpenFont | AppAction::OpenFontFolder) {
            let directory = self
                .workspace
                .as_ref()
                .filter(|workspace| !workspace.untitled)
                .and_then(|workspace| workspace.font.document_source().parent())
                .map(std::path::Path::to_path_buf)
                .or_else(|| dialog_home(cfg!(windows), |key| std::env::var_os(key)))
                .unwrap_or_else(|| std::path::PathBuf::from("."));
            let path = if action == AppAction::OpenFontFolder {
                dialogs::folder(&directory)
            } else {
                dialogs::font(&directory)
            };
            if let Some(path) = path {
                #[cfg(not(target_arch = "wasm32"))]
                if crate::application::state::font_model::background_documents() {
                    self.request_document_action(AfterSave::Open(path), "opening another font");
                    return;
                }
                if self.confirm_replacement("opening another font") {
                    self.open_path(&path);
                }
            }
            return;
        }
        if action == AppAction::NewFont && self.workspace.is_none() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.opening = None;
            }
            let created = if self.standard_overridden {
                Workspace::untitled_with_standard(self.standard)
            } else {
                Workspace::untitled()
            };
            match created {
                Ok(workspace) => self.install_workspace(workspace),
                Err(error) => self.notice = Some(format!("could not create new font: {error}")),
            }
            return;
        }
        if action == AppAction::NewFont {
            #[cfg(not(target_arch = "wasm32"))]
            if crate::application::state::font_model::background_documents() {
                self.request_document_action(AfterSave::NewFont, "creating a new font");
                return;
            }
            if !self.confirm_replacement("creating a new font") {
                return;
            }
        }
        if let Some(workspace) = self.workspace.as_mut() {
            workspace.dispatch(action);
            self.welcome_palette = workspace.palette.clone();
        }
    }

    /// Handle a close or Quit request, asking before a dirty document is lost.
    pub(crate) fn request_quit(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if crate::application::state::font_model::background_documents() {
            self.request_document_action(AfterSave::Quit, "quitting Runebender");
            return;
        }
        let decision = if self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.modified)
        {
            dialogs::dirty_decision("quitting Runebender")
        } else {
            DirtyDecision::Discard
        };
        self.request_quit_with(decision);
    }

    fn confirm_replacement(&mut self, action: &str) -> bool {
        let decision = if self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.modified)
        {
            dialogs::dirty_decision(action)
        } else {
            DirtyDecision::Discard
        };
        self.resolve_dirty(decision)
    }

    fn resolve_dirty(&mut self, decision: DirtyDecision) -> bool {
        let Some(workspace) = self.workspace.as_mut() else {
            return true;
        };
        if !workspace.modified {
            return true;
        }
        match decision {
            DirtyDecision::Save => workspace.save(),
            DirtyDecision::Discard => {
                workspace.modified = false;
                true
            }
            DirtyDecision::Cancel => false,
        }
    }

    /// Apply an already-collected close decision; separated for deterministic tests.
    pub(crate) fn request_quit_with(&mut self, decision: DirtyDecision) {
        if self.resolve_dirty(decision) {
            self.running = false;
        }
    }
}

#[cfg(target_os = "macos")]
impl AppState {
    /// Preserve the normal save/discard/cancel behavior before Sparkle restarts the app.
    #[cfg(feature = "macos-updater")]
    pub(crate) fn request_update_restart(&mut self) -> bool {
        self.request_document_action(
            AfterSave::RestartAfterUpdate,
            "installing an update and restarting Runebender",
        )
    }

    #[cfg(all(feature = "macos-updater", test))]
    fn resolve_update_restart(&mut self, decision: DirtyDecision) -> bool {
        // Sparkle owns termination after this succeeds; do not stop the event loop here.
        self.resolve_dirty(decision)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl xilem::AppState for AppState {
    fn keep_running(&self) -> bool {
        self.running
    }
}

/// Which surface is showing.
pub(crate) enum Mode {
    /// The glyph grid.
    Overview,
    /// The tabbed center-panel Font Info workspace.
    FontInfo,
    /// The editor, on the glyph at this index.
    Editor(usize),
    /// The nodes canvas: the open `.graph.json` as boxes and wires.
    Graph,
}

/// Which tab is active inside [`Mode::FontInfo`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FontInfoTab {
    #[default]
    Font,
    Masters,
    Axes,
    Features,
}

/// One editing tab: a parked session and the tool it was left on.
pub(crate) struct Tab {
    /// Stable widget-state identity, distinct even for two tabs on one glyph.
    pub(crate) text_context_id: u64,
    pub(crate) session: Arc<Session>,
    pub(crate) tool: Tool,
    pub(crate) text_context: TextContext,
}

/// Plain-data text and preview state parked with an editor tab.
#[derive(Clone, Default)]
pub(crate) struct TextContext {
    pub(crate) editor_text: String,
    pub(crate) has_text_session: bool,
    pub(crate) preview_text: String,
    pub(crate) direction: Option<runebender::text::buffer::TextDirection>,
    pub(crate) feature_overrides: std::collections::BTreeMap<String, bool>,
    pub(crate) script: Option<String>,
    pub(crate) language: Option<String>,
}

/// Widget-owned selected text context, tied to the tab, source and slider position that emitted it.
pub(crate) struct TextProofCapture {
    pub(crate) context: (u64, u64),
    pub(crate) source: Option<runebender::font::variable::SourceId>,
    pub(crate) document_revision: u64,
    pub(crate) axis_values: Vec<f64>,
    pub(crate) selection: Result<runebender::text::buffer::TextProofSelection, String>,
}

/// Human-readable status note shown when switching design standards.
pub(crate) fn standard_status_note(standard: runebender::font::standard::DesignStandard) -> String {
    match standard {
        runebender::font::standard::DesignStandard::FontGarden => {
            "Design standard: Font.Garden (1024 UPM, 8/2 dyadic grid)".into()
        }
        runebender::font::standard::DesignStandard::GoogleFonts => {
            "Design standard: Google Fonts (1000 UPM, 1-unit integer grid)".into()
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn open_dialog_uses_the_platform_home_directory() {
        let get = |key: &str| match key {
            "HOME" => Some("/home/editor".into()),
            "HOMEDRIVE" => Some("C:".into()),
            "HOMEPATH" => Some(r"\Users\editor".into()),
            _ => None,
        };
        let home = |path: &str| Some(std::path::PathBuf::from(path));
        assert_eq!(dialog_home(false, get), home("/home/editor"));
        assert_eq!(dialog_home(true, get), home(r"C:\Users\editor"));
        assert_eq!(
            dialog_home(true, |k| if k == "USERPROFILE" {
                Some("profile".into())
            } else {
                get(k)
            }),
            home("profile")
        );
    }

    use super::*;

    #[test]
    fn no_path_starts_with_a_pristine_untitled_grid() {
        let app = AppState::open(None);
        let workspace = app.workspace.as_ref().expect("the starter font opens");
        assert!(workspace.untitled);
        assert!(!workspace.modified);
        assert!(matches!(workspace.mode, Mode::Overview));
        assert_eq!(workspace.font.glyphs.len(), 324);
        assert!(!workspace.font.source().exists());
        assert_eq!(app.notice, None);
    }

    #[test]
    fn untouched_starter_closes_but_edited_starter_honors_cancel() {
        let mut app = AppState::open(None);
        assert!(app.confirm_replacement("opening another font"));
        let workspace = app.workspace.as_mut().unwrap();
        let index = workspace.font.index_of("A").unwrap();
        workspace.open_glyph(index);
        workspace.set_advance_from_buf("710".into());
        assert!(workspace.modified);
        assert!(!app.resolve_dirty(DirtyDecision::Cancel));
        app.request_quit_with(DirtyDecision::Cancel);
        assert!(app.running);
        assert!(app.workspace.as_ref().unwrap().modified);
        app.request_quit_with(DirtyDecision::Discard);
        assert!(!app.running);
    }

    #[test]
    fn welcome_new_font_opens_the_canonical_project() {
        let mut app = AppState::open(None);
        app.workspace = None;
        app.dispatch(crate::application::command::AppAction::Theme("dark"));
        let palette = app.active_palette().clone();
        assert_eq!(palette.id, "dark");
        app.dispatch(crate::application::command::AppAction::NewFont);
        let workspace = app.workspace.as_ref().expect("the new project opens");
        assert!(Arc::ptr_eq(&palette, &workspace.palette));
        let source = workspace.font.project.source_id(0).unwrap();
        let layer = workspace
            .font
            .project
            .document_source(source)
            .unwrap()
            .default_layer();
        assert_eq!(workspace.font.project.glyph_names().count(), 324);
        assert_eq!(
            workspace
                .font
                .project
                .document_layer("space", &layer)
                .unwrap()
                .width(),
            256.0
        );
        assert!(workspace.untitled);
        let path = workspace.font.source().to_path_buf();
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn chosen_theme_survives_opening_a_font() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-themed-open-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        norad::Font::new()
            .save(&path)
            .expect("the empty UFO fixture saves");
        let mut app = AppState::open(None);
        // A workspace can choose its theme directly, as happens in headless captures.
        app.workspace.as_mut().unwrap().set_theme("dark");
        let palette = app.active_palette().clone();
        assert_eq!(app.as_ref().id, "dark");
        assert!(app.open_path(&path));
        assert_eq!(app.active_palette().id, "dark");
        assert!(Arc::ptr_eq(
            &palette,
            &app.workspace.as_ref().expect("font opens").palette
        ));

        std::fs::remove_dir_all(path).expect("the empty UFO fixture is removed");
    }

    #[test]
    fn failed_path_keeps_the_window_open_with_an_error() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-missing-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let app = AppState::open(Some(&path));
        assert!(app.workspace.is_none());
        assert!(app.notice.is_some());
    }

    #[test]
    fn failed_open_preserves_the_current_document() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-open-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        norad::Font::new()
            .save(&path)
            .expect("the empty UFO fixture saves");
        let mut app = AppState::open(Some(&path));
        let source = app
            .workspace
            .as_ref()
            .expect("the fixture opens")
            .font
            .source()
            .to_path_buf();

        let missing = path.with_file_name("runebender-xilem-does-not-exist.ufo");
        assert!(!app.open_path(&missing));
        assert_eq!(
            app.workspace
                .as_ref()
                .expect("the earlier document remains")
                .font
                .source(),
            source,
        );
        assert!(app.notice.is_some());
        assert_eq!(
            app.workspace
                .as_ref()
                .expect("the earlier document remains")
                .note,
            app.notice.as_deref().expect("the failure is retained"),
        );

        std::fs::remove_dir_all(path).expect("the empty UFO fixture is removed");
    }

    #[test]
    fn open_keeps_a_dirty_document_open() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-dirty-open-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let replacement = path.with_file_name("runebender-xilem-dirty-open-replacement.ufo");
        norad::Font::new()
            .save(&path)
            .expect("the source fixture saves");
        norad::Font::new()
            .save(&replacement)
            .expect("the replacement fixture saves");
        let mut app = AppState::open(Some(&path));
        app.workspace
            .as_mut()
            .expect("the source fixture opens")
            .modified = true;

        assert!(!app.open_path(&replacement));
        assert_eq!(
            app.workspace
                .as_ref()
                .expect("the source remains open")
                .font
                .source(),
            path
        );
        assert_eq!(
            app.notice.as_deref(),
            Some("Save or discard changes before opening another font")
        );

        std::fs::remove_dir_all(path).expect("the source fixture is removed");
        std::fs::remove_dir_all(replacement).expect("the replacement fixture is removed");
    }

    #[cfg(all(target_os = "macos", feature = "macos-updater"))]
    #[test]
    fn update_restart_preserves_cancel_save_and_discard_without_exiting_early() {
        let path = std::env::temp_dir().join(format!(
            "runebender-update-save-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the clock is after the Unix epoch")
                .as_nanos(),
        ));
        norad::Font::new()
            .save(&path)
            .expect("save the font fixture");
        let mut app = AppState::open(Some(&path));
        let workspace = app.workspace.as_mut().expect("open the font fixture");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();

        assert!(!app.resolve_update_restart(DirtyDecision::Cancel));
        assert!(app.running);
        assert!(app.workspace.as_ref().unwrap().modified);
        assert!(norad::Font::load(&path).unwrap().get_glyph("A").is_none());

        assert!(app.resolve_update_restart(DirtyDecision::Save));
        assert!(app.running, "Sparkle must own the eventual termination");
        assert!(!app.workspace.as_ref().unwrap().modified);
        assert!(norad::Font::load(&path).unwrap().get_glyph("A").is_some());

        let workspace = app.workspace.as_mut().unwrap();
        workspace.filters.filter = "B".into();
        workspace.new_glyph();
        assert!(app.resolve_update_restart(DirtyDecision::Discard));
        assert!(app.running);
        assert!(!app.workspace.as_ref().unwrap().modified);
        assert!(norad::Font::load(&path).unwrap().get_glyph("B").is_none());
        std::fs::remove_dir_all(path).expect("remove the owned fixture");
    }

    #[test]
    fn quit_only_exits_after_an_explicit_safe_decision() {
        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-dirty-quit-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        norad::Font::new()
            .save(&path)
            .expect("the source fixture saves");
        let mut app = AppState::open(Some(&path));
        let workspace = app.workspace.as_mut().expect("the source fixture opens");
        workspace.filters.filter = "A".into();
        workspace.new_glyph();

        app.request_quit_with(DirtyDecision::Cancel);
        assert!(app.running);
        assert!(app.workspace.as_ref().unwrap().modified);
        assert!(norad::Font::load(&path).unwrap().get_glyph("A").is_none());

        app.request_quit_with(DirtyDecision::Save);
        assert!(!app.running);
        assert!(!app.workspace.as_ref().unwrap().modified);
        assert!(norad::Font::load(&path).unwrap().get_glyph("A").is_some());

        app.running = true;
        app.workspace.as_mut().unwrap().modified = true;
        app.request_quit_with(DirtyDecision::Discard);
        assert!(!app.running);

        std::fs::remove_dir_all(path).expect("the source fixture is removed");
    }

    #[test]
    fn file_dropped_specimen_opens_welcome_and_attaches_in_overview() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let first = std::env::temp_dir().join(format!(
            "runebender-specimen-welcome-{}-{stamp}.png",
            std::process::id()
        ));
        let second = std::env::temp_dir().join(format!(
            "runebender-specimen-overview-{}-{stamp}.png",
            std::process::id()
        ));
        image::RgbaImage::from_pixel(16, 12, image::Rgba([255, 255, 255, 255]))
            .save(&first)
            .expect("write first specimen png");
        image::RgbaImage::from_pixel(24, 8, image::Rgba([0, 0, 0, 255]))
            .save(&second)
            .expect("write second specimen png");

        let mut app = AppState::open(None);
        app.workspace = None;
        app.file_dropped(first.clone());
        let workspace = app
            .workspace
            .as_ref()
            .expect("dropping a specimen on Welcome opens an untitled workspace");
        assert!(workspace.untitled);
        assert!(matches!(workspace.mode, Mode::Overview));
        let attached = workspace
            .dropped_specimen
            .as_ref()
            .expect("dropped specimen attached from Welcome");
        assert_eq!(attached.path, first);
        assert_eq!((attached.width_px, attached.height_px), (16, 12));
        assert!(attached.sha256.starts_with("sha256:"));
        assert!(workspace.note.contains("Specimen loaded:"));
        assert!(workspace.note.contains("16×12 px"));
        assert!(!workspace.left_collapsed);
        assert!(matches!(workspace.rail, Rail::LocalAi));
        assert_eq!(
            workspace
                .specimen_intake
                .as_ref()
                .map(|intake| intake.phase),
            Some(SpecimenPhase::Scanning)
        );

        app.file_dropped(second.clone());
        let workspace = app.workspace.as_ref().expect("workspace stays open");
        let attached = workspace
            .dropped_specimen
            .as_ref()
            .expect("dropped specimen replaced in Overview");
        assert_eq!(attached.path, second);
        assert_eq!((attached.width_px, attached.height_px), (24, 8));

        let _ = std::fs::remove_file(first);
        let _ = std::fs::remove_file(second);
    }

    #[test]
    fn file_dropped_webp_specimen_decodes_dimensions() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let webp = std::env::temp_dir().join(format!(
            "runebender-specimen-{}-{stamp}.webp",
            std::process::id()
        ));
        image::RgbaImage::from_pixel(18, 14, image::Rgba([32, 32, 32, 255]))
            .save_with_format(&webp, image::ImageFormat::WebP)
            .expect("write specimen webp");

        let mut app = AppState::open(None);
        app.workspace = None;
        app.file_dropped(webp.clone());
        let workspace = app
            .workspace
            .as_ref()
            .expect("dropping a webp specimen on Welcome opens an untitled workspace");
        let attached = workspace
            .dropped_specimen
            .as_ref()
            .expect("webp specimen decoded and attached");
        assert_eq!(attached.path, webp);
        assert_eq!((attached.width_px, attached.height_px), (18, 14));

        let _ = std::fs::remove_file(webp);
    }

    #[test]
    fn switching_design_standard_updates_empty_untitled_workspace_and_grid() {
        use crate::application::command::AppAction;
        use runebender::font::standard::DesignStandard;

        let mut app = AppState::open(None);
        assert_eq!(app.active_standard(), DesignStandard::FontGarden);
        {
            let ws = app.workspace.as_ref().unwrap();
            assert_eq!(ws.standard, DesignStandard::FontGarden);
            assert_eq!(ws.session.grid_spacing, 2.0);
            assert_eq!(ws.font.font_info().metrics.units_per_em, Some(1024.0));
            assert!(ws.prefers_lilufo_save());
        }

        app.dispatch(AppAction::Standard("google-fonts"));
        assert_eq!(app.active_standard(), DesignStandard::GoogleFonts);
        {
            let ws = app.workspace.as_ref().unwrap();
            assert_eq!(ws.standard, DesignStandard::GoogleFonts);
            assert_eq!(ws.session.grid_spacing, 1.0);
            assert_eq!(ws.font.font_info().metrics.units_per_em, Some(1000.0));
            assert_eq!(ws.font.font_info().metrics.cap_height, Some(700.0));
            assert!(!ws.modified);
            assert!(!ws.prefers_lilufo_save());
            assert!(ws.note.contains("Google Fonts"));
        }

        app.dispatch(AppAction::Standard("font-garden"));
        assert_eq!(app.active_standard(), DesignStandard::FontGarden);
        {
            let ws = app.workspace.as_ref().unwrap();
            assert_eq!(ws.session.grid_spacing, 2.0);
            assert_eq!(ws.font.font_info().metrics.units_per_em, Some(1024.0));
            assert_eq!(ws.font.font_info().metrics.cap_height, Some(768.0));
            assert!(ws.prefers_lilufo_save());
            assert!(ws.note.contains("Font.Garden (1024 UPM, 8/2 dyadic grid)"));
        }
    }
}
