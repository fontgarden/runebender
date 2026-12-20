// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Glyph-first storage and explicit persistence projections.
//!
//! A source is a location and a persistence destination, not a separate font.
//! Each variable glyph owns its source and auxiliary layers. UFO projections are
//! disposable views for persistence and format adapters.
//! Babelfont owns live glyph geometry. Exact UFO projections also retain fields
//! and precision outside Babelfont's schema; saving materializes its geometry
//! through the preserving adapter rather than its lossy UFO converter.

pub(super) mod background;
mod constructors;
mod glyph_transactions;
mod proposal_transactions;
pub(in crate::font) mod shared;
use shared::{GlyphGeometry, Shared};
pub(super) mod source_builder;

pub use glyph_transactions::GlyphId;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Stable source identity within an open project.
///
/// Reordering or removing other sources does not change this identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceId(pub usize);

/// A layer identity independent of glyph name or current editor selection.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId {
    /// Source supplying this layer's metadata and persistence destination.
    pub source: SourceId,
    /// Original layer name, including background and glyph-specific layers.
    pub name: String,
}

/// Stable address of one glyph layer in the canonical document.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphLayerAddress {
    /// Current glyph name in the document index.
    pub glyph: String,
    /// Stable source and layer address for that glyph.
    pub layer: LayerId,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct SourceMetadata {
    pub(super) feature_text: String,
    pub(super) font_metadata: super::canonical_metadata::CanonicalFontMetadata,
    pub(super) font_info: super::model::font_info::CanonicalFontInfo,
}

/// Opaque canonical metadata for the complete current source set.
///
/// Values are keyed by stable source identity and do not encode display order or UFO maps.
#[derive(Clone, Debug, PartialEq)]
pub struct CanonicalSourceMetadataSnapshot {
    metadata: Shared<BTreeMap<SourceId, SourceMetadata>>,
}

impl CanonicalSourceMetadataSnapshot {
    /// Stable source identities contained in this snapshot.
    pub fn source_ids(&self) -> impl Iterator<Item = SourceId> + '_ {
        self.metadata.keys().copied()
    }

    pub(super) fn metrics_changed(&self, other: &Self) -> bool {
        self.metadata.iter().any(|(source, metadata)| {
            other
                .metadata
                .get(source)
                .is_none_or(|other| metadata.font_info.metrics != other.font_info.metrics)
        }) || other
            .metadata
            .keys()
            .any(|source| !self.metadata.contains_key(source))
    }
}

pub(super) enum SourceMetadataRestoreError {
    SourceSetMismatch,
    Stale,
}

/// Owned edit draft for source-wide metadata with canonical ownership.
#[derive(Clone, Debug)]
pub struct SourceMetadataEditDraft {
    metadata: SourceMetadata,
}

impl SourceMetadataEditDraft {
    /// Current OpenType feature text for this source.
    pub fn feature_text(&self) -> &str {
        &self.metadata.feature_text
    }

    /// Current canonical group and kerning metadata for this source.
    pub fn font_metadata(&self) -> &super::canonical_metadata::CanonicalFontMetadata {
        &self.metadata.font_metadata
    }

    /// Current canonical names, metrics and OpenType font information.
    pub fn font_info(&self) -> &super::model::font_info::CanonicalFontInfo {
        &self.metadata.font_info
    }

    /// Set the source's OpenType feature text.
    ///
    /// Returns whether the value changed.
    pub fn set_feature_text(&mut self, text: String) -> bool {
        if self.metadata.feature_text == text {
            return false;
        }
        self.metadata.feature_text = text;
        true
    }

    /// Replace the source's canonical group and kerning metadata.
    ///
    /// Returns whether the value changed.
    pub fn set_font_metadata(
        &mut self,
        metadata: super::canonical_metadata::CanonicalFontMetadata,
    ) -> bool {
        if self.metadata.font_metadata == metadata {
            return false;
        }
        self.metadata.font_metadata = metadata;
        true
    }

    /// Replace canonical names, metrics and OpenType font information.
    pub fn set_font_info(&mut self, font_info: super::model::font_info::CanonicalFontInfo) -> bool {
        if self.metadata.font_info == font_info {
            return false;
        }
        self.metadata.font_info = font_info;
        true
    }
}

/// A layer's participation in one glyph's variation model.
/// Auxiliary layers remain editable without becoming interpolation sources.
#[derive(Clone, Debug)]
pub struct GlyphSource {
    /// Stable address of the layer supplying this glyph at the location.
    pub layer: LayerId,
    /// Normalized design coordinates by axis name, with absent axes at zero.
    pub location: super::var_model::Location,
}

/// One glyph across all sources, including sparse and auxiliary layers.
#[derive(Clone, Debug, PartialEq)]
pub struct VariableGlyph {
    id: GlyphId,
    /// Each immutable layer record and the map containing it can be shared by history snapshots.
    pub(super) layers: Shared<BTreeMap<LayerId, Shared<super::babelfont::LayerPreservation>>>,
    pub(super) source_metadata:
        Shared<BTreeMap<SourceId, super::model::glyph_metadata::CanonicalSourceGlyphMetadata>>,
}

/// Cloneable canonical editing state without source-format preservation or Master projections.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentSnapshot {
    glyph_geometry: GlyphGeometry,
    glyphs: Shared<BTreeMap<String, VariableGlyph>>,
    source_metadata: Shared<BTreeMap<SourceId, SourceMetadata>>,
    source_ids: Vec<SourceId>,
    designspace: Option<super::model::designspace::CanonicalDesignspace>,
}

