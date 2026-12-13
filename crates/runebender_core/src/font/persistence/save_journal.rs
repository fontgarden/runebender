// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Forward recovery of a native UFO or Designspace publication.
//!
//! Each exchange is individually atomic and leaves the displaced target at the stage path.
//! Once the journal is durable, recovery only publishes the exact staged entries it recorded.
//! A journaled GLIF save exchanges individual files while the project lock is held.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, flock, mkdirat, open,
    openat, renameat_with, statat, unlinkat,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{
    GlifExport, Revision, Revisions, StagedArtifact, check_revision, designspace_master_filenames,
    destination_key, fresh_sibling, move_to_vacant_path, parent_directory, paths_overlap,
    sync_directory, validate_relative_path,
};

const LEGACY_JOURNAL_VERSION: u8 = 1;
const JOURNAL_VERSION: u8 = 3;
const GLIF_JOURNAL_VERSION: u8 = 2;
const MAX_UFO_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_JOURNAL_BYTES: u64 = 1_048_576;
const MAX_ENTRIES: usize = 1_024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Identity {
    device: u64,
    inode: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    #[serde(with = "journal_path")]
    destination: PathBuf,
    #[serde(with = "journal_path")]
    stage: PathBuf,
    previous: Option<Identity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_revision: Option<Revision>,
    replacement: Identity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    glif: Option<GlifEntry>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GlifEntry {
    #[serde(with = "journal_path")]
    source: PathBuf,
    glyph: String,
    previous: [u8; 32],
    replacement: [u8; 32],
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cleanup: bool,
    entries: Vec<Entry>,
}

mod journal_path {
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        match path.to_str() {
            Some(path) => serializer.serialize_str(path),
            None => serializer.serialize_bytes(path.as_os_str().as_bytes()),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PathBuf, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum PathEncoding {
            Text(String),
            Bytes(Vec<u8>),
        }

        Ok(match PathEncoding::deserialize(deserializer)? {
            PathEncoding::Text(text) => PathBuf::from(text),
            PathEncoding::Bytes(bytes) => PathBuf::from(OsString::from_vec(bytes)),
        })
    }
}

/// The directory lock lasts through the save or import, including recovery and validation.
pub(super) struct Recovery {
    root_directory: File,
    root: PathBuf,
    document: PathBuf,
    is_designspace: bool,
    journal: PathBuf,
}

impl Recovery {
    /// A new working source may be saving to its working directory for the first time.
    pub(super) fn for_save(document: &Path) -> Result<Self, String> {
        let directory = parent_directory(document);
        fs::create_dir_all(directory).map_err(|error| at(directory, error))?;
        Self::open(document)
    }

    pub(super) fn open(document: &Path) -> Result<Self, String> {
        let directory = parent_directory(document);
        let root = fs::canonicalize(directory).map_err(|error| at(directory, error))?;
        let lock = open(
            &root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|error| at(&root, error))?;
        flock(&lock, FlockOperation::LockExclusive).map_err(|error| {
            format!(
                "{}: another process is opening or saving this project: {error}",
                root.display()
            )
        })?;
        let filename = document
            .file_name()
            .ok_or("save document filename is missing")?;
        let mut journal_name = OsString::from(".");
        journal_name.push(filename);
        journal_name.push(".runebender-save.json");
        let recovery = Self {
            root_directory: lock,
            document: PathBuf::from(filename),
            is_designspace: document
                .extension()
                .is_some_and(|extension| extension == "designspace"),
            journal: root.join(journal_name),
            root,
        };
        if let Some(journal) = recovery.read_journal()? {
            recovery.validate(&journal)?;
            recovery.resume(journal, || Ok(()))?;
        }
        Ok(recovery)
    }

    fn is_designspace_entry(&self, destination: &Path) -> bool {
        self.is_designspace && destination == self.document
    }

    pub(super) fn publish(
        &self,
        staged: Vec<StagedArtifact>,
        expected: &Revisions,
    ) -> Result<(), String> {
        self.publish_with(staged, expected, || Ok(()))
    }

    fn publish_with(
        &self,
        mut staged: Vec<StagedArtifact>,
        expected: &Revisions,
        after_replace: impl FnMut() -> Result<(), String>,
    ) -> Result<(), String> {
        let journal = self.prepare(&staged, expected)?;
        self.publish_prepared(&mut staged, journal, after_replace)
    }

    fn publish_prepared(
        &self,
        staged: &mut [StagedArtifact],
        journal: Journal,
        after_replace: impl FnMut() -> Result<(), String>,
    ) -> Result<(), String> {
        self.validate(&journal)?;
        self.install_journal(&journal)?;
        // A journal can already be visible if syncing its directory fails.
        // From this point any failure must preserve every remaining stage for recovery.
        for artifact in staged {
            artifact.retained = true;
        }
        sync_directory(&self.root)?;
        self.resume(journal, after_replace)
    }

    fn relative(&self, path: &Path) -> Result<PathBuf, String> {
        let parent = parent_directory(path);
        let parent = fs::canonicalize(parent).map_err(|error| at(parent, error))?;
        let name = leaf(path)?;
        let relative = parent
            .strip_prefix(&self.root)
            .map_err(|_| at(path, "save destination is outside the project directory"))?;
        Ok(relative.join(name))
    }

    fn prepare_entry(
        &self,
        artifact: &StagedArtifact,
        glif: Option<GlifEntry>,
    ) -> Result<Entry, String> {
        let destination = self.relative(&artifact.destination)?;
        let stage = self.relative(&artifact.stage)?;
        let is_file = glif.is_some() || self.is_designspace_entry(&destination);
        let previous = identity(&artifact.destination, is_file)?;
        let replacement = identity(&artifact.stage, is_file)?
            .ok_or_else(|| at(&artifact.stage, "staged artifact is missing"))?;
        Ok(Entry {
            destination,
            stage,
            previous,
            previous_revision: None,
            replacement,
            glif,
        })
    }

    fn prepare(&self, staged: &[StagedArtifact], expected: &Revisions) -> Result<Journal, String> {
        let entries = staged
            .iter()
            .map(|artifact| {
                let mut entry = self.prepare_entry(artifact, None)?;
                entry.previous_revision = *expected
                    .get(&artifact.destination)
                    .ok_or("missing save revision")?;
                if entry.previous.is_some() != entry.previous_revision.is_some() {
                    return Err(at(
                        &artifact.destination,
                        "source changed on disk since it was opened, saved or reviewed",
                    ));
                }
                Ok(entry)
            })
            .collect::<Result<_, _>>()?;
        Ok(Journal {
            version: JOURNAL_VERSION,
            cleanup: false,
            entries,
        })
    }

    /// Returns false when this filesystem needs the complete UFO save path.
    pub(super) fn publish_glifs(&self, edits: &[GlifExport]) -> Result<bool, String> {
        self.publish_glifs_with(edits, || Ok(()))
    }

    fn publish_glifs_with(
        &self,
        edits: &[GlifExport],
        after_replace: impl FnMut() -> Result<(), String>,
    ) -> Result<bool, String> {
        let mut staged = Vec::new();
        let mut entries = Vec::new();
        let mut probed = HashSet::new();
        for edit in edits {
            let source = self.relative(&edit.source)?;
            validate_relative_path(&edit.file, "staged GLIF")?;
            let relative = source.join(&edit.file);
            let destination = self.root.join(&relative);
            let parent = parent_directory(&relative);
            let directory = self.open_directory(parent)?;
            let current = file_bytes_at(&directory, leaf(&relative)?)?;
            if current == edit.bytes {
                continue;
            }
            if <[u8; 32]>::from(Sha256::digest(&current)) != edit.previous {
                return Err(at(
                    &destination,
                    "GLIF changed on disk since it was opened or saved",
                ));
            }
            // Keep an unsupported exchange out of the durable journal.
            if probed.insert(parent.to_owned()) && !probe_exchange(&directory, &destination, false)?
            {
                self.require_ufo_exchange(edits)?;
                return Ok(false);
            }
            let stage = fresh_sibling(&destination, "stage")?;
            let permission_bits = statat(&directory, leaf(&relative)?, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| at(&destination, error))?
                .st_mode
                & 0o777;
            let file = openat(
                &directory,
                leaf(&stage)?,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
                Mode::from_raw_mode(permission_bits),
            )
            .map_err(|error| at(&stage, error))?;
            let artifact = StagedArtifact {
                destination,
                stage,
                created_parents: Vec::new(),
                retained: false,
            };
            let mut file = File::from(file);
            file.write_all(&edit.bytes)
                .and_then(|()| file.sync_all())
                .map_err(|error| at(&artifact.stage, error))?;
            directory
                .sync_all()
                .map_err(|error| at(&artifact.stage, error))?;
            let entry = self.prepare_entry(
                &artifact,
                Some(GlifEntry {
                    source,
                    glyph: edit.glyph.clone(),
                    previous: edit.previous,
                    replacement: Sha256::digest(&edit.bytes).into(),
                }),
            )?;
            staged.push(artifact);
            entries.push(entry);
        }
        if entries.is_empty() {
            return Ok(true);
        }
        self.publish_prepared(
            &mut staged,
            Journal {
                version: GLIF_JOURNAL_VERSION,
                cleanup: false,
                entries,
            },
            after_replace,
        )?;
        Ok(true)
    }

    fn require_ufo_exchange(&self, edits: &[GlifExport]) -> Result<(), String> {
        let mut probed = HashSet::new();
        for edit in edits {
            let source = self.relative(&edit.source)?;
            let parent = parent_directory(&source);
            if probed.insert(parent.to_owned()) {
                let directory = self.open_directory(parent)?;
                if !probe_exchange(&directory, &self.root.join(&source), true)? {
                    return Err(at(
                        &edit.source,
                        "filesystem does not support the atomic exchange required to save this UFO",
                    ));
                }
            }
        }
        Ok(())
    }

    fn install_journal(&self, journal: &Journal) -> Result<(), String> {
        let bytes = serde_json::to_vec(journal).map_err(|error| at(&self.journal, error))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_JOURNAL_BYTES {
            return Err(at(&self.journal, "save journal exceeds size limit"));
        }
        let temporary = fresh_sibling(&self.root.join(&self.document), "journal")?;
        let mut file = OpenOptions::new()
            .mode(0o600)
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| at(&temporary, error))?;
        let installed = file
            .write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| at(&temporary, error))
            .and_then(|()| {
                if journal.cleanup {
                    fs::rename(&temporary, &self.journal).map_err(|error| at(&self.journal, error))
                } else {
                    move_to_vacant_path(&temporary, &self.journal)
                }
            });
        if installed.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        installed
    }

    fn read_journal(&self) -> Result<Option<Journal>, String> {
        let file = match open(
            &self.journal,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(at(&self.journal, error)),
        };
        let metadata = file.metadata().map_err(|error| at(&self.journal, error))?;
        if !metadata.is_file()
            || metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
            || metadata.len() > MAX_JOURNAL_BYTES
        {
            return Err(at(&self.journal, "invalid save journal file"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_JOURNAL_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| at(&self.journal, error))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_JOURNAL_BYTES {
            return Err(at(&self.journal, "save journal exceeds size limit"));
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| at(&self.journal, error))
    }

    fn validate(&self, journal: &Journal) -> Result<(), String> {
        if !matches!(
            journal.version,
            LEGACY_JOURNAL_VERSION | JOURNAL_VERSION | GLIF_JOURNAL_VERSION
        ) || journal
            .entries
            .iter()
            .any(|entry| entry.glif.is_some() != (journal.version == GLIF_JOURNAL_VERSION))
            || journal.entries.is_empty()
            || journal.entries.len() > MAX_ENTRIES
        {
            return Err(at(
                &self.journal,
                "unsupported save journal version or entry count",
            ));
        }
        let mut paths = Vec::new();
        let mut identities = HashSet::new();
        let mut designspaces = Vec::new();
        if self.is_designspace {
            let live_designspace = self.root.join(&self.document);
            if identity(&live_designspace, true)?.is_some() {
                designspaces.push(live_designspace);
            }
        }
        for entry in &journal.entries {
            for path in [&entry.destination, &entry.stage] {
                validate_relative_path(path, "save journal")?;
                let absolute = self.root.join(path);
                let parent = parent_directory(&absolute);
                if fs::canonicalize(parent).map_err(|error| at(parent, error))? != parent {
                    return Err(at(
                        &absolute,
                        "save journal parent must be a non-symlink project directory",
                    ));
                }
                if paths
                    .iter()
                    .any(|previous: &&Path| paths_overlap(previous, path))
                {
                    return Err(at(path, "overlapping save journal paths"));
                }
                paths.push(path.as_path());
            }
            if entry.stage.parent() != entry.destination.parent() || !valid_stage_name(entry) {
                return Err(at(&entry.stage, "invalid save journal stage path"));
            }
            let is_designspace = self.is_designspace_entry(&entry.destination);
            if !(entry.glif.is_some()
                || entry.destination == self.document
                || self.is_designspace
                    && entry
                        .destination
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("ufo")))
            {
                return Err(at(
                    &entry.destination,
                    "save journal can only replace its own document and Designspace masters",
                ));
            }
            for identity in entry.previous.into_iter().chain([entry.replacement]) {
                if !identities.insert((identity.device, identity.inode)) {
                    return Err(at(
                        &entry.destination,
                        "duplicate save journal artifact identity",
                    ));
                }
            }
            if journal.version == JOURNAL_VERSION
                && entry.previous.is_some() != entry.previous_revision.is_some()
            {
                return Err(at(
                    &entry.destination,
                    "save journal lacks the previous source revision",
                ));
            }
            if !self.entry_state(entry)? && journal.cleanup {
                return Err(at(
                    &entry.destination,
                    "cleanup requires a published destination",
                ));
            }
            let stage = self.root.join(&entry.stage);
            if is_designspace && identity(&stage, true)?.is_some() {
                designspaces.push(stage);
            }
        }
        let mut permitted = HashSet::new();
        for designspace in designspaces {
            for filename in designspace_master_filenames(&designspace)? {
                let filename = Path::new(&filename);
                validate_relative_path(filename, "Designspace source")?;
                let source = destination_key(&self.root.join(filename))?;
                if !source.starts_with(&self.root) {
                    return Err(at(
                        filename,
                        "Designspace source resolves outside the project directory",
                    ));
                }
                permitted.insert(source);
            }
        }
        let mut layer_contents = HashMap::new();
        for entry in &journal.entries {
            let source = entry
                .glif
                .as_ref()
                .map_or(entry.destination.as_path(), |glif| &glif.source);
            validate_relative_path(source, "save journal source")?;
            if source != self.document && !permitted.contains(&self.root.join(source)) {
                return Err(at(
                    &entry.destination,
                    "save journal target is not a Designspace master",
                ));
            }
            if let Some(glif) = &entry.glif {
                if self.is_designspace_entry(source) {
                    return Err(at(source, "a GLIF must belong to a UFO source"));
                }
                self.validate_glif(entry, glif, &mut layer_contents)?;
            }
        }
        Ok(())
    }

    fn validate_glif<'a>(
        &self,
        entry: &'a Entry,
        glif: &GlifEntry,
        contents: &mut HashMap<&'a Path, BTreeMap<String, PathBuf>>,
    ) -> Result<(), String> {
        let parent = parent_directory(&entry.destination);
        let relative_layer = parent
            .strip_prefix(&glif.source)
            .map_err(|error| at(&entry.destination, error))?;
        let file = Path::new(leaf(&entry.destination)?);
        if !supported_glif_path(relative_layer, file) {
            return Err(at(
                &entry.destination,
                "save journal target must name a GLIF in a UFO layer",
            ));
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = contents.entry(parent) {
            let source = self.open_directory(&glif.source)?;
            let layers: Vec<(String, PathBuf)> =
                plist::from_bytes(&file_bytes_at(&source, OsStr::new("layercontents.plist"))?)
                    .map_err(|error| at(&glif.source, error))?;
            if !layers.iter().any(|(_, path)| path == relative_layer) {
                return Err(at(
                    parent,
                    "save journal target is not a registered UFO layer",
                ));
            }
            let directory = self.open_directory(parent)?;
            let paths =
                plist::from_bytes(&file_bytes_at(&directory, OsStr::new("contents.plist"))?)
                    .map_err(|error| at(parent, error))?;
            slot.insert(paths);
        }
        if contents
            .get(parent)
            .and_then(|paths| paths.get(&glif.glyph))
            .map(PathBuf::as_path)
            != Some(file)
        {
            return Err(at(
                &entry.destination,
                "save journal target is not the named UFO glyph",
            ));
        }
        Ok(())
    }

    fn entry_state(&self, entry: &Entry) -> Result<bool, String> {
        let directory = self.open_entry_parent(entry)?;
        self.entry_state_at(&directory, entry)
    }

    fn open_entry_parent(&self, entry: &Entry) -> Result<File, String> {
        self.open_directory(parent_directory(&entry.destination))
    }

    fn open_directory(&self, path: &Path) -> Result<File, String> {
        let mut directory = self
            .root_directory
            .try_clone()
            .map_err(|error| at(&self.root, error))?;
        for part in path.components() {
            directory = openat(
                &directory,
                part.as_os_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map(File::from)
            .map_err(|error| at(path, error))?;
        }
        Ok(directory)
    }

    fn entry_state_at(&self, directory: &File, entry: &Entry) -> Result<bool, String> {
        let is_file = entry.glif.is_some() || self.is_designspace_entry(&entry.destination);
        let destination = leaf(&entry.destination)?;
        let stage = leaf(&entry.stage)?;
        let live = identity_at(directory, destination, is_file)
            .map_err(|error| at(&entry.destination, error))?;
        let staged =
            identity_at(directory, stage, is_file).map_err(|error| at(&entry.stage, error))?;
        let published = if live == entry.previous && staged == Some(entry.replacement) {
            false
        } else if live == Some(entry.replacement) && (staged.is_none() || staged == entry.previous)
        {
            true
        } else {
            return Err(at(
                &entry.destination,
                "save journal does not match the current files",
            ));
        };
        // Check every destination before installing the journal, then again before
        // each exchange, including after an interruption.
        if let Some(expected) = entry.previous_revision
            && !published
        {
            check_revision(&self.root.join(&entry.destination), Some(expected))?;
        }
        if let Some(glif) = &entry.glif {
            let (live_digest, staged_digest) = if published {
                (glif.replacement, glif.previous)
            } else {
                (glif.previous, glif.replacement)
            };
            if live.is_none()
                || <[u8; 32]>::from(Sha256::digest(file_bytes_at(directory, destination)?))
                    != live_digest
                || staged.is_some()
                    && <[u8; 32]>::from(Sha256::digest(file_bytes_at(directory, stage)?))
                        != staged_digest
            {
                return Err(at(
                    &entry.destination,
                    "save journal GLIF bytes changed on disk",
                ));
            }
        }
        Ok(published)
    }

    // Verify the displaced trees before deleting any of them.
    // A crash during recursive removal leaves a partial tree with a different digest.
    // Record that cleanup has started so recovery can finish it by identity.
    fn begin_cleanup(&self, journal: &mut Journal) -> Result<(), String> {
        if journal.version != JOURNAL_VERSION || journal.cleanup {
            return Ok(());
        }
        for entry in &journal.entries {
            if let Some(previous) = entry.previous_revision {
                check_revision(&self.root.join(&entry.stage), Some(previous))?;
            }
        }
        journal.cleanup = true;
        self.install_journal(journal)?;
        sync_directory(&self.root)
    }

    fn resume(
        &self,
        mut journal: Journal,
        mut after_replace: impl FnMut() -> Result<(), String>,
    ) -> Result<(), String> {
        for entry in &journal.entries {
            let directory = self.open_entry_parent(entry)?;
            if !self.entry_state_at(&directory, entry)? {
                if journal.cleanup {
                    return Err(at(
                        &entry.destination,
                        "cleanup requires a published destination",
                    ));
                }
                let flags = if entry.previous.is_some() {
                    RenameFlags::EXCHANGE
                } else {
                    RenameFlags::NOREPLACE
                };
                renameat_with(
                    &directory,
                    leaf(&entry.stage)?,
                    &directory,
                    leaf(&entry.destination)?,
                    flags,
                )
                .map_err(|error| at(&entry.destination, error))?;
                after_replace()?;
            }
            directory
                .sync_all()
                .map_err(|error| at(&entry.destination, error))?;
        }
        self.begin_cleanup(&mut journal)?;
        for entry in &journal.entries {
            let directory = self.open_entry_parent(entry)?;
            let stage = leaf(&entry.stage)?;
            let is_file = entry.glif.is_some() || self.is_designspace_entry(&entry.destination);
            if identity_at(&directory, stage, is_file)
                .map_err(|error| at(&entry.stage, error))?
                .is_some()
            {
                if !self.entry_state_at(&directory, entry)? {
                    return Err(at(
                        &entry.destination,
                        "save journal target is no longer published",
                    ));
                }
                if is_file {
                    unlinkat(&directory, stage, AtFlags::empty())
                        .map_err(|error| at(&entry.stage, error))?;
                } else {
                    remove_directory(&directory, stage).map_err(|error| at(&entry.stage, error))?;
                }
                directory
                    .sync_all()
                    .map_err(|error| at(&entry.stage, error))?;
            }
        }
        unlinkat(&self.root_directory, leaf(&self.journal)?, AtFlags::empty())
            .map_err(|error| at(&self.journal, error))?;
        self.root_directory
            .sync_all()
            .map_err(|error| at(&self.root, error))
    }
}

fn leaf(path: &Path) -> Result<&OsStr, String> {
    path.file_name()
        .ok_or_else(|| at(path, "save artifact filename is missing"))
}

pub(super) fn supported_glif_path(layer: &Path, file: &Path) -> bool {
    layer
        .file_name()
        .is_some_and(|name| Path::new(name) == layer)
        && file.file_name().is_some_and(|name| Path::new(name) == file)
        && file
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("glif"))
}

