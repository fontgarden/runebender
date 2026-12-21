// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Atomic document retargeting for Save As, including external feature includes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use lilufo::model::axes::{
    AxesDocument, Axis as LilufoAxis, AxisKind, Bookmark, BookmarkCoverage, CoordMap, LocationSpec,
    NamedInstance,
};
use lilufo::model::features::FeaturesDocument;
use lilufo::model::font::{
    ExtraNames, FORMAT_NAME, FORMAT_VERSION, FontInfo, LicenseInfo, LocalizedText,
};
use lilufo::model::glyph::{
    Contour, ContourRole, Glyph, GlyphStatus, NodeAttrs, OriginSample, Sample, SampleInterpolation,
    Segment, SmoothKind, VarcComponent, Winding,
};
use lilufo::model::hoi::{
    HandlePolicy, Trajectory, TrajectoryCurve, TrajectoryFrame, TrajectoryTiming,
};
use lilufo::model::kerning::{KerningDirection, KerningPair, KerningTable};
use lilufo::model::style::{StyleInfo, VerticalMetrics};

use crate::font::canonical_metadata::{FIRST_KERN_GROUP_PREFIX, SECOND_KERN_GROUP_PREFIX};
use crate::font::model::designspace::{CanonicalDesignspace, CanonicalLocation};
use crate::font::model::font_info::{CanonicalFontInfo, CanonicalFontMetrics};
use crate::font::model::hoi_trajectories::{HoiEasing, HoiTrajectory};
use crate::font::{ContourView, LayerPointType, LayerView, PointView};

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveAsFormat {
    UfoDirectory,
    Lilufo(LilufoTargetKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LilufoTargetKind {
    Directory,
    SingleFile,
    Jsonl,
}

impl SaveAsFormat {
    fn from_path(path: &Path) -> Self {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_ascii_lowercase);
        if let Some(name) = file_name {
            if name.ends_with(".lilufo.json") {
                return Self::Lilufo(LilufoTargetKind::SingleFile);
            }
            if name.ends_with(".lilufo.jsonl") {
                return Self::Lilufo(LilufoTargetKind::Jsonl);
            }
        }
        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lilufo"))
        {
            return Self::Lilufo(LilufoTargetKind::Directory);
        }
        Self::UfoDirectory
    }
}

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
        match SaveAsFormat::from_path(destination) {
            SaveAsFormat::UfoDirectory => self.save_as_ufo_directory(destination),
            SaveAsFormat::Lilufo(kind) => self.save_as_lilufo(destination, kind),
        }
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
        self.working_copy_lease = None;
        self.variable.revision = self.variable.revision.wrapping_add(1);
        self.native_save_revision = Some(self.document_revision());
        Ok(())
    }

    fn save_as_lilufo(&mut self, destination: &Path, kind: LilufoTargetKind) -> Result<(), String> {
        if let Some(parent) = destination.parent()
            && !parent.as_os_str().is_empty()
            && !parent.is_dir()
        {
            return Err(format!(
                "Save As parent directory does not exist: {}",
                parent.display()
            ));
        }
        if super::super::persistence::path_entry_exists(destination)? {
            return Err(format!(
                "Save As destination already exists: {}",
                destination.display()
            ));
        }
        let mut doc = project_to_lilufo_document(self)?;
        lilufo::stamp_hashes(&mut doc)?;
        let report = lilufo::validate(&doc);
        if !report.ok {
            let detail = report
                .diagnostics
                .iter()
                .filter(|diag| diag.severity == lilufo::Severity::Error)
                .map(|diag| format!("{} ({}): {}", diag.path, diag.code, diag.message))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!(
                "exported lilufo document failed validation: {detail}"
            ));
        }

        let stage = super::super::persistence::fresh_sibling(destination, "lilufo-save-as")?;
        let write_result = match kind {
            LilufoTargetKind::Directory => lilufo::save_dir(&doc, &stage),
            LilufoTargetKind::SingleFile => lilufo::save_single_file(&doc, &stage),
            LilufoTargetKind::Jsonl => lilufo::save_jsonl(&doc, &stage),
        };
        if let Err(error) = write_result {
            let _ = remove_path_any(&stage);
            return Err(error);
        }
        if super::super::persistence::path_entry_exists(destination)? {
            let _ = remove_path_any(&stage);
            return Err(format!(
                "Save As destination already exists: {}",
                destination.display()
            ));
        }
        if let Err(error) = super::super::persistence::move_to_vacant_path(&stage, destination) {
            let _ = remove_path_any(&stage);
            return Err(error);
        }

        let retarget = (|| -> Result<(), String> {
            let Some((foreign_source, foreign_document, conversion)) =
                ForeignDocument::open(destination)?
            else {
                return Err(format!(
                    "saved lilufo target was not recognized as a lilufo source: {}",
                    destination.display()
                ));
            };
            let published =
                super::super::persistence::publish_converted_import(destination, conversion)?;
            let cache_dir = published.open_path.parent().ok_or_else(|| {
                format!(
                    "invalid working copy path {}",
                    published.open_path.display()
                )
            })?;
            let working_dir = cache_dir.join("working");
            std::fs::create_dir(&working_dir)
                .map_err(|error| format!("{}: {error}", working_dir.display()))?;
            let plan = SaveAsPlan::new(self, &working_dir, None)?;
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
            self.foreign_source = Some(foreign_source);
            self.foreign_document = foreign_document;
            self.working_copy_lease = Some(Arc::new(published.lease));
            self.variable.revision = self.variable.revision.wrapping_add(1);
            self.native_save_revision = None;
            Ok(())
        })();
        if let Err(error) = retarget {
            let _ = remove_path_any(destination);
            return Err(error);
        }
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
    let name = current
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("Untitled.designspace"));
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

struct LilufoMaster {
    source_id: SourceId,
    layer_id: LayerId,
    user_loc: CoordMap,
    label: String,
    full: bool,
}

fn remove_path_any(path: &Path) -> Result<(), String> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    result.map_err(|error| format!("{}: {error}", path.display()))
}

const BOOKMARKS_LIB_KEY: &str = "com.runebender.bookmarks";
const GLYPH_STATUS_LIB_KEY: &str = "com.runebender.glyphStatus";

fn plist_f64(value: &plist::Value) -> Option<f64> {
    value
        .as_real()
        .or_else(|| value.as_signed_integer().map(|v| v as f64))
        .or_else(|| value.as_unsigned_integer().map(|v| v as f64))
        .filter(|v| v.is_finite())
}

fn parse_bookmarks_from_lib(lib: &plist::Dictionary) -> BTreeMap<String, Bookmark> {
    let Some(entries) = lib.get(BOOKMARKS_LIB_KEY).and_then(plist::Value::as_array) else {
        return BTreeMap::new();
    };
    let mut bookmarks = BTreeMap::new();
    for entry in entries {
        let Some(dict) = entry.as_dictionary() else {
            continue;
        };
        let Some(name) = dict
            .get("name")
            .and_then(plist::Value::as_string)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let mut at = BTreeMap::new();
        if let Some(loc_dict) = dict.get("location").and_then(plist::Value::as_dictionary) {
            for (tag, val) in loc_dict {
                if let Some(coord) = plist_f64(val) {
                    at.insert(tag.clone(), clean_f64(coord));
                }
            }
        }
        let coverage = if dict
            .get("coverage")
            .and_then(plist::Value::as_string)
            .is_some_and(|raw| raw.trim().eq_ignore_ascii_case("sparse"))
        {
            BookmarkCoverage::Sparse
        } else {
            BookmarkCoverage::Full
        };
        bookmarks.insert(name.to_owned(), Bookmark { at, coverage });
    }
    bookmarks
}

