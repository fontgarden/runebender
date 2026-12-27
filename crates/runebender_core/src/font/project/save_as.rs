// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Atomic document retargeting for Save As, including external feature includes.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::font::model::designspace::CanonicalDesignspace;

use super::*;

struct SaveAsPlan {
    export: super::super::persistence::ExportPlan,
    source_targets: Vec<PathBuf>,
    designspace: Option<(
        PathBuf,
        crate::font::persistence::designspace::CheckedDesignspace,
        CanonicalDesignspace,
    )>,
}

impl Project {
    /// Read a copy of the Designspace `lib` dictionary, when this project has a Designspace.
    pub fn document_designspace_lib(&self) -> Option<plist::Dictionary> {
        self.document_designspace()?
            .to_norad()
            .ok()
            .map(|doc| doc.lib)
    }

    /// Read a copy of one source UFO's `lib.plist` dictionary by stable identity.
    pub fn document_source_lib(&self, source: SourceId) -> Option<plist::Dictionary> {
        self.variable
            .source_formats
            .get(&source)
            .map(|format| format.to_ufo_template().lib)
    }

    /// Resolve every file read by this document's relative OpenType feature includes.
    ///
    /// Paths are normalized against each source UFO and include nested dependencies. Hosts use
    /// this read-only codec boundary to watch external files alongside UFO and Designspace roots.
    pub fn feature_dependency_paths(&self) -> Result<Vec<PathBuf>, String> {
        let mut dependencies = Vec::new();
        for source in self.document_sources() {
            let text = self
                .document_feature_text(source.id())
                .ok_or("missing canonical feature text")?;
            if !text.contains("include") {
                continue;
            }
            dependencies.extend(
                self.capture_features(source.path(), text)?
                    .files
                    .into_keys(),
            );
        }
        dependencies.sort();
        dependencies.dedup();
        Ok(dependencies)
    }

    /// Publish a complete copy into `destination`, then make the new paths current.
    ///
    /// When `destination` names a `.lilufo` directory, `.lilufo.json` single file, or
    /// `.lilufo.jsonl` stream, the project is exported as a validated `lilufo` document (including
    /// `com.runebender.hoiTrajectories`) and retargeted with a managed working copy.
    /// Otherwise `destination` must be an existing directory, and every UFO, optional Designspace,
    /// and external relative feature include is staged before publication.
    /// Existing or aliased destinations are refused, and a failure leaves both the live Project
    /// paths and original source tree unchanged.
    /// A successful UFO/Designspace copy becomes an independent document; later saves no longer
    /// write back to a foreign input.
    pub fn save_as(&mut self, destination: &Path) -> Result<(), SourceError> {
        self.save_as_inner(destination).map_err(SourceError::SaveAs)
    }

    fn save_as_inner(&mut self, destination: &Path) -> Result<(), String> {
        if let Some((foreign_source, foreign_document)) =
            ForeignDocument::save_as_direct(self, destination)?
        {
            self.removed_sources.clear();
            self.attach_direct_foreign(
                destination.to_path_buf(),
                foreign_source,
                foreign_document,
                Vec::new(),
            );
            self.variable.revision = self.variable.revision.wrapping_add(1);
            return Ok(());
        }
        self.save_as_ufo_directory(destination)
    }

    fn save_as_ufo_directory(&mut self, directory: &Path) -> Result<(), String> {
        let plan = SaveAsPlan::new(self, directory, None)?;
        let SaveAsPlan {
            export,
            source_targets,
            designspace,
        } = plan;
        let mut saved = export.execute()?;
        self.removed_sources.clear();
        self.designspace_revision = saved.designspace;

        for (source, target) in self.sources.iter_mut().zip(source_targets) {
            source.preserved_files = saved
                .sources
                .remove(&target)
                .expect("each Save As source was staged");
            source.source_path = target;
            source.dirty = false;
        }
        if let Some((target, _document, canonical)) = designspace {
            self.variable.install_designspace(canonical);
            self.export_source = Some(target);
            self.ds_dirty = false;
        } else {
            self.export_source = self
                .sources
                .first()
                .map(|source| source.source_path.clone());
        }
        self.foreign_source = None;
        self.foreign_document = ForeignDocument::default();
        self.variable.revision = self.variable.revision.wrapping_add(1);
        self.native_save_revision = Some(self.document_revision());
        Ok(())
    }

    /// Export the current canonical sources to a detached worker directory without saving.
    ///
    /// The capture includes the Designspace, relative feature dependencies, and preserved UFO
    /// payloads. The named proposal layer is removed only from the exported copies, so a worker
    /// must produce a fresh result for this task. Destinations must be new and the caller owns
    /// their lifetime. Source paths, dirty flags, revision, and undo history remain untouched.
    pub fn export_worker_capture(
        &self,
        directory: &Path,
        task: &str,
    ) -> Result<BTreeMap<SourceId, PathBuf>, String> {
        if !crate::font::proposal::is_task_name(task) {
            return Err(crate::font::proposal::TASK_NAME_RULE.into());
        }
        let plan = SaveAsPlan::new(self, directory, Some(task))?;
        let targets = self
            .variable
            .source_ids
            .iter()
            .copied()
            .zip(plan.source_targets.iter().cloned())
            .collect();
        plan.export.execute()?;
        Ok(targets)
    }
}