/// Opaque canonical source and layer structure for guarded document transactions.
///
/// This snapshot owns Babelfont geometry, exact glyph preservation payloads, stable source
/// identities, canonical source metadata and glyph-free source-format preservation data.
/// It deliberately excludes edit histories, derived compiler data, the document revision and the
/// source-id allocator.
#[derive(Clone, Debug, PartialEq)]
pub struct CanonicalSourceStructureSnapshot {
    glyph_geometry: GlyphGeometry,
    glyphs: Shared<BTreeMap<String, VariableGlyph>>,
    pub(super) source_formats:
        Shared<BTreeMap<SourceId, super::persistence::source_format::SourceFormatData>>,
    pub(super) source_metadata: Shared<BTreeMap<SourceId, SourceMetadata>>,
    source_ids: Vec<SourceId>,
    designspace: Option<super::model::designspace::CanonicalDesignspace>,
}

impl CanonicalSourceStructureSnapshot {
    /// Stable source identities in display order.
    pub fn source_ids(&self) -> &[SourceId] {
        &self.source_ids
    }

    pub(in crate::font) fn designspace(
        &self,
    ) -> Option<&super::model::designspace::CanonicalDesignspace> {
        self.designspace.as_ref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SourceStructureRestoreError {
    Stale,
}

impl DocumentSnapshot {
    /// Stable source identities in current display order.
    pub fn source_ids(&self) -> &[SourceId] {
        &self.source_ids
    }

    /// Canonical variable-font structure, absent for a standalone UFO.
    pub fn designspace(&self) -> Option<&super::model::designspace::CanonicalDesignspace> {
        self.designspace.as_ref()
    }

    /// Every glyph name in canonical document order.
    pub fn glyph_names(&self) -> impl Iterator<Item = &str> {
        self.glyph_geometry
            .0
            .iter()
            .map(|glyph| glyph.name.as_str())
    }

    /// Read one snapshotted canonical layer without constructing UFO values.
    pub fn layer(&self, name: &str, id: &LayerId) -> Option<super::LayerView<'_>> {
        let preserved = self.glyphs.get(name)?.layers.get(id)?;
        let layer = self
            .glyph_geometry
            .get(name)?
            .get_layer(&super::babelfont::layer_key(id))?;
        Some(super::LayerView::new(layer, preserved))
    }

    /// Read snapshotted OpenType feature text for one source.
    pub fn feature_text(&self, source: SourceId) -> Option<&str> {
        Some(&self.source_metadata.get(&source)?.feature_text)
    }

    /// Read snapshotted canonical group and kerning metadata for one source.
    pub fn font_metadata(
        &self,
        source: SourceId,
    ) -> Option<&super::canonical_metadata::CanonicalFontMetadata> {
        Some(&self.source_metadata.get(&source)?.font_metadata)
    }
}

impl VariableGlyph {
    /// An empty glyph with a new session-local identity.
    pub(super) fn new() -> Self {
        Self {
            id: GlyphId::next(),
            layers: Shared::default(),
            source_metadata: Shared::default(),
        }
    }

    /// Stable addresses of all of this glyph's layers.
    pub fn layer_ids(&self) -> impl Iterator<Item = &LayerId> {
        self.layers.keys()
    }

    /// Whether this glyph has a layer at the stable address.
    pub fn has_layer(&self, id: &LayerId) -> bool {
        self.layers.contains_key(id)
    }
}

/// Read-only access to one glyph and all of its canonical layers.
#[derive(Clone, Copy, Debug)]
pub struct GlyphView<'a> {
    name: &'a str,
    glyph: &'a VariableGlyph,
    data: &'a VariableData,
}

impl<'a> GlyphView<'a> {
    /// Current glyph name in the document index.
    pub fn name(self) -> &'a str {
        self.name
    }

    /// Stable addresses of every source and auxiliary layer for this glyph.
    pub fn layer_ids(self) -> impl Iterator<Item = &'a LayerId> + 'a {
        self.glyph.layers.keys()
    }

    /// Read one canonical layer without materializing a UFO glyph.
    pub fn layer(self, id: &LayerId) -> Option<super::babelfont::LayerView<'a>> {
        self.data.layer_view(self.name, id)
    }
}

/// Canonical glyph ownership plus glyph-free UFO persistence metadata.
#[derive(Debug, Default)]
pub(crate) struct VariableData {
    pub(super) font: babelfont::Font,
    geometry: GlyphGeometry,
    pub(super) revision: u64,
    pub(super) compiled: std::sync::Mutex<super::compiler::CompileCache>,
    /// The layout revision as of revision `layout_tracked`; see [`Self::layout_revision`].
    layout_revision: u64,
    layout_tracked: u64,
    pub(super) glyphs: Shared<BTreeMap<String, VariableGlyph>>,
    /// Position of each glyph in `font.glyphs`, which is a plain list that finds a name by
    /// scanning. Kept current by [`Self::push_geometry`] and [`Self::reindex_geometry`].
    geometry_index: Shared<HashMap<String, usize>>,
    component_dependents: Shared<HashMap<String, BTreeSet<GlyphLayerAddress>>>,
    /// What recent layer commits changed, oldest first, one entry per revision they produced.
    /// A revision produced any other way has no entry; see [`Self::layer_changes_since`].
    layer_changes: std::collections::VecDeque<(u64, Vec<LayerChange>)>,
    pub(super) source_formats:
        Shared<BTreeMap<SourceId, super::persistence::source_format::SourceFormatData>>,
    pub(super) source_metadata: Shared<BTreeMap<SourceId, SourceMetadata>>,
    designspace: Option<super::model::designspace::CanonicalDesignspace>,
    pub(super) source_ids: Vec<SourceId>,
    pub(super) next_source: usize,
}

