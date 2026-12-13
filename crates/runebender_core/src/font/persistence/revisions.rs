// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Content revisions for whole UFO trees and individual Designspace files.
//!
//! A GLIF save updates just its own entry in the opened inventory.
//! Reading a new inventory after publication could bless an unrelated writer's changes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use super::{open_preserved_file, path_entry_exists};

pub(in crate::font) type Revision = [u8; 32];
pub(in crate::font) type Revisions = BTreeMap<PathBuf, Option<Revision>>;
pub(super) type Inventory = BTreeMap<PathBuf, Revision>;

pub(super) fn file_revision(path: &Path) -> Result<Revision, String> {
    let mut digest = Sha256::new();
    let mut file =
        open_preserved_file(path).map_err(|error| format!("{}: {error}", path.display()))?;
    std::io::copy(&mut file, &mut digest)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(digest.finalize().into())
}

pub(super) fn inventory(root: &Path) -> Result<Inventory, String> {
    let mut files = BTreeMap::new();
    walk_ufo(root, |path| {
        let relative = path.strip_prefix(root).expect("walk stays under its root");
        files.insert(relative.to_owned(), file_revision(path)?);
        Ok(())
    })?;
    Ok(files)
}

pub(super) fn walk_ufo(
    root: &Path,
    mut visit: impl FnMut(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "unsupported UFO symlink payload: {}",
                path.display()
            ));
        }
        if metadata.is_dir() {
            let entries =
                fs::read_dir(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            for entry in entries {
                let entry = entry.map_err(|error| format!("{}: {error}", path.display()))?;
                pending.push(entry.path());
            }
        } else if metadata.is_file() && path != root {
            visit(&path)?;
        } else {
            return Err(format!(
                "unsupported UFO filesystem entry: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

pub(super) fn tree_revision(files: &Inventory) -> Revision {
    let mut digest = Sha256::new();
    for (path, hash) in files {
        let bytes = path.as_os_str().as_encoded_bytes();
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
        digest.update(hash);
    }
    digest.finalize().into()
}

pub(in crate::font) fn disk_revision(path: &Path) -> Result<Option<Revision>, String> {
    if !path_entry_exists(path)? {
        return Ok(None);
    }
    if path.is_dir() {
        inventory(path).map(|files| Some(tree_revision(&files)))
    } else {
        file_revision(path).map(Some)
    }
}

pub(super) fn check_revision(path: &Path, expected: Option<Revision>) -> Result<(), String> {
    if disk_revision(path)? != expected {
        return Err(format!(
            "{}: source changed on disk since it was opened, saved or reviewed",
            path.display()
        ));
    }
    Ok(())
}
