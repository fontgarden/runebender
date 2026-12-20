// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Source and auxiliary-layer authoring transactions.
//!
//! Source identity survives display-order changes. Removing a source updates the
//! document; it never deletes its UFO directory. Structural undo refuses to
//! overwrite later content edits, which must be undone first.

use super::*;
use std::collections::{BTreeMap, HashMap};

use crate::font::CanonicalSourceStructureSnapshot;
use crate::font::LayerView;
use crate::font::canonical_metadata::CanonicalFontMetadata;
use crate::font::history::HistoryDirection;
use crate::font::model::designspace::{
    AxisId, CanonicalCondition, CanonicalConditionSet, CanonicalInstance, CanonicalLocation,
    CanonicalRule, CanonicalSubstitution, CrossAxisMapping, InstanceId, RuleId, SourceDescriptor,
    SourceOrderEntry, SparseSourceDescriptor,
};
use crate::font::model::font_info::CanonicalFontInfo;
use crate::font::variable::source_builder;

#[derive(Debug, Clone)]
pub(super) struct SourceFrame {
    canonical: CanonicalSourceStructureSnapshot,
    active: Option<SourceId>,
}

impl PartialEq for SourceFrame {
    fn eq(&self, other: &Self) -> bool {
        self.canonical == other.canonical
    }
}

impl SourceFrame {
    pub(super) fn capture(project: &Project) -> Self {
        Self::from_snapshot(project, project.variable.source_structure_snapshot())
    }

    pub(super) fn from_snapshot(
        project: &Project,
        canonical: CanonicalSourceStructureSnapshot,
    ) -> Self {
        Self {
            active: canonical.source_ids().get(project.active).copied(),
            canonical,
        }
    }

    pub(super) fn matches(&self, project: &Project) -> bool {
        project.variable.source_structure_matches(&self.canonical)
    }