/// What one layer commit changed in a glyph, for derived data that follows single edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerChange {
    /// The edited glyph.
    pub glyph: String,
    /// The edited layer.
    pub layer: LayerId,
    /// The advance width or height changed.
    pub metrics: bool,
    /// The Unicode code points changed.
    pub codepoints: bool,
    /// The anchors or components changed, which generated mark features are made from.
    pub mark_inputs: bool,
}

/// Layer commits remembered for [`VariableData::layer_changes_since`].
const LAYER_CHANGE_CAPACITY: usize = 64;

impl VariableData {
    /// Remember what the layer commit that produced the current revision changed.
    fn record_layer_changes(
        &mut self,
        changes: impl IntoIterator<Item = (GlyphLayerAddress, super::babelfont::LayerDelta)>,
    ) {
        let changes: Vec<_> = changes.into_iter().collect();
        // A commit that changed nothing text layout reads, such as moved or removed contour
        // points, leaves the layout revision where it was.
        // It follows on from the previous revision only when that revision was tracked here too;
        // any other kind of edit in between starts a new layout revision.
        let outlines_only = changes.iter().all(|(_, delta)| !delta.layout);
        let previous = self.revision.wrapping_sub(1);
        let continues = self.layout_tracked == previous;
        self.layout_revision = if outlines_only && continues {
            self.layout_revision
        } else if outlines_only {
            previous
        } else {
            self.revision
        };
        self.layout_tracked = self.revision;
        let changes = changes
            .into_iter()
            .map(|(address, delta)| LayerChange {
                glyph: address.glyph,
                layer: address.layer,
                metrics: delta.metrics,
                codepoints: delta.codepoints,
                mark_inputs: delta.mark_inputs,
            })
            .collect();
        if self.layer_changes.len() == LAYER_CHANGE_CAPACITY {
            self.layer_changes.pop_front();
        }
        self.layer_changes.push_back((self.revision, changes));
    }

    /// A revision that changes only when an edit can change text layout.
    ///
    /// Text layout reads advances, code points, anchors, components, kerning, groups,
    /// features and the glyph set, but no contour points.
    /// A layer commit that changed nothing layout reads keeps the value, so the layout tables
    /// that shape text are not rebuilt after a point moves.
    /// Every other change, including undo and redo, gives a new value.
    pub(super) fn layout_revision(&self) -> u64 {
        if self.layout_tracked == self.revision {
            self.layout_revision
        } else {
            self.revision
        }
    }

    /// Every layer change between `revision` and the current revision.
    ///
    /// `None` when any revision in between came from something other than a layer commit, such
    /// as a kerning, source or glyph-list edit, or is older than the journal keeps.
    /// The caller then has to read the whole document again.
    pub(super) fn layer_changes_since(&self, revision: u64) -> Option<Vec<&LayerChange>> {
        let steps = self.revision.checked_sub(revision)?;
        let steps = usize::try_from(steps).ok()?;
        if steps > self.layer_changes.len() {
            return None;
        }
        let recent = self
            .layer_changes
            .iter()
            .skip(self.layer_changes.len() - steps);
        let mut expected = revision;
        let mut changes = Vec::new();
        for (at, entries) in recent {
            expected = expected.checked_add(1)?;
            if *at != expected {
                return None;
            }
            changes.extend(entries);
        }
        Some(changes)
    }

    /// Materialize the compiler transport only at the compiler or interchange boundary.
    pub(super) fn compiler_font(&self) -> babelfont::Font {
        let mut font = self.font.clone();
        font.glyphs.0 = self
            .geometry
            .0
            .iter()
            .map(|glyph| glyph.as_ref().clone())
            .collect();
        font
    }

    /// Where `name` is in the glyph order.
    ///
    /// The index is trusted only when it points at a glyph with that name.
    /// A list changed without [`Self::reindex_geometry`] is still read correctly, by scanning.
    pub(super) fn geometry_position(&self, name: &str) -> Option<usize> {
        let glyphs = &self.geometry.0;
        match self.geometry_index.get(name) {
            Some(&index) if glyphs.get(index).is_some_and(|glyph| glyph.name == name) => {
                Some(index)
            }
            None if self.geometry_index.len() == glyphs.len() => None,
            _ => glyphs.iter().position(|glyph| glyph.name == name),
        }
    }

    /// One glyph's Babelfont geometry, found without scanning the glyph list.
    pub(super) fn geometry(&self, name: &str) -> Option<&babelfont::Glyph> {
        self.geometry_position(name)
            .and_then(|index| self.geometry.0.get(index))
            .map(AsRef::as_ref)
    }

    /// One glyph's Babelfont geometry for editing its layers.
    /// Do not rename the glyph through this reference.
    pub(super) fn geometry_mut(&mut self, name: &str) -> Option<&mut babelfont::Glyph> {
        self.geometry_position(name)
            .and_then(|index| self.geometry.0.get_mut(index))
            .map(std::ops::DerefMut::deref_mut)
    }

