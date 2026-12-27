// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The open variable font: glyph-local layers, axes, sources, instances and history.
//!
//! Project owns canonical glyphs through `variable`; `source` provides
//! persistence projections and paint caches for existing tools.
//! Save and interpolation read canonical glyph layers. Format adapters preserve
//! source metadata and retain explicit persistence destinations.
//! No application or platform state belongs in the document model.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kurbo::{BezPath, Rect, Shape as _};

pub use super::source::SourceInput;
use super::source::SourceState;
use super::variable::{
    CanonicalSourceMetadataSnapshot, DocumentSnapshot, GlyphLayerAddress, GlyphSource, GlyphView,
    LayerId, SourceId, SourceMetadataEditDraft, SourceMetadataRestoreError, VariableData,
    VariableGlyph,
};
use super::{PreviewContour, PreviewPoint};
use crate::font::model::glyph_metadata::MarkColor;
use crate::font::var_model::{Location, VariationModel};
use crate::formats::binary_import::import_binary_font;
use crate::formats::foreign::{ForeignDocument, ForeignSource};

/// Resolve one glyph outline with every component, failing on a missing or cyclic component.
///
/// `layer_at` supplies the interpolated layer of each glyph in the component graph.
/// A graph deeper than 64 glyphs is rejected like a cycle.
pub(super) fn resolve_component_outline(
    glyph: &str,
    layer_at: &mut impl FnMut(&str) -> Result<super::interpolation::InterpolatedLayer, String>,
) -> Result<BezPath, String> {
    fn resolve(
        name: &str,
        layer_at: &mut impl FnMut(&str) -> Result<super::interpolation::InterpolatedLayer, String>,
        seen: &mut HashSet<String>,
    ) -> Result<BezPath, String> {
        if seen.len() >= 64 || !seen.insert(name.to_owned()) {
            return Err(format!(
                "{name}: cyclic or excessively deep component graph"
            ));
        }
        let layer = layer_at(name)?;
        let mut path = layer.contours_to_bezpath();
        for component in layer.components() {
            let outline = resolve(&component.reference, layer_at, seen)?;
            path.extend((component.transform * outline).elements().iter().copied());
        }
        seen.remove(name);
        Ok(path)
    }
    resolve(glyph, layer_at, &mut HashSet::new())
}

mod glyph_transactions;
pub use glyph_transactions::{CanonicalGlyphTransaction, GlyphTransactionError};
mod constructors;
mod edit_transactions;
pub use edit_transactions::{
    BoundsAlignment, CanonicalDocumentEditTransaction, DocumentEditChangedObject,
    DocumentEditHistoryReplayOutcome, DocumentEditObjectKind, DocumentEditOperation,
    DocumentEditTransactionError, DocumentEditTransactionOutcome, DocumentLayerEdit,
    EditHistoryGroupId, EditHistoryGroupState,
};
use edit_transactions::{Checkpoint, Scope};
mod history_api;
mod import_error;
mod interpolation_error;
pub use interpolation_error::InterpolationError;
mod proposal_transactions;
mod save_as;
mod source_io;
pub use source_io::{LayoutSnapshot, ReviewedDiskChanges};
#[path = "../sources.rs"]
mod sources;
pub use import_error::{DesignspaceOpenError, ProjectImportError, SourceError};

/// One designspace axis, in design coordinates.
#[derive(Debug, Clone)]
pub struct AxisInfo {
    /// User-coordinate axis and its validated mapping.
    pub user: super::axis::Axis,
    /// Axis name as written in the designspace.
    pub name: String,
    /// Four-letter OpenType axis tag.
    pub tag: Arc<str>,
    /// Minimum value in design coordinates.
    pub min: f64,
    /// Default value in design coordinates.
    pub default: f64,
    /// Maximum value in design coordinates.
    pub max: f64,
}

/// Read-only source metadata without exposing its compatibility font projection.
#[derive(Clone, Copy, Debug)]
pub struct SourceView<'a> {
    id: SourceId,
    name: &'a str,
    location: &'a Location,
    path: &'a Path,
    default_layer_name: &'a str,
}

impl<'a> SourceView<'a> {
    /// Stable identity of this source.
    pub fn id(self) -> SourceId {
        self.id
    }

    /// Display name of this source.
    pub fn name(self) -> &'a str {
        self.name
    }

    /// Normalized design location of this source.
    pub fn location(self) -> &'a Location {
        self.location
    }

    /// Persistence destination for this source.
    pub fn path(self) -> &'a Path {
        self.path
    }

    /// Stable address of this source's default layer.
    pub fn default_layer(self) -> LayerId {
        LayerId {
            source: self.id,
            name: self.default_layer_name.to_owned(),
        }
    }
}

/// Canonical geometry and mark metadata for one default-layer glyph.
/// Display palettes are resolved by the consumer rather than the document.
#[derive(Clone, Debug)]
pub struct CanonicalGlyphEntry {
    name: Arc<str>,
    codepoints: Arc<[u32]>,
    advance: f64,
    outline: Arc<BezPath>,
    ink: Rect,
    mark_label: Option<Arc<str>>,
    mark_color: Option<MarkColor>,
}

impl CanonicalGlyphEntry {
    /// Glyph name in the canonical document.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// First Unicode scalar, used for grid sorting and labels.
    pub fn codepoint(&self) -> Option<char> {
        self.codepoints.first().copied().and_then(char::from_u32)
    }

    /// All Unicode scalars assigned to this glyph.
    pub fn codepoints(&self) -> &Arc<[u32]> {
        &self.codepoints
    }

    /// Exact horizontal advance.
    pub fn advance(&self) -> f64 {
        self.advance
    }

    /// Complete rendered outline, including resolved components.
    pub fn outline(&self) -> &Arc<BezPath> {
        &self.outline
    }

    /// Bounds of the rendered outline, or `Rect::ZERO` when empty.
    pub fn ink(&self) -> Rect {
        self.ink
    }

    /// Exact semantic mark label stored on the glyph layer, including custom labels.
    pub fn mark_label(&self) -> Option<&str> {
        self.mark_label.as_deref()
    }

    /// Typed mark color stored on the glyph layer, independent of any display palette.
    pub fn mark_color(&self) -> Option<MarkColor> {
        self.mark_color
    }
}

/// Result of applying one canonical document edit draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentEditOutcome {
    /// The draft matched the current layer exactly and did not commit.
    Unchanged {
        /// Current document revision, unchanged by this operation.
        revision: u64,
    },
    /// The draft committed atomically and invalidated revision-dependent data.
    Changed {
        /// Document revision after the commit.
        revision: u64,
        /// Exact invalidation scope produced by the transaction.
        change: DocumentChange,
    },
}

/// Result of replaying one Project-owned canonical history step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentHistoryReplayOutcome {
    /// The addressed history pile had no step in the requested direction.
    Empty {
        /// Current document revision, unchanged by this operation.
        revision: u64,
    },
    /// The step committed and produced this exact invalidation scope.
    Changed {
        /// Document revision after the replay.
        revision: u64,
        /// Exact layers and metadata invalidated by the replay.
        change: DocumentChange,
    },
}

/// An owned canonical layer edit based on one guarded document snapshot.
///
/// Callers may clone and mutate the draft without borrowing Project. Commit succeeds only while
/// the addressed live layer still equals the captured base and records one Project-owned history
/// step for a real change.
#[derive(Clone, Debug)]
pub struct CanonicalLayerTransaction {
    base: super::CanonicalLayerSnapshot,
    draft: super::LayerEditDraft,
}

impl CanonicalLayerTransaction {
    /// Stable glyph-layer address captured when this transaction began.
    pub fn address(&self) -> &GlyphLayerAddress {
        self.base.address()
    }

    /// Read the owned canonical edit draft.
    pub fn draft(&self) -> &super::LayerEditDraft {
        &self.draft
    }

    /// Mutate the owned canonical edit draft.
    pub fn draft_mut(&mut self) -> &mut super::LayerEditDraft {
        &mut self.draft
    }
}

/// Why a guarded canonical layer-history replay could not commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentHistoryError {
    /// The stable glyph-layer address no longer exists.
    MissingLayer(GlyphLayerAddress),
    /// The live layer no longer equals the history entry's expected state.
    StaleLayer(GlyphLayerAddress),
    /// A snapshot captured for another glyph-layer address was supplied.
    AddressMismatch(GlyphLayerAddress),
}

/// Why a guarded whole-source metadata replay could not commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentSourceMetadataHistoryError {
    /// The live project or replacement has a different stable source set.
    SourceSetMismatch,
    /// Source metadata changed after the history entry was recorded.
    Stale,
}

impl std::fmt::Display for DocumentSourceMetadataHistoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SourceSetMismatch => {
                formatter.write_str("canonical source metadata has a different source set")
            }
            Self::Stale => formatter.write_str("canonical source metadata changed after capture"),
        }
    }
}

impl std::error::Error for DocumentSourceMetadataHistoryError {}