    pub(super) fn restore_if_current(
        &self,
        project: &mut Project,
        expected: &Self,
    ) -> Result<(), String> {
        if !expected.matches(project) {
            return Err("source structure changed after history capture".into());
        }
        if project.document_designspace().is_none()
            && (expected.canonical.source_ids() != self.canonical.source_ids()
                || project.sources.len() != self.canonical.source_ids().len())
        {
            return Err("standalone source history changed source identities".into());
        }
        let previous_ids = project.variable.source_ids.clone();
        let canonical_changed = project
            .variable
            .restore_source_structure_if_current(&expected.canonical, self.canonical.clone())
            .map_err(|_| "canonical source structure changed after history capture")?;
        if !canonical_changed {
            project.variable.revision = project.variable.revision.wrapping_add(1);
        }
        let Some(designspace) = project.document_designspace().cloned() else {
            debug_assert_eq!(
                previous_ids, project.variable.source_ids,
                "a standalone source-history frame retains its source identities"
            );
            project.active = self
                .active
                .and_then(|active| {
                    project
                        .variable
                        .source_ids
                        .iter()
                        .position(|source| *source == active)
                })
                .unwrap_or(0);
            project.finish_source_restore();
            return Ok(());
        };
        let source_ids = designspace.full_source_order().collect::<Vec<_>>();
        let sources = source_ids
            .iter()
            .map(|id| {
                designspace
                    .sources()
                    .iter()
                    .find(|source| source.id() == *id)
                    .ok_or_else(|| format!("missing structural descriptor for source {}", id.0))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let previous_sources = std::mem::take(&mut project.sources);
        project.master_names = sources
            .iter()
            .map(|source| source.display_name().into())
            .collect();
        project.master_locations = sources
            .iter()
            .map(|source| source.location.to_normalized(designspace.axes()))
            .collect::<Result<_, _>>()?;
        project.brace = designspace
            .source_order()
            .iter()
            .filter_map(|entry| match entry {
                SourceOrderEntry::Full(_) => None,
                SourceOrderEntry::Sparse(layer) => Some((
                    layer,
                    designspace
                        .sparse_sources()
                        .iter()
                        .find(|source| source.layer == *layer),
                )),
            })
            .map(|(layer, source)| {
                let source = source
                    .ok_or_else(|| format!("missing sparse descriptor for layer {}", layer.name))?;
                let master = source_ids
                    .iter()
                    .position(|id| *id == layer.source)
                    .ok_or_else(|| format!("missing source for sparse layer {}", layer.name))?;
                Ok(BraceSource {
                    master,
                    layer: layer.name.clone(),
                    location: source.location.to_normalized(designspace.axes())?,
                })
            })
            .collect::<Result<_, String>>()?;
        project.active = self
            .active
            .and_then(|active| source_ids.iter().position(|source| *source == active))
            .unwrap_or(0);
        project.rebuild_source_states(&sources, previous_ids, previous_sources)?;
        project.refresh_axes_from_doc();
        project.refresh_instances_from_doc();
        project.finish_source_restore();
        Ok(())
    }
}

impl Project {
    fn finish_source_change(&mut self) {
        self.finish_source_restore();
    }

    fn finish_source_restore(&mut self) {
        self.model = (!self.axes.is_empty()).then(|| {
            VariationModel::new(&self.master_locations).expect("source locations were validated")
        });
        self.ds_dirty = self.document_designspace().is_some();
        for source in &mut self.sources {
            source.dirty = true;
        }
        self.snap_location_to_master(self.active);
        self.compute_compat();
    }

    fn rebuild_source_states(
        &mut self,
        descriptors: &[&SourceDescriptor],
        previous_ids: Vec<SourceId>,
        previous_sources: Vec<SourceState>,
    ) -> Result<(), String> {
        let mut previous = previous_ids
            .into_iter()
            .zip(previous_sources)
            .collect::<BTreeMap<_, _>>();
        let source_directory = self
            .export_source
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| {
                previous
                    .values()
                    .next()
                    .and_then(|source| source.source_path.parent())
                    .map(Path::to_path_buf)
            });
        let rebuilt = self
            .variable
            .source_ids
            .iter()
            .copied()
            .map(|id| {
                let descriptor = descriptors
                    .iter()
                    .find(|descriptor| descriptor.id() == id)
                    .ok_or_else(|| format!("missing structural descriptor for source {}", id.0))?;
                let old = previous
                    .remove(&id)
                    .or_else(|| self.removed_sources.remove(&id));
                let path = old.as_ref().map_or_else(
                    || {
                        source_directory.as_ref().map_or_else(
                            || PathBuf::from(&descriptor.filename),
                            |directory| directory.join(&descriptor.filename),
                        )
                    },
                    |source| source.source_path.clone(),
                );
                let mut rebuilt = SourceState::new(path, true);
                if let Some(mut old) = old {
                    rebuilt.preserved_files = std::mem::take(&mut old.preserved_files);
                }
                Ok(rebuilt)
            })
            .collect::<Result<_, String>>()?;
        self.removed_sources.extend(previous);
        self.sources = rebuilt;
        Ok(())
    }

    fn record_source_change(&mut self, before: SourceFrame) {
        let revision = self.variable.revision;
        self.finish_source_change();
        let after = SourceFrame::capture(self);
        if before.canonical != after.canonical && self.variable.revision == revision {
            self.variable.revision = self.variable.revision.wrapping_add(1);
        }
        self.edit_transaction_history.record_pair(
            "Edit sources and layers",
            Checkpoint::Sources(before),
            Checkpoint::Sources(after),
        );
    }

    /// Restore the structure captured in `before` after a step that should not fail did fail.
    ///
    /// Returns `error` for the caller, so a rejected command leaves no partial change.
    fn abandon_source_change(&mut self, before: &SourceFrame, error: &str) -> String {
        let current = SourceFrame::capture(self);
        match before.restore_if_current(self, &current) {
            Ok(()) => error.into(),
            Err(restore) => format!("{error}; {restore}"),
        }
    }

    fn record_canonical_source_change(&mut self, before: SourceFrame) {
        self.finish_source_restore();
        let after = SourceFrame::capture(self);
        self.edit_transaction_history.record_pair(
            "Edit sources and layers",
            Checkpoint::Sources(before),
            Checkpoint::Sources(after),
        );
    }

    fn interpolated_source_metadata(
        &self,
        default_source: SourceId,
        name: &str,
        location: &Location,
    ) -> Result<(String, CanonicalFontMetadata, CanonicalFontInfo), String> {
        let feature_text = self
            .document_feature_text(default_source)
            .ok_or("missing default source feature text")?
            .to_owned();
        let model = VariationModel::new(&self.master_locations)?;
        let weights = model.weights(location)?;
        let mut pairs = HashMap::new();
        for (source, weight) in self.document_sources().zip(weights) {
            let metadata = self
                .document_font_metadata(source.id())
                .ok_or_else(|| format!("missing metadata for source {}", source.id().0))?;
            for (left, right, value) in metadata.kerning_pairs() {
                *pairs.entry((left, right)).or_insert(0.0) += value * weight;
            }
        }
        let mut font_metadata = CanonicalFontMetadata::from_raw(
            self.document_font_metadata(default_source)
                .ok_or("missing default source metadata")?
                .groups()
                .clone(),
            BTreeMap::new(),
        )
        .map_err(|error| error.to_string())?;
        for ((left, right), value) in pairs {
            font_metadata
                .set_kerning_pair(left.clone(), right.clone(), Some(value))
                .map_err(|error| error.to_string())?;
        }

        let source_info = self
            .document_sources()
            .map(|source| {
                self.document_font_info(source.id())
                    .cloned()
                    .ok_or_else(|| format!("missing font info for source {}", source.id().0))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let metrics = source_info
            .iter()
            .map(|info| {
                let resolved = info.metrics.resolved();
                vec![
                    resolved.ascender,
                    resolved.descender,
                    resolved.x_height,
                    resolved.cap_height,
                ]
            })
            .collect::<Vec<_>>();
        let metrics = model.interpolate(&metrics, location)?;
        let mut font_info = self
            .document_font_info(default_source)
            .cloned()
            .ok_or("missing default source font info")?;
        font_info.names.style_name = Some(name.to_owned());
        font_info.metrics.ascender = Some(metrics[0]);
        font_info.metrics.descender = Some(metrics[1]);
        font_info.metrics.x_height = Some(metrics[2]);
        font_info.metrics.cap_height = Some(metrics[3]);
        font_info.validate().map_err(|error| error.to_string())?;
        Ok((feature_text, font_metadata, font_info))
    }

    /// Whether a structural source/layer operation is available to undo or redo.
    pub fn has_source_history(&self, redo: bool) -> bool {
        let direction = if redo {
            HistoryDirection::Redo
        } else {
            HistoryDirection::Undo
        };
        self.edit_transaction_history
            .depth(Scope::Sources, direction)
            != 0
    }

    /// Undo or redo one source/layer transaction, preserving later unrelated edits.
    pub fn undo_sources(&mut self, direction: HistoryDirection) -> Result<bool, String> {
        self.replay_checkpoint(Scope::Sources, direction)
            .map(|outcome| matches!(outcome, DocumentHistoryReplayOutcome::Changed { .. }))
            .map_err(|_| {
                "Undo later glyph or metadata edits before this source/layer change".into()
            })
    }

    /// Add a complete source interpolated at normalized design coordinates.
    /// `filename` is a new UFO path relative to the Designspace file.
    pub fn add_interpolated_source(
        &mut self,
        name: &str,
        filename: &str,
        location: &Location,
    ) -> Result<SourceId, String> {
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("adding a source requires a Designspace")?;
        if name.trim().is_empty() {
            return Err("source name must not be empty".into());
        }
        let path = Path::new(filename);
        if path.extension().is_none_or(|extension| extension != "ufo")
            || !path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return Err("choose a relative .ufo filename inside the project directory".into());
        }
        if designspace
            .sources()
            .iter()
            .any(|source| source.filename.eq_ignore_ascii_case(filename))
        {
            return Err("that UFO destination is already used".into());
        }
        let directory = self
            .export_source
            .as_deref()
            .and_then(Path::parent)
            .or_else(|| self.sources[0].source_path.parent())
            .unwrap_or(Path::new("."));
        let destination = directory.join(filename);
        if destination.exists() {
            return Err("the new source destination already exists".into());
        }
        let exact_location = CanonicalLocation::from_normalized(location, designspace.axes())?;
        let location = exact_location.to_normalized(designspace.axes())?;
        let mut locations = self.master_locations.clone();
        locations.push(location.clone());
        VariationModel::new(&locations)?;
        let default = self
            .master_locations
            .iter()
            .position(|l| l.values().all(|v| *v == 0.0))
            .ok_or("missing default source")?;
        let default_source = self
            .source_id(default)
            .ok_or("missing default source identity")?;
        let default_layer = self
            .document_source(default_source)
            .ok_or("missing default source")?
            .default_layer();
        let id = SourceId(self.variable.next_source);
        let target_layer = LayerId {
            source: id,
            name: default_layer.name.clone(),
        };
        let glyph_names = self.glyph_names().map(str::to_owned).collect::<Vec<_>>();
        let mut layers = Vec::new();
        for glyph in glyph_names {
            if self.glyph_sources(&glyph)?.is_empty() {
                continue;
            }
            let interpolated = self.try_interpolated_layer_at(&glyph, &location)?;
            let base = self
                .capture_document_layer(&GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer: default_layer.clone(),
                })
                .ok_or_else(|| format!("missing default layer for {glyph}"))?;
            layers.push(source_builder::interpolated_source_layer(
                base,
                &interpolated,
                GlyphLayerAddress {
                    glyph,
                    layer: target_layer.clone(),
                },
            )?);
        }
        let (feature_text, font_metadata, font_info) =
            self.interpolated_source_metadata(default_source, name, &location)?;
        let mut descriptor =
            SourceDescriptor::new(id, filename.to_owned(), exact_location, target_layer)?;
        descriptor.name = Some(format!("source-{}", id.0));
        descriptor.style_name = Some(name.to_owned());
        let mut replacement = designspace.clone();
        let display_index = replacement.sources().len();
        // A full source at an intermediate location takes over participation.
        // Keep the original sparse layer and its metadata as an auxiliary layer.
        replacement.edit_checked(|draft| {
            draft.remove_sparse_at_normalized_location(&location)?;
            draft.insert_source(descriptor, display_index)
        })?;
        let before = SourceFrame::capture(self);
        let mut canonical = before.canonical.clone();
        canonical.add_interpolated_source(
            id,
            default_source,
            replacement,
            feature_text,
            font_metadata,
            font_info,
            layers,
        )?;
        self.variable
            .restore_source_structure_if_current(&before.canonical, canonical)
            .map_err(|_| "canonical source structure changed while adding a source")?;
        self.ds_dirty = true;
        self.brace.retain(|source| source.location != location);
        self.sources.push(SourceState::new(destination, true));
        self.master_names.push(name.into());
        self.master_locations.push(location);
        self.active = self.sources.len() - 1;
        self.record_canonical_source_change(before);
        Ok(id)
    }

    /// Remove a non-default source and its layer-source descriptors.
    /// Its on-disk UFO is retained; Undo restores the in-memory source.
    pub fn remove_source(&mut self, id: SourceId) -> Result<(), String> {
        let index = self.source_index(id).ok_or("unknown source")?;
        if self.sources.len() == 1
            || self
                .master_locations
                .get(index)
                .is_none_or(|l| l.values().all(|v| *v == 0.0))
        {
            return Err("the default source must remain in the project".into());
        }
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            draft.remove_source(id).ok_or("missing source descriptor")?;
            Ok(())
        })?;
        let before = SourceFrame::capture(self);
        let mut canonical = before.canonical.clone();
        canonical.remove_source(id, replacement)?;
        self.variable
            .restore_source_structure_if_current(&before.canonical, canonical)
            .map_err(|_| "canonical source structure changed while removing a source")?;
        self.ds_dirty = true;
        self.removed_sources.insert(id, self.sources.remove(index));
        self.master_names.remove(index);
        self.master_locations.remove(index);
        self.brace.retain_mut(|source| {
            if source.master == index {
                return false;
            }
            if source.master > index {
                source.master -= 1;
            }
            true
        });
        self.active = if self.active > index {
            self.active - 1
        } else if self.active == index {
            0
        } else {
            self.active
        };
        self.record_source_change(before);
        Ok(())
    }

    /// Move a source to a display position without changing any source identity.
    pub fn move_source(&mut self, id: SourceId, to: usize) -> Result<bool, String> {
        let from = self.source_index(id).ok_or("unknown source")?;
        if to >= self.sources.len() {
            return Err("source position is outside the source list".into());
        }
        if from == to {
            return Ok(false);
        }
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            draft.move_source(id, to)?;
            Ok(())
        })?;
        let before = SourceFrame::capture(self);
        let mut order: Vec<_> = (0..self.sources.len()).collect();
        let previous = order.remove(from);
        order.insert(to, previous);
        let moved_id = self.variable.source_ids.remove(from);
        self.variable.source_ids.insert(to, moved_id);
        if let Err(error) = self.install_source_designspace_edit(&designspace, replacement) {
            let moved_id = self.variable.source_ids.remove(to);
            self.variable.source_ids.insert(from, moved_id);
            return Err(error);
        }
        self.active = order
            .iter()
            .position(|index| *index == self.active)
            .expect("permutation");
        for source in &mut self.brace {
            source.master = order
                .iter()
                .position(|index| *index == source.master)
                .expect("permutation");
        }
        let source = self.sources.remove(from);
        self.sources.insert(to, source);
        let name = self.master_names.remove(from);
        self.master_names.insert(to, name);
        let location = self.master_locations.remove(from);
        self.master_locations.insert(to, location);
        self.record_source_change(before);
        Ok(true)
    }

    /// Rename a source and update its normalized location as one transaction.
    pub fn update_source(
        &mut self,
        id: SourceId,
        name: &str,
        location: &Location,
    ) -> Result<(), String> {
        let index = self.source_index(id).ok_or("unknown source")?;
        if name.trim().is_empty() {
            return Err("source name must not be empty".into());
        }
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        let exact_location = CanonicalLocation::from_normalized(location, designspace.axes())?;
        let location = exact_location.to_normalized(designspace.axes())?;
        let mut locations = self.master_locations.clone();
        locations[index] = location.clone();
        VariationModel::new(&locations)?;
        for source in designspace.sparse_sources() {
            if source.location.to_normalized(designspace.axes())? == location {
                return Err("This location has an intermediate layer source; add an interpolated source there to promote it first".into());
            }
        }
        let before = SourceFrame::capture(self);
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            let source = draft.source_mut(id).ok_or("missing source descriptor")?;
            source.style_name = Some(name.to_owned());
            source.location = exact_location;
            Ok(())
        })?;
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.master_names[index] = name.into();
        self.master_locations[index] = location;
        self.record_source_change(before);
        Ok(())
    }

    /// Register an existing auxiliary layer as a sparse interpolation source.
    pub fn add_sparse_source(
        &mut self,
        layer: &LayerId,
        location: &Location,
    ) -> Result<(), String> {
        let source_index = self.source_index(layer.source).ok_or("unknown source")?;
        let source = self.document_source(layer.source).ok_or("unknown source")?;
        if &source.default_layer() == layer {
            return Err("the default layer is already a full source".into());
        }
        if !self.variable.has_layer(layer) {
            return Err("the sparse source layer has no canonical glyphs".into());
        }
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        let exact = CanonicalLocation::from_normalized(location, designspace.axes())?;
        let owner = designspace
            .source_order()
            .iter()
            .position(|entry| *entry == SourceOrderEntry::Full(layer.source))
            .ok_or("sparse source owner is absent from source order")?;
        let mut order_index = owner + 1;
        while designspace.source_order().get(order_index).is_some_and(|entry| {
            matches!(entry, SourceOrderEntry::Sparse(candidate) if candidate.source == layer.source)
        }) {
            order_index += 1;
        }
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            draft.insert_sparse_source(
                SparseSourceDescriptor::new(layer.clone(), exact),
                order_index,
            )
        })?;
        let before = SourceFrame::capture(self);
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.brace.push(BraceSource {
            master: source_index,
            layer: layer.name.clone(),
            location: location.clone(),
        });
        self.record_canonical_source_change(before);
        Ok(())
    }

    /// Remove one named instance from the canonical Designspace.
    pub fn remove_instance(&mut self, id: InstanceId) -> Result<bool, String> {
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        if !designspace
            .instances()
            .iter()
            .any(|instance| instance.id() == id)
        {
            return Ok(false);
        }
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            draft.remove_instance(id).ok_or("missing instance")?;
            Ok(())
        })?;
        let before = SourceFrame::capture(self);
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.refresh_instances_from_doc();
        self.record_canonical_source_change(before);
        Ok(true)
    }

    /// Rebuild cached axis projections from the canonical Designspace.
    pub(super) fn refresh_axes_from_doc(&mut self) {
        let Some(designspace) = self.document_designspace() else {
            return;
        };
        self.axes = designspace
            .axes()
            .iter()
            .map(|axis| AxisInfo {
                name: axis.coordinates.name.clone(),
                tag: axis.coordinates.tag.clone().into(),
                min: axis.design_minimum(),
                default: axis.design_default(),
                max: axis.design_maximum(),
                user: axis.coordinates.clone(),
            })
            .collect();
    }

    /// Update an axis's user-to-design (`avar`) piecewise-linear mapping with full undo.
    pub fn set_axis_map(&mut self, id: AxisId, map: Vec<(f64, f64)>) -> Result<bool, String> {
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        let mut replacement = designspace.clone();
        let changed = replacement.edit_checked(|draft| {
            let axis = draft.axis_mut(id).ok_or("unknown axis identity")?;
            axis.set_map(map);
            axis.coordinates.validate()
        })?;
        if !changed {
            return Ok(false);
        }
        let before = SourceFrame::capture(self);
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.refresh_axes_from_doc();
        if let Some(doc) = self.document_designspace().cloned() {
            let sources = doc
                .full_source_order()
                .filter_map(|sid| doc.sources().iter().find(|s| s.id() == sid))
                .collect::<Vec<_>>();
            if let Ok(locs) = sources
                .iter()
                .map(|s| s.location.to_normalized(doc.axes()))
                .collect::<Result<Vec<_>, _>>()
            {
                self.master_locations = locs;
            }
        }
        self.refresh_instances_from_doc();
        self.record_canonical_source_change(before);
        Ok(true)
    }

    /// Add one named instance at a normalized location in the canonical Designspace.
    pub fn add_instance(
        &mut self,
        style_name: &str,
        location: &Location,
    ) -> Result<InstanceId, String> {
        let trimmed = style_name.trim();
        if trimmed.is_empty() {
            return Err("instance name must not be empty".into());
        }
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        let exact = CanonicalLocation::from_normalized(location, designspace.axes())?;
        let id = designspace.next_instance_id();
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            draft.insert_instance(CanonicalInstance::new(id, trimmed.to_owned(), exact))
        })?;
        let before = SourceFrame::capture(self);
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.refresh_instances_from_doc();
        self.record_canonical_source_change(before);
        Ok(id)
    }

    /// Add a Designspace `<rule>` (bracket-layer conditional substitution) with full undo.
    pub fn add_rule(
        &mut self,
        name: &str,
        axis_id: AxisId,
        minimum: Option<f64>,
        maximum: Option<f64>,
        from_glyph: &str,
        to_glyph: &str,
    ) -> Result<RuleId, String> {
        let from = from_glyph.trim();
        let to = to_glyph.trim();
        if from.is_empty() || to.is_empty() {
            return Err(
                "rule substitution requires both source and replacement glyph names".into(),
            );
        }
        if minimum.is_none() && maximum.is_none() {
            return Err("rule condition requires at least a minimum or maximum bound".into());
        }
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        let id = designspace.next_rule_id();
        let rule_name = (!name.trim().is_empty()).then(|| name.trim().to_owned());
        let condition_set = CanonicalConditionSet {
            conditions: vec![CanonicalCondition {
                axis: axis_id,
                minimum,
                maximum,
            }],
        };
        let substitution = CanonicalSubstitution {
            name: from.to_owned(),
            replacement: to.to_owned(),
        };
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            draft.insert_rule(CanonicalRule::new(
                id,
                rule_name,
                vec![condition_set],
                vec![substitution],
            ))
        })?;
        let before = SourceFrame::capture(self);
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.record_canonical_source_change(before);
        Ok(id)
    }

    /// Remove one Designspace `<rule>` by stable identity with full undo.
    pub fn remove_rule(&mut self, id: RuleId) -> Result<bool, String> {
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        if !designspace.rules().iter().any(|rule| rule.id() == id) {
            return Ok(false);
        }
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            draft.remove_rule(id).ok_or("missing rule")?;
            Ok(())
        })?;
        let before = SourceFrame::capture(self);
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.record_canonical_source_change(before);
        Ok(true)
    }

    /// Add a Designspace cross-axis (`avar` v2) coordinate mapping with full undo.
    ///
    /// Invalid mappings (empty locations, unknown axes, default shifts, or duplicate OpenType inputs) are rejected atomically.
    pub fn add_cross_axis_mapping(
        &mut self,
        description: Option<String>,
        input: CanonicalLocation,
        output: CanonicalLocation,
    ) -> Result<usize, String> {
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        let description = description.and_then(|text| {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
        let mapping = CrossAxisMapping {
            description,
            input,
            output,
        };
        let mut replacement = designspace.clone();
        let mut inserted_index = 0;
        replacement.edit_checked(|draft| {
            inserted_index = draft.insert_cross_axis_mapping(mapping)?;
            Ok(())
        })?;
        crate::font::compiler::cross_axis::CrossAxisResolver::from_designspace(&replacement)?;
        let before = SourceFrame::capture(self);
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.record_canonical_source_change(before);
        Ok(inserted_index)
    }

    /// Remove one Designspace cross-axis (`avar` v2) coordinate mapping by index with full undo.
    pub fn remove_cross_axis_mapping(&mut self, index: usize) -> Result<bool, String> {
        let designspace = self
            .begin_source_designspace_edit()
            .ok_or("not a Designspace")?;
        if index >= designspace.cross_axis_mappings().len() {
            return Ok(false);
        }
        let mut replacement = designspace.clone();
        replacement.edit_checked(|draft| {
            draft
                .remove_cross_axis_mapping(index)
                .ok_or("missing cross-axis mapping")?;
            Ok(())
        })?;
        crate::font::compiler::cross_axis::CrossAxisResolver::from_designspace(&replacement)?;
        let before = SourceFrame::capture(self);
        self.install_source_designspace_edit(&designspace, replacement)?;
        self.record_canonical_source_change(before);
        Ok(true)
    }

    /// Read this source's conventional background glyph layer without a UFO projection.
    pub fn document_background_layer(
        &self,
        glyph: &str,
        source: SourceId,
    ) -> Option<(LayerId, LayerView<'_>)> {
        let layer = self.variable.background_layer_id(source)?;
        let view = self.document_layer(glyph, &layer)?;
        Some((layer, view))
    }

    /// Copy one foreground layer's contours and exact width into the canonical background.
    ///
    /// Returns the shared history group and invalidation scope, or `None` for an identical copy.
    /// Only the consulted and edited layers are retained. Creating a background also records its
    /// container, so Undo removes that container only if no later edit has reused or changed it.
    pub fn copy_document_layer_to_background(
        &mut self,
        address: &GlyphLayerAddress,
    ) -> Result<Option<(EditHistoryGroupId, DocumentChange)>, String> {
        let Some(edit) = self.variable.copy_layer_to_background(address)? else {
            return Ok(None);
        };
        self.commit_background_group(edit)
    }

    /// Atomically exchange foreground and background contours as one layer-local history group.
    ///
    /// The foreground retains its width and non-outline metadata. The background receives the
    /// foreground width. An unchanged exchange returns `None` without affecting any history.
    pub fn swap_document_layer_with_background(
        &mut self,
        address: &GlyphLayerAddress,
    ) -> Result<Option<(EditHistoryGroupId, DocumentChange)>, String> {
        let Some(edit) = self.variable.swap_layer_with_background(address)? else {
            return Ok(None);
        };
        self.commit_background_group(edit)
    }

    /// Swap the contours and widths of two layers of one glyph in the same source.
    ///
    /// Returns the shared history group and invalidation scope, or `None` when the layers are
    /// already identical.
    pub fn swap_document_layers(
        &mut self,
        address: &GlyphLayerAddress,
        other: &LayerId,
    ) -> Result<Option<(EditHistoryGroupId, DocumentChange)>, String> {
        let Some(edit) = self.variable.swap_layers(address, other)? else {
            return Ok(None);
        };
        self.commit_background_group(edit)
    }

    /// Remove this glyph's background, retaining its layer container and unrelated glyphs.
    ///
    /// Returns the shared history group and invalidation scope, or `None` when already absent.
    pub fn clear_document_background(
        &mut self,
        glyph: &str,
        source: SourceId,
    ) -> Result<Option<(EditHistoryGroupId, DocumentChange)>, String> {
        let Some(edit) = self.variable.clear_background_layer(glyph, source)? else {
            return Ok(None);
        };
        self.commit_background_group(edit)
    }

    /// Duplicate one glyph into an auxiliary UFO layer, creating that layer if needed.
    pub fn add_glyph_layer(
        &mut self,
        glyph: &str,
        from: &LayerId,
        name: &str,
    ) -> Result<LayerId, String> {
        let index = self.source_index(from.source).ok_or("unknown source")?;
        if self.document_layer(glyph, from).is_none() {
            return Err("missing source glyph layer".into());
        }
        let target_id = LayerId {
            source: from.source,
            name: name.into(),
        };
        if self.document_layer(glyph, &target_id).is_some() {
            return Err("the glyph already has that layer".into());
        }
        let before = SourceFrame::capture(self);
        self.variable.ensure_layer_container(&target_id)?;
        if !self.variable.copy_layer(glyph, from, &target_id) {
            return Err(self.abandon_source_change(&before, "the source layer cannot be copied"));
        }
        self.sources[index].dirty = true;
        self.record_source_change(before);
        Ok(target_id)
    }

    /// Remove one glyph from a single source layer while retaining the logical glyph elsewhere.
    pub fn remove_document_source_glyph(
        &mut self,
        glyph: &str,
        source: SourceId,
    ) -> Result<bool, String> {
        let index = self.source_index(source).ok_or("unknown source")?;
        let layer = self
            .document_source(source)
            .ok_or("unknown source")?
            .default_layer();
        if self.document_layer(glyph, &layer).is_none() {
            return Ok(false);
        }
        let before = SourceFrame::capture(self);
        if !self.variable.remove_layer(glyph, &layer) {
            return Ok(false);
        }
        self.sources[index].dirty = true;
        self.record_source_change(before);
        Ok(true)
    }

    /// Remove one auxiliary glyph layer, retaining the layer and other glyphs.
    pub fn remove_glyph_layer(&mut self, glyph: &str, id: &LayerId) -> Result<(), String> {
        self.remove_auxiliary_glyph_layer(glyph, id, false)
    }

    /// Set whether `name` is exported across all document sources (`public.skipExportGlyphs`) with
    /// full undo.
    pub fn set_document_glyph_exported(
        &mut self,
        name: &str,
        exported: bool,
    ) -> Result<bool, String> {
        let before = SourceFrame::capture(self);
        if !self.variable.set_glyph_exported(name, exported)? {
            return Ok(false);
        }
        self.record_canonical_source_change(before);
        self.name_latest_document_history_group("glyph export");
        Ok(true)
    }

    /// Set or clear the explicit production name of `name` across all document sources
    /// (`public.postscriptNames`) with full undo.
    pub fn set_document_glyph_production_name(
        &mut self,
        name: &str,
        production_name: Option<&str>,
    ) -> Result<bool, String> {
        let before = SourceFrame::capture(self);
        if !self
            .variable
            .set_glyph_production_name(name, production_name)?
        {
            return Ok(false);
        }
        self.record_canonical_source_change(before);
        self.name_latest_document_history_group("production name");
        Ok(true)
    }

    /// Remove one glyph's auxiliary layer as one undoable source change.
    ///
    /// With `remove_unused_container`, the layer container goes too when no other glyph uses it.
    fn remove_auxiliary_glyph_layer(
        &mut self,
        glyph: &str,
        id: &LayerId,
        remove_unused_container: bool,
    ) -> Result<(), String> {
        let index = self.source_index(id.source).ok_or("unknown source")?;
        if self.variable.default_layer_name(id.source) == Some(id.name.as_str()) {
            return Err("remove the source to remove a default layer".into());
        }
        if self.document_layer(glyph, id).is_none() {
            return Err("missing glyph layer".into());
        }
        let before = SourceFrame::capture(self);
        if !self.variable.remove_layer(glyph, id) {
            return Err("the glyph layer cannot be removed".into());
        }
        if remove_unused_container
            && !self.variable.has_layer(id)
            && self.variable.source_contains_layer(id)
        {
            self.variable.remove_empty_layer_container(id);
        }
        self.sources[index].dirty = true;
        self.record_source_change(before);
        Ok(())
    }

    /// Rename one glyph's auxiliary layer, as one undoable source change. The glyph's layer
    /// moves to the layer named `name`, which is created when the source lacks it, and the old
    /// layer's container is removed when no other glyph uses it. The layer's own edit history
    /// does not move with it. The default layer and an existing target are rejected.
    pub fn rename_glyph_layer(
        &mut self,
        glyph: &str,
        id: &LayerId,
        name: &str,
    ) -> Result<LayerId, String> {
        let index = self.source_index(id.source).ok_or("unknown source")?;
        let name = name.trim();
        if name.is_empty() {
            return Err("a layer needs a name".into());
        }
        if self.variable.default_layer_name(id.source) == Some(id.name.as_str()) {
            return Err("a master layer takes its name from its master".into());
        }
        if self.document_layer(glyph, id).is_none() {
            return Err("missing glyph layer".into());
        }
        let target = LayerId {
            source: id.source,
            name: name.into(),
        };
        if self.document_layer(glyph, &target).is_some() {
            return Err("the glyph already has a layer with that name".into());
        }
        let before = SourceFrame::capture(self);
        self.variable.ensure_layer_container(&target)?;
        if !self.variable.copy_layer(glyph, id, &target) || !self.variable.remove_layer(glyph, id) {
            return Err(self.abandon_source_change(&before, "the glyph layer cannot be renamed"));
        }
        if !self.variable.has_layer(id) && self.variable.source_contains_layer(id) {
            self.variable.remove_empty_layer_container(id);
        }
        self.sources[index].dirty = true;
        self.record_source_change(before);
        Ok(target)
    }

    /// Delete one glyph's auxiliary layer and, when no other glyph uses that layer, its
    /// container, as one undoable source change. The default layer is rejected.
    pub fn delete_glyph_layer(&mut self, glyph: &str, id: &LayerId) -> Result<(), String> {
        self.remove_auxiliary_glyph_layer(glyph, id, true)
    }

    /// Remove an empty auxiliary layer container from canonical persistence and its projection.
    ///
    /// A default layer or a layer that still contains any glyph is rejected without mutation.
    pub fn remove_empty_auxiliary_layer(&mut self, id: &LayerId) -> Result<bool, String> {
        let index = self.source_index(id.source).ok_or("unknown source")?;
        if self.variable.default_layer_name(id.source) == Some(id.name.as_str()) {
            return Err("the default layer cannot be removed".into());
        }
        if !self.variable.source_contains_layer(id) {
            return Ok(false);
        }
        if self.variable.has_layer(id) {
            return Err("the auxiliary layer still contains glyphs".into());
        }
        let before = SourceFrame::capture(self);
        if !self.variable.remove_empty_layer_container(id) {
            return Err("canonical auxiliary layer container is inconsistent".into());
        }
        self.sources[index].dirty = true;
        self.record_source_change(before);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::model::designspace::CoordinateValue;

    fn core_designspace() -> Project {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/core/Core.designspace");
        Project::load(&path).expect("core designspace loads")
    }

    #[test]
    fn cross_axis_mapping_edits_validate_atomically_and_support_undo_redo() {
        let mut project = core_designspace();
        let weight_id = project.document_designspace().unwrap().axes()[0].id();
        let before_designspace = project.document_designspace().unwrap().clone();
        let before_revision = project.document_revision();

        // Shifting the default location must fail atomically without mutating the document.
        let shifted_default = project.add_cross_axis_mapping(
            Some("shift default".into()),
            CanonicalLocation::from_coordinates(vec![(weight_id, CoordinateValue::Design(400.0))]),
            CanonicalLocation::from_coordinates(vec![(weight_id, CoordinateValue::Design(550.0))]),
        );
        assert!(
            shifted_default.is_err(),
            "shifting default must be rejected"
        );
        assert_eq!(project.document_designspace().unwrap(), &before_designspace);
        assert_eq!(project.document_revision(), before_revision);

        // Adding a valid mapping updates canonical state and warps live preview.
        let index = project
            .add_cross_axis_mapping(
                Some("cap heavy".into()),
                CanonicalLocation::from_coordinates(vec![(
                    weight_id,
                    CoordinateValue::Design(700.0),
                )]),
                CanonicalLocation::from_coordinates(vec![(
                    weight_id,
                    CoordinateValue::Design(550.0),
                )]),
            )
            .unwrap();
        assert_eq!(index, 0);
        assert_eq!(
            project
                .document_designspace()
                .unwrap()
                .cross_axis_mappings()
                .len(),
            1
        );

        // A duplicate OpenType-quantized input is rejected atomically.
        let duplicate = project.add_cross_axis_mapping(
            Some("duplicate".into()),
            CanonicalLocation::from_coordinates(vec![(weight_id, CoordinateValue::Design(700.0))]),
            CanonicalLocation::from_coordinates(vec![(weight_id, CoordinateValue::Design(600.0))]),
        );
        assert!(duplicate.is_err(), "duplicate input must be rejected");
        assert_eq!(
            project
                .document_designspace()
                .unwrap()
                .cross_axis_mappings()
                .len(),
            1
        );

        // Live preview location and interpolated glyph reflect the avar2 warp.
        project.set_preview_location([("Weight".into(), 1.0)].into());
        let effective = project.effective_preview_location();
        assert!(
            (effective["Weight"] - 0.5).abs() < 1e-3,
            "expected effective Weight near 0.5, got {}",
            effective["Weight"]
        );
        let (_, warped_width) = project.interpolated_glyph("H").unwrap();
        let expected_layer = project
            .try_interpolated_layer_at("H", &[("Weight".into(), 0.5)].into())
            .unwrap();
        assert!(
            (warped_width - expected_layer.width).abs() < 1e-3,
            "expected warped width {}, got {}",
            expected_layer.width,
            warped_width
        );

        // Undo and redo of addition.
        assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
        assert!(
            project
                .document_designspace()
                .unwrap()
                .cross_axis_mappings()
                .is_empty()
        );
        assert!(project.undo_sources(HistoryDirection::Redo).unwrap());
        assert_eq!(
            project
                .document_designspace()
                .unwrap()
                .cross_axis_mappings()
                .len(),
            1
        );

        // Out-of-bounds removal is a no-op; valid removal supports undo and redo.
        assert!(!project.remove_cross_axis_mapping(99).unwrap());
        assert!(project.remove_cross_axis_mapping(0).unwrap());
        assert!(
            project
                .document_designspace()
                .unwrap()
                .cross_axis_mappings()
                .is_empty()
        );
        assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
        assert_eq!(
            project
                .document_designspace()
                .unwrap()
                .cross_axis_mappings()
                .len(),
            1
        );
        assert!(project.undo_sources(HistoryDirection::Redo).unwrap());
        assert!(
            project
                .document_designspace()
                .unwrap()
                .cross_axis_mappings()
                .is_empty()
        );
    }
}