    /// Append a glyph's geometry and index it.
    pub(super) fn push_geometry(&mut self, glyph: babelfont::Glyph) {
        self.geometry_index
            .insert(glyph.name.to_string(), self.geometry.0.len());
        self.geometry.0.push(glyph.into());
    }

    /// Rebuild the name index after glyphs were removed, reordered or replaced.
    pub(super) fn reindex_geometry(&mut self) {
        self.geometry_index = self
            .geometry
            .0
            .iter()
            .enumerate()
            .map(|(index, glyph)| (glyph.name.to_string(), index))
            .collect::<HashMap<_, _>>()
            .into();
    }
}

impl Clone for VariableData {
    fn clone(&self) -> Self {
        Self {
            font: self.font.clone(),
            geometry: self.geometry.clone(),
            revision: self.revision,
            compiled: std::sync::Mutex::default(),
            layout_revision: self.layout_revision,
            layout_tracked: self.layout_tracked,
            glyphs: self.glyphs.clone(),
            geometry_index: self.geometry_index.clone(),
            component_dependents: self.component_dependents.clone(),
            layer_changes: self.layer_changes.clone(),
            source_formats: self.source_formats.clone(),
            source_metadata: self.source_metadata.clone(),
            designspace: self.designspace.clone(),
            source_ids: self.source_ids.clone(),
            next_source: self.next_source,
        }
    }
}

impl VariableData {
    pub(super) fn source_layer_names(&self, source: SourceId) -> Option<Vec<&str>> {
        Some(self.source_formats.get(&source)?.layer_names().collect())
    }

    pub(super) fn default_layer_name(&self, source: SourceId) -> Option<&str> {
        Some(self.source_formats.get(&source)?.default_layer_name())
    }

    pub(super) fn source_contains_layer(&self, id: &LayerId) -> bool {
        self.source_formats
            .get(&id.source)
            .is_some_and(|format| format.contains_layer(&id.name))
    }

    pub(super) fn ensure_layer_container(&mut self, id: &LayerId) -> Result<(), String> {
        self.source_formats
            .get_mut(&id.source)
            .ok_or_else(|| "unknown source".to_owned())?
            .ensure_layer(&id.name)
    }

    pub(super) fn snapshot(&self) -> DocumentSnapshot {
        DocumentSnapshot {
            glyph_geometry: self.geometry.clone(),
            glyphs: self.glyphs.clone(),
            source_metadata: self.source_metadata.clone(),
            source_ids: self.source_ids.clone(),
            designspace: self.designspace.clone(),
        }
    }

    pub(super) fn source_metadata_snapshot(&self) -> CanonicalSourceMetadataSnapshot {
        CanonicalSourceMetadataSnapshot {
            metadata: self.source_metadata.clone(),
        }
    }

    pub(super) fn designspace(&self) -> Option<&super::model::designspace::CanonicalDesignspace> {
        self.designspace.as_ref()
    }

    pub(super) fn install_designspace(
        &mut self,
        designspace: super::model::designspace::CanonicalDesignspace,
    ) {
        self.designspace = Some(designspace);
    }

    pub(super) fn replace_designspace_if_current(
        &mut self,
        expected: &super::model::designspace::CanonicalDesignspace,
        replacement: super::model::designspace::CanonicalDesignspace,
    ) -> Result<bool, SourceStructureRestoreError> {
        if self.designspace.as_ref() != Some(expected) {
            return Err(SourceStructureRestoreError::Stale);
        }
        if expected == &replacement {
            return Ok(false);
        }
        self.designspace = Some(replacement);
        Ok(true)
    }

    pub(super) fn source_structure_snapshot(&self) -> CanonicalSourceStructureSnapshot {
        CanonicalSourceStructureSnapshot {
            glyph_geometry: self.geometry.clone(),
            glyphs: self.glyphs.clone(),
            source_formats: self.source_formats.clone(),
            source_metadata: self.source_metadata.clone(),
            source_ids: self.source_ids.clone(),
            designspace: self.designspace.clone(),
        }
    }

    pub(super) fn source_structure_matches(
        &self,
        snapshot: &CanonicalSourceStructureSnapshot,
    ) -> bool {
        self.geometry == snapshot.glyph_geometry
            && self.glyphs == snapshot.glyphs
            && self.source_formats == snapshot.source_formats
            && self.source_metadata == snapshot.source_metadata
            && self.source_ids == snapshot.source_ids
            && self.designspace == snapshot.designspace
    }

    pub(super) fn restore_source_structure_if_current(
        &mut self,
        expected: &CanonicalSourceStructureSnapshot,
        replacement: CanonicalSourceStructureSnapshot,
    ) -> Result<bool, SourceStructureRestoreError> {
        if !self.source_structure_matches(expected) {
            return Err(SourceStructureRestoreError::Stale);
        }
        if expected == &replacement {
            return Ok(false);
        }
        let required_next_source = replacement
            .source_ids
            .iter()
            .map(|source| source.0.saturating_add(1))
            .max()
            .unwrap_or(0);
        self.geometry = replacement.glyph_geometry;
        self.reindex_geometry();
        self.glyphs = replacement.glyphs;
        self.rebuild_component_dependents();
        self.source_formats = replacement.source_formats;
        self.source_metadata = replacement.source_metadata;
        self.source_ids = replacement.source_ids;
        self.designspace = replacement.designspace;
        self.next_source = self.next_source.max(required_next_source);
        self.revision = self.revision.wrapping_add(1);
        Ok(true)
    }

