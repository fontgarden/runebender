// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Validated filesystem import and staged export for UFO and Designspace documents.
//!
//! Norad is the transient source-format codec in this module.
//! Project construction consumes a completely loaded import plan, while saving first writes and
//! reloads every staged artifact before any live destination is replaced.

pub mod designspace;
pub mod memory;
mod original_glif;
mod revisions;
use revisions::{Inventory, check_revision, file_revision, inventory, tree_revision};
pub(in crate::font) use revisions::{Revision, Revisions, disk_revision};
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod save_journal;
use original_glif::OriginalGlif;
pub(in crate::font) mod source_format;
pub(crate) mod ufo_codec;

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use sha2::{Digest as _, Sha256};

use super::project::{SourceError, SourceInput};
use crate::formats::glyphs_import::ConversionResult;

const MAX_PRESERVED_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PRESERVED_UFO_BYTES: u64 = 128 * 1024 * 1024;

/// Filesystem details outside canonical ownership that must survive an ordinary save.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PreservedFiles {
    files: BTreeMap<PathBuf, Vec<u8>>,
    glif_paths: BTreeMap<(String, String), PathBuf>,
    original_glifs: BTreeMap<(String, String), OriginalGlif>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    native_ufo3: bool,
    file_revisions: Arc<Inventory>,
}

impl PreservedFiles {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(in crate::font) fn glif_export(
        &self,
        source: &Path,
        layer_name: &str,
        layer_path: &Path,
        glyph: norad::Glyph,
    ) -> Result<Option<GlifExport>, String> {
        let key = (layer_name.to_owned(), glyph.name().to_string());
        let Some(file) = self.glif_paths.get(&key) else {
            return Ok(None);
        };
        if !self.native_ufo3 || !save_journal::supported_glif_path(layer_path, file) {
            return Ok(None);
        }
        let file = layer_path.join(file);
        let Some(&previous) = self.file_revisions.get(&file) else {
            return Ok(None);
        };
        let encoded = glyph.encode_xml().map_err(|error| error.to_string())?;
        let decoded = norad::Glyph::parse_raw(&encoded).map_err(|error| error.to_string())?;
        if decoded != glyph {
            return Err(format!(
                "staged glyph {:?} changed supported UFO data",
                glyph.name()
            ));
        }
        let bytes = if let Some(original) = self
            .original_glifs
            .get(&key)
            .and_then(|record| record.unchanged_bytes(&encoded))
        {
            original.to_vec()
        } else {
            encoded
        };
        Ok(Some(GlifExport {
            source: source.to_path_buf(),
            file,
            glyph: key.1,
            previous,
            bytes,
        }))
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(in crate::font) fn record_saved_glif(&mut self, edit: GlifExport) {
        use sha2::{Digest as _, Sha256};

        Arc::make_mut(&mut self.file_revisions)
            .insert(edit.file, Sha256::digest(edit.bytes).into());
    }

    fn write_into(&self, root: &Path) -> Result<(), String> {
        for (relative, bytes) in &self.files {
            let destination = root.join(relative);
            if destination.exists() {
                return Err(format!(
                    "preserved UFO payload conflicts with generated file {}",
                    relative.display()
                ));
            }
            let parent = destination
                .parent()
                .ok_or_else(|| format!("invalid preserved UFO path {}", relative.display()))?;
            fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
            fs::write(&destination, bytes)
                .map_err(|error| format!("{}: {error}", destination.display()))?;
        }
        Ok(())
    }

    /// Returns whether any glyph file was moved.
    fn restore_glif_paths(&self, root: &Path, font: &norad::Font) -> Result<bool, String> {
        let mut moved = false;
        for layer in font.layers.iter() {
            let layer_path = root.join(layer.path());
            let contents_path = layer_path.join("contents.plist");
            let mut contents: BTreeMap<String, PathBuf> = plist::from_file(&contents_path)
                .map_err(|error| format!("{}: {error}", contents_path.display()))?;
            let mut moves = Vec::new();
            let layer_name = layer.name().to_string();
            let preserved_path =
                |name: &String| self.glif_paths.get(&(layer_name.clone(), name.clone()));
            // A fresh Norad font assigns filenames without the original contents.plist.
            // Reserve the original destinations before assigning names to new glyphs.
            let reserved: HashSet<_> = contents
                .keys()
                .filter_map(preserved_path)
                .map(|path| path.to_string_lossy().to_lowercase())
                .collect();
            let mut taken = reserved.clone();
            taken.extend(
                contents
                    .values()
                    .map(|path| path.to_string_lossy().to_lowercase()),
            );
            for (name, current) in &contents {
                let desired = if let Some(desired) = preserved_path(name) {
                    validate_relative_file(desired)?;
                    desired.clone()
                } else if reserved.contains(&current.to_string_lossy().to_lowercase()) {
                    next_glif_filename(&current.to_string_lossy(), &mut taken).into()
                } else {
                    continue;
                };
                if *current != desired {
                    moves.push((name.clone(), current.clone(), desired));
                }
            }
            if moves.is_empty() {
                continue;
            }
            moved = true;
            let mut temporary = Vec::new();
            for (name, current, desired) in moves {
                let current_path = layer_path.join(&current);
                let temp = fresh_sibling(&current_path, "glif")?;
                fs::rename(&current_path, &temp)
                    .map_err(|error| format!("{}: {error}", current_path.display()))?;
                temporary.push((name, temp, desired));
            }
            for (name, temp, desired) in temporary {
                let destination = layer_path.join(&desired);
                if destination.exists() {
                    return Err(format!(
                        "preserved GLIF path conflicts with generated file {}",
                        destination.display()
                    ));
                }
                if let Some(parent) = destination.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| format!("{}: {error}", parent.display()))?;
                }
                fs::rename(&temp, &destination)
                    .map_err(|error| format!("{}: {error}", destination.display()))?;
                contents.insert(name, desired);
            }
            plist::to_file_xml(&contents_path, &contents)
                .map_err(|error| format!("{}: {error}", contents_path.display()))?;
        }
        Ok(moved)
    }

    /// Returns whether any glyph file was rewritten with its original bytes.
    fn restore_unchanged_glifs(&self, root: &Path, font: &norad::Font) -> Result<bool, String> {
        let mut restored = false;
        for layer in font.layers.iter() {
            for glyph in layer.iter() {
                let key = (layer.name().to_string(), glyph.name().to_string());
                let (Some(original), Some(file)) =
                    (self.original_glifs.get(&key), self.glif_paths.get(&key))
                else {
                    continue;
                };
                let encoded = glyph.encode_xml().map_err(|error| error.to_string())?;
                // The staged file already holds `encoded`; write only when the original
                // bytes differ from it, as they do for a file another tool formatted.
                if let Some(bytes) = original.unchanged_bytes(&encoded)
                    && bytes != encoded.as_slice()
                {
                    let path = root.join(layer.path()).join(file);
                    fs::write(&path, bytes)
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                    restored = true;
                }
            }
        }
        Ok(restored)
    }

    fn validate_glif_paths(&self, font: &norad::Font) -> Result<(), String> {
        for ((layer_name, glyph_name), expected) in &self.glif_paths {
            let Some(layer) = font.layers.get(layer_name) else {
                continue;
            };
            let Some(actual) = layer.get_path(glyph_name) else {
                continue;
            };
            if actual != expected {
                return Err(format!(
                    "staged glyph {glyph_name:?} changed its path from {} to {}",
                    expected.display(),
                    actual.display()
                ));
            }
        }
        Ok(())
    }
}

/// Reserve a generated filename using the same collision rules on disk and in memory.
fn next_glif_filename(generated: &str, taken: &mut HashSet<String>) -> String {
    const EXTENSION: &str = ".glif";
    if taken.insert(generated.to_lowercase()) {
        return generated.to_owned();
    }
    let stem = generated.strip_suffix(EXTENSION).unwrap_or(generated);
    for counter in 1_usize.. {
        let suffix = format!("{counter:03}{EXTENSION}");
        let mut end = stem.len().min(255 - suffix.len());
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        let candidate = format!("{}{suffix}", &stem[..end]);
        if taken.insert(candidate.to_lowercase()) {
            return candidate;
        }
    }
    unreachable!("a finite set cannot exhaust GLIF filenames")
}

/// One fully decoded UFO source in a filesystem import plan.
#[derive(Debug)]
pub(crate) struct ImportedUfo {
    font: norad::Font,
    preserved: PreservedFiles,
}

impl ImportedUfo {
    pub(crate) fn into_source_input(self, path: PathBuf) -> SourceInput {
        let mut source = SourceInput::from_font(self.font, path);
        source.preserved_files = Arc::new(self.preserved);
        source
    }
}

/// A UFO or Designspace whose complete source set was validated before Project construction.
#[derive(Debug)]
pub(crate) enum ImportPlan {
    Ufo {
        path: PathBuf,
        source: Box<ImportedUfo>,
    },
    Designspace {
        document: Box<designspace::CheckedDesignspace>,
        revision: Revision,
        sources: BTreeMap<String, (PathBuf, ImportedUfo)>,
    },
}