impl std::fmt::Display for DocumentHistoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingLayer(address) => write!(
                formatter,
                "glyph layer {} at {} no longer exists",
                address.glyph, address.layer.name
            ),
            Self::StaleLayer(address) => write!(
                formatter,
                "glyph layer {} at {} changed after the history entry",
                address.glyph, address.layer.name
            ),
            Self::AddressMismatch(address) => write!(
                formatter,
                "a snapshot belongs to another glyph layer than {} at {}",
                address.glyph, address.layer.name
            ),
        }
    }
}

impl std::error::Error for DocumentHistoryError {}

/// Invalidation scope produced by one committed document transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentChange {
    affected_layers: Vec<GlyphLayerAddress>,
    dependent_layers: Vec<GlyphLayerAddress>,
    source_metadata: Vec<SourceId>,
    geometry: bool,
    metrics: bool,
    metadata: bool,
    compilation: bool,
}

impl DocumentChange {
    /// Layers directly mutated by the transaction.
    pub fn affected_layers(&self) -> &[GlyphLayerAddress] {
        &self.affected_layers
    }

    /// Layers whose components reference a directly affected glyph.
    pub fn dependent_layers(&self) -> &[GlyphLayerAddress] {
        &self.dependent_layers
    }

    /// Sources whose source-wide metadata changed.
    pub fn source_metadata(&self) -> &[SourceId] {
        &self.source_metadata
    }

    /// Whether ordinary geometry or component transforms changed.
    pub fn geometry_changed(&self) -> bool {
        self.geometry
    }

    /// Whether exact horizontal or vertical metrics changed.
    pub fn metrics_changed(&self) -> bool {
        self.metrics
    }

    /// Whether layer, object or source metadata changed.
    pub fn metadata_changed(&self) -> bool {
        self.metadata
    }

    /// Whether derived compilation data must be rebuilt.
    pub fn requires_compilation(&self) -> bool {
        self.compilation
    }
}

#[derive(Debug)]
/// An open variable font with canonical glyph-local layers and source metadata.
/// Source-format codec values exist only at explicit import and persistence boundaries.
pub struct Project {
    /// Glyph-free persistence state in canonical source display order.
    sources: Vec<SourceState>,
    /// Undo can restore removed masters whose UFOs and payloads still exist on disk.
    removed_sources: HashMap<SourceId, SourceState>,
    pub(super) variable: VariableData,
    edit_transaction_history: edit_transactions::EditTransactionHistory,
    /// Index into `sources` of the source being edited.
    pub(super) active: usize,
    /// Style names for the master switcher, one per master.
    master_names: Vec<Arc<str>>,
    /// The designspace axes, empty for a single UFO.
    pub(super) axes: Vec<AxisInfo>,
    /// Normalized (-1..1) location of each master, by axis name.
    master_locations: Vec<Location>,
    /// Font-wide variation model; glyph interpolation uses its own participating sources.
    pub(super) model: Option<VariationModel>,
    /// Current preview location, normalized, by axis name.
    pub(super) location: Location,
    /// Per-glyph master point-compatibility (designspaces only).
    pub(super) compat: super::variable::shared::Shared<HashMap<String, bool>>,
    /// Original source path used to choose export and new-source destinations.
    /// Compilation reads the live document rather than this file.
    /// `None` until a new project has a home on disk.
    pub(super) export_source: Option<PathBuf>,
    /// Named designspace instances: style name and normalized
    /// location, for the Instances rows under the axis sliders.
    pub(super) instances: Vec<(Arc<str>, Location)>,
    /// Source or instance edits not yet written to the Designspace file.
    pub(super) ds_dirty: bool,
    /// Exact Designspace XML last opened or published by this project.
    designspace_revision: Option<super::persistence::Revision>,
    /// Native source revision that the preserved GLIF byte guards describe.
    pub(super) native_save_revision: Option<u64>,
    /// Sparse "brace" sources: per-glyph intermediate masters living
    /// in a named layer of a master UFO at their own location. In
    /// the designspace these are sources with a `layer` attribute.
    pub(super) brace: Vec<BraceSource>,
    /// Independent, session-only experimental versions of live masters.
    pub(super) experiments: super::experiments::Experiments,
    /// The Glyphs file, Fontra folder, or lilufo source this project opened from, which Save
    /// writes back to directly in memory without any UFO working copy on disk.
    pub(super) foreign_source: Option<ForeignSource>,
    foreign_document: ForeignDocument,
    /// In-memory relative feature include files bundled inside a non-UFO source (such as lilufo).
    pub(super) bundled_feature_includes: BTreeMap<PathBuf, Arc<str>>,
    /// What the conversion from a foreign source could not read.
    pub(super) import_warnings: Vec<String>,
}

#[derive(Debug, Clone)]
/// One sparse intermediate source (a Glyphs brace layer).
pub struct BraceSource {
    /// Index into `masters`: the UFO holding the layer.
    pub master: usize,
    /// The UFO layer name. Glyphs writes `{500}`.
    pub layer: String,
    /// Normalized location.
    pub location: Location,
}

/// Which Glyphs form a path names, if either.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GlyphsSource {
    /// A single `.glyphs` file.
    File,
    /// A `.glyphspackage` directory.
    Package,
    /// Not a Glyphs path.
    Neither,
}

/// Read a `.glyphspackage` into the entries the importer wants: paths
/// relative to the package root, so `glyphs/A.glyph` stays
/// `glyphs/A.glyph`.
pub fn read_glyphspackage(root: &Path) -> Result<HashMap<String, String>, String> {
    pub(crate) fn walk(
        dir: &Path,
        root: &Path,
        out: &mut HashMap<String, String>,
    ) -> Result<(), String> {
        for entry in std::fs::read_dir(dir).map_err(|e| format!("{e}"))? {
            let path = entry.map_err(|e| format!("{e}"))?.path();
            if path.is_dir() {
                walk(&path, root, out)?;
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                // Anything that is not UTF-8 is not part of the
                // source; skip it rather than failing the open.
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| format!("{e}"))?
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, text);
            }
        }
        Ok(())
    }
    let mut out = HashMap::new();
    walk(root, root, &mut out)?;
    if out.is_empty() {
        return Err(format!("{} is empty", root.display()));
    }
    Ok(out)
}

impl Project {
    /// Index of the default master source in the designspace.
    pub fn default_source_index(&self) -> usize {
        self.document_designspace()
            .and_then(|designspace| {
                designspace.sources().iter().find_map(|source| {
                    source
                        .location
                        .to_normalized(designspace.axes())
                        .ok()?
                        .values()
                        .all(|value| value.abs() < 1e-9)
                        .then(|| self.source_index(source.id()))
                        .flatten()
                })
            })
            .unwrap_or(0)
    }

    /// Apply shared feature text to the default source without rewriting other sources.
    pub fn set_feature_text(&mut self, text: String) -> bool {
        let id = self
            .source_id(self.default_source_index())
            .expect("default source identity");
        matches!(
            self.edit_document_source_metadata(id, |draft| {
                draft.set_feature_text(text);
                Ok(())
            }),
            Ok(DocumentEditOutcome::Changed { .. })
        )
    }

    /// The canonical Babelfont geometry shared by all sources and compiler snapshots.
    pub(super) fn variable_font(&self) -> babelfont::Font {
        self.variable.compiler_font()
    }

    /// Put `location` back on a master, for a master switch.
    pub fn snap_location_to_master(&mut self, master: usize) {
        let Some(source) = self.source_id(master) else {
            return;
        };
        let Some(designspace) = self.document_designspace() else {
            self.location = Location::new();
            return;
        };
        if let Some(there) = designspace
            .sources()
            .iter()
            .find(|candidate| candidate.id() == source)
            .and_then(|source| source.location.to_normalized(designspace.axes()).ok())
        {
            self.location = there;
        }
    }

    /// File → New Font: one master from the default [`super::standard::DesignStandard::FontGarden`]
    /// template. The source path is where Save will write; Save As picks it.
    pub fn new_font(path: PathBuf) -> Self {
        Self::new_font_with_standard(path, super::standard::DesignStandard::default())
    }

    /// Build a new single-source template initialized to `standard`.
    pub fn new_font_with_standard(
        path: PathBuf,
        standard: super::standard::DesignStandard,
    ) -> Self {
        Self::new_canonical_font_with_standard(path, "Untitled", "Regular", 400, standard)
            .expect("the checked-in new-font template is valid")
    }

    /// Canonicalize one transient format-adapter source.
    ///
    /// Invalid metadata is returned to the caller; decoded UFO data is not assumed valid.
    pub fn from_source(input: SourceInput) -> Result<Self, ProjectImportError> {
        let name = input
            .font
            .font_info
            .style_name
            .clone()
            .unwrap_or_else(|| "Regular".into());
        let variable = super::persistence::ufo_codec::decode_source(&input.font)?;
        let mut project =
            Self::single_source(variable, SourceState::from_input(input), name.into());
        project.compute_compat();
        Ok(project)
    }

