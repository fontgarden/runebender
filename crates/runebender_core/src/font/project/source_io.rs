// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Project file dispatch, saved state and detached persistence snapshots.

use super::super::persistence::{Revisions, disk_revision};
use super::*;

/// The on-disk versions a user can authorize for one overwrite.
#[derive(Debug)]
pub struct ReviewedDiskChanges(Revisions);

/// Read-only canonical data captured for a background layout build.
#[derive(Debug)]
pub struct LayoutSnapshot(Project);

impl LayoutSnapshot {
    /// Borrow the canonical state used by the layout input builders.
    pub fn project(&self) -> &Project {
        &self.0
    }
}

impl Project {
    /// Opens a designspace, UFO, Glyphs source, Babelfont package, or binary font. Sets `export_source` to `path` when the loader left it unset.
    pub fn load(path: &Path) -> Result<Self, SourceError> {
        let mut project = Self::load_inner(path)?;
        if project.export_source.is_none() {
            project.export_source = Some(path.to_path_buf());
        }
        debug_assert!(
            !project.variable.source_ids.is_empty(),
            "a loaded project must retain at least one canonical source"
        );
        project.compute_compat();
        Ok(project)
    }

    /// Loads a project by file type without filling in `export_source` or computing compatibility. Prefer [`Project::load`].
    fn load_inner(path: &Path) -> Result<Self, SourceError> {
        if let Some(project) =
            ForeignDocument::open_project(path).map_err(|reason| SourceError::open(path, reason))?
        {
            return Ok(project);
        }
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("babelfont"))
        {
            return crate::formats::babelfont_import::import_project(path)
                .map_err(|reason| SourceError::open(path, reason));
        }
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"))
        {
            let font =
                import_binary_font(path).map_err(|reason| SourceError::open(path, reason))?;
            let ufo_path =
                super::super::persistence::unused_import_destination(&path.with_extension("ufo"))
                    .map_err(|reason| SourceError::open(path, reason))?;
            let mut project = Self::from_imported_ufo_boundary(ufo_path.clone(), &font)
                .map_err(|reason| SourceError::open(path, reason))?;
            project.export_source = Some(ufo_path);
            return Ok(project);
        }
        let mut project = match super::super::persistence::ImportPlan::read(path)? {
            super::super::persistence::ImportPlan::Designspace {
                document,
                revision,
                mut sources,
            } => Self::from_checked_designspace(*document, move |filename| {
                sources
                    .remove(filename)
                    .map(|(path, source)| source.into_source_input(path))
                    .ok_or_else(|| format!("missing validated source {filename}"))
            })
            .map(|mut project| {
                project.designspace_revision = Some(revision);
                project
            })
            .map_err(|source| SourceError::Designspace {
                path: path.to_owned(),
                source,
            }),
            super::super::persistence::ImportPlan::Ufo { path, source } => {
                Self::from_source((*source).into_source_input(path.clone()))
                    .map_err(|error| SourceError::open(&path, error.to_string()))
            }
        }?;
        project.native_save_revision = Some(project.document_revision());
        Ok(project)
    }

    /// Load checked Designspace sources without installing cross-axis mappings in the editor.
    ///
    /// Only the static export wrapper may interpret the returned source geometry and mapping.
    pub(in crate::font) fn load_for_static_export(
        path: &Path,
    ) -> Result<(Self, crate::font::model::designspace::CrossAxisMappings), SourceError> {
        if path
            .extension()
            .is_none_or(|extension| extension != "designspace")
        {
            return Ok((Self::load(path)?, Vec::new()));
        }
        let super::super::persistence::ImportPlan::Designspace {
            mut document,
            revision,
            mut sources,
        } = super::super::persistence::ImportPlan::read(path)?
        else {
            return Err(SourceError::open(
                path,
                "expected a checked Designspace import plan".to_owned(),
            ));
        };
        let cross_axis_mappings = document.document.axis_mappings.take();
        let mut project = Self::from_checked_designspace(*document, move |filename| {
            sources
                .remove(filename)
                .map(|(path, source)| source.into_source_input(path))
                .ok_or_else(|| format!("missing validated source {filename}"))
        })
        .map_err(|source| SourceError::Designspace {
            path: path.to_owned(),
            source,
        })?;
        project.compute_compat();
        project.designspace_revision = Some(revision);
        project.export_source = Some(path.to_path_buf());
        let axes = project
            .document_designspace()
            .expect("loaded Designspace retains its axes")
            .axes();
        let mappings = crate::font::model::designspace::normalize_cross_axis_mappings(
            axes,
            cross_axis_mappings,
        )
        .map_err(|reason| SourceError::open(path, reason))?;
        Ok((project, mappings))
    }

    /// Copy the current document for background reads or saving, without edit histories.
    pub fn snapshot_for_worker(&self) -> Self {
        Self {
            sources: self.sources.clone(),
            removed_sources: HashMap::new(),
            variable: self.variable.clone(),
            edit_transaction_history: edit_transactions::EditTransactionHistory::default(),
            active: self.active,
            master_names: self.master_names.clone(),
            axes: self.axes.clone(),
            master_locations: self.master_locations.clone(),
            model: self.model.clone(),
            location: self.location.clone(),
            compat: self.compat.clone(),
            export_source: self.export_source.clone(),
            instances: self.instances.clone(),
            ds_dirty: self.ds_dirty,
            native_save_revision: self.native_save_revision,
            designspace_revision: self.designspace_revision,
            brace: self.brace.clone(),
            experiments: crate::font::experiments::Experiments::default(),
            foreign_source: self.foreign_source.clone(),
            foreign_document: self.foreign_document.clone(),
            bundled_feature_includes: self.bundled_feature_includes.clone(),
            import_warnings: self.import_warnings.clone(),
        }
    }

    /// Copy the canonical document for layout without retaining opaque save payloads.
    pub fn snapshot_for_layout(&self) -> LayoutSnapshot {
        let mut snapshot = self.snapshot_for_worker();
        for source in &mut snapshot.sources {
            source.preserved_files = Arc::default();
        }
        snapshot.compat = super::super::variable::shared::Shared::default();
        LayoutSnapshot(snapshot)
    }

    /// Apply persistence bookkeeping from the finished worker without replacing live geometry.
    ///
    /// Returns whether the live revision still matches the snapshot that went to disk.
    /// Ordinary saves can update foreign-file conflict tracking even when edits have advanced.
    pub fn accept_worker_save(&mut self, revision: u64, saved: Self, retargeted: bool) -> bool {
        let current = self.document_revision() == revision;
        if !retargeted
            && self.export_source == saved.export_source
            && self.foreign_source == saved.foreign_source
        {
            self.foreign_document = saved.foreign_document.clone();
            self.native_save_revision = saved.native_save_revision;
            self.designspace_revision = saved.designspace_revision;
            for live in self
                .sources
                .iter_mut()
                .chain(self.removed_sources.values_mut())
            {
                if let Some(source) = saved
                    .sources
                    .iter()
                    .find(|source| source.source_path == live.source_path)
                {
                    live.preserved_files = source.preserved_files.clone();
                }
            }
        }
        if current {
            if retargeted {
                self.removed_sources.clear();
                self.native_save_revision = saved.native_save_revision;
                self.designspace_revision = saved.designspace_revision;
                if let Some(designspace) = saved.document_designspace() {
                    self.variable.install_designspace(designspace.clone());
                }
                self.variable.revision = saved.variable.revision;
                self.export_source = saved.export_source;
                self.foreign_source = saved.foreign_source;
                self.foreign_document = saved.foreign_document;
                self.bundled_feature_includes = saved.bundled_feature_includes;
            }
            for (live, saved) in self.sources.iter_mut().zip(saved.sources) {
                live.source_path = saved.source_path;
                live.preserved_files = saved.preserved_files;
                live.dirty = saved.dirty;
            }
            self.ds_dirty = saved.ds_dirty;
        }
        current
    }

    /// Save edited sources and Designspace metadata, then publish any pending foreign write-back.
    ///
    /// Refuse to replace a file that changed since opening or the last successful save.
    pub fn save(&mut self) -> Result<(), SourceError> {
        self.save_inner(None).map_err(SourceError::Save)
    }

    fn foreign_revision_path(foreign: &ForeignSource) -> PathBuf {
        let path = &foreign.path;
        let style_dir = if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("style.json"))
        {
            path.parent()
        } else {
            Some(path.as_path())
        };
        if let Some(styles_parent) = style_dir.and_then(Path::parent)
            && styles_parent
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("styles"))
            && let Some(package_root) = styles_parent.parent()
            && package_root
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lilufo"))
        {
            return package_root.to_path_buf();
        }
        path.clone()
    }

    /// Capture the native files on disk before asking the user to approve an overwrite.
    pub fn review_disk_changes(&self) -> Result<ReviewedDiskChanges, SourceError> {
        let mut revisions = Revisions::new();
        if let Some(foreign) = &self.foreign_source {
            let revision_path = Self::foreign_revision_path(foreign);
            revisions.insert(
                revision_path.clone(),
                disk_revision(&revision_path).map_err(SourceError::Save)?,
            );
            return Ok(ReviewedDiskChanges(revisions));
        }
        for source in &self.sources {
            let path = &source.source_path;
            revisions.insert(
                path.clone(),
                disk_revision(path).map_err(SourceError::Save)?,
            );
        }
        if let Some(path) = &self.export_source
            && self.document_designspace().is_some()
        {
            revisions.insert(
                path.clone(),
                disk_revision(path).map_err(SourceError::Save)?,
            );
        }
        Ok(ReviewedDiskChanges(revisions))
    }

    /// Overwrite only the versions captured by [`Self::review_disk_changes`] before approval.
    pub fn save_overwriting_disk_changes(
        &mut self,
        reviewed: ReviewedDiskChanges,
    ) -> Result<(), SourceError> {
        self.save_inner(Some(reviewed.0)).map_err(SourceError::Save)
    }

    fn save_inner(&mut self, reviewed: Option<Revisions>) -> Result<(), String> {
        if let Some(foreign) = self.foreign_source.clone() {
            let changed = self.ds_dirty || self.sources.iter().any(|source| source.dirty);
            let is_overwrite = reviewed.is_some();
            let mut document = if let Some(reviewed) = reviewed {
                let revision_path = Self::foreign_revision_path(&foreign);
                let expected = reviewed.get(&revision_path).ok_or_else(|| {
                    format!(
                        "{} was not included in the reviewed disk changes.",
                        revision_path.display()
                    )
                })?;
                let current = disk_revision(&revision_path)?;
                if &current != expected {
                    return Err(format!(
                        "{} changed again outside Runebender after review. Review the newer changes before overwriting.",
                        revision_path.display()
                    ));
                }
                let (_, refreshed) = ForeignDocument::bind_direct(&foreign.path)?;
                refreshed
            } else {
                self.foreign_document.clone()
            };
            let force_write = changed || self.foreign_document.needs_write_back() || is_overwrite;
            document.save_project(Some(&foreign), self, force_write)?;
            self.foreign_document = document;
            self.mark_saved();
            return Ok(());
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if reviewed.is_none() && self.try_save_glifs()? {
            return Ok(());
        }
        let mut exports = Vec::with_capacity(self.sources.len());
        for index in 0..self.sources.len() {
            // A source without edits since it was read or saved is already on disk.
            let source = &self.sources[index];
            if !source.dirty && source.source_path.exists() {
                continue;
            }
            let font = super::super::persistence::ufo_codec::encode_source(
                &self.variable,
                self.source_id(index).expect("source identity"),
            )
            .ok_or("missing source data")?;
            let source = &self.sources[index];
            exports.push(super::super::persistence::SourceExport {
                destination: source.source_path.clone(),
                font,
                preserved: source.preserved_files.clone(),
            });
        }
        let designspace = if self.ds_dirty {
            Some((
                self.export_source
                    .clone()
                    .ok_or("designspace has no save destination")?,
                self.document_designspace()
                    .ok_or("designspace document is unavailable")?
                    .to_checked_designspace()?,
            ))
        } else {
            None
        };
        if self.sources.is_empty() {
            return Err("a filesystem export needs at least one UFO source".into());
        }
        let changed = !exports.is_empty() || designspace.is_some();
        if changed {
            let plan = super::super::persistence::ExportPlan::new(exports, designspace)?
                .guard_replacements(self.designspace_revision, reviewed)?;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let plan = match self.export_source.as_deref() {
                Some(path)
                    if path
                        .extension()
                        .is_some_and(|extension| extension == "designspace") =>
                {
                    plan.with_recovery(path)
                }
                _ => plan,
            };
            let mut saved = plan.execute()?;
            if let Some(revision) = saved.designspace {
                self.designspace_revision = Some(revision);
            }
            for source in &mut self.sources {
                if let Some(preserved) = saved.sources.remove(&source.source_path) {
                    source.preserved_files = preserved;
                }
            }
            self.mark_saved();
            self.native_save_revision = Some(self.document_revision());
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn try_save_glifs(&mut self) -> Result<bool, String> {
        use std::collections::BTreeSet;

        use super::super::persistence::{GlifExport, publish_glifs, ufo_codec};

        let Some(saved_revision) = self.native_save_revision else {
            return Ok(false);
        };
        if self.ds_dirty || self.foreign_source.is_some() {
            return Ok(false);
        }
        let Some(document) = self.export_source.as_deref() else {
            return Ok(false);
        };
        let Some(changes) = self.layer_changes_since(saved_revision) else {
            return Ok(false);
        };
        let addresses: BTreeSet<_> = changes
            .into_iter()
            .map(|change| GlyphLayerAddress {
                glyph: change.glyph,
                layer: change.layer,
            })
            .collect();
        if addresses.is_empty() || addresses.len() > 64 {
            return Ok(false);
        }
        let mut sources = Vec::new();
        let mut edits: Vec<GlifExport> = Vec::new();
        for address in addresses {
            let layer = &address.layer;
            let Some(index) = self.source_index(layer.source) else {
                return Ok(false);
            };
            let source = &self.sources[index];
            let Some(directory) = self
                .variable
                .source_formats
                .get(&layer.source)
                .and_then(|format| format.layer_directory(&layer.name))
            else {
                return Ok(false);
            };
            let Some(glyph) = ufo_codec::encode_layer(&self.variable, &address.glyph, layer) else {
                return Ok(false);
            };
            let Some(edit) = source.preserved_files.glif_export(
                &source.source_path,
                &layer.name,
                directory,
                glyph,
            )?
            else {
                return Ok(false);
            };
            edits.push(edit);
            sources.push(index);
        }
        // An unrepresented dirty source may require metadata or structural serialization.
        if self.sources.iter().enumerate().any(|(index, source)| {
            !source.source_path.exists() || source.dirty && !sources.contains(&index)
        }) {
            return Ok(false);
        }
        if !publish_glifs(document, &edits)? {
            return Ok(false);
        }
        for (index, edit) in sources.into_iter().zip(edits) {
            Arc::make_mut(&mut self.sources[index].preserved_files).record_saved_glif(edit);
        }
        self.mark_saved();
        self.native_save_revision = Some(self.document_revision());
        Ok(true)
    }

    /// Mark the sources from a recovery checkpoint as awaiting an explicit save.
    pub fn mark_sources_unsaved(&mut self) {
        self.native_save_revision = None;
        for source in &mut self.sources {
            source.dirty = true;
        }
    }

    /// Record that a host persisted every source and the designspace itself.
    ///
    /// Hosts without a filesystem write the files from
    /// [`crate::font::persistence::memory::memory_save_files`], then call this.
    pub fn mark_saved(&mut self) {
        self.native_save_revision = None;
        for source in &mut self.sources {
            source.dirty = false;
        }
        self.ds_dirty = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_overwriting_disk_changes_succeeds_on_externally_edited_lilufo() {
        let scratch = crate::helper_process::TemporaryDirectory::new("rb-lilufo-overwrite")
            .expect("temp dir");
        let path = scratch.path().join("Conflict.lilufo.json");
        let mut initial = Project::from_source(SourceInput::from_font(
            {
                let mut font = norad::Font::new();
                font.font_info.family_name = Some("Conflict".into());
                font.font_info.style_name = Some("Regular".into());
                font.font_info.units_per_em = Some(1000_u32.into());
                let mut glyph = norad::Glyph::new("A");
                glyph.width = 600.0;
                glyph.codepoints.insert('A');
                font.default_layer_mut().insert_glyph(glyph);
                font
            },
            "Conflict.ufo".into(),
        ))
        .expect("project");
        initial.save_as(&path).expect("save as lilufo.json");

        let mut project = Project::load(&path).expect("open lilufo.json");
        let layer = project.document_sources().next().unwrap().default_layer();
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(720.0)?;
                Ok(())
            })
            .expect("edit A width in Runebender");

        // Simulate an external edit to the same .lilufo.json on disk.
        let mut disk_doc = lilufo::load_path(&path).expect("load disk lilufo");
        disk_doc.glyphs.get_mut("A").expect("glyph A").origin.width = 510.0;
        lilufo::save_single_file(&disk_doc, &path).expect("write external edit");

        // Regular save must refuse to clobber external changes.
        let err = project
            .save()
            .expect_err("save must detect external change");
        assert!(
            err.to_string().contains("changed outside Runebender"),
            "unexpected error: {err}"
        );

        // Reviewing and explicitly overwriting must succeed and persist Runebender's width.
        let reviewed = project.review_disk_changes().expect("review disk changes");
        project
            .save_overwriting_disk_changes(reviewed)
            .expect("overwrite external lilufo changes");
        assert!(!project.is_modified());

        let reloaded = Project::load(&path).expect("reload overwritten lilufo");
        let reloaded_layer = reloaded.document_sources().next().unwrap().default_layer();
        assert_eq!(
            reloaded
                .document_layer("A", &reloaded_layer)
                .unwrap()
                .width(),
            720.0
        );

        // Subsequent normal saves must keep working with the refreshed disk stamp.
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(740.0)?;
                Ok(())
            })
            .expect("second edit");
        project.save().expect("follow-up save succeeds");
        let reloaded_again = Project::load(&path).expect("reload after follow-up save");
        let layer2 = reloaded_again
            .document_sources()
            .next()
            .unwrap()
            .default_layer();
        assert_eq!(
            reloaded_again.document_layer("A", &layer2).unwrap().width(),
            740.0
        );
    }
}