impl ImportPlan {
    pub(crate) fn read(path: &Path) -> Result<Self, SourceError> {
        let _import = tracing::info_span!(
            "import_font",
            format = path.extension().and_then(|ext| ext.to_str())
        )
        .entered();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let _recovery =
            save_journal::Recovery::open(path).map_err(|reason| SourceError::open(path, reason))?;
        if path
            .extension()
            .is_some_and(|extension| extension == "designspace")
        {
            use sha2::{Digest as _, Sha256};

            let xml = fs::read_to_string(path).map_err(|error| SourceError::io(path, error))?;
            let document = designspace::parse_checked(&xml)
                .map_err(|error| SourceError::open(path, format!("{}: {error}", path.display())))?;
            let revision = Sha256::digest(xml.as_bytes()).into();
            let directory = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let root =
                fs::canonicalize(directory).map_err(|error| SourceError::io(directory, error))?;
            let mut masters = BTreeMap::new();
            for source in &document.document.sources {
                let filename = Path::new(&source.filename);
                validate_relative_path(filename, "Designspace source").map_err(|error| {
                    SourceError::open(path, format!("{}: {error}", path.display()))
                })?;
                let master = root.join(filename);
                let resolved =
                    fs::canonicalize(&master).map_err(|error| SourceError::io(&master, error))?;
                if resolved == root || !resolved.starts_with(&root) {
                    return Err(SourceError::open(
                        path,
                        format!(
                            "{}: Designspace source {} resolves outside the project directory",
                            path.display(),
                            filename.display()
                        ),
                    ));
                }
                if source.layer.is_none() {
                    masters.insert(source.filename.clone(), resolved);
                }
            }
            // Each master is its own UFO on disk, so the masters are read in parallel.
            let loaded: Vec<_> = std::thread::scope(|scope| {
                let workers: Vec<_> = masters
                    .into_iter()
                    .map(|(filename, source_path)| {
                        let worker = scope.spawn(move || {
                            let imported = load_ufo(&source_path)?;
                            Ok((source_path, imported))
                        });
                        (filename, worker)
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|(filename, worker)| {
                        let result = worker.join().unwrap_or_else(|_| {
                            Err(SourceError::open(
                                path,
                                format!("{filename}: reading the UFO stopped unexpectedly"),
                            ))
                        });
                        (filename, result)
                    })
                    .collect()
            });
            let mut sources = BTreeMap::new();
            for (filename, imported) in loaded {
                sources.insert(filename, imported?);
            }
            Ok(Self::Designspace {
                document: Box::new(document),
                revision,
                sources,
            })
        } else {
            Ok(Self::Ufo {
                path: path.to_path_buf(),
                source: Box::new(load_ufo(path)?),
            })
        }
    }
}

pub(crate) fn load_ufo(path: &Path) -> Result<ImportedUfo, SourceError> {
    use norad::error::FontLoadError;
    let before = inventory(path).map_err(|reason| SourceError::open(path, reason))?;
    let font = norad::Font::load(path).map_err(|error| match error {
        FontLoadError::AccessUfoDir(source) => SourceError::io(path, source),
        FontLoadError::FeatureFile(source) => SourceError::io(&path.join("features.fea"), source),
        other => SourceError::open(path, format!("{}: {other}", path.display())),
    })?;
    let preserved =
        capture_preserved_files(path, &font).map_err(|reason| SourceError::open(path, reason))?;
    if before != *preserved.file_revisions {
        return Err(SourceError::open(
            path,
            format!("{}: UFO changed on disk while opening", path.display()),
        ));
    }
    Ok(ImportedUfo { font, preserved })
}

pub(crate) fn validate_ufo_tree(root: &Path) -> Result<(), String> {
    revisions::walk_ufo(root, |_| Ok(()))
}

/// A replacement for an existing glyph file in a validated UFO layer.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::font) struct GlifExport {
    source: PathBuf,
    file: PathBuf,
    glyph: String,
    previous: [u8; 32],
    bytes: Vec<u8>,
}

/// Publish existing GLIFs as one native journaled save.
///
/// Returns false when the filesystem requires a complete UFO directory exchange.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::font) fn publish_glifs(
    document: &Path,
    edits: &[GlifExport],
) -> Result<bool, String> {
    save_journal::Recovery::open(document)?.publish_glifs(edits)
}

/// One source ready to be serialized without consulting live Project state.
#[derive(Debug)]
pub(crate) struct SourceExport {
    pub(crate) destination: PathBuf,
    pub(crate) font: norad::Font,
    pub(crate) preserved: Arc<PreservedFiles>,
}

/// One non-UFO file that must publish atomically with a Save As copy.
#[derive(Debug)]
pub(crate) struct FileExport {
    pub(crate) destination: PathBuf,
    pub(crate) bytes: Vec<u8>,
}

/// The exact bytes staged for publication, captured before the save lock is released.
#[derive(Debug, Default)]
pub(crate) struct SavedFiles {
    pub(in crate::font) sources: BTreeMap<PathBuf, Arc<PreservedFiles>>,
    pub(in crate::font) designspace: Option<Revision>,
}

/// A complete immutable save plan for all UFOs and optional Designspace metadata.
#[derive(Debug)]
pub(crate) struct ExportPlan {
    sources: Vec<SourceExport>,
    designspace: Option<(PathBuf, designspace::CheckedDesignspace)>,
    files: Vec<FileExport>,
    replace_existing: bool,
    expected: Revisions,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    recovery_path: Option<PathBuf>,
}

impl ExportPlan {
    pub(crate) fn new(
        sources: Vec<SourceExport>,
        designspace: Option<(PathBuf, designspace::CheckedDesignspace)>,
    ) -> Result<Self, String> {
        // A save of a family whose masters are unchanged writes only its designspace.
        if sources.is_empty() && designspace.is_none() {
            return Err("a filesystem export needs at least one UFO source".into());
        }
        let plan = Self {
            expected: Revisions::new(),
            sources,
            designspace,
            files: Vec::new(),
            replace_existing: true,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            recovery_path: None,
        };
        plan.validate_destinations()?;
        Ok(plan)
    }

    /// Match all replacements to the opened inventory or a specifically reviewed revision.
    pub(in crate::font) fn guard_replacements(
        mut self,
        designspace_revision: Option<Revision>,
        reviewed: Option<Revisions>,
    ) -> Result<Self, String> {
        if let Some(reviewed) = reviewed {
            self.expected = reviewed;
        } else {
            for source in &self.sources {
                let files = &source.preserved.file_revisions;
                self.expected.insert(
                    source.destination.clone(),
                    (!files.is_empty()).then(|| tree_revision(files)),
                );
            }
            if let Some((path, _)) = &self.designspace {
                self.expected.insert(path.clone(), designspace_revision);
            }
        }
        for path in self.destinations() {
            if !self.expected.contains_key(path) {
                return Err(format!(
                    "{}: save destination was not reviewed",
                    path.display()
                ));
            }
        }
        Ok(self)
    }