fn probe_exchange(directory: &File, anchor: &Path, directories: bool) -> Result<bool, String> {
    let flags = if directories {
        AtFlags::REMOVEDIR
    } else {
        AtFlags::empty()
    };
    let create = |path: &Path| {
        let name = leaf(path)?;
        let result = if directories {
            mkdirat(directory, name, Mode::from_raw_mode(0o700))
        } else {
            openat(
                directory,
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .map(drop)
        };
        result.map_err(|error| at(path, error))
    };
    let first = fresh_sibling(anchor, "exchange-probe")?;
    let first_name = leaf(&first)?;
    let second = fresh_sibling(anchor, "exchange-probe")?;
    let second_name = leaf(&second)?;
    create(&first)?;
    let result = create(&second).and_then(|()| {
        let result = renameat_with(
            directory,
            first_name,
            directory,
            second_name,
            RenameFlags::EXCHANGE,
        );
        unlinkat(directory, second_name, flags).map_err(|error| at(&second, error))?;
        match result {
            Ok(()) => Ok(true),
            // Darwin distinguishes ENOTSUP from EOPNOTSUPP.
            #[cfg(target_os = "macos")]
            Err(rustix::io::Errno::NOTSUP) => Ok(false),
            Err(
                rustix::io::Errno::NOSYS
                | rustix::io::Errno::OPNOTSUPP
                | rustix::io::Errno::INVAL
                | rustix::io::Errno::XDEV,
            ) => Ok(false),
            Err(error) => Err(at(anchor, error)),
        }
    });
    let cleanup = unlinkat(directory, first_name, flags).map_err(|error| at(&first, error));
    let supported = result?;
    cleanup?;
    Ok(supported)
}

fn file_bytes_at(directory: &File, name: &OsStr) -> Result<Vec<u8>, String> {
    let file = openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|error| at(Path::new(name), error))?;
    let metadata = file
        .metadata()
        .map_err(|error| at(Path::new(name), error))?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() > MAX_UFO_FILE_BYTES {
        return Err(at(
            Path::new(name),
            "expected a bounded, single-link UFO file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_UFO_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| at(Path::new(name), error))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_UFO_FILE_BYTES {
        return Err(at(Path::new(name), "UFO file exceeds the size limit"));
    }
    Ok(bytes)
}

fn identity_at(directory: &File, name: &OsStr, is_file: bool) -> Result<Option<Identity>, String> {
    let stat = match statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let kind = FileType::from_raw_mode(stat.st_mode);
    if is_file && kind == FileType::RegularFile && stat.st_nlink == 1
        || !is_file && kind == FileType::Directory
    {
        #[cfg(target_os = "linux")]
        let device = stat.st_dev;
        #[cfg(target_os = "macos")]
        let device = i64::from(stat.st_dev).cast_unsigned();
        return Ok(Some(Identity {
            device,
            inode: stat.st_ino,
        }));
    }
    Err("unexpected save journal artifact type".into())
}

fn remove_directory(parent: &File, name: &OsStr) -> rustix::io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;

    let directory = File::from(openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    for entry in Dir::read_from(&directory)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let stat = statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
            remove_directory(&directory, name)?;
        } else {
            unlinkat(&directory, name, AtFlags::empty())?;
        }
    }
    unlinkat(parent, name, AtFlags::REMOVEDIR)
}