    /// A project of one source, with empty histories and no designspace projections.
    fn single_source(variable: VariableData, source: SourceState, name: Arc<str>) -> Self {
        Self {
            variable,
            edit_transaction_history: edit_transactions::EditTransactionHistory::default(),
            sources: vec![source],
            removed_sources: HashMap::new(),
            active: 0,
            master_names: vec![name],
            axes: Vec::new(),
            master_locations: vec![Location::new()],
            model: None,
            location: Location::new(),
            compat: super::variable::shared::Shared::default(),
            export_source: None,
            instances: Vec::new(),
            ds_dirty: false,
            native_save_revision: None,
            designspace_revision: None,
            brace: Vec::new(),
            experiments: super::experiments::Experiments::default(),
            foreign_source: None,
            foreign_document: ForeignDocument::default(),
            bundled_feature_includes: BTreeMap::new(),
            import_warnings: Vec::new(),
        }
    }

    /// Store in-memory feature include files bundled inside a non-UFO document.
    pub(crate) fn set_bundled_feature_includes(&mut self, includes: BTreeMap<PathBuf, Arc<str>>) {
        self.bundled_feature_includes = includes;
    }

    /// Bind this in-memory project directly to a non-UFO document path with no UFO working copy.
    pub(crate) fn attach_direct_foreign(
        &mut self,
        path: PathBuf,
        source: ForeignSource,
        document: ForeignDocument,
        warnings: Vec<String>,
    ) {
        let base_dir = if path.is_dir() {
            path.clone()
        } else {
            path.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        };
        for (index, state) in self.sources.iter_mut().enumerate() {
            let name = state
                .source_path
                .file_name()
                .map(std::ffi::OsStr::to_os_string)
                .unwrap_or_else(|| std::ffi::OsString::from(format!("source-{index}.ufo")));
            state.source_path = base_dir.join(name);
            state.preserved_files = Arc::default();
            state.dirty = false;
        }
        self.ds_dirty = false;
        self.designspace_revision = None;
        self.native_save_revision = None;
        self.export_source = Some(path);
        self.foreign_source = Some(source);
        self.foreign_document = document;
        self.import_warnings = warnings;
    }

    /// Assemble a designspace project; `load_master` maps a source
    /// filename to its font model (filesystem or in-memory host).
    pub fn from_designspace(
        doc: norad::designspace::DesignSpaceDocument,
        load_source: impl FnMut(&str) -> Result<SourceInput, String>,
    ) -> Result<Self, DesignspaceOpenError> {
        Self::from_designspace_with_variable(doc, load_source, None, None)
    }

    pub(crate) fn from_checked_designspace(
        checked: crate::font::persistence::designspace::CheckedDesignspace,
        load_source: impl FnMut(&str) -> Result<SourceInput, String>,
    ) -> Result<Self, DesignspaceOpenError> {
        Self::from_designspace_with_variable(
            checked.document,
            load_source,
            None,
            Some(checked.directives),
        )
    }

    fn from_designspace_with_variable(
        doc: norad::designspace::DesignSpaceDocument,
        mut load_source: impl FnMut(&str) -> Result<SourceInput, String>,
        canonical_variable: Option<VariableData>,
        directives: Option<crate::font::persistence::designspace::LegacyDirectives>,
    ) -> Result<Self, DesignspaceOpenError> {
        let mut names = HashSet::new();
        let mut tags = HashSet::new();
        let mut axes = Vec::new();
        for a in &doc.axes {
            if !names.insert(a.name.clone()) || !tags.insert(a.tag.clone()) {
                return Err(DesignspaceOpenError::DuplicateAxis);
            }
            if a.values.as_ref().is_some_and(|values| !values.is_empty()) {
                return Err(DesignspaceOpenError::DiscreteAxis(a.name.clone()));
            }
            let mut map: Vec<_> = a
                .map
                .iter()
                .flatten()
                .map(|m| (m.input, m.output))
                .collect();
            map.sort_by(|a, b| a.0.total_cmp(&b.0));
            let user = super::axis::Axis {
                name: a.name.clone(),
                tag: a.tag.clone(),
                min: a.minimum.unwrap_or(a.default),
                default: a.default,
                max: a.maximum.unwrap_or(a.default),
                map,
            };
            user.validate().map_err(DesignspaceOpenError::InvalidAxis)?;
            axes.push(AxisInfo {
                name: a.name.clone(),
                tag: a.tag.clone().into(),
                min: user.user_to_design(user.min),
                default: user.user_to_design(user.default),
                max: user.user_to_design(user.max),
                user,
            });
        }
        let normalize = |dimensions: &[norad::designspace::Dimension]| -> Result<Location, DesignspaceOpenError> {
            let mut seen = HashSet::new();
            for dimension in dimensions {
                if !names.contains(&dimension.name) || !seen.insert(&dimension.name) {
                    return Err(DesignspaceOpenError::InvalidLocation(format!(
                        "unknown or duplicate source axis {}",
                        dimension.name
                    )));
                }
                if dimension.yvalue.is_some()
                    || (dimension.xvalue.is_some() && dimension.uservalue.is_some())
                {
                    return Err(DesignspaceOpenError::InvalidLocation(format!(
                        "{}: anisotropic or ambiguous source coordinates are unsupported",
                        dimension.name
                    )));
                }
                if dimension.xvalue.is_none() && dimension.uservalue.is_none() {
                    return Err(DesignspaceOpenError::InvalidLocation(format!("{}: missing coordinate value", dimension.name)));
                }
                if dimension
                    .xvalue
                    .or(dimension.uservalue)
                    .is_some_and(|value| !value.is_finite())
                {
                    return Err(DesignspaceOpenError::InvalidLocation(format!("{}: non-finite source coordinate", dimension.name)));
                }
            }
            Ok(axes
                .iter()
                .map(|axis| {
                    let dimension = dimensions.iter().find(|d| d.name == axis.name);
                    let value = if let Some(user) = dimension.and_then(|d| d.uservalue) {
                        axis.user.user_to_normalized(user)
                    } else {
                        axis.user.design_to_normalized(
                            dimension.and_then(|d| d.xvalue).unwrap_or(axis.default),
                        )
                    };
                    (axis.name.clone(), value)
                })
                .collect())
        };
        for instance in &doc.instances {
            normalize(&instance.location)?;
        }
        let mut inputs = Vec::new();
        let mut master_names = Vec::new();
        let mut master_locations = Vec::new();
        let mut files = Vec::new();
        for source in doc.sources.iter().filter(|s| s.layer.is_none()) {
            if files.contains(&source.filename) {
                return Err(DesignspaceOpenError::DuplicateFullSource(
                    source.filename.clone(),
                ));
            }
            let location = normalize(&source.location)?;
            if master_locations.contains(&location) {
                return Err(DesignspaceOpenError::DuplicateLocation);
            }
            inputs.push(load_source(&source.filename).map_err(|reason| {
                DesignspaceOpenError::LoadSource {
                    filename: source.filename.clone(),
                    reason,
                }
            })?);
            files.push(source.filename.clone());
            master_names.push(
                source
                    .stylename
                    .clone()
                    .unwrap_or_else(|| source.filename.clone())
                    .into(),
            );
            master_locations.push(location);
        }
        if inputs.is_empty() {
            return Err(DesignspaceOpenError::MissingFullSource);
        }
        let default_index = master_locations
            .iter()
            .position(|loc| loc.values().all(|v| v.abs() < 1e-9))
            .ok_or(DesignspaceOpenError::MissingDefault)?;
        let mut brace = Vec::new();
        for source in doc.sources.iter().filter(|s| s.layer.is_some()) {
            let layer = source.layer.as_ref().expect("filtered layer source");
            let master = files
                .iter()
                .position(|file| file == &source.filename)
                .ok_or_else(|| DesignspaceOpenError::MissingLayerSource(source.filename.clone()))?;
            if inputs[master].font.layers.get(layer).is_none() {
                return Err(DesignspaceOpenError::MissingLayer {
                    filename: source.filename.clone(),
                    layer: layer.clone(),
                });
            }
            brace.push(BraceSource {
                master,
                layer: layer.clone(),
                location: normalize(&source.location)?,
            });
        }
        let mut variable = match canonical_variable {
            Some(variable) => variable,
            None => super::persistence::ufo_codec::decode_sources(
                inputs.iter().map(|source| &source.font),
            )
            .map_err(DesignspaceOpenError::InvalidSource)?,
        };
        if variable.source_ids.len() != inputs.len() {
            return Err(DesignspaceOpenError::SourceCountMismatch);
        }
        let source_identities = variable
            .source_ids
            .iter()
            .copied()
            .zip(inputs.iter())
            .map(|(source, input)| {
                (
                    source,
                    LayerId {
                        source,
                        name: input.font.default_layer().name().to_string(),
                    },
                )
            })
            .collect::<Vec<_>>();
        let mut canonical_designspace =
            super::model::designspace::CanonicalDesignspace::from_norad_with_source_identities(
                &doc,
                source_identities,
            )
            .map_err(DesignspaceOpenError::InvalidDesignspace)?;
        super::compiler::cross_axis::CrossAxisResolver::from_designspace(&canonical_designspace)
            .map_err(DesignspaceOpenError::InvalidDesignspace)?;
        if let Some(directives) = directives {
            canonical_designspace.set_legacy_directives(directives);
        }
        variable.install_designspace(canonical_designspace);
        let model = if inputs.len() > 1 || !brace.is_empty() {
            Some(
                VariationModel::new(&master_locations)
                    .map_err(DesignspaceOpenError::InvalidVariationModel)?,
            )
        } else {
            None
        };
        let location = axes.iter().map(|axis| (axis.name.clone(), 0.0)).collect();
        let mut sources = inputs.into_iter().map(SourceState::from_input);
        let first = sources.next().expect("full sources checked above");
        let mut project = Self::single_source(variable, first, Arc::from(""));
        project.sources.extend(sources);
        project.active = default_index;
        project.master_names = master_names;
        project.axes = axes;
        project.master_locations = master_locations;
        project.model = model;
        project.location = location;
        project.brace = brace;
        project.refresh_instances_from_doc();
        Ok(project)
    }