    /// Make a replacement of a saved Designspace and its UFOs recoverable.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn with_recovery(mut self, designspace: &Path) -> Self {
        self.recovery_path = Some(designspace.to_path_buf());
        self
    }

    /// Add ordinary files that must stage and publish with the font sources.
    pub(crate) fn with_files(mut self, files: Vec<FileExport>) -> Result<Self, String> {
        self.files = files;
        self.validate_destinations()?;
        Ok(self)
    }

    /// Require every destination to remain absent through publication.
    pub(crate) fn require_new_destinations(mut self) -> Result<Self, String> {
        for destination in self.destinations() {
            if path_entry_exists(destination)? {
                return Err(format!(
                    "filesystem export destination already exists: {}",
                    destination.display()
                ));
            }
        }
        self.replace_existing = false;
        Ok(self)
    }

    fn destinations(&self) -> Vec<&Path> {
        let mut destinations = self
            .sources
            .iter()
            .map(|source| source.destination.as_path())
            .collect::<Vec<_>>();
        if let Some((path, _)) = &self.designspace {
            destinations.push(path);
        }
        destinations.extend(self.files.iter().map(|file| file.destination.as_path()));
        destinations
    }

    fn validate_destinations(&self) -> Result<(), String> {
        if let Some((_, document)) = &self.designspace {
            for source in &document.document.sources {
                validate_relative_path(Path::new(&source.filename), "Designspace source")?;
            }
        }
        let destinations = self.destinations();
        let mut destination_keys: Vec<PathBuf> = Vec::with_capacity(destinations.len());
        for destination in destinations {
            if destination.as_os_str().is_empty() {
                return Err("a filesystem export destination cannot be empty".into());
            }
            let key = destination_key(destination)?;
            if destination_keys
                .iter()
                .any(|previous| paths_overlap(previous, &key))
            {
                return Err(format!(
                    "filesystem export destinations overlap at {}",
                    destination.display()
                ));
            }
            destination_keys.push(key);
        }
        Ok(())
    }

    pub(crate) fn execute(self) -> Result<SavedFiles, String> {
        let _export = tracing::info_span!(
            "publish_font",
            sources = self.sources.len(),
            designspace = self.designspace.is_some()
        )
        .entered();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let recovery = if self.replace_existing {
            self.recovery_path
                .as_deref()
                .or_else(|| match self.sources.as_slice() {
                    [source] if self.designspace.is_none() && self.files.is_empty() => {
                        Some(source.destination.as_path())
                    }
                    _ => None,
                })
                .map(save_journal::Recovery::for_save)
                .transpose()?
        } else {
            None
        };
        // Each source is staged in its own directory, so the sources are staged in parallel.
        // A `StagedArtifact` removes its directory when dropped, which also cleans up after
        // a failure in another source.
        let source_count = self.sources.len();
        let stages = self
            .sources
            .iter()
            .map(|source| fresh_sibling(&source.destination, "stage"))
            .collect::<Result<Vec<_>, _>>()?;
        let results: Vec<_> = std::thread::scope(|scope| {
            let workers: Vec<_> = self
                .sources
                .into_iter()
                .zip(stages)
                .map(|(mut source, stage)| {
                    // A norad font is moved to its worker; it cannot be shared between threads.
                    scope.spawn(move || {
                        let result = stage_ufo(&mut source, &stage);
                        let artifact = StagedArtifact {
                            destination: source.destination,
                            stage,
                            created_parents: Vec::new(),
                            retained: false,
                        };
                        (artifact, result.map(|()| source.preserved))
                    })
                })
                .collect();
            workers
                .into_iter()
                .filter_map(|worker| worker.join().ok())
                .collect()
        });
        let mut staged = Vec::with_capacity(results.len());
        let mut saved = SavedFiles::default();
        for (artifact, result) in results {
            saved.sources.insert(artifact.destination.clone(), result?);
            staged.push(artifact);
        }
        if staged.len() != source_count {
            return Err("staging a UFO source stopped unexpectedly".into());
        }
        if let Some((destination, document)) = self.designspace {
            let stage = fresh_sibling(&destination, "stage")?;
            if let Some(parent) = stage.parent().filter(|path| !path.as_os_str().is_empty()) {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("{}: {error}", parent.display()))?;
            }
            let xml = document.to_xml()?;
            if let Err(error) = fs::write(&stage, &xml) {
                remove_any(&stage);
                return Err(format!("{}: {error}", destination.display()));
            }
            let staged_document = match fs::read_to_string(&stage)
                .map_err(|error| error.to_string())
                .and_then(|xml| designspace::parse_checked(&xml))
            {
                Ok(document) => document,
                Err(error) => {
                    remove_any(&stage);
                    return Err(format!("staged {}: {error}", destination.display()));
                }
            };
            if staged_document != document {
                remove_any(&stage);
                return Err(format!(
                    "staged {} changed supported Designspace data",
                    destination.display()
                ));
            }
            let artifact = StagedArtifact {
                destination,
                stage,
                created_parents: Vec::new(),
                retained: false,
            };
            saved.designspace = Some(file_revision(&artifact.stage)?);
            sync_file(&artifact.stage)?;
            sync_directory(parent_directory(&artifact.stage))?;
            staged.push(artifact);
        }
        for file in self.files {
            let stage = fresh_sibling(&file.destination, "stage")?;
            let artifact = StagedArtifact {
                destination: file.destination,
                created_parents: create_parent_directories(&stage)?,
                stage,
                retained: false,
            };
            fs::write(&artifact.stage, &file.bytes)
                .map_err(|error| format!("{}: {error}", artifact.destination.display()))?;
            let staged_bytes = fs::read(&artifact.stage)
                .map_err(|error| format!("staged {}: {error}", artifact.destination.display()))?;
            if staged_bytes != file.bytes {
                return Err(format!(
                    "staged {} changed file data",
                    artifact.destination.display()
                ));
            }
            sync_file(&artifact.stage)?;
            sync_directory(parent_directory(&artifact.stage))?;
            staged.push(artifact);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(recovery) = &recovery {
            recovery.publish(staged, &self.expected)?;
            return Ok(saved);
        }
        publish(staged, self.replace_existing, &self.expected)?;
        Ok(saved)
    }
}

/// Owns the lifetime of a converted foreign-format UFO working copy in the managed cache.
///
/// Dropping the last clone cleans up the working copy unless [`Self::retain`] was called (for
/// example after a failed foreign write-back, where the saved UFO working copy must remain on
/// disk for recovery).
#[derive(Debug)]
pub(crate) struct WorkingCopyLease {
    directory: PathBuf,
    retained: AtomicBool,
}

impl WorkingCopyLease {
    fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            retained: AtomicBool::new(false),
        }
    }

    /// Keep the cached working copy on disk after drop so the user can recover unsynced edits.
    pub(crate) fn retain(&self) {
        self.retained.store(true, Ordering::Release);
    }

    /// Allow the cached working copy to be cleaned up on drop after a successful write-back.
    pub(crate) fn release(&self) {
        self.retained.store(false, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }
}

impl Drop for WorkingCopyLease {
    fn drop(&mut self) {
        if self.retained.load(Ordering::Acquire) {
            return;
        }
        let _ = fs::remove_dir_all(&self.directory);
        if let Some(bucket) = self.directory.parent() {
            let _ = fs::remove_dir(bucket);
        }
    }
}

/// The entry point and cache lease of a published foreign-format UFO working copy.
#[derive(Debug)]
pub(crate) struct PublishedImport {
    pub(crate) open_path: PathBuf,
    pub(crate) lease: WorkingCopyLease,
}

fn verify_owned_cache_dir(path: &Path) -> Result<(), String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !metadata.is_dir() {
        return Err(format!(
            "working copy cache {} must be a real directory, not a symbolic link or file",
            path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(format!(
                "working copy cache {} must be owned by the current user",
                path.display()
            ));
        }
        if metadata.mode() & 0o077 != 0 {
            return Err(format!(
                "working copy cache {} must be private to the current user",
                path.display()
            ));
        }
    }
    Ok(())
}

fn ensure_private_cache_dir(path: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    match crate::helper_process::create_private_directory(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("{}: {error}", path.display())),
    }
    verify_owned_cache_dir(path)?;
    Ok(path.to_path_buf())
}

fn user_working_copy_cache_root() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|value| !value.is_empty()) {
            return Some(PathBuf::from(xdg).join("runebender").join("working-copies"));
        }
        let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
        let base = if cfg!(target_os = "macos") {
            PathBuf::from(home).join("Library/Caches")
        } else {
            PathBuf::from(home).join(".cache")
        };
        Some(base.join("runebender").join("working-copies"))
    }
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
            return Some(
                PathBuf::from(local)
                    .join("runebender")
                    .join("working-copies"),
            );
        }
        let profile = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty())?;
        Some(
            PathBuf::from(profile)
                .join("AppData")
                .join("Local")
                .join("runebender")
                .join("working-copies"),
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

fn temp_working_copy_cache_root() -> PathBuf {
    #[cfg(unix)]
    {
        let uid = rustix::process::geteuid().as_raw();
        std::env::temp_dir().join(format!("runebender-working-copies-{uid}"))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("runebender-working-copies")
    }
}

fn working_copy_cache_root() -> Result<PathBuf, String> {
    if let Some(override_dir) =
        std::env::var_os("RUNEBENDER_WORKING_COPY_DIR").filter(|value| !value.is_empty())
    {
        return ensure_private_cache_dir(&PathBuf::from(override_dir));
    }
    if let Some(user_dir) = user_working_copy_cache_root()
        && let Ok(ready) = ensure_private_cache_dir(&user_dir)
    {
        return Ok(ready);
    }
    ensure_private_cache_dir(&temp_working_copy_cache_root())
}

fn working_copy_bucket_name(source: &Path, stem: &str) -> String {
    let key_path = source
        .canonicalize()
        .or_else(|_| std::path::absolute(source))
        .unwrap_or_else(|_| source.to_path_buf());
    let digest = Sha256::digest(key_path.as_os_str().as_encoded_bytes());
    let mut hash_hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hash_hex, "{byte:02x}");
    }
    let clean_stem: String = stem
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let clean_stem = clean_stem.trim_matches('_');
    let label = if clean_stem.is_empty() {
        "font"
    } else {
        clean_stem
    };
    format!("{label}-{hash_hex}")
}

/// Stage, validate and publish one converted Glyphs or Fontra file set into a managed cache
/// directory without creating sibling files beside the original source.
///
/// Conversion warnings do not stop publication; the caller reports them.
pub(crate) fn publish_converted_import(
    source: &Path,
    result: ConversionResult,
) -> Result<PublishedImport, String> {
    let stem = source
        .file_stem()
        .filter(|stem| !stem.is_empty())
        .ok_or_else(|| format!("invalid import source path {}", source.display()))?
        .to_string_lossy();
    let cache_root = working_copy_cache_root()?;
    let bucket =
        ensure_private_cache_dir(&cache_root.join(working_copy_bucket_name(source, &stem)))?;
    let preferred = bucket.join("ufo");
    let destination = unused_import_destination(&preferred)?;
    let stage = fresh_sibling(&destination, "import")?;
    let staged = StagedArtifact {
        destination: destination.clone(),
        stage,
        created_parents: Vec::new(),
        retained: false,
    };
    let open_relative = stage_generated_files(&staged.stage, result)?;
    ImportPlan::read(&staged.stage.join(&open_relative))
        .map_err(|error| format!("staged conversion is invalid: {error}"))?;
    if path_entry_exists(&staged.destination)? {
        return Err(format!(
            "generated import destination appeared while staging: {}",
            staged.destination.display()
        ));
    }
    move_to_vacant_path(&staged.stage, &staged.destination).map_err(|error| {
        format!(
            "could not publish generated import {}: {error}",
            staged.destination.display()
        )
    })?;
    let open_path = staged.destination.join(open_relative);
    Ok(PublishedImport {
        open_path,
        lease: WorkingCopyLease::new(destination),
    })
}