fn read_lilufo_bookmarks(
    project: &Project,
    default_source_id: SourceId,
) -> BTreeMap<String, Bookmark> {
    if let Some(lib) = project.document_designspace_lib() {
        let bookmarks = parse_bookmarks_from_lib(&lib);
        if !bookmarks.is_empty() {
            return bookmarks;
        }
    }
    project
        .document_source_lib(default_source_id)
        .map(|lib| parse_bookmarks_from_lib(&lib))
        .unwrap_or_default()
}

fn parse_glyph_status_str(raw: &str) -> Option<GlyphStatus> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "draft" => Some(GlyphStatus::Draft),
        "needs_review" | "review" => Some(GlyphStatus::NeedsReview),
        "needs_revision" | "revision" => Some(GlyphStatus::NeedsRevision),
        "approved" | "final" => Some(GlyphStatus::Approved),
        "locked" => Some(GlyphStatus::Locked),
        _ => None,
    }
}

fn parse_glyph_statuses_from_lib(lib: &plist::Dictionary) -> BTreeMap<String, GlyphStatus> {
    let Some(dict) = lib
        .get(GLYPH_STATUS_LIB_KEY)
        .and_then(plist::Value::as_dictionary)
    else {
        return BTreeMap::new();
    };
    let mut statuses = BTreeMap::new();
    for (glyph_name, value) in dict {
        if let Some(raw) = value.as_string()
            && let Some(status) = parse_glyph_status_str(raw)
        {
            statuses.insert(glyph_name.clone(), status);
        }
    }
    statuses
}

fn read_lilufo_glyph_statuses(
    project: &Project,
    default_source_id: SourceId,
) -> BTreeMap<String, GlyphStatus> {
    if let Some(lib) = project.document_source_lib(default_source_id) {
        let statuses = parse_glyph_statuses_from_lib(&lib);
        if !statuses.is_empty() {
            return statuses;
        }
    }
    project
        .document_designspace_lib()
        .map(|lib| parse_glyph_statuses_from_lib(&lib))
        .unwrap_or_default()
}

fn project_to_lilufo_document(project: &Project) -> Result<lilufo::Document, String> {
    let default_source_id = project
        .source_id(project.default_source_index())
        .or_else(|| project.source_id(0))
        .ok_or("project has no sources")?;
    let font_info = project.document_font_info(default_source_id);

    let (mut axes_doc, masters) = build_lilufo_axes_and_masters(project, default_source_id)?;
    let kerning = build_lilufo_kerning(project, default_source_id, &mut axes_doc, &masters);
    let glyph_statuses = read_lilufo_glyph_statuses(project, default_source_id);
    let features = project
        .document_feature_text(default_source_id)
        .filter(|text| !text.trim().is_empty())
        .map(|text| FeaturesDocument {
            main_fea: Some(text.to_owned()),
            recipes: Vec::new(),
            generated: BTreeMap::new(),
            includes: BTreeMap::new(),
        });

    let mut glyphs = BTreeMap::new();
    for glyph_name in project.glyph_names() {
        let status = glyph_statuses
            .get(glyph_name)
            .copied()
            .unwrap_or(GlyphStatus::Draft);
        let glyph = build_lilufo_glyph(
            project,
            default_source_id,
            axes_doc.as_ref(),
            &masters,
            glyph_name,
            status,
        )?;
        glyphs.insert(glyph_name.to_owned(), glyph);
    }

    if let Some(ds) = project.document_designspace() {
        attach_hoi_trajectories_to_lilufo(project, ds, axes_doc.as_ref(), &mut glyphs)?;
    }

    let font = build_lilufo_font_info(project, default_source_id, font_info);
    let style_info = build_lilufo_style_info(font_info);

    Ok(lilufo::Document {
        font,
        axes: axes_doc,
        design: None,
        design_md: None,
        specimens: None,
        color: None,
        features,
        proofs: None,
        styles: BTreeMap::new(),
        style: Some(style_info),
        kerning,
        glyphs,
    })
}

fn build_lilufo_axes_and_masters(
    project: &Project,
    default_source_id: SourceId,
) -> Result<(Option<AxesDocument>, Vec<LilufoMaster>), String> {
    let stored_bookmarks = read_lilufo_bookmarks(project, default_source_id);
    if let Some(ds) = project.document_designspace()
        && !ds.axes().is_empty()
    {
        let axes = ds
            .axes()
            .iter()
            .map(|axis| LilufoAxis {
                tag: axis.coordinates.tag.clone(),
                name: axis.coordinates.name.clone(),
                kind: AxisKind::Continuous,
                hidden: axis.hidden,
                min: clean_f64(axis.coordinates.min),
                default: clean_f64(axis.coordinates.default),
                max: clean_f64(axis.coordinates.max),
                values: Vec::new(),
                map: axis
                    .coordinates
                    .map
                    .iter()
                    .map(|&(user, design)| [clean_f64(user), clean_f64(design)])
                    .collect(),
            })
            .collect();
        let mut axes_doc = AxesDocument {
            axes,
            avar2: Vec::new(),
            bookmarks: stored_bookmarks,
            instances: Vec::new(),
        };
        let mut masters = Vec::new();
        for source in ds.sources() {
            let user_loc = canonical_location_to_user_map(&source.location, ds, Some(&axes_doc));
            let label = source.display_name().to_owned();
            ensure_lilufo_bookmark(&mut axes_doc, &user_loc, &label, BookmarkCoverage::Full);
            masters.push(LilufoMaster {
                source_id: source.id(),
                layer_id: source.default_layer.clone(),
                user_loc,
                label,
                full: true,
            });
        }
        for sparse in ds.sparse_sources() {
            let user_loc = canonical_location_to_user_map(&sparse.location, ds, Some(&axes_doc));
            let label = sparse.layer.name.clone();
            ensure_lilufo_bookmark(&mut axes_doc, &user_loc, &label, BookmarkCoverage::Sparse);
            masters.push(LilufoMaster {
                source_id: sparse.layer.source,
                layer_id: sparse.layer.clone(),
                user_loc,
                label,
                full: false,
            });
        }
        for instance in ds.instances() {
            let user_loc = canonical_location_to_user_map(&instance.location, ds, Some(&axes_doc));
            axes_doc.instances.push(NamedInstance {
                name: instance.display_name().to_owned(),
                family_name: instance
                    .family_name
                    .clone()
                    .filter(|name| !name.trim().is_empty()),
                at: location_spec_for(&user_loc, Some(&axes_doc)),
                glyph_swaps: BTreeMap::new(),
            });
        }
        return Ok((Some(axes_doc), masters));
    }

    let source = project
        .document_source(default_source_id)
        .ok_or("missing default source")?;
    let axes_doc = (!stored_bookmarks.is_empty()).then_some(AxesDocument {
        axes: Vec::new(),
        avar2: Vec::new(),
        bookmarks: stored_bookmarks,
        instances: Vec::new(),
    });
    Ok((
        axes_doc,
        vec![LilufoMaster {
            source_id: source.id(),
            layer_id: source.default_layer(),
            user_loc: BTreeMap::new(),
            label: source.name().to_owned(),
            full: true,
        }],
    ))
}