    pub(super) fn restore_source_metadata_if_current(
        &mut self,
        expected: &CanonicalSourceMetadataSnapshot,
        replacement: CanonicalSourceMetadataSnapshot,
    ) -> Result<Vec<SourceId>, SourceMetadataRestoreError> {
        let live_sources: Vec<_> = self.source_metadata.keys().copied().collect();
        let expected_sources: Vec<_> = expected.metadata.keys().copied().collect();
        let replacement_sources: Vec<_> = replacement.metadata.keys().copied().collect();
        if live_sources != expected_sources || expected_sources != replacement_sources {
            return Err(SourceMetadataRestoreError::SourceSetMismatch);
        }
        if self.source_metadata != expected.metadata {
            return Err(SourceMetadataRestoreError::Stale);
        }
        let affected = live_sources
            .into_iter()
            .filter(|source| self.source_metadata.get(source) != replacement.metadata.get(source))
            .collect::<Vec<_>>();
        if affected.is_empty() {
            return Ok(affected);
        }
        self.source_metadata = replacement.metadata;
        self.revision = self.revision.wrapping_add(1);
        Ok(affected)
    }

    pub(super) fn glyph_view(&self, name: &str) -> Option<GlyphView<'_>> {
        Some(GlyphView {
            name: self.glyphs.get_key_value(name)?.0,
            glyph: self.glyphs.get(name)?,
            data: self,
        })
    }

    pub(super) fn layer_view(
        &self,
        name: &str,
        id: &LayerId,
    ) -> Option<super::babelfont::LayerView<'_>> {
        let preserved = self.glyphs.get(name)?.layers.get(id)?;
        let layer = self
            .geometry(name)?
            .get_layer(&super::babelfont::layer_key(id))?;
        Some(super::babelfont::LayerView::new(layer, preserved))
    }

    pub(super) fn layer_edit_draft(
        &self,
        name: &str,
        id: &LayerId,
    ) -> Option<super::LayerEditDraft> {
        let preserved = self.glyphs.get(name)?.layers.get(id)?.as_ref().clone();
        let layer = self
            .geometry(name)?
            .get_layer(&super::babelfont::layer_key(id))?
            .clone();
        Some(super::LayerEditDraft::new(layer, preserved))
    }

    pub(super) fn layer_snapshot(
        &self,
        address: &GlyphLayerAddress,
    ) -> Option<super::CanonicalLayerSnapshot> {
        let preserved = self
            .glyphs
            .get(&address.glyph)?
            .layers
            .get(&address.layer)?
            .as_ref()
            .clone();
        let layer = self
            .geometry(&address.glyph)?
            .get_layer(&super::babelfont::layer_key(&address.layer))?
            .clone();
        Some(super::CanonicalLayerSnapshot::new(
            address.clone(),
            layer,
            preserved,
        ))
    }

    pub(super) fn layer_matches_snapshot(
        &self,
        expected: &super::CanonicalLayerSnapshot,
    ) -> Option<bool> {
        let address = expected.address();
        let preserved = self
            .glyphs
            .get(&address.glyph)?
            .layers
            .get(&address.layer)?;
        let layer = self
            .geometry(&address.glyph)?
            .get_layer(&super::babelfont::layer_key(&address.layer))?;
        Some(expected.matches_layer(layer, preserved))
    }

    pub(super) fn feature_text(&self, source: SourceId) -> Option<&str> {
        Some(&self.source_metadata.get(&source)?.feature_text)
    }

    pub(super) fn font_metadata(
        &self,
        source: SourceId,
    ) -> Option<&super::canonical_metadata::CanonicalFontMetadata> {
        Some(&self.source_metadata.get(&source)?.font_metadata)
    }

    pub(super) fn font_info(
        &self,
        source: SourceId,
    ) -> Option<&super::model::font_info::CanonicalFontInfo> {
        Some(&self.source_metadata.get(&source)?.font_info)
    }

    pub(super) fn source_glyph_metadata(
        &self,
        source: SourceId,
        name: &str,
    ) -> Option<&super::model::glyph_metadata::CanonicalSourceGlyphMetadata> {
        self.glyphs.get(name)?.source_metadata.get(&source)
    }

    pub(super) fn glyph_order(&self, source: SourceId) -> Option<Vec<String>> {
        self.source_formats.get(&source)?.glyph_order()
    }

    pub(super) fn glyph_production_name(&self, source: SourceId, name: &str) -> Option<&str> {
        self.source_formats.get(&source)?.production_name(name)
    }

    pub(super) fn set_glyph_exported(
        &mut self,
        name: &str,
        exported: bool,
    ) -> Result<bool, String> {
        let Some(glyph) = self.glyphs.get(name) else {
            return Err(format!("missing glyph {name}"));
        };
        let mut target_sources = Vec::new();
        for &source in &self.source_ids {
            let has_default = self.source_formats.get(&source).is_some_and(|format| {
                glyph.layers.contains_key(&LayerId {
                    source,
                    name: format.default_layer_name().to_owned(),
                })
            });
            if !has_default && !glyph.source_metadata.contains_key(&source) {
                continue;
            }
            let current = glyph
                .source_metadata
                .get(&source)
                .is_none_or(super::model::glyph_metadata::CanonicalSourceGlyphMetadata::exported);
            if current != exported {
                target_sources.push(source);
            }
        }
        if target_sources.is_empty() {
            return Ok(false);
        }
        let glyph = self
            .glyphs
            .get_mut(name)
            .expect("validated glyph remains present");
        for source in target_sources {
            glyph
                .source_metadata
                .entry(source)
                .or_default()
                .set_exported(exported);
        }
        self.revision = self.revision.wrapping_add(1);
        Ok(true)
    }

    pub(super) fn set_glyph_production_name(
        &mut self,
        name: &str,
        production_name: Option<&str>,
    ) -> Result<bool, String> {
        if !self.glyphs.contains_key(name) {
            return Err(format!("missing glyph {name}"));
        }
        let mut target_sources = Vec::new();
        for &source in &self.source_ids {
            if let Some(format) = self.source_formats.get(&source)
                && format.production_name_would_change(name, production_name)?
            {
                target_sources.push(source);
            }
        }
        if target_sources.is_empty() {
            return Ok(false);
        }
        for source in target_sources {
            if let Some(format) = self.source_formats.get_mut(&source) {
                format.set_production_name(name, production_name)?;
            }
        }
        self.revision = self.revision.wrapping_add(1);
        Ok(true)
    }

    pub(super) fn source_image(
        &self,
        source: SourceId,
        path: &std::path::Path,
    ) -> Option<std::sync::Arc<[u8]>> {
        self.source_formats.get(&source)?.image_bytes(path).ok()?
    }

    pub(super) fn source_image_paths(&self, source: SourceId) -> Vec<std::path::PathBuf> {
        self.source_formats
            .get(&source)
            .map(|format| format.image_paths())
            .unwrap_or_default()
    }

    pub(super) fn remove_source_image(&mut self, source: SourceId, path: &std::path::Path) -> bool {
        let removed = self
            .source_formats
            .get_mut(&source)
            .is_some_and(|format| format.remove_image(path));
        if removed {
            self.revision = self.revision.wrapping_add(1);
        }
        removed
    }

    pub(super) fn install_source_image(
        &mut self,
        source: SourceId,
        path: std::path::PathBuf,
        bytes: Vec<u8>,
    ) -> Result<bool, String> {
        let format = self
            .source_formats
            .get_mut(&source)
            .ok_or_else(|| "source does not exist".to_owned())?;
        if format
            .image_bytes(&path)?
            .is_some_and(|current| current.as_ref() == bytes)
        {
            return Ok(false);
        }
        format.install_image(path, bytes)?;
        self.revision = self.revision.wrapping_add(1);
        Ok(true)
    }

    pub(super) fn source_metadata_edit_draft(
        &self,
        source: SourceId,
    ) -> Option<SourceMetadataEditDraft> {
        Some(SourceMetadataEditDraft {
            metadata: self.source_metadata.get(&source)?.clone(),
        })
    }

    pub(super) fn commit_source_metadata_edit(
        &mut self,
        source: SourceId,
        draft: SourceMetadataEditDraft,
    ) -> Result<bool, super::DocumentEditError> {
        draft
            .metadata
            .font_info
            .validate()
            .map_err(|_| super::DocumentEditError::InvalidFontInfo)?;
        let Some(metadata) = self.source_metadata.get_mut(&source) else {
            return Err(super::DocumentEditError::MissingSource);
        };
        if *metadata == draft.metadata {
            return Ok(false);
        }
        *metadata = draft.metadata;
        self.revision = self.revision.wrapping_add(1);
        Ok(true)
    }

    pub(super) fn commit_layer_edit(
        &mut self,
        name: &str,
        id: &LayerId,
        draft: super::LayerEditDraft,
    ) -> Option<super::babelfont::LayerDelta> {
        let key = super::babelfont::layer_key(id);
        let position = self.geometry_position(name);
        let preserved = self
            .glyphs
            .get_mut(name)
            .and_then(|glyph| glyph.layers.get_mut(id))?;
        let layer = position
            .and_then(|index| self.geometry.0.get_mut(index))
            .and_then(|glyph| glyph.get_layer_mut(&key))?;
        let delta = draft.delta_from(layer, preserved);
        if delta.is_empty() {
            return None;
        }
        let (new_layer, new_preserved) = draft.into_parts();
        let address = GlyphLayerAddress {
            glyph: name.to_owned(),
            layer: id.clone(),
        };
        if delta.mark_inputs {
            Self::update_component_dependents(
                &mut self.component_dependents,
                &address,
                Some(layer),
                Some(&new_layer),
            );
        }
        *layer = new_layer;
        **preserved = new_preserved;
        self.revision = self.revision.wrapping_add(1);
        self.record_layer_changes([(address, delta)]);
        Some(delta)
    }

    pub(super) fn commit_layer_edits(
        &mut self,
        drafts: Vec<(GlyphLayerAddress, super::LayerEditDraft)>,
    ) -> Option<Vec<(GlyphLayerAddress, super::babelfont::LayerDelta)>> {
        let mut seen = HashSet::new();
        let deltas = drafts
            .iter()
            .map(|(address, draft)| {
                if !seen.insert(address.clone()) {
                    return None;
                }
                let preserved = self
                    .glyphs
                    .get(&address.glyph)?
                    .layers
                    .get(&address.layer)?;
                let layer = self
                    .geometry(&address.glyph)?
                    .get_layer(&super::babelfont::layer_key(&address.layer))?;
                Some(draft.delta_from(layer, preserved))
            })
            .collect::<Option<Vec<_>>>()?;
        let changed = drafts
            .into_iter()
            .zip(deltas)
            .filter_map(|((address, draft), delta)| {
                if delta.is_empty() {
                    return None;
                }
                let (layer, preserved) = draft.into_parts();
                let position = self
                    .geometry_position(&address.glyph)
                    .expect("validated glyph geometry");
                let previous = self.geometry.0[position]
                    .get_layer_mut(&super::babelfont::layer_key(&address.layer))
                    .expect("validated glyph layer geometry");
                if delta.mark_inputs {
                    Self::update_component_dependents(
                        &mut self.component_dependents,
                        &address,
                        Some(previous),
                        Some(&layer),
                    );
                }
                *previous = layer;
                **self
                    .glyphs
                    .get_mut(&address.glyph)
                    .expect("validated glyph preservation")
                    .layers
                    .get_mut(&address.layer)
                    .expect("validated glyph layer preservation") = preserved;
                Some((address, delta))
            })
            .collect::<Vec<_>>();
        if !changed.is_empty() {
            self.revision = self.revision.wrapping_add(1);
            self.record_layer_changes(changed.iter().cloned());
        }
        Some(changed)
    }

    pub(super) fn copy_layer(&mut self, name: &str, from: &LayerId, to: &LayerId) -> bool {
        if self
            .glyphs
            .get(name)
            .is_some_and(|glyph| glyph.layers.contains_key(to))
        {
            return false;
        }
        let Some((layer, preserved)) = self
            .glyphs
            .get(name)
            .and_then(|glyph| glyph.layers.get(from))
            .zip(
                self.geometry(name)
                    .and_then(|glyph| glyph.get_layer(&super::babelfont::layer_key(from))),
            )
            .map(|(preserved, layer)| super::babelfont::copy_layer(layer, preserved, to))
        else {
            return false;
        };
        self.glyphs
            .get_mut(name)
            .expect("source layer retains its glyph")
            .layers
            .insert(to.clone(), preserved.into());
        let address = GlyphLayerAddress {
            glyph: name.to_owned(),
            layer: to.clone(),
        };
        Self::update_component_dependents(
            &mut self.component_dependents,
            &address,
            None,
            Some(&layer),
        );
        self.geometry_mut(name)
            .expect("source layer retains its geometry")
            .layers
            .push(layer);
        true
    }

    pub(super) fn remove_layer(&mut self, name: &str, id: &LayerId) -> bool {
        let key = super::babelfont::layer_key(id);
        let Some(glyph) = self.glyphs.get(name) else {
            return false;
        };
        if !glyph.layers.contains_key(id)
            || self
                .geometry(name)
                .and_then(|glyph| glyph.get_layer(&key))
                .is_none()
        {
            return false;
        }
        let position = self.geometry_position(name);
        let glyph = self.glyphs.get_mut(name).expect("validated glyph");
        glyph.layers.remove(id);
        let geometry = position
            .and_then(|index| self.geometry.0.get_mut(index))
            .expect("preserved layer retains its geometry");
        let address = GlyphLayerAddress {
            glyph: name.to_owned(),
            layer: id.clone(),
        };
        Self::update_component_dependents(
            &mut self.component_dependents,
            &address,
            geometry.get_layer(&key),
            None,
        );
        geometry
            .layers
            .retain(|layer| layer.id.as_deref() != Some(key.as_str()));
        if glyph.layers.is_empty() {
            self.glyphs.remove(name);
            self.geometry.0.retain(|glyph| glyph.name != name);
            self.reindex_geometry();
        }
        true
    }

    pub(super) fn remove_empty_layer_container(&mut self, id: &LayerId) -> bool {
        if self.has_layer(id) {
            return false;
        }
        let Some(format) = self.source_formats.get_mut(&id.source) else {
            return false;
        };
        let removed = format.remove_empty_layer(&id.name);
        if removed {
            self.revision = self.revision.wrapping_add(1);
        }
        removed
    }

    pub(super) fn has_layer(&self, id: &LayerId) -> bool {
        self.glyphs
            .values()
            .any(|glyph| glyph.layers.contains_key(id))
    }

    pub(super) fn dependent_component_layers(&self, name: &str) -> Vec<GlyphLayerAddress> {
        self.component_dependents
            .get(name)
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }

    /// Rebuild the reverse index after bulk import or structural history restoration.
    pub(super) fn rebuild_component_dependents(&mut self) {
        let mut dependents = HashMap::new();
        for (name, glyph) in &self.glyphs {
            let Some(geometry) = self.geometry(name) else {
                continue;
            };
            for id in glyph.layers.keys() {
                let Some(layer) = geometry.get_layer(&super::babelfont::layer_key(id)) else {
                    continue;
                };
                let address = GlyphLayerAddress {
                    glyph: name.clone(),
                    layer: id.clone(),
                };
                Self::update_component_dependents(&mut dependents, &address, None, Some(layer));
            }
        }
        self.component_dependents = dependents.into();
    }

    fn update_component_dependents(
        dependents: &mut HashMap<String, BTreeSet<GlyphLayerAddress>>,
        address: &GlyphLayerAddress,
        previous: Option<&babelfont::Layer>,
        replacement: Option<&babelfont::Layer>,
    ) {
        for component in previous.into_iter().flat_map(|layer| layer.components()) {
            let name = component.reference.as_str();
            if let Some(layers) = dependents.get_mut(name) {
                layers.remove(address);
                if layers.is_empty() {
                    dependents.remove(name);
                }
            }
        }
        for component in replacement.into_iter().flat_map(|layer| layer.components()) {
            dependents
                .entry(component.reference.to_string())
                .or_default()
                .insert(address.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use norad::{Font, Glyph};

    use super::*;

    #[test]
    fn structural_edit_shares_unchanged_payloads_in_a_large_font() {
        let mut font = Font::new();
        for index in 0..2048 {
            font.default_layer_mut()
                .insert_glyph(Glyph::new(&format!("glyph{index:04}")));
        }
        let data = crate::font::persistence::ufo_codec::decode_source(&font).unwrap();
        let before = data.source_structure_snapshot();
        let mut after = before.clone();
        assert!(std::ptr::eq(
            &*before.glyph_geometry.0,
            &*after.glyph_geometry.0
        ));
        after.add_empty_glyph("additional", 500.0, None).unwrap();
        for (old, new) in before
            .glyph_geometry
            .0
            .iter()
            .zip(after.glyph_geometry.0.iter())
        {
            assert!(std::ptr::eq(old.as_ref(), new.as_ref()));
            let old = &before.glyphs[old.name.as_str()];
            let new = &after.glyphs[new.name.as_str()];
            assert!(std::ptr::eq(&*old.layers, &*new.layers));
        }
        assert_eq!(before.glyph_geometry.0.len(), 2048);
        assert_eq!(after.glyph_geometry.0.len(), 2049);
    }

    #[test]
    fn component_dependents_are_direct_unique_layers_in_canonical_order() {
        let composite = |name: &str, base: &str| {
            let mut glyph = Glyph::new(name);
            glyph.components.push(norad::Component::new(
                norad::Name::new(base).unwrap(),
                norad::AffineTransform::default(),
                None,
            ));
            glyph
        };
        let mut font = Font::new();
        font.default_layer_mut().insert_glyph(Glyph::new("A"));
        let mut repeated = composite("B", "A");
        repeated.components.push(repeated.components[0].clone());
        font.default_layer_mut().insert_glyph(repeated);
        font.default_layer_mut().insert_glyph(composite("C", "A"));
        font.default_layer_mut().insert_glyph(composite("D", "C"));
        let auxiliary = font.layers.new_layer("a.reference").unwrap();
        auxiliary.insert_glyph(composite("B", "A"));
        auxiliary.insert_glyph(composite("C", "A"));
        let mut data = crate::font::persistence::ufo_codec::decode_source(&font).unwrap();
        data.geometry.0.reverse();
        let address = |glyph: &str, layer: &str| GlyphLayerAddress {
            glyph: glyph.into(),
            layer: LayerId {
                source: SourceId(0),
                name: layer.into(),
            },
        };
        assert_eq!(
            data.dependent_component_layers("A"),
            [
                address("B", "a.reference"),
                address("B", "public.default"),
                address("C", "a.reference"),
                address("C", "public.default"),
            ]
        );

        let edited = address("C", "a.reference");
        let mut draft = data.layer_edit_draft(&edited.glyph, &edited.layer).unwrap();
        let component = draft.view().components().next().unwrap().id();
        assert!(draft.set_component_reference(component, "B").unwrap());
        assert!(
            data.commit_layer_edit(&edited.glyph, &edited.layer, draft)
                .is_some()
        );
        assert!(!data.dependent_component_layers("A").contains(&edited));
        assert_eq!(
            data.dependent_component_layers("B"),
            std::slice::from_ref(&edited)
        );
        assert!(data.remove_layer(&edited.glyph, &edited.layer));
        assert!(data.dependent_component_layers("B").is_empty());
        let default = address("C", "public.default");
        assert!(data.copy_layer(&edited.glyph, &default.layer, &edited.layer));
        assert!(data.dependent_component_layers("A").contains(&edited));
    }

    #[test]
    fn structural_restore_is_guarded_and_preserves_allocator() {
        let mut original = Font::new();
        original.default_layer_mut().insert_glyph(Glyph::new("A"));
        let original_data = crate::font::persistence::ufo_codec::decode_source(&original).unwrap();
        let before = original_data.source_structure_snapshot();

        let mut edited = original;
        edited.default_layer_mut().insert_glyph(Glyph::new("B"));
        let mut data = crate::font::persistence::ufo_codec::decode_source(&edited).unwrap();
        data.next_source = 17;
        let after = data.source_structure_snapshot();
        let revision = data.revision;

        assert_eq!(
            data.restore_source_structure_if_current(&after, before.clone()),
            Ok(true)
        );
        assert_eq!(data.source_structure_snapshot(), before);
        assert_eq!(data.next_source, 17);
        assert_eq!(data.revision, revision.wrapping_add(1));

        let restored_revision = data.revision;
        assert_eq!(
            data.restore_source_structure_if_current(&before, before.clone()),
            Ok(false)
        );
        assert_eq!(data.revision, restored_revision);
        assert_eq!(
            data.restore_source_structure_if_current(&after, before),
            Err(SourceStructureRestoreError::Stale)
        );
        assert_eq!(data.revision, restored_revision);
    }
}