    fn document_glyph_signature(
        &self,
        source: SourceId,
        name: &str,
    ) -> Option<Vec<Vec<super::LayerPointType>>> {
        let layer = self.document_source(source)?.default_layer();
        Some(
            self.document_layer(name, &layer)?
                .contours()
                .map(|contour| contour.points().map(|point| point.point_type()).collect())
                .collect(),
        )
    }

    /// Why a glyph does not interpolate: the first master pair whose
    /// structure disagrees, with contour and point counts. None when
    /// compatible or single-master.
    pub fn compat_detail(&self, name: &str) -> Option<String> {
        let error = self
            .try_interpolated_layer_at(name, &Location::new())
            .err()?;
        let first_source = self.source_id(0)?;
        let first_sig = self.document_glyph_signature(first_source, name);
        let first_name = &self.master_names[0];
        let describe = |sig: &Option<Vec<Vec<super::LayerPointType>>>| match sig {
            None => "missing".to_string(),
            Some(contours) => {
                let points: usize = contours.iter().map(|c| c.len()).sum();
                format!("{}c · {}pt", contours.len(), points)
            }
        };
        for (index, master_name) in self.master_names.iter().enumerate().skip(1) {
            let sig = self
                .source_id(index)
                .and_then(|source| self.document_glyph_signature(source, name));
            if sig == first_sig {
                continue;
            }
            return Some(format!(
                "{first_name} {} · {master_name} {}",
                describe(&first_sig),
                describe(&sig),
            ));
        }
        Some(error)
    }

    /// Rebuild the Instances display rows (name + normalized
    /// location) from the designspace document.
    pub fn refresh_instances_from_doc(&mut self) {
        let Some(designspace) = self.document_designspace() else {
            return;
        };
        self.instances = designspace
            .instances()
            .iter()
            .map(|instance| {
                (
                    Arc::from(instance.display_name()),
                    instance
                        .location
                        .to_normalized(designspace.axes())
                        .expect("canonical instance location remains valid"),
                )
            })
            .collect();
    }

    /// Check one glyph's compatibility across all masters.
    pub fn check_compat(&self, name: &str) -> bool {
        self.try_interpolated_layer_at(name, &Location::new())
            .is_ok()
    }

    /// Recompute the whole compatibility map (load / reload).
    pub fn compute_compat(&mut self) {
        self.compat.clear();
        let names: Vec<String> = self.glyph_names().map(str::to_owned).collect();
        for name in names {
            let ok = self.check_compat(&name);
            self.compat.insert(name, ok);
        }
    }

    /// Recheck one glyph after editing.
    pub fn recheck_compat(&mut self, name: &str) {
        let ok = self.check_compat(name);
        self.compat.insert(name.to_string(), ok);
    }

    /// Rebuild a glyph from every source except the active master,
    /// evaluated at the active master's own location.
    ///
    /// This repairs one broken master from the others. With one
    /// other source it is a straight copy. This is Re-Interpolate in
    /// Glyphs.
    pub fn reinterpolate_document_layer(
        &mut self,
        glyph_name: &str,
        source: SourceId,
    ) -> Result<DocumentEditOutcome, String> {
        let (target_layer, target) = {
            let designspace = self
                .document_designspace()
                .ok_or("re-interpolate requires a variable document")?;
            let descriptor = designspace
                .sources()
                .iter()
                .find(|candidate| candidate.id() == source)
                .ok_or("source is not in the canonical Designspace")?;
            (
                descriptor.default_layer.clone(),
                descriptor.location.to_normalized(designspace.axes())?,
            )
        };
        let address = GlyphLayerAddress {
            glyph: glyph_name.to_owned(),
            layer: target_layer,
        };
        let mut transaction = self
            .begin_document_layer_transaction(&address)
            .map_err(|error| error.to_string())?;
        {
            let (layers, locations) = self.interpolation_layers(glyph_name, Some(source))?;
            if layers.len() == 1 {
                transaction
                    .draft_mut()
                    .replace_layer_contours(layers[0])
                    .map_err(|error| error.to_string())?;
            } else {
                let interpolated =
                    super::interpolation::interpolate_layers(&layers, &locations, &target)?;
                transaction
                    .draft_mut()
                    .replace_interpolated_contours(&interpolated)
                    .map_err(|error| error.to_string())?;
            }
        }
        self.commit_document_layer_transaction(transaction)
            .map_err(|error| error.to_string())
    }

    /// The current instance's path and advance, resolving every component at that location.
    pub fn interpolated_glyph(&self, glyph_name: &str) -> Option<(BezPath, f64)> {
        if self.location.values().all(|value| value.abs() < 1e-9) {
            return None;
        }
        let location = self.effective_preview_location();
        let layer = self.try_interpolated_layer_at(glyph_name, &location).ok()?;
        Some((
            self.interpolated_outline_at(glyph_name, &location).ok()?,
            layer.width,
        ))
    }

    /// Resolve an interpolated outline, failing on missing or cyclic components.
    pub fn interpolated_outline_at(
        &self,
        glyph_name: &str,
        location: &Location,
    ) -> Result<BezPath, InterpolationError> {
        resolve_component_outline(glyph_name, &mut |name| {
            self.try_interpolated_layer_at(name, location)
        })
        .map_err(|reason| InterpolationError::Outline {
            glyph: glyph_name.to_owned(),
            reason,
        })
    }

    /// Contour geometry for a read-only outline preview at `location`.
    pub fn interpolated_contours_at(
        &self,
        glyph_name: &str,
        location: &Location,
    ) -> Result<Vec<PreviewContour>, InterpolationError> {
        let layer = self
            .try_interpolated_layer_at(glyph_name, location)
            .map_err(|reason| InterpolationError::Outline {
                glyph: glyph_name.to_owned(),
                reason,
            })?;
        Ok(layer
            .contours()
            .map(|contour| {
                contour
                    .points
                    .iter()
                    .map(|point| PreviewPoint {
                        position: point.position,
                        point_type: point.point_type,
                        smooth: point.smooth,
                    })
                    .collect()
            })
            .collect())
    }

    /// Interpolate resolved glyph-pair kerning, including each source's group fallback.
    pub fn interpolated_kerning_at(
        &self,
        left: &str,
        right: &str,
        location: &Location,
    ) -> Result<f64, InterpolationError> {
        let Some(designspace) = self.document_designspace() else {
            let source = self
                .document_sources()
                .next()
                .ok_or(InterpolationError::MissingSource)?;
            return Ok(self
                .document_font_metadata(source.id())
                .expect("source identity retains canonical metadata")
                .resolved_kerning(left, right)
                .unwrap_or(0.0));
        };
        if location.keys().any(|name| {
            !designspace
                .axes()
                .iter()
                .any(|axis| &axis.coordinates.name == name)
        }) || location.values().any(|value| !value.is_finite())
        {
            return Err(InterpolationError::InvalidKerningLocation);
        }
        let values: Vec<_> = designspace
            .sources()
            .iter()
            .map(|source| {
                vec![
                    self.document_font_metadata(source.id())
                        .expect("source identity retains canonical metadata")
                        .resolved_kerning(left, right)
                        .unwrap_or(0.0),
                ]
            })
            .collect();
        if values.iter().flatten().any(|value| !value.is_finite()) {
            return Err(InterpolationError::NonFiniteKerning);
        }
        if values.len() == 1 {
            return Ok(values[0][0]);
        }
        let locations = designspace
            .sources()
            .iter()
            .map(|source| source.location.to_normalized(designspace.axes()))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(VariationModel::new(&locations)?.interpolate(&values, location)?[0])
    }

    pub(crate) fn interpolation_codec_parts(
        &self,
        glyph_name: &str,
        location: &Location,
    ) -> Result<
        (
            super::interpolation::InterpolatedLayer,
            super::LayerView<'_>,
        ),
        String,
    > {
        let interpolated = self.try_interpolated_layer_at(glyph_name, location)?;
        let (layers, locations) = self.interpolation_layers(glyph_name, None)?;
        let default = locations
            .iter()
            .position(|source| source.values().all(|value| value.abs() < 1e-9))
            .ok_or("glyph has no layer at the default location")?;
        let base = layers
            .get(default)
            .copied()
            .ok_or("missing default layer")?;
        Ok((interpolated, base))
    }

    pub(crate) fn try_interpolated_layer_at(
        &self,
        glyph_name: &str,
        location: &Location,
    ) -> Result<super::interpolation::InterpolatedLayer, String> {
        self.try_interpolated_layer_with_hoi(glyph_name, location, &self.hoi_trajectories()?)
    }