fn build_lilufo_font_info(
    project: &Project,
    default_source_id: SourceId,
    font_info: Option<&CanonicalFontInfo>,
) -> FontInfo {
    let family_name = font_info
        .and_then(|fi| fi.names.family_name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Untitled")
        .to_owned();
    let upm_f64 = font_info
        .and_then(|fi| fi.metrics.units_per_em)
        .unwrap_or(1000.0);
    let upm = (upm_f64.round() as i64).clamp(1, i64::from(u16::MAX)) as u16;
    let version_major = font_info
        .and_then(|fi| fi.version_major)
        .unwrap_or(1)
        .clamp(0, i32::from(u16::MAX)) as u16;
    let version_minor = font_info
        .and_then(|fi| fi.version_minor)
        .unwrap_or(0)
        .min(u32::from(u16::MAX)) as u16;
    let vendor_id = font_info
        .and_then(|fi| fi.open_type.vendor_id.clone())
        .filter(|value| !value.trim().is_empty());
    let created = font_info
        .and_then(|fi| fi.open_type_head_created.clone())
        .filter(|value| !value.trim().is_empty());
    let copyright = font_info
        .and_then(|fi| fi.names.copyright.clone())
        .filter(|value| !value.trim().is_empty());
    let extra_names = font_info.and_then(|fi| {
        let extra = ExtraNames {
            trademark: fi.names.trademark.clone().filter(|s| !s.trim().is_empty()),
            designer: fi.names.designer.clone().filter(|s| !s.trim().is_empty()),
            designer_url: fi
                .names
                .designer_url
                .clone()
                .filter(|s| !s.trim().is_empty()),
            manufacturer: fi
                .names
                .manufacturer
                .clone()
                .filter(|s| !s.trim().is_empty()),
            manufacturer_url: fi
                .names
                .manufacturer_url
                .clone()
                .filter(|s| !s.trim().is_empty()),
            description: fi
                .names
                .description
                .clone()
                .filter(|s| !s.trim().is_empty()),
            sample_text: fi
                .names
                .sample_text
                .clone()
                .filter(|s| !s.trim().is_empty()),
        };
        (extra != ExtraNames::default()).then_some(extra)
    });
    let glyph_order = project
        .document_glyph_order(default_source_id)
        .filter(|order| !order.is_empty())
        .unwrap_or_else(|| project.glyph_names().map(str::to_owned).collect());

    FontInfo {
        format: FORMAT_NAME.to_owned(),
        format_version: FORMAT_VERSION.to_owned(),
        family_name: LocalizedText::Plain(family_name),
        upm,
        version: [version_major, version_minor],
        vendor_id,
        created,
        license: LicenseInfo {
            spdx: infer_spdx_license(font_info),
            reserved_names: Vec::new(),
            copyright,
            text: font_info
                .and_then(|fi| fi.names.license.clone())
                .filter(|s| !s.trim().is_empty()),
            url: font_info
                .and_then(|fi| fi.names.license_url.clone())
                .filter(|s| !s.trim().is_empty()),
        },
        lineage: None,
        names: extra_names,
        meta_languages: BTreeMap::new(),
        glyph_order,
        sharding: None,
        stat: None,
        compile_policy: None,
        assets: BTreeMap::new(),
        migrated_vendor_data: BTreeMap::new(),
        extensions: BTreeMap::new(),
    }
}

fn infer_spdx_license(font_info: Option<&CanonicalFontInfo>) -> String {
    let Some(raw) = font_info
        .and_then(|fi| fi.names.license.as_deref())
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return "NOASSERTION".to_owned();
    };
    if !raw.contains('\n') && raw.len() <= 64 {
        raw.to_owned()
    } else if raw.contains("SIL Open Font License") || raw.contains("OFL") {
        "OFL-1.1".to_owned()
    } else {
        "NOASSERTION".to_owned()
    }
}