fn valid_stage_name(entry: &Entry) -> bool {
    let Some(destination) = entry.destination.file_name() else {
        return false;
    };
    let Some(stage) = entry.stage.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    stage
        .strip_prefix(&format!(
            ".{}.runebender-stage-",
            destination.to_string_lossy()
        ))
        .is_some_and(super::is_save_scratch_suffix)
}

fn identity(path: &Path, is_file: bool) -> Result<Option<Identity>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if if is_file {
                metadata.is_file() && metadata.nlink() == 1
            } else {
                metadata.is_dir()
            } =>
        {
            Ok(Some(Identity {
                device: metadata.dev(),
                inode: metadata.ino(),
            }))
        }
        Ok(_) => Err(at(path, "unexpected save journal artifact type")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(at(path, error)),
    }
}

fn at(path: &Path, error: impl std::fmt::Display) -> String {
    format!("{}: {error}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::project::Project;
    use crate::font::variable::SourceId;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let mut random = [0; 8];
            getrandom::fill(&mut random).unwrap();
            let suffix = u64::from_ne_bytes(random);
            let path = std::env::temp_dir().join(format!("runebender-save-journal-{suffix:x}"));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_ufo(path: &Path, width: f64) {
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.width = width;
        font.default_layer_mut().insert_glyph(glyph);
        font.save(path).unwrap();
    }

    fn write_designspace(path: &Path, style: &str) {
        fs::write(path, format!(r#"<designspace format="5.0">
  <axes><axis name="Weight" tag="wght" minimum="400" default="400" maximum="700"/></axes>
  <sources>
    <source filename="Regular.ufo" stylename="{style}"><location><dimension name="Weight" xvalue="400"/></location></source>
    <source filename="Bold.ufo"><location><dimension name="Weight" xvalue="700"/></location></source>
  </sources>
</designspace>"#)).unwrap();
    }

    fn entry(destination: &Path) -> StagedArtifact {
        StagedArtifact {
            destination: destination.to_owned(),
            stage: fresh_sibling(destination, "stage").unwrap(),
            created_parents: Vec::new(),
            retained: false,
        }
    }

    fn revisions(staged: &[StagedArtifact]) -> Revisions {
        staged
            .iter()
            .map(|artifact| {
                let path = &artifact.destination;
                (path.clone(), super::super::disk_revision(path).unwrap())
            })
            .collect()
    }

    #[test]
    fn stale_second_master_blocks_the_entire_save_and_interrupted_recovery() {
        let scratch = Scratch::new();
        let document = scratch.0.join("Family.designspace");
        write_designspace(&document, "Regular");
        let regular = entry(&scratch.0.join("Regular.ufo"));
        let bold = entry(&scratch.0.join("Bold.ufo"));
        write_ufo(&regular.destination, 400.0);
        write_ufo(&bold.destination, 600.0);
        let mut project = Project::load(&document).unwrap();
        project.mark_sources_unsaved();
        let before = identity(&regular.destination, false).unwrap();
        let extra = bold.destination.join("vendor.dat");
        fs::write(&extra, "external").unwrap();
        let error = project.save().unwrap_err().to_string();
        assert!(error.contains("changed on disk"), "{error}");
        assert_eq!(before, identity(&regular.destination, false).unwrap());
        assert_eq!(fs::read_to_string(&extra).unwrap(), "external");
        assert!(project.is_modified());
        fs::remove_file(&extra).unwrap();
        project.save().unwrap();

        // Once the first exchange commits, a second writer modifies the next target.
        write_ufo(&regular.stage, 450.0);
        write_ufo(&bold.stage, 650.0);
        let recovery = Recovery::open(&document).unwrap();
        let staged = vec![regular, bold];
        let expected = revisions(&staged);
        let error = recovery
            .publish_with(staged, &expected, || {
                fs::write(&extra, "newer").unwrap();
                Err("interrupted".into())
            })
            .unwrap_err();
        assert_eq!(error, "interrupted");
        drop(recovery);
        let error = Project::load(&document).unwrap_err().to_string();
        assert!(error.contains("changed on disk"), "{error}");
        assert_eq!(fs::read_to_string(&extra).unwrap(), "newer");
        fs::remove_file(extra).unwrap();
        let recovered = Project::load(&document).unwrap();
        let layer = recovered
            .document_source(SourceId(1))
            .unwrap()
            .default_layer();
        assert_eq!(
            recovered.document_layer("A", &layer).unwrap().width(),
            650.0
        );
    }

    #[test]
    fn recovery_resumes_after_partially_removing_the_displaced_ufo() {
        let scratch = Scratch::new();
        let document = scratch.0.join("Regular.ufo");
        let artifact = entry(&document);
        let stage = artifact.stage.clone();
        write_ufo(&document, 400.0);
        write_ufo(&stage, 450.0);
        let recovery = Recovery::open(&document).unwrap();
        let expected = revisions(std::slice::from_ref(&artifact));
        recovery
            .publish_with(vec![artifact], &expected, || Err("interrupted".into()))
            .unwrap_err();
        let mut journal = recovery.read_journal().unwrap().unwrap();
        recovery.begin_cleanup(&mut journal).unwrap();
        fs::remove_file(stage.join("metainfo.plist")).unwrap();
        drop(recovery);

        Project::load(&document).unwrap();
        assert!(!stage.exists());
        assert_eq!(
            norad::Font::load(&document)
                .unwrap()
                .get_glyph("A")
                .unwrap()
                .width,
            450.0
        );
    }

    #[test]
    fn delta_save_does_not_accept_unrelated_disk_edits_for_a_later_full_save() {
        let scratch = Scratch::new();
        let ufo = scratch.0.join("Regular.ufo");
        write_ufo(&ufo, 400.0);
        let mut project = Project::load(&ufo).unwrap();
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(450.0)?;
                Ok(())
            })
            .unwrap();
        let extra = ufo.join("vendor.dat");
        fs::write(&extra, "external").unwrap();
        project.save().unwrap();
        assert!(project.set_feature_text("# metadata".into()));
        let error = project.save().unwrap_err().to_string();
        assert!(error.contains("changed on disk"), "{error}");
        assert_eq!(fs::read_to_string(&extra).unwrap(), "external");
        fs::remove_file(extra).unwrap();
        project.save().unwrap();
        assert_eq!(
            norad::Font::load(&ufo)
                .unwrap()
                .get_glyph("A")
                .unwrap()
                .width,
            450.0
        );
    }

    #[test]
    fn native_recovery_completes_one_revision_after_each_replacement() {
        for interruption in 1..=3 {
            let scratch = Scratch::new();
            let regular = entry(&scratch.0.join("Regular.ufo"));
            let bold = entry(&scratch.0.join("Bold.ufo"));
            let designspace = entry(&scratch.0.join("Family.designspace"));
            write_ufo(&regular.destination, 400.0);
            write_ufo(&regular.stage, 500.0);
            write_ufo(&bold.destination, 600.0);
            write_ufo(&bold.stage, 700.0);
            write_designspace(&designspace.destination, "Original");
            write_designspace(&designspace.stage, "Updated");
            let document = designspace.destination.clone();
            let stages = [&regular.stage, &bold.stage, &designspace.stage].map(PathBuf::from);
            let recovery = Recovery::open(&document).unwrap();
            let journal = recovery.journal.clone();
            let mut replacements = 0;
            let artifacts = vec![regular, bold, designspace];
            let expected = revisions(&artifacts);
            let result = recovery.publish_with(artifacts, &expected, || {
                replacements += 1;
                if replacements == interruption {
                    return Err("simulated process interruption".into());
                }
                Ok(())
            });
            assert_eq!(result.unwrap_err(), "simulated process interruption");
            assert!(journal.exists());
            drop(recovery);

            let project = Project::load(&document).unwrap();
            for (index, expected) in [500.0, 700.0].into_iter().enumerate() {
                let layer = project
                    .document_source(SourceId(index))
                    .unwrap()
                    .default_layer();
                assert_eq!(
                    project.document_layer("A", &layer).unwrap().width(),
                    expected
                );
            }
            assert_eq!(
                project.document_source(SourceId(0)).unwrap().name(),
                "Updated"
            );
            assert!(!journal.exists());
            assert!(stages.iter().all(|stage| !stage.exists()));
        }
    }

    #[test]
    fn native_recovery_finishes_a_single_interrupted_ufo_replacement() {
        for family in [false, true] {
            let scratch = Scratch::new();
            let regular = entry(&scratch.0.join("Regular.ufo"));
            write_ufo(&regular.destination, 400.0);
            write_ufo(&regular.stage, 500.0);
            let destination = regular.destination.clone();
            let stage = regular.stage.clone();
            let document = if family {
                write_ufo(&scratch.0.join("Bold.ufo"), 600.0);
                let designspace = scratch.0.join("Family.designspace");
                write_designspace(&designspace, "Regular");
                designspace
            } else {
                destination.clone()
            };
            let recovery = Recovery::open(&document).unwrap();
            let journal = recovery.journal.clone();
            let expected = revisions(std::slice::from_ref(&regular));
            let error = recovery
                .publish_with(vec![regular], &expected, || {
                    Err("simulated process interruption".into())
                })
                .unwrap_err();
            assert_eq!(error, "simulated process interruption");
            assert!(journal.exists());
            assert!(stage.exists());
            assert!(destination.exists());
            drop(recovery);

            let project = Project::load(&document).unwrap();
            let layer = project
                .document_source(SourceId(0))
                .unwrap()
                .default_layer();
            assert_eq!(project.document_layer("A", &layer).unwrap().width(), 500.0);
            assert!(!journal.exists());
            assert!(!stage.exists());
        }
    }

    #[test]
    fn native_recovery_finishes_an_interrupted_glif_save_and_allows_retry() {
        for interruption in [1, 2] {
            let scratch = Scratch::new();
            let ufo = scratch.0.join("Regular.ufo");
            let mut font = norad::Font::new();
            for name in ["A", "B"] {
                let mut glyph = norad::Glyph::new(name);
                glyph.width = 400.0;
                font.default_layer_mut().insert_glyph(glyph);
            }
            font.save(&ufo).unwrap();
            let font = norad::Font::load(&ufo).unwrap();
            let glifs = ["A", "B"].map(|name| {
                let layer = font.default_layer();
                let file = layer.path().join(layer.get_path(name).unwrap());
                let previous = fs::read(ufo.join(&file)).unwrap();
                let mut glyph = font.get_glyph(name).unwrap().clone();
                glyph.width = 500.0;
                GlifExport {
                    source: ufo.clone(),
                    file,
                    glyph: name.into(),
                    previous: Sha256::digest(previous).into(),
                    bytes: glyph.encode_xml().unwrap(),
                }
            });
            let recovery = Recovery::open(&ufo).unwrap();
            let journal = recovery.journal.clone();
            let mut replacements = 0;
            let error = recovery
                .publish_glifs_with(&glifs, || {
                    replacements += 1;
                    if replacements == interruption {
                        return Err("simulated GLIF save interruption".into());
                    }
                    Ok(())
                })
                .unwrap_err();
            assert_eq!(error, "simulated GLIF save interruption");
            assert!(journal.exists());
            drop(recovery);

            let project = Project::load(&ufo).unwrap();
            let layer = project
                .document_source(SourceId(0))
                .unwrap()
                .default_layer();
            for name in ["A", "B"] {
                assert_eq!(project.document_layer(name, &layer).unwrap().width(), 500.0);
            }
            assert!(!journal.exists());
            let recovery = Recovery::open(&ufo).unwrap();
            assert!(recovery.publish_glifs(&glifs).unwrap());
            assert!(!journal.exists());
        }
    }

    #[test]
    fn native_delta_saves_keep_unedited_glif_bytes_and_guard_subsequent_writes() {
        let scratch = Scratch::new();
        let ufo = scratch.0.join("Regular.ufo");
        write_ufo(&ufo, 400.0);
        let mut font = norad::Font::load(&ufo).unwrap();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("B"));
        font.save(&ufo).unwrap();
        let font = norad::Font::load(&ufo).unwrap();
        let path = |name| {
            ufo.join(font.default_layer().path())
                .join(font.default_layer().get_path(name).unwrap())
        };
        let a = path("A");
        let b = path("B");
        let b_identity = identity(&b, true).unwrap();
        let mut b_bytes = fs::read(&b).unwrap();
        b_bytes.extend_from_slice(b"\n");
        fs::write(&b, &b_bytes).unwrap();

        let mut project = Project::load(&ufo).unwrap();
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        let edit = |project: &mut Project, width| {
            project
                .edit_document_layer("A", &layer, |draft| {
                    draft.set_width(width)?;
                    Ok(())
                })
                .unwrap();
        };
        for width in [450.0, 500.0] {
            edit(&mut project, width);
            project.save().unwrap();
            assert_eq!(norad::Glyph::load(&a).unwrap().width, width);
            assert_eq!(fs::read(&b).unwrap(), b_bytes);
            assert_eq!(identity(&b, true).unwrap(), b_identity);
        }

        edit(&mut project, 550.0);
        let mut external = norad::Glyph::load(&a).unwrap();
        external.width = 900.0;
        external.save(&a).unwrap();
        let error = project.save().unwrap_err().to_string();
        assert!(error.contains("GLIF changed on disk"), "{error}");
        assert_eq!(norad::Glyph::load(&a).unwrap().width, 900.0);

        let reviewed = project.review_disk_changes().unwrap();
        project.save_overwriting_disk_changes(reviewed).unwrap();
        assert_eq!(norad::Glyph::load(&a).unwrap().width, 550.0);

        // A full overwrite establishes a new disk baseline for subsequent edits.
        let b_after_full_save = identity(&b, true).unwrap();
        edit(&mut project, 600.0);
        project.save().unwrap();
        assert_eq!(norad::Glyph::load(&a).unwrap().width, 600.0);
        assert_eq!(identity(&b, true).unwrap(), b_after_full_save);
    }

    #[test]
    fn native_recovery_refuses_a_forged_symlinked_parent() {
        use std::os::unix::fs::symlink;

        let scratch = Scratch::new();
        let outside = Scratch::new();
        let document = scratch.0.join("Family.designspace");
        write_designspace(&document, "Original");
        symlink(&outside.0, scratch.0.join("link")).unwrap();
        let target = outside.0.join("Regular.ufo");
        let stage = fresh_sibling(&target, "stage").unwrap();
        write_ufo(&target, 400.0);
        write_ufo(&stage, 500.0);
        let recovery = Recovery::open(&document).unwrap();
        recovery
            .install_journal(&Journal {
                version: JOURNAL_VERSION,
                cleanup: false,
                entries: vec![Entry {
                    destination: PathBuf::from("link/Regular.ufo"),
                    stage: Path::new("link").join(stage.file_name().unwrap()),
                    previous: identity(&target, false).unwrap(),
                    previous_revision: super::super::disk_revision(&target).unwrap(),
                    replacement: identity(&stage, false).unwrap().unwrap(),
                    glif: None,
                }],
            })
            .unwrap();
        drop(recovery);

        let error = Project::load(&document).expect_err("forged journal must fail");
        assert!(
            error.to_string().contains("non-symlink project directory"),
            "{error}"
        );
        assert_eq!(
            norad::Font::load(&target)
                .unwrap()
                .get_glyph("A")
                .unwrap()
                .width,
            400.0
        );
        assert!(stage.exists());
    }

    #[test]
    fn native_recovery_refuses_a_ufo_not_declared_by_the_designspace() {
        let scratch = Scratch::new();
        let document = scratch.0.join("Family.designspace");
        write_designspace(&document, "Original");
        let artifact = entry(&scratch.0.join("Other.ufo"));
        write_ufo(&artifact.destination, 400.0);
        write_ufo(&artifact.stage, 500.0);
        let recovery = Recovery::open(&document).unwrap();
        let artifacts = std::slice::from_ref(&artifact);
        let journal = recovery.prepare(artifacts, &revisions(artifacts)).unwrap();
        recovery.install_journal(&journal).unwrap();
        drop(recovery);

        let error = Project::load(&document).expect_err("forged journal must fail");
        assert!(
            error
                .to_string()
                .contains("save journal target is not a Designspace master"),
            "{error}"
        );
        assert_eq!(
            norad::Font::load(&artifact.destination)
                .unwrap()
                .get_glyph("A")
                .unwrap()
                .width,
            400.0
        );
        assert!(artifact.stage.exists());
    }

    #[test]
    fn no_replace_rename_refuses_a_destination_created_after_staging() {
        let scratch = Scratch::new();
        let target = scratch.0.join("Target.ufo");
        let stage = scratch.0.join("Stage.ufo");
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("data"), b"staged").unwrap();
        assert!(!target.exists());
        fs::create_dir(&target).unwrap();
        assert!(move_to_vacant_path(&stage, &target).is_err());
        assert!(target.read_dir().unwrap().next().is_none());
        assert!(stage.join("data").is_file());
    }
}