/// Choose a sibling destination for an imported source without replacing an existing path.
pub(crate) fn unused_import_destination(preferred: &Path) -> Result<PathBuf, String> {
    if !path_entry_exists(preferred)? {
        return Ok(preferred.to_path_buf());
    }
    let parent = preferred.parent().unwrap_or(Path::new("."));
    let stem = preferred
        .file_stem()
        .filter(|stem| !stem.is_empty())
        .ok_or_else(|| format!("invalid import destination {}", preferred.display()))?
        .to_string_lossy();
    let extension = preferred
        .extension()
        .map(|extension| extension.to_os_string());
    for index in 1..=1_024 {
        let mut name = OsString::from(format!("{stem}-import-{index}"));
        if let Some(extension) = &extension {
            name.push(".");
            name.push(extension);
        }
        let candidate = parent.join(name);
        if !path_entry_exists(&candidate)? {
            return Ok(candidate);
        }
    }
    Err(format!(
        "could not choose an unused import destination beside {}",
        preferred.display()
    ))
}

fn stage_generated_files(root: &Path, result: ConversionResult) -> Result<PathBuf, String> {
    fs::create_dir_all(root).map_err(|error| format!("{}: {error}", root.display()))?;
    let mut paths = HashSet::new();
    let mut designspaces = Vec::new();
    let mut ufo_roots = Vec::new();
    for file in result.files {
        let relative = PathBuf::from(file.path);
        validate_relative_path(&relative, "generated import")?;
        if !paths.insert(relative.clone()) {
            return Err(format!(
                "generated import contains duplicate path {}",
                relative.display()
            ));
        }
        if relative
            .extension()
            .is_some_and(|extension| extension == "designspace")
        {
            designspaces.push(relative.clone());
        } else if relative
            .file_name()
            .is_some_and(|name| name == "fontinfo.plist")
            && relative
                .parent()
                .and_then(Path::extension)
                .is_some_and(|extension| extension == "ufo")
        {
            ufo_roots.push(relative.parent().unwrap().to_path_buf());
        }
        let destination = root.join(&relative);
        let parent = destination
            .parent()
            .ok_or_else(|| format!("invalid generated path {}", relative.display()))?;
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        fs::write(&destination, file.text)
            .map_err(|error| format!("{}: {error}", destination.display()))?;
    }
    match (designspaces.as_slice(), ufo_roots.as_slice()) {
        ([designspace], [_first, ..]) => Ok(designspace.clone()),
        ([], [ufo]) => Ok(ufo.clone()),
        ([], []) => Err("conversion produced no UFO".into()),
        ([], _) => Err("conversion produced multiple UFOs without a Designspace".into()),
        ([_], []) => Err("conversion produced a Designspace without a UFO".into()),
        (_, _) => Err("conversion produced multiple Designspace files".into()),
    }
}

fn stage_ufo(source: &mut SourceExport, stage: &Path) -> Result<(), String> {
    if let Some(parent) = stage.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    source
        .font
        .save(stage)
        .map_err(|error| format!("{}: {error}", source.destination.display()))?;
    plist::to_file_xml(stage.join("metainfo.plist"), &source.font.meta)
        .map_err(|error| format!("{}: {error}", source.destination.display()))?;

    // Norad writes LF for CRLF. This worker owns the export copy used for verification.
    if source.font.features.contains("\r\n") {
        source.font.features = source.font.features.replace("\r\n", "\n");
    }
    let actual = norad::Font::load(stage)
        .map_err(|error| format!("staged {}: {error}", source.destination.display()))?;
    if actual != source.font {
        return Err(format!(
            "staged {} changed supported UFO data",
            source.destination.display()
        ));
    }
    let moved = source.preserved.restore_glif_paths(stage, &source.font)?;
    let restored = source
        .preserved
        .restore_unchanged_glifs(stage, &source.font)?;
    source.preserved.write_into(stage)?;
    // The staged UFO was read back and compared above. Read it again only when a file
    // changed after that check.
    let final_font = if moved || restored || !source.preserved.files.is_empty() {
        norad::Font::load(stage)
            .map_err(|error| format!("staged {}: {error}", source.destination.display()))?
    } else {
        actual
    };
    source.preserved.validate_glif_paths(&final_font)?;
    // Capture the bytes under our control before publication releases the project lock.
    let preserved = Arc::make_mut(&mut source.preserved);
    preserved.file_revisions = Arc::new(inventory(stage)?);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        preserved.native_ufo3 = true;
        for layer in final_font.layers.iter() {
            for glyph in layer.iter() {
                let file = layer
                    .get_path(glyph.name().as_str())
                    .ok_or("missing GLIF path")?;
                preserved.glif_paths.insert(
                    (layer.name().to_string(), glyph.name().to_string()),
                    file.to_owned(),
                );
            }
        }
    }
    sync_tree(stage)?;
    sync_directory(parent_directory(stage))
}

#[derive(Debug)]
struct StagedArtifact {
    destination: PathBuf,
    stage: PathBuf,
    created_parents: Vec<PathBuf>,
    retained: bool,
}

impl Drop for StagedArtifact {
    fn drop(&mut self) {
        if self.retained {
            return;
        }
        remove_any(&self.stage);
        for directory in self.created_parents.iter().rev() {
            let _ = fs::remove_dir(directory);
        }
    }
}

#[derive(Debug)]
struct PublishedArtifact {
    destination: PathBuf,
    backup: Option<PathBuf>,
}

fn publish(
    staged: Vec<StagedArtifact>,
    replace_existing: bool,
    expected: &Revisions,
) -> Result<(), String> {
    if replace_existing {
        for artifact in &staged {
            let previous = expected
                .get(&artifact.destination)
                .ok_or("missing save revision")?;
            check_revision(&artifact.destination, *previous)?;
        }
    }
    let mut published = Vec::with_capacity(staged.len());
    for artifact in &staged {
        match publish_one(artifact, replace_existing, expected) {
            Ok(replacement) => {
                published.push(replacement);
                if let Err(error) = sync_directory(parent_directory(&artifact.destination)) {
                    rollback(&published);
                    cleanup_staged(&staged);
                    return Err(error);
                }
            }
            Err(error) => {
                rollback(&published);
                cleanup_staged(&staged);
                return Err(error);
            }
        }
    }
    for artifact in &published {
        if let Some(backup) = &artifact.backup {
            remove_any(backup);
            sync_directory(parent_directory(backup))?;
        }
    }
    Ok(())
}

/// Keep the displaced source until all the other members of the family have been published.
fn publish_one(
    artifact: &StagedArtifact,
    replace_existing: bool,
    expected: &Revisions,
) -> Result<PublishedArtifact, String> {
    let destination = &artifact.destination;
    let backup = if path_entry_exists(destination)? {
        if !replace_existing {
            return Err(format!(
                "filesystem export destination appeared during staging: {}",
                destination.display()
            ));
        }
        let backup = fresh_sibling(destination, "backup")?;
        move_to_vacant_path(destination, &backup).map_err(|error| {
            format!(
                "could not stage existing {} for replacement: {error}",
                destination.display()
            )
        })?;
        Some(backup)
    } else {
        None
    };

    // Verify the displaced bytes before committing or deleting the backup.
    let verify = || {
        if replace_existing {
            check_revision(
                backup.as_deref().unwrap_or(destination),
                expected[destination],
            )?;
        }
        move_to_vacant_path(&artifact.stage, destination)
    };
    if let Err(error) = verify() {
        if let Some(backup) = &backup {
            move_to_vacant_path(backup, destination).map_err(|restore| {
                format!(
                    "could not publish {}: {error}. Restoring {} failed: {restore}",
                    destination.display(),
                    backup.display()
                )
            })?;
        }
        return Err(format!(
            "could not publish {}: {error}",
            destination.display()
        ));
    }
    Ok(PublishedArtifact {
        destination: destination.clone(),
        backup,
    })
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn sync_file(path: &Path) -> Result<(), String> {
    // Windows requires write access to flush staged files. Unix also syncs directories here.
    fs::OpenOptions::new()
        .read(true)
        .write(cfg!(windows))
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| format!("could not sync {}: {error}", path.display()))
}

fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    return sync_file(path);
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn designspace_master_filenames(path: &Path) -> Result<Vec<String>, String> {
    norad::designspace::DesignSpaceDocument::load(path)
        .map(|document| {
            document
                .sources
                .into_iter()
                .filter(|source| source.layer.is_none())
                .map(|source| source.filename)
                .collect()
        })
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn sync_tree(root: &Path) -> Result<(), String> {
    for entry in fs::read_dir(root).map_err(|error| format!("{}: {error}", root.display()))? {
        let entry = entry.map_err(|error| format!("{}: {error}", root.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if kind.is_dir() {
            sync_tree(&path)?;
        } else if kind.is_file() {
            sync_file(&path)?;
        } else {
            return Err(format!("unexpected staging entry {}", path.display()));
        }
    }
    sync_directory(root)
}

/// Rename a file or directory only when the target does not exist.
pub(crate) fn move_to_vacant_path(from: &Path, to: &Path) -> Result<(), String> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
            .map_err(|error| format!("{} to {}: {error}", from.display(), to.display()))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        if path_entry_exists(to)? {
            return Err(format!("{} already exists", to.display()));
        }
        // The standard library lacks a portable atomic no-replace rename.
        fs::rename(from, to)
            .map_err(|error| format!("{} to {}: {error}", from.display(), to.display()))
    }
}

fn cleanup_staged(staged: &[StagedArtifact]) {
    for artifact in staged {
        remove_any(&artifact.stage);
    }
    let mut directories = staged
        .iter()
        .flat_map(|artifact| artifact.created_parents.iter().cloned())
        .collect::<Vec<_>>();
    directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    directories.dedup();
    for directory in directories {
        let _ = fs::remove_dir(directory);
    }
}

fn rollback(published: &[PublishedArtifact]) {
    for artifact in published.iter().rev() {
        remove_any(&artifact.destination);
        if let Some(backup) = &artifact.backup {
            let _ = fs::rename(backup, &artifact.destination);
        }
    }
}

fn create_parent_directories(path: &Path) -> Result<Vec<PathBuf>, String> {
    let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) else {
        return Ok(Vec::new());
    };
    let mut missing = Vec::new();
    let mut current = parent;
    while !path_entry_exists(current)? {
        missing.push(current.to_path_buf());
        current = current
            .parent()
            .ok_or_else(|| format!("invalid filesystem destination {}", path.display()))?;
    }
    let mut created = Vec::new();
    for directory in missing.into_iter().rev() {
        if let Err(error) = fs::create_dir(&directory) {
            for created in created.iter().rev() {
                let _ = fs::remove_dir(created);
            }
            return Err(format!("{}: {error}", directory.display()));
        }
        created.push(directory);
    }
    Ok(created)
}

pub(crate) fn fresh_sibling(path: &Path, purpose: &str) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| format!("invalid filesystem destination {}", path.display()))?
        .to_string_lossy();
    for _ in 0..1_024 {
        let candidate = parent.join(format!(
            ".{name}.runebender-{purpose}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        if !path_entry_exists(&candidate)? {
            return Ok(candidate);
        }
    }
    Err(format!(
        "could not reserve a temporary path beside {}",
        path.display()
    ))
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left == right || left.starts_with(right) || right.starts_with(left)
}

pub(crate) fn path_entry_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub(super) fn destination_key(path: &Path) -> Result<PathBuf, String> {
    let mut key = if path.is_absolute() {
        PathBuf::new()
    } else {
        let current =
            std::env::current_dir().map_err(|error| format!("current directory: {error}"))?;
        fs::canonicalize(&current).map_err(|error| format!("{}: {error}", current.display()))?
    };
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => key.push(prefix.as_os_str()),
            Component::RootDir => key.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                key.pop();
            }
            Component::Normal(part) => {
                let candidate = key.join(part);
                match fs::symlink_metadata(&candidate) {
                    Ok(_) => {
                        key = fs::canonicalize(&candidate)
                            .map_err(|error| format!("{}: {error}", candidate.display()))?;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        key = candidate;
                    }
                    Err(error) => return Err(format!("{}: {error}", candidate.display())),
                }
            }
        }
    }
    Ok(key)
}

fn remove_any(path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if metadata.file_type().is_dir() {
        let _ = fs::remove_dir_all(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

fn capture_preserved_files(root: &Path, font: &norad::Font) -> Result<PreservedFiles, String> {
    let managed = managed_ufo_files(font);
    let mut files = BTreeMap::new();
    let mut remaining = MAX_PRESERVED_UFO_BYTES;
    collect_preserved(root, root, &managed, &mut files, &mut remaining)?;
    let mut glif_paths = BTreeMap::new();
    let mut original_glifs = BTreeMap::new();
    let mut file_revisions = Inventory::new();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let native_ufo3 = plist::from_file::<_, norad::MetaInfo>(root.join("metainfo.plist"))
        .is_ok_and(|meta| meta.format_version == norad::FormatVersion::V3);
    read_glifs(root, font, |layer, glyph, file, bytes| {
        use sha2::{Digest as _, Sha256};

        file_revisions.insert(layer.path().join(file), Sha256::digest(&bytes).into());
        let key = (layer.name().to_string(), glyph.name().to_string());
        if let Some(original) = OriginalGlif::capture(bytes, glyph)? {
            original_glifs.insert(key.clone(), original);
        }
        glif_paths.insert(key, file.to_owned());
        Ok(())
    })?;
    revisions::walk_ufo(root, |path| {
        let relative = path.strip_prefix(root).expect("walk stays under its root");
        if !file_revisions.contains_key(relative) {
            file_revisions.insert(relative.to_owned(), file_revision(path)?);
        }
        Ok(())
    })?;
    Ok(PreservedFiles {
        files,
        glif_paths,
        original_glifs,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        native_ufo3,
        file_revisions: Arc::new(file_revisions),
    })
}

fn read_glifs(
    root: &Path,
    font: &norad::Font,
    mut visit: impl FnMut(&norad::Layer, &norad::Glyph, &Path, Vec<u8>) -> Result<(), String>,
) -> Result<(), String> {
    for layer in font.layers.iter() {
        for glyph in layer.iter() {
            let file = layer
                .get_path(glyph.name().as_str())
                .ok_or("missing GLIF path")?;
            let path = root.join(layer.path()).join(file);
            let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            visit(layer, glyph, file, bytes)?;
        }
    }
    Ok(())
}

fn validate_relative_file(path: &Path) -> Result<(), String> {
    validate_relative_path(path, "preserved GLIF")
}

pub(crate) fn validate_relative_path(path: &Path, label: &str) -> Result<(), String> {
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!("unsafe {label} path {}", path.display()));
    }
    Ok(())
}

fn collect_preserved(
    root: &Path,
    directory: &Path,
    managed: &HashSet<PathBuf>,
    preserved: &mut BTreeMap<PathBuf, Vec<u8>>,
    remaining: &mut u64,
) -> Result<(), String> {
    let entries =
        fs::read_dir(directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("{}: {error}", directory.display()))?;
        let name = entry.file_name();
        if is_save_scratch(&name.to_string_lossy()) {
            continue;
        }
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .map_err(|error| format!("{}: {error}", path.display()))?
            .to_path_buf();
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "unsupported UFO symlink payload: {}",
                relative.display()
            ));
        }
        if metadata.is_dir() {
            collect_preserved(root, &path, managed, preserved, remaining)?;
        } else if metadata.is_file()
            && !managed.contains(&relative)
            && !relative.starts_with("data")
            && !relative.starts_with("images")
        {
            let limit = MAX_PRESERVED_FILE_BYTES.min(*remaining);
            let limit_error = || {
                let scope = if *remaining < MAX_PRESERVED_FILE_BYTES {
                    "128 MiB total preserved-file"
                } else {
                    "32 MiB per preserved file"
                };
                format!("{} exceeds the {scope} limit", relative.display())
            };
            if metadata.len() > limit {
                return Err(limit_error());
            }
            let mut bytes = Vec::new();
            let read = |error| format!("{}: {error}", path.display());
            open_preserved_file(&path)
                .map_err(read)?
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(read)?;
            let length = bytes.len() as u64;
            if length > limit {
                return Err(limit_error());
            }
            *remaining -= length;
            preserved.insert(relative, bytes);
        } else if !metadata.is_file() {
            return Err(format!(
                "unsupported UFO filesystem payload: {}",
                relative.display()
            ));
        }
    }
    Ok(())
}

// Match fresh_sibling's reserved names without discarding unrelated hidden payloads.
fn is_save_scratch(name: &str) -> bool {
    let Some(hidden) = name.strip_prefix('.') else {
        return false;
    };
    [".runebender-stage-", ".runebender-exchange-probe-"]
        .iter()
        .any(|marker| {
            name.starts_with(marker)
                || hidden.rsplit_once(marker).is_some_and(|(target, suffix)| {
                    !target.is_empty() && is_save_scratch_suffix(suffix)
                })
        })
}

fn is_save_scratch_suffix(suffix: &str) -> bool {
    suffix.split_once('-').is_some_and(|(process, counter)| {
        process.parse::<u32>().is_ok() && counter.parse::<u64>().is_ok()
    })
}

fn open_preserved_file(path: &Path) -> std::io::Result<fs::File> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        fs::File::from(open(path, flags, Mode::empty())?)
    };
    #[cfg(not(unix))]
    let file = fs::File::open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "expected a regular UFO payload file",
        ))
    }
}