    pub(crate) fn try_interpolated_layer_with_hoi(
        &self,
        glyph_name: &str,
        location: &Location,
        records: &[super::model::hoi_trajectories::HoiTrajectory],
    ) -> Result<super::interpolation::InterpolatedLayer, String> {
        self.require_evaluable_hoi_records(Some(glyph_name), records)?;
        let axes = self
            .document_designspace()
            .map(super::model::designspace::CanonicalDesignspace::axes)
            .unwrap_or_default();
        if location
            .keys()
            .any(|name| !axes.iter().any(|axis| &axis.coordinates.name == name))
        {
            return Err("interpolation references an unknown axis".into());
        }
        let (layers, locations) = self.interpolation_layers(glyph_name, None)?;
        let mut interpolated =
            super::interpolation::interpolate_layers(&layers, &locations, location)?;
        self.apply_hoi_trajectories(glyph_name, location, &mut interpolated, records)?;
        Ok(interpolated)
    }

    fn interpolation_layers(
        &self,
        glyph_name: &str,
        excluding: Option<SourceId>,
    ) -> Result<(Vec<super::LayerView<'_>>, Vec<Location>), String> {
        let sources = self.glyph_sources(glyph_name)?;
        let mut layers = Vec::new();
        let mut locations = Vec::new();
        for source in sources {
            if excluding == Some(source.layer.source) {
                continue;
            }
            layers.push(
                self.document_layer(glyph_name, &source.layer)
                    .expect("validated source layer"),
            );
            locations.push(source.location);
        }
        Ok((layers, locations))
    }

    /// The sources participating in one glyph, independent of active editor selection.
    /// Missing non-default layers are sparse; auxiliary layers are not sources.
    pub fn glyph_sources(&self, glyph_name: &str) -> Result<Vec<GlyphSource>, InterpolationError> {
        let glyph = self
            .variable_glyph(glyph_name)
            .ok_or_else(|| InterpolationError::UnknownGlyph(glyph_name.to_owned()))?;
        let Some(designspace) = self.document_designspace() else {
            let source = self
                .document_sources()
                .next()
                .ok_or(InterpolationError::MissingSource)?;
            let layer = source.default_layer();
            return Ok(glyph
                .has_layer(&layer)
                .then_some(GlyphSource {
                    layer,
                    location: Location::new(),
                })
                .into_iter()
                .collect());
        };
        let mut sources = Vec::new();
        for entry in designspace.source_order() {
            let (layer, location) = match entry {
                super::model::designspace::SourceOrderEntry::Full(id) => {
                    let source = designspace
                        .sources()
                        .iter()
                        .find(|source| source.id() == *id)
                        .expect("canonical source order retains full sources");
                    (
                        source.default_layer.clone(),
                        source.location.to_normalized(designspace.axes())?,
                    )
                }
                super::model::designspace::SourceOrderEntry::Sparse(id) => {
                    let source = designspace
                        .sparse_sources()
                        .iter()
                        .find(|source| &source.layer == id)
                        .expect("canonical source order retains sparse sources");
                    (
                        source.layer.clone(),
                        source.location.to_normalized(designspace.axes())?,
                    )
                }
            };
            if glyph.has_layer(&layer) {
                sources.push(GlyphSource { layer, location });
            }
        }
        Ok(sources)
    }

    /// The masters at the low and high end of the first axis (by
    /// normalized location), for HOI endpoints.
    pub fn axis_end_masters(&self) -> Option<(usize, usize)> {
        let (lo, hi) = self.axis_end_sources()?;
        Some((self.source_index(lo)?, self.source_index(hi)?))
    }

    fn axis_end_sources(&self) -> Option<(SourceId, SourceId)> {
        let designspace = self.document_designspace()?;
        let axis = designspace.axes().first()?;
        if designspace.sources().len() < 2 {
            return None;
        }
        let value = |index: usize| designspace.sources()[index].location.normalized(axis);
        let lo = (0..designspace.sources().len()).min_by(|&a, &b| value(a).total_cmp(&value(b)))?;
        let hi = (0..designspace.sources().len()).max_by(|&a, &b| value(a).total_cmp(&value(b)))?;
        (lo != hi).then(|| {
            (
                designspace.sources()[lo].id(),
                designspace.sources()[hi].id(),
            )
        })
    }

    /// Sample every point's position at `steps + 1` equal stops
    /// along the first axis, min to max.
    ///
    /// Sampling goes through the same per-glyph model the ghost
    /// uses, so brace layers bend the trajectories. The outer index
    /// is the point, in flattened contour order; the inner is the
    /// stop.
    pub fn trajectory_samples(
        &self,
        glyph_name: &str,
        steps: usize,
    ) -> Option<Vec<Vec<kurbo::Point>>> {
        let designspace = self.document_designspace()?;
        (designspace.sources().len() > 1).then_some(())?;
        let axis = designspace.axes().first()?;
        let resolver =
            super::compiler::cross_axis::CrossAxisResolver::from_designspace(designspace)
                .ok()
                .flatten();
        let mut per_point: Vec<Vec<kurbo::Point>> = Vec::new();
        for step in 0..=steps {
            let t = step as f64 / steps as f64;
            let design =
                axis.design_minimum() + (axis.design_maximum() - axis.design_minimum()) * t;
            let mut location = self.location.clone();
            location.insert(
                axis.coordinates.name.clone(),
                crate::font::var_model::normalize_value(
                    design,
                    axis.design_minimum(),
                    axis.design_default(),
                    axis.design_maximum(),
                ),
            );
            if let Some(resolver) = &resolver {
                location =
                    remap_preview_location(designspace, resolver, &location).unwrap_or(location);
            }
            let layer = self.try_interpolated_layer_at(glyph_name, &location).ok()?;
            let mut flat = Vec::new();
            for contour in layer.contours() {
                for point in &contour.points {
                    flat.push(point.position);
                }
            }
            if per_point.is_empty() {
                per_point = flat.into_iter().map(|p| vec![p]).collect();
            } else {
                if flat.len() != per_point.len() {
                    return None;
                }
                for (track, p) in per_point.iter_mut().zip(flat) {
                    track.push(p);
                }
            }
        }
        Some(per_point)
    }

    /// The glyph a designspace rule shows at the current preview
    /// location, if any: bracket layers and shape switches.
    ///
    /// A rule applies when every condition of any condition set
    /// holds; an empty condition set always holds.
    pub fn rule_substitute(&self, glyph_name: &str) -> Option<String> {
        let designspace = self.document_designspace()?;
        let effective = self.effective_preview_location();
        // Current location in design coordinates.
        let design: HashMap<_, _> = designspace
            .axes()
            .iter()
            .map(|axis| {
                let normalized = effective
                    .get(&axis.coordinates.name)
                    .copied()
                    .unwrap_or(0.0);
                (
                    axis.id(),
                    crate::font::var_model::denormalize_value(
                        normalized,
                        axis.design_minimum(),
                        axis.design_default(),
                        axis.design_maximum(),
                    ),
                )
            })
            .collect();
        let mut result = glyph_name.to_owned();
        for rule in designspace.rules() {
            let applies = rule.condition_sets.iter().any(|set| {
                set.conditions.iter().all(|condition| {
                    let Some(&value) = design.get(&condition.axis) else {
                        return false;
                    };
                    condition.minimum.is_none_or(|minimum| value >= minimum)
                        && condition.maximum.is_none_or(|maximum| value <= maximum)
                })
            });
            if applies
                && let Some(sub) = rule
                    .substitutions
                    .iter()
                    .find(|substitution| substitution.name == result)
            {
                result.clone_from(&sub.replacement);
            }
        }
        (result != glyph_name).then_some(result)
    }

    /// Stable identity of the source at a display index.
    pub fn source_id(&self, index: usize) -> Option<SourceId> {
        self.variable.source_ids.get(index).copied()
    }

    /// Current display index of a stable source identity.
    pub fn source_index(&self, id: SourceId) -> Option<usize> {
        self.variable
            .source_ids
            .iter()
            .position(|candidate| *candidate == id)
    }

    /// The variable glyph, independent of the active source or preview location.
    pub fn variable_glyph(&self, name: &str) -> Option<&VariableGlyph> {
        self.variable.glyphs.get(name)
    }