fn build_lilufo_style_info(font_info: Option<&CanonicalFontInfo>) -> StyleInfo {
    let resolved = font_info.map_or_else(
        || CanonicalFontMetrics::default().resolved(),
        |fi| fi.metrics.resolved(),
    );
    let to_i16 = |value: f64| -> i16 {
        (value.round() as i64).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    };
    let to_i16_i32 =
        |value: i32| -> i16 { value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16 };
    let to_u16_u32 = |value: u32| -> u16 { value.min(u32::from(u16::MAX)) as u16 };

    let mut typo_ascender = font_info
        .and_then(|fi| fi.open_type_metrics.typo_ascender)
        .map(to_i16_i32)
        .unwrap_or_else(|| to_i16(resolved.ascender));
    let typo_descender = font_info
        .and_then(|fi| fi.open_type_metrics.typo_descender)
        .map(to_i16_i32)
        .unwrap_or_else(|| to_i16(resolved.descender));
    if typo_ascender <= typo_descender {
        typo_ascender = typo_descender.saturating_add(1);
    }
    let typo_line_gap = font_info
        .and_then(|fi| fi.open_type_metrics.typo_line_gap)
        .map(to_i16_i32)
        .unwrap_or(0);
    let win_ascent = font_info
        .and_then(|fi| fi.open_type_metrics.win_ascent)
        .map(to_u16_u32)
        .unwrap_or_else(|| typo_ascender.max(0) as u16);
    let win_descent = font_info
        .and_then(|fi| fi.open_type_metrics.win_descent)
        .map(to_u16_u32)
        .unwrap_or_else(|| typo_descender.unsigned_abs());
    let mut hhea_ascender = font_info
        .and_then(|fi| fi.open_type_metrics.hhea_ascender)
        .map(to_i16_i32)
        .unwrap_or(typo_ascender);
    let hhea_descender = font_info
        .and_then(|fi| fi.open_type_metrics.hhea_descender)
        .map(to_i16_i32)
        .unwrap_or(typo_descender);
    if hhea_ascender <= hhea_descender {
        hhea_ascender = hhea_descender.saturating_add(1);
    }
    let hhea_line_gap = font_info
        .and_then(|fi| fi.open_type_metrics.hhea_line_gap)
        .map(to_i16_i32)
        .unwrap_or(typo_line_gap);
    let use_typo_metrics = font_info
        .and_then(|fi| fi.open_type.fs_selection.as_ref())
        .is_none_or(|bits| bits.contains(&7));

    let style_name = font_info
        .and_then(|fi| fi.names.style_name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Regular")
        .to_owned();
    let os2_fs_type = font_info
        .and_then(|fi| fi.open_type.fs_type.as_ref())
        .map(|bits| {
            bits.iter().fold(
                0_u16,
                |acc, &bit| {
                    if bit < 16 { acc | (1_u16 << bit) } else { acc }
                },
            )
        });
    let os2_panose = font_info
        .and_then(|fi| fi.open_type.panose)
        .map(|panose| panose.map(|value| value.min(u32::from(u8::MAX)) as u8));

    let os2_selection = font_info
        .and_then(|fi| fi.open_type.fs_selection.as_ref())
        .map(|bits| bits.iter().map(|&bit| u16::from(bit)).collect())
        .unwrap_or_default();

    StyleInfo {
        name: style_name,
        italic_angle: font_info
            .and_then(|fi| fi.metrics.italic_angle)
            .unwrap_or(0.0),
        axis_pins: BTreeMap::new(),
        axes: None,
        vertical_metrics: VerticalMetrics {
            locked: true,
            use_typo_metrics,
            typo_ascender,
            typo_descender,
            typo_line_gap,
            win_ascent,
            win_descent,
            hhea_ascender,
            hhea_descender,
            hhea_line_gap,
        },
        ascender: font_info.and_then(|fi| fi.metrics.ascender).map(to_i16),
        descender: font_info.and_then(|fi| fi.metrics.descender).map(to_i16),
        cap_height: font_info.and_then(|fi| fi.metrics.cap_height).map(to_i16),
        x_height: font_info.and_then(|fi| fi.metrics.x_height).map(to_i16),
        underline_position: font_info
            .and_then(|fi| fi.metrics.underline_position)
            .map(to_i16),
        underline_thickness: font_info
            .and_then(|fi| fi.metrics.underline_thickness)
            .map(to_i16),
        strikeout_position: font_info
            .and_then(|fi| fi.open_type_metrics.strikeout_position)
            .map(to_i16_i32),
        strikeout_size: font_info
            .and_then(|fi| fi.open_type_metrics.strikeout_size)
            .map(to_i16_i32),
        caret_offset: font_info
            .and_then(|fi| fi.open_type_metrics.hhea_caret_offset)
            .map(to_i16_i32),
        os2_fs_type,
        os2_selection,
        os2_weight_class: font_info
            .and_then(|fi| fi.open_type.weight_class)
            .map(to_u16_u32),
        os2_width_class: font_info
            .and_then(|fi| fi.open_type.width_class)
            .map(|width| u16::from(width as u8)),
        os2_panose,
        is_fixed_pitch: font_info
            .and_then(|fi| fi.open_type.is_fixed_pitch)
            .unwrap_or(false),
        metric_samples: Vec::new(),
        hinting: None,
        extensions: BTreeMap::new(),
    }
}

fn build_lilufo_kerning(
    project: &Project,
    default_source_id: SourceId,
    axes_doc: &mut Option<AxesDocument>,
    masters: &[LilufoMaster],
) -> BTreeMap<String, KerningTable> {
    let mut groups_first = BTreeMap::new();
    let mut groups_second = BTreeMap::new();
    if let Some(metadata) = project.document_font_metadata(default_source_id) {
        for (name, members) in metadata.groups() {
            if let Some(group) = name.strip_prefix(FIRST_KERN_GROUP_PREFIX) {
                groups_first.insert(group.to_owned(), members.clone());
            } else if let Some(group) = name.strip_prefix(SECOND_KERN_GROUP_PREFIX) {
                groups_second.insert(group.to_owned(), members.clone());
            }
        }
    }

    let mut by_pair: BTreeMap<(String, String), BTreeMap<String, f64>> = BTreeMap::new();
    for master in masters.iter().filter(|master| master.full) {
        let Some(metadata) = project.document_font_metadata(master.source_id) else {
            continue;
        };
        let master_pairs: Vec<(String, String, f64)> = metadata
            .kerning_pairs()
            .filter(|(left, right, value)| {
                let first = left.as_raw_name();
                let second = right.as_raw_name();
                let is_exception = !(first.starts_with(FIRST_KERN_GROUP_PREFIX)
                    && second.starts_with(SECOND_KERN_GROUP_PREFIX));
                value.abs() > 1e-6 || is_exception
            })
            .map(|(left, right, value)| {
                (
                    ufo_participant_to_lilufo(left.as_raw_name()),
                    ufo_participant_to_lilufo(right.as_raw_name()),
                    clean_f64(value),
                )
            })
            .collect();
        if master_pairs.is_empty() {
            continue;
        }
        let axes = axes_doc.get_or_insert_with(AxesDocument::default);
        let bookmark = ensure_lilufo_bookmark(
            axes,
            &master.user_loc,
            &master.label,
            BookmarkCoverage::Full,
        );
        for (first, second, value) in master_pairs {
            by_pair
                .entry((first, second))
                .or_default()
                .insert(bookmark.clone(), value);
        }
    }

    let pairs: Vec<KerningPair> = by_pair
        .into_iter()
        .map(|((first, second), values)| KerningPair(first, second, values))
        .collect();
    let mut tables = BTreeMap::new();
    if !groups_first.is_empty() || !groups_second.is_empty() || !pairs.is_empty() {
        tables.insert(
            "ltr".to_owned(),
            KerningTable {
                direction: KerningDirection::Ltr,
                groups_first,
                groups_second,
                pairs,
            },
        );
    }
    tables
}

fn build_lilufo_glyph(
    project: &Project,
    default_source_id: SourceId,
    axes_doc: Option<&AxesDocument>,
    masters: &[LilufoMaster],
    glyph_name: &str,
    status: GlyphStatus,
) -> Result<Glyph, String> {
    let default_loc = axes_doc
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    let default_key = coord_key(&default_loc);
    let origin_master = masters
        .iter()
        .find(|master| {
            master.full
                && coord_key(&fill_defaults(axes_doc, &master.user_loc)) == default_key
                && project
                    .document_layer(glyph_name, &master.layer_id)
                    .is_some()
        })
        .or_else(|| {
            masters.iter().find(|master| {
                project
                    .document_layer(glyph_name, &master.layer_id)
                    .is_some()
            })
        })
        .ok_or_else(|| format!("no source layer available for glyph {glyph_name:?}"))?;
    let origin_layer = project
        .document_layer(glyph_name, &origin_master.layer_id)
        .ok_or_else(|| format!("missing origin layer for glyph {glyph_name:?}"))?;

    let unicodes: Vec<String> = origin_layer
        .codepoints()
        .map(|ch| format!("U+{:04X}", u32::from(ch)))
        .collect();
    let production_name = project
        .document_glyph_production_name(default_source_id, glyph_name)
        .map(str::to_owned);
    let export = project
        .document_source_glyph_metadata(default_source_id, glyph_name)
        .is_none_or(|metadata| metadata.exported());

    let origin_contours = contours_from_layer(origin_layer);
    let origin_components = components_from_layer(origin_layer);
    let origin = OriginSample {
        at: location_spec_for(&origin_master.user_loc, axes_doc),
        sha256: None,
        width: clean_f64(origin_layer.width()),
        lsb_expr: None,
        rsb_expr: None,
        v_advance: None,
        v_origin: None,
        tsb_expr: None,
        bsb_expr: None,
        anchors: anchors_from_layer(origin_layer),
        components: origin_components,
        construction: None,
        contours: origin_contours,
        extensions: BTreeMap::new(),
    };

    let mut samples: Vec<Sample> = Vec::new();
    let origin_key = coord_key(&fill_defaults(axes_doc, &origin_master.user_loc));
    for master in masters {
        if coord_key(&fill_defaults(axes_doc, &master.user_loc)) == origin_key {
            continue;
        }
        let Some(layer) = project.document_layer(glyph_name, &master.layer_id) else {
            continue;
        };
        let contours = extract_sample_contour_rows(glyph_name, layer, &origin.contours)?;
        let base_id = sanitize_identifier(&master.label, "sample");
        let mut sample_id = base_id.clone();
        let mut suffix = 1_usize;
        while samples.iter().any(|sample| sample.id == sample_id) {
            sample_id = format!("{base_id}_{suffix}");
            suffix += 1;
        }
        samples.push(Sample {
            id: sample_id,
            at: location_spec_for(&master.user_loc, axes_doc),
            sha256: None,
            interpolation: SampleInterpolation::LinearPeak,
            support: BTreeMap::new(),
            width: Some(clean_f64(layer.width())),
            v_advance: None,
            anchors: anchors_from_layer(layer),
            components: sample_components_from_layer(layer, &origin.components),
            contours,
            deltas: None,
            extensions: BTreeMap::new(),
        });
    }

    let opentype_category = project
        .document_source_glyph_metadata(default_source_id, glyph_name)
        .and_then(|metadata| metadata.category())
        .map(|category| category.as_source().to_owned());
    let variation_sequences = project
        .document_source_lib(default_source_id)
        .map(|lib| variation_sequences_for_glyph(&lib, glyph_name))
        .unwrap_or_default();

    Ok(Glyph {
        unicodes,
        variation_sequences,
        production_name,
        script: None,
        category: None,
        opentype_category,
        export,
        sort_key: None,
        status,
        mark_color: None,
        note: None,
        local_axes: Vec::new(),
        origin,
        samples,
        trajectories: Vec::new(),
        variants: Vec::new(),
        evidence: Vec::new(),
        proposals: BTreeMap::new(),
        extensions: BTreeMap::new(),
    })
}

fn attach_hoi_trajectories_to_lilufo(
    project: &Project,
    ds: &CanonicalDesignspace,
    axes_doc: Option<&AxesDocument>,
    glyphs: &mut BTreeMap<String, Glyph>,
) -> Result<(), String> {
    let records = project.hoi_trajectories()?;
    if records.is_empty() {
        return Ok(());
    }
    let mut by_glyph: BTreeMap<&str, Vec<&HoiTrajectory>> = BTreeMap::new();
    for record in &records {
        by_glyph
            .entry(record.glyph.as_str())
            .or_default()
            .push(record);
    }

    for (glyph_name, glyph_records) in by_glyph {
        let Some(glyph) = glyphs.get_mut(glyph_name) else {
            continue;
        };
        let glyph_sources = project
            .glyph_sources(glyph_name)
            .map_err(|error| error.to_string())?;

        #[derive(PartialEq, Eq, PartialOrd, Ord)]
        struct GroupKey {
            axis_tag: String,
            lower_key: Vec<(String, i64)>,
            upper_key: Vec<(String, i64)>,
            support_key: Vec<(String, [i64; 3])>,
            chord_frame: bool,
            easing: u8,
        }

        struct GroupPayload {
            axis_tag: String,
            span: [LocationSpec; 2],
            support: BTreeMap<String, [f64; 3]>,
            frame: TrajectoryFrame,
            easing: HoiEasing,
            controls: BTreeMap<String, [[f64; 2]; 2]>,
        }

        let mut grouped: BTreeMap<GroupKey, GroupPayload> = BTreeMap::new();
        for rec in glyph_records {
            let Some(ds_axis) = ds
                .axes()
                .iter()
                .find(|axis| axis.coordinates.tag == rec.axis.tag)
            else {
                continue;
            };
            let (Some(lower_src), Some(upper_src)) = (
                ds.sources()
                    .iter()
                    .find(|src| src.filename == rec.lower.source),
                ds.sources()
                    .iter()
                    .find(|src| src.filename == rec.upper.source),
            ) else {
                continue;
            };
            let lower_layer_id = LayerId {
                source: lower_src.id(),
                name: rec.lower.layer.clone(),
            };
            let upper_layer_id = LayerId {
                source: upper_src.id(),
                name: rec.upper.layer.clone(),
            };
            let (Some(lower_layer), Some(upper_layer)) = (
                project.document_layer(glyph_name, &lower_layer_id),
                project.document_layer(glyph_name, &upper_layer_id),
            ) else {
                continue;
            };
            let (Some(lower_pt), Some(upper_pt)) = (
                lower_layer
                    .contours()
                    .nth(rec.lower.contour)
                    .and_then(|contour| contour.points().nth(rec.lower.point)),
                upper_layer
                    .contours()
                    .nth(rec.upper.contour)
                    .and_then(|contour| contour.points().nth(rec.upper.point)),
            ) else {
                continue;
            };
            let Some(node_ident) =
                resolve_lilufo_node_address(glyph, lower_layer, rec.lower.contour, rec.lower.point)
            else {
                continue;
            };

            let lower_loc =
                layer_canonical_location(ds, &lower_layer_id).unwrap_or(&lower_src.location);
            let upper_loc =
                layer_canonical_location(ds, &upper_layer_id).unwrap_or(&upper_src.location);
            let mut lower_user = canonical_location_to_user_map(lower_loc, ds, axes_doc);
            let mut upper_user = canonical_location_to_user_map(upper_loc, ds, axes_doc);
            lower_user.insert(
                rec.axis.tag.clone(),
                clean_f64(ds_axis.coordinates.design_to_user(rec.lower.location)),
            );
            upper_user.insert(
                rec.axis.tag.clone(),
                clean_f64(ds_axis.coordinates.design_to_user(rec.upper.location)),
            );

            let mut support: BTreeMap<String, [f64; 3]> = BTreeMap::new();
            for other_axis in ds.axes() {
                if other_axis.id() == ds_axis.id() {
                    continue;
                }
                let mut distinct: Vec<f64> = Vec::new();
                for gs in &glyph_sources {
                    if let Some(loc) = layer_canonical_location(ds, &gs.layer) {
                        let val = clean_f64(
                            other_axis
                                .coordinates
                                .design_to_user(loc.design(other_axis)),
                        );
                        if !distinct.iter().any(|&d| (d - val).abs() <= 1e-4) {
                            distinct.push(val);
                        }
                    }
                }
                distinct.sort_by(f64::total_cmp);
                if distinct.len() <= 1 {
                    continue;
                }
                let slice_val = clean_f64(
                    other_axis
                        .coordinates
                        .design_to_user(lower_loc.design(other_axis)),
                );
                let min_val = distinct
                    .iter()
                    .copied()
                    .rfind(|&val| val < slice_val - 1e-4)
                    .unwrap_or(slice_val);
                let max_val = distinct
                    .iter()
                    .copied()
                    .find(|&val| val > slice_val + 1e-4)
                    .unwrap_or(slice_val);
                support.insert(
                    other_axis.coordinates.tag.clone(),
                    [clean_f64(min_val), slice_val, clean_f64(max_val)],
                );
            }

            let p0 = [lower_pt.position().x, lower_pt.position().y];
            let p1 = [upper_pt.position().x, upper_pt.position().y];
            let chord_len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
            let (frame, controls_pair) = if chord_len >= 1e-6 {
                (
                    TrajectoryFrame::Chord,
                    [
                        clean_pt(world_to_chord(p0, p1, rec.controls[0])),
                        clean_pt(world_to_chord(p0, p1, rec.controls[1])),
                    ],
                )
            } else {
                (
                    TrajectoryFrame::World,
                    [clean_pt(rec.controls[0]), clean_pt(rec.controls[1])],
                )
            };

            let support_key: Vec<(String, [i64; 3])> = support
                .iter()
                .map(|(tag, vals)| {
                    (
                        tag.clone(),
                        [
                            (vals[0] * 10_000.0).round() as i64,
                            (vals[1] * 10_000.0).round() as i64,
                            (vals[2] * 10_000.0).round() as i64,
                        ],
                    )
                })
                .collect();
            let easing_disc = match rec.easing {
                HoiEasing::Linear => 0_u8,
                HoiEasing::EaseIn => 1_u8,
                HoiEasing::EaseOut => 2_u8,
                HoiEasing::EaseInOut => 3_u8,
            };
            let group_key = GroupKey {
                axis_tag: rec.axis.tag.clone(),
                lower_key: coord_key(&lower_user),
                upper_key: coord_key(&upper_user),
                support_key,
                chord_frame: frame == TrajectoryFrame::Chord,
                easing: easing_disc,
            };

            let entry = grouped.entry(group_key).or_insert_with(|| GroupPayload {
                axis_tag: rec.axis.tag.clone(),
                span: [
                    location_spec_for(&lower_user, axes_doc),
                    location_spec_for(&upper_user, axes_doc),
                ],
                support,
                frame,
                easing: rec.easing,
                controls: BTreeMap::new(),
            });
            entry.controls.insert(node_ident, controls_pair);
        }

        let mut used_ids: BTreeSet<String> = BTreeSet::new();
        for (index, payload) in grouped.into_values().enumerate() {
            let base_id = format!(
                "hoi_{}_{}",
                sanitize_identifier(&payload.axis_tag, "axis"),
                index
            );
            let mut traj_id = base_id.clone();
            let mut suffix = 1_usize;
            while !used_ids.insert(traj_id.clone()) {
                traj_id = format!("{base_id}_{suffix}");
                suffix += 1;
            }
            glyph.trajectories.push(Trajectory {
                id: traj_id,
                axis: payload.axis_tag,
                span: payload.span,
                support: payload.support,
                targets: Vec::new(),
                frame: payload.frame,
                handle_policy: HandlePolicy::FollowNode,
                curve: TrajectoryCurve::CubicBezier {
                    controls: payload.controls,
                },
                timing: unmap_hoi_timing(payload.easing),
                join_lower: None,
                join_upper: None,
                suspended: None,
            });
        }
    }
    Ok(())
}

fn canonical_location_to_user_map(
    location: &CanonicalLocation,
    ds: &CanonicalDesignspace,
    axes_doc: Option<&AxesDocument>,
) -> CoordMap {
    let mut user_loc = axes_doc
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    for axis in ds.axes() {
        let design_val = location.design(axis);
        let user_val = axis.coordinates.design_to_user(design_val);
        user_loc.insert(axis.coordinates.tag.clone(), clean_f64(user_val));
    }
    user_loc
}

fn fill_defaults(axes: Option<&AxesDocument>, loc: &CoordMap) -> CoordMap {
    let mut out = axes.map(AxesDocument::default_location).unwrap_or_default();
    for (tag, value) in loc {
        out.insert(tag.clone(), *value);
    }
    out
}

fn coord_key(loc: &CoordMap) -> Vec<(String, i64)> {
    loc.iter()
        .map(|(tag, value)| (tag.clone(), (value * 10_000.0).round() as i64))
        .collect()
}

fn clean_f64(value: f64) -> f64 {
    let rounded = (value * 10_000.0).round() / 10_000.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn clean_pt(point: [f64; 2]) -> [f64; 2] {
    [clean_f64(point[0]), clean_f64(point[1])]
}

fn pt_xy(point: PointView<'_>) -> [f64; 2] {
    let position = point.position();
    [clean_f64(position.x), clean_f64(position.y)]
}

fn close_f64(left: f64, right: f64, tolerance: f64) -> bool {
    (left - right).abs() <= tolerance
}

fn sanitize_identifier(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn ensure_lilufo_bookmark(
    axes: &mut AxesDocument,
    user_loc: &CoordMap,
    fallback_label: &str,
    coverage: BookmarkCoverage,
) -> String {
    let target_key = coord_key(&fill_defaults(Some(axes), user_loc));
    for (name, bookmark) in &axes.bookmarks {
        let bm_key = coord_key(&fill_defaults(Some(axes), &bookmark.at));
        if bm_key == target_key {
            return format!("@{name}");
        }
    }
    let base = sanitize_identifier(fallback_label, "master");
    let mut candidate = base.clone();
    let mut counter = 1_usize;
    while axes.bookmarks.contains_key(&candidate) {
        candidate = format!("{base}_{counter}");
        counter += 1;
    }
    axes.bookmarks.insert(
        candidate.clone(),
        Bookmark {
            at: user_loc.clone(),
            coverage,
        },
    );
    format!("@{candidate}")
}

fn location_spec_for(user_loc: &CoordMap, axes: Option<&AxesDocument>) -> LocationSpec {
    if let Some(axes_doc) = axes {
        let target_key = coord_key(&fill_defaults(Some(axes_doc), user_loc));
        for (name, bookmark) in &axes_doc.bookmarks {
            let bookmark_key = coord_key(&fill_defaults(Some(axes_doc), &bookmark.at));
            if bookmark_key == target_key {
                return LocationSpec::Bookmark(format!("@{name}"));
            }
        }
    }
    LocationSpec::Coords(
        user_loc
            .iter()
            .map(|(tag, value)| (tag.clone(), clean_f64(*value)))
            .collect(),
    )
}

fn ufo_participant_to_lilufo(raw: &str) -> String {
    if let Some(group) = raw.strip_prefix(FIRST_KERN_GROUP_PREFIX) {
        format!("@{group}")
    } else if let Some(group) = raw.strip_prefix(SECOND_KERN_GROUP_PREFIX) {
        format!("@{group}")
    } else {
        raw.to_owned()
    }
}

fn anchors_from_layer(layer: LayerView<'_>) -> BTreeMap<String, [f64; 2]> {
    let mut anchors = BTreeMap::new();
    for anchor in layer.anchors() {
        if anchor.name().is_empty() {
            continue;
        }
        let pos = anchor.position();
        anchors.insert(
            anchor.name().to_owned(),
            [clean_f64(pos.x), clean_f64(pos.y)],
        );
    }
    anchors
}

fn varc_component_from_coeffs(id: String, base: String, coeffs: [f64; 6]) -> VarcComponent {
    let cleaned = [
        clean_f64(coeffs[0]),
        clean_f64(coeffs[1]),
        clean_f64(coeffs[2]),
        clean_f64(coeffs[3]),
        clean_f64(coeffs[4]),
        clean_f64(coeffs[5]),
    ];
    let is_pure_translate = close_f64(cleaned[0], 1.0, 1e-6)
        && close_f64(cleaned[1], 0.0, 1e-6)
        && close_f64(cleaned[2], 0.0, 1e-6)
        && close_f64(cleaned[3], 1.0, 1e-6);
    VarcComponent {
        id,
        base,
        translate: [cleaned[4], cleaned[5]],
        rotate: 0.0,
        scale: [1.0, 1.0],
        skew: [0.0, 0.0],
        center: [0.0, 0.0],
        affine: (!is_pure_translate).then_some(cleaned),
        location: BTreeMap::new(),
        glyf_flags: Vec::new(),
    }
}

fn components_from_layer(layer: LayerView<'_>) -> Vec<VarcComponent> {
    layer
        .components()
        .enumerate()
        .map(|(index, component)| {
            varc_component_from_coeffs(
                format!("comp{index}"),
                component.reference().to_owned(),
                component.transform().as_coeffs(),
            )
        })
        .collect()
}

fn sample_components_from_layer(
    layer: LayerView<'_>,
    origin_components: &[VarcComponent],
) -> BTreeMap<String, VarcComponent> {
    let mut overrides = BTreeMap::new();
    for (comp_view, orig) in layer.components().zip(origin_components) {
        if comp_view.reference() != orig.base {
            continue;
        }
        let coeffs = comp_view.transform().as_coeffs();
        let orig_coeffs = orig.to_affine();
        if coeffs
            .iter()
            .zip(orig_coeffs.iter())
            .any(|(left, right)| !close_f64(*left, *right, 1e-5))
        {
            overrides.insert(
                orig.id.clone(),
                varc_component_from_coeffs(orig.id.clone(), orig.base.clone(), coeffs),
            );
        }
    }
    overrides
}

fn inferred_winding(contour: ContourView<'_>) -> Winding {
    if !contour.is_closed() {
        return Winding::Open;
    }
    let pts: Vec<_> = contour.points().map(|pt| pt.position()).collect();
    if pts.len() < 3 {
        return Winding::Ccw;
    }
    let mut area2 = 0.0_f64;
    for index in 0..pts.len() {
        let a = pts[index];
        let b = pts[(index + 1) % pts.len()];
        area2 += a.x * b.y - b.x * a.y;
    }
    if area2 < -1e-6 {
        Winding::Cw
    } else {
        Winding::Ccw
    }
}

fn segments_from_contour(ufo_contour: ContourView<'_>, contour_id: &str) -> Vec<Segment> {
    let mut pts: Vec<PointView<'_>> = ufo_contour.points().collect();
    if pts.is_empty() {
        return Vec::new();
    }
    if pts
        .iter()
        .all(|pt| pt.point_type() == LayerPointType::OffCurve)
    {
        return vec![Segment::QuadRing {
            id: "ring0".to_owned(),
            controls: pts.iter().map(|pt| pt_xy(*pt)).collect(),
        }];
    }
    if ufo_contour.is_closed() {
        let first_on = pts
            .iter()
            .position(|pt| pt.point_type() != LayerPointType::OffCurve)
            .unwrap_or(0);
        pts.rotate_left(first_on);
    }

    let prefix = format!("{contour_id}.");
    let mut used_ids = BTreeSet::new();
    let mut resolve_node = |pt: PointView<'_>, rank: usize| -> (String, Option<NodeAttrs>) {
        let raw_id = pt
            .source_identifier()
            .and_then(|ident| {
                ident
                    .strip_prefix(&prefix)
                    .or_else(|| ident.rsplit_once('.').map(|(_, suffix)| suffix))
                    .or(Some(ident))
            })
            .filter(|candidate| !candidate.is_empty() && !matches!(*candidate, "Z" | "ZC" | "ZQ"))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("p{rank}"));
        let mut node_id = raw_id.clone();
        let mut suffix = 1_usize;
        while matches!(node_id.as_str(), "Z" | "ZC" | "ZQ") || !used_ids.insert(node_id.clone()) {
            node_id = format!("{raw_id}_{suffix}");
            suffix += 1;
        }
        let attrs = pt.is_smooth().then_some(NodeAttrs {
            smooth: Some(SmoothKind::G1),
            tangent: None,
        });
        (node_id, attrs)
    };

    let mut segments = Vec::new();
    let (first_id, first_attrs) = resolve_node(pts[0], 0);
    segments.push(Segment::Move {
        id: first_id,
        to: pt_xy(pts[0]),
        attrs: first_attrs,
    });

    let mut on_curve_rank = 1_usize;
    let mut pending_off: Vec<[f64; 2]> = Vec::new();
    for &pt in &pts[1..] {
        if pt.point_type() == LayerPointType::OffCurve {
            pending_off.push(pt_xy(pt));
            continue;
        }
        let (node_id, attrs) = resolve_node(pt, on_curve_rank);
        on_curve_rank += 1;
        let to = pt_xy(pt);
        match pt.point_type() {
            LayerPointType::Line | LayerPointType::Move => {
                pending_off.clear();
                if ufo_contour.is_hyper() {
                    segments.push(Segment::Hyper {
                        id: node_id,
                        to,
                        attrs,
                    });
                } else {
                    segments.push(Segment::Line {
                        id: node_id,
                        to,
                        attrs,
                    });
                }
            }
            LayerPointType::Curve => {
                if pending_off.len() == 2 {
                    segments.push(Segment::Cubic {
                        id: node_id,
                        c1: pending_off[0],
                        c2: pending_off[1],
                        to,
                        attrs,
                    });
                } else if pending_off.is_empty() {
                    segments.push(Segment::Line {
                        id: node_id,
                        to,
                        attrs,
                    });
                } else {
                    segments.push(Segment::Quad {
                        id: node_id,
                        controls: std::mem::take(&mut pending_off),
                        to,
                        attrs,
                    });
                }
                pending_off.clear();
            }
            LayerPointType::QCurve => {
                if pending_off.is_empty() {
                    segments.push(Segment::Line {
                        id: node_id,
                        to,
                        attrs,
                    });
                } else {
                    segments.push(Segment::Quad {
                        id: node_id,
                        controls: std::mem::take(&mut pending_off),
                        to,
                        attrs,
                    });
                }
                pending_off.clear();
            }
            LayerPointType::OffCurve => {}
        }
    }
    if ufo_contour.is_closed() {
        let close = if pending_off.is_empty() {
            Segment::Close
        } else if pts[0].point_type() == LayerPointType::Curve && pending_off.len() == 2 {
            Segment::CloseCubic {
                c1: pending_off[0],
                c2: pending_off[1],
            }
        } else {
            Segment::CloseQuad {
                controls: pending_off,
            }
        };
        segments.push(close);
    }
    segments
}

fn variation_sequences_for_glyph(lib: &plist::Dictionary, glyph_name: &str) -> Vec<[String; 2]> {
    let Some(uvs) = lib
        .get("public.unicodeVariationSequences")
        .and_then(plist::Value::as_dictionary)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (selector_hex, bases) in uvs {
        let Some(base_dict) = bases.as_dictionary() else {
            continue;
        };
        for (base_hex, target) in base_dict {
            if target.as_string() == Some(glyph_name) {
                let format_cp = |raw: &str| {
                    let trimmed = raw.trim();
                    let hex = trimmed
                        .strip_prefix("U+")
                        .or_else(|| trimmed.strip_prefix("u+"))
                        .unwrap_or(trimmed);
                    format!("U+{}", hex.to_ascii_uppercase())
                };
                out.push([format_cp(base_hex), format_cp(selector_hex)]);
            }
        }
    }
    out.sort();
    out
}

fn contours_from_layer(layer: LayerView<'_>) -> Vec<Contour> {
    let mut used_ids = BTreeSet::new();
    layer
        .contours()
        .enumerate()
        .map(|(index, ufo_contour)| {
            let base_id = ufo_contour
                .source_identifier()
                .filter(|candidate| !candidate.is_empty())
                .map_or_else(|| format!("c{index}"), str::to_owned);
            let mut contour_id = base_id.clone();
            let mut suffix = 1_usize;
            while !used_ids.insert(contour_id.clone()) {
                contour_id = format!("{base_id}_{suffix}");
                suffix += 1;
            }
            let segments = segments_from_contour(ufo_contour, &contour_id);
            let winding = inferred_winding(ufo_contour);
            let role = if ufo_contour.is_closed() {
                ContourRole::Outer
            } else {
                ContourRole::Open
            };
            Contour {
                id: contour_id,
                role,
                parent: None,
                winding,
                segments,
            }
        })
        .collect()
}

type SampleContourRows = BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>>;

fn extract_sample_contour_rows(
    glyph_name: &str,
    layer: LayerView<'_>,
    origin_contours: &[Contour],
) -> Result<SampleContourRows, String> {
    let ufo_contours: Vec<_> = layer.contours().collect();
    if ufo_contours.len() != origin_contours.len() {
        return Err(format!(
            "glyph {glyph_name:?} has {} contour(s) in variation master, expected {}",
            ufo_contours.len(),
            origin_contours.len()
        ));
    }
    let mut result = BTreeMap::new();
    for (orig_contour, ufo_contour) in origin_contours.iter().zip(ufo_contours) {
        let sample_segments = segments_from_contour(ufo_contour, &orig_contour.id);
        if sample_segments.len() != orig_contour.segments.len() {
            return Err(format!(
                "glyph {glyph_name:?} contour {:?} has incompatible segment count ({} vs {})",
                orig_contour.id,
                sample_segments.len(),
                orig_contour.segments.len()
            ));
        }
        let mut rows = BTreeMap::new();
        for (orig_seg, sample_seg) in orig_contour.segments.iter().zip(&sample_segments) {
            let Some(key) = orig_seg.sample_key() else {
                continue;
            };
            let coords = sample_seg.coords();
            if coords.len() != orig_seg.sample_arity() {
                return Err(format!(
                    "glyph {glyph_name:?} contour {:?} segment {key:?} has {} coordinate(s), expected {}",
                    orig_contour.id,
                    coords.len(),
                    orig_seg.sample_arity()
                ));
            }
            rows.insert(key.to_owned(), coords);
        }
        result.insert(orig_contour.id.clone(), rows);
    }
    Ok(result)
}

fn layer_canonical_location<'a>(
    ds: &'a CanonicalDesignspace,
    layer: &LayerId,
) -> Option<&'a CanonicalLocation> {
    ds.sparse_sources()
        .iter()
        .find(|sparse| sparse.layer == *layer)
        .map(|sparse| &sparse.location)
        .or_else(|| {
            ds.sources()
                .iter()
                .find(|source| source.default_layer == *layer)
                .map(|source| &source.location)
        })
}

