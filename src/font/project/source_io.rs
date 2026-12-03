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
        let mut project = match super::super::persistence::ImportPlan::read(path)? {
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
        }?;
        project.native_save_revision = Some(project.document_revision());
        Ok(project)
    }

    /// Load checked Designspace sources without installing cross-axis mappings in the editor.
    ///
    /// Only the static export wrapper may interpret the returned source geometry and mapping.
    pub(in crate::font) fn load_for_static_export(
        path: &Path,
    ) -> Result<
        (
            Self,
            Vec<(
                fontdrasil::coords::NormalizedLocation,
                fontdrasil::coords::NormalizedLocation,
            )>,
        ),
        SourceError,
    > {
        use fontdrasil::coords::NormalizedCoord;

        if path
            .extension()
            .is_none_or(|extension| extension != "designspace")
        {
            return Ok((Self::load(path)?, Vec::new()));
        }
        let super::super::persistence::ImportPlan::Designspace {
            mut document,
            mut sources,
        } = super::super::persistence::ImportPlan::read(path)?
        else {
            return Err(SourceError::open(
                path,
                "expected a checked Designspace import plan".to_owned(),
            ));
        };
        let cross_axis_mappings = document.axis_mappings.take();
        let fail = |reason| SourceError::open(path, reason);
        let mut project = Self::from_designspace(*document, move |filename| {
            sources
                .remove(filename)
                .map(|(path, source)| source.into_source_input(path))
                .ok_or_else(|| format!("missing validated source {filename}"))
        })
        .map_err(fail)?;
        project.compute_compat();
        project.export_source = Some(path.to_path_buf());
        let axes = project
            .document_designspace()
            .expect("loaded Designspace retains its axes")
            .axes();
        let normalize_dimensions = |dimensions: Vec<norad::designspace::Dimension>| {
            let mut output = fontdrasil::coords::NormalizedLocation::new();
            for dimension in dimensions {
                let axis = axes
                    .iter()
                    .find(|axis| axis.coordinates.name == dimension.name)
                    .ok_or_else(|| {
                        format!("cross-axis mapping uses unknown axis {}", dimension.name)
                    })?;
                let tag = axis
                    .coordinates
                    .tag
                    .parse()
                    .map_err(|_| format!("invalid axis tag {}", axis.coordinates.tag))?;
                let xvalue = dimension
                    .xvalue
                    .filter(|value| {
                        value.is_finite()
                            && dimension.uservalue.is_none()
                            && dimension.yvalue.is_none()
                    })
                    .ok_or_else(|| {
                        format!(
                            "cross-axis mapping needs one finite design coordinate for {}",
                            dimension.name
                        )
                    })?;
                if output.get(tag).is_some() {
                    return Err(format!(
                        "cross-axis mapping repeats axis {}",
                        dimension.name
                    ));
                }
                let value = axis.coordinates.design_to_normalized(f64::from(xvalue));
                output.insert(tag, NormalizedCoord::new(value));
            }
            Ok(output)
        };
        let mappings = cross_axis_mappings
            .into_iter()
            .flat_map(|group| group.mappings)
            .map(|mapping| {
                Ok((
                    normalize_dimensions(mapping.input)?,
                    normalize_dimensions(mapping.output)?,
                ))
            })
            .collect::<Result<Vec<_>, String>>()
            .map_err(fail)?;
        Ok((project, mappings))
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
            native_save_revision: self.native_save_revision,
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
            self.native_save_revision = saved.native_save_revision;
            for (live, saved) in self.sources.iter_mut().zip(&saved.sources) {
                if live.source_path == saved.source_path {
                    live.preserved_files = saved.preserved_files.clone();
                }
            }
        }
        if current {
            if retargeted {
                self.native_save_revision = saved.native_save_revision;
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
                live.preserved_files = saved.preserved_files;
                live.dirty = saved.dirty;
            }
            self.ds_dirty = saved.ds_dirty;
        }
        current
    }

    /// Save edited sources and Designspace metadata, then publish any pending foreign write-back.
    pub fn save(&mut self) -> Result<(), SourceError> {
        self.save_inner(false).map_err(SourceError::Save)
    }

    /// Rewrite the edited sources after the caller approved replacing on-disk changes.
    pub fn save_overwriting_disk_changes(&mut self) -> Result<(), SourceError> {
        self.save_inner(true).map_err(SourceError::Save)
    }

    fn save_inner(&mut self, overwrite: bool) -> Result<(), String> {
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = overwrite;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if !overwrite && self.try_save_glifs()? {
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
            let mut saved = plan.execute()?;
            for source in &mut self.sources {
                if let Some(preserved) = saved.remove(&source.source_path) {
                    source.preserved_files = preserved;
                }
            }
            self.mark_saved();
            self.native_save_revision = Some(self.document_revision());
        }
        self.foreign_document.save(
            self.foreign_source.as_ref(),
            self.export_source.as_deref(),
            changed,
        )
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