impl SaveAsPlan {
    fn new(project: &Project, directory: &Path, strip_task: Option<&str>) -> Result<Self, String> {
        if !directory.is_dir() {
            return Err(format!(
                "Save As destination is not a directory: {}",
                directory.display()
            ));
        }
        let directory_key = super::super::persistence::destination_key(directory)?;
        let source_targets = project
            .sources
            .iter()
            .map(|source| {
                source
                    .source_path
                    .file_name()
                    .map(|name| directory.join(name))
                    .ok_or_else(|| format!("invalid source path {}", source.source_path.display()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let designspace = plan_designspace(project, directory, &source_targets)?;
        let files = plan_feature_includes(project, &source_targets, &directory_key)?;
        let sources = project
            .sources
            .iter()
            .zip(&source_targets)
            .enumerate()
            .map(|(index, (source, destination))| {
                let id = project.source_id(index).expect("source identity");
                let mut font = project
                    .encode_ufo_source(id)
                    .ok_or("missing canonical source data")?;
                if let Some(task) = strip_task {
                    font.layers
                        .remove(&super::super::proposal::layer_name(task));
                }
                Ok(super::super::persistence::SourceExport {
                    destination: destination.clone(),
                    font,
                    preserved: source.preserved_files.clone(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let designspace_export = designspace
            .as_ref()
            .map(|(target, document, _)| (target.clone(), document.clone()));
        let export = super::super::persistence::ExportPlan::new(sources, designspace_export)?
            .with_files(files)?
            .require_new_destinations()?;
        Ok(Self {
            export,
            source_targets,
            designspace,
        })
    }
}

fn plan_designspace(
    project: &Project,
    directory: &Path,
    source_targets: &[PathBuf],
) -> Result<
    Option<(
        PathBuf,
        crate::font::persistence::designspace::CheckedDesignspace,
        CanonicalDesignspace,
    )>,
    String,
> {
    let Some(mut canonical) = project.document_designspace().cloned() else {
        return Ok(None);
    };
    let source_ids = project.variable.source_ids.clone();
    canonical.edit_checked(|draft| {
        for (source, target) in source_ids.iter().copied().zip(source_targets) {
            let filename = target
                .file_name()
                .ok_or_else(|| format!("invalid source destination {}", target.display()))?
                .to_string_lossy()
                .into_owned();
            draft
                .source_mut(source)
                .ok_or_else(|| format!("missing Designspace source {}", source.0))?
                .filename = filename;
        }
        Ok(())
    })?;
    let document = canonical.to_checked_designspace()?;
    let current = project
        .export_source
        .as_deref()
        .ok_or("Designspace has no source path")?;
    let name = if current
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("designspace"))
    {
        current
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .unwrap_or_else(|| std::ffi::OsString::from("Untitled.designspace"))
    } else {
        let stem = current
            .file_stem()
            .filter(|stem| !stem.is_empty())
            .and_then(|stem| stem.to_str())
            .map(|stem| stem.strip_suffix(".lilufo").unwrap_or(stem))
            .filter(|stem| !stem.is_empty())
            .unwrap_or("Untitled");
        std::ffi::OsString::from(format!("{stem}.designspace"))
    };
    Ok(Some((directory.join(name), document, canonical)))
}

fn plan_feature_includes(
    project: &Project,
    source_targets: &[PathBuf],
    directory_key: &Path,
) -> Result<Vec<super::super::persistence::FileExport>, String> {
    let mut planned: BTreeMap<PathBuf, (PathBuf, Vec<u8>)> = BTreeMap::new();
    for (index, target_source) in source_targets.iter().enumerate() {
        let source = project.source_id(index).expect("source identity");
        let text = project
            .document_feature_text(source)
            .ok_or("missing canonical feature text")?;
        if !text.contains("include") {
            continue;
        }
        let source_root =
            super::super::persistence::destination_key(&project.sources[index].source_path)?;
        for (dependency, contents) in project
            .capture_features(&project.sources[index].source_path, text)?
            .files
        {
            if dependency.starts_with(&source_root) {
                continue;
            }
            let relative = relative_path(&source_root, &dependency)?;
            let destination =
                super::super::persistence::destination_key(&target_source.join(relative))?;
            if !destination.starts_with(directory_key) || destination == directory_key {
                return Err(format!(
                    "feature include would escape the Save As directory: {}",
                    dependency.display()
                ));
            }
            let bytes = contents.as_bytes().to_vec();
            if let Some((previous, previous_bytes)) = planned.get(&destination) {
                if previous != &dependency || previous_bytes != &bytes {
                    return Err(format!(
                        "feature includes collide at {}",
                        destination.display()
                    ));
                }
            } else {
                planned.insert(destination, (dependency, bytes));
            }
        }
    }
    Ok(planned
        .into_iter()
        .map(
            |(destination, (_, bytes))| super::super::persistence::FileExport {
                destination,
                bytes,
            },
        )
        .collect())
}

fn relative_path(base: &Path, target: &Path) -> Result<PathBuf, String> {
    let base_display = base.display().to_string();
    let target_display = target.display().to_string();
    let base = base.components().collect::<Vec<_>>();
    let target = target.components().collect::<Vec<_>>();
    let common = base
        .iter()
        .zip(&target)
        .take_while(|(left, right)| left == right)
        .count();
    if common == 0 {
        return Err(format!(
            "cannot relocate feature include {target_display} relative to {base_display}"
        ));
    }
    let mut relative = PathBuf::new();
    for component in &base[common..] {
        if matches!(component, Component::Normal(_)) {
            relative.push("..");
        }
    }
    for component in &target[common..] {
        relative.push(component.as_os_str());
    }
    Ok(relative)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use lilufo::model::axes::{Bookmark, BookmarkCoverage};
    use lilufo::model::glyph::GlyphStatus;

    use super::*;
    use crate::font::model::hoi_trajectories::HoiEasing;
    use crate::formats::lilufo::{BOOKMARKS_LIB_KEY, GLYPH_STATUS_LIB_KEY};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "runebender-save-as-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path.canonicalize().expect("scratch directory exists"))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tree_bytes(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(root: &Path, at: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(at).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, files);
                } else {
                    files.insert(
                        path.strip_prefix(root).unwrap().to_path_buf(),
                        std::fs::read(path).unwrap(),
                    );
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(root, root, &mut files);
        files
    }

    fn write_foreign_font(root: &Path, extension: &str) -> PathBuf {
        let path = root.join(format!("Source.{extension}"));
        if extension == "fontra" {
            std::fs::create_dir_all(path.join("glyphs")).unwrap();
            std::fs::write(
                path.join("font-data.json"),
                r#"{
  "unitsPerEm": 1000,
  "fontInfo": {"familyName": "Save As Fixture"},
  "sources": {"regular": {"name": "Regular", "location": {}}}
}"#,
            )
            .unwrap();
            std::fs::write(
                path.join("glyph-info.csv"),
                "glyph name;code points\nA;U+0041\n",
            )
            .unwrap();
            std::fs::write(
                path.join("glyphs/A^1.json"),
                r#"{
  "name": "A",
  "sources": [
    {"name": "Regular", "layerName": "regular", "location": {}, "locationBase": "regular"}
  ],
  "layers": {"regular": {"glyph": {"xAdvance": 500}}}
}"#,
            )
            .unwrap();
        } else {
            let text = r#"{
.formatVersion = 3;
familyName = "Save As Fixture";
unitsPerEm = 1000;
axes = ({ name = Weight; tag = wght; });
fontMaster = (
  { id = regular; name = Regular; axesValues = (400); },
  { id = bold; name = Bold; axesValues = (700); }
);
glyphs = ({
  glyphname = A;
  unicode = 65;
  layers = (
    { layerId = regular; width = 500; },
    { layerId = bold; width = 700; }
  );
});
}"#;
            if extension == "glyphspackage" {
                glyphslib::Font::load_str(text)
                    .unwrap()
                    .save(&path)
                    .unwrap();
            } else {
                std::fs::write(&path, text).unwrap();
            }
        }
        path
    }

    fn edit_width(project: &mut Project, width: f64) {
        let layer = project.document_sources().next().unwrap().default_layer();
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(width)?;
                Ok(())
            })
            .unwrap();
        assert!(project.is_modified());
    }

    fn saved_width(path: &Path) -> f64 {
        norad::Font::load(path)
            .unwrap()
            .default_layer()
            .get_glyph("A")
            .unwrap()
            .width
    }

    #[test]
    #[cfg(unix)]
    fn foreign_write_back_preserves_a_symlink_to_the_original_file_or_package() {
        for extension in ["glyphs", "glyphspackage", "fontra"] {
            let scratch = Scratch::new(extension);
            let original = write_foreign_font(&scratch.0, extension);
            let target = scratch.0.join("source target");
            std::fs::rename(&original, &target).unwrap();
            std::os::unix::fs::symlink(&target, &original).unwrap();
            let mut project = Project::load(&original).unwrap();
            edit_width(&mut project, 610.0);
            project.save().unwrap();
            assert_eq!(std::fs::read_link(&original).unwrap(), target);
            let reopened = Project::load(&original).unwrap();
            let layer = reopened.document_sources().next().unwrap().default_layer();
            assert_eq!(reopened.document_layer("A", &layer).unwrap().width(), 610.0);
        }
    }

    #[test]
    fn replacing_the_public_foreign_source_cannot_overwrite_an_unobserved_original() {
        let scratch = Scratch::new("foreign-binding");
        let original = write_foreign_font(&scratch.0, "glyphs");
        let other = scratch.0.join("Another.glyphs");
        let original_bytes = std::fs::read(&original).unwrap();
        std::fs::write(&other, &original_bytes).unwrap();
        let mut project = Project::load(&original).unwrap();
        let opened = project.foreign_source.clone();
        project.foreign_source.as_mut().unwrap().path = other.clone();
        edit_width(&mut project, 610.);
        assert!(
            project
                .save()
                .unwrap_err()
                .to_string()
                .contains("was opened from")
        );
        assert!(project.is_modified());
        assert_eq!(std::fs::read(&other).unwrap(), original_bytes);
        project.foreign_source = opened;
        project.save().unwrap();
        assert!(!project.is_modified());
        assert_ne!(std::fs::read(original).unwrap(), original_bytes);
        assert_eq!(std::fs::read(other).unwrap(), original_bytes);
    }

    #[test]
    fn glyphspackage_write_back_keeps_opaque_auxiliary_files() {
        let scratch = Scratch::new("package-assets");
        let original = write_foreign_font(&scratch.0, "glyphspackage");
        let sidecar = original.join("assets").join("image.bin");
        std::fs::create_dir(sidecar.parent().unwrap()).unwrap();
        std::fs::write(&sidecar, [0, 255, 1]).unwrap();
        let mut project = Project::load(&original).unwrap();
        edit_width(&mut project, 610.);
        project.save().unwrap();
        assert_eq!(std::fs::read(&sidecar).unwrap(), [0, 255, 1]);
    }

    #[test]
    #[cfg(unix)]
    fn linked_package_members_can_be_opened_and_saved_as_an_independent_copy() {
        let scratch = Scratch::new("linked-member");
        let original = write_foreign_font(&scratch.0, "glyphspackage");
        let member = original.join("order.plist");
        let target = scratch.0.join("order.plist");
        std::fs::rename(&member, &target).unwrap();
        std::os::unix::fs::symlink(&target, &member).unwrap();
        let mut project = Project::load(&original).unwrap();
        edit_width(&mut project, 610.0);
        assert!(
            project
                .save()
                .unwrap_err()
                .to_string()
                .contains("symbolic links")
        );
        assert_eq!(std::fs::read_link(member).unwrap(), target);
        let independent = Scratch::new("linked-member-copy");
        project.save_as(&independent.0).unwrap();
        let layer = project.document_sources().next().unwrap();
        assert_eq!(saved_width(layer.path()), 610.0);
    }

    #[test]
    fn foreign_write_back_preserves_an_outside_edit_and_the_local_working_copy() {
        for extension in ["glyphs", "glyphspackage", "fontra"] {
            let scratch = Scratch::new(extension);
            let original = write_foreign_font(&scratch.0, extension);
            let mut first = Project::load(&original).unwrap();
            let mut second = Project::load(&original).unwrap();
            edit_width(&mut first, 601.0);
            first.save().unwrap();
            edit_width(&mut first, 602.0);
            first.save().unwrap();

            edit_width(&mut second, 650.0);
            let error = second.save().unwrap_err();
            assert!(
                error.to_string().contains("changed outside Runebender"),
                "{error}"
            );
            assert!(second.is_modified());
            let layer = second.document_sources().next().unwrap().default_layer();
            assert_eq!(second.document_layer("A", &layer).unwrap().width(), 650.0);
            let reopened = Project::load(&original).unwrap();
            let layer = reopened.document_sources().next().unwrap().default_layer();
            assert_eq!(reopened.document_layer("A", &layer).unwrap().width(), 602.0);
            assert!(second.save().is_err(), "a retry must respect the conflict");
        }
    }

    #[test]
    fn failed_foreign_write_back_retries_without_further_edits() {
        for extension in ["glyphs", "glyphspackage", "fontra"] {
            let scratch = Scratch::new(extension);
            let original = write_foreign_font(&scratch.0, extension);
            let mut project = Project::load(&original).unwrap();
            let source = project.document_sources().next().unwrap().id();
            let layer = project.document_sources().next().unwrap().default_layer();
            edit_width(&mut project, 610.0);

            let aside = scratch.0.join("temporarily-moved");
            std::fs::rename(&original, &aside).unwrap();
            assert!(
                project
                    .save()
                    .unwrap_err()
                    .to_string()
                    .contains("could not save")
            );
            assert_eq!(project.document_layer("A", &layer).unwrap().width(), 610.0);
            assert_eq!(project.document_source_is_modified(source), Some(true));
            assert!(project.is_modified(), "{extension} still needs write-back");
            assert!(
                project
                    .save()
                    .unwrap_err()
                    .to_string()
                    .contains("could not save")
            );

            std::fs::rename(&aside, &original).unwrap();
            project.save().unwrap();
            assert!(!project.is_modified());
            let reopened = Project::load(&original).unwrap();
            let layer = reopened.document_sources().next().unwrap().default_layer();
            assert_eq!(reopened.document_layer("A", &layer).unwrap().width(), 610.0);
        }
    }

    #[test]
    fn save_as_after_failed_write_back_detaches_the_pending_original() {
        let scratch = Scratch::new("pending-original");
        let original = write_foreign_font(&scratch.0, "glyphs");
        let mut project = Project::load(&original).unwrap();
        edit_width(&mut project, 610.0);
        let aside = scratch.0.join("temporarily-moved");
        std::fs::rename(&original, &aside).unwrap();
        assert!(project.save().is_err());

        let copy = Scratch::new("pending-copy");
        project.save_as(&copy.0).unwrap();
        assert!(!project.is_modified());
        project.save().unwrap();
        assert!(!original.exists());
        let source = project.document_sources().next().unwrap();
        assert_eq!(saved_width(source.path()), 610.0);
    }

    #[test]
    fn foreign_save_as_detaches_write_back_before_later_save() {
        for extension in ["glyphs", "glyphspackage", "fontra"] {
            let scratch = Scratch::new(extension);
            let original = write_foreign_font(&scratch.0, extension);
            let mut project = Project::load(&original).unwrap();
            assert_eq!(project.foreign_source.as_ref().unwrap().path, original);
            // Include the converted working copy in the byte-for-byte preservation check.
            let original_bytes = tree_bytes(&scratch.0);
            let source = project.source_id(0).unwrap();
            let old_source = project.document_source_path(source).unwrap().to_owned();
            let copy = Scratch::new("foreign-copy");
            let target = copy.0.join(old_source.file_name().unwrap());

            edit_width(&mut project, 610.0);
            project.save_as(&copy.0).unwrap();

            assert!(project.foreign_source.is_none());
            assert!(!project.is_modified());
            assert_eq!(project.document_source_path(source), Some(target.as_path()));
            assert!(project.export_source.as_ref().unwrap().starts_with(&copy.0));
            assert_eq!(saved_width(&target), 610.0);
            assert_eq!(tree_bytes(&scratch.0), original_bytes);

            edit_width(&mut project, 720.0);
            project.save().unwrap();

            assert!(!project.is_modified());
            assert_eq!(saved_width(&target), 720.0);
            assert_eq!(tree_bytes(&scratch.0), original_bytes);
            let reopened = Project::load(project.export_source.as_ref().unwrap()).unwrap();
            let layer = reopened.document_sources().next().unwrap().default_layer();
            assert_eq!(reopened.document_layer("A", &layer).unwrap().width(), 720.0);
        }
    }

    #[test]
    fn failed_foreign_save_as_preserves_binding_paths_edits_and_dirty_state() {
        for extension in ["glyphs", "glyphspackage", "fontra"] {
            let scratch = Scratch::new(extension);
            let original = write_foreign_font(&scratch.0, extension);
            let mut project = Project::load(&original).unwrap();
            edit_width(&mut project, 610.0);
            let original_bytes = tree_bytes(&scratch.0);
            let foreign = project.foreign_source.clone();
            let export_source = project.export_source.clone();
            let paths = project
                .document_sources()
                .map(|source| source.path().to_owned())
                .collect::<Vec<_>>();
            let revision = project.document_revision();
            let ds_dirty = project.ds_dirty;
            let source_dirty = project
                .document_sources()
                .map(|source| project.document_source_is_modified(source.id()))
                .collect::<Vec<_>>();
            let copy = Scratch::new("foreign-occupied");
            std::fs::write(
                copy.0.join(paths.last().unwrap().file_name().unwrap()),
                "occupied",
            )
            .unwrap();
            let destination_bytes = tree_bytes(&copy.0);

            let error = project.save_as(&copy.0).unwrap_err();

            assert!(error.to_string().contains("already exists"), "{error}");
            assert_eq!(project.foreign_source, foreign);
            assert_eq!(project.export_source, export_source);
            assert_eq!(project.document_revision(), revision);
            assert_eq!(project.ds_dirty, ds_dirty);
            assert_eq!(
                project
                    .document_sources()
                    .map(|source| source.path().to_owned())
                    .collect::<Vec<_>>(),
                paths
            );
            assert_eq!(
                project
                    .document_sources()
                    .map(|source| project.document_source_is_modified(source.id()))
                    .collect::<Vec<_>>(),
                source_dirty
            );
            let layer = project.document_sources().next().unwrap().default_layer();
            assert_eq!(project.document_layer("A", &layer).unwrap().width(), 610.0);
            assert!(project.is_modified());
            assert_eq!(tree_bytes(&scratch.0), original_bytes);
            assert_eq!(tree_bytes(&copy.0), destination_bytes);
        }
    }

    #[test]
    fn worker_capture_uses_dirty_canonical_data_without_changing_the_open_project() {
        let scratch = Scratch::new("worker-capture");
        let source = scratch.0.join("Source.ufo");
        write_font(&source, "Regular", 500.0, "");
        let mut disk_font = norad::Font::load(&source).unwrap();
        let mut proposed = norad::Glyph::new("A");
        proposed.width = 620.0;
        crate::formats::proposal_ufo::write_proposal_layer(
            &mut disk_font,
            "bolden",
            vec![proposed],
        )
        .unwrap();
        disk_font.save(&source).unwrap();
        let original_bytes = tree_bytes(&source);
        let mut project = Project::load(&source).unwrap();
        let id = project.source_id(0).unwrap();
        let original_revision = project.document_revision();
        let history = project.begin_document_source_metadata_history();
        assert!(project.set_feature_text("feature kern { pos A A -42; } kern;".into()));
        assert!(project.record_document_source_metadata_history(history));
        let revision = project.document_revision();
        let undo_depth = project.document_source_metadata_history_depth(
            super::super::super::history::HistoryDirection::Undo,
        );
        assert!(revision > original_revision);
        assert!(project.is_modified());

        let copy = scratch.0.join("capture");
        std::fs::create_dir(&copy).unwrap();
        let targets = project.export_worker_capture(&copy, "bolden").unwrap();
        let captured = targets.get(&id).unwrap();
        let detached = norad::Font::load(captured).unwrap();
        assert_eq!(detached.features, "feature kern { pos A A -42; } kern;");
        assert!(
            detached
                .layers
                .get(&crate::font::proposal::layer_name("bolden"))
                .is_none()
        );
        assert!(detached.default_layer().get_glyph("A").is_some());

        assert_eq!(project.document_source_path(id), Some(source.as_path()));
        assert_eq!(project.export_source.as_deref(), Some(source.as_path()));
        assert_eq!(project.document_revision(), revision);
        assert_eq!(
            project.document_source_metadata_history_depth(
                super::super::super::history::HistoryDirection::Undo,
            ),
            undo_depth
        );
        assert_eq!(project.document_source_is_modified(id), Some(true));
        assert!(
            project
                .document_source_layer_names(id)
                .unwrap()
                .contains(&crate::font::proposal::layer_name("bolden").as_str())
        );
        assert_eq!(tree_bytes(&source), original_bytes);
        assert!(
            norad::Font::load(&source)
                .unwrap()
                .layers
                .get(&crate::font::proposal::layer_name("bolden"))
                .is_some()
        );
    }

    #[test]
    fn worker_capture_supports_an_unsaved_new_font_and_refuses_existing_destination() {
        let scratch = Scratch::new("worker-new-font");
        let source = scratch.0.join("Untitled.ufo");
        let project = Project::new_font(source.clone());
        assert!(!source.exists());
        let copy = scratch.0.join("capture");
        std::fs::create_dir(&copy).unwrap();
        assert!(project.export_worker_capture(&copy, "bad/task").is_err());
        assert!(!copy.join("Untitled.ufo").exists());
        let targets = project.export_worker_capture(&copy, "bolden").unwrap();
        let captured = targets.get(&project.source_id(0).unwrap()).unwrap();
        assert_eq!(captured, &copy.join("Untitled.ufo"));
        assert!(norad::Font::load(captured).is_ok());
        assert_eq!(
            project.document_source_path(project.source_id(0).unwrap()),
            Some(source.as_path())
        );
        assert!(!source.exists());
        assert!(project.export_worker_capture(&copy, "bolden").is_err());
    }

    #[test]
    fn worker_capture_keeps_designspace_sources_and_relative_includes_detached() {
        let scratch = Scratch::new("worker-designspace");
        for (filename, style) in [("Regular.ufo", "Regular"), ("Bold.ufo", "Bold")] {
            write_font(
                &scratch.0.join(filename),
                style,
                500.0,
                "include(../shared.fea);",
            );
        }
        std::fs::write(
            scratch.0.join("shared.fea"),
            "feature kern { pos A A -20; } kern;",
        )
        .unwrap();
        let designspace = scratch.0.join("Family.designspace");
        let document = crate::font::persistence::memory::designspace_from_str(
            r#"<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="0" default="0" maximum="1"/></axes>
  <sources>
    <source filename="Regular.ufo" stylename="Regular"><location><dimension name="Weight" xvalue="0"/></location></source>
    <source filename="Bold.ufo" stylename="Bold"><location><dimension name="Weight" xvalue="1"/></location></source>
  </sources>
</designspace>"#,
        )
        .unwrap();
        document.save(&designspace).unwrap();
        let project = Project::load(&designspace).unwrap();
        let original_revision = project.document_revision();
        let copy = scratch.0.join("capture");
        std::fs::create_dir(&copy).unwrap();

        let targets = project.export_worker_capture(&copy, "bolden").unwrap();
        assert_eq!(targets.len(), 2);
        assert_eq!(targets.values().filter(|path| path.is_dir()).count(), 2);
        assert_eq!(
            std::fs::read_to_string(copy.join("shared.fea")).unwrap(),
            "feature kern { pos A A -20; } kern;"
        );
        let reopened = Project::load(&copy.join("Family.designspace")).unwrap();
        assert_eq!(reopened.document_sources().count(), 2);
        assert_eq!(
            project.export_source.as_deref(),
            Some(designspace.as_path())
        );
        assert_eq!(project.document_revision(), original_revision);
        assert_eq!(
            project
                .document_sources()
                .map(|source| source.path().to_owned())
                .collect::<Vec<_>>(),
            [scratch.0.join("Regular.ufo"), scratch.0.join("Bold.ufo")]
        );
    }

    #[test]
    fn single_source_designspace_copies_nested_relative_includes_without_overwriting() {
        let scratch = Scratch::new("single");
        let source = scratch.0.join("Source.ufo");
        write_font(&source, "Regular", 500.0, "include(../shared/main.fea);");
        std::fs::create_dir(scratch.0.join("shared")).unwrap();
        std::fs::write(scratch.0.join("shared/main.fea"), "include(nested.fea);").unwrap();
        std::fs::write(
            scratch.0.join("shared/nested.fea"),
            "feature kern { pos A A -10; } kern;",
        )
        .unwrap();
        let designspace = scratch.0.join("Source.designspace");
        let document = crate::font::persistence::memory::designspace_from_str(
            r#"<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="0" default="0" maximum="1"/></axes>
  <sources><source filename="Source.ufo"><location><dimension name="Weight" xvalue="0"/></location></source></sources>
</designspace>"#,
        )
        .unwrap();
        document.save(&designspace).unwrap();
        let mut project = Project::load(&designspace).unwrap();
        let copy = scratch.0.join("copy");
        std::fs::create_dir(&copy).unwrap();
        std::fs::create_dir(copy.join("shared")).unwrap();
        std::fs::write(copy.join("shared/main.fea"), "occupied").unwrap();

        let error = project.save_as(&copy).unwrap_err();
        assert!(error.to_string().contains("already exists"), "{error}");
        assert!(!copy.join("Source.ufo").exists());
        assert_eq!(
            project.document_source_path(SourceId(0)),
            Some(source.as_path())
        );

        std::fs::remove_dir_all(copy.join("shared")).unwrap();
        project.save_as(&copy).unwrap();
        let target = copy.join("Source.ufo");
        assert_eq!(
            project.document_source_path(SourceId(0)),
            Some(target.as_path())
        );
        assert_eq!(
            std::fs::read_to_string(copy.join("shared/main.fea")).unwrap(),
            "include(nested.fea);"
        );
        assert_eq!(
            std::fs::read_to_string(copy.join("shared/nested.fea")).unwrap(),
            "feature kern { pos A A -10; } kern;"
        );
        assert_eq!(
            std::fs::read_to_string(source.join("features.fea")).unwrap(),
            "include(../shared/main.fea);"
        );
        let reopened = Project::load(&copy.join("Source.designspace")).unwrap();
        assert_eq!(
            reopened.document_feature_text(SourceId(0)),
            Some("include(../shared/main.fea);")
        );
    }

    #[test]
    fn save_as_preserves_legacy_designspace_directives_on_their_descriptors() {
        use crate::font::persistence::designspace::{LegacyDirective, parse_checked};

        let scratch = Scratch::new("legacy-designspace");
        for (filename, style) in [("Regular.ufo", "Regular"), ("Bold.ufo", "Bold")] {
            write_font(&scratch.0.join(filename), style, 500.0, "");
        }
        let designspace = scratch.0.join("Family.designspace");
        let xml = r#"<designspace format="4.1">
  <axes><axis tag="wght" name="Weight" minimum="400" default="400" maximum="700"/></axes>
  <sources>
    <source filename="Regular.ufo" stylename="Regular">
      <lib copy="1"/><groups copy="0"></groups><features copy="1"/><info copy="1"/>
      <location><dimension name="Weight" xvalue="400"/></location>
    </source>
    <source filename="Bold.ufo" stylename="Bold">
      <location><dimension name="Weight" xvalue="700"/></location>
    </source>
  </sources>
  <instances>
    <instance name="Medium">
      <location><dimension name="Weight" xvalue="500"/></location><kerning/><info/>
    </instance>
  </instances>
</designspace>"#;
        std::fs::write(&designspace, xml).unwrap();
        let mut project = Project::load(&designspace).unwrap();
        let copy = scratch.0.join("copy");
        std::fs::create_dir(&copy).unwrap();
        project.save_as(&copy).unwrap();

        let path = copy.join("Family.designspace");
        let saved = parse_checked(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved.directives.sources,
            vec![
                vec![
                    LegacyDirective::CopyLib(true),
                    LegacyDirective::CopyGroups(false),
                    LegacyDirective::CopyFeatures(true),
                    LegacyDirective::CopyInfo(true),
                ],
                vec![],
            ]
        );
        assert_eq!(
            saved.directives.instances,
            vec![vec![
                LegacyDirective::InstanceKerning,
                LegacyDirective::InstanceInfo
            ]]
        );
        assert_eq!(saved, parse_checked(xml).unwrap());
        assert!(Project::load(&path).is_ok());
    }

    #[test]
    fn designspace_save_as_copies_one_shared_include_and_reopens() {
        let scratch = Scratch::new("designspace");
        for (filename, style, width) in [
            ("Regular.ufo", "Regular", 500.0),
            ("Bold.ufo", "Bold", 700.0),
        ] {
            write_font(
                &scratch.0.join(filename),
                style,
                width,
                "include(../shared.fea);",
            );
        }
        std::fs::write(
            scratch.0.join("shared.fea"),
            "feature kern { pos A A -20; } kern;",
        )
        .unwrap();
        let designspace = scratch.0.join("Family.designspace");
        let document = crate::font::persistence::memory::designspace_from_str(
            r#"<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="0" default="0" maximum="1"/></axes>
  <sources>
    <source filename="Regular.ufo" stylename="Regular"><location><dimension name="Weight" xvalue="0"/></location></source>
    <source filename="Bold.ufo" stylename="Bold"><location><dimension name="Weight" xvalue="1"/></location></source>
  </sources>
</designspace>"#,
        )
        .unwrap();
        document.save(&designspace).unwrap();
        let original = std::fs::read(&designspace).unwrap();
        let mut project = Project::load(&designspace).unwrap();
        let copy = scratch.0.join("copy");
        std::fs::create_dir(&copy).unwrap();

        project.save_as(&copy).unwrap();

        let target = copy.join("Family.designspace");
        assert_eq!(project.export_source.as_deref(), Some(target.as_path()));
        assert_eq!(
            project
                .document_designspace()
                .unwrap()
                .sources()
                .iter()
                .map(|source| source.filename.as_str())
                .collect::<Vec<_>>(),
            ["Regular.ufo", "Bold.ufo"]
        );
        assert_eq!(
            std::fs::read_to_string(copy.join("shared.fea")).unwrap(),
            "feature kern { pos A A -20; } kern;"
        );
        assert_eq!(std::fs::read(&designspace).unwrap(), original);
        let reopened = Project::load(&target).unwrap();
        assert_eq!(reopened.document_sources().count(), 2);
        reopened.compile().unwrap();
    }

    #[test]
    fn designspace_save_as_rejects_colliding_relative_includes_atomically() {
        let scratch = Scratch::new("include-collision");
        for (directory, filename, style, width, contents) in [
            (
                "one",
                "Regular.ufo",
                "Regular",
                500.0,
                "feature kern { pos A A -10; } kern;",
            ),
            (
                "two",
                "Bold.ufo",
                "Bold",
                700.0,
                "feature kern { pos A A -20; } kern;",
            ),
        ] {
            let root = scratch.0.join(directory);
            std::fs::create_dir(&root).unwrap();
            write_font(
                &root.join(filename),
                style,
                width,
                "include(../shared.fea);",
            );
            std::fs::write(root.join("shared.fea"), contents).unwrap();
        }
        let designspace = scratch.0.join("Family.designspace");
        let document = crate::font::persistence::memory::designspace_from_str(
            r#"<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="0" default="0" maximum="1"/></axes>
  <sources>
    <source filename="one/Regular.ufo" stylename="Regular"><location><dimension name="Weight" xvalue="0"/></location></source>
    <source filename="two/Bold.ufo" stylename="Bold"><location><dimension name="Weight" xvalue="1"/></location></source>
  </sources>
</designspace>"#,
        )
        .unwrap();
        document.save(&designspace).unwrap();
        let mut project = Project::load(&designspace).unwrap();
        let original_paths = project
            .document_sources()
            .map(|source| source.path().to_owned())
            .collect::<Vec<_>>();
        let copy = scratch.0.join("copy");
        std::fs::create_dir(&copy).unwrap();

        let error = project.save_as(&copy).unwrap_err();

        assert!(
            error.to_string().contains("feature includes collide"),
            "{error}"
        );
        assert_eq!(
            project
                .document_sources()
                .map(|source| source.path().to_owned())
                .collect::<Vec<_>>(),
            original_paths
        );
        assert!(!copy.join("Regular.ufo").exists());
        assert!(!copy.join("Bold.ufo").exists());
        assert!(!copy.join("Family.designspace").exists());
        assert!(!copy.join("shared.fea").exists());
    }

    fn write_font(path: &Path, style: &str, width: f64, features: &str) {
        let mut font = norad::Font::new();
        font.font_info.family_name = Some("Save As Fixture".into());
        font.font_info.style_name = Some(style.into());
        font.font_info.units_per_em = Some(1000_u32.into());
        for (name, codepoint) in [(".notdef", None), ("A", Some('A'))] {
            let mut glyph = norad::Glyph::new(name);
            glyph.width = width;
            if let Some(codepoint) = codepoint {
                glyph.codepoints.insert(codepoint);
            }
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.features = features.into();
        font.save(path).unwrap();
    }

    fn write_box_font(path: &Path, style: &str, width: f64, box_right: f64, features: &str) {
        let mut font = norad::Font::new();
        font.font_info.family_name = Some("Save As Lilufo Fixture".into());
        font.font_info.style_name = Some(style.into());
        font.font_info.units_per_em = Some(1000_u32.into());
        font.font_info.ascender = Some(800.0);
        font.font_info.descender = Some(-200.0);
        let mut notdef = norad::Glyph::new(".notdef");
        notdef.width = 500.0;
        font.default_layer_mut().insert_glyph(notdef);

        let mut glyph = norad::Glyph::new("A");
        glyph.width = width;
        glyph.codepoints.insert('A');
        glyph.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(50.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(box_right, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(
                    box_right,
                    700.0,
                    norad::PointType::Line,
                    false,
                    None,
                    None,
                ),
                norad::ContourPoint::new(50.0, 700.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        font.default_layer_mut().insert_glyph(glyph);
        font.kerning
            .entry(norad::Name::new("A").unwrap())
            .or_default()
            .insert(norad::Name::new("A").unwrap(), -20.0);
        font.features = features.into();
        font.save(path).unwrap();
    }

    #[test]
    fn save_as_lilufo_single_file_and_directory_roundtrip_single_ufo() {
        let scratch = Scratch::new("lilufo-ufo");
        let source = scratch.0.join("Source.ufo");
        let fea = "feature liga { sub A A by A; } liga;";
        write_box_font(&source, "Regular", 500.0, 450.0, fea);
        let original_bytes = tree_bytes(&source);

        let mut project = Project::load(&source).expect("load source UFO");
        edit_width(&mut project, 610.0);

        let json_target = scratch.0.join("Exported.lilufo.json");
        project
            .save_as(&json_target)
            .expect("save UFO project as .lilufo.json");
        assert!(json_target.is_file(), "single-file .lilufo.json created");
        assert!(
            !project.is_modified(),
            "project clears modified flag after .lilufo.json Save As"
        );
        assert_eq!(
            project
                .foreign_source()
                .map(|foreign| foreign.path.as_path()),
            Some(json_target.as_path()),
            "project retargets foreign_source to saved .lilufo.json"
        );
        assert_eq!(
            tree_bytes(&source),
            original_bytes,
            "original UFO remains untouched"
        );
        let saved_doc = lilufo::load_path(&json_target).expect("parse saved .lilufo.json");
        let validation = lilufo::validate(&saved_doc);
        assert!(
            validation.ok,
            "saved .lilufo.json validates cleanly: {:?}",
            validation.diagnostics
        );

        let reopened_json = Project::load(&json_target).expect("reopen .lilufo.json");
        let layer = reopened_json
            .document_sources()
            .next()
            .expect("reopened source")
            .default_layer();
        let glyph_a = reopened_json
            .document_layer("A", &layer)
            .expect("reopened glyph A");
        assert!(
            (glyph_a.width() - 610.0).abs() < 1e-6,
            "reopened .lilufo.json preserves edited width (got {})",
            glyph_a.width()
        );
        assert_eq!(
            glyph_a.contours().count(),
            1,
            "reopened .lilufo.json preserves contour"
        );
        assert_eq!(
            reopened_json.document_feature_text(reopened_json.source_id(0).unwrap()),
            Some(fea),
            "reopened .lilufo.json preserves feature text"
        );

        // Native Save As dialogs confirm replacement before returning the path; overwriting an
        // existing `.lilufo.json` succeeds atomically.
        project
            .save_as(&json_target)
            .expect("overwrites existing .lilufo.json atomically");

        // Refuses overwriting an existing non-lilufo directory with a `.lilufo.json` file.
        let blocking_dir = scratch.0.join("Blocking.lilufo.json");
        std::fs::create_dir(&blocking_dir).expect("create blocking directory");
        let dir_collision = project.save_as(&blocking_dir).unwrap_err();
        assert!(
            dir_collision.to_string().contains("directory"),
            "refuses overwriting directory with single lilufo file: {dir_collision}"
        );

        let dir_target = scratch.0.join("Exported.lilufo");
        project
            .save_as(&dir_target)
            .expect("save project as .lilufo directory");
        assert!(dir_target.is_dir(), ".lilufo directory package created");
        // Overwriting an existing `.lilufo` package directory also succeeds atomically.
        project
            .save_as(&dir_target)
            .expect("overwrites existing .lilufo directory atomically");
        assert!(
            dir_target.join("font.json").is_file(),
            ".lilufo directory contains font.json"
        );
        let dir_doc = lilufo::load_path(&dir_target).expect("parse saved .lilufo directory");
        let dir_validation = lilufo::validate(&dir_doc);
        assert!(
            dir_validation.ok,
            "saved .lilufo directory validates cleanly: {:?}",
            dir_validation.diagnostics
        );
        let reopened_dir = Project::load(&dir_target).expect("reopen .lilufo directory");
        let dir_layer = reopened_dir
            .document_sources()
            .next()
            .expect("reopened dir source")
            .default_layer();
        assert!(
            (reopened_dir
                .document_layer("A", &dir_layer)
                .expect("reopened dir glyph A")
                .width()
                - 610.0)
                .abs()
                < 1e-6,
            "reopened .lilufo directory preserves edited width"
        );
    }

    #[test]
    fn save_as_lilufo_designspace_preserves_masters_avar_and_hoi_trajectories() {
        let scratch = Scratch::new("lilufo-designspace");
        write_box_font(&scratch.0.join("Regular.ufo"), "Regular", 500.0, 400.0, "");
        write_box_font(&scratch.0.join("Bold.ufo"), "Bold", 700.0, 620.0, "");
        let designspace = scratch.0.join("Family.designspace");
        let document = crate::font::persistence::memory::designspace_from_str(
            r#"<designspace format="5.0">
  <axes>
    <axis tag="wght" name="Weight" minimum="400" default="400" maximum="700">
      <map input="400" output="400"/>
      <map input="550" output="475"/>
      <map input="700" output="700"/>
    </axis>
  </axes>
  <sources>
    <source filename="Regular.ufo" stylename="Regular"><location><dimension name="Weight" xvalue="400"/></location></source>
    <source filename="Bold.ufo" stylename="Bold"><location><dimension name="Weight" xvalue="700"/></location></source>
  </sources>
</designspace>"#,
        )
        .expect("parse designspace fixture");
        document.save(&designspace).expect("save designspace");

        let mut project = Project::load(&designspace).expect("load designspace");
        let ds_axis = project
            .document_designspace()
            .expect("designspace present")
            .axes()[0]
            .id();
        let regular_layer = project
            .document_source(project.source_id(0).unwrap())
            .expect("regular source")
            .default_layer();
        let bold_layer = project
            .document_source(project.source_id(1).unwrap())
            .expect("bold source")
            .default_layer();
        let br_id = project
            .document_layer("A", &regular_layer)
            .expect("regular A")
            .contours()
            .next()
            .expect("contour")
            .points()
            .nth(1)
            .expect("bottom-right point")
            .id();
        let mut hoi = project
            .prepare_hoi_trajectory("A", ds_axis, &regular_layer, &bold_layer, br_id)
            .expect("prepare HOI trajectory");
        hoi.controls = [[460.0, 48.0], [560.0, 48.0]];
        hoi.easing = HoiEasing::EaseInOut;
        project
            .set_hoi_trajectories(&[hoi])
            .expect("install HOI trajectory");

        let json_target = scratch.0.join("Family.lilufo.json");
        let dir_target = scratch.0.join("Family.lilufo");
        project
            .save_as(&json_target)
            .expect("save DesignSpace as .lilufo.json");
        project
            .save_as(&dir_target)
            .expect("save DesignSpace as .lilufo directory");

        for target in [&json_target, &dir_target] {
            let doc = lilufo::load_path(target).expect("load exported lilufo");
            let report = lilufo::validate(&doc);
            assert!(
                report.ok,
                "exported {} validates cleanly: {:?}",
                target.display(),
                report.diagnostics
            );
            let axis = &doc.axes.as_ref().expect("axes exported").axes[0];
            assert_eq!(
                axis.map,
                vec![[400.0, 400.0], [550.0, 475.0], [700.0, 700.0]],
                "exported {} preserves avar map",
                target.display()
            );
            assert_eq!(
                doc.glyphs["A"].trajectories.len(),
                1,
                "exported {} bridges HOI trajectory",
                target.display()
            );

            let reopened = Project::load(target).expect("reopen exported lilufo");
            assert_eq!(
                reopened.document_sources().count(),
                2,
                "reopened {} preserves both masters",
                target.display()
            );
            let reopened_hoi = reopened
                .hoi_trajectories()
                .expect("read reopened HOI trajectories");
            assert_eq!(
                reopened_hoi.len(),
                1,
                "reopened {} restores bridged HOI trajectory",
                target.display()
            );
            assert_eq!(
                reopened_hoi[0].easing,
                HoiEasing::EaseInOut,
                "reopened {} preserves HOI easing",
                target.display()
            );
            assert!(
                (reopened_hoi[0].controls[0][1] - 48.0).abs() < 1e-2,
                "reopened {} preserves HOI bend control (got {:?})",
                target.display(),
                reopened_hoi[0].controls
            );
        }

        // Subsequent edits saved via `save()` write back to the retargeted `.lilufo` directory.
        edit_width(&mut project, 540.0);
        project
            .save()
            .expect("write-back save to retargeted .lilufo directory");
        let reloaded_dir = Project::load(&dir_target).expect("reopen after write-back");
        let reloaded_layer = reloaded_dir
            .document_sources()
            .next()
            .expect("reloaded regular source")
            .default_layer();
        assert!(
            (reloaded_dir
                .document_layer("A", &reloaded_layer)
                .expect("reloaded glyph A")
                .width()
                - 540.0)
                .abs()
                < 1e-6,
            "write-back save updates retargeted .lilufo directory"
        );
    }

    #[test]
    fn save_as_lilufo_preserves_bookmarks_and_glyph_status() {
        let scratch = Scratch::new("lilufo-bookmarks-status");
        let regular_ufo = scratch.0.join("Regular.ufo");
        let bold_ufo = scratch.0.join("Bold.ufo");
        write_box_font(&regular_ufo, "Regular", 500.0, 400.0, "");
        write_box_font(&bold_ufo, "Bold", 700.0, 620.0, "");

        let mut regular_font = norad::Font::load(&regular_ufo).expect("load regular UFO");
        let mut status_dict = plist::Dictionary::new();
        status_dict.insert("A".into(), plist::Value::String("approved".into()));
        status_dict.insert(".notdef".into(), plist::Value::String("locked".into()));
        regular_font.lib.insert(
            GLYPH_STATUS_LIB_KEY.into(),
            plist::Value::Dictionary(status_dict),
        );
        regular_font
            .save(&regular_ufo)
            .expect("save regular UFO with glyphStatus");

        let designspace = scratch.0.join("Family.designspace");
        let mut document = crate::font::persistence::memory::designspace_from_str(
            r#"<designspace format="5.0">
  <axes>
    <axis tag="wght" name="Weight" minimum="400" default="400" maximum="700"/>
  </axes>
  <sources>
    <source filename="Regular.ufo" stylename="Regular"><location><dimension name="Weight" xvalue="400"/></location></source>
    <source filename="Bold.ufo" stylename="Bold"><location><dimension name="Weight" xvalue="700"/></location></source>
  </sources>
</designspace>"#,
        )
        .expect("parse designspace");
        let make_bm = |name: &str, wght: f64, coverage: &str| {
            let mut loc = plist::Dictionary::new();
            loc.insert("wght".into(), plist::Value::Real(wght));
            let mut dict = plist::Dictionary::new();
            dict.insert("name".into(), plist::Value::String(name.into()));
            dict.insert("location".into(), plist::Value::Dictionary(loc));
            dict.insert("coverage".into(), plist::Value::String(coverage.into()));
            plist::Value::Dictionary(dict)
        };
        document.lib.insert(
            BOOKMARKS_LIB_KEY.into(),
            plist::Value::Array(vec![
                make_bm("regular_pole", 400.0, "full"),
                make_bm("bold_pole", 700.0, "full"),
                make_bm("medium_pole", 550.0, "sparse"),
            ]),
        );
        document.save(&designspace).expect("save designspace");

        let mut project = Project::load(&designspace).expect("load designspace");
        let json_target = scratch.0.join("Preserved.lilufo.json");
        project
            .save_as(&json_target)
            .expect("save as .lilufo.json with bookmarks and status");

        let doc = lilufo::load_path(&json_target).expect("load exported .lilufo.json");
        let report = lilufo::validate(&doc);
        assert!(
            report.ok,
            "exported .lilufo.json must validate cleanly: {:?}",
            report.diagnostics
        );
        let bookmarks = &doc.axes.as_ref().expect("axes exported").bookmarks;
        assert_eq!(
            bookmarks.get("regular_pole"),
            Some(&Bookmark {
                at: BTreeMap::from([("wght".into(), 400.0)]),
                coverage: BookmarkCoverage::Full,
            }),
            "regular bookmark preserved"
        );
        assert_eq!(
            bookmarks.get("bold_pole"),
            Some(&Bookmark {
                at: BTreeMap::from([("wght".into(), 700.0)]),
                coverage: BookmarkCoverage::Full,
            }),
            "bold bookmark preserved"
        );
        assert_eq!(
            bookmarks.get("medium_pole"),
            Some(&Bookmark {
                at: BTreeMap::from([("wght".into(), 550.0)]),
                coverage: BookmarkCoverage::Sparse,
            }),
            "sparse bookmark preserved"
        );
        assert_eq!(
            doc.glyphs["A"].status,
            GlyphStatus::Approved,
            "glyph A status preserved"
        );
        assert_eq!(
            doc.glyphs[".notdef"].status,
            GlyphStatus::Locked,
            "glyph .notdef status preserved"
        );
    }
}