fn resolve_lilufo_node_address(
    glyph: &Glyph,
    layer: LayerView<'_>,
    contour_idx: usize,
    point_idx: usize,
) -> Option<String> {
    let orig_contour = glyph.origin.contours.get(contour_idx)?;
    let ufo_contour = layer.contours().nth(contour_idx)?;
    let pts: Vec<PointView<'_>> = ufo_contour.points().collect();
    if point_idx >= pts.len() {
        return None;
    }
    let first_on = if ufo_contour.is_closed() {
        pts.iter()
            .position(|pt| pt.point_type() != LayerPointType::OffCurve)
            .unwrap_or(0)
    } else {
        0
    };
    let rotated_idx = (point_idx + pts.len() - first_on) % pts.len();
    let mut rank = 0_usize;
    for step in 0..rotated_idx {
        let idx = (first_on + step) % pts.len();
        if pts[idx].point_type() != LayerPointType::OffCurve {
            rank += 1;
        }
    }
    let (node_id, _) = orig_contour
        .segments
        .iter()
        .filter_map(Segment::on_curve)
        .nth(rank)?;
    Some(format!("{}.{node_id}", orig_contour.id))
}

fn world_to_chord(p0: [f64; 2], p1: [f64; 2], world: [f64; 2]) -> [f64; 2] {
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    let vx = world[0] - p0[0];
    let vy = world[1] - p0[1];
    if len < 1e-9 {
        return [0.0, vy];
    }
    let along = (vx * dx + vy * dy) / (len * len);
    let perp = (-vx * dy + vy * dx) / len;
    [along, perp]
}

