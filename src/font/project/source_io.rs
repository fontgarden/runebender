// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Project file dispatch, saved state and detached persistence snapshots.

use super::*;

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
        if let Some((source, foreign, mut conversion)) =
            ForeignDocument::open(path).map_err(|reason| SourceError::open(path, reason))?
        {
            let warnings = std::mem::take(&mut conversion.warnings);
            let open = super::super::persistence::publish_converted_import(path, conversion)
                .map_err(|reason| SourceError::open(path, reason))?;
            let mut project = Self::load_inner(&open)?;
            project.export_source = Some(open);
            project.foreign_source = Some(source);
            project.foreign_document = foreign;
            project.import_warnings = warnings;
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
        match super::super::persistence::ImportPlan::read(path)? {
            super::super::persistence::ImportPlan::Designspace {
                document,
                mut sources,
            } => Self::from_designspace(*document, move |filename| {
                sources
                    .remove(filename)
                    .map(|(path, source)| source.into_source_input(path))
                    .ok_or_else(|| format!("missing validated source {filename}"))
            })
            .map_err(|reason| SourceError::open(path, reason)),
            super::super::persistence::ImportPlan::Ufo { path, source } => {
                Self::from_source((*source).into_source_input(path.clone()))
                    .map_err(|error| SourceError::open(&path, error.to_string()))
            }
        }
    }

    /// Copy the current document for background reads or saving, without edit histories.
    pub fn snapshot_for_worker(&self) -> Self {
        Self {
            sources: self.sources.clone(),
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
            brace: self.brace.clone(),
            experiments: crate::font::experiments::Experiments::default(),
            foreign_source: self.foreign_source.clone(),
            foreign_document: self.foreign_document.clone(),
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
        }
        if current {
            if retargeted {
                if let Some(designspace) = saved.document_designspace() {
                    self.variable.install_designspace(designspace.clone());
                }
                self.variable.revision = saved.variable.revision;
                self.export_source = saved.export_source;
                self.foreign_source = saved.foreign_source;
                self.foreign_document = saved.foreign_document;
            }
            for (live, saved) in self.sources.iter_mut().zip(saved.sources) {
                live.source_path = saved.source_path;
                live.dirty = saved.dirty;
            }
            self.ds_dirty = saved.ds_dirty;
        }
        current
    }

    /// Save edited sources and Designspace metadata, then publish any pending foreign write-back.
    pub fn save(&mut self) -> Result<(), SourceError> {
        self.save_inner().map_err(SourceError::Save)
    }

    fn save_inner(&mut self) -> Result<(), String> {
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
                    .to_norad()?,
            ))
        } else {
            None
        };
        if self.sources.is_empty() {
            return Err("a filesystem export needs at least one UFO source".into());
        }
        let changed = !exports.is_empty() || designspace.is_some();
        if changed {
            let plan = super::super::persistence::ExportPlan::new(exports, designspace)?;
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
            plan.execute()?;
            self.mark_saved();
        }
        self.foreign_document.save(
            self.foreign_source.as_ref(),
            self.export_source.as_deref(),
            changed,
        )
    }

    /// Mark the sources from a recovery checkpoint as awaiting an explicit save.
    pub fn mark_sources_unsaved(&mut self) {
        for source in &mut self.sources {
            source.dirty = true;
        }
    }

    /// Record that a host persisted every source and the designspace itself.
    ///
    /// Hosts without a filesystem write the files from
    /// [`crate::font::persistence::memory::memory_save_files`], then call this.
    pub fn mark_saved(&mut self) {
        for source in &mut self.sources {
            source.dirty = false;
        }
        self.ds_dirty = false;
    }
}