    /// Read one glyph and its canonical layers without constructing UFO values.
    pub fn document_glyph(&self, name: &str) -> Option<GlyphView<'_>> {
        self.variable.glyph_view(name)
    }

    /// Read one canonical layer without constructing a UFO glyph.
    pub fn document_layer(&self, name: &str, layer: &LayerId) -> Option<super::LayerView<'_>> {
        self.variable.layer_view(name, layer)
    }

    /// Smart axes declared by one canonical component-source layer.
    pub fn document_smart_component_axes(
        &self,
        name: &str,
        layer: &LayerId,
    ) -> Option<&super::model::smart_components::SmartComponentAxes> {
        self.document_layer(name, layer)?.smart_component_axes()
    }

    /// One smart-axis value bound to a stable component in a canonical layer.
    pub fn document_smart_component_value(
        &self,
        address: &GlyphLayerAddress,
        component: super::ComponentId,
        axis: &str,
    ) -> Option<f64> {
        self.document_layer(&address.glyph, &address.layer)?
            .smart_component_value(component, axis)
    }

    /// Exact pole-selection metadata for one canonical smart-component source layer.
    pub fn document_smart_component_pole(
        &self,
        name: &str,
        layer: &LayerId,
    ) -> Option<&super::model::smart_components::SmartComponentPole> {
        self.document_layer(name, layer)?.smart_component_pole()
    }

    /// Font/style default live stroke specification, if declared in the `DesignSpace` or default source `lib`.
    pub fn document_default_stroke(
        &self,
    ) -> Option<super::model::contour_strokes::DefaultStrokeSpec> {
        use super::model::contour_strokes::DefaultStrokeSpec;

        if let Some(lib) = self.document_designspace_lib()
            && let Some(spec) = DefaultStrokeSpec::from_lib(&lib)
        {
            return Some(spec);
        }
        self.source_id(self.default_source_index())
            .or_else(|| self.source_id(0))
            .and_then(|source| self.document_source_lib(source))
            .and_then(|lib| DefaultStrokeSpec::from_lib(&lib))
    }

    /// Install bridged live contour strokes during document load without recording undo or dirty state.
    pub(crate) fn install_initial_contour_strokes(
        &mut self,
        glyph: &str,
        layer: &LayerId,
        items: &[super::model::contour_strokes::ContourStroke],
    ) {
        if items.is_empty() {
            return;
        }
        if let Some(var_glyph) = self.variable.glyphs.get_mut(glyph)
            && let Some(preserved) = var_glyph.layers.get_mut(layer)
        {
            preserved.set_initial_contour_strokes(items);
        }
    }

    /// Resolve one canonical glyph layer, including nested components, into rendered geometry.
    ///
    /// The layer address and every component base are resolved in the same stable source/layer
    /// context. Missing glyphs, missing component bases and component cycles are explicit errors.
    pub fn document_layer_path(
        &self,
        address: &GlyphLayerAddress,
    ) -> Result<BezPath, crate::outline::glyph_paths::ComponentResolveError> {
        let layer = self
            .document_layer(&address.glyph, &address.layer)
            .ok_or_else(|| {
                crate::outline::glyph_paths::ComponentResolveError::Missing(address.glyph.clone())
            })?;
        let default_layer = self
            .document_source(address.layer.source)
            .map(SourceView::default_layer);
        let default_stroke = self
            .document_default_stroke()
            .map(|spec| spec.to_stroke_style());
        crate::outline::glyph_paths::canonical_layer_to_bezpath_with_stroke(
            layer,
            default_stroke.as_ref(),
            |name| {
                self.document_layer(name, &address.layer).or_else(|| {
                    default_layer
                        .as_ref()
                        .and_then(|layer| self.document_layer(name, layer))
                })
            },
            |name| {
                self.document_glyph(name)
                    .map(|glyph| {
                        glyph
                            .layer_ids()
                            .filter(|layer| layer.source == address.layer.source)
                            .filter_map(|layer| glyph.layer(layer))
                            .collect()
                    })
                    .unwrap_or_default()
            },
        )
    }

    /// Build canonical default-layer geometry and metadata for one source.
    pub fn document_source_glyph_entries(
        &self,
        source: SourceId,
    ) -> Result<Vec<CanonicalGlyphEntry>, String> {
        let layer = self
            .document_source(source)
            .ok_or_else(|| "source does not exist".to_owned())?
            .default_layer();
        let mut entries = self
            .glyph_names()
            .filter_map(|name| self.build_document_glyph_entry(name, &layer))
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| match (left.codepoint(), right.codepoint()) {
            (Some(left_codepoint), Some(right_codepoint)) => left_codepoint
                .cmp(&right_codepoint)
                .then_with(|| left.name.cmp(&right.name)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => left.name.cmp(&right.name),
        });
        Ok(entries)
    }

    /// Build canonical geometry and metadata for one default-layer glyph.
    pub fn document_source_glyph_entry(
        &self,
        source: SourceId,
        name: &str,
    ) -> Result<Option<CanonicalGlyphEntry>, String> {
        let layer = self
            .document_source(source)
            .ok_or_else(|| "source does not exist".to_owned())?
            .default_layer();
        Ok(self.build_document_glyph_entry(name, &layer))
    }

    fn build_document_glyph_entry(
        &self,
        name: &str,
        layer: &LayerId,
    ) -> Option<CanonicalGlyphEntry> {
        let view = self.document_layer(name, layer)?;
        let address = GlyphLayerAddress {
            glyph: name.to_owned(),
            layer: layer.clone(),
        };
        let outline = Arc::new(self.document_layer_path(&address).unwrap_or_else(|_| {
            crate::outline::glyph_paths::ordinary_layer_contours_to_bezpath(view)
        }));
        let ink = if outline.is_empty() {
            Rect::ZERO
        } else {
            outline.bounding_box()
        };
        let mark_label = view.mark_label().ok().flatten().map(Arc::from);
        let mark_color = view.mark_color().ok().flatten();
        Some(CanonicalGlyphEntry {
            name: Arc::from(name),
            codepoints: view.codepoints().map(u32::from).collect(),
            advance: view.width(),
            outline,
            ink,
            mark_label,
            mark_color,
        })
    }

    /// Index of the source currently selected for editing.
    pub fn active_source_index(&self) -> usize {
        self.active
    }

    /// Select an existing source and move the preview location to that source.
    pub fn select_source(&mut self, index: usize) -> bool {
        if index >= self.sources.len() || index == self.active {
            return false;
        }
        self.active = index;
        self.snap_location_to_master(index);
        true
    }

    /// Designspace axes in source order.
    pub fn axes(&self) -> &[AxisInfo] {
        &self.axes
    }

    /// Font-wide variation model, available for projects with interpolating sources.
    pub fn variation_model(&self) -> Option<&VariationModel> {
        self.model.as_ref()
    }

    /// Normalized preview coordinates keyed by axis name.
    pub fn preview_location(&self) -> &Location {
        &self.location
    }

    /// Normalized preview coordinates after applying Designspace cross-axis (`avar` v2) mappings.
    ///
    /// Returns the raw preview location unchanged when no cross-axis mappings are present.
    pub fn effective_preview_location(&self) -> Location {
        let Some(designspace) = self.document_designspace() else {
            return self.location.clone();
        };
        if designspace.cross_axis_mappings().is_empty() {
            return self.location.clone();
        }
        let Ok(Some(resolver)) =
            super::compiler::cross_axis::CrossAxisResolver::from_designspace(designspace)
        else {
            return self.location.clone();
        };
        remap_preview_location(designspace, &resolver, &self.location)
            .unwrap_or_else(|| self.location.clone())
    }

    /// Set the normalized coordinates used by the interactive preview.
    pub fn set_preview_location(&mut self, location: Location) -> bool {
        if self.location == location {
            return false;
        }
        self.location = location;
        true
    }

    /// Known outline compatibility for a glyph across its sources.
    pub fn glyph_compatibility(&self, glyph: &str) -> Option<bool> {
        self.compat.get(glyph).copied()
    }

    /// Path identifying this document for persistence and export.
    pub fn export_source(&self) -> Option<&Path> {
        self.export_source.as_deref()
    }

    /// Original Glyphs or Fontra source behind a converted UFO working copy, if any.
    pub fn foreign_source(&self) -> Option<&ForeignSource> {
        self.foreign_source.as_ref()
    }

    /// Set the first destination for an in-memory Designspace project.
    pub fn set_initial_designspace_path(&mut self, path: PathBuf) -> bool {
        if self.export_source.is_some()
            || self.document_designspace().is_none()
            || path.extension().and_then(std::ffi::OsStr::to_str) != Some("designspace")
        {
            return false;
        }
        self.export_source = Some(path);
        self.ds_dirty = true;
        true
    }

    /// Named instances with their normalized locations.
    pub fn instances(&self) -> &[(Arc<str>, Location)] {
        &self.instances
    }

    /// Sparse intermediate sources that contribute to individual glyphs.
    pub fn brace_sources(&self) -> &[BraceSource] {
        &self.brace
    }

    /// Import warnings produced while reading a foreign file.
    pub fn import_warnings(&self) -> &[String] {
        &self.import_warnings
    }

    /// Source display names in the same order as [`Self::document_sources`].
    ///
    /// Source operations update this read-only projection together with source identities.
    pub fn master_names(&self) -> &[Arc<str>] {
        &self.master_names
    }

    /// Normalized source locations in the same order as [`Self::document_sources`].
    pub fn master_locations(&self) -> &[Location] {
        &self.master_locations
    }

    /// Read one source's stable identity and metadata without its UFO projection.
    pub fn document_source(&self, id: SourceId) -> Option<SourceView<'_>> {
        let index = self.source_index(id)?;
        let source = self.sources.get(index)?;
        Some(SourceView {
            id,
            name: self.master_names.get(index)?.as_ref(),
            location: self.master_locations.get(index)?,
            path: &source.source_path,
            default_layer_name: self.variable.default_layer_name(id)?,
        })
    }

    /// Read one loaded source's resolved persistence path by stable identity.
    ///
    /// Unlike the Designspace filename, this path is resolved against the opened document and
    /// can therefore serve as the base for relative feature includes at a format boundary.
    pub fn document_source_path(&self, id: SourceId) -> Option<&Path> {
        Some(&self.sources.get(self.source_index(id)?)?.source_path)
    }

    /// Layer-container names in exact UFO order for one stable source.
    pub fn document_source_layer_names(&self, id: SourceId) -> Option<Vec<&str>> {
        self.variable.source_layer_names(id)
    }

    /// Whether this is a neural source: a directory with the `.nufo` extension.
    ///
    /// A neural source holds labeled words and phrases for a model to learn from, not one glyph
    /// per code point. Its items have no advance width, sidebearings or code points, so editors
    /// leave those out.
    pub fn is_neural(&self) -> bool {
        self.document_sources().any(|source| {
            source
                .path()
                .extension()
                .is_some_and(|extension| extension == nufo::EXTENSION)
        })
    }

    /// Read every source in current display order without its UFO projection.
    pub fn document_sources(&self) -> impl DoubleEndedIterator<Item = SourceView<'_>> {
        self.variable
            .source_ids
            .iter()
            .copied()
            .filter_map(|id| self.document_source(id))
    }

    /// Whether any source, Designspace metadata or foreign original still needs saving.
    pub fn is_modified(&self) -> bool {
        (self.foreign_source.is_some() && self.foreign_document.needs_write_back())
            || self.ds_dirty
            || self.sources.iter().any(|s| s.dirty)
    }

    /// Whether one stable source has unsaved changes.
    pub fn document_source_is_modified(&self, id: SourceId) -> Option<bool> {
        Some(self.sources.get(self.source_index(id)?)?.dirty)
    }

    /// Read one source's canonical OpenType feature text.
    pub fn document_feature_text(&self, source: SourceId) -> Option<&str> {
        self.variable.feature_text(source)
    }

    /// Read one source's canonical group and kerning metadata.
    pub fn document_font_metadata(
        &self,
        source: SourceId,
    ) -> Option<&super::canonical_metadata::CanonicalFontMetadata> {
        self.variable.font_metadata(source)
    }

    /// Font-wide UFO guidelines defined on one source.
    pub fn document_font_guidelines(
        &self,
        source: SourceId,
    ) -> Vec<super::model::font_info::CanonicalGuideline> {
        self.variable
            .source_formats
            .get(&source)
            .map(|format| format.font_guidelines())
            .unwrap_or_default()
    }

    /// Read one source's canonical names, metrics and OpenType font information.
    pub fn document_font_info(
        &self,
        source: SourceId,
    ) -> Option<&super::model::font_info::CanonicalFontInfo> {
        self.variable.font_info(source)
    }

    /// Read one glyph's canonical export and OpenType category metadata in a source.
    pub fn document_source_glyph_metadata(
        &self,
        source: SourceId,
        name: &str,
    ) -> Option<&super::model::glyph_metadata::CanonicalSourceGlyphMetadata> {
        self.variable.source_glyph_metadata(source, name)
    }

    /// Read ordered glyph names from `public.glyphOrder` for one source, when present.
    pub fn document_glyph_order(&self, source: SourceId) -> Option<Vec<String>> {
        self.variable.glyph_order(source)
    }

    /// Read one glyph's explicit production name from `public.postscriptNames` in a source.
    pub fn document_glyph_production_name(&self, source: SourceId, name: &str) -> Option<&str> {
        self.variable.glyph_production_name(source, name)
    }

    /// The bytes of one PNG resource of a source, as a layer image names it.
    pub fn document_source_image(&self, source: SourceId, path: &Path) -> Option<Arc<[u8]>> {
        self.variable.source_image(source, path)
    }

    /// Remove the pictures of a source that no glyph's default layer places any more.
    ///
    /// A picture placed to trace is a working reference, not part of the font; when its last
    /// glyph lets go of it, its file goes too. Returns how many files were removed.
    pub fn prune_document_source_images(&mut self, source: SourceId) -> usize {
        let Some(index) = self.source_index(source) else {
            return 0;
        };
        let pictures = self.variable.source_image_paths(source);
        if pictures.is_empty() {
            return 0;
        }
        let Some(view) = self.document_source(source) else {
            return 0;
        };
        let layer = view.default_layer();
        let mut used = HashSet::new();
        for name in self.glyph_names() {
            if let Some(image) = self
                .document_layer(name, &layer)
                .and_then(|layer| layer.image())
            {
                used.insert(image.file_name().to_path_buf());
            }
        }
        let mut removed = 0;
        for path in pictures {
            if !used.contains(&path) && self.variable.remove_source_image(source, &path) {
                removed += 1;
            }
        }
        if removed > 0 {
            self.sources[index].dirty = true;
        }
        removed
    }

    /// Install or replace one PNG resource in a stable source without exposing its UFO font.
    ///
    /// Invalid image paths or payloads leave the source-format preservation store, dirty state and
    /// document revision unchanged.
    pub fn install_document_source_image(
        &mut self,
        source: SourceId,
        path: PathBuf,
        bytes: Vec<u8>,
    ) -> Result<bool, String> {
        let index = self
            .source_index(source)
            .ok_or_else(|| "source does not exist".to_owned())?;
        if !self
            .variable
            .install_source_image(source, path.clone(), bytes.clone())?
        {
            return Ok(false);
        }
        self.sources[index].dirty = true;
        Ok(true)
    }

    /// Canonical axes, sources, instances, rules and sparse-source structure.
    pub fn document_designspace(&self) -> Option<&super::model::designspace::CanonicalDesignspace> {
        self.variable.designspace()
    }

    /// Immutable variable-font structure consumed by interpolation and compilation.
    pub fn compiler_structure(
        &self,
    ) -> Option<super::model::designspace::CanonicalCompilerStructure> {
        Some(self.document_designspace()?.compiler_structure())
    }

    /// Clone the canonical variable structure before one checked structural transaction.
    pub(super) fn begin_source_designspace_edit(
        &self,
    ) -> Option<super::model::designspace::CanonicalDesignspace> {
        self.document_designspace().cloned()
    }

    /// Install one validated canonical variable-structure edit during a source transaction.
    ///
    /// The caller must update source projections in the same transaction and then use the
    /// ordinary source-history completion path, which advances the document revision once.
    pub(super) fn install_source_designspace_edit(
        &mut self,
        expected: &super::model::designspace::CanonicalDesignspace,
        replacement: super::model::designspace::CanonicalDesignspace,
    ) -> Result<bool, String> {
        if replacement.full_source_order().collect::<Vec<_>>() != self.variable.source_ids {
            return Err("canonical Designspace source order does not match the document".into());
        }
        let changed = self
            .variable
            .replace_designspace_if_current(expected, replacement)
            .map_err(|_| "canonical Designspace changed after edit capture")?;
        if changed {
            self.ds_dirty = true;
        }
        Ok(changed)
    }

    /// A revision that changes only when an edit can change text layout.
    ///
    /// Layout reads advances, code points, anchors, components, kerning, groups, features and
    /// the glyph set. An edit of contour points keeps the value.
    pub fn layout_revision(&self) -> u64 {
        self.variable.layout_revision()
    }

    /// Current canonical document revision used by derived compiler data.
    pub fn document_revision(&self) -> u64 {
        self.variable.revision
    }

    /// What changed between `revision` and the current revision, when layer edits alone
    /// produced every revision in between.
    ///
    /// `None` means something else changed too, such as kerning, features, sources or the
    /// glyph list, or the journal no longer reaches back that far; read the document again.
    /// Data derived from the whole font uses this to follow an edit to one glyph without
    /// reading every glyph.
    pub fn layer_changes_since(&self, revision: u64) -> Option<Vec<super::variable::LayerChange>> {
        Some(
            self.variable
                .layer_changes_since(revision)?
                .into_iter()
                .cloned()
                .collect(),
        )
    }

    /// Clone the canonical editing state without source-format preservation or Master projections.
    pub fn document_snapshot(&self) -> DocumentSnapshot {
        self.variable.snapshot()
    }

    /// Begin an owned canonical layer transaction without borrowing the project.
    pub fn begin_document_layer_transaction(
        &self,
        address: &GlyphLayerAddress,
    ) -> Result<CanonicalLayerTransaction, DocumentHistoryError> {
        let base = self
            .capture_document_layer(address)
            .ok_or_else(|| DocumentHistoryError::MissingLayer(address.clone()))?;
        let (layer, preserved) = base.clone().into_parts();
        Ok(CanonicalLayerTransaction {
            base,
            draft: super::LayerEditDraft::new(layer, preserved),
        })
    }

    /// Commit an owned canonical layer transaction and record one Project-owned history step.
    ///
    /// A stale base or address mismatch leaves the document and its history unchanged. An
    /// unchanged draft records no step and does not advance the document revision.
    pub fn commit_document_layer_transaction(
        &mut self,
        transaction: CanonicalLayerTransaction,
    ) -> Result<DocumentEditOutcome, DocumentHistoryError> {
        let address = transaction.base.address().clone();
        let before = transaction.base;
        let (layer, preserved) = transaction.draft.into_parts();
        let replacement = super::CanonicalLayerSnapshot::new(address.clone(), layer, preserved);
        let outcome = self.restore_document_layer_if_current(&address, &before, replacement)?;
        if matches!(outcome, DocumentEditOutcome::Changed { .. }) {
            let recorded = self.record_document_layer_history(&address, before)?;
            debug_assert!(
                recorded,
                "a changed transaction must record one history step"
            );
        }
        Ok(outcome)
    }

    /// Guardedly replace one canonical layer and record one Project-owned history step.
    ///
    /// This is the installation boundary for proposals and isolated document versions that
    /// already own an opaque canonical snapshot. Address mismatch, stale state and unchanged
    /// replacements preserve both the document and its history.
    pub fn commit_document_layer_replacement(
        &mut self,
        address: &GlyphLayerAddress,
        expected: &super::CanonicalLayerSnapshot,
        replacement: super::CanonicalLayerSnapshot,
    ) -> Result<DocumentEditOutcome, DocumentHistoryError> {
        let before = expected.clone();
        let outcome = self.restore_document_layer_if_current(address, expected, replacement)?;
        if matches!(outcome, DocumentEditOutcome::Changed { .. }) {
            let recorded = self.record_document_layer_history(address, before)?;
            debug_assert!(
                recorded,
                "a changed replacement must record one history step"
            );
        }
        Ok(outcome)
    }

    /// Apply an owned canonical layer draft atomically.
    ///
    /// Returning an error from `edit` discards the draft.
    /// An unchanged draft does not advance the document revision or update compatibility data.
    pub fn edit_document_layer(
        &mut self,
        name: &str,
        layer: &LayerId,
        edit: impl FnOnce(&mut super::LayerEditDraft) -> Result<(), super::DocumentEditError>,
    ) -> Result<DocumentEditOutcome, super::DocumentEditError> {
        let mut draft = self
            .variable
            .layer_edit_draft(name, layer)
            .ok_or(super::DocumentEditError::MissingLayer)?;
        edit(&mut draft)?;
        let Some(delta) = self.variable.commit_layer_edit(name, layer, draft) else {
            return Ok(DocumentEditOutcome::Unchanged {
                revision: self.variable.revision,
            });
        };
        let change = DocumentChange {
            affected_layers: vec![GlyphLayerAddress {
                glyph: name.to_owned(),
                layer: layer.clone(),
            }],
            dependent_layers: self.variable.dependent_component_layers(name),
            source_metadata: Vec::new(),
            geometry: delta.geometry,
            metrics: delta.metrics,
            metadata: delta.metadata,
            compilation: true,
        };
        self.record_layer_change(name, layer);
        Ok(DocumentEditOutcome::Changed {
            revision: self.variable.revision,
            change,
        })
    }

    /// Read one glyph's exact Unicode values in document source order.
    pub fn document_glyph_codepoints(&self, name: &str) -> Option<Vec<Vec<char>>> {
        self.document_sources()
            .map(|source| {
                self.document_layer(name, &source.default_layer())
                    .map(|layer| layer.codepoints().collect())
            })
            .collect()
    }

    /// Replace one glyph's Unicode values across every document source atomically.
    ///
    /// The values are paired with full sources in document order. A count mismatch or missing
    /// default-layer glyph leaves every layer and revision unchanged.
    pub fn set_document_glyph_codepoints(
        &mut self,
        name: &str,
        values: &[Vec<char>],
    ) -> Result<DocumentEditOutcome, super::DocumentEditError> {
        let layers = self
            .document_sources()
            .map(SourceView::default_layer)
            .collect::<Vec<_>>();
        if layers.len() != values.len() {
            return Err(super::DocumentEditError::SourceCountMismatch);
        }
        let edits = layers
            .into_iter()
            .zip(values)
            .map(|(layer, codepoints)| {
                let address = GlyphLayerAddress {
                    glyph: name.into(),
                    layer,
                };
                let mut transaction = self
                    .begin_document_layer_transaction(&address)
                    .map_err(|_| super::DocumentEditError::MissingLayer)?;
                transaction
                    .draft_mut()
                    .set_codepoints(codepoints.iter().copied());
                Ok(transaction)
            })
            .collect::<Result<Vec<_>, super::DocumentEditError>>()?;
        match self
            .commit_document_layer_group("Edit glyph Unicode", edits)
            .map_err(|_| super::DocumentEditError::MissingLayer)?
        {
            Some((_, change)) => Ok(DocumentEditOutcome::Changed {
                revision: self.variable.revision,
                change,
            }),
            None => Ok(DocumentEditOutcome::Unchanged {
                revision: self.variable.revision,
            }),
        }
    }

    /// Apply an owned source-metadata draft atomically.
    ///
    /// Returning an error from `edit` discards the draft.
    /// An unchanged draft does not advance the document revision or update compatibility data.
    pub fn edit_document_source_metadata(
        &mut self,
        source: SourceId,
        edit: impl FnOnce(&mut SourceMetadataEditDraft) -> Result<(), super::DocumentEditError>,
    ) -> Result<DocumentEditOutcome, super::DocumentEditError> {
        let mut draft = self
            .variable
            .source_metadata_edit_draft(source)
            .ok_or(super::DocumentEditError::MissingSource)?;
        let metrics_before = draft.font_info().metrics.clone();
        edit(&mut draft)?;
        let metrics_changed = metrics_before != draft.font_info().metrics;
        if !self.variable.commit_source_metadata_edit(source, draft)? {
            return Ok(DocumentEditOutcome::Unchanged {
                revision: self.variable.revision,
            });
        }
        self.record_source_metadata_change(source);
        Ok(DocumentEditOutcome::Changed {
            revision: self.variable.revision,
            change: DocumentChange {
                affected_layers: Vec::new(),
                dependent_layers: Vec::new(),
                source_metadata: vec![source],
                geometry: false,
                metrics: metrics_changed,
                metadata: true,
                compilation: true,
            },
        })
    }

    fn record_source_metadata_change(&mut self, source: SourceId) {
        let index = self
            .source_index(source)
            .expect("canonical source metadata retains its source");
        let source = &mut self.sources[index];
        source.dirty = true;
    }

    fn record_layer_change(&mut self, name: &str, layer: &LayerId) {
        let index = self
            .source_index(layer.source)
            .expect("committed layer retains its source");
        let source = &mut self.sources[index];
        source.dirty = true;
        self.recheck_compat(name);
    }

    /// All glyph names, including glyphs found only in sparse or auxiliary layers.
    pub fn glyph_names(&self) -> impl Iterator<Item = &str> {
        self.variable.glyphs.keys().map(String::as_str)
    }

    /// The glyph a person or model means by `query`: the name itself, or the
    /// glyph that carries the character it names, written as `U+0035`,
    /// `uni0035`, `u1F600`, or the character `5`. `None` when nothing matches.
    pub fn resolve_glyph_name(&self, query: &str) -> Option<String> {
        if self.variable.glyphs.contains_key(query) {
            return Some(query.to_owned());
        }
        let character = character_named(query)?;
        self.glyph_names()
            .find(|name| {
                self.document_glyph_codepoints(name)
                    .is_some_and(|sources| sources.iter().any(|cps| cps.contains(&character)))
            })
            .map(str::to_owned)
    }

    pub(crate) fn codec_data(&self) -> &VariableData {
        &self.variable
    }
}