fn unmap_hoi_timing(easing: HoiEasing) -> TrajectoryTiming {
    match easing {
        HoiEasing::Linear => TrajectoryTiming::Linear,
        HoiEasing::EaseIn => TrajectoryTiming::Preset("ease_in".to_owned()),
        HoiEasing::EaseOut => TrajectoryTiming::Preset("ease_out".to_owned()),
        HoiEasing::EaseInOut => TrajectoryTiming::Preset("ease_in_out".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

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
            let source = second.document_sources().next().unwrap();
            assert_eq!(saved_width(source.path()), 650.0);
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
            edit_width(&mut project, 610.0);

            let aside = scratch.0.join("temporarily-moved");
            std::fs::rename(&original, &aside).unwrap();
            assert!(
                project
                    .save()
                    .unwrap_err()
                    .to_string()
                    .contains("working copy saved")
            );
            assert_eq!(
                saved_width(project.document_source_path(source).unwrap()),
                610.0
            );
            assert_eq!(project.document_source_is_modified(source), Some(false));
            assert!(project.is_modified(), "{extension} still needs write-back");
            assert!(
                project
                    .save()
                    .unwrap_err()
                    .to_string()
                    .contains("working copy saved")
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

        let collision = project.save_as(&json_target).unwrap_err();
        assert!(
            collision.to_string().contains("already exists"),
            "refuses overwriting existing .lilufo.json: {collision}"
        );

        let dir_target = scratch.0.join("Exported.lilufo");
        project
            .save_as(&dir_target)
            .expect("save project as .lilufo directory");
        assert!(dir_target.is_dir(), ".lilufo directory package created");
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