fn managed_ufo_files(font: &norad::Font) -> HashSet<PathBuf> {
    let mut managed = [
        "metainfo.plist",
        "fontinfo.plist",
        "lib.plist",
        "groups.plist",
        "kerning.plist",
        "features.fea",
        "layercontents.plist",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect::<HashSet<_>>();
    for layer in font.layers.iter() {
        managed.insert(layer.path().join("contents.plist"));
        managed.insert(layer.path().join("layerinfo.plist"));
        managed.extend(
            layer
                .iter()
                .filter_map(|glyph| layer.get_path(glyph.name().as_str()))
                .map(|path| layer.path().join(path)),
        );
    }
    managed
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::font::project::{DocumentEditOutcome, Project};
    use crate::font::variable::SourceId;
    use crate::formats::glyphs_import::{ConversionResult, ConvertedFile};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "runebender-filesystem-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn open_rejects_oversized_preserved_payloads() {
        let scratch = Scratch::new("preserved-limits");
        let ufo = scratch.0.join("Fixture.ufo");
        write_ufo(&ufo, "Regular", false);
        let payload = ufo.join("oversized.bin");
        fs::File::create(payload)
            .unwrap()
            .set_len(MAX_PRESERVED_FILE_BYTES + 1)
            .unwrap();
        let error = ImportPlan::read(&ufo).unwrap_err().to_string();
        assert!(
            error.contains("oversized.bin") && error.contains("32 MiB"),
            "{error}"
        );
    }

    #[test]
    fn metadata_save_refuses_another_writer_and_binds_overwrite_to_reviewed_bytes() {
        let scratch = Scratch::new("stale-writer");
        let ufo = scratch.0.join("Regular.ufo");
        write_ufo(&ufo, "Regular", false);
        let mut first = Project::load(&ufo).unwrap();
        let mut second = Project::load(&ufo).unwrap();
        assert!(second.set_feature_text("# local edit".into()));
        let layer = first.document_source(SourceId(0)).unwrap().default_layer();
        let mut edit_width = |width| {
            first
                .edit_document_layer("A", &layer, |draft| {
                    draft.set_width(width)?;
                    Ok(())
                })
                .unwrap();
            first.save().unwrap();
        };
        edit_width(777.0);
        let glyph = ufo.join("glyphs/A.custom-name.glif");
        for _ in 0..2 {
            let error = second.save().unwrap_err().to_string();
            assert!(error.contains("changed on disk"), "{error}");
            assert!(second.is_modified());
            assert_eq!(norad::Glyph::load(&glyph).unwrap().width, 777.0);
            assert!(!ufo.join("features.fea").exists());
        }
        let reviewed = second.review_disk_changes().unwrap();
        edit_width(778.0);
        let error = second
            .save_overwriting_disk_changes(reviewed)
            .unwrap_err()
            .to_string();
        assert!(error.contains("changed on disk"), "{error}");
        assert_eq!(norad::Glyph::load(&glyph).unwrap().width, 778.0);

        let reviewed = second.review_disk_changes().unwrap();
        second.save_overwriting_disk_changes(reviewed).unwrap();
        assert_eq!(norad::Glyph::load(&glyph).unwrap().width, 500.0);
        assert!(second.set_feature_text("# another edit".into()));
        second.save().unwrap();
        assert_eq!(
            fs::read_to_string(ufo.join("features.fea")).unwrap(),
            "# another edit"
        );
    }

    #[test]
    fn full_save_guards_created_removed_and_same_size_changed_files() {
        let scratch = Scratch::new("stale-payload");
        let ufo = scratch.0.join("Regular.ufo");
        write_ufo(&ufo, "Regular", true);
        let mut project = Project::load(&ufo).unwrap();
        project.mark_sources_unsaved();
        for (file, replacement) in [
            ("vendor/added", Some(&b"added"[..])),
            ("vendor/opaque.bin", None),
            ("data/private/payload.bin", Some(&b"abcd"[..])),
            ("fontinfo.plist", None),
        ] {
            let path = ufo.join(file);
            let original = fs::read(&path).ok();
            if let Some(bytes) = replacement {
                fs::write(&path, bytes).unwrap();
            } else {
                fs::remove_file(&path).unwrap();
            }
            let error = project.save().unwrap_err().to_string();
            assert!(error.contains("changed on disk"), "{file}: {error}");
            assert_eq!(fs::read(&path).ok().as_deref(), replacement);
            if let Some(bytes) = original {
                fs::write(&path, bytes).unwrap();
            } else {
                fs::remove_file(&path).unwrap();
            }
        }
        project.save().unwrap();
        assert!(!project.is_modified());
    }

    #[test]
    fn designspace_only_save_checks_the_opened_xml_and_refreshes_after_retry() {
        let scratch = Scratch::new("stale-xml");
        let path = scratch.0.join("Family.designspace");
        write_ufo(&scratch.0.join("Regular.ufo"), "Regular", false);
        write_single_source_designspace(&path, "Regular.ufo");
        let mut project = Project::load(&path).unwrap();
        let original = fs::read_to_string(&path).unwrap();
        let external = original.replace("stylename=\"Regular\"", "stylename=\"Changed\"");
        assert_ne!(original, external);
        fs::write(&path, &external).unwrap();
        project.ds_dirty = true;
        let error = project.save().unwrap_err().to_string();
        assert!(error.contains("changed on disk"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), external);
        fs::write(&path, original).unwrap();
        project.save().unwrap();
        project.ds_dirty = true;
        project.save().unwrap();
    }

    #[test]
    fn full_save_reserves_existing_glif_paths_when_adding_missing_glyphs() {
        let scratch = Scratch::new("generated-glif-path");
        let ufo = scratch.0.join("Regular.ufo");
        write_ufo(&ufo, "Regular", false);
        let layer = ufo.join("glyphs");
        let contents = layer.join("contents.plist");
        let preserved = layer.join("alef-ar.glif");
        fs::rename(layer.join("A.custom-name.glif"), &preserved).unwrap();
        plist::to_file_xml(&contents, &BTreeMap::from([("A", "alef-ar.glif")])).unwrap();
        let original = fs::read(&preserved).unwrap();

        let mut project = Project::load(&ufo).unwrap();
        let (added, _) = project
            .add_missing_document_glyphs(&[("alef-ar".into(), Some(0x0627))], 500.0)
            .unwrap();
        assert_eq!(added, 1);
        project.save().unwrap();
        let saved: BTreeMap<String, String> = plist::from_file(&contents).unwrap();
        assert_eq!(saved["A"], "alef-ar.glif");
        assert_eq!(saved["alef-ar"], "alef-ar001.glif");
        assert_eq!(fs::read(&preserved).unwrap(), original);
        let font = norad::Font::load(&ufo).unwrap();
        assert!(
            font.get_glyph("alef-ar")
                .unwrap()
                .codepoints
                .contains('\u{0627}')
        );

        // A later full save keeps the generated filename as well.
        project.mark_sources_unsaved();
        project.save().unwrap();
        assert_eq!(
            plist::from_file::<_, BTreeMap<String, String>>(&contents).unwrap(),
            saved
        );
    }

    #[test]
    fn full_save_discards_orphan_glif_stages_and_probes_and_keeps_vendor_files() {
        let scratch = Scratch::new("save-orphans");
        let ufo = scratch.0.join("Regular.ufo");
        write_ufo(&ufo, "Regular", false);
        let glyph = ufo.join("glyphs/A.custom-name.glif");
        let stage = fresh_sibling(&glyph, "stage").unwrap();
        let probe = fresh_sibling(&glyph, "exchange-probe").unwrap();
        let sidecar = glyph.with_file_name(".vendor.runebender-stage-notes");
        let root_stage = ufo.join(".runebender-stage-abandoned");
        fs::write(&root_stage, b"stale source").unwrap();
        fs::write(&stage, b"stale glyph").unwrap();
        fs::create_dir(&probe).unwrap();
        fs::write(probe.join("orphan"), b"private").unwrap();
        fs::write(&sidecar, b"vendor").unwrap();

        let mut project = Project::load(&ufo).unwrap();
        project.mark_sources_unsaved();
        project.save().unwrap();
        assert!(!stage.exists());
        assert!(!root_stage.exists());
        assert!(!probe.exists());
        assert_eq!(fs::read(sidecar).unwrap(), b"vendor");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn full_save_handles_glif_paths_outside_the_journal_layout() {
        for file in ["A.xml", "nested/A.glif"] {
            let scratch = Scratch::new("unsupported-glif-path");
            let ufo = scratch.0.join("Regular.ufo");
            write_ufo(&ufo, "Regular", false);
            let layer_dir = ufo.join("glyphs");
            let glif = layer_dir.join(file);
            fs::create_dir_all(glif.parent().unwrap()).unwrap();
            fs::rename(layer_dir.join("A.custom-name.glif"), &glif).unwrap();
            plist::to_file_xml(
                layer_dir.join("contents.plist"),
                &BTreeMap::from([("A", file)]),
            )
            .unwrap();
            let mut project = Project::load(&ufo).unwrap();
            let layer = project
                .document_source(SourceId(0))
                .unwrap()
                .default_layer();
            project
                .edit_document_layer("A", &layer, |draft| {
                    draft.set_width(625.0)?;
                    Ok(())
                })
                .unwrap();

            project.save().unwrap();
            assert_eq!(norad::Glyph::load(&glif).unwrap().width, 625.0);
        }
    }

    #[test]
    fn preserved_file_budget_is_shared_with_nested_directories() {
        let scratch = Scratch::new("preserved-budget");
        let nested = scratch.0.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(scratch.0.join("one.bin"), [0; 4]).unwrap();
        fs::write(nested.join("two.bin"), [0; 4]).unwrap();
        let mut preserved = BTreeMap::new();
        let mut remaining = 7;
        let error = collect_preserved(
            &scratch.0,
            &scratch.0,
            &HashSet::new(),
            &mut preserved,
            &mut remaining,
        )
        .unwrap_err();
        assert!(error.contains("total preserved-file"), "{error}");
        assert_eq!(remaining, 3);
        assert_eq!(preserved.len(), 1);
    }

    #[test]
    fn designspace_open_rejects_absolute_and_parent_paths() {
        let scratch = Scratch::new("designspace-paths");
        let directory = scratch.0.join("project");
        fs::create_dir(&directory).unwrap();
        let outside = scratch.0.join("Outside.ufo");
        write_ufo(&outside, "Regular", false);
        let path = directory.join("Family.designspace");

        for filename in [outside.to_str().unwrap(), "../Outside.ufo"] {
            write_single_source_designspace(&path, filename);
            let error = ImportPlan::read(&path).unwrap_err().to_string();
            assert!(error.contains("unsafe Designspace source path"), "{error}");
            assert!(error.contains(filename), "{error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn ufo_rejects_symlink_before_parsing_malformed_metadata() {
        let scratch = Scratch::new("ufo-preflight");
        let path = scratch.0.join("Test.ufo");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("metainfo.plist"), b"invalid metadata").unwrap();
        std::os::unix::fs::symlink(scratch.0.join("missing.glif"), path.join("linked.glif"))
            .unwrap();
        let error = load_ufo(&path).unwrap_err().to_string();
        assert!(error.contains("unsupported UFO symlink"), "{error}");
    }

    #[test]
    fn designspace_open_validates_layer_source_paths() {
        let scratch = Scratch::new("designspace-layer-path");
        let path = scratch.0.join("Family.designspace");
        fs::write(
            &path,
            r#"<designspace format="5.0">
  <axes><axis name="Weight" tag="wght" minimum="400" default="400" maximum="700"/></axes>
  <sources><source filename="../Outside.ufo" layer="Sketch"><location><dimension name="Weight" xvalue="400"/></location></source></sources>
</designspace>"#,
        )
        .unwrap();
        let error = ImportPlan::read(&path).unwrap_err().to_string();
        assert!(error.contains("unsafe Designspace source path"), "{error}");
        assert!(error.contains("../Outside.ufo"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn designspace_open_rejects_symlinks_to_external_sources() {
        use std::os::unix::fs::symlink;

        let scratch = Scratch::new("designspace-external-links");
        let directory = scratch.0.join("project");
        fs::create_dir(&directory).unwrap();
        let outside = scratch.0.join("project-neighbor");
        fs::create_dir(&outside).unwrap();
        let outside_ufo = outside.join("Outside.ufo");
        write_ufo(&outside_ufo, "Regular", false);
        symlink(&outside, directory.join("linked-dir")).unwrap();
        symlink(&outside_ufo, directory.join("Linked.ufo")).unwrap();
        let path = directory.join("Family.designspace");

        for filename in ["Linked.ufo", "linked-dir/Outside.ufo"] {
            write_single_source_designspace(&path, filename);
            let error = ImportPlan::read(&path).unwrap_err().to_string();
            assert!(
                error.contains("resolves outside the project directory"),
                "{error}"
            );
            assert!(error.contains(filename), "{error}");
        }
    }

    #[test]
    fn designspace_open_loads_a_nested_master() {
        let scratch = Scratch::new("designspace-nested-master");
        fs::create_dir(scratch.0.join("masters")).unwrap();
        let ufo = scratch.0.join("masters/Regular.ufo");
        write_ufo(&ufo, "Regular", false);
        let designspace = scratch.0.join("Family.designspace");
        write_single_source_designspace(&designspace, "masters/Regular.ufo");

        let project = Project::load(&designspace).unwrap();
        let source = project.document_source_path(SourceId(0)).unwrap();
        assert_eq!(source, fs::canonicalize(&ufo).unwrap());
        assert_eq!(
            project.document_designspace().unwrap().sources()[0].filename,
            "masters/Regular.ufo"
        );
    }

    fn write_single_source_designspace(path: &Path, filename: &str) {
        let filename = quick_xml::escape::escape(filename);
        fs::write(
            path,
            format!(
                r#"<designspace format="5.0">
  <axes><axis name="Weight" tag="wght" minimum="400" default="400" maximum="700"/></axes>
  <sources><source filename="{filename}" stylename="Regular"><location><dimension name="Weight" xvalue="400"/></location></source></sources>
</designspace>"#
            ),
        )
        .unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn project_save_writes_only_the_edited_master() {
        use std::os::unix::fs::MetadataExt as _;
        let scratch = Scratch::new("edited-master");
        let regular = scratch.0.join("Regular.ufo");
        let bold = scratch.0.join("Bold.ufo");
        write_ufo(&regular, "Regular", false);
        write_ufo(&bold, "Bold", false);
        let designspace = scratch.0.join("Family.designspace");
        fs::write(
            &designspace,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<designspace format="5.0">
  <axes><axis name="Weight" tag="wght" minimum="400" default="400" maximum="700"/></axes>
  <sources>
    <source filename="Regular.ufo" familyname="Filesystem Fixture" stylename="Regular">
      <location><dimension name="Weight" xvalue="400"/></location>
    </source>
    <source filename="Bold.ufo" familyname="Filesystem Fixture" stylename="Bold">
      <location><dimension name="Weight" xvalue="700"/></location>
    </source>
  </sources>
</designspace>"#,
        )
        .unwrap();

        let mut project = Project::load(&designspace).unwrap();
        let inode = |path: &Path| fs::metadata(path).unwrap().ino();
        let regular_glyph = regular.join("glyphs/A.custom-name.glif");
        let bold_glyph = bold.join("glyphs/A.custom-name.glif");
        let regular_before = inode(&regular_glyph);
        let bold_before = (inode(&bold), inode(&bold_glyph));
        let layer = project
            .document_source(project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        assert!(matches!(
            project.edit_document_layer("A", &layer, |draft| {
                draft.set_width(612.5)?;
                Ok(())
            }),
            Ok(DocumentEditOutcome::Changed { .. })
        ));
        project.save().unwrap();

        assert_ne!(
            inode(&regular_glyph),
            regular_before,
            "the edited master is written"
        );
        assert_eq!(
            (inode(&bold), inode(&bold_glyph)),
            bold_before,
            "the unedited master is left alone"
        );
        let width = |path: &Path| {
            norad::Font::load(path)
                .unwrap()
                .default_layer()
                .get_glyph("A")
                .unwrap()
                .width
        };
        assert_eq!(width(&regular), 612.5);
        assert_ne!(width(&bold), 612.5);

        // A second save has nothing to write.
        let regular_saved = inode(&regular_glyph);
        project.save().unwrap();
        assert_eq!(inode(&regular_glyph), regular_saved);
    }

    #[test]
    fn project_save_preserves_filesystem_payload_and_ufo_paths() {
        let scratch = Scratch::new("preservation");
        let path = scratch.0.join("Preserved.ufo");
        write_ufo(&path, "Regular", true);
        fs::write(path.join("features.fea"), b"# first\r\n# second\r\n").unwrap();

        let mut project = Project::load(&path).unwrap();
        let source = project.document_source(SourceId(0)).unwrap();
        let default_layer = source.default_layer();
        assert!(matches!(
            project.edit_document_layer("A", &default_layer, |draft| {
                draft.set_width(612.5)?;
                Ok(())
            }),
            Ok(DocumentEditOutcome::Changed { .. })
        ));
        // Exercise publication of the complete UFO, including its managed features and sidecars.
        project.mark_sources_unsaved();
        project.save().unwrap();

        let reloaded = norad::Font::load(&path).unwrap();
        assert_eq!(reloaded.features, "# first\n# second\n");
        assert_eq!(
            reloaded.meta.creator.as_deref(),
            Some("com.example.original")
        );
        assert_eq!(
            reloaded
                .layers
                .iter()
                .map(|layer| (layer.name().as_str(), layer.path()))
                .collect::<Vec<_>>(),
            [
                ("public.default", Path::new("glyphs")),
                ("Background", Path::new("glyphs.background-custom")),
                ("Sketch", Path::new("glyphs.sketch-custom")),
            ]
        );
        assert_eq!(
            reloaded.default_layer().get_path("A"),
            Some(Path::new("A.custom-name.glif"))
        );
        assert_eq!(reloaded.get_glyph("A").unwrap().width, 612.5);
        assert_eq!(
            reloaded
                .lib
                .get("com.example.unknown")
                .and_then(plist::Value::as_string),
            Some("preserved")
        );
        assert_eq!(
            reloaded
                .data
                .get(Path::new("private/payload.bin"))
                .unwrap()
                .unwrap()
                .as_ref(),
            [0, 1, 2, 255]
        );
        assert_eq!(
            reloaded
                .images
                .get(Path::new("reference.png"))
                .unwrap()
                .unwrap()
                .as_ref(),
            include_bytes!("../../../../../tests/fixtures/variable/reference.png")
        );
        assert_eq!(
            fs::read(path.join("vendor/opaque.bin")).unwrap(),
            b"unknown root payload"
        );
    }

    #[test]
    fn export_plan_validates_every_source_before_replacing_any_destination() {
        let scratch = Scratch::new("atomic");
        let regular = scratch.0.join("Regular.ufo");
        let bold = scratch.0.join("Bold.ufo");
        write_ufo(&regular, "Regular", false);
        write_ufo(&bold, "Bold", false);
        let regular_before = fs::read(regular.join("glyphs/A.custom-name.glif")).unwrap();
        let bold_before = fs::read(bold.join("glyphs/A.custom-name.glif")).unwrap();

        let mut regular_font = norad::Font::load(&regular).unwrap();
        regular_font
            .get_glyph_mut("A")
            .expect("the regular test glyph exists")
            .width = 777.0;
        let mut bold_font = norad::Font::load(&bold).unwrap();
        bold_font.lib.insert(
            "public.objectLibs".into(),
            plist::Value::String("invalid staged payload".into()),
        );
        let error = ExportPlan::new(
            vec![
                SourceExport {
                    destination: regular.clone(),
                    font: regular_font,
                    preserved: Arc::default(),
                },
                SourceExport {
                    destination: bold.clone(),
                    font: bold_font,
                    preserved: Arc::default(),
                },
            ],
            None,
        )
        .unwrap()
        .execute()
        .unwrap_err();
        assert!(error.contains("public.objectLibs"), "{error}");
        assert_eq!(
            fs::read(regular.join("glyphs/A.custom-name.glif")).unwrap(),
            regular_before,
            "the first source must not publish before every source validates"
        );
        assert_eq!(
            fs::read(bold.join("glyphs/A.custom-name.glif")).unwrap(),
            bold_before
        );
        assert!(
            fs::read_dir(&scratch.0)
                .unwrap()
                .flatten()
                .all(|entry| !entry
                    .file_name()
                    .to_string_lossy()
                    .contains("runebender-stage")),
            "failed staging must clean its temporary artifacts"
        );
    }

    #[test]
    fn publication_restores_both_sources_when_the_second_staged_file_disappears() {
        let scratch = Scratch::new("publish-rollback");
        let regular = scratch.0.join("Regular");
        let bold = scratch.0.join("Bold");
        fs::write(&regular, b"original regular").unwrap();
        fs::write(&bold, b"original bold").unwrap();
        let staged_regular = scratch.0.join("Regular.stage");
        fs::write(&staged_regular, b"edited regular").unwrap();
        let staged = vec![
            StagedArtifact {
                destination: regular.clone(),
                stage: staged_regular,
                created_parents: Vec::new(),
                retained: false,
            },
            StagedArtifact {
                destination: bold.clone(),
                stage: scratch.0.join("missing.stage"),
                created_parents: Vec::new(),
                retained: false,
            },
        ];
        let expected = [&regular, &bold]
            .into_iter()
            .map(|path| (path.clone(), disk_revision(path).unwrap()))
            .collect();
        let error = publish(staged, true, &expected).unwrap_err();
        assert!(error.contains("could not publish"), "{error}");
        assert_eq!(fs::read(regular).unwrap(), b"original regular");
        assert_eq!(fs::read(bold).unwrap(), b"original bold");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 2);
    }

    #[test]
    fn export_preflight_rejects_normalized_destination_aliases() {
        let scratch = Scratch::new("destination-alias");
        let error = ExportPlan::new(
            vec![
                empty_source(scratch.0.join("masters/../Regular.ufo")),
                empty_source(scratch.0.join("Regular.ufo")),
            ],
            None,
        )
        .unwrap_err();
        assert!(error.contains("destinations overlap"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn export_preflight_rejects_existing_symlink_aliases() {
        let scratch = Scratch::new("destination-symlink");
        let alias = scratch.0.join("alias");
        std::os::unix::fs::symlink(&scratch.0, &alias).unwrap();
        let error = ExportPlan::new(
            vec![
                empty_source(scratch.0.join("Regular.ufo")),
                empty_source(alias.join("Regular.ufo")),
            ],
            None,
        )
        .unwrap_err();
        assert!(error.contains("destinations overlap"), "{error}");
    }

    #[test]
    fn glyphs_output_uses_managed_cache_without_polluting_source_directory() {
        let scratch = Scratch::new("glyphs-cache");
        let source = scratch.0.join("Example.glyphs");
        fs::write(&source, b"placeholder").unwrap();

        let first = publish_converted_import(&source, generated_ufo()).unwrap();
        let second = publish_converted_import(&source, generated_ufo()).unwrap();

        // Source directory stays completely clean: no sibling Example-ufo folder.
        let entries: Vec<_> = fs::read_dir(&scratch.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![OsString::from("Example.glyphs")]);

        // Two concurrent opens receive distinct, valid working copies in the cache.
        assert_ne!(first.open_path, second.open_path);
        assert!(!first.open_path.starts_with(&scratch.0));
        assert_eq!(
            norad::Font::load(&first.open_path)
                .unwrap()
                .font_info
                .style_name
                .as_deref(),
            Some("Regular")
        );

        let first_dir = first.lease.directory().to_path_buf();
        let second_dir = second.lease.directory().to_path_buf();
        second.lease.retain();
        drop(first);
        drop(second);

        // Clean lease removes its cache directory; retained lease preserves it for recovery.
        assert!(!first_dir.exists());
        assert!(second_dir.exists());
        let _ = fs::remove_dir_all(&second_dir);
        if let Some(bucket) = second_dir.parent() {
            let _ = fs::remove_dir(bucket);
        }
    }

    #[cfg(unix)]
    #[test]
    fn imported_output_does_not_replace_a_dangling_symlink() {
        let scratch = Scratch::new("import-symlink");
        let preferred = scratch.0.join("Imported.ufo");
        std::os::unix::fs::symlink(scratch.0.join("missing"), &preferred).unwrap();

        let destination = unused_import_destination(&preferred).unwrap();

        assert_eq!(destination, scratch.0.join("Imported-import-1.ufo"));
        assert!(
            fs::symlink_metadata(preferred)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn glyphs_output_rejects_unsafe_paths_without_publication() {
        let scratch = Scratch::new("glyphs-path");
        let source = scratch.0.join("Example.glyphs");
        let result = ConversionResult {
            family_name: "Example".into(),
            files: vec![ConvertedFile {
                path: "../outside".into(),
                text: "payload".into(),
            }],
            warnings: Vec::new(),
        };
        let error = publish_converted_import(&source, result).unwrap_err();
        assert!(error.contains("unsafe generated import path"), "{error}");
        assert!(!scratch.0.join("Example-ufo").exists());
        assert!(!scratch.0.join("outside").exists());
    }

    fn empty_source(destination: PathBuf) -> SourceExport {
        SourceExport {
            destination,
            font: norad::Font::default(),
            preserved: Arc::default(),
        }
    }

    fn generated_ufo() -> ConversionResult {
        let files = [
            (
                "Example-Regular.ufo/metainfo.plist",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>creator</key><string>org.runebender.test</string>
  <key>formatVersion</key><integer>3</integer>
</dict></plist>
"#,
            ),
            (
                "Example-Regular.ufo/fontinfo.plist",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>familyName</key><string>Example</string>
  <key>styleName</key><string>Regular</string>
</dict></plist>
"#,
            ),
            (
                "Example-Regular.ufo/layercontents.plist",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><array>
  <array><string>public.default</string><string>glyphs</string></array>
</array></plist>
"#,
            ),
            (
                "Example-Regular.ufo/glyphs/contents.plist",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>A</key><string>A_.glif</string></dict></plist>
"#,
            ),
            (
                "Example-Regular.ufo/glyphs/A_.glif",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<glyph name="A" format="2"><advance width="600"/><unicode hex="0041"/></glyph>
"#,
            ),
        ]
        .into_iter()
        .map(|(path, text)| ConvertedFile {
            path: path.into(),
            text: text.into(),
        })
        .collect();
        ConversionResult {
            family_name: "Example".into(),
            files,
            warnings: Vec::new(),
        }
    }

    fn write_ufo(path: &Path, style: &str, extra_layers: bool) {
        fs::create_dir_all(path).unwrap();
        fs::write(
            path.join("metainfo.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>creator</key><string>com.example.original</string>
  <key>formatVersion</key><integer>3</integer>
</dict></plist>
"#,
        )
        .unwrap();
        fs::write(
            path.join("fontinfo.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>familyName</key><string>Filesystem Fixture</string>
  <key>styleName</key><string>{style}</string>
</dict></plist>
"#
            ),
        )
        .unwrap();
        let layer_contents = if extra_layers {
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><array>
  <array><string>public.default</string><string>glyphs</string></array>
  <array><string>Background</string><string>glyphs.background-custom</string></array>
  <array><string>Sketch</string><string>glyphs.sketch-custom</string></array>
</array></plist>
"#
        } else {
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><array>
  <array><string>public.default</string><string>glyphs</string></array>
</array></plist>
"#
        };
        fs::write(path.join("layercontents.plist"), layer_contents).unwrap();
        write_layer(path.join("glyphs"), "A.custom-name.glif", 500.0);
        if extra_layers {
            write_layer(
                path.join("glyphs.background-custom"),
                "A.background.glif",
                510.0,
            );
            write_layer(path.join("glyphs.sketch-custom"), "A.sketch.glif", 520.0);
            fs::write(
                path.join("lib.plist"),
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>com.example.unknown</key><string>preserved</string>
</dict></plist>
"#,
            )
            .unwrap();
            fs::create_dir_all(path.join("data/private")).unwrap();
            fs::write(path.join("data/private/payload.bin"), [0, 1, 2, 255]).unwrap();
            fs::create_dir(path.join("images")).unwrap();
            fs::write(
                path.join("images/reference.png"),
                include_bytes!("../../../../../tests/fixtures/variable/reference.png"),
            )
            .unwrap();
            fs::create_dir(path.join("vendor")).unwrap();
            fs::write(path.join("vendor/opaque.bin"), b"unknown root payload").unwrap();
        }
    }

    fn write_layer(path: PathBuf, glif_name: &str, width: f64) {
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("contents.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>A</key><string>{glif_name}</string></dict></plist>
"#
            ),
        )
        .unwrap();
        fs::write(
            path.join(glif_name),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<glyph name="A" format="2">
  <advance width="{width}"/>
  <unicode hex="0041"/>
</glyph>
"#
            ),
        )
        .unwrap();
    }
}
