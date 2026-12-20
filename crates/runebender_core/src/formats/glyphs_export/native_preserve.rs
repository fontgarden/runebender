// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Record-preserving `OpenStep` plist patching and package byte restoration for Glyphs 3 write-back.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use glyphslib::glyphs3::Glyphs3;
use glyphslib::{Font as GlyphsFont, Plist};

/// Glyphs ends every file with a newline and glyphslib does not; add it.
pub(super) fn end_with_newlines(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        for entry in
            std::fs::read_dir(path).map_err(|error| format!("{}: {error}", path.display()))?
        {
            end_with_newlines(
                &entry
                    .map_err(|error| format!("{}: {error}", path.display()))?
                    .path(),
            )?;
        }
        return Ok(());
    }
    let mut text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !text.ends_with('\n') {
        text.push('\n');
        std::fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}

/// What a merge changed, so a package write can keep the original bytes of everything else.
#[derive(Debug, Default)]
pub(super) struct Changes {
    /// Glyphs added or edited.
    pub(super) glyphs: HashSet<String>,
    /// Whether glyphs were added or removed, which changes `order.plist`.
    pub(super) glyph_set: bool,
    /// Whether kerning changed, which lives in `fontinfo.plist`.
    pub(super) kerning: bool,
    pub(super) features: bool,
    pub(super) master_metrics: bool,
    pub(super) designspace: bool,
}

/// Patch the native Glyphs 3 file with the difference between two typed projections.
/// Only serialize glyphs that changed, matching them by name rather than by array index.
/// The native records retain unmodeled keys and higher precision than the typed projection.
pub(super) fn save_single_file(
    original: &Path,
    stage: &Path,
    before: Glyphs3,
    after: Glyphs3,
    changes: &Changes,
) -> Result<(), String> {
    let project = |mut font: Glyphs3| {
        font.glyphs
            .retain(|glyph| changes.glyphs.contains(&glyph.name));
        let text = GlyphsFont::Glyphs3(font)
            .to_string()
            .map_err(|e| e.to_string())?;
        Plist::parse(&text).map_err(|e| e.to_string())
    };
    let order = after
        .glyphs
        .iter()
        .map(|g| g.name.clone())
        .collect::<Vec<_>>();
    let text = std::fs::read_to_string(original).map_err(|e| e.to_string())?;
    let raw_before = Plist::parse(&text).map_err(|e| e.to_string())?;
    let mut raw = raw_before.clone();
    let mut old = project(before)?;
    let mut new = project(after)?;
    let mut records = take_glyphs(&mut raw)?;
    let mut prior = take_glyphs(&mut old)?;
    let mut projected = take_glyphs(&mut new)?;
    patch_native_record(&mut raw, &old, &new)?;
    let mut glyphs = Vec::with_capacity(order.len());
    for name in order {
        let mut record = records.remove(&name);
        if let Some(edited) = projected.remove(&name) {
            match (record.as_mut(), prior.remove(&name)) {
                (Some(value), Some(before)) => patch_native_record(value, &before, &edited)
                    .map_err(|e| format!("glyph {name}: {e}"))?,
                (None, None) => record = Some(edited),
                _ => {
                    return Err(format!(
                        "cannot identify the original record for glyph {name}"
                    ));
                }
            }
        }
        glyphs.push(record.ok_or_else(|| format!("missing native record for glyph {name}"))?);
    }
    let Plist::Dictionary(root) = &mut raw else {
        return Err("expected a Glyphs dictionary".into());
    };
    root.insert("glyphs".into(), Plist::Array(glyphs));
    write_native_record_preserving(&text, stage, &raw_before, &raw)
}

pub(super) fn take_glyphs(value: &mut Plist) -> Result<HashMap<String, Plist>, String> {
    let Plist::Dictionary(root) = value else {
        return Err("expected a Glyphs dictionary".into());
    };
    let Some(glyphs) = root.remove("glyphs") else {
        return Ok(HashMap::new());
    };
    let Plist::Array(glyphs) = glyphs else {
        return Err("expected an array of native glyphs".into());
    };
    let mut records = HashMap::with_capacity(glyphs.len());
    for glyph in glyphs {
        let name = glyph
            .get("glyphname")
            .and_then(Plist::as_str)
            .ok_or("native glyph has no name")?
            .to_string();
        if records.insert(name, glyph).is_some() {
            return Err("multiple native records for the same glyph".into());
        }
    }
    Ok(records)
}