fn remap_preview_location(
    designspace: &super::model::designspace::CanonicalDesignspace,
    resolver: &super::compiler::cross_axis::CrossAxisResolver,
    location: &Location,
) -> Option<Location> {
    let normalized: fontdrasil::coords::NormalizedLocation = designspace
        .axes()
        .iter()
        .map(|axis| {
            let tag = axis.coordinates.tag.parse().ok()?;
            let value = location.get(&axis.coordinates.name).copied().unwrap_or(0.0);
            Some((tag, fontdrasil::coords::NormalizedCoord::new(value)))
        })
        .collect::<Option<_>>()?;
    let warped = resolver.remap_normalized(&normalized).ok()?;
    designspace
        .axes()
        .iter()
        .map(|axis| {
            let tag = axis.coordinates.tag.parse().ok()?;
            let value = warped.get(tag).unwrap_or_default().to_f64();
            Some((axis.coordinates.name.clone(), value))
        })
        .collect()
}

/// The character named by `U+0035`, `u+0035`, `uni0035`, `u1F600`, or a
/// single character such as `5`.
fn character_named(query: &str) -> Option<char> {
    let query = query.trim();
    let mut chars = query.chars();
    if let (Some(only), None) = (chars.next(), chars.next()) {
        return Some(only);
    }
    let hex = query
        .strip_prefix("U+")
        .or_else(|| query.strip_prefix("u+"))
        .or_else(|| query.strip_prefix("uni"))
        .or_else(|| query.strip_prefix('u'))?;
    if !(4..=6).contains(&hex.len()) {
        return None;
    }
    char::from_u32(u32::from_str_radix(hex, 16).ok()?)
}

mod tests;