pub(super) fn write_native_record_preserving(
    original_text: &str,
    path: &Path,
    before: &Plist,
    after: &Plist,
) -> Result<(), String> {
    let encoded = crate::formats::glyphs_codec::patch_native_text(original_text, before, after);
    let decoded = Plist::parse(&encoded).map_err(|e| e.to_string())?;
    if !same_native_value(after, &decoded) {
        return Err(format!(
            "{} contains values the Glyphs serializer cannot preserve exactly",
            path.display()
        ));
    }
    std::fs::write(path, encoded).map_err(|e| format!("{}: {e}", path.display()))
}

/// Apply changes to a native package record while retaining fields outside glyphslib's model.
pub(super) fn preserve_package_records(
    original: &Path,
    stage: &Path,
    baseline: Glyphs3,
    changes: &Changes,
) -> Result<(), String> {
    if changes.glyphs.is_empty()
        && !(changes.kerning || changes.features || changes.master_metrics || changes.designspace)
    {
        return Ok(());
    }
    let scratch = crate::helper_process::TemporaryDirectory::new("glyphs-package-records")
        .map_err(|e| e.to_string())?;
    let before = scratch.path().join("Before.glyphspackage");
    GlyphsFont::Glyphs3(baseline)
        .save(&before)
        .map_err(|e| e.to_string())?;
    let glyphs = before.join("glyphs");
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(&glyphs).map_err(|e| e.to_string())? {
        paths.push(Path::new("glyphs").join(entry.map_err(|e| e.to_string())?.file_name()));
    }
    if changes.kerning || changes.features || changes.master_metrics || changes.designspace {
        paths.push("fontinfo.plist".into());
    }
    let parse = |path: &Path| -> Result<Plist, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Plist::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    };
    for relative in paths {
        let target = stage.join(&relative);
        let source = original.join(&relative);
        if !source.is_file() || !target.is_file() {
            continue;
        }
        let source_text =
            std::fs::read_to_string(&source).map_err(|e| format!("{}: {e}", source.display()))?;
        let raw_before =
            Plist::parse(&source_text).map_err(|e| format!("{}: {e}", source.display()))?;
        let mut raw = raw_before.clone();
        let old = parse(&before.join(&relative))?;
        let new = parse(&target)?;
        patch_native_record(&mut raw, &old, &new)
            .map_err(|e| format!("{}: {e}", relative.display()))?;
        write_native_record_preserving(&source_text, &target, &raw_before, &raw)?;
    }
    Ok(())
}

pub(super) fn same_native_value(left: &Plist, right: &Plist) -> bool {
    crate::formats::glyphs_codec::same_native_value(left, right)
}

pub(super) fn patch_native_record(
    raw: &mut Plist,
    before: &Plist,
    after: &Plist,
) -> Result<(), String> {
    if same_native_value(before, after) {
        return Ok(());
    }
    // The native path merge has already resolved node identities.
    // Only search arrays for records to preserve when the raw value contains extra data.
    // Matching a rotated and edited contour by its coordinates would be ambiguous.
    if same_native_value(raw, before) {
        raw.clone_from(after);
        return Ok(());
    }
    match (raw, before, after) {
        (Plist::Dictionary(raw), Plist::Dictionary(before), Plist::Dictionary(after)) => {
            // When a mixed-version field changes, publish only its current spelling.
            // Leaving a stale alias would resurrect a deleted group or zeroed anchor.
            for (key, alias) in [
                ("kernLeft", "leftKerningGroup"),
                ("kernRight", "rightKerningGroup"),
                ("pos", "position"),
            ] {
                if before.get(key) != after.get(key)
                    && (key != "pos" || before.contains_key("name"))
                {
                    raw.remove(alias);
                }
            }
            for key in before.keys().filter(|k| !after.contains_key(*k)) {
                raw.remove(key);
            }
            for (key, new) in after {
                match (raw.get_mut(key), before.get(key)) {
                    (Some(value), Some(old)) => patch_native_record(value, old, new)?,
                    (_, Some(old)) if same_native_value(old, new) => {}
                    _ => {
                        raw.insert(key.clone(), new.clone());
                    }
                }
            }
        }
        (Plist::Array(raw), Plist::Array(before), Plist::Array(after)) => {
            if raw.len() != before.len() {
                return Err("cannot match the original array to the Glyphs projection".into());
            }
            let mut next = Vec::with_capacity(after.len());
            let mut used = HashSet::new();
            let mut unmatched = false;
            for (index, new) in after.iter().enumerate() {
                let keys = ["layerId", "id", "tag", "key", "name", "language"];
                let strong_identity = keys[..3].iter().any(|key| new.get(key).is_some());
                let identity = keys
                    .into_iter()
                    .take(if strong_identity { 3 } else { keys.len() })
                    .find_map(|key| {
                        let value = new.get(key)?;
                        if after
                            .iter()
                            .filter(|other| other.get(key) == Some(value))
                            .take(2)
                            .count()
                            != 1
                        {
                            return None;
                        }
                        let mut matching = before
                            .iter()
                            .enumerate()
                            .filter(|(_, old)| old.get(key) == Some(value));
                        let (index, _) = matching.next()?;
                        matching.next().is_none().then_some(index)
                    });
                let slot = identity
                    .or_else(|| {
                        before
                            .iter()
                            .enumerate()
                            .find(|(i, old)| !used.contains(i) && same_native_value(old, new))
                            .map(|(i, _)| i)
                    })
                    .or_else(|| (!strong_identity && before.len() == after.len()).then_some(index));
                if let Some(slot) = slot {
                    if !used.insert(slot) {
                        return Err("ambiguous native records in an edited array".into());
                    }
                    let mut value = raw[slot].clone();
                    patch_native_record(&mut value, &before[slot], new)?;
                    next.push(value);
                } else {
                    unmatched = true;
                    next.push(new.clone());
                }
            }
            if unmatched
                && before
                    .iter()
                    .zip(raw.iter())
                    .enumerate()
                    .any(|(i, (native, source))| {
                        !used.contains(&i) && !same_native_value(native, source)
                    })
            {
                return Err("cannot identify edited records with opaque native values".into());
            }
            *raw = next;
        }
        (raw, _, new) => raw.clone_from(new),
    }
    Ok(())
}

/// glyphslib writes every file of a package in its own layout; put back the original file
/// wherever Runebender changed nothing, so a version-controlled package shows only real edits.
pub(super) fn restore_unchanged_package_files(
    original: &Path,
    stage: &Path,
    changes: Option<&Changes>,
) -> Result<(), String> {
    fn restore(
        dir: &Path,
        original: &Path,
        stage: &Path,
        changes: Option<&Changes>,
    ) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let relative = path
                .strip_prefix(original)
                .expect("package walk stays under its root");
            let target = stage.join(relative);
            let kind = entry.file_type()?;
            if kind.is_dir() {
                std::fs::create_dir_all(&target)?;
                restore(&path, original, stage, changes)?;
                continue;
            }
            if !kind.is_file() {
                return Err(std::io::Error::other(format!(
                    "unexpected package entry {}",
                    path.display()
                )));
            }
            let Some(changes) = changes else {
                std::fs::copy(&path, target)?;
                continue;
            };
            let generated = if relative == Path::new("fontinfo.plist") {
                changes.kerning || changes.features || changes.master_metrics || changes.designspace
            } else if relative == Path::new("order.plist") {
                changes.glyph_set
            } else if relative.parent() == Some(Path::new("glyphs"))
                && path.extension().is_some_and(|ext| ext == "glyph")
            {
                // A glyph absent from staging was deleted. A changed glyph uses the generated file.
                !target.exists()
                    || glyph_name_in(&std::fs::read_to_string(&path)?)
                        .is_none_or(|name| changes.glyphs.contains(&name))
            } else {
                false
            };
            if !generated {
                std::fs::copy(&path, target)?;
            }
        }
        Ok(())
    }
    std::fs::create_dir_all(stage).map_err(|e| e.to_string())?;
    restore(original, original, stage, changes)
        .map_err(|error| format!("{}: {error}", original.display()))
}

/// The `glyphname` of a package's `.glyph` file.
pub(super) fn glyph_name_in(text: &str) -> Option<String> {
    let line = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("glyphname = "))?;
    let value = line.strip_suffix(';')?.trim();
    Some(
        value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(value)
            .replace("\\\"", "\"")
            .replace("\\\\", "\\"),
    )
}
